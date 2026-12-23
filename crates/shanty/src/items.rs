//! What a row in the main list can be.

use serde_json::Value;
use shanty_api::models::{
    Album, Artist, Bookmark, ChatMessage, Genre, Named, Playlist, PodcastChannel, RadioStation, Share, Song, User,
};

use crate::{
    text::{clock, count, join},
    views::View,
};

#[derive(Clone)]
pub enum Item {
    /// A row that opens another view.
    Link {
        title: String,
        view: View,
    },
    Artist(Artist),
    Album(Album),
    Song(Song),
    /// A song in the history, by its history key.
    Played {
        key: u64,
        song: Song,
    },
    /// A song in the play queue, by its queue key.
    Queued {
        key: u64,
        song: Song,
        current: bool,
    },
    /// A song in a playlist or the jukebox, with its place counted from 0.
    Entry {
        song: Song,
        position: usize,
        /// Whether the jukebox is playing it.
        playing: bool,
    },
    Genre(Genre),
    Playlist(Playlist),
    Folder(Named),
    Directory(Song),
    Radio(RadioStation),
    Channel(PodcastChannel),
    Episode(Song),
    Bookmark(Bookmark),
    Share(Share),
    User(User),
    Chat(ChatMessage),
    /// A record from Navidrome's own API.
    Record {
        resource: &'static str,
        value: Value,
    },
    /// Goes back to what a folder was opened from.
    Up,
    /// Fetches the next page of the view it ends.
    More,
    /// Text with nothing to do.
    Note(String),
}

fn plural(number: Option<i64>, one: &str, many: &str) -> String {
    number.map(|n| count(n, one, many)).unwrap_or_default()
}

fn length(seconds: Option<i64>) -> String {
    seconds.and_then(|s| u64::try_from(s).ok()).filter(|s| *s > 0).map(clock).unwrap_or_default()
}

fn marks(starred: bool, rating: Option<i64>) -> [String; 2] {
    [
        if starred { "starred".into() } else { String::new() },
        rating.filter(|r| *r > 0).map(|r| count(r, "star rating", "stars")).unwrap_or_default(),
    ]
}

fn number_prefix(track: Option<i64>) -> String {
    track.filter(|t| *t > 0).map(|t| format!("{t}. ")).unwrap_or_default()
}

/// Title first, so typing to find and quick arrowing work.
pub fn song_label(song: &Song) -> String {
    let [starred, rating] = marks(song.starred.is_some(), song.user_rating);
    join(&[
        song.display_title().to_owned(),
        song.performer().to_owned(),
        song.album.clone(),
        length(song.duration),
        starred,
        rating,
        if song.explicit_status == "explicit" { "explicit".into() } else { String::new() },
    ])
}

/// What a text field of a record is, empty when missing.
pub fn field<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

/// A record's id, which some resources give as a number.
pub fn record_id(value: &Value) -> String {
    match value.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn record_label(resource: &str, value: &Value) -> String {
    let flag = |name: &str, text: &str| {
        if value.get(name).and_then(Value::as_bool) == Some(true) { text.to_owned() } else { String::new() }
    };
    let text = |name: &str| field(value, name).to_owned();
    let parts = match resource {
        "user" => vec![text("userName"), text("name"), flag("isAdmin", "administrator")],
        "player" => vec![text("name"), text("userName"), text("client"), flag("hasApiKey", "has API key")],
        "library" => {
            let songs = value.get("totalSongs").and_then(Value::as_i64);
            vec![text("name"), text("path"), plural(songs, "song", "songs")]
        }
        "transcoding" => vec![text("name"), text("targetFormat")],
        "plugin" => {
            let enabled = value.get("enabled").and_then(Value::as_bool) == Some(true);
            vec![text("id"), if enabled { "enabled" } else { "disabled" }.into(), text("lastError")]
        }
        "missing" => vec![text("title"), text("artist"), text("path")],
        "tag" => {
            let songs = value.get("songCount").and_then(Value::as_i64);
            vec![format!("{}: {}", text("tagName"), text("tagValue")), plural(songs, "song", "songs")]
        }
        "scrobble" => vec![text("title"), text("artist"), text("submissionTime"), text("playedAt")],
        _ => vec![text("name"), text("title"), record_id(value)],
    };
    join(&parts)
}

impl Item {
    /// Identifies a row across reloads, so the selection stays on it.
    pub fn key(&self, row: usize) -> String {
        let (kind, id) = match self {
            Self::Link { title, .. } => ("link", title.clone()),
            Self::Artist(a) => ("artist", a.id.clone()),
            Self::Album(a) => ("album", a.id.clone()),
            Self::Song(s) => ("song", s.id.clone()),
            Self::Queued { key, .. } => ("queued", key.to_string()),
            Self::Played { key, .. } => ("played", key.to_string()),
            Self::Entry { position, .. } => ("entry", position.to_string()),
            Self::Genre(g) => ("genre", g.value.clone()),
            Self::Playlist(p) => ("playlist", p.id.clone()),
            Self::Folder(f) => ("folder", f.id.clone()),
            Self::Directory(d) => ("directory", d.id.clone()),
            Self::Radio(r) => ("radio", r.id.clone()),
            Self::Channel(c) => ("channel", c.id.clone()),
            Self::Episode(e) => ("episode", e.id.clone()),
            Self::Bookmark(b) => ("bookmark", b.entry.id.clone()),
            Self::Share(s) => ("share", s.id.clone()),
            Self::User(u) => ("user", u.username.clone()),
            Self::Chat(m) => ("chat", format!("{}-{row}", m.time)),
            Self::Record { resource, value } => (*resource, record_id(value)),
            Self::Up => ("up", String::new()),
            Self::More => ("more", String::new()),
            Self::Note(text) => ("note", text.clone()),
        };
        format!("{kind}:{id}")
    }

    /// `numbered` puts track numbers first, which only helps inside an album.
    pub fn label(&self, numbered: bool) -> String {
        match self {
            Self::Link { title, .. } => title.clone(),
            Self::Artist(a) => {
                let [starred, rating] = marks(a.starred.is_some(), a.user_rating);
                join(&[a.name.clone(), plural(a.album_count, "album", "albums"), starred, rating])
            }
            Self::Album(a) => {
                let [starred, rating] = marks(a.starred.is_some(), a.user_rating);
                join(&[
                    a.display_name().to_owned(),
                    a.version.clone(),
                    a.performer().to_owned(),
                    a.year.filter(|y| *y > 0).map(|y| y.to_string()).unwrap_or_default(),
                    plural(a.song_count, "song", "songs"),
                    starred,
                    rating,
                ])
            }
            Self::Song(s) if numbered => format!("{}{}", number_prefix(s.track), song_label(s)),
            // Who else is listening, read first.
            Self::Song(s) if !s.username.is_empty() => format!("{} is playing {}", s.username, song_label(s)),
            Self::Song(s) => song_label(s),
            Self::Queued { song, current: playing, .. } | Self::Entry { song, playing, .. } => {
                if *playing {
                    format!("Playing: {}", song_label(song))
                } else {
                    song_label(song)
                }
            }
            Self::Played { song, .. } => song_label(song),
            Self::Genre(g) => join(&[
                g.value.clone(),
                plural(g.album_count, "album", "albums"),
                plural(g.song_count, "song", "songs"),
            ]),
            Self::Playlist(p) => join(&[
                p.name.clone(),
                plural(p.song_count, "song", "songs"),
                length(p.duration),
                p.owner.clone(),
                if p.public { "public".into() } else { String::new() },
                if p.readonly { "read only".into() } else { String::new() },
            ]),
            Self::Folder(f) => join(&[f.name.clone(), "music folder".into()]),
            // Folders from all over say where each one is.
            Self::Directory(d) if !d.description.is_empty() => {
                join(&[d.display_title().to_owned(), format!("folder in {}", d.description)])
            }
            Self::Directory(d) => join(&[d.display_title().to_owned(), "folder".into()]),
            Self::Radio(r) => join(std::slice::from_ref(&r.name)),
            Self::Channel(c) => join(&[c.title.clone(), c.status.clone(), c.error_message.clone()]),
            Self::Episode(e) => join(&[
                e.title.clone(),
                e.publish_date.chars().take(10).collect(),
                length(e.duration),
                e.status.clone(),
            ]),
            Self::Bookmark(b) => join(&[
                b.entry.display_title().to_owned(),
                b.entry.performer().to_owned(),
                format!("at {}", clock(u64::try_from(b.position / 1000).unwrap_or(0))),
                b.comment.clone(),
            ]),
            Self::Share(s) => join(&[
                if s.description.is_empty() {
                    s.entry.first().map(|e| e.display_title().to_owned()).unwrap_or_else(|| s.id.clone())
                } else {
                    s.description.clone()
                },
                s.username.clone(),
                plural(s.visit_count, "visit", "visits"),
                s.expires
                    .as_deref()
                    .map(|e| format!("expires {}", e.chars().take(10).collect::<String>()))
                    .unwrap_or_default(),
            ]),
            Self::User(u) => {
                join(&[u.username.clone(), if u.admin_role { "administrator".into() } else { String::new() }])
            }
            Self::Chat(m) => join(&[m.username.clone(), m.message.clone()]),
            Self::Record { resource, value } => record_label(resource, value),
            // In words too, as a screen reader may be set not to read the dots.
            Self::Up => ".. up a level".into(),
            Self::More => "More results, press Enter".into(),
            Self::Note(text) => text.clone(),
        }
    }

    /// The song this row is, if it is one.
    pub fn song(&self) -> Option<&Song> {
        match self {
            Self::Song(s)
            | Self::Episode(s)
            | Self::Played { song: s, .. }
            | Self::Queued { song: s, .. }
            | Self::Entry { song: s, .. } => Some(s),
            Self::Bookmark(b) => Some(&b.entry),
            _ => None,
        }
    }

    /// Whether Play, Play next and Add to queue make sense.
    pub fn playable(&self) -> bool {
        match self {
            Self::Link { .. } => false,
            Self::Record { resource, .. } => *resource == "scrobble",
            _ => {
                self.song().is_some()
                    || matches!(
                        self,
                        Self::Artist(_)
                            | Self::Album(_)
                            | Self::Playlist(_)
                            | Self::Genre(_)
                            | Self::Directory(_)
                            | Self::Radio(_)
                    )
            }
        }
    }

    /// The id `star` and `setRating` take.
    pub fn annotation_id(&self) -> Option<&str> {
        match self {
            Self::Artist(a) => Some(&a.id),
            Self::Album(a) => Some(&a.id),
            Self::Directory(d) => Some(&d.id),
            _ => self.song().map(|s| s.id.as_str()),
        }
    }

    pub fn starred(&self) -> bool {
        match self {
            Self::Artist(a) => a.starred.is_some(),
            Self::Album(a) => a.starred.is_some(),
            Self::Directory(d) => d.starred.is_some(),
            _ => self.song().is_some_and(|s| s.starred.is_some()),
        }
    }

    /// Everything known about the row.
    pub fn to_value(&self) -> Value {
        let value = match self {
            Self::Artist(a) => serde_json::to_value(a),
            Self::Album(a) => serde_json::to_value(a),
            Self::Genre(g) => serde_json::to_value(g),
            Self::Playlist(p) => serde_json::to_value(p),
            Self::Radio(r) => serde_json::to_value(r),
            Self::Channel(c) => serde_json::to_value(c),
            Self::Bookmark(b) => serde_json::to_value(b),
            Self::Share(s) => serde_json::to_value(s),
            Self::User(u) => serde_json::to_value(u),
            Self::Chat(m) => serde_json::to_value(m),
            Self::Directory(d) => serde_json::to_value(d),
            Self::Folder(f) => serde_json::to_value(f),
            Self::Record { value, .. } => Ok(value.clone()),
            _ => match self.song() {
                Some(song) => serde_json::to_value(song),
                None => Ok(Value::Null),
            },
        };
        let mut value = value.unwrap_or(Value::Null);
        // Lists of songs would bury the rest.
        if let Some(map) = value.as_object_mut() {
            for key in ["song", "entry", "album", "episode"] {
                if map.get(key).is_some_and(Value::is_array) {
                    map.remove(key);
                }
            }
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is said about a row mustn't become part of the song, which may be queued or copied.
    #[test]
    fn who_is_playing_a_song_is_only_in_its_label() {
        let song = Song { title: "Tune".into(), username: "sam".into(), ..Song::default() };
        let row = Item::Song(song.clone());
        assert_eq!(row.label(false), "sam is playing Tune");
        assert_eq!(row.song().map(Song::display_title), Some("Tune"));
        assert_eq!(Item::Queued { key: 1, song: song.clone(), current: false }.label(false), "Tune");
        let row = Item::Entry { song, position: 0, playing: true };
        assert_eq!(row.label(false), "Playing: Tune");
        assert_eq!(row.song().map(Song::display_title), Some("Tune"));
    }
}
