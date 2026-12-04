//! The audio engine: one thread that owns the output device, one that downloads and one that
//! decodes for each loaded song. The device callback never waits on any of them.

pub mod buffer;
pub mod decode;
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

use source::Handle;

/// Gets a song's audio, starting this many seconds in. The offset is only used to move about in
/// a stream that can't be sought, by asking the server to start later.
pub type Opener = Arc<dyn Fn(u64) -> shanty_api::Result<MediaResponse> + Send + Sync>;

#[derive(Clone)]
pub struct Track {
    /// The caller's name for this load, echoed in events.
    pub token: u64,
    pub open: Opener,
    /// Applied to every sample, for ReplayGain.
    pub gain: f32,
    /// An endless stream, such as a radio station.
    pub live: bool,
    /// Whether the server can start the stream part way through.
    pub server_seek: bool,
    /// Where to start.
    pub start_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A song began to be heard.
    Started(u64),
    /// A song finished and nothing was queued behind it.
    Ended(u64),
    Failed(u64, String),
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
    pub fn new(volume: u8, device: &str) -> Self {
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
                paused: false,
                current: None,
                next: None,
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
}

struct Output {
    // The player must go before the device it plays on.
    player: Player,
    sink: MixerDeviceSink,
}

struct Worker {
    commands: Sender<Command>,
    events: Sender<Event>,
    status: Arc<Mutex<Status>>,
    output: Option<Output>,
    device: String,
    volume: u8,
    paused: bool,
    current: Option<Loaded>,
    next: Option<Loaded>,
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
            let player = Player::connect_new(sink.mixer());
            player.set_volume(amplitude(self.volume));
            self.output = Some(Output { player, sink });
        }
        self.output.as_ref().ok_or_else(|| "no sound output".to_owned())
    }

    fn start(&mut self, track: Track, position_ms: u64) -> Option<Loaded> {
        let by_server = track.server_seek && position_ms > 0;
        let offset_ms = if by_server { position_ms / 1000 * 1000 } else { 0 };
        let seek_to = if by_server || track.live { 0 } else { position_ms };
        let (source, handle) = source::new(Arc::clone(&track.open), offset_ms / 1000, seek_to, track.gain, track.live);
        match self.open_output() {
            Ok(output) => output.player.append(source),
            Err(why) => {
                self.emit(Event::Failed(track.token, why));
                return None;
            }
        }
        Some(Loaded { track, handle, offset_ms, announced: false })
    }

    /// Throws away what is queued on the device.
    fn clear(&mut self) {
        // A fresh player, rather than `Player::clear`: that one waits for the device, and can go
        // on to skip a source appended afterwards if an old one ends by itself meanwhile.
        if let Some(output) = &mut self.output {
            let player = Player::connect_new(output.sink.mixer());
            player.set_volume(amplitude(self.volume));
            output.player = player;
        }
        for loaded in [self.current.take(), self.next.take()].into_iter().flatten() {
            loaded.handle.cancel();
        }
    }

    fn load(&mut self, track: Track, position_ms: u64) {
        self.clear();
        self.current = self.start(track, position_ms);
        if let Some(output) = &self.output {
            if self.paused {
                output.player.pause();
            } else {
                output.player.play();
            }
        }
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
        let Some(current) = &mut self.current else {
            return;
        };
        if current.track.live {
            return;
        }
        if current.handle.seekable() {
            current.offset_ms = 0;
            current.handle.seek(position_ms);
        } else if current.track.server_seek {
            let track = current.track.clone();
            let next = self.next.as_ref().map(|n| n.track.clone());
            self.load(track, position_ms);
            if let Some(current) = &mut self.current {
                current.announced = true;
            }
            if let Some(next) = next {
                self.next = self.start(next, 0);
            }
        } else if position_ms > Self::position_of(current) {
            // Forwards through a stream that can't be sought: decode and discard.
            current.handle.seek(position_ms.saturating_sub(current.offset_ms));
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
                    self.next = self.start(track, 0);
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
                if let Some(output) = &self.output {
                    if paused {
                        output.player.pause();
                    } else {
                        output.player.play();
                    }
                }
            }
            Command::Stop => self.stop(),
            Command::Seek(position) => self.seek(position),
            Command::Volume(volume) => {
                self.volume = volume;
                if let Some(output) = &self.output {
                    output.player.set_volume(amplitude(volume));
                }
            }
            Command::Device(name) => {
                self.device = name;
                self.reopen();
            }
            Command::DeviceFailed(why) => {
                if self.output.is_some() {
                    self.paused = true;
                    self.reopen();
                    self.emit(Event::DeviceLost(why));
                }
            }
            Command::Quit => {}
        }
    }

    /// Moves playback to a freshly opened device, keeping the place.
    fn reopen(&mut self) {
        let current = self.current.as_ref().map(|c| (c.track.clone(), Self::position_of(c)));
        let next = self.next.as_ref().map(|n| n.track.clone());
        self.clear();
        self.output = None;
        if let Some((track, position)) = current {
            self.load(track, position);
            if let Some(current) = &mut self.current {
                current.announced = true;
            }
            if let Some(next) = next {
                self.next = self.start(next, 0);
            }
        }
    }

    /// Notices songs starting, finishing and failing.
    fn watch(&mut self) {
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
    use super::*;

    #[test]
    fn volume_curve_covers_silence_to_full() {
        assert_eq!(amplitude(0), 0.0);
        assert_eq!(amplitude(100), 1.0);
        assert!(amplitude(50) < 0.2);
    }
}
