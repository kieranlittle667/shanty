//! The description of a song that goes with its address, in the DIDL-Lite form players expect.

use crate::{renderer::format_time, xml::escape};

/// The media type for a file ending, as players are told it.
pub fn mime_for(suffix: &str) -> &'static str {
    match suffix.to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" | "m4b" | "mp4" | "alac" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "aif" | "aiff" => "audio/aiff",
        "mka" => "audio/x-matroska",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, Default)]
pub struct Metadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub content_type: String,
    pub duration_ms: Option<u64>,
}

impl Metadata {
    /// The document, for a song served at `uri`.
    pub fn didl(&self, uri: &str) -> String {
        let duration = self.duration_ms.map(|ms| format!(" duration=\"{}\"", format_time(ms))).unwrap_or_default();
        let mut out = String::from(
            "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
             xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
             xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
             <item id=\"0\" parentID=\"0\" restricted=\"1\">",
        );
        out += &format!("<dc:title>{}</dc:title>", escape(&self.title));
        if !self.artist.is_empty() {
            let artist = escape(&self.artist);
            out += &format!("<dc:creator>{artist}</dc:creator><upnp:artist>{artist}</upnp:artist>");
        }
        if !self.album.is_empty() {
            out += &format!("<upnp:album>{}</upnp:album>", escape(&self.album));
        }
        out += "<upnp:class>object.item.audioItem.musicTrack</upnp:class>";
        out += &format!(
            "<res protocolInfo=\"http-get:*:{}:*\"{duration}>{}</res></item></DIDL-Lite>",
            escape(&self.content_type),
            escape(uri)
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::elements;

    #[test]
    fn the_document_is_well_formed_whatever_the_title_holds() {
        let meta = Metadata {
            title: "Rock & <Roll>".into(),
            artist: "A \"B\"".into(),
            album: String::new(),
            content_type: "audio/flac".into(),
            duration_ms: Some(201_000),
        };
        let didl = meta.didl("http://192.168.1.2:5000/abc.flac");
        let nodes = elements(&didl).unwrap();
        let title = nodes.iter().find(|n| n.name() == "title").unwrap();
        assert_eq!(title.text, "Rock & <Roll>");
        assert!(didl.contains("duration=\"0:03:21\""));
        assert!(!didl.contains("<upnp:album>"));
    }
}
