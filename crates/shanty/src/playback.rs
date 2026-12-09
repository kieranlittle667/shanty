//! Ties the queue to the audio engine and tells the server what is being listened to.

use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use shanty_api::{
    Result, StreamOptions, Subsonic,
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

/// File types the built-in decoders play. Anything else is converted by the server.
const PLAYABLE: [&str; 12] = ["mp3", "flac", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "wav", "aiff", "aif", "mka"];
/// The bit rate asked for when converting only because the original can't be played.
const FALLBACK_BIT_RATE: u32 = 320;
/// A song counts as listened to after half of it, or this long.
const SCROBBLE_AFTER_MS: u64 = 4 * 60 * 1000;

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
    api: Option<Arc<Subsonic>>,
    current: Option<Loaded>,
    next: Option<Loaded>,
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
        Self {
            engine: local_engine(settings),
            target: None,
            local_volume: settings.volume,
            queue: Queue::default(),
            history: History::default(),
            api: None,
            current: None,
            next: None,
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
    pub fn set_server(&mut self, api: Option<Arc<Subsonic>>) {
        self.stop();
        self.queue.clear();
        self.history.clear();
        self.unsaved = false;
        self.api = api;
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
        self.report("stopped");
        self.engine.stop();
        self.current = None;
        self.next = None;
        self.engine = engine;
        self.target = target;
        match resume {
            Some((Some(key), _, position, state)) => {
                self.play_entry(key, settings, position);
                if state == State::Paused {
                    self.engine.set_paused(true);
                }
            }
            Some((None, Playing::Radio(station), ..)) => self.play_radio(station),
            _ => {}
        }
    }

    pub fn state(&self) -> State {
        self.engine.status().state
    }

    pub fn position_ms(&self) -> u64 {
        self.engine.status().position_ms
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
        let api = Arc::clone(self.api.as_ref()?);
        let options = stream_options(song, settings.max_bit_rate, convert);
        let converted = options.format.as_deref() != Some("raw");
        let converted_to = options.max_bit_rate.filter(|_| converted);
        let id = stream_id(song).to_owned();
        let open: Opener = Arc::new(move |offset| {
            let mut options = options.clone();
            options.time_offset = (offset > 0).then_some(offset);
            api.stream(&id, &options)
        });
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
        let loaded = Loaded { token, key: Some(key), what: Playing::Song(song.clone()), converted, converted_to };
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
        self.engine.load(track);
        self.current = Some(loaded);
        self.next = None;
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
        let loaded = Loaded { token, key: None, what: Playing::Radio(station), converted: true, converted_to: None };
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
        self.current = None;
        self.next = None;
        self.lyrics = None;
    }

    pub fn skip(&mut self, forwards: bool, settings: &Settings) -> bool {
        // Going back a few seconds in restarts the song first, as players usually do.
        if !forwards && self.position_ms() > 3000 && self.current_song().is_some() {
            self.engine.seek(0);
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
        self.engine.seek(position);
        if let Some(lyrics) = &mut self.lyrics {
            lyrics.2 = usize::MAX;
        }
        // The engine may have dropped what it had ready.
        self.engine.drop_preload();
        self.next = None;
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
        self.engine.drop_preload();
        self.next = None;
        self.unsaved = true;
        if self.current.as_ref().and_then(|c| c.key).is_some_and(|k| self.queue.index_of(k).is_none()) {
            self.stop();
        }
    }

    /// Changes every copy held of a song, such as when it is starred or rated.
    pub fn change_song(&mut self, id: &str, change: impl Fn(&mut Song)) {
        self.queue.change_song(id, &change);
        self.history.change_song(id, &change);
        for loaded in self.current.iter_mut().chain(&mut self.next) {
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
        let (Some(api), Some(song)) = (&self.api, self.current_song()) else {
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
        // The engine moved on to what was readied.
        if self.next.as_ref().is_some_and(|n| Some(n.token) == status.token) {
            // Repeating one song isn't playing something new.
            if self.current.as_ref().map(|c| c.key) != self.next.as_ref().map(|n| n.key) {
                self.remember();
            }
            if let Some(Loaded { token, what: Playing::Song(song), .. }) = &self.current {
                self.faded = Some((*token, loudness_key(song)));
            }
            self.current = self.next.take();
            if let Some(key) = self.current.as_ref().and_then(|c| c.key) {
                self.queue.select(key);
            }
            self.scrobbled = false;
            self.lyrics = None;
            self.unsaved = true;
            self.started(settings, &mut notices);
        }
        if status.state == State::Playing {
            self.progress(status.position_ms, settings, &mut notices);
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

    fn started(&mut self, settings: &Settings, notices: &mut Vec<Notice>) {
        self.failures = 0;
        if let (Some(api), Some(song)) = (&self.api, self.current_song())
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
        if !self.scrobbled && position >= SCROBBLE_AFTER_MS.min(length / 2).max(1000) {
            self.scrobbled = true;
            if let (Some(api), true) = (&self.api, settings.scrobble) {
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
            Event::Ended(token) if is_current(token, &self.current) => {
                self.report("stopped");
                if self.sleep == Sleep::EndOfSong {
                    self.sleep = Sleep::Off;
                    // Line up the following song, ready for the user to carry on.
                    self.queue.skip(true);
                    self.remember();
                    self.engine.stop();
                    self.current = None;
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
                        self.current = None;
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
            Event::Failed(token, why) => {
                // The engine only reports a song it has reached, so a failure of the one readied
                // means it has already moved on to it.
                if self.next.as_ref().is_some_and(|n| n.token == token) {
                    self.remember();
                    self.current = self.next.take();
                    if let Some(key) = self.current.as_ref().and_then(|c| c.key) {
                        self.queue.select(key);
                    }
                }
                if is_current(token, &self.current) {
                    self.failed(&why, settings, notices);
                }
            }
            Event::NoResponse(token) if is_current(token, &self.current) => {
                self.engine.stop();
                let player = self.target.as_deref().unwrap_or("The player");
                let title = self.current.as_ref().map(|c| c.what.title()).unwrap_or_default();
                notices.push(Notice::Error(format!("{player} didn't respond. Press Play to try {title} again.")));
                // The queue stays where it is. A station is kept, as Play takes it from here.
                if self.current.as_ref().is_some_and(|c| c.key.is_some()) {
                    self.current = None;
                }
                notices.push(Notice::Queue);
            }
            Event::Measured(token, loudness) => {
                let held = [&self.current, &self.next].into_iter().flatten().find(|l| l.token == token);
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
            Event::Started(_) | Event::Ended(_) | Event::NoResponse(_) => {}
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
            if let Some((track, retry)) = self.track_for(key, &song, settings, 0, true) {
                self.begin(track, retry);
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
        notices.push(Notice::Queue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shanty_api::models::ReplayGain;

    fn song(suffix: &str, bit_rate: i64) -> Song {
        Song { suffix: suffix.into(), bit_rate: Some(bit_rate), ..Song::default() }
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
