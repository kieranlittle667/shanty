//! Playing on another device: the same job as [`Engine`](super::Engine), done by a UPnP or DLNA
//! player on the network. This computer serves it each song and tells it what to do.
//!
//! The player does its own decoding, so ReplayGain and the output device setting don't apply, and
//! the volume is the player's own.

use std::{
    io,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use shanty_upnp::{Body, Metadata, Open, Relay, Renderer, TransportState, mime_for, stream_type};

use super::{Event, Playback, State, Status, Track};

/// How often the player is asked where it is, and how often while it is starting.
const POLL: Duration = Duration::from_millis(1000);
const POLL_STARTING: Duration = Duration::from_millis(350);
/// How long after fetching a song a player may take to begin before it is said it won't.
const START_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 8 });
/// How long to wait for a player to ask for a song at all. One in standby takes a while to wake.
const WAKE_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 30 });
/// How often a player that hasn't asked is told to play again.
const PLAY_AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 6 });
/// Failed polls in a row before the player is considered lost.
const LOST_AFTER: u32 = 3;
/// A player that stops further than this from the end of a song was stopped by someone, not by
/// reaching the end.
const END_MARGIN_MS: u64 = 10_000;
/// How long after pausing a player may still say it is playing.
const PAUSE_SETTLES: Duration = Duration::from_secs(3);
/// The longest closing waits for the player to be told to stop.
const SHUTDOWN_PATIENCE: Duration = Duration::from_secs(3);

enum Command {
    Load(Track),
    Preload(Track),
    DropPreload,
    Pause(bool),
    Stop,
    Seek(u64),
    Volume(u8),
    Quit,
}

/// A handle on the thread talking to the player. Dropping it stops the player.
pub struct RemoteEngine {
    commands: Sender<Command>,
    events: Mutex<Receiver<Event>>,
    /// Hears when the thread has finished.
    finished: Mutex<Receiver<()>>,
    status: Arc<Mutex<Status>>,
    name: String,
    volume: Option<u8>,
}

impl RemoteEngine {
    /// Gets ready to play on `renderer`. Nothing is sent to it until a song is loaded.
    pub fn connect(renderer: Renderer) -> Result<Self, String> {
        let relay = Relay::start(renderer.address)
            .map_err(|e| format!("couldn't start serving songs to the player on this network: {e}"))?;
        let (commands, received) = mpsc::channel();
        let (events_out, events) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let (name, volume) = (renderer.name.clone(), renderer.volume());
        let worker = Worker {
            renderer,
            relay,
            events: events_out,
            status: Arc::clone(&status),
            current: None,
            next: None,
            paused: false,
            paused_at: Instant::now(),
            heard_ms: 0,
            interrupted: None,
            lost: 0,
            reported_lost: false,
            no_next: false,
        };
        let (done, finished) = mpsc::channel();
        thread::Builder::new()
            .name("remote".into())
            .spawn(move || {
                worker.run(&received);
                let _ = done.send(());
            })
            .map_err(|e| format!("couldn't start talking to the player: {e}"))?;
        Ok(Self { commands, events: Mutex::new(events), finished: Mutex::new(finished), status, name, volume })
    }

    /// What the player calls itself.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The player's volume when connected, from 0 to 100, if it says.
    pub fn initial_volume(&self) -> Option<u8> {
        self.volume
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::error!("the remote player thread has stopped");
        }
    }
}

impl Drop for RemoteEngine {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
    }
}

impl Playback for RemoteEngine {
    fn load(&self, track: Track) {
        self.send(Command::Load(track));
    }

    fn preload(&self, track: Track) {
        self.send(Command::Preload(track));
    }

    fn drop_preload(&self) {
        self.send(Command::DropPreload);
    }

    fn set_paused(&self, paused: bool) {
        self.send(Command::Pause(paused));
    }

    fn stop(&self) {
        self.send(Command::Stop);
    }

    fn seek(&self, position_ms: u64) {
        self.send(Command::Seek(position_ms));
    }

    fn set_volume(&self, volume: u8) {
        self.send(Command::Volume(volume));
    }

    fn set_crossfade(&self, _ms: u64) {}

    fn set_device(&self, _name: &str) {}

    fn shutdown(&self) {
        self.send(Command::Quit);
        let finished = self.finished.lock().unwrap_or_else(PoisonError::into_inner);
        if finished.recv_timeout(SHUTDOWN_PATIENCE).is_err() {
            tracing::warn!("the player didn't stop in time");
        }
    }

    fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner).try_iter().collect()
    }
}

/// A song given to the player.
struct Item {
    track: Track,
    url: String,
    /// The part of the address that names it, which the player may hand back in a different form.
    key: String,
    /// Where in the song what is served begins, when the server was asked to start part way in.
    offset_ms: u64,
    announced: bool,
    seen_playing: bool,
    since: Instant,
    /// When the player was seen to have asked for the audio.
    asked_at: Option<Instant>,
    /// When it was last told to play.
    told_at: Instant,
    /// A place to go to once it is playing.
    seek_after: Option<u64>,
}

struct Worker {
    renderer: Renderer,
    relay: Relay,
    events: Sender<Event>,
    status: Arc<Mutex<Status>>,
    current: Option<Item>,
    next: Option<Item>,
    paused: bool,
    paused_at: Instant,
    /// Where the current song had got to when the player last said.
    heard_ms: u64,
    /// Where it was when it was stopped on the player itself, waiting to be told to carry on.
    interrupted: Option<u64>,
    lost: u32,
    reported_lost: bool,
    /// The player refused a next song, so it needn't be asked again.
    no_next: bool,
}

/// What a converted stream is, and what a station is taken to send if it doesn't say.
const MP3: (&str, &str) = ("audio/mpeg", "mp3");

/// The type of a radio station's stream. A station only says once asked, so it is asked once before
/// the player is, and that answer is closed unread. Players refuse AAC or Ogg announced as MP3.
fn live_type(track: &Track) -> (&'static str, &'static str) {
    match (track.open)(0) {
        Ok(media) => stream_type(&media.content_type).unwrap_or(MP3),
        Err(error) => {
            tracing::debug!(%error, "couldn't ask the station what it sends");
            MP3
        }
    }
}

fn open_for(track: &Track, offset_s: u64) -> Open {
    let open = Arc::clone(&track.open);
    Arc::new(move || {
        let media = open(offset_s).map_err(io::Error::other)?;
        Ok(Body { reader: media.reader, length: media.content_length })
    })
}

impl Worker {
    fn run(mut self, commands: &Receiver<Command>) {
        let mut last_poll = Instant::now();
        'serving: loop {
            let mut waiting = match commands.recv_timeout(Duration::from_millis(100)) {
                Ok(command) => vec![command],
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => Vec::new(),
            };
            waiting.extend(commands.try_iter());
            // A volume being dragged sends many changes; only the latest matters.
            let last_volume = waiting.iter().rposition(|c| matches!(c, Command::Volume(_)));
            for (index, command) in waiting.into_iter().enumerate() {
                match command {
                    Command::Quit => break 'serving,
                    Command::Volume(_) if Some(index) != last_volume => continue,
                    command => self.handle(command),
                }
                // Soon, so the screen shows what happened.
                last_poll = Instant::now().checked_sub(POLL).unwrap_or_else(Instant::now);
            }
            let starting = self.current.as_ref().is_some_and(|c| !c.announced);
            if last_poll.elapsed() >= if starting { POLL_STARTING } else { POLL } {
                last_poll = Instant::now();
                self.poll();
            }
        }
        self.stop();
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// Makes a song available to the player.
    fn item(&self, track: Track, start_ms: u64) -> Result<(Item, String), String> {
        let by_server = track.server_seek && start_ms > 0;
        let offset_ms = if by_server { start_ms / 1000 * 1000 } else { 0 };
        let (content_type, extension) = if track.live {
            live_type(&track)
        } else if track.server_seek {
            MP3
        } else {
            (mime_for(&track.about.suffix), track.about.suffix.as_str())
        };
        let url = self
            .relay
            .publish(content_type, extension, open_for(&track, offset_ms / 1000))
            .map_err(|e| e.to_string())?;
        let meta = Metadata {
            title: track.about.title.clone(),
            artist: track.about.artist.clone(),
            album: track.about.album.clone(),
            content_type: content_type.to_owned(),
            duration_ms: track.duration_ms,
        };
        let didl = meta.didl(&url);
        let key = url.rsplit('/').next().unwrap_or_default().split('.').next().unwrap_or_default().to_owned();
        let seek_after = (!by_server && !track.live && start_ms > 0).then_some(start_ms);
        Ok((
            Item {
                track,
                url,
                key,
                offset_ms,
                announced: false,
                seen_playing: false,
                since: Instant::now(),
                asked_at: None,
                told_at: Instant::now(),
                seek_after,
            },
            didl,
        ))
    }

    fn drop_item(&self, item: Option<Item>) {
        if let Some(item) = item {
            self.relay.withdraw(&item.url);
        }
    }

    fn load(&mut self, track: Track, start_ms: u64, announced: bool) {
        let token = track.token;
        let result = self.item(track, start_ms).and_then(|(mut item, didl)| {
            // Stopping first stops a player that is busy from refusing the change.
            let _ = self.renderer.stop();
            self.renderer.set_uri(&item.url, &didl).map_err(|e| e.to_string())?;
            self.renderer.play().map_err(|e| e.to_string())?;
            item.announced = announced;
            Ok(item)
        });
        let old = self.current.take();
        self.drop_item(old);
        let next = self.next.take();
        self.drop_item(next);
        self.paused = false;
        self.heard_ms = start_ms;
        self.interrupted = None;
        match result {
            Ok(item) => self.current = Some(item),
            Err(why) => {
                *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Status::default();
                self.emit(Event::Failed(token, why));
            }
        }
    }

    fn preload(&mut self, track: Track) {
        if self.next.is_some()
            || self.no_next
            || self.interrupted.is_some()
            || self.current.as_ref().is_none_or(|c| c.track.live)
        {
            return;
        }
        let Ok((item, didl)) = self.item(track, 0) else {
            return;
        };
        match self.renderer.set_next_uri(&item.url, &didl) {
            Ok(()) => self.next = Some(item),
            Err(error) => {
                // Many players can't; the next song then starts once this one has ended.
                tracing::info!(%error, "the player can't be given the next song ahead");
                self.no_next = true;
                self.drop_item(Some(item));
            }
        }
    }

    fn seek(&mut self, position_ms: u64) {
        let Some(current) = &mut self.current else {
            return;
        };
        if current.track.live {
            return;
        }
        if self.interrupted.is_some() {
            let token = current.track.token;
            self.interrupted = Some(position_ms);
            self.set_status(State::Paused, token, position_ms);
            return;
        }
        if current.track.server_seek && self.paused {
            self.hold(position_ms);
        } else if current.track.server_seek {
            // Converted audio can't be skipped through, so it is asked for again from there.
            let track = current.track.clone();
            let next = self.next.as_ref().map(|n| n.track.clone());
            self.load(track, position_ms, true);
            if let Some(next) = next {
                self.preload(next);
            }
        } else if !current.seen_playing {
            // Players refuse to skip through what they haven't started.
            current.seek_after = Some(position_ms);
        } else if let Err(error) = self.renderer.seek(position_ms) {
            tracing::warn!(%error, "the player wouldn't skip");
        }
    }

    /// Pauses by stopping the player, for when it can't be paused where it is wanted. Carrying on
    /// sends the song afresh from `position_ms`.
    fn hold(&mut self, position_ms: u64) {
        let _ = self.renderer.stop();
        let next = self.next.take();
        self.drop_item(next);
        self.paused_at = Instant::now();
        self.interrupted = Some(position_ms);
        if let Some(current) = &self.current {
            self.set_status(State::Paused, current.track.token, position_ms);
        }
    }

    fn set_status(&self, state: State, token: u64, position_ms: u64) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Status { state, token: Some(token), position_ms };
    }

    fn stop(&mut self) {
        // Once someone has stopped it by hand, it may be busy with something of theirs, as may a
        // player that has been given nothing.
        let by_hand = self.interrupted.take().is_some();
        if !by_hand && self.current.is_some() {
            let _ = self.renderer.stop();
        }
        let (current, next) = (self.current.take(), self.next.take());
        self.drop_item(current);
        self.drop_item(next);
        self.paused = false;
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Status::default();
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load(track) => {
                let start = track.start_ms;
                self.no_next = false;
                self.load(track, start, false);
            }
            Command::Preload(track) => self.preload(track),
            Command::DropPreload => {
                if let Some(next) = self.next.take() {
                    self.drop_item(Some(next));
                    let _ = self.renderer.set_next_uri("", "");
                }
            }
            Command::Pause(paused) => {
                if let Some(position) = self.interrupted {
                    // A stopped player would start again from the beginning, so send the song afresh.
                    let song = self.current.as_ref().map(|c| (c.track.clone(), c.announced));
                    if !paused && let Some((track, announced)) = song {
                        self.load(track, position, announced);
                    }
                    return;
                }
                // Players refuse to pause what they haven't started.
                if paused && let Some(current) = self.current.as_ref().filter(|c| !c.seen_playing) {
                    let place = current.seek_after.unwrap_or(current.offset_ms);
                    return self.hold(place);
                }
                let result = if paused { self.renderer.pause() } else { self.renderer.play() };
                match result {
                    Ok(()) => {
                        self.paused = paused;
                        self.paused_at = Instant::now();
                    }
                    Err(error) => tracing::warn!(%error, "the player wouldn't pause or resume"),
                }
            }
            Command::Stop => self.stop(),
            Command::Seek(position) => self.seek(position),
            Command::Volume(volume) => {
                if let Err(error) = self.renderer.set_volume(volume) {
                    tracing::warn!(%error, "the player wouldn't change its volume");
                }
            }
            Command::Quit => {}
        }
    }

    /// For a song the player was told to play and hasn't: waits, tells it again, or gives up.
    fn still_waiting(&mut self, token: u64) -> Option<Event> {
        let current = self.current.as_mut()?;
        if self.relay.asked(&current.url) {
            // It has the audio and still won't play, so the trouble is likely the song.
            if current.asked_at.get_or_insert_with(Instant::now).elapsed() <= START_PATIENCE {
                return None;
            }
            tracing::warn!("the player fetched the song and didn't start it");
            return Some(Event::Failed(token, "the player couldn't play this song".into()));
        }
        if current.since.elapsed() > WAKE_PATIENCE {
            tracing::warn!("the player never asked for the song");
            // So that it doesn't start later, after it has been given up on.
            let _ = self.renderer.stop();
            return Some(Event::NoResponse(token));
        }
        if !self.paused && current.told_at.elapsed() >= PLAY_AGAIN {
            current.told_at = Instant::now();
            if let Err(error) = self.renderer.play() {
                tracing::info!(%error, "the player isn't ready to play yet");
            }
        }
        None
    }

    /// Asks the player where it is, and notices songs starting, ending and moving on.
    fn poll(&mut self) {
        if self.current.is_none() {
            return;
        }
        let state = match self.renderer.state() {
            Ok(state) => {
                self.lost = 0;
                self.reported_lost = false;
                state
            }
            Err(error) => {
                self.lost += 1;
                if self.lost >= LOST_AFTER && !self.reported_lost {
                    self.reported_lost = true;
                    self.paused = true;
                    self.paused_at = Instant::now();
                    self.emit(Event::DeviceLost(error.to_string()));
                }
                return;
            }
        };
        let position = self.renderer.position().ok();
        // The player moved on by itself to the song it was given ahead.
        if let (Some(position), Some(next)) = (&position, &self.next)
            && position.uri.contains(&next.key)
            && self.current.as_ref().is_some_and(|c| !position.uri.contains(&c.key))
        {
            let old = self.current.take();
            self.drop_item(old);
            self.current = self.next.take();
            self.heard_ms = 0;
            if let Some(current) = &mut self.current {
                current.seen_playing = true;
                current.since = Instant::now();
            }
        }
        let Some(current) = &self.current else {
            return;
        };
        let token = current.track.token;
        // Someone else may have sent the player something of their own.
        let ours = position.as_ref().is_none_or(|p| p.uri.is_empty() || p.uri.contains(&current.key));
        if ours
            && matches!(state, TransportState::Playing | TransportState::Paused)
            && current.seen_playing
            && let Some(at) = position.as_ref().and_then(|p| p.position_ms)
        {
            self.heard_ms = at + current.offset_ms;
        }
        // Pressing play on the player itself carries on, here as well as there. One just told to
        // pause or stop may say it is playing for a little longer.
        if state == TransportState::Playing && ours && self.paused_at.elapsed() > PAUSE_SETTLES {
            self.interrupted = None;
            self.paused = false;
        }
        if let Some(at) = self.interrupted {
            self.set_status(State::Paused, token, at);
            return;
        }
        let cut_short = !current.track.live
            && self.heard_ms > 0
            && current.track.duration_ms.is_some_and(|length| self.heard_ms + END_MARGIN_MS < length);
        let Some(snapshot) = self.current.as_mut().map(|current| {
            if state == TransportState::Playing {
                current.seen_playing = true;
            }
            (current.seen_playing, current.seek_after.take_if(|_| state == TransportState::Playing))
        }) else {
            return;
        };
        let (seen_playing, seek_to) = snapshot;
        if let Some(to) = seek_to
            && let Err(error) = self.renderer.seek(to)
        {
            tracing::warn!(%error, "the player wouldn't start part way in");
        }
        if state == TransportState::Playing && self.current.as_ref().is_some_and(|c| !c.announced) {
            if let Some(current) = &mut self.current {
                current.announced = true;
                if current.since.elapsed() > START_PATIENCE {
                    tracing::warn!(seconds = current.since.elapsed().as_secs(), "the player was slow to start");
                }
            }
            self.emit(Event::Started(token));
        }
        // Stopped part way through: leave it be, rather than moving on to the next song.
        if state == TransportState::Stopped && seen_playing && cut_short {
            let next = self.next.take();
            self.drop_item(next);
            self.interrupted = Some(self.heard_ms);
            self.set_status(State::Paused, token, self.heard_ms);
            return;
        }
        let over = match state {
            TransportState::Stopped if seen_playing => Some(Event::Ended(token)),
            TransportState::Stopped => self.still_waiting(token),
            _ => None,
        };
        if let Some(event) = over {
            let (finished, next) = (self.current.take(), self.next.take());
            self.drop_item(finished);
            self.drop_item(next);
            *self.status.lock().unwrap_or_else(PoisonError::into_inner) = Status::default();
            self.emit(event);
            return;
        }
        let offset_ms = self.current.as_ref().map_or(0, |c| c.offset_ms);
        // Until this song is playing, the player's position is still that of what came before.
        let heard = if seen_playing { position.and_then(|p| p.position_ms).unwrap_or(0) } else { 0 };
        let waiting = !seen_playing || state == TransportState::Transitioning;
        let status = Status {
            state: if self.paused || state == TransportState::Paused {
                State::Paused
            } else if waiting {
                State::Buffering
            } else {
                State::Playing
            },
            token: Some(token),
            position_ms: heard + offset_ms,
        };
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
}

#[cfg(test)]
mod tests {
    use shanty_upnp::fake::{Config, Fake};

    use super::*;
    use crate::audio::{About, source::tests::tone};

    fn track(token: u64) -> Track {
        Track {
            token,
            open: tone(1),
            gain: 1.0,
            level: None,
            live: false,
            server_seek: false,
            start_ms: 0,
            duration_ms: Some(1500),
            about: About { title: "Tone".into(), artist: "A".into(), album: "B".into(), suffix: "wav".into() },
        }
    }

    fn engine(config: Config) -> (RemoteEngine, Fake) {
        let fake = Fake::start(config);
        let renderer = Renderer::from_location(&fake.location).unwrap();
        (RemoteEngine::connect(renderer).unwrap(), fake)
    }

    fn collect(engine: &RemoteEngine, until: impl Fn(&[Event], &Status) -> bool) -> Vec<Event> {
        let mut seen = Vec::new();
        for _ in 0..200 {
            seen.extend(engine.events());
            if until(&seen, &engine.status()) {
                return seen;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out; saw {seen:?}");
    }

    #[test]
    fn closing_stops_the_player_before_returning() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 30_000 });
        engine.load(track(1));
        engine.stop();
        engine.load(track(2));
        engine.shutdown();
        assert_eq!(fake.calls().last().map(String::as_str), Some("Stop"));
    }

    #[test]
    fn a_station_is_announced_as_what_it_sends() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 30_000 });
        let wav = tone(1);
        let open: crate::audio::Opener = Arc::new(move |offset| {
            let mut media = wav(offset)?;
            media.content_type = "audio/aacp".into();
            media.content_length = None;
            Ok(media)
        });
        engine.load(Track { live: true, duration_ms: None, open, ..track(1) });
        collect(&engine, |seen, _| seen.contains(&Event::Started(1)));
        engine.shutdown();
        let fetched = fake.fetched();
        assert!(fetched.iter().all(|(address, _)| address.ends_with(".aac")), "{fetched:?}");
    }

    #[test]
    fn a_player_given_nothing_is_not_stopped() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 1500 });
        engine.stop();
        engine.shutdown();
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    }

    #[test]
    fn plays_a_song_on_the_player_and_reports_its_end() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 1500 });
        assert_eq!(engine.initial_volume(), Some(30));
        engine.load(track(1));
        let seen = collect(&engine, |seen, _| seen.contains(&Event::Ended(1)));
        let started = seen.iter().position(|e| *e == Event::Started(1)).expect("started");
        assert!(started < seen.iter().position(|e| *e == Event::Ended(1)).unwrap());
        // The song went through the relay to the player whole.
        let expected = crate::audio::source::tests::wav(1).len() as u64;
        assert!(fake.fetched().iter().all(|(_, bytes)| *bytes == expected), "{:?}", fake.fetched());
        assert_eq!(engine.status().state, State::Stopped);
    }

    #[test]
    fn a_player_waking_from_standby_is_told_again_not_given_up_on() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 30_000 });
        fake.sleep_through(3);
        engine.load(long_track());
        let seen = collect(&engine, |seen, _| seen.contains(&Event::Started(1)));
        assert_eq!(seen, vec![Event::Started(1)]);
        assert_eq!(fake.calls().iter().filter(|c| c.starts_with("SetAVTransportURI")).count(), 1);
    }

    #[test]
    fn a_player_that_never_asks_for_the_song_is_not_blamed_on_the_song() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 30_000 });
        fake.sleep_through(u32::MAX);
        engine.load(long_track());
        let seen = collect(&engine, |seen, _| !seen.is_empty());
        assert_eq!(seen, vec![Event::NoResponse(1)]);
    }

    #[test]
    fn a_song_fetched_and_not_played_fails() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 30_000 });
        fake.refuse_audio();
        engine.load(long_track());
        let seen = collect(&engine, |seen, _| !seen.is_empty());
        assert!(matches!(seen[..], [Event::Failed(1, _)]), "{seen:?}");
    }

    #[test]
    fn a_song_readied_ahead_takes_over_without_the_first_ending() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 1500 });
        engine.load(track(1));
        engine.preload(track(2));
        let seen = collect(&engine, |seen, _| seen.contains(&Event::Ended(2)));
        assert!(seen.contains(&Event::Started(2)));
        assert!(!seen.contains(&Event::Ended(1)), "{seen:?}");
        assert!(fake.calls().contains(&"SetNextAVTransportURI".to_owned()));
    }

    #[test]
    fn a_player_that_cant_take_a_next_song_ends_the_first_and_leaves_the_next_to_the_caller() {
        let (engine, _fake) = engine(Config { supports_next: false, play_ms: 1500 });
        engine.load(track(1));
        engine.preload(track(2));
        let seen = collect(&engine, |seen, _| seen.contains(&Event::Ended(1)));
        assert!(!seen.contains(&Event::Started(2)));
    }

    fn long_track() -> Track {
        Track { duration_ms: Some(60_000), ..track(1) }
    }

    #[test]
    fn stopping_on_the_player_waits_instead_of_moving_on() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 60_000 });
        engine.load(long_track());
        collect(&engine, |_, status| status.state == State::Playing && status.position_ms >= 1000);
        fake.stop_by_hand();
        collect(&engine, |_, status| status.state == State::Paused);
        thread::sleep(Duration::from_millis(2500));
        assert!(!engine.events().contains(&Event::Ended(1)));
        assert!(engine.status().position_ms >= 1000);
        engine.set_paused(false);
        collect(&engine, |_, status| status.state == State::Playing);
        assert_eq!(fake.calls().iter().filter(|c| c.starts_with("SetAVTransportURI")).count(), 2);
    }

    #[test]
    fn moving_a_paused_converted_song_leaves_it_paused() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 60_000 });
        engine.load(Track { server_seek: true, ..long_track() });
        collect(&engine, |_, status| status.state == State::Playing);
        engine.set_paused(true);
        collect(&engine, |_, status| status.state == State::Paused);
        engine.seek(30_000);
        collect(&engine, |_, status| status.state == State::Paused && status.position_ms == 30_000);
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(engine.status().state, State::Paused);
        assert_eq!(fake.calls().iter().filter(|c| *c == "Play").count(), 1, "{:?}", fake.calls());
        engine.set_paused(false);
        collect(&engine, |_, status| status.state == State::Playing && status.position_ms >= 30_000);
    }

    #[test]
    fn a_song_paused_before_it_starts_waits() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 60_000 });
        engine.load(Track { start_ms: 20_000, ..long_track() });
        engine.set_paused(true);
        collect(&engine, |_, status| status.state == State::Paused);
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(engine.status().position_ms, 20_000);
        assert_eq!(fake.calls().last().map(String::as_str), Some("Stop"));
        engine.set_paused(false);
        let seen = collect(&engine, |_, status| status.state == State::Playing && status.position_ms >= 20_000);
        assert_eq!(seen, vec![Event::Started(1)]);
    }

    #[test]
    fn pausing_and_playing_on_the_player_is_followed() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 60_000 });
        engine.load(long_track());
        collect(&engine, |_, status| status.state == State::Playing);
        fake.pause_by_hand();
        collect(&engine, |_, status| status.state == State::Paused);
        fake.play_by_hand();
        collect(&engine, |_, status| status.state == State::Playing);
        // Paused here, then started again on the player.
        engine.set_paused(true);
        collect(&engine, |_, status| status.state == State::Paused);
        fake.play_by_hand();
        collect(&engine, |_, status| status.state == State::Playing);
    }

    #[test]
    fn pausing_seeking_and_volume_reach_the_player() {
        let (engine, fake) = engine(Config { supports_next: true, play_ms: 20_000 });
        engine.load(track(1));
        collect(&engine, |_, status| status.state == State::Playing);
        engine.set_paused(true);
        collect(&engine, |_, status| status.state == State::Paused);
        engine.seek(5000);
        engine.set_volume(40);
        engine.set_paused(false);
        collect(&engine, |_, status| status.state == State::Playing && status.position_ms >= 5000);
        engine.stop();
        thread::sleep(Duration::from_millis(300));
        let calls = fake.calls();
        for wanted in ["Pause", "Seek 0:00:05", "SetVolume 40", "Stop"] {
            assert!(calls.contains(&wanted.to_owned()), "{wanted} in {calls:?}");
        }
        assert_eq!(engine.status().state, State::Stopped);
    }
}
