//! One song as the output device sees it: samples decoded ahead on a thread of their own.

use std::{
    f32::consts::FRAC_PI_2,
    num::NonZero,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread,
    time::Duration,
};

use super::{
    Opener, buffer,
    decode::{Block, Decoder},
};

/// Blocks decoded ahead, a few seconds' worth.
const AHEAD: usize = 64;
/// Frames of silence played while waiting for data.
const GAP_FRAMES: usize = 512;

#[derive(Default)]
struct Shared {
    cancelled: AtomicBool,
    started: AtomicBool,
    finished: AtomicBool,
    waiting: AtomicBool,
    seekable: AtomicBool,
    /// Raised by each seek, so blocks decoded before it are discarded.
    generation: AtomicU64,
    seek_to: Mutex<Option<u64>>,
    /// Milliseconds at the last seek, and microseconds played since.
    base_ms: AtomicU64,
    played_us: AtomicU64,
    failure: Mutex<Option<String>>,
    /// Lengths of the fades into and out of this song, for crossfading. Zero is none.
    fade_in_ms: AtomicU64,
    fade_out_ms: AtomicU64,
    download: Mutex<Option<buffer::Control>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The engine's side of a source.
#[derive(Clone)]
pub struct Handle(Arc<Shared>);

impl Handle {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        if let Some(download) = &*lock(&self.0.download) {
            download.cancel();
        }
    }

    /// Rises from silence over this long, from when the song is first heard.
    pub fn fade_in(&self, ms: u64) {
        self.0.fade_in_ms.store(ms, Ordering::Release);
    }

    /// Falls to silence over this long, from now.
    pub fn fade_out(&self, ms: u64) {
        self.0.fade_out_ms.store(ms, Ordering::Release);
    }

    pub fn seek(&self, position_ms: u64) {
        *lock(&self.0.seek_to) = Some(position_ms);
        self.0.base_ms.store(position_ms, Ordering::Release);
        self.0.played_us.store(0, Ordering::Release);
        self.0.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn position_ms(&self) -> u64 {
        self.0.base_ms.load(Ordering::Acquire) + self.0.played_us.load(Ordering::Acquire) / 1000
    }

    pub fn started(&self) -> bool {
        self.0.started.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> bool {
        self.0.finished.load(Ordering::Acquire)
    }

    pub fn waiting(&self) -> bool {
        self.0.waiting.load(Ordering::Acquire)
    }

    pub fn seekable(&self) -> bool {
        self.0.seekable.load(Ordering::Acquire)
    }

    pub fn failure(&self) -> Option<String> {
        lock(&self.0.failure).clone()
    }
}

enum Message {
    Block(u64, Block),
    /// The decoder reached the end, in this generation.
    End(u64),
}

pub struct Source {
    shared: Arc<Shared>,
    blocks: Receiver<Message>,
    samples: Vec<f32>,
    at: usize,
    channels: u16,
    rate: u32,
    gain: f32,
    generation: u64,
    /// Whether the samples held are the silence of a gap, which don't count as played.
    silence: bool,
    ended: bool,
    frame_us_remainder: u64,
    /// Frames of the song played, which the fades are measured in.
    frames: u64,
    /// The fade's effect on the volume now.
    envelope: f32,
    /// The frame a fade out began at, and how long it lasts.
    fading_out: Option<(u64, u64)>,
}

pub fn new(open: Opener, offset_seconds: u64, seek_ms: u64, gain: f32, live: bool) -> (Source, Handle) {
    let shared = Arc::new(Shared::default());
    let (sender, blocks) = mpsc::sync_channel(AHEAD);
    if seek_ms > 0 {
        shared.base_ms.store(seek_ms, Ordering::Release);
        *lock(&shared.seek_to) = Some(seek_ms);
    }
    let decoding = Arc::clone(&shared);
    let spawned = thread::Builder::new().name("decode".into()).spawn(move || {
        if let Err(why) = decode(&decoding, &sender, &open, offset_seconds, live)
            && !decoding.cancelled.load(Ordering::Acquire)
        {
            *lock(&decoding.failure) = Some(why);
        }
        // Dropping the sender tells the source there is nothing more.
    });
    if spawned.is_err() {
        *lock(&shared.failure) = Some("couldn't start decoding".into());
    }
    let mut source = Source {
        shared: Arc::clone(&shared),
        blocks,
        samples: Vec::new(),
        at: 0,
        channels: 2,
        rate: 44_100,
        gain,
        generation: 0,
        silence: true,
        ended: false,
        frame_us_remainder: 0,
        frames: 0,
        envelope: 1.0,
        fading_out: None,
    };
    source.gap();
    (source, Handle(shared))
}

fn decode(
    shared: &Shared,
    sender: &SyncSender<Message>,
    open: &Opener,
    offset_seconds: u64,
    live: bool,
) -> Result<(), String> {
    let media = open(offset_seconds).map_err(|e| e.to_string())?;
    if shared.cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    // A server converting on the fly often can't say how long the result will be.
    let (buffer, control) = buffer::start(media.reader, media.content_length, live);
    *lock(&shared.download) = Some(control.clone());
    if shared.cancelled.load(Ordering::Acquire) {
        control.cancel();
        return Ok(());
    }
    let mut decoder = Decoder::open(buffer, &control, &media.content_type)?;
    shared.seekable.store(!live && media.content_length.is_some(), Ordering::Release);
    let mut generation = 0;
    let mut skip_until_us = None;
    let mut decoded_us = 0u64;
    let mut ended = false;
    loop {
        if shared.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let wanted = shared.generation.load(Ordering::Acquire);
        let request = lock(&shared.seek_to).take();
        if let Some(to) = request {
            generation = wanted;
            ended = false;
            if shared.seekable.load(Ordering::Acquire) {
                decoder.seek(to)?;
                skip_until_us = None;
            } else {
                skip_until_us = Some(to * 1000);
            }
        }
        if ended {
            // Stay until the source is done, since the user may still seek backwards.
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        let mut message = match decoder.next_block()? {
            Some(block) => {
                let frames = block.samples.len() as u64 / u64::from(block.channels);
                decoded_us += frames * 1_000_000 / u64::from(block.rate);
                if skip_until_us.is_some_and(|until| decoded_us < until) {
                    continue;
                }
                skip_until_us = None;
                Message::Block(generation, block)
            }
            None => {
                if control.failed() {
                    return Err("the connection dropped before the song finished".into());
                }
                ended = true;
                Message::End(generation)
            }
        };
        // Waiting in short steps keeps a full queue from hiding a seek or a cancel.
        loop {
            match sender.try_send(message) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return Ok(()),
                Err(TrySendError::Full(back)) => {
                    if shared.cancelled.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if shared.generation.load(Ordering::Acquire) != generation {
                        break;
                    }
                    message = back;
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

impl Source {
    fn gap(&mut self) {
        self.samples.clear();
        self.samples.resize(GAP_FRAMES * usize::from(self.channels), 0.0);
        self.at = 0;
        self.silence = true;
    }

    /// How loud this frame is to be, in an equal-power curve so two songs fading across each other
    /// stay as loud as one.
    fn fade(&mut self) -> f32 {
        let rate = u64::from(self.rate);
        let mut level = 1.0;
        let fade_in = self.shared.fade_in_ms.load(Ordering::Acquire) * rate / 1000;
        if self.frames < fade_in {
            level = (self.frames as f32 / fade_in as f32 * FRAC_PI_2).sin();
        }
        if self.fading_out.is_none() {
            let ms = self.shared.fade_out_ms.load(Ordering::Acquire);
            if ms > 0 {
                self.fading_out = Some((self.frames, (ms * rate / 1000).max(1)));
            }
        }
        if let Some((from, length)) = self.fading_out {
            let done = (self.frames - from) as f32 / length as f32;
            level *= (done.min(1.0) * FRAC_PI_2).cos();
        }
        level
    }

    fn end(&mut self) {
        self.ended = true;
        self.shared.finished.store(true, Ordering::Release);
    }

    /// Replaces the used-up samples, without ever waiting.
    fn refill(&mut self) {
        let wanted = self.shared.generation.load(Ordering::Acquire);
        loop {
            match self.blocks.try_recv() {
                Ok(Message::Block(generation, block)) if generation == wanted => {
                    self.generation = generation;
                    self.channels = block.channels;
                    self.rate = block.rate;
                    self.samples = block.samples;
                    self.at = 0;
                    self.silence = false;
                    self.envelope = self.fade();
                    self.shared.waiting.store(false, Ordering::Release);
                    return;
                }
                Ok(Message::End(generation)) if generation == wanted => return self.end(),
                // Left over from before a seek.
                Ok(_) => {}
                Err(TryRecvError::Empty) => {
                    self.shared.waiting.store(true, Ordering::Release);
                    return self.gap();
                }
                Err(TryRecvError::Disconnected) => return self.end(),
            }
        }
    }
}

impl Iterator for Source {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.ended {
            return None;
        }
        if self.shared.cancelled.load(Ordering::Relaxed) {
            self.end();
            return None;
        }
        let sample = *self.samples.get(self.at)?;
        // A seek makes the rest of this block stale.
        let stale = !self.silence && self.generation != self.shared.generation.load(Ordering::Relaxed);
        self.at += 1;
        if !self.silence && !stale && self.at.is_multiple_of(usize::from(self.channels)) {
            let total = 1_000_000 + self.frame_us_remainder;
            self.shared.played_us.fetch_add(total / u64::from(self.rate), Ordering::Relaxed);
            self.frame_us_remainder = total % u64::from(self.rate);
            self.shared.started.store(true, Ordering::Release);
            self.frames += 1;
            self.envelope = self.fade();
        }
        // Refill straight away, so the span reported next is never empty before the end.
        if self.at >= self.samples.len() || (stale && self.at.is_multiple_of(usize::from(self.channels))) {
            self.refill();
        }
        Some((sample * self.gain * self.envelope).clamp(-1.0, 1.0))
    }
}

impl rodio::Source for Source {
    fn current_span_len(&self) -> Option<usize> {
        Some(if self.ended { 0 } else { self.samples.len() - self.at })
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(self.channels).unwrap_or(NonZero::<u16>::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(self.rate).unwrap_or(NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::{io::Cursor, time::Instant};

    use super::*;

    const RATE: u32 = 8000;

    /// A mono 16 bit WAV file that holds a steady half scale tone for `seconds`.
    pub(in crate::audio) fn wav(seconds: u32) -> Vec<u8> {
        let samples = RATE * seconds;
        let mut data = Vec::new();
        data.extend(b"RIFF");
        data.extend((36 + samples * 2).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes()); // PCM
        data.extend(1u16.to_le_bytes()); // mono
        data.extend(RATE.to_le_bytes());
        data.extend((RATE * 2).to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend((samples * 2).to_le_bytes());
        for _ in 0..samples {
            data.extend(16384i16.to_le_bytes());
        }
        data
    }

    /// A way to open a steady tone.
    pub(in crate::audio) fn tone(seconds: u32) -> Opener {
        let file = wav(seconds);
        Arc::new(move |_| {
            Ok(shanty_api::MediaResponse {
                reader: Box::new(Cursor::new(file.clone())),
                content_type: "audio/wav".into(),
                content_length: Some(file.len() as u64),
                file_name: None,
            })
        })
    }

    /// A source on a steady tone.
    fn song(seconds: u32) -> (Source, Handle) {
        new(tone(seconds), 0, 0, 1.0, false)
    }

    /// The next sample of the song itself, waiting out the silence played while the decoder
    /// catches up.
    fn heard(source: &mut Source) -> f32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let gap = source.silence;
            let sample = source.next().expect("the song ended");
            if !gap {
                return sample;
            }
            assert!(Instant::now() < deadline, "the song never started");
            thread::sleep(Duration::from_micros(100));
        }
    }

    fn take(source: &mut Source, count: usize) -> Vec<f32> {
        (0..count).map(|_| heard(source)).collect()
    }

    #[test]
    fn a_fade_in_rises_from_silence_to_the_full_level() {
        let (mut source, handle) = song(4);
        handle.fade_in(1000);
        let samples = take(&mut source, RATE as usize * 2);
        assert!(samples[0].abs() < 0.01);
        assert!(samples[RATE as usize / 2] > 0.2 && samples[RATE as usize / 2] < 0.45);
        assert!((samples[RATE as usize * 3 / 2] - 0.5).abs() < 0.01);
    }

    #[test]
    fn a_fade_out_falls_to_silence_and_stays_there() {
        let (mut source, handle) = song(4);
        let before = take(&mut source, 100);
        assert!((before[99] - 0.5).abs() < 0.01);
        handle.fade_out(500);
        let after = take(&mut source, RATE as usize);
        assert!(after[RATE as usize / 4] > 0.2 && after[RATE as usize / 4] < 0.45);
        assert!(after[RATE as usize - 1].abs() < 0.01);
    }

    #[test]
    fn two_songs_crossing_stay_as_loud_as_one() {
        let (mut old, old_handle) = song(4);
        let (mut new, new_handle) = song(4);
        take(&mut old, 1);
        new_handle.fade_in(1000);
        old_handle.fade_out(1000);
        let rising = take(&mut new, 1);
        assert!(rising[0] < 0.01);
        take(&mut old, RATE as usize / 2);
        take(&mut new, RATE as usize / 2);
        // Halfway through, each is at cos or sin of 45 degrees, so their powers add to full.
        let power = heard(&mut old).powi(2) + heard(&mut new).powi(2);
        assert!((power - 0.25).abs() < 0.01, "power {power}");
    }
}
