//! Turns a buffered stream into blocks of samples.

use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint, well_known::FORMAT_ID_OGG},
    io::{MediaSourceStream, MediaSourceStreamOptions},
    meta::MetadataOptions,
    units::Time,
};

use super::buffer::{Buffer, Control};

/// Packets in a row that may fail before the file is given up on.
const MAX_BAD_PACKETS: u32 = 64;

pub struct Block {
    pub samples: Vec<f32>,
    pub channels: u16,
    pub rate: u32,
}

pub struct Decoder {
    format: Box<dyn FormatReader>,
    codec: Box<dyn AudioDecoder>,
    track: u32,
    /// Whether this is now in a stream joined to the end of the first, as Ogg allows. A seek would
    /// count from the start of that one.
    pub joined: bool,
}

/// The usual file extension for a content type, to help detection.
fn extension_of(content_type: &str) -> Option<&'static str> {
    Some(match content_type.split(';').next()?.trim() {
        "audio/mpeg" => "mp3",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/mp4" | "audio/x-m4a" | "video/mp4" => "m4a",
        "audio/aac" | "audio/aacp" => "aac",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        _ => return None,
    })
}

/// A decoder for the audio in `format`, and the track it is on.
fn codec_for(format: &dyn FormatReader) -> Result<(Box<dyn AudioDecoder>, u32), String> {
    let track = format.default_track(TrackType::Audio).ok_or_else(|| "there is no audio in this file".to_owned())?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| "there is no audio in this file".to_owned())?;
    let codec = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|_| "this audio codec isn't supported".to_owned())?;
    Ok((codec, track.id))
}

impl Decoder {
    pub fn open(buffer: Buffer, control: &Control, content_type: &str) -> Result<Self, String> {
        // Seeking to the end of a file still downloading waits for it, so only do it if needed.
        if control.is_mp4() {
            control.set_seekable();
        }
        let stream = MediaSourceStream::new(Box::new(buffer), MediaSourceStreamOptions::default());
        let mut hint = Hint::new();
        if let Some(extension) = extension_of(content_type) {
            hint.with_extension(extension);
        }
        let format = symphonia::default::get_probe()
            .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
            .map_err(|_| "this audio format isn't recognised".to_owned())?;
        control.set_seekable();
        let (codec, track) = codec_for(format.as_ref())?;
        Ok(Self { format, codec, track, joined: false })
    }

    /// The next block, or `None` at the end.
    pub fn next_block(&mut self) -> Result<Option<Block>, String> {
        let mut bad = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                // The next of several streams joined end to end, as Ogg radio does for each song.
                Err(Error::ResetRequired) => {
                    (self.codec, self.track) = codec_for(self.format.as_ref())?;
                    self.joined = true;
                    continue;
                }
                Err(_) => return Err("the audio stream broke off".to_owned()),
            };
            if packet.track_id != self.track {
                continue;
            }
            match self.codec.decode(&packet) {
                Ok(audio) => {
                    let spec = audio.spec();
                    let channels = u16::try_from(spec.channels().count()).unwrap_or(0);
                    let rate = spec.rate();
                    if channels == 0 || rate == 0 || audio.frames() == 0 {
                        continue;
                    }
                    let mut samples = Vec::new();
                    audio.copy_to_vec_interleaved(&mut samples);
                    return Ok(Some(Block { samples, channels, rate }));
                }
                // Either means that only this packet is bad.
                Err(Error::DecodeError(_) | Error::IoError(_)) if bad < MAX_BAD_PACKETS => bad += 1,
                Err(_) => return Err("the audio couldn't be decoded".to_owned()),
            }
        }
    }

    /// Jumps to `milliseconds` from the start. `false` means a new decoder is needed. An Ogg file
    /// can only be sought if all of it had arrived when it was opened, and then only within the
    /// first of any streams joined end to end. Anywhere else is reached by decoding up to it.
    pub fn seek(&mut self, milliseconds: u64) -> Result<bool, String> {
        let to = SeekTo::Time { time: Time::from_millis_u64(milliseconds), track_id: Some(self.track) };
        match self.format.seek(SeekMode::Accurate, to) {
            Ok(_) => {
                self.codec.reset();
                Ok(true)
            }
            Err(_) if self.format.format_info().format == FORMAT_ID_OGG => Ok(false),
            Err(_) => Err("couldn't move to that point".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::audio::buffer;

    /// A silent MP3 that opens with an ID3v2 tag holding `artwork` bytes of padding, as a large
    /// embedded picture does.
    fn mp3_with_tag(artwork: usize) -> Vec<u8> {
        let mut data = b"ID3\x03\x00\x00".to_vec();
        // The tag's size is stored in four bytes of seven bits each.
        data.extend([21, 14, 7, 0].map(|shift| (artwork >> shift) as u8 & 0x7f));
        data.resize(data.len() + artwork, 0);
        // MPEG 1 layer III, 128 kbit/s, 44.1 kHz, stereo: every frame is 417 bytes.
        for _ in 0..40 {
            data.extend([0xff, 0xfb, 0x90, 0x00]);
            data.resize(data.len() + 413, 0);
        }
        data
    }

    fn opens(file: Vec<u8>) -> Result<(), String> {
        let length = file.len() as u64;
        let (buffer, control) = buffer::start(Box::new(Cursor::new(file)), Some(length), false);
        let mut decoder = Decoder::open(buffer, &control, "audio/mpeg")?;
        decoder.next_block().map(|_| ())
    }

    /// Ogg radio sends each song as a new stream straight after the last.
    #[test]
    fn chained_ogg_streams_play_one_after_another() {
        // 0.2 seconds at 22.05 kHz followed by 0.2 seconds at 32 kHz.
        let file = include_bytes!("../../tests/data/chained.ogg").to_vec();
        let (buffer, control) = buffer::start(Box::new(Cursor::new(file)), None, true);
        let mut decoder = Decoder::open(buffer, &control, "audio/ogg").unwrap();
        let mut seconds = std::collections::BTreeMap::new();
        while let Some(block) = decoder.next_block().unwrap() {
            *seconds.entry(block.rate).or_insert(0.0) += block.samples.len() as f32 / block.rate as f32;
        }
        assert_eq!(seconds.keys().copied().collect::<Vec<_>>(), [22_050, 32_000]);
        assert!(seconds.values().all(|s| (0.15..0.25).contains(s)), "{seconds:?}");
    }

    /// The same in a file, whose length is known.
    #[test]
    fn a_file_of_joined_ogg_streams_plays_to_the_end() {
        let file = include_bytes!("../../tests/data/chained.ogg").to_vec();
        let length = file.len() as u64;
        let (buffer, control) = buffer::start(Box::new(Cursor::new(file)), Some(length), false);
        let mut decoder = Decoder::open(buffer, &control, "audio/ogg").unwrap();
        let mut rates = Vec::new();
        while let Some(block) = decoder.next_block().unwrap() {
            rates.push(block.rate);
        }
        rates.dedup();
        assert_eq!(rates, [22_050, 32_000]);
    }

    #[test]
    fn an_ogg_file_is_sought_once_it_has_all_arrived() {
        let file = include_bytes!("../../tests/data/chained.ogg").to_vec();
        let length = file.len() as u64;
        let (buffer, control) = buffer::start(Box::new(Cursor::new(file)), Some(length), false);
        // Opened while it may still have been downloading.
        let mut decoder = Decoder::open(buffer, &control, "audio/ogg").unwrap();
        assert_eq!(decoder.seek(100), Ok(false));
        while !control.complete() {
            std::thread::yield_now();
        }
        decoder = Decoder::open(control.reread(), &control, "audio/ogg").unwrap();
        assert_eq!(decoder.seek(100), Ok(true));
        // Past the end of the first stream.
        assert_eq!(decoder.seek(300), Ok(false));
    }

    #[test]
    fn a_damaged_packet_does_not_end_the_song() {
        let mut file = include_bytes!("../../tests/data/tone.m4a").to_vec();
        // One the decoder runs off the end of.
        file[242..266].fill(0);
        let length = file.len() as u64;
        let (buffer, control) = buffer::start(Box::new(Cursor::new(file)), Some(length), false);
        let mut decoder = Decoder::open(buffer, &control, "audio/mp4").unwrap();
        let mut blocks = 0;
        while decoder.next_block().unwrap().is_some() {
            blocks += 1;
        }
        assert!(blocks > 5, "{blocks}");
    }

    #[test]
    fn a_damaged_packet_does_not_end_the_song() {
        let mut file = include_bytes!("../../tests/data/tone.m4a").to_vec();
        // One the decoder runs off the end of.
        file[242..266].fill(0);
        let length = file.len() as u64;
        let (buffer, control) = buffer::start(Box::new(Cursor::new(file)), Some(length), false);
        let mut decoder = Decoder::open(buffer, &control, "audio/mp4").unwrap();
        let mut blocks = 0;
        while decoder.next_block().unwrap().is_some() {
            blocks += 1;
        }
        assert!(blocks > 5, "{blocks}");
    }

    #[test]
    fn an_mp3_with_a_large_picture_in_its_tag_opens() {
        assert_eq!(opens(mp3_with_tag(100)), Ok(()));
        // Symphonia gives up looking for audio after 1 MiB unless it knows how to skip the tag.
        assert_eq!(opens(mp3_with_tag(3 * 1024 * 1024)), Ok(()));
    }
}
