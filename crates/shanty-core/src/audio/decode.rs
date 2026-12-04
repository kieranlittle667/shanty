//! Turns a buffered stream into blocks of samples.

use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions},
    errors::Error,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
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
        let track =
            format.default_track(TrackType::Audio).ok_or_else(|| "there is no audio in this file".to_owned())?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| "there is no audio in this file".to_owned())?;
        let codec = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|_| "this audio codec isn't supported".to_owned())?;
        let track = track.id;
        Ok(Self { format, codec, track })
    }

    /// The next block, or `None` at the end.
    pub fn next_block(&mut self) -> Result<Option<Block>, String> {
        let mut bad = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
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
                Err(Error::DecodeError(_)) if bad < MAX_BAD_PACKETS => bad += 1,
                Err(_) => return Err("the audio couldn't be decoded".to_owned()),
            }
        }
    }

    /// Jumps to `milliseconds` from the start.
    pub fn seek(&mut self, milliseconds: u64) -> Result<(), String> {
        let to = SeekTo::Time { time: Time::from_millis_u64(milliseconds), track_id: Some(self.track) };
        self.format.seek(SeekMode::Accurate, to).map_err(|_| "couldn't move to that point".to_owned())?;
        self.codec.reset();
        Ok(())
    }
}
