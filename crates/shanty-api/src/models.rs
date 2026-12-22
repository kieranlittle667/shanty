//! The parts of OpenSubsonic answers this client uses.
//!
//! Every field is optional or defaults, since servers differ widely in what they send.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Reads a string that some servers send as a number.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Named {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReplayGain {
    pub track_gain: Option<f32>,
    pub album_gain: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_peak: Option<f32>,
    pub base_gain: Option<f32>,
    pub fallback_gain: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Contributor {
    pub role: String,
    #[serde(rename = "subRole")]
    pub sub_role: String,
    pub artist: Named,
}

/// A song, video, podcast episode or directory entry: Subsonic's `Child`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Song {
    #[serde(deserialize_with = "text")]
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub parent: String,
    pub is_dir: bool,
    pub title: String,
    pub name: String,
    pub album: String,
    pub artist: String,
    pub track: Option<i64>,
    pub year: Option<i64>,
    pub genre: String,
    #[serde(deserialize_with = "text")]
    pub cover_art: String,
    pub size: Option<i64>,
    pub content_type: String,
    pub suffix: String,
    pub transcoded_suffix: String,
    pub duration: Option<i64>,
    pub bit_rate: Option<i64>,
    pub bit_depth: Option<i64>,
    pub sampling_rate: Option<i64>,
    pub channel_count: Option<i64>,
    pub path: String,
    pub disc_number: Option<i64>,
    pub created: String,
    #[serde(deserialize_with = "text")]
    pub album_id: String,
    #[serde(deserialize_with = "text")]
    pub artist_id: String,
    pub starred: Option<String>,
    pub user_rating: Option<i64>,
    pub average_rating: Option<f64>,
    pub play_count: Option<i64>,
    pub played: Option<String>,
    pub bpm: Option<i64>,
    pub comment: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub media_type: String,
    pub music_brainz_id: String,
    pub genres: Vec<Named>,
    pub artists: Vec<Named>,
    pub display_artist: String,
    pub album_artists: Vec<Named>,
    pub display_album_artist: String,
    pub display_composer: String,
    pub contributors: Vec<Contributor>,
    pub moods: Vec<String>,
    pub replay_gain: Option<ReplayGain>,
    pub explicit_status: String,
    /// Milliseconds, on the songs of a bookmark or play queue.
    pub bookmark_position: Option<i64>,
    // Podcast episodes.
    #[serde(deserialize_with = "text")]
    pub stream_id: String,
    #[serde(deserialize_with = "text")]
    pub channel_id: String,
    pub description: String,
    pub status: String,
    pub publish_date: String,
    // Now playing entries.
    pub username: String,
    pub minutes_ago: Option<i64>,
    pub player_name: String,
    pub state: String,
    pub position_ms: Option<i64>,
}

impl Song {
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { &self.name } else { &self.title }
    }

    pub fn performer(&self) -> &str {
        if self.display_artist.is_empty() { &self.artist } else { &self.display_artist }
    }

    /// Whether the server has the audio of this podcast episode. Some give it an id to play by even
    /// without, and only the status says.
    pub fn is_downloaded(&self) -> bool {
        !self.stream_id.is_empty()
            && !matches!(self.status.as_str(), "new" | "downloading" | "error" | "deleted" | "skipped")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscTitle {
    pub disc: i64,
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Album {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub name: String,
    pub title: String,
    pub artist: String,
    pub display_artist: String,
    #[serde(deserialize_with = "text")]
    pub artist_id: String,
    #[serde(deserialize_with = "text")]
    pub cover_art: String,
    pub song_count: Option<i64>,
    pub duration: Option<i64>,
    pub play_count: Option<i64>,
    pub created: String,
    pub year: Option<i64>,
    pub genre: String,
    pub starred: Option<String>,
    pub user_rating: Option<i64>,
    pub version: String,
    pub is_compilation: bool,
    pub release_types: Vec<String>,
    pub disc_titles: Vec<DiscTitle>,
    pub music_brainz_id: String,
    pub song: Vec<Song>,
}

impl Album {
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() { &self.title } else { &self.name }
    }

    pub fn performer(&self) -> &str {
        if self.display_artist.is_empty() { &self.artist } else { &self.display_artist }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Artist {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub name: String,
    pub album_count: Option<i64>,
    pub starred: Option<String>,
    pub user_rating: Option<i64>,
    #[serde(deserialize_with = "text")]
    pub cover_art: String,
    pub artist_image_url: String,
    pub roles: Vec<String>,
    pub music_brainz_id: String,
    pub album: Vec<Album>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArtistIndex {
    pub name: String,
    pub artist: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Indexes {
    pub index: Vec<ArtistIndex>,
    pub child: Vec<Song>,
    pub shortcut: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Directory {
    #[serde(deserialize_with = "text")]
    pub id: String,
    #[serde(deserialize_with = "text")]
    pub parent: String,
    pub name: String,
    pub child: Vec<Song>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Genre {
    pub value: String,
    pub song_count: Option<i64>,
    pub album_count: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Playlist {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub name: String,
    pub comment: String,
    pub owner: String,
    pub public: bool,
    pub song_count: Option<i64>,
    pub duration: Option<i64>,
    pub created: String,
    pub changed: String,
    #[serde(deserialize_with = "text")]
    pub cover_art: String,
    pub readonly: bool,
    pub valid_until: Option<String>,
    pub allowed_user: Vec<String>,
    pub entry: Vec<Song>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SearchResult {
    pub artist: Vec<Artist>,
    pub album: Vec<Album>,
    pub song: Vec<Song>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename = "search", rename_all = "camelCase")]
pub struct LegacySearchResult {
    pub offset: i64,
    pub total_hits: i64,
    #[serde(rename = "match")]
    pub matches: Vec<Song>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Info {
    pub biography: String,
    pub notes: String,
    pub music_brainz_id: String,
    pub last_fm_url: String,
    pub small_image_url: String,
    pub medium_image_url: String,
    pub large_image_url: String,
    pub similar_artist: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricLine {
    /// Milliseconds from the start, when the lyrics are synced.
    pub start: Option<i64>,
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StructuredLyrics {
    pub lang: String,
    pub synced: bool,
    /// Milliseconds to take from every line's start.
    pub offset: Option<i64>,
    pub display_artist: String,
    pub display_title: String,
    pub kind: String,
    pub line: Vec<LyricLine>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlainLyrics {
    pub artist: String,
    pub title: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct User {
    pub username: String,
    pub email: String,
    pub scrobbling_enabled: bool,
    pub max_bit_rate: Option<i64>,
    pub admin_role: bool,
    pub settings_role: bool,
    pub download_role: bool,
    pub upload_role: bool,
    pub playlist_role: bool,
    pub cover_art_role: bool,
    pub comment_role: bool,
    pub podcast_role: bool,
    pub stream_role: bool,
    pub jukebox_role: bool,
    pub share_role: bool,
    pub video_conversion_role: bool,
    pub ldap_authenticated: bool,
    pub folder: Vec<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct License {
    pub valid: bool,
    pub email: String,
    pub license_expires: Option<String>,
    pub trial_expires: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScanStatus {
    pub scanning: bool,
    pub count: Option<i64>,
    pub folder_count: Option<i64>,
    pub last_scan: Option<String>,
    pub scan_type: String,
    pub elapsed_time: Option<i64>,
    pub error: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Extension {
    pub name: String,
    pub versions: Vec<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Share {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub url: String,
    pub description: String,
    pub username: String,
    pub created: String,
    pub expires: Option<String>,
    pub last_visited: Option<String>,
    pub visit_count: Option<i64>,
    pub entry: Vec<Song>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Bookmark {
    pub position: i64,
    pub username: String,
    pub comment: String,
    pub created: String,
    pub changed: String,
    pub entry: Song,
}

/// The play queue, from either `getPlayQueue` or `getPlayQueueByIndex`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayQueue {
    /// The current song's id, from `getPlayQueue`.
    #[serde(deserialize_with = "text")]
    pub current: String,
    /// The current song's place, from `getPlayQueueByIndex`.
    pub current_index: Option<usize>,
    pub position: Option<i64>,
    pub changed: String,
    pub changed_by: String,
    pub entry: Vec<Song>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RadioStation {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub name: String,
    pub stream_url: String,
    #[serde(alias = "homepageUrl")]
    pub home_page_url: String,
    pub cover_art: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PodcastChannel {
    #[serde(deserialize_with = "text")]
    pub id: String,
    pub url: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub error_message: String,
    #[serde(deserialize_with = "text")]
    pub cover_art: String,
    pub original_image_url: String,
    pub episode: Vec<Song>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Jukebox {
    pub current_index: i64,
    pub playing: bool,
    pub gain: f32,
    pub position: Option<i64>,
    pub entry: Vec<Song>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatMessage {
    pub username: String,
    /// Milliseconds since 1970.
    pub time: i64,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SonicMatch {
    pub entry: Song,
    pub similarity: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TranscodeDecision {
    pub can_direct_play: bool,
    pub can_transcode: bool,
    pub transcode_reason: Vec<String>,
    pub error_reason: String,
    pub transcode_params: String,
    pub source_stream: Value,
    pub transcode_stream: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Starred {
    pub artist: Vec<Artist>,
    pub album: Vec<Album>,
    pub song: Vec<Song>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_downloaded_episodes_can_be_played() {
        let episode = |id: &str, status: &str| Song { stream_id: id.into(), status: status.into(), ..Song::default() };
        assert!(episode("7", "completed").is_downloaded());
        assert!(episode("7", "").is_downloaded());
        assert!(!episode("", "completed").is_downloaded());
        assert!(!episode("7", "skipped").is_downloaded());
    }

    #[test]
    fn numeric_ids_and_missing_fields_are_accepted() {
        let song: Song = serde_json::from_str(r#"{"id": 42, "title": "A", "unknown": []}"#).unwrap();
        assert_eq!(song.id, "42");
        assert_eq!(song.display_title(), "A");
        assert_eq!(song.duration, None);
    }

    #[test]
    fn a_station_page_is_found_under_either_spelling() {
        for name in ["homePageUrl", "homepageUrl"] {
            let station: RadioStation = serde_json::from_str(&format!(r#"{{"{name}": "https://a.test"}}"#)).unwrap();
            assert_eq!(station.home_page_url, "https://a.test", "{name}");
        }
    }
}
