//! Ties the queue to the audio engine and tells the server what is being listened to.

use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use shanty_api::{
    Error, Result, StreamOptions, Subsonic,
    models::{RadioStation, Song, StructuredLyrics},
    public,
};
use shanty_core::{
    audio::{
        About, Engine, Event, Opener, Playback, State, Track,
        loudness::{Cache, Level},
        remote::RemoteEngine,
    },
    config::{ReplayGainMode, Settings},
    queue::{History, Queue},
};

use crate::source::Source;

/// File types the built-in decoders play. Anything else is converted by the server.
const PLAYABLE: [&str; 12] = ["mp3", "flac", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "wav", "aiff", "aif", "mka"];
/// The bit rate asked for when converting only because the original can't be played.
const FALLBACK_BIT_RATE: u32 = 320;
/// A song counts as listened to after half of it, or this long.
const SCROBBLE_AFTER_MS: u64 = 4 * 60 * 1000;
/// How long the engine may take to say it has moved, after a seek.
const SEEK_SETTLES: Duration = Duration::from_secs(3);

/// Something the window should react to.
pub enum Notice {
    /// A different song or station began.
    NowPlaying,
    /// The queue or what's current in it changed.
    Queue,
    /// Playing, paused or stopped changed.
    State,
    Error(String),
    Message(String),
    /// A line of synced lyrics reached its time.
    Lyric(String),
}

#[derive(Clone)]
// Only a few of these exist at once, so the size difference doesn't matter.
#[allow(clippy::large_enum_variant)]
pub enum Playing {
    Song(Song),
    Radio(RadioStation),
}

impl Playing {
    pub fn title(&self) -> &str {
        match self {
            Self::Song(s) => s.display_title(),
            Self::Radio(r) => &r.name,
        }
    }
}

struct Loaded {
    token: u64,
    /// The queue entry, unless this is a radio station.
    key: Option<u64>,
    what: Playing,
    /// Whether this load already asks the server to convert, so a failure isn't retried.
    converted: bool,
    /// The bit rate asked for, when the server is converting to MP3.
    converted_to: Option<u32>,
    /// Whether it has been announced and the server told.
    started: bool,
}

/// A seek the engine may not have carried out yet.
#[derive(Clone, Copy)]
struct Sought {
    from: u64,
    to: u64,
    at: Instant,
}

impl Sought {
    /// Where the song is, given where the engine says it is `elapsed` after the seek.
    fn position(self, reported: u64, elapsed: Duration) -> u64 {
        if elapsed > SEEK_SETTLES {
            return reported;
        }
        // The old and the new place both move on as the song plays, so the nearer one is meant.
        let passed = u64::try_from(elapsed.as_millis()).unwrap_or(0);
        let middle = u64::midpoint(self.from, self.to) + passed;
        let moved = if self.to < self.from { reported <= middle } else { reported >= middle };
        if moved { reported } else { self.to }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    Off,
    At(Instant),
    EndOfSong,
}

pub struct Player {
    engine: Box<dyn Playback>,
    /// The other device playing, if it isn't this computer.
    target: Option<String>,
    /// This computer's volume, kept while another device has its own.
    local_volume: u8,
    pub queue: Queue,
    pub history: History,
    source: Option<Source>,
    current: Option<Loaded>,
    next: Option<Loaded>,
    /// What was readied to follow and then given up. The engine may already have moved on to it.
    dropped: Option<Loaded>,
    sought: Option<Sought>,
    /// Where the current song had got to when last asked, to carry on from if it fails.
    heard_ms: u64,
    tokens: u64,
    pub volume: u8,
    pub muted: bool,
    pub sleep: Sleep,
    scrobbled: bool,
    last_report: Option<Instant>,
    last_state: State,
    /// Synced lyrics of the current song, and the last line spoken.
    lyrics: Option<(String, StructuredLyrics, usize)>,
    /// Set when the queue should be saved to the server.
    pub unsaved: bool,
    failures: u32,
    /// Where to start a queue entry restored from the server.
    resume_at: Option<(u64, u64)>,
    /// How loud songs are, from when they were last played.
    loudness: Cache,
    /// The load and loudness key of the song just moved on from, which may still be fading out
    /// when its measurement arrives.
    faded: Option<(u64, String)>,
}

/// What identifies a song's audio, so that a file replaced on the server is measured again.
fn loudness_key(song: &Song) -> String {
    format!("{}:{}:{}", song.id, song.size.unwrap_or(0), song.duration.unwrap_or(0))
}

/// Sends something to the server without waiting or bothering the user if it fails.
fn quietly(api: &Arc<Subsonic>, what: &'static str, send: impl FnOnce(&Subsonic) -> Result<()> + Send + 'static) {
    let api = Arc::clone(api);
    let started = thread::Builder::new().name("report".into()).spawn(move || {
        if let Err(error) = send(&api) {
            tracing::warn!(%error, what, "couldn't tell the server");
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, what, "couldn't start a thread");
    }
}

fn media_type(song: &Song) -> &'static str {
    if song.kind == "podcast" || !song.channel_id.is_empty() { "podcast" } else { "song" }
}

/// Podcast episodes are streamed by a different id.
fn stream_id(song: &Song) -> &str {
    if song.stream_id.is_empty() { &song.id } else { &song.stream_id }
}

fn gain(song: &Song, mode: ReplayGainMode) -> f32 {
    let Some(gains) = &song.replay_gain else {
        return 1.0;
    };
    let (db, peak) = match mode {
        ReplayGainMode::Off => return 1.0,
        ReplayGainMode::Track => (gains.track_gain.or(gains.fallback_gain), gains.track_peak),
        ReplayGainMode::Album => {
            (gains.album_gain.or(gains.track_gain).or(gains.fallback_gain), gains.album_peak.or(gains.track_peak))
        }
    };
    let Some(db) = db else {
        return 1.0;
    };
    let factor = 10f32.powf((db + gains.base_gain.unwrap_or(0.0)) / 20.0);
    // Never push the loudest sample past full scale.
    let limit = peak.filter(|p| *p > 0.0).map_or(4.0, |p| 1.0 / p);
    factor.min(limit).clamp(0.0, 4.0)
}

/// A song's audio, such as "FLAC, 44.1 kHz, 16-bit, stereo, 920 kbps". `converted_to` is the bit
/// rate asked for when the server is converting it to MP3.
fn audio_format(song: &Song, converted_to: Option<u32>) -> String {
    let known = |value: Option<i64>| value.filter(|v| *v > 0);
    let mut parts = Vec::new();
    if !song.suffix.is_empty() {
        parts.push(song.suffix.to_ascii_uppercase());
    }
    if let Some(rate) = known(song.sampling_rate) {
        parts.push(format!("{} kHz", rate as f64 / 1000.0));
    }
    if let Some(bits) = known(song.bit_depth) {
        parts.push(format!("{bits}-bit"));
    }
    if let Some(channels) = known(song.channel_count) {
        parts.push(match channels {
            1 => "mono".into(),
            2 => "stereo".into(),
            n => format!("{n} channels"),
        });
    }
    if let Some(rate) = known(song.bit_rate) {
        parts.push(format!("{rate} kbps"));
    }
    let original = parts.join(", ");
    match converted_to {
        Some(rate) if original.is_empty() => format!("MP3, up to {rate} kbps"),
        Some(rate) => format!("MP3, up to {rate} kbps, converted from {original}"),
        None => original,
    }
}

fn local_engine(settings: &Settings) -> Box<dyn Playback> {
    Box::new(Engine::new(settings.volume, &settings.output_device, u64::from(settings.crossfade_seconds) * 1000))
}

fn stream_options(song: &Song, max_bit_rate: u32, force_convert: bool) -> StreamOptions {
    let playable = PLAYABLE.contains(&song.suffix.to_ascii_lowercase().as_str()) || song.suffix.is_empty();
    let over_limit = max_bit_rate > 0 && song.bit_rate.is_none_or(|r| r > i64::from(max_bit_rate));
    if force_convert || over_limit || !playable {
        StreamOptions {
            format: Some("mp3".into()),
            max_bit_rate: Some(if max_bit_rate > 0 { max_bit_rate } else { FALLBACK_BIT_RATE }),
            ..StreamOptions::default()
        }
    } else {
        StreamOptions { format: Some("raw".into()), ..StreamOptions::default() }
    }
}

impl Player {
    pub fn new(settings: &Settings) -> Self {
        Self::on(local_engine(settings), settings)
    }

    fn on(engine: Box<dyn Playback>, settings: &Settings) -> Self {
        Self {
            engine,
            target: None,
            local_volume: settings.volume,
            queue: Queue::default(),
            history: History::default(),
            source: None,
            current: None,
            next: None,
            dropped: None,
            sought: None,
            heard_ms: 0,
            tokens: 0,
            volume: settings.volume,
            muted: false,
            sleep: Sleep::Off,
            scrobbled: false,
            last_report: None,
            last_state: State::Stopped,
            lyrics: None,
            unsaved: false,
            failures: 0,
            resume_at: None,
            loudness: Cache::default(),
            faded: None,
        }
    }

    /// Reads what earlier runs measured of the songs' loudness.
    pub fn load_loudness(&mut self, dir: &Path) {
        self.loudness = Cache::load(dir);
    }

    /// Takes over a queue saved elsewhere, ready to carry on but not playing.
    pub fn restore(&mut self, songs: Vec<Song>, current: usize, position_ms: u64) {
        self.stop();
        let current = current.min(songs.len().saturating_sub(1));
        self.resume_at = self.queue.replace(songs, Some(current)).map(|key| (key, position_ms));
        self.unsaved = false;
    }

    /// Switches to another server, or to none.
    pub fn set_server(&mut self, source: Option<Source>) {
        self.stop();
        self.queue.clear();
        self.history.clear();
        self.unsaved = false;
        self.source = source;
    }

    /// The server to tell what is being listened to, if it is one that wants to know.
    fn listener(&self) -> Option<&Arc<Subsonic>> {
        self.source.as_ref()?.subsonic()
    }

    /// The name of the other device playing, or nothing when it is this computer.
    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// Moves playing to another device, carrying on from the same place.
    pub fn use_remote(&mut self, remote: RemoteEngine, settings: &Settings) {
        let name = remote.name().to_owned();
        if self.target.is_none() {
            self.local_volume = self.volume;
        }
        // The device has its own volume, so what it says is what is shown.
        if let Some(volume) = remote.initial_volume() {
            self.volume = volume;
        }
        self.muted = false;
        self.switch(Box::new(remote), Some(name), settings);
    }

    /// Brings playing back to this computer.
    pub fn use_local(&mut self, settings: &Settings) {
        if self.target.is_some() {
            self.volume = self.local_volume;
        }
        self.muted = false;
        self.switch(local_engine(settings), None, settings);
    }

    fn switch(&mut self, engine: Box<dyn Playback>, target: Option<String>, settings: &Settings) {
        let resume = self.current.as_ref().map(|c| (c.key, c.what.clone(), self.position_ms(), self.state()));
        let scrobbled = self.scrobbled;
        self.report("stopped");
        self.engine.stop();
        self.forget_loads();
        self.engine = engine;
        self.target = target;
        let Some((key, what, position, state)) = resume else {
            return;
        };
        match (key, what) {
            (Some(key), _) => {
                self.play_entry(key, settings, position);
                // It is still the same listen.
                self.scrobbled = scrobbled;
            }
            (None, Playing::Radio(station)) => self.play_radio(station),
            (None, Playing::Song(_)) => {}
        }
        if state == State::Paused {
            self.engine.set_paused(true);
        }
    }

    /// Forgets everything the engine had, which has been stopped.
    fn forget_loads(&mut self) {
        self.current = None;
        self.next = None;
        self.dropped = None;
        self.sought = None;
    }

    /// Gives up what was readied to follow.
    fn drop_next(&mut self) {
        self.engine.drop_preload();
        if let Some(next) = self.next.take() {
            self.dropped = Some(next);
        }
    }

    pub fn state(&self) -> State {
        self.engine.status().state
    }

    pub fn position_ms(&self) -> u64 {
        let reported = self.engine.status().position_ms;
        self.sought.map_or(reported, |s| s.position(reported, s.at.elapsed()))
    }

    /// Where to carry on in the queue's current song, whether or not it is playing.
    pub fn place_ms(&self) -> u64 {
        if self.current_song().is_some() {
            return self.position_ms();
        }
        let current = self.queue.current().map(|e| e.key);
        self.resume_at.filter(|(key, _)| Some(*key) == current).map_or(0, |(_, ms)| ms)
    }

    pub fn playing(&self) -> Option<&Playing> {
        self.current.as_ref().map(|c| &c.what)
    }

    pub fn current_song(&self) -> Option<&Song> {
        match self.playing()? {
            Playing::Song(song) => Some(song),
            Playing::Radio(_) => None,
        }
    }

    /// The audio of the playing song, or nothing when there isn't one.
    pub fn audio_format(&self) -> String {
        match &self.current {
            Some(Loaded { what: Playing::Song(song), converted_to, .. }) => audio_format(song, *converted_to),
            _ => String::new(),
        }
    }

    fn token(&mut self) -> u64 {
        self.tokens += 1;
        self.tokens
    }

    fn track_for(
        &mut self,
        key: u64,
        song: &Song,
        settings: &Settings,
        start_ms: u64,
        convert: bool,
    ) -> Option<(Track, Loaded)> {
        let (open, converted, converted_to): (Opener, bool, Option<u32>) = match self.source.clone()? {
            Source::Subsonic(api) => {
                let options = stream_options(song, settings.max_bit_rate, convert);
                let converted = options.format.as_deref() != Some("raw");
                let converted_to = options.max_bit_rate.filter(|_| converted);
                let id = stream_id(song).to_owned();
                let open: Opener = Arc::new(move |offset| {
                    let mut options = options.clone();
                    options.time_offset = (offset > 0).then_some(offset);
                    api.stream(&id, &options)
                });
                (open, converted, converted_to)
            }
            // A media server only has the files as they are.
            Source::Media(_) if convert => return None,
            Source::Media(media) => {
                let song = song.clone();
                let open: Opener =
                    Arc::new(move |offset| if offset > 0 { Err(Error::NotSupported) } else { media.stream(&song) });
                (open, false, None)
            }
        };
        let token = self.token();
        // Evening out the volume replaces ReplayGain, which would otherwise count twice.
        let level = settings
            .normalise
            .target_lufs()
            .map(|target_lufs| Level { target_lufs, known: self.loudness.get(&loudness_key(song)) });
        let track = Track {
            token,
            open,
            gain: if level.is_some() { 1.0 } else { gain(song, settings.replay_gain) },
            level,
            live: false,
            server_seek: converted,
            start_ms,
            duration_ms: song.duration.and_then(|d| u64::try_from(d).ok()).map(|d| d * 1000),
            about: About {
                title: song.display_title().to_owned(),
                artist: song.performer().to_owned(),
                album: song.album.clone(),
                suffix: song.suffix.clone(),
            },
        };
        let what = Playing::Song(song.clone());
        let loaded = Loaded { token, key: Some(key), what, converted, converted_to, started: false };
        Some((track, loaded))
    }

    /// Plays the queue entry `key`.
    pub fn play_entry(&mut self, key: u64, settings: &Settings, start_ms: u64) {
        if !self.queue.select(key) {
            return;
        }
        let Some(song) = self.queue.current().map(|e| e.song.clone()) else {
            return;
        };
        if let Some((track, loaded)) = self.track_for(key, &song, settings, start_ms, false) {
            self.begin(track, loaded);
        }
    }

    /// Puts the current song in the history, as something else is taking its place.
    fn remember(&mut self) {
        if let Some(Loaded { key: Some(_), what: Playing::Song(song), .. }) = &self.current {
            self.history.add(song.clone());
        }
    }

    fn begin(&mut self, track: Track, loaded: Loaded) {
        self.report("stopped");
        if self.current.as_ref().is_some_and(|c| c.key != loaded.key) {
            self.remember();
        }
        self.heard_ms = track.start_ms;
        self.engine.load(track);
        self.forget_loads();
        self.current = Some(loaded);
        self.resume_at = None;
        self.scrobbled = false;
        self.lyrics = None;
        self.unsaved = true;
    }

    /// Replaces the queue with `songs` and plays from `start`.
    pub fn play_songs(&mut self, songs: Vec<Song>, start: Option<usize>, settings: &Settings) {
        if let Some(key) = self.queue.replace(songs, start) {
            self.failures = 0;
            self.play_entry(key, settings, 0);
        }
    }

    /// Replaces the queue with one song and plays it from `position_ms`. The place is given with
    /// the song, as a player on the network can't be moved until it has started.
    pub fn play_from(&mut self, song: Song, position_ms: u64, settings: &Settings) {
        let end = song.duration.and_then(|d| u64::try_from(d).ok()).map(|d| d * 1000);
        let position = end.map_or(position_ms, |end| position_ms.min(end.saturating_sub(500)));
        if let Some(key) = self.queue.replace(vec![song], Some(0)) {
            self.failures = 0;
            self.play_entry(key, settings, position);
        }
    }

    /// As Shanty closes.
    pub fn shutdown(&mut self) {
        self.stop();
        self.engine.shutdown();
    }

    pub fn play_radio(&mut self, station: RadioStation) {
        let address = station.stream_url.clone();
        let open: Opener = Arc::new(move |_| public::open_radio(&address));
        let token = self.token();
        let track = Track {
            token,
            open,
            gain: 1.0,
            level: None,
            live: true,
            server_seek: false,
            start_ms: 0,
            duration_ms: None,
            about: About::default(),
        };
        let what = Playing::Radio(station);
        let loaded = Loaded { token, key: None, what, converted: true, converted_to: None, started: false };
        // A station isn't part of the queue, but changes to the queue still waiting are kept.
        let unsaved = self.unsaved;
        self.begin(track, loaded);
        self.unsaved = unsaved;
    }

    pub fn toggle(&mut self, settings: &Settings) {
        match self.state() {
            State::Playing | State::Buffering => {
                self.engine.set_paused(true);
                self.unsaved = true;
                self.report("paused");
            }
            State::Paused => {
                self.engine.set_paused(false);
                self.report("playing");
            }
            State::Stopped => {
                // The next song still to play, or the first of all when there is none.
                let next = self.queue.up_next().next().or_else(|| self.queue.entries().first()).map(|e| e.key);
                if let Some(Loaded { what: Playing::Radio(station), .. }) = &self.current {
                    let station = station.clone();
                    self.play_radio(station);
                } else if let Some(key) = next {
                    let start = self.resume_at.filter(|(k, _)| *k == key).map_or(0, |(_, ms)| ms);
                    self.play_entry(key, settings, start);
                }
            }
        }
    }

    pub fn pause(&mut self) {
        if matches!(self.state(), State::Playing | State::Buffering) {
            self.engine.set_paused(true);
            self.unsaved = true;
            self.report("paused");
        }
    }

    pub fn resume(&mut self, settings: &Settings) {
        if matches!(self.state(), State::Paused | State::Stopped) {
            self.toggle(settings);
        }
    }

    pub fn stop(&mut self) {
        self.report("stopped");
        self.remember();
        self.engine.stop();
        self.forget_loads();
        self.lyrics = None;
    }

    pub fn skip(&mut self, forwards: bool, settings: &Settings) -> bool {
        // Going back a few seconds in restarts the song first, as players usually do.
        if !forwards && self.position_ms() > 3000 && self.current_song().is_some() {
            self.seek_to(0);
            return true;
        }
        match self.queue.skip(forwards) {
            Some(key) => {
                self.play_entry(key, settings, 0);
                true
            }
            None => false,
        }
    }

    pub fn seek_to(&mut self, position_ms: u64) {
        let Some(song) = self.current_song() else {
            return;
        };
        let end = song.duration.and_then(|d| u64::try_from(d).ok()).map(|d| d * 1000);
        let position = end.map_or(position_ms, |end| position_ms.min(end.saturating_sub(500)));
        self.sought = Some(Sought { from: self.position_ms(), to: position, at: Instant::now() });
        self.engine.seek(position);
        if let Some(lyrics) = &mut self.lyrics {
            lyrics.2 = usize::MAX;
        }
        // The engine may have dropped what it had ready.
        self.drop_next();
        self.unsaved = true;
    }

    pub fn seek_by(&mut self, seconds: i64) {
        let position = self.position_ms().saturating_add_signed(seconds * 1000);
        self.seek_to(position);
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume.min(100);
        self.muted = false;
        self.engine.set_volume(self.volume);
    }

    pub fn toggle_mute(&mut self) -> bool {
        self.muted = !self.muted;
        self.engine.set_volume(if self.muted { 0 } else { self.volume });
        self.muted
    }

    pub fn set_crossfade(&mut self, seconds: u32) {
        self.engine.set_crossfade(u64::from(seconds) * 1000);
    }

    pub fn set_device(&mut self, name: &str) {
        self.engine.set_device(name);
    }

    /// The queue changed, so what was readied to follow may be wrong now.
    pub fn queue_changed(&mut self) {
        self.drop_next();
        self.unsaved = true;
        if self.current.as_ref().and_then(|c| c.key).is_some_and(|k| self.queue.index_of(k).is_none()) {
            self.stop();
        }
    }

    /// Changes every copy held of a song, such as when it is starred or rated.
    pub fn change_song(&mut self, id: &str, change: impl Fn(&mut Song)) {
        self.queue.change_song(id, &change);
        self.history.change_song(id, &change);
        for loaded in self.current.iter_mut().chain(&mut self.next).chain(&mut self.dropped) {
            if let Playing::Song(song) = &mut loaded.what
                && song.id == id
            {
                change(song);
            }
        }
    }

    pub fn set_lyrics(&mut self, song_id: &str, lyrics: Vec<StructuredLyrics>) {
        if self.current_song().is_some_and(|s| s.id == song_id) {
            self.lyrics = lyrics.into_iter().find(|l| l.synced).map(|l| (song_id.to_owned(), l, usize::MAX));
        }
    }

    fn report(&mut self, state: &'static str) {
        let (Some(api), Some(song)) = (self.listener(), self.current_song()) else {
            return;
        };
        if !api.supports("playbackReport") {
            return;
        }
        let (id, kind, position) = (song.id.clone(), media_type(song), self.position_ms());
        // Scrobbles are sent separately, so the setting for them is the only switch.
        quietly(api, "playback report", move |api| api.report_playback(&id, kind, position, state, 1.0, true));
        self.last_report = Some(Instant::now());
    }

    /// Called a few times a second.
    pub fn tick(&mut self, settings: &Settings) -> Vec<Notice> {
        let mut notices = Vec::new();
        for event in self.engine.events() {
            self.handle(event, settings, &mut notices);
        }
        let status = self.engine.status();
        if status.state != self.last_state {
            self.last_state = status.state;
            notices.push(Notice::State);
        }
        if let Some(token) = status.token {
            self.follow(token, settings, &mut notices);
        }
        let position = self.position_ms();
        // It may have gone on to something else just now.
        if self.current.as_ref().map(|c| c.token) == status.token {
            // Until it is heard, a player on the network doesn't say where it will start.
            if matches!(status.state, State::Playing | State::Paused) {
                self.heard_ms = position;
            }
            if status.state == State::Playing {
                self.progress(position, settings, &mut notices);
            }
        }
        if let Sleep::At(when) = self.sleep
            && Instant::now() >= when
        {
            self.sleep = Sleep::Off;
            self.pause();
            notices.push(Notice::Message("Sleep timer: paused.".into()));
        }
        notices
    }

    /// Catches up with an engine that has moved on by itself to what was readied.
    fn follow(&mut self, token: u64, settings: &Settings, notices: &mut Vec<Notice>) {
        let is = |loaded: &Option<Loaded>| loaded.as_ref().is_some_and(|l| l.token == token);
        let next = if is(&self.next) {
            self.next.take()
        } else if is(&self.dropped) {
            // It moved on just before being told not to.
            let dropped = self.dropped.take();
            let wanted =
                self.sleep != Sleep::EndOfSong && dropped.as_ref().and_then(|d| d.key) == self.queue.upcoming();
            if !wanted {
                return self.ended(settings, notices);
            }
            dropped
        } else {
            return;
        };
        // Repeating one song isn't playing something new.
        if self.current.as_ref().map(|c| c.key) != next.as_ref().map(|n| n.key) {
            self.remember();
        }
        if let Some(Loaded { token, what: Playing::Song(song), .. }) = &self.current {
            self.faded = Some((*token, loudness_key(song)));
        }
        self.current = next;
        self.sought = None;
        if let Some(key) = self.current.as_ref().and_then(|c| c.key) {
            self.queue.select(key);
        }
        self.heard_ms = 0;
        self.scrobbled = false;
        self.lyrics = None;
        self.unsaved = true;
        self.started(settings, notices);
    }

    /// Announces the current song and tells the server, once.
    fn started(&mut self, settings: &Settings, notices: &mut Vec<Notice>) {
        if self.current.as_mut().is_none_or(|c| std::mem::replace(&mut c.started, true)) {
            return;
        }
        self.failures = 0;
        if let (Some(api), Some(song)) = (self.listener(), self.current_song())
            && settings.scrobble
        {
            let id = song.id.clone();
            quietly(api, "now playing", move |api| api.scrobble(&id, None, false));
        }
        self.report("playing");
        notices.push(Notice::NowPlaying);
        notices.push(Notice::Queue);
    }

    fn progress(&mut self, position: u64, settings: &Settings, notices: &mut Vec<Notice>) {
        let Some(song) = self.current_song().cloned() else {
            return;
        };
        let length = song.duration.and_then(|d| u64::try_from(d).ok()).unwrap_or(0) * 1000;
        let enough = if length > 0 { SCROBBLE_AFTER_MS.min(length / 2).max(1000) } else { SCROBBLE_AFTER_MS };
        if !self.scrobbled && position >= enough {
            self.scrobbled = true;
            if let (Some(api), true) = (self.listener(), settings.scrobble) {
                let id = song.id.clone();
                let now =
                    SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_millis()).ok());
                quietly(api, "scrobble", move |api| api.scrobble(&id, now, true));
            }
        }
        if self.last_report.is_some_and(|at| at.elapsed().as_secs() >= 30) {
            self.report("playing");
        }
        if let Some((_, lyrics, last)) = &mut self.lyrics {
            let offset = lyrics.offset.unwrap_or(0);
            let reached = lyrics.line.iter().rposition(|l| l.start.is_some_and(|s| s - offset <= position as i64));
            if let Some(index) = reached.filter(|i| *i != *last) {
                *last = index;
                let line = lyrics.line[index].value.trim();
                if settings.speak_lyrics && !line.is_empty() {
                    notices.push(Notice::Lyric(crate::text::clean(line)));
                }
            }
        }
        // Have the next song ready shortly before this one ends.
        let nearly_done = length > 0 && position + 20_000 >= length;
        if nearly_done
            && self.next.is_none()
            && self.sleep != Sleep::EndOfSong
            && self.current.as_ref().is_some_and(|c| c.key.is_some())
            && let Some(key) = self.queue.upcoming()
        {
            let upcoming = self.queue.index_of(key).map(|i| self.queue.entries()[i].song.clone());
            if let Some(song) = upcoming
                && let Some((track, loaded)) = self.track_for(key, &song, settings, 0, false)
            {
                self.engine.preload(track);
                self.next = Some(loaded);
            }
        }
    }

    fn handle(&mut self, event: Event, settings: &Settings, notices: &mut Vec<Notice>) {
        let is_current = |token: u64, current: &Option<Loaded>| current.as_ref().is_some_and(|c| c.token == token);
        match event {
            Event::Started(token) if is_current(token, &self.current) => self.started(settings, notices),
            Event::Ended(token) if is_current(token, &self.current) => self.ended(settings, notices),
            Event::Failed(token, why) => {
                // The engine only reports a song it has reached, so a failure of the one readied
                // means it has already moved on to it.
                if [&self.next, &self.dropped].into_iter().flatten().any(|n| n.token == token) {
                    self.remember();
                    self.current = self.next.take().filter(|n| n.token == token).or_else(|| self.dropped.take());
                    self.heard_ms = 0;
                    self.scrobbled = false;
                    self.lyrics = None;
                    if let Some(key) = self.current.as_ref().and_then(|c| c.key) {
                        self.queue.select(key);
                    }
                }
                if is_current(token, &self.current) {
                    self.failed(&why, settings, notices);
                }
            }
            Event::NoResponse(token) if is_current(token, &self.current) => {
                let player = self.target.as_deref().unwrap_or("The player");
                let title = self.current.as_ref().map(|c| c.what.title()).unwrap_or_default();
                notices.push(Notice::Error(format!("{player} didn't respond. Press Play to try {title} again.")));
                self.wait_to_retry();
                notices.push(Notice::Queue);
            }
            Event::NoOutput(token, why) if is_current(token, &self.current) => {
                let title = self.current.as_ref().map(|c| c.what.title()).unwrap_or_default();
                notices.push(Notice::Error(format!("Couldn't play {title}: {why}. Press Play to try again.")));
                self.wait_to_retry();
                notices.push(Notice::Queue);
            }
            Event::Measured(token, loudness) => {
                let held = [&self.current, &self.next, &self.dropped].into_iter().flatten().find(|l| l.token == token);
                let key = match held {
                    Some(Loaded { what: Playing::Song(song), .. }) => Some(loudness_key(song)),
                    _ => self.faded.as_ref().filter(|(t, _)| *t == token).map(|(_, key)| key.clone()),
                };
                if let Some(key) = key {
                    self.loudness.insert(key, loudness);
                }
            }
            Event::DeviceLost(why) => {
                tracing::warn!(why, "sound device lost");
                notices.push(Notice::Message(match &self.target {
                    Some(name) => format!("Lost contact with {name}."),
                    None => "The sound device changed, so playback is paused.".into(),
                }));
            }
            Event::Started(_) | Event::Ended(_) | Event::NoResponse(_) | Event::NoOutput(..) => {}
        }
    }

    /// Goes on from a song that played to its end.
    fn ended(&mut self, settings: &Settings, notices: &mut Vec<Notice>) {
        self.report("stopped");
        if self.sleep == Sleep::EndOfSong {
            self.sleep = Sleep::Off;
            // Line up the following song, ready for the user to carry on.
            self.queue.skip(true);
            self.remember();
            self.engine.stop();
            self.forget_loads();
            notices.push(Notice::Message("Sleep timer: stopped after the song.".into()));
            notices.push(Notice::Queue);
            return;
        }
        let radio = self.current.as_ref().is_some_and(|c| c.key.is_none());
        match (!radio).then(|| self.queue.upcoming()).flatten() {
            Some(key) => self.play_entry(key, settings, 0),
            None => {
                self.remember();
                self.engine.stop();
                self.forget_loads();
                self.unsaved = true;
                notices.push(Notice::Message(if radio {
                    "The station ended.".into()
                } else {
                    "End of the queue.".into()
                }));
            }
        }
        notices.push(Notice::Queue);
    }

    /// Stops where it is because nothing can be heard, though the song is fine, so that Play
    /// carries on from here.
    fn wait_to_retry(&mut self) {
        self.engine.stop();
        // The queue stays where it is. A station is kept, as Play takes it from here.
        if let Some(key) = self.current.as_ref().and_then(|c| c.key) {
            self.resume_at = Some((key, self.heard_ms));
            self.forget_loads();
        }
    }

    fn failed(&mut self, why: &str, settings: &Settings, notices: &mut Vec<Notice>) {
        let Some(loaded) = self.current.take() else {
            return;
        };
        tracing::warn!(why, "playback failed");
        // A file that wouldn't play as it is, such as Opus in an Ogg file, gets one try converted.
        if let (Some(key), false, Playing::Song(song)) = (loaded.key, loaded.converted, &loaded.what) {
            let song = song.clone();
            let (scrobbled, lyrics) = (self.scrobbled, self.lyrics.take());
            if let Some((track, mut retry)) = self.track_for(key, &song, settings, self.heard_ms, true) {
                retry.started = loaded.started;
                self.begin(track, retry);
                // Part of it may have been heard, and this is still the same listen.
                self.scrobbled = scrobbled;
                self.lyrics = lyrics;
                return;
            }
        }
        notices.push(Notice::Error(format!("Couldn't play {}: {why}", loaded.what.title())));
        self.failures += 1;
        // Move on past a bad song, but give up if everything fails.
        if loaded.key.is_some()
            && self.failures < 3
            && let Some(key) = self.queue.skip(true)
        {
            self.play_entry(key, settings, 0);
            return;
        }
        self.engine.stop();
        self.forget_loads();
        notices.push(Notice::Queue);
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;
    use shanty_api::models::ReplayGain;
    use shanty_core::audio::Status;

    fn song(suffix: &str, bit_rate: i64) -> Song {
        Song { suffix: suffix.into(), bit_rate: Some(bit_rate), ..Song::default() }
    }

    /// A media server's files are played as they are, whatever the settings say, as it can't convert.
    #[test]
    fn a_media_server_is_never_asked_to_convert() {
        use shanty_upnp::{MediaServer, fake::FakeServer};

        let fake = FakeServer::start();
        let file = std::env::temp_dir().join(format!("shanty-folders-{}-player.json", std::process::id()));
        let library = crate::folders::Library::open(MediaServer::from_location(&fake.location).unwrap(), file).unwrap();
        let songs = library.songs("album").unwrap();
        let settings = Settings { max_bit_rate: 128, ..Settings::default() };
        let engine = FakeEngine::default();
        let mut player = Player::on(Box::new(engine.clone()), &settings);
        player.set_server(Some(Source::Media(Arc::new(library))));
        player.play_songs(songs.clone(), Some(0), &settings);
        let (track, loaded) = player.track_for(1, &songs[0], &settings, 0, false).unwrap();
        assert!(!loaded.converted && !track.server_seek);
        let mut audio = Vec::new();
        std::io::Read::read_to_end(&mut (track.open)(0).unwrap().reader, &mut audio).unwrap();
        assert_eq!(audio, FakeServer::AUDIO);
        assert!(player.track_for(1, &songs[0], &settings, 0, true).is_none());
        // One that won't play is passed over for the next.
        let token = engine.0.borrow().loads[0].0;
        engine.says(Event::Failed(token, "a bad file".into()));
        player.tick(&settings);
        assert_eq!(player.current_song().map(|s| s.title.as_str()), Some("Two"));
    }

    /// What a pretend engine was told, and what it is to say.
    #[derive(Default)]
    struct Pretend {
        loads: Vec<(u64, u64)>,
        ready: Vec<u64>,
        paused: bool,
        status: Status,
        events: Vec<Event>,
    }

    #[derive(Clone, Default)]
    struct FakeEngine(Rc<RefCell<Pretend>>);

    impl Playback for FakeEngine {
        fn load(&self, track: Track) {
            let mut pretend = self.0.borrow_mut();
            pretend.loads.push((track.token, track.start_ms));
            pretend.paused = false;
        }
        fn preload(&self, track: Track) {
            self.0.borrow_mut().ready.push(track.token);
        }
        fn drop_preload(&self) {}
        fn set_paused(&self, paused: bool) {
            self.0.borrow_mut().paused = paused;
        }
        fn stop(&self) {
            self.0.borrow_mut().status = Status::default();
        }
        fn seek(&self, _position_ms: u64) {}
        fn set_volume(&self, _volume: u8) {}
        fn set_crossfade(&self, _ms: u64) {}
        fn set_device(&self, _name: &str) {}
        fn status(&self) -> Status {
            self.0.borrow().status.clone()
        }
        fn events(&self) -> Vec<Event> {
            std::mem::take(&mut self.0.borrow_mut().events)
        }
    }

    impl FakeEngine {
        fn at(&self, state: State, token: u64, position_ms: u64) {
            self.0.borrow_mut().status = Status { state, token: Some(token), position_ms };
        }

        fn says(&self, event: Event) {
            self.0.borrow_mut().events.push(event);
        }

        /// The last load's token and where it starts.
        fn loaded(&self) -> (u64, u64) {
            *self.0.borrow().loads.last().expect("a song was loaded")
        }

        fn ready(&self) -> u64 {
            *self.0.borrow().ready.last().expect("a song was readied")
        }
    }

    /// A player on a pretend engine, playing the first of three songs of 100 seconds.
    fn playing() -> (Player, FakeEngine, Settings) {
        let (engine, settings) = (FakeEngine::default(), Settings { scrobble: false, ..Settings::default() });
        let mut player = Player::on(Box::new(engine.clone()), &settings);
        let server = shanty_api::ServerUrl::parse("http://127.0.0.1:9", false).unwrap();
        let auth = shanty_api::Auth::ApiKey(shanty_api::Zeroizing::new(String::new()));
        player.source = Some(Source::Subsonic(Arc::new(Subsonic::new(server, auth).unwrap())));
        let songs = ["a", "b", "c"].map(|id| Song { id: id.into(), duration: Some(100), ..song("flac", 900) });
        player.play_songs(songs.into(), Some(0), &settings);
        let (token, _) = engine.loaded();
        engine.says(Event::Started(token));
        engine.at(State::Playing, token, 1000);
        assert_eq!(news(&player.tick(&settings)), 1);
        (player, engine, settings)
    }

    /// How many times a new song is announced.
    fn news(notices: &[Notice]) -> usize {
        notices.iter().filter(|n| matches!(n, Notice::NowPlaying)).count()
    }

    fn id(player: &Player) -> &str {
        player.current_song().map_or("", |s| &s.id)
    }

    /// Plays on to where the next song has been readied.
    fn nearly_over(player: &mut Player, engine: &FakeEngine, settings: &Settings) -> u64 {
        engine.at(State::Playing, engine.loaded().0, 90_000);
        player.tick(settings);
        engine.ready()
    }

    #[test]
    fn a_song_that_follows_by_itself_is_announced_once() {
        let (mut player, engine, settings) = playing();
        let next = nearly_over(&mut player, &engine, &settings);
        engine.at(State::Playing, next, 10);
        let mut heard = news(&player.tick(&settings));
        engine.says(Event::Started(next));
        heard += news(&player.tick(&settings));
        assert_eq!((heard, id(&player)), (1, "b"));
    }

    #[test]
    fn a_hand_over_during_a_queue_change_is_noticed() {
        let (mut player, engine, settings) = playing();
        let next = nearly_over(&mut player, &engine, &settings);
        engine.at(State::Playing, next, 10);
        // Something was added to the end before the player had looked.
        player.queue.add(vec![song("flac", 900)]);
        player.queue_changed();
        player.tick(&settings);
        assert_eq!(id(&player), "b");
        assert_eq!(player.queue.current().map(|e| e.song.id.as_str()), Some("b"));
        assert_eq!(engine.0.borrow().loads.len(), 1, "it carries on without starting again");
    }

    #[test]
    fn a_hand_over_to_a_song_just_removed_plays_the_one_after() {
        let (mut player, engine, settings) = playing();
        let next = nearly_over(&mut player, &engine, &settings);
        engine.at(State::Playing, next, 10);
        let removed = player.queue.entries()[1].key;
        player.queue.remove(removed);
        player.queue_changed();
        player.tick(&settings);
        assert_eq!(id(&player), "c");
        assert_eq!(engine.0.borrow().loads.len(), 2);
    }

    #[test]
    fn the_sleep_timer_holds_even_as_the_song_changes() {
        let (mut player, engine, settings) = playing();
        let next = nearly_over(&mut player, &engine, &settings);
        engine.at(State::Playing, next, 10);
        player.sleep = Sleep::EndOfSong;
        player.queue_changed();
        player.tick(&settings);
        assert_eq!(player.state(), State::Stopped);
        assert_eq!(player.queue.current().map(|e| e.song.id.as_str()), Some("b"));
    }

    #[test]
    fn a_song_that_breaks_off_is_tried_again_from_the_same_place() {
        let (mut player, engine, settings) = playing();
        engine.at(State::Playing, engine.loaded().0, 60_000);
        player.tick(&settings);
        assert!(player.scrobbled);
        engine.0.borrow_mut().status = Status::default();
        engine.says(Event::Failed(engine.loaded().0, "broke off".into()));
        let mut heard = news(&player.tick(&settings));
        assert_eq!(engine.loaded().1, 60_000);
        assert!(player.scrobbled, "it isn't recorded a second time");
        engine.says(Event::Started(engine.loaded().0));
        heard += news(&player.tick(&settings));
        assert_eq!((heard, id(&player)), (0, "a"));
    }

    #[test]
    fn without_a_sound_device_the_queue_keeps_its_place() {
        let (mut player, engine, settings) = playing();
        engine.at(State::Playing, engine.loaded().0, 60_000);
        player.tick(&settings);
        engine.0.borrow_mut().status = Status::default();
        engine.says(Event::NoOutput(engine.loaded().0, "no sound output device was found".into()));
        let notices = player.tick(&settings);
        assert!(notices.iter().any(|n| matches!(n, Notice::Error(why) if why.contains("no sound output device"))));
        assert_eq!(engine.0.borrow().loads.len(), 1, "it isn't tried again or skipped");
        assert_eq!(player.place_ms(), 60_000);
        player.toggle(&settings);
        assert_eq!((id(&player), engine.loaded().1), ("a", 60_000));
    }

    #[test]
    fn moving_to_another_device_is_the_same_listen() {
        let (mut player, engine, settings) = playing();
        engine.at(State::Paused, engine.loaded().0, 60_000);
        player.scrobbled = true;
        let other = FakeEngine::default();
        player.switch(Box::new(other.clone()), Some("Kitchen".into()), &settings);
        assert_eq!(other.loaded().1, 60_000);
        assert!(player.scrobbled && other.0.borrow().paused);
    }

    #[test]
    fn a_paused_station_stays_paused_on_another_device() {
        let (mut player, engine, settings) = playing();
        player.play_radio(RadioStation::default());
        engine.at(State::Paused, engine.loaded().0, 0);
        let other = FakeEngine::default();
        player.switch(Box::new(other.clone()), None, &settings);
        assert!(other.0.borrow().paused);
    }

    #[test]
    fn seeks_add_up_before_the_engine_has_caught_up() {
        let (mut player, engine, settings) = playing();
        engine.at(State::Playing, engine.loaded().0, 50_000);
        player.tick(&settings);
        for step in 1..=3 {
            player.seek_by(-10);
            let position = player.position_ms();
            assert!(position.abs_diff(50_000 - step * 10_000) < 500, "{step}: {position}");
        }
        engine.at(State::Playing, engine.loaded().0, 20_100);
        assert_eq!(player.position_ms(), 20_100);
        // Back at the start, Previous goes to the song before rather than starting this one again.
        player.queue.skip(true);
        player.skip(false, &settings);
        assert!(player.position_ms() < 3000);
        player.skip(false, &settings);
        assert_eq!(engine.0.borrow().loads.len(), 2);
    }

    #[test]
    fn a_seek_is_believed_once_the_engine_has_moved() {
        let seek = |from, to| Sought { from, to, at: Instant::now() };
        let ms = Duration::from_millis;
        // Not there yet, whichever way it is going and whether or not it is playing.
        assert_eq!(seek(60_000, 50_000).position(60_100, ms(100)), 50_000);
        assert_eq!(seek(60_000, 90_000).position(60_000, ms(500)), 90_000);
        // There, and playing on.
        assert_eq!(seek(60_000, 50_000).position(50_900, ms(1000)), 50_900);
        assert_eq!(seek(60_000, 90_000).position(90_900, ms(1000)), 90_900);
        // It wouldn't move.
        assert_eq!(seek(60_000, 90_000).position(63_100, ms(3100)), 63_100);
    }

    #[test]
    fn a_restored_queue_keeps_its_place_until_played() {
        let (mut player, _, _) = playing();
        player.restore(vec![song("flac", 900), song("mp3", 128)], 1, 42_000);
        player.queue.add(vec![song("flac", 900)]);
        player.queue_changed();
        assert_eq!(player.place_ms(), 42_000);
    }

    #[test]
    fn a_song_of_unknown_length_is_not_recorded_at_once() {
        let (mut player, engine, settings) = playing();
        player.play_songs(vec![Song { duration: None, ..song("flac", 900) }], None, &settings);
        engine.at(State::Playing, engine.loaded().0, 5000);
        player.tick(&settings);
        assert!(!player.scrobbled);
        engine.at(State::Playing, engine.loaded().0, SCROBBLE_AFTER_MS);
        player.tick(&settings);
        assert!(player.scrobbled);
    }

    #[test]
    fn originals_play_unless_they_cannot_or_are_over_the_limit() {
        assert_eq!(stream_options(&song("flac", 900), 0, false).format.as_deref(), Some("raw"));
        assert_eq!(stream_options(&song("opus", 96), 0, false).format.as_deref(), Some("mp3"));
        assert_eq!(stream_options(&song("flac", 900), 192, false).max_bit_rate, Some(192));
        assert_eq!(stream_options(&song("mp3", 128), 192, false).format.as_deref(), Some("raw"));
        assert_eq!(stream_options(&song("mp3", 128), 0, true).format.as_deref(), Some("mp3"));
    }

    #[test]
    fn audio_format_says_what_is_known() {
        let flac =
            Song { sampling_rate: Some(44_100), bit_depth: Some(16), channel_count: Some(2), ..song("flac", 920) };
        assert_eq!(audio_format(&flac, None), "FLAC, 44.1 kHz, 16-bit, stereo, 920 kbps");
        assert_eq!(
            audio_format(&flac, Some(192)),
            "MP3, up to 192 kbps, converted from FLAC, 44.1 kHz, 16-bit, stereo, 920 kbps"
        );
        let lossy = Song { sampling_rate: Some(48_000), bit_depth: Some(0), ..song("mp3", 128) };
        assert_eq!(audio_format(&lossy, None), "MP3, 48 kHz, 128 kbps");
        assert_eq!(audio_format(&Song::default(), None), "");
    }

    #[test]
    fn replay_gain_never_clips() {
        let mut s = song("flac", 900);
        s.replay_gain = Some(ReplayGain { track_gain: Some(12.0), track_peak: Some(0.8), ..ReplayGain::default() });
        assert!((gain(&s, ReplayGainMode::Track) - 1.25).abs() < 0.001);
        assert_eq!(gain(&s, ReplayGainMode::Off), 1.0);
    }
}
