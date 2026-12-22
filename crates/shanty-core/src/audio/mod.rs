//! The audio engine: one thread that owns the output device, one that downloads and one that
//! decodes for each loaded song. The device callback never waits on any of them.

pub mod buffer;
pub mod decode;
pub mod loudness;
pub mod remote;
mod source;

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use rodio::{
    DeviceSinkBuilder, MixerDeviceSink, Player,
    cpal::{
        self,
        traits::{DeviceTrait, HostTrait},
    },
};
use shanty_api::MediaResponse;

use loudness::{Level, Loudness};
use source::Handle;

/// Gets a song's audio, starting this many seconds in. The offset is only used to move about in
/// a stream that can't be sought, by asking the server to start later.
pub type Opener = Arc<dyn Fn(u64) -> shanty_api::Result<MediaResponse> + Send + Sync>;

/// What to tell another device about a song, which plays it itself.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// The file ending, such as `flac`.
    pub suffix: String,
}

#[derive(Clone)]
pub struct Track {
    /// The caller's name for this load, echoed in events.
    pub token: u64,
    pub open: Opener,
    /// Applied to every sample, for ReplayGain.
    pub gain: f32,
    /// Bring the song to a set loudness. The song is measured first if it hasn't been.
    pub level: Option<Level>,
    /// An endless stream, such as a radio station.
    pub live: bool,
    /// Whether the server can start the stream part way through.
    pub server_seek: bool,
    /// Where to start.
    pub start_ms: u64,
    /// How long the song is, if known. Without it the engine can't tell when to crossfade.
    pub duration_ms: Option<u64>,
    /// For devices that play it themselves; the local engine doesn't use it.
    pub about: About,
}

/// Something that plays songs: this computer's sound output, or another device.
pub trait Playback {
    /// Plays this now, in place of anything else.
    fn load(&self, track: Track);
    /// Has this ready to follow the current song without a gap.
    fn preload(&self, track: Track);
    fn drop_preload(&self);
    fn set_paused(&self, paused: bool);
    fn stop(&self);
    fn seek(&self, position_ms: u64);
    fn set_volume(&self, volume: u8);
    fn set_crossfade(&self, ms: u64);
    /// An empty name is the system's default device.
    fn set_device(&self, name: &str);
    fn status(&self) -> Status;
    /// What has happened since last asked.
    fn events(&self) -> Vec<Event>;
    /// Called as Shanty closes. Returns once anything that would carry on without it has stopped.
    fn shutdown(&self) {}
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A song began to be heard.
    Started(u64),
    /// A song finished and nothing was queued behind it.
    Ended(u64),
    Failed(u64, String),
    /// There is no sound device to play the song on, so there is nothing wrong with the song.
    NoOutput(u64, String),
    /// A network player never asked for the song, so there is nothing wrong with the song.
    NoResponse(u64),
    /// A song was measured, so it needn't be again.
    Measured(u64, Loudness),
    /// The output device stopped working.
    DeviceLost(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    Buffering,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub state: State,
    pub token: Option<u64>,
    pub position_ms: u64,
}

enum Command {
    Load(Track),
    Preload(Track),
    DropPreload,
    Pause(bool),
    Stop,
    Seek(u64),
    Volume(u8),
    Crossfade(u64),
    Device(String),
    DeviceFailed(String),
    Quit,
}

/// A handle on the engine thread. Dropping it stops playback.
pub struct Engine {
    commands: Sender<Command>,
    events: Mutex<Receiver<Event>>,
    status: Arc<Mutex<Status>>,
}

/// The names of the output devices.
pub fn output_devices() -> Vec<String> {
    let Ok(devices) = cpal::default_host().output_devices() else {
        return Vec::new();
    };
    devices.filter_map(|d| device_name(&d)).collect()
}

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_owned())
}

/// A perceived loudness curve for a 0 to 100 volume.
fn amplitude(volume: u8) -> f32 {
    (f32::from(volume.min(100)) / 100.0).powi(3)
}

impl Engine {
    pub fn new(volume: u8, device: &str, crossfade_ms: u64) -> Self {
        let (commands, received) = mpsc::channel();
        let (events_out, events) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = Arc::clone(&status);
        let own = commands.clone();
        let device = device.to_owned();
        let spawned = thread::Builder::new().name("audio".into()).spawn(move || {
            Worker {
                commands: own,
                events: events_out,
                status: shared,
                output: None,
                device,
                volume,
                crossfade_ms,
                paused: false,
                current: None,
                next: None,
                fading: None,
            }
            .run(&received);
        });
        if let Err(error) = spawned {
            tracing::error!(%error, "couldn't start the audio thread");
        }
        Self { commands, events: Mutex::new(events), status }
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            tracing::error!("the audio thread has stopped");
        }
    }

    /// Plays this now, in place of anything else.
    pub fn load(&self, track: Track) {
        self.send(Command::Load(track));
    }

    /// Has this ready to follow the current song without a gap.
    pub fn preload(&self, track: Track) {
        self.send(Command::Preload(track));
    }

    pub fn drop_preload(&self) {
        self.send(Command::DropPreload);
    }

    pub fn set_paused(&self, paused: bool) {
        self.send(Command::Pause(paused));
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    pub fn seek(&self, position_ms: u64) {
        self.send(Command::Seek(position_ms));
    }

    pub fn set_volume(&self, volume: u8) {
        self.send(Command::Volume(volume));
    }

    /// How long songs overlap at a change; zero plays them one straight after another.
    pub fn set_crossfade(&self, ms: u64) {
        self.send(Command::Crossfade(ms));
    }

    /// An empty name is the system's default device.
    pub fn set_device(&self, name: &str) {
        self.send(Command::Device(name.to_owned()));
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// What has happened since last asked.
    pub fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner).try_iter().collect()
    }
}

impl Playback for Engine {
    fn load(&self, track: Track) {
        Self::load(self, track);
    }

    fn preload(&self, track: Track) {
        Self::preload(self, track);
    }

    fn drop_preload(&self) {
        Self::drop_preload(self);
    }

    fn set_paused(&self, paused: bool) {
        Self::set_paused(self, paused);
    }

    fn stop(&self) {
        Self::stop(self);
    }

    fn seek(&self, position_ms: u64) {
        Self::seek(self, position_ms);
    }

    fn set_volume(&self, volume: u8) {
        Self::set_volume(self, volume);
    }

    fn set_crossfade(&self, ms: u64) {
        Self::set_crossfade(self, ms);
    }

    fn set_device(&self, name: &str) {
        Self::set_device(self, name);
    }

    fn status(&self) -> Status {
        Self::status(self)
    }

    fn events(&self) -> Vec<Event> {
        Self::events(self)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
    }
}

struct Loaded {
    track: Track,
    handle: Handle,
    /// Where the stream the decoder is reading began.
    offset_ms: u64,
    announced: bool,
    /// The queue on the device this song plays from. Songs that follow each other without a
    /// crossfade share one, which is what makes them gapless; a song to be crossfaded into waits
    /// paused on a player of its own.
    player: Arc<Player>,
}

struct Output {
    // The players must go before the device they play on.
    player: Arc<Player>,
    sink: MixerDeviceSink,
}

struct Worker {
    commands: Sender<Command>,
    events: Sender<Event>,
    status: Arc<Mutex<Status>>,
    output: Option<Output>,
    device: String,
    volume: u8,
    crossfade_ms: u64,
    paused: bool,
    current: Option<Loaded>,
    next: Option<Loaded>,
    /// A song fading out under the current one, and where in it the fade ends.
    fading: Option<(Loaded, u64)>,
}

/// How to get to another place in a song.
#[derive(Debug, PartialEq, Eq)]
enum SeekBy {
    /// Move within the stream, to this far from where it begins.
    Stream(u64),
    /// Ask the server for a new stream that begins there.
    Server,
    Nothing,
}

/// What is known of whether a stream can be sought.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Anywhere,
    Forwards,
    /// Nothing yet, but none of it has been decoded either.
    Connecting,
}

/// How to get to `to` in a song now at `now`, in a stream that began `offset` into it.
fn seek_by(reach: Reach, by_server: bool, offset: u64, now: u64, to: u64) -> SeekBy {
    match to.checked_sub(offset) {
        Some(place) if reach == Reach::Anywhere => SeekBy::Stream(place),
        _ if by_server => SeekBy::Server,
        // Through a stream that can't be sought: decode and discard.
        Some(place) if to > now || reach == Reach::Connecting => SeekBy::Stream(place),
        _ => SeekBy::Nothing,
    }
}

impl Worker {
    fn run(mut self, commands: &Receiver<Command>) {
        loop {
            match commands.recv_timeout(Duration::from_millis(50)) {
                Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.watch();
        }
        self.stop();
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn open_output(&mut self) -> Result<&Output, String> {
        if self.output.is_none() {
            let host = cpal::default_host();
            let chosen = (!self.device.is_empty())
                .then(|| host.output_devices().ok()?.find(|d| device_name(d).as_deref() == Some(self.device.as_str())))
                .flatten();
            let device = chosen.or_else(|| host.default_output_device()).ok_or("no sound output device was found")?;
            let failures = self.commands.clone();
            let reported = Arc::new(AtomicBool::new(false));
            let mut sink = DeviceSinkBuilder::from_device(device)
                .map_err(|e| format!("couldn't use the sound device: {e}"))?
                .with_error_callback(move |error: cpal::Error| {
                    let text = error.to_string();
                    tracing::warn!(error = %text, "sound device error");
                    // Underruns are passing; only the first loss of the device matters.
                    if !text.to_lowercase().contains("underrun") && !reported.swap(true, Ordering::Relaxed) {
                        let _ = failures.send(Command::DeviceFailed(text));
                    }
                })
                .open_sink_or_fallback()
                .map_err(|e| format!("couldn't open the sound device: {e}"))?;
            sink.log_on_drop(false);
            let player = Arc::new(Player::connect_new(sink.mixer()));
            player.set_volume(amplitude(self.volume));
            self.output = Some(Output { player, sink });
        }
        self.output.as_ref().ok_or_else(|| "no sound output".to_owned())
    }

    /// Sets a song going. With `separate` it waits, paused, on a player of its own.
    fn start(&mut self, track: Track, position_ms: u64, separate: bool) -> Option<Loaded> {
        let by_server = track.server_seek && position_ms > 0;
        let offset_ms = if by_server { position_ms / 1000 * 1000 } else { 0 };
        let seek_to = if by_server || track.live { 0 } else { position_ms };
        let (source, handle) =
            source::new(Arc::clone(&track.open), offset_ms / 1000, seek_to, track.gain, track.live, track.level);
        let volume = amplitude(self.volume);
        let chained = self.current.as_ref().map(|c| Arc::clone(&c.player));
        let player = match self.open_output() {
            Ok(output) if separate => {
                let player = Arc::new(Player::connect_new(output.sink.mixer()));
                player.set_volume(volume);
                player.pause();
                player
            }
            Ok(output) => chained.unwrap_or_else(|| Arc::clone(&output.player)),
            Err(why) => {
                handle.cancel();
                self.emit(Event::NoOutput(track.token, why));
                return None;
            }
        };
        player.append(source);
        Some(Loaded { track, handle, offset_ms, announced: false, player })
    }

    /// Has a song ready to follow the current one, crossfaded into if that is wanted and possible.
    fn ready_next(&mut self, track: Track) -> Option<Loaded> {
        let fades = self.crossfade_ms > 0
            && !track.live
            && self.current.as_ref().is_some_and(|c| !c.track.live && c.track.duration_ms.is_some());
        self.start(track, 0, fades)
    }

    /// Pauses or resumes what is audible. A song waiting to be crossfaded into stays paused.
    fn apply_pause(&self) {
        let audible = self
            .output
            .iter()
            .map(|o| &o.player)
            .chain(self.current.iter().map(|c| &c.player))
            .chain(self.fading.iter().map(|(f, _)| &f.player));
        for player in audible {
            if self.paused {
                player.pause();
            } else {
                player.play();
            }
        }
    }

    /// Throws away what is queued on the device.
    fn clear(&mut self) {
        // A fresh player, rather than `Player::clear`: that one waits for the device, and can go
        // on to skip a source appended afterwards if an old one ends by itself meanwhile.
        if let Some(output) = &mut self.output {
            let player = Arc::new(Player::connect_new(output.sink.mixer()));
            player.set_volume(amplitude(self.volume));
            output.player = player;
        }
        let fading = self.fading.take().map(|(loaded, _)| loaded);
        for loaded in [self.current.take(), self.next.take(), fading].into_iter().flatten() {
            loaded.handle.cancel();
        }
    }

    fn load(&mut self, track: Track, position_ms: u64) {
        self.clear();
        self.current = self.start(track, position_ms, false);
        self.apply_pause();
    }

    fn stop(&mut self) {
        self.clear();
        self.paused = false;
        // Letting go of the device lets the computer sleep and other programs take it.
        self.output = None;
    }

    fn position_of(loaded: &Loaded) -> u64 {
        loaded.offset_ms + loaded.handle.position_ms()
    }

    fn seek(&mut self, position_ms: u64) {
        let Some(current) = &self.current else {
            return;
        };
        if current.track.live {
            return;
        }
        let reach = match (current.handle.connecting(), current.handle.seekable()) {
            (true, _) => Reach::Connecting,
            (false, true) => Reach::Anywhere,
            (false, false) => Reach::Forwards,
        };
        let (by_server, now) = (current.track.server_seek, Self::position_of(current));
        match seek_by(reach, by_server, current.offset_ms, now, position_ms) {
            SeekBy::Stream(place) => current.handle.seek(place),
            SeekBy::Server => {
                let (track, announced) = (current.track.clone(), current.announced);
                let next = self.next.as_ref().map(|n| n.track.clone());
                self.load(track, position_ms);
                if let Some(current) = &mut self.current {
                    current.announced = announced;
                }
                if let Some(next) = next {
                    self.next = self.ready_next(next);
                }
            }
            SeekBy::Nothing => {}
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load(track) => {
                self.paused = false;
                let start = track.start_ms;
                self.load(track, start);
            }
            Command::Preload(track) => {
                if self.next.is_none() && self.current.is_some() {
                    self.next = self.ready_next(track);
                }
            }
            Command::DropPreload => {
                if self.next.is_some() {
                    // The device queue can't drop one item, so a cancelled source ends at once.
                    if let Some(next) = self.next.take() {
                        next.handle.cancel();
                    }
                }
            }
            Command::Pause(paused) => {
                self.paused = paused;
                self.apply_pause();
            }
            Command::Stop => self.stop(),
            Command::Seek(position) => self.seek(position),
            Command::Volume(volume) => {
                self.volume = volume;
                let players = self.output.iter().map(|o| &o.player).chain(self.current.iter().map(|c| &c.player));
                let players = players.chain(self.next.iter().map(|n| &n.player));
                for player in players.chain(self.fading.iter().map(|(f, _)| &f.player)) {
                    player.set_volume(amplitude(volume));
                }
            }
            Command::Crossfade(ms) => self.crossfade_ms = ms,
            Command::Device(name) => {
                self.device = name;
                self.reopen();
            }
            Command::DeviceFailed(why) => {
                if self.output.is_some() {
                    self.paused = true;
                    let playing = self.current.is_some();
                    self.reopen();
                    // With no other device to go to, that has been reported instead.
                    if self.current.is_some() || !playing {
                        self.emit(Event::DeviceLost(why));
                    }
                }
            }
            Command::Quit => {}
        }
    }

    /// Moves playback to a freshly opened device, keeping the place.
    fn reopen(&mut self) {
        let current = self.current.as_ref().map(|c| (c.track.clone(), Self::position_of(c), c.announced));
        let next = self.next.as_ref().map(|n| n.track.clone());
        self.clear();
        self.output = None;
        if let Some((track, position, announced)) = current {
            self.load(track, position);
            if let Some(current) = &mut self.current {
                current.announced = announced;
            }
            if let Some(next) = next {
                self.next = self.ready_next(next);
            }
        }
    }

    /// Starts the song readied to follow when the current one is within a fade of its end, and
    /// ends the fade of the one before when it is over.
    fn crossfade(&mut self) {
        if let Some((old, ends)) = &self.fading
            && (old.handle.finished() || Self::position_of(old) >= *ends)
        {
            old.handle.cancel();
            self.fading = None;
        }
        if self.crossfade_ms == 0 || self.paused {
            return;
        }
        let (Some(current), Some(next)) = (&self.current, &self.next) else {
            return;
        };
        let (Some(length), true) = (current.track.duration_ms, current.announced) else {
            return;
        };
        // Waiting on a player of its own means a crossfade was planned for it.
        if Arc::ptr_eq(&current.player, &next.player) {
            return;
        }
        let mut fade = self.crossfade_ms.min(length / 2);
        if let Some(next_length) = next.track.duration_ms {
            fade = fade.min(next_length / 2);
        }
        let position = Self::position_of(current);
        if fade == 0 || position + fade < length {
            return;
        }
        let (Some(old), Some(new)) = (self.current.take(), self.next.take()) else {
            return;
        };
        old.handle.fade_out(fade);
        new.handle.fade_in(fade);
        if let Some((gone, _)) = self.fading.replace((old, position + fade)) {
            gone.handle.cancel();
        }
        self.current = Some(new);
        self.apply_pause();
    }

    /// Notices songs starting, finishing and failing.
    fn watch(&mut self) {
        self.crossfade();
        let measured: Vec<_> = self
            .current
            .iter()
            .chain(self.next.iter())
            // One fading out may only now have been heard to its end.
            .chain(self.fading.iter().map(|(f, _)| f))
            .filter_map(|loaded| loaded.handle.measured().map(|m| (loaded.track.token, m)))
            .collect();
        for (token, loudness) in measured {
            self.emit(Event::Measured(token, loudness));
        }
        if let Some(current) = &mut self.current
            && !current.announced
            && current.handle.started()
        {
            current.announced = true;
            let token = current.track.token;
            self.emit(Event::Started(token));
        }
        if let Some(current) = &self.current
            && current.handle.finished()
        {
            let token = current.track.token;
            if let Some(why) = current.handle.failure() {
                self.emit(Event::Failed(token, why));
                let next = self.next.take().map(|n| {
                    n.handle.cancel();
                    n.track
                });
                drop(next);
                self.clear();
            } else {
                self.current = self.next.take();
                if self.current.is_none() {
                    self.emit(Event::Ended(token));
                } else {
                    // One waiting for a crossfade that didn't happen starts now.
                    self.apply_pause();
                }
            }
        }
        let status = match &self.current {
            Some(current) => Status {
                state: if self.paused {
                    State::Paused
                } else if current.handle.waiting() {
                    State::Buffering
                } else {
                    State::Playing
                },
                token: Some(current.track.token),
                position_ms: Self::position_of(current),
            },
            None => Status::default(),
        };
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn tone(token: u64) -> Track {
        Track {
            token,
            open: source::tests::tone(6),
            gain: 1.0,
            level: None,
            live: false,
            server_seek: false,
            start_ms: 0,
            duration_ms: Some(6000),
            about: About::default(),
        }
    }

    /// Plays two quiet six second tones with a two second crossfade, and watches the hand over.
    #[test]
    #[ignore = "plays sound, so it needs a sound device"]
    fn the_next_song_takes_over_when_the_crossfade_begins() {
        let engine = Engine::new(5, "", 2000);
        engine.load(tone(1));
        engine.preload(tone(2));
        let started = Instant::now();
        let (mut handed_over, mut position, mut ended) = (None, 0, false);
        while started.elapsed() < Duration::from_secs(20) && !ended {
            let status = engine.status();
            if status.token == Some(2) && handed_over.is_none() {
                handed_over = Some(started.elapsed());
                position = status.position_ms;
            }
            ended = engine.events().contains(&Event::Ended(2));
            thread::sleep(Duration::from_millis(20));
        }
        let handed_over = handed_over.expect("the second song never became current").as_secs_f32();
        assert!((3.5..4.8).contains(&handed_over), "handed over at {handed_over} seconds");
        assert!(position < 1500, "the second song was already {position} ms in");
        assert!(ended, "the second song never finished");
        // Together they last the six seconds of one, then the four of the other that it overlapped.
        assert!(started.elapsed().as_secs_f32() < 11.5);
    }

    #[test]
    fn a_seek_counts_from_where_the_stream_began() {
        // A whole file.
        assert_eq!(seek_by(Reach::Anywhere, false, 0, 50_000, 10_000), SeekBy::Stream(10_000));
        // A converted copy the server had kept, sent from a minute in.
        assert_eq!(seek_by(Reach::Anywhere, true, 60_000, 65_000, 90_000), SeekBy::Stream(30_000));
        assert_eq!(seek_by(Reach::Anywhere, true, 60_000, 65_000, 10_000), SeekBy::Server);
        // One being converted now.
        assert_eq!(seek_by(Reach::Forwards, true, 60_000, 65_000, 90_000), SeekBy::Server);
        assert_eq!(seek_by(Reach::Connecting, true, 60_000, 60_000, 90_000), SeekBy::Server);
        // A stream that can neither be sought nor asked for again only goes forwards.
        assert_eq!(seek_by(Reach::Forwards, false, 0, 5000, 9000), SeekBy::Stream(9000));
        assert_eq!(seek_by(Reach::Forwards, false, 0, 5000, 1000), SeekBy::Nothing);
        // Until it is known which, either way will do.
        assert_eq!(seek_by(Reach::Connecting, false, 0, 5000, 1000), SeekBy::Stream(1000));
    }

    #[test]
    fn volume_curve_covers_silence_to_full() {
        assert_eq!(amplitude(0), 0.0);
        assert_eq!(amplitude(100), 1.0);
        assert!(amplitude(50) < 0.2);
    }
}
