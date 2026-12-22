//! One song as the output device sees it: samples decoded ahead on a thread of their own.

use std::{
    f32::consts::FRAC_PI_2,
    num::NonZero,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread,
    time::Duration,
};

use super::{
    Opener, buffer,
    decode::{Block, Decoder},
    loudness::{Level, Loudness, Meter, soft_limit},
};

/// Blocks decoded ahead, a few seconds' worth.
const AHEAD: usize = 64;
/// Frames of silence played while waiting for data.
const GAP_FRAMES: usize = 512;

struct Shared {
    cancelled: AtomicBool,
    started: AtomicBool,
    finished: AtomicBool,
    waiting: AtomicBool,
    /// Whether the song has been opened, so that it is known whether it is seekable.
    opened: AtomicBool,
    seekable: AtomicBool,
    /// Raised by each seek, so blocks decoded before it are discarded.
    generation: AtomicU64,
    /// Where to move to, in milliseconds, and the generation that begins there.
    seek_to: Mutex<Option<(u64, u64)>>,
    /// Milliseconds at the last seek, and microseconds played since.
    base_ms: AtomicU64,
    played_us: AtomicU64,
    failure: Mutex<Option<String>>,
    /// Lengths of the fades into and out of this song, for crossfading. Zero is none.
    fade_in_ms: AtomicU64,
    fade_out_ms: AtomicU64,
    download: Mutex<Option<buffer::Control>>,
    /// The gain that evens out loudness, as the bits of an `f32`. One until the song is measured.
    even_gain: AtomicU32,
    /// Whether that gain pushes the loudest parts past full scale.
    limit: AtomicBool,
    /// What the decoder measured, until it is collected.
    measured: Mutex<Option<Loudness>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            cancelled: AtomicBool::default(),
            started: AtomicBool::default(),
            finished: AtomicBool::default(),
            waiting: AtomicBool::default(),
            opened: AtomicBool::default(),
            seekable: AtomicBool::default(),
            generation: AtomicU64::default(),
            seek_to: Mutex::default(),
            base_ms: AtomicU64::default(),
            played_us: AtomicU64::default(),
            failure: Mutex::default(),
            fade_in_ms: AtomicU64::default(),
            fade_out_ms: AtomicU64::default(),
            download: Mutex::default(),
            even_gain: AtomicU32::new(1.0f32.to_bits()),
            limit: AtomicBool::default(),
            measured: Mutex::default(),
        }
    }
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
        // The request names its generation, so the decoder can't take it for an earlier one's and
        // have everything it goes on to decode thrown away.
        let mut request = lock(&self.0.seek_to);
        self.0.base_ms.store(position_ms, Ordering::Release);
        self.0.played_us.store(0, Ordering::Release);
        let generation = self.0.generation.fetch_add(1, Ordering::AcqRel) + 1;
        *request = Some((position_ms, generation));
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

    /// Whether the song is still being connected to. It can then be told to start anywhere.
    pub fn connecting(&self) -> bool {
        !self.0.opened.load(Ordering::Acquire)
    }

    pub fn seekable(&self) -> bool {
        self.0.seekable.load(Ordering::Acquire)
    }

    /// What was measured of this song, once, if it was.
    pub fn measured(&self) -> Option<Loudness> {
        lock(&self.0.measured).take()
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

pub fn new(
    open: Opener,
    offset_seconds: u64,
    seek_ms: u64,
    gain: f32,
    live: bool,
    level: Option<Level>,
) -> (Source, Handle) {
    let shared = Arc::new(Shared::default());
    let (sender, blocks) = mpsc::sync_channel(AHEAD);
    if seek_ms > 0 {
        shared.base_ms.store(seek_ms, Ordering::Release);
        *lock(&shared.seek_to) = Some((seek_ms, 0));
    }
    let decoding = Arc::clone(&shared);
    let spawned = thread::Builder::new().name("decode".into()).spawn(move || {
        if let Err(why) = decode(&decoding, &sender, &open, offset_seconds, live, level)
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
    level: Option<Level>,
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
    shared.opened.store(true, Ordering::Release);
    // A song heard from part way in can't be measured, as only the rest of it is sent.
    let mut meter = None;
    if let Some(level) = level.filter(|_| !live && offset_seconds == 0) {
        match level.known {
            Some(known) => even_out(shared, known, level),
            // The whole song is read first, which is quick next to listening to it.
            None if shared.seekable.load(Ordering::Acquire) => {
                let (measured, complete) = measure(shared, &mut decoder);
                // Back to the start even if part of the song was bad, so the rest still plays.
                if !shared.cancelled.load(Ordering::Acquire) {
                    // Opened afresh: an MP4 file read to its end can't be moved back to the start.
                    decoder = Decoder::open(control.reread(), &control, &media.content_type)?;
                }
                if let Some(measured) = measured {
                    even_out(shared, measured, level);
                    // Part of a song isn't remembered as the whole of it.
                    if complete && !control.failed() {
                        *lock(&shared.measured) = Some(measured);
                    }
                }
            }
            // Without that it plays as it is, and is measured as it goes for next time.
            None => meter = Some(Meter::new()),
        }
        if shared.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
    }
    let mut generation = 0;
    let mut skip_until_us = None;
    let mut decoded_us = 0u64;
    let mut ended = false;
    loop {
        if shared.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let request = lock(&shared.seek_to).take();
        if let Some((to, wanted)) = request {
            generation = wanted;
            let seekable = shared.seekable.load(Ordering::Acquire);
            // As above: after the end, start afresh before moving back.
            if seekable && (ended || decoder.joined) {
                decoder = Decoder::open(control.reread(), &control, &media.content_type)?;
                decoded_us = 0;
            }
            ended = false;
            meter = None;
            skip_until_us = None;
            if !seekable {
                skip_until_us = Some(to * 1000);
            } else {
                let mut found = decoder.seek(to)?;
                if !found && control.complete() {
                    decoder = Decoder::open(control.reread(), &control, &media.content_type)?;
                    found = decoder.seek(to)?;
                }
                if !found {
                    decoder = Decoder::open(control.reread(), &control, &media.content_type)?;
                    decoded_us = 0;
                    skip_until_us = Some(to * 1000);
                }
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
                if let Some(meter) = &mut meter {
                    meter.add(&block);
                }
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
                if let Some(meter) = meter.take() {
                    *lock(&shared.measured) = meter.finish();
                }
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

/// Reads the song to measure it. The second value is whether all of it could be read.
fn measure(shared: &Shared, decoder: &mut Decoder) -> (Option<Loudness>, bool) {
    let mut meter = Meter::new();
    loop {
        match decoder.next_block() {
            _ if shared.cancelled.load(Ordering::Acquire) => return (None, false),
            Ok(Some(block)) => meter.add(&block),
            Ok(None) => return (meter.finish(), true),
            Err(why) => {
                tracing::warn!(why, "couldn't measure all of a song's loudness");
                return (meter.finish(), false);
            }
        }
    }
}

fn even_out(shared: &Shared, loudness: Loudness, level: Level) {
    let plan = loudness.plan(level.target_lufs);
    shared.even_gain.store(plan.gain.to_bits(), Ordering::Release);
    shared.limit.store(plan.limit, Ordering::Release);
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
        let even = f32::from_bits(self.shared.even_gain.load(Ordering::Relaxed));
        let level = sample * self.gain * even * self.envelope;
        Some(if self.shared.limit.load(Ordering::Relaxed) { soft_limit(level) } else { level }.clamp(-1.0, 1.0))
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
        new(tone(seconds), 0, 0, 1.0, false, None)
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

    /// A stereo 16 bit WAV file holding a 1 kHz sine of this size.
    fn sine_wav(amplitude: f32, seconds: u32) -> Vec<u8> {
        let frames = RATE * seconds;
        let mut data = Vec::new();
        data.extend(b"RIFF");
        data.extend((36 + frames * 4).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(RATE.to_le_bytes());
        data.extend((RATE * 4).to_le_bytes());
        data.extend(4u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend((frames * 4).to_le_bytes());
        for n in 0..frames {
            let sample = (amplitude * (n as f32 * 1000.0 * std::f32::consts::TAU / RATE as f32).sin() * 32767.0) as i16;
            data.extend(sample.to_le_bytes());
            data.extend(sample.to_le_bytes());
        }
        data
    }

    fn opener(file: Vec<u8>) -> Opener {
        opener_of(file, "audio/wav")
    }

    fn opener_of(file: Vec<u8>, content_type: &'static str) -> Opener {
        Arc::new(move |_| {
            Ok(shanty_api::MediaResponse {
                reader: Box::new(Cursor::new(file.clone())),
                content_type: content_type.into(),
                content_length: Some(file.len() as u64),
                file_name: None,
            })
        })
    }

    /// How loud a song is, as it comes out of a source.
    fn heard_loudness(open: Opener, level: Option<Level>) -> (Loudness, Handle) {
        let (mut source, handle) = new(open, 0, 0, 1.0, false, level);
        let samples = take(&mut source, RATE as usize * 2 * 4);
        let mut meter = Meter::new();
        meter.add(&Block { samples, channels: 2, rate: RATE });
        (meter.finish().expect("heard something"), handle)
    }

    #[test]
    fn quiet_and_loud_songs_come_out_at_the_same_loudness() {
        let level = Some(Level { target_lufs: -14.0, known: None });
        for amplitude in [0.05, 0.3, 0.9] {
            let (loudness, handle) = heard_loudness(opener(sine_wav(amplitude, 6)), level);
            assert!((loudness.lufs + 14.0).abs() < 0.5, "{amplitude}: {loudness:?}");
            let measured = handle.measured().expect("reported what it measured");
            assert!((measured.lufs - 20.0 * amplitude.log10()).abs() < 0.3, "{measured:?}");
            assert!(handle.measured().is_none(), "reported once");
        }
    }

    #[test]
    fn a_song_measured_before_is_not_measured_again() {
        let known = Loudness { lufs: -30.0, peak: 0.03 };
        let level = Some(Level { target_lufs: -14.0, known: Some(known) });
        let (loudness, handle) = heard_loudness(opener(sine_wav(0.03, 6)), level);
        assert!((loudness.lufs + 14.0).abs() < 0.5, "{loudness:?}");
        assert!(handle.measured().is_none());
    }

    #[test]
    fn a_song_cut_short_is_not_remembered_as_measured() {
        // The server promises more than it sends.
        let file = wav(4);
        let open: Opener = Arc::new(move |_| {
            Ok(shanty_api::MediaResponse {
                reader: Box::new(Cursor::new(file.clone())),
                content_type: "audio/wav".into(),
                content_length: Some(file.len() as u64 + 1000),
                file_name: None,
            })
        });
        let level = Level { target_lufs: -14.0, known: None };
        let (mut source, handle) = new(open, 0, 0, 1.0, false, Some(level));
        let started = Instant::now();
        while !handle.started() && handle.failure().is_none() && started.elapsed() < Duration::from_secs(5) {
            source.next();
        }
        assert!(handle.started() || handle.failure().is_some(), "nothing happened");
        assert_eq!(handle.measured(), None);
    }

    /// Two seconds of a quiet tone as AAC in an MP4 file.
    fn m4a() -> Opener {
        let file = include_bytes!("../../tests/data/tone.m4a").to_vec();
        Arc::new(move |_| {
            Ok(shanty_api::MediaResponse {
                reader: Box::new(Cursor::new(file.clone())),
                content_type: "audio/mp4".into(),
                content_length: Some(file.len() as u64),
                file_name: None,
            })
        })
    }

    #[test]
    fn an_mp4_file_plays_once_measured_and_after_going_back() {
        let level = Some(Level { target_lufs: -14.0, known: None });
        let (mut source, handle) = new(m4a(), 0, 0, 1.0, false, level);
        take(&mut source, RATE as usize / 2);
        // The decoder is well ahead, so by now it has read to the end.
        thread::sleep(Duration::from_millis(200));
        handle.seek(0);
        take(&mut source, RATE as usize);
        assert_eq!(handle.failure(), None);
    }

    #[test]
    fn joined_ogg_streams_can_be_moved_about_in() {
        // 0.2 seconds at 22.05 kHz followed by 0.2 seconds at 32 kHz.
        let file = include_bytes!("../../tests/data/chained.ogg").to_vec();
        for level in [None, Some(Level { target_lufs: -14.0, known: None })] {
            let (mut source, handle) = new(opener_of(file.clone(), "audio/ogg"), 0, 0, 1.0, false, level);
            // Into the second from the first, back to the first, and within the second.
            for (to, rate) in [(300, 32_000), (50, 22_050), (250, 32_000), (350, 32_000), (0, 22_050)] {
                handle.seek(to);
                take(&mut source, 100);
                assert_eq!((source.rate, handle.failure()), (rate, None), "{to}");
                assert!((to..to + 50).contains(&handle.position_ms()), "{to}: {}", handle.position_ms());
            }
            // And then on to the end.
            let deadline = Instant::now() + Duration::from_secs(10);
            while source.next().is_some() {
                assert!(Instant::now() < deadline, "it never ended");
            }
            assert_eq!((source.rate, handle.failure()), (32_000, None));
        }
    }

    /// Hands over what it has, then waits for `rest` before saying more.
    struct Slow(Cursor<Vec<u8>>, mpsc::Receiver<Vec<u8>>);

    impl std::io::Read for Slow {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let read = self.0.read(out)?;
            if read > 0 {
                return Ok(read);
            }
            self.1.recv().map_or(Ok(0), |rest| {
                self.0 = Cursor::new(rest);
                self.0.read(out)
            })
        }
    }

    #[test]
    fn an_ogg_song_still_downloading_can_be_moved_in() {
        let mut file = include_bytes!("../../tests/data/chained.ogg").to_vec();
        let length = file.len() as u64;
        let rest = file.split_off(file.len() - 500);
        let (send, receive) = mpsc::channel();
        let reader = Mutex::new(Some(Slow(Cursor::new(file), receive)));
        let open: Opener = Arc::new(move |_| {
            Ok(shanty_api::MediaResponse {
                reader: Box::new(lock(&reader).take().expect("opened once")),
                content_type: "audio/ogg".into(),
                content_length: Some(length),
                file_name: None,
            })
        });
        // As when a saved position is returned to.
        let (mut source, handle) = new(open, 0, 100, 1.0, false, None);
        take(&mut source, 100);
        assert!((100..150).contains(&handle.position_ms()), "{}", handle.position_ms());
        send.send(rest).unwrap();
        drop(send);
        handle.seek(50);
        take(&mut source, 100);
        assert!((50..100).contains(&handle.position_ms()), "{}", handle.position_ms());
        let deadline = Instant::now() + Duration::from_secs(10);
        while source.next().is_some() {
            assert!(Instant::now() < deadline, "it never ended");
        }
        assert_eq!((source.rate, handle.failure()), (32_000, None));
    }

    #[test]
    fn a_song_still_connecting_can_be_moved_back() {
        for length_known in [true, false] {
            let (go, wait) = mpsc::channel::<()>();
            let wait = Mutex::new(wait);
            let file = wav(4);
            let open: Opener = Arc::new(move |_| {
                let _ = lock(&wait).recv_timeout(Duration::from_secs(10));
                Ok(shanty_api::MediaResponse {
                    reader: Box::new(Cursor::new(file.clone())),
                    content_type: "audio/wav".into(),
                    content_length: length_known.then_some(file.len() as u64),
                    file_name: None,
                })
            });
            let (mut source, handle) = new(open, 0, 3000, 1.0, false, None);
            assert!(handle.connecting() && !handle.seekable());
            handle.seek(1000);
            go.send(()).unwrap();
            take(&mut source, 10);
            assert!(!handle.connecting());
            assert!((1000..1100).contains(&handle.position_ms()), "{}", handle.position_ms());
            // Three of the four seconds are left.
            let left = take(&mut source, RATE as usize * 5 / 2).len();
            assert_eq!(left, RATE as usize * 5 / 2);
        }
    }

    #[test]
    fn many_seeks_in_a_row_never_leave_it_waiting() {
        let (mut source, handle) = song(4);
        for turn in 0..300 {
            handle.seek(turn % 4 * 500);
            if turn % 7 == 0 {
                take(&mut source, 10);
            }
        }
        take(&mut source, 10);
    }

    #[test]
    fn without_a_level_songs_play_as_they_are() {
        let (loudness, handle) = heard_loudness(opener(sine_wav(0.05, 6)), None);
        assert!((loudness.lufs + 26.0).abs() < 0.3, "{loudness:?}");
        assert!(handle.measured().is_none());
    }

    #[test]
    fn a_quiet_song_is_never_pushed_past_full_scale() {
        let level = Some(Level { target_lufs: 0.0, known: None });
        let (mut source, _) = new(opener(sine_wav(0.9, 6)), 0, 0, 1.0, false, level);
        let samples = take(&mut source, RATE as usize * 3);
        assert!(samples.iter().all(|s| s.abs() <= 1.0));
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
