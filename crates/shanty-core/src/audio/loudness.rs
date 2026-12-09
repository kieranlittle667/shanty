//! Measuring how loud a song is, so that every song can be played at the same level.

use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use ebur128::{EbuR128, Mode};
use serde::{Deserialize, Serialize};

use super::decode::Block;

/// The most a quiet song is made louder.
const MAX_BOOST_DB: f32 = 18.0;
/// Peaks above this are eased down rather than cut off, when the gain would push them past it.
const KNEE: f32 = 0.9;

/// How loud a song is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Loudness {
    /// Integrated loudness in LUFS, as defined by EBU R128.
    pub lufs: f32,
    /// The largest sample, where 1.0 is full scale.
    pub peak: f32,
}

/// What a song is to be played at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// The loudness every song is brought to.
    pub target_lufs: f32,
    /// What is already known about the song, if it has been measured before.
    pub known: Option<Loudness>,
}

/// The change to make to a song.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub gain: f32,
    /// Whether the loudest parts would pass full scale, and so need easing down.
    pub limit: bool,
}

impl Loudness {
    /// The gain that brings this to `target_lufs`. Silence is left as it is.
    pub fn plan(self, target_lufs: f32) -> Plan {
        if !self.lufs.is_finite() || self.peak <= 0.0 {
            return Plan { gain: 1.0, limit: false };
        }
        let db = (target_lufs - self.lufs).clamp(-40.0, MAX_BOOST_DB);
        let gain = 10f32.powf(db / 20.0);
        Plan { gain, limit: gain * self.peak > 1.0 }
    }
}

/// Eases samples above the knee towards full scale, leaving the rest as they are.
pub fn soft_limit(sample: f32) -> f32 {
    let size = sample.abs();
    if size <= KNEE {
        return sample;
    }
    let eased = KNEE + (1.0 - KNEE) * ((size - KNEE) / (1.0 - KNEE)).tanh();
    eased.copysign(sample)
}

/// Listens to a song, block by block.
pub struct Meter {
    inner: Option<EbuR128>,
    channels: u16,
    rate: u32,
    peak: f32,
    /// The format changed part way, so nothing can be said.
    broken: bool,
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

impl Meter {
    pub fn new() -> Self {
        Self { inner: None, channels: 0, rate: 0, peak: 0.0, broken: false }
    }

    pub fn add(&mut self, block: &Block) {
        if self.broken {
            return;
        }
        if self.inner.is_none() {
            self.inner = EbuR128::new(u32::from(block.channels), block.rate, Mode::I).ok();
            self.channels = block.channels;
            self.rate = block.rate;
        }
        if (self.channels, self.rate) != (block.channels, block.rate) {
            self.broken = true;
            return;
        }
        self.peak = block.samples.iter().fold(self.peak, |peak, s| peak.max(s.abs()));
        if let Some(inner) = &mut self.inner
            && inner.add_frames_f32(&block.samples).is_err()
        {
            self.broken = true;
        }
    }

    /// The loudness of everything heard, if enough was.
    pub fn finish(self) -> Option<Loudness> {
        if self.broken {
            return None;
        }
        let lufs = self.inner?.loudness_global().ok()?;
        // Silence, or too short to measure, comes back as negative infinity.
        lufs.is_finite().then_some(Loudness { lufs: lufs as f32, peak: self.peak })
    }
}

/// What has been measured, kept between runs in a file beside the settings.
#[derive(Debug, Default)]
pub struct Cache {
    path: Option<PathBuf>,
    known: HashMap<String, Loudness>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    key: String,
    #[serde(flatten)]
    loudness: Loudness,
}

/// The most the file may grow to before it is rewritten without its repeats.
const MAX_FILE: u64 = 4 * 1024 * 1024;

impl Cache {
    /// Reads what an earlier run measured. The file is left alone if it can't be read.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("loudness.jsonl");
        let mut cache = Self { path: Some(path.clone()), known: HashMap::new() };
        let Ok(text) = fs::read_to_string(&path) else {
            return cache;
        };
        for line in text.lines() {
            if let Ok(Line { key, loudness }) = serde_json::from_str(line) {
                cache.known.insert(key, loudness);
            }
        }
        if text.len() as u64 > MAX_FILE {
            cache.rewrite();
        }
        cache
    }

    pub fn get(&self, key: &str) -> Option<Loudness> {
        self.known.get(key).copied()
    }

    pub fn insert(&mut self, key: String, loudness: Loudness) {
        if self.known.get(&key) == Some(&loudness) {
            return;
        }
        if let Some(path) = &self.path
            && let Ok(mut line) = serde_json::to_string(&Line { key: key.clone(), loudness })
        {
            line.push('\n');
            let written =
                OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| f.write_all(line.as_bytes()));
            if let Err(error) = written {
                tracing::warn!(%error, "couldn't save a loudness measurement");
            }
        }
        self.known.insert(key, loudness);
    }

    fn rewrite(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let mut text = String::new();
        for (key, loudness) in &self.known {
            if let Ok(line) = serde_json::to_string(&Line { key: key.clone(), loudness: *loudness }) {
                text += &line;
                text.push('\n');
            }
        }
        let temporary = path.with_extension("tmp");
        if fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, path)).is_err() {
            let _ = fs::remove_file(&temporary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stereo sine of this size, as one block.
    fn sine(amplitude: f32, seconds: u32) -> Block {
        let rate = 44_100;
        let mut samples = Vec::new();
        for n in 0..rate * seconds {
            let s = amplitude * (n as f32 * 1000.0 * std::f32::consts::TAU / rate as f32).sin();
            samples.extend([s, s]);
        }
        Block { samples, channels: 2, rate }
    }

    fn measure(amplitude: f32) -> Loudness {
        let mut meter = Meter::new();
        meter.add(&sine(amplitude, 5));
        meter.finish().expect("measured")
    }

    #[test]
    fn a_tone_measures_as_the_standard_says() {
        // A full scale 1 kHz sine in both channels is 0 LUFS.
        let loud = measure(1.0);
        assert!(loud.lufs.abs() < 0.1, "{loud:?}");
        assert!((loud.peak - 1.0).abs() < 0.01);
        // Each halving is 6 dB quieter.
        assert!((measure(0.5).lufs - (loud.lufs - 6.02)).abs() < 0.05);
    }

    #[test]
    fn quiet_and_loud_songs_end_up_at_the_same_loudness() {
        for amplitude in [0.05f32, 0.2, 0.5] {
            let loudness = measure(amplitude);
            let plan = loudness.plan(-14.0);
            let mut block = sine(amplitude, 5);
            block.samples.iter_mut().for_each(|s| *s *= plan.gain);
            let mut meter = Meter::new();
            meter.add(&block);
            let after = meter.finish().unwrap();
            assert!((after.lufs + 14.0).abs() < 0.2, "{amplitude}: {after:?}");
        }
    }

    #[test]
    fn a_quiet_song_with_loud_peaks_is_limited_not_clipped() {
        let loudness = Loudness { lufs: -30.0, peak: 0.9 };
        let plan = loudness.plan(-14.0);
        assert!(plan.limit);
        for step in 0..=100 {
            let sample = step as f32 / 10.0;
            assert!(soft_limit(sample) <= 1.0 && soft_limit(-sample) >= -1.0);
        }
        assert_eq!(soft_limit(0.5), 0.5);
        assert!(soft_limit(0.95) > 0.9);
    }

    #[test]
    fn boost_is_capped_and_silence_is_left_alone() {
        let plan = Loudness { lufs: -60.0, peak: 0.001 }.plan(-14.0);
        assert!((20.0 * plan.gain.log10() - MAX_BOOST_DB).abs() < 0.01);
        assert_eq!(Loudness { lufs: f32::NEG_INFINITY, peak: 0.0 }.plan(-14.0).gain, 1.0);
        assert!(Meter::new().finish().is_none());
    }

    #[test]
    fn measurements_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("shanty-loudness-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut cache = Cache::load(&dir);
        cache.insert("a:1".into(), Loudness { lufs: -9.5, peak: 0.99 });
        cache.insert("a:1".into(), Loudness { lufs: -10.0, peak: 0.99 });
        cache.insert("b:2".into(), Loudness { lufs: -20.0, peak: 0.5 });
        let again = Cache::load(&dir);
        assert_eq!(again.get("a:1"), Some(Loudness { lufs: -10.0, peak: 0.99 }));
        assert_eq!(again.get("b:2").map(|l| l.lufs), Some(-20.0));
        assert_eq!(again.get("c:3"), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
