//! Every endpoint of the OpenSubsonic API, including the ones Navidrome leaves out, so other
//! servers work too. A server that lacks one answers [`Error::NotSupported`].

use std::{
    fmt::Write as _,
    io::Read,
    sync::{PoisonError, RwLock},
};

use md5::{Digest, Md5};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ureq::{Agent, Body, http::Response};
use zeroize::Zeroizing;

use crate::{
    CLIENT_NAME, Error, PROTOCOL_VERSION, Result, ServerUrl,
    http::{self, MAX_API_BODY},
    models::*,
};

/// Request parameters. Names repeat for lists.
pub type Params = Vec<(&'static str, String)>;

/// How to sign in.
#[derive(Clone)]
pub enum Auth {
    /// A salted hash of the password, fresh for every request.
    Token { username: String, password: Zeroizing<String> },
    /// The password itself, hex encoded, for servers that can't check a token, such as some LDAP
    /// setups. Only allowed over `https`.
    Password { username: String, password: Zeroizing<String> },
    /// An OpenSubsonic API key.
    ApiKey(Zeroizing<String>),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Token { .. } => "Auth::Token(hidden)",
            Self::Password { .. } => "Auth::Password(hidden)",
            Self::ApiKey(_) => "Auth::ApiKey(hidden)",
        })
    }
}

/// A stream, download or picture.
pub struct MediaResponse {
    pub reader: Box<dyn Read + Send>,
    pub content_type: String,
    pub content_length: Option<u64>,
    /// The file name the server suggested, which is untrusted.
    pub file_name: Option<String>,
}

/// The most song IDs sent in one request. Servers built with current Go, Navidrome among them,
/// refuse a request with more than 10,000 parameters.
pub const MAX_IDS: usize = 5_000;

/// Parameters longer than this together are sent in the body, however the server takes them.
const MAX_QUERY: usize = 16 * 1024;

pub struct Subsonic {
    server: ServerUrl,
    auth: Auth,
    agent: Agent,
    extensions: RwLock<Vec<Extension>>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn salt() -> Result<String> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|_| Error::Io("no random numbers available".into()))?;
    Ok(hex(&bytes))
}

fn push_opt<T: ToString>(params: &mut Params, name: &'static str, value: Option<T>) {
    if let Some(value) = value {
        params.push((name, value.to_string()));
    }
}

fn push_all(params: &mut Params, name: &'static str, values: &[String]) {
    params.extend(values.iter().map(|v| (name, v.clone())));
}

fn carries_password(params: &Params) -> bool {
    params.iter().any(|(name, _)| *name == "password")
}

fn one(name: &'static str, value: &str) -> Params {
    vec![(name, value.to_owned())]
}

/// What to filter [`Subsonic::get_album_list2`] by.
#[derive(Debug, Clone, Default)]
pub struct AlbumQuery {
    /// `random`, `newest`, `highest`, `frequent`, `recent`, `alphabeticalByName`,
    /// `alphabeticalByArtist`, `starred`, `byYear` or `byGenre`.
    pub kind: String,
    pub size: u32,
    pub offset: u32,
    pub from_year: Option<i64>,
    pub to_year: Option<i64>,
    pub genre: Option<String>,
    pub music_folder: Option<String>,
}

impl AlbumQuery {
    fn params(&self) -> Params {
        let mut p =
            vec![("type", self.kind.clone()), ("size", self.size.to_string()), ("offset", self.offset.to_string())];
        push_opt(&mut p, "fromYear", self.from_year);
        push_opt(&mut p, "toYear", self.to_year);
        push_opt(&mut p, "genre", self.genre.as_ref());
        push_opt(&mut p, "musicFolderId", self.music_folder.as_ref());
        p
    }
}

/// Parameters of `stream`.
#[derive(Debug, Clone, Default)]
pub struct StreamOptions {
    /// Kilobits a second; `None` leaves it to the server.
    pub max_bit_rate: Option<u32>,
    /// A transcoding target such as `mp3`, or `raw` for the original file.
    pub format: Option<String>,
    /// Seconds to skip, for seeking in a transcoded stream.
    pub time_offset: Option<u64>,
    pub estimate_content_length: bool,
    /// `WxH`, for videos.
    pub size: Option<String>,
    pub converted: bool,
}

impl Subsonic {
    pub fn new(server: ServerUrl, auth: Auth) -> Result<Self> {
        if matches!(auth, Auth::Password { .. }) && !server.is_encrypted() {
            return Err(Error::InsecureAddress);
        }
        Ok(Self { server, auth, agent: http::api_agent(), extensions: RwLock::new(Vec::new()) })
    }

    pub fn server(&self) -> &ServerUrl {
        &self.server
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    /// Whether the server listed this OpenSubsonic extension when [`connect`](Self::connect) asked.
    pub fn supports(&self, extension: &str) -> bool {
        self.extensions.read().unwrap_or_else(PoisonError::into_inner).iter().any(|e| e.name == extension)
    }

    /// Asks what the server supports, then checks the credentials. Returns the server's kind and
    /// version, for display.
    pub fn connect(&self) -> Result<String> {
        match self.get_open_subsonic_extensions() {
            Ok(found) => {
                *self.extensions.write().unwrap_or_else(PoisonError::into_inner) = found;
            }
            // An original Subsonic server, which hasn't this endpoint.
            Err(Error::NotSupported | Error::Api { .. } | Error::Unauthorized) => {}
            Err(error) => return Err(error),
        }
        self.ping()
    }

    fn auth_params(&self) -> Result<Params> {
        let mut p: Params = vec![("v", PROTOCOL_VERSION.into()), ("c", CLIENT_NAME.into()), ("f", "json".into())];
        match &self.auth {
            Auth::Token { username, password } => {
                let salt = salt()?;
                let mut hash = Md5::new();
                hash.update(password.as_bytes());
                hash.update(salt.as_bytes());
                p.push(("u", username.clone()));
                p.push(("t", hex(&hash.finalize())));
                p.push(("s", salt));
            }
            Auth::Password { username, password } => {
                p.push(("u", username.clone()));
                p.push(("p", format!("enc:{}", hex(password.as_bytes()))));
            }
            Auth::ApiKey(key) => p.push(("apiKey", key.to_string())),
        }
        Ok(p)
    }

    fn send(&self, endpoint: &str, params: &Params) -> Result<Response<Body>> {
        let url = self.server.join(&format!("rest/{endpoint}"));
        let mut all = self.auth_params()?;
        all.extend(params.iter().cloned());
        // A password being set goes in the body even when the server doesn't advertise form posts,
        // since addresses end up in access logs.
        // An address has a length limit, past which building the request panics.
        let long = all.iter().map(|(name, value)| name.len() + value.len() + 2).sum::<usize>() > MAX_QUERY;
        let result = if self.supports("formPost") || carries_password(params) || long {
            self.agent.post(url.as_str()).send_form(all.iter().map(|(k, v)| (*k, v.as_str())))
        } else {
            let mut request = self.agent.get(url.as_str());
            for (name, value) in &all {
                request = request.query(*name, value);
            }
            request.call()
        };
        let response = result.map_err(|e| http::transport_error(&e))?;
        http::check_status(&url, &response)?;
        Ok(response)
    }

    /// Calls any endpoint and returns the whole `subsonic-response` object.
    pub fn call(&self, endpoint: &str, params: &Params) -> Result<Value> {
        let response = self.send(endpoint, params)?;
        let data = http::read_limited(response.into_body(), MAX_API_BODY)?;
        parse_envelope(&data)
    }

    fn done(&self, endpoint: &str, params: &Params) -> Result<()> {
        self.call(endpoint, params).map(drop)
    }

    /// The object under `key`, or its default when the server left it out.
    fn fetch<T: DeserializeOwned + Default>(&self, endpoint: &str, params: &Params, key: &str) -> Result<T> {
        let mut body = self.call(endpoint, params)?;
        match body.get_mut(key).map(Value::take) {
            Some(value) if !value.is_null() => Ok(serde_json::from_value(value)?),
            _ => Ok(T::default()),
        }
    }

    /// The list at `outer.inner`, empty when either is missing.
    fn list<T: DeserializeOwned>(&self, endpoint: &str, params: &Params, outer: &str, inner: &str) -> Result<Vec<T>> {
        let mut body = self.call(endpoint, params)?;
        match body.get_mut(outer).and_then(|o| o.get_mut(inner)).map(Value::take) {
            Some(value) if !value.is_null() => Ok(serde_json::from_value(value)?),
            _ => Ok(Vec::new()),
        }
    }

    fn media(&self, endpoint: &str, params: &Params) -> Result<MediaResponse> {
        let response = self.send(endpoint, params)?;
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let content_type = header("content-type").unwrap_or_default();
        let file_name = header("content-disposition").and_then(|v| disposition_file_name(&v));
        let content_length = header("content-length").and_then(|v| v.parse().ok());
        // An error arrives as an ordinary response in place of the media.
        if content_type.starts_with("application/json") || content_type.starts_with("text/xml") {
            let data = http::read_limited(response.into_body(), MAX_API_BODY)?;
            parse_envelope(&data)?;
            return Err(Error::BadResponse("expected media".into()));
        }
        Ok(MediaResponse {
            reader: Box::new(response.into_body().into_reader()),
            content_type,
            content_length,
            file_name,
        })
    }

    // System.

    /// Returns the server's kind and version.
    pub fn ping(&self) -> Result<String> {
        let body = self.call("ping", &Vec::new())?;
        let get = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or_default();
        let kind = if get("type").is_empty() { "subsonic" } else { get("type") };
        let version = if get("serverVersion").is_empty() { get("version") } else { get("serverVersion") };
        Ok(format!("{kind} {version}"))
    }

    pub fn get_license(&self) -> Result<License> {
        self.fetch("getLicense", &Vec::new(), "license")
    }

    pub fn get_open_subsonic_extensions(&self) -> Result<Vec<Extension>> {
        self.fetch("getOpenSubsonicExtensions", &Vec::new(), "openSubsonicExtensions")
    }

    /// The username an API key belongs to.
    pub fn token_info(&self) -> Result<String> {
        let info: Value = self.fetch("tokenInfo", &Vec::new(), "tokenInfo")?;
        Ok(info["username"].as_str().unwrap_or_default().to_owned())
    }

    // Browsing.

    pub fn get_music_folders(&self) -> Result<Vec<Named>> {
        self.list("getMusicFolders", &Vec::new(), "musicFolders", "musicFolder")
    }

    pub fn get_indexes(&self, music_folder: Option<&str>, if_modified_since: Option<i64>) -> Result<Indexes> {
        let mut p = Vec::new();
        push_opt(&mut p, "musicFolderId", music_folder);
        push_opt(&mut p, "ifModifiedSince", if_modified_since);
        self.fetch("getIndexes", &p, "indexes")
    }

    pub fn get_music_directory(&self, id: &str) -> Result<Directory> {
        self.fetch("getMusicDirectory", &one("id", id), "directory")
    }

    pub fn get_genres(&self) -> Result<Vec<Genre>> {
        self.list("getGenres", &Vec::new(), "genres", "genre")
    }

    /// Every artist, in the server's alphabetical grouping.
    pub fn get_artists(&self, music_folder: Option<&str>) -> Result<Vec<Artist>> {
        let mut p = Vec::new();
        push_opt(&mut p, "musicFolderId", music_folder);
        let index: Vec<ArtistIndex> = self.list("getArtists", &p, "artists", "index")?;
        Ok(index.into_iter().flat_map(|i| i.artist).collect())
    }

    pub fn get_artist(&self, id: &str) -> Result<Artist> {
        self.fetch("getArtist", &one("id", id), "artist")
    }

    pub fn get_album(&self, id: &str) -> Result<Album> {
        self.fetch("getAlbum", &one("id", id), "album")
    }

    pub fn get_song(&self, id: &str) -> Result<Song> {
        self.fetch("getSong", &one("id", id), "song")
    }

    pub fn get_videos(&self) -> Result<Vec<Song>> {
        self.list("getVideos", &Vec::new(), "videos", "video")
    }

    pub fn get_video_info(&self, id: &str) -> Result<Value> {
        self.fetch("getVideoInfo", &one("id", id), "videoInfo")
    }

    pub fn get_artist_info(&self, id: &str, count: Option<u32>, include_not_present: bool) -> Result<Info> {
        self.artist_info("getArtistInfo", "artistInfo", id, count, include_not_present)
    }

    pub fn get_artist_info2(&self, id: &str, count: Option<u32>, include_not_present: bool) -> Result<Info> {
        self.artist_info("getArtistInfo2", "artistInfo2", id, count, include_not_present)
    }

    fn artist_info(&self, endpoint: &str, key: &str, id: &str, count: Option<u32>, absent: bool) -> Result<Info> {
        let mut p = one("id", id);
        push_opt(&mut p, "count", count);
        p.push(("includeNotPresent", absent.to_string()));
        self.fetch(endpoint, &p, key)
    }

    pub fn get_album_info(&self, id: &str) -> Result<Info> {
        self.fetch("getAlbumInfo", &one("id", id), "albumInfo")
    }

    pub fn get_album_info2(&self, id: &str) -> Result<Info> {
        self.fetch("getAlbumInfo2", &one("id", id), "albumInfo")
    }

    pub fn get_similar_songs(&self, id: &str, count: u32) -> Result<Vec<Song>> {
        let mut p = one("id", id);
        p.push(("count", count.to_string()));
        self.list("getSimilarSongs", &p, "similarSongs", "song")
    }

    pub fn get_similar_songs2(&self, id: &str, count: u32) -> Result<Vec<Song>> {
        let mut p = one("id", id);
        p.push(("count", count.to_string()));
        self.list("getSimilarSongs2", &p, "similarSongs2", "song")
    }

    /// An artist's most popular songs. `artist_id` needs the `topSongsByArtistId` extension.
    pub fn get_top_songs(&self, artist: &str, artist_id: Option<&str>, count: u32) -> Result<Vec<Song>> {
        let mut p = vec![("count", count.to_string())];
        match artist_id.filter(|_| self.supports("topSongsByArtistId")) {
            Some(id) => p.push(("id", id.to_owned())),
            None => p.push(("artist", artist.to_owned())),
        }
        self.list("getTopSongs", &p, "topSongs", "song")
    }

    pub fn get_sonic_similar_tracks(&self, id: &str, count: u32) -> Result<Vec<SonicMatch>> {
        let mut p = one("id", id);
        p.push(("count", count.to_string()));
        self.fetch("getSonicSimilarTracks", &p, "sonicMatch")
    }

    pub fn find_sonic_path(&self, start_song: &str, end_song: &str, count: u32) -> Result<Vec<SonicMatch>> {
        let p = vec![
            ("startSongId", start_song.to_owned()),
            ("endSongId", end_song.to_owned()),
            ("count", count.to_string()),
        ];
        self.fetch("findSonicPath", &p, "sonicMatch")
    }

    // Lists.

    pub fn get_album_list(&self, query: &AlbumQuery) -> Result<Vec<Album>> {
        self.list("getAlbumList", &query.params(), "albumList", "album")
    }

    pub fn get_album_list2(&self, query: &AlbumQuery) -> Result<Vec<Album>> {
        self.list("getAlbumList2", &query.params(), "albumList2", "album")
    }

    pub fn get_random_songs(
        &self,
        size: u32,
        genre: Option<&str>,
        from_year: Option<i64>,
        to_year: Option<i64>,
        music_folder: Option<&str>,
    ) -> Result<Vec<Song>> {
        let mut p = vec![("size", size.to_string())];
        push_opt(&mut p, "genre", genre);
        push_opt(&mut p, "fromYear", from_year);
        push_opt(&mut p, "toYear", to_year);
        push_opt(&mut p, "musicFolderId", music_folder);
        self.list("getRandomSongs", &p, "randomSongs", "song")
    }

    pub fn get_songs_by_genre(
        &self,
        genre: &str,
        count: u32,
        offset: u32,
        music_folder: Option<&str>,
    ) -> Result<Vec<Song>> {
        let mut p = vec![("genre", genre.to_owned()), ("count", count.to_string()), ("offset", offset.to_string())];
        push_opt(&mut p, "musicFolderId", music_folder);
        self.list("getSongsByGenre", &p, "songsByGenre", "song")
    }

    pub fn get_now_playing(&self) -> Result<Vec<Song>> {
        self.list("getNowPlaying", &Vec::new(), "nowPlaying", "entry")
    }

    pub fn get_starred(&self, music_folder: Option<&str>) -> Result<Starred> {
        let mut p = Vec::new();
        push_opt(&mut p, "musicFolderId", music_folder);
        self.fetch("getStarred", &p, "starred")
    }

    pub fn get_starred2(&self, music_folder: Option<&str>) -> Result<Starred> {
        let mut p = Vec::new();
        push_opt(&mut p, "musicFolderId", music_folder);
        self.fetch("getStarred2", &p, "starred2")
    }

    // Search.

    #[allow(clippy::too_many_arguments)]
    pub fn search(
        &self,
        artist: Option<&str>,
        album: Option<&str>,
        title: Option<&str>,
        any: Option<&str>,
        count: u32,
        offset: u32,
        newer_than: Option<i64>,
    ) -> Result<LegacySearchResult> {
        let mut p = vec![("count", count.to_string()), ("offset", offset.to_string())];
        push_opt(&mut p, "artist", artist);
        push_opt(&mut p, "album", album);
        push_opt(&mut p, "title", title);
        push_opt(&mut p, "any", any);
        push_opt(&mut p, "newerThan", newer_than);
        self.fetch("search", &p, "searchResult")
    }

    pub fn search2(
        &self,
        query: &str,
        counts: [u32; 3],
        offsets: [u32; 3],
        music_folder: Option<&str>,
    ) -> Result<SearchResult> {
        let p = search_params(query, counts, offsets, music_folder);
        self.fetch("search2", &p, "searchResult2")
    }

    /// `counts` and `offsets` are for artists, albums and songs, in that order.
    pub fn search3(
        &self,
        query: &str,
        counts: [u32; 3],
        offsets: [u32; 3],
        music_folder: Option<&str>,
    ) -> Result<SearchResult> {
        let p = search_params(query, counts, offsets, music_folder);
        self.fetch("search3", &p, "searchResult3")
    }

    // Playlists.

    pub fn get_playlists(&self, username: Option<&str>) -> Result<Vec<Playlist>> {
        let mut p = Vec::new();
        push_opt(&mut p, "username", username);
        self.list("getPlaylists", &p, "playlists", "playlist")
    }

    pub fn get_playlist(&self, id: &str) -> Result<Playlist> {
        self.fetch("getPlaylist", &one("id", id), "playlist")
    }

    /// Makes a playlist from `name`, or replaces the songs of `playlist_id`.
    ///
    /// A new playlist can have any number of songs. Replacing goes in one request, so that a failure
    /// leaves the playlist as it was.
    pub fn create_playlist(
        &self,
        playlist_id: Option<&str>,
        name: Option<&str>,
        song_ids: &[String],
    ) -> Result<Playlist> {
        let first = if playlist_id.is_none() { song_ids.len().min(MAX_IDS) } else { song_ids.len() };
        let (first, rest) = song_ids.split_at(first);
        let mut p = Vec::new();
        push_opt(&mut p, "playlistId", playlist_id);
        push_opt(&mut p, "name", name);
        push_all(&mut p, "songId", first);
        let playlist: Playlist = self.fetch("createPlaylist", &p, "playlist")?;
        if !rest.is_empty() {
            if playlist.id.is_empty() {
                return Err(Error::BadResponse("the new playlist has no ID, so not every song was added".into()));
            }
            self.update_playlist(&playlist.id, None, None, None, rest, &[])?;
        }
        Ok(playlist)
    }

    pub fn update_playlist(
        &self,
        id: &str,
        name: Option<&str>,
        comment: Option<&str>,
        public: Option<bool>,
        add: &[String],
        remove_indexes: &[usize],
    ) -> Result<()> {
        let mut p = one("playlistId", id);
        push_opt(&mut p, "name", name);
        push_opt(&mut p, "comment", comment);
        push_opt(&mut p, "public", public);
        let (first, rest) = add.split_at(add.len().min(MAX_IDS));
        push_all(&mut p, "songIdToAdd", first);
        p.extend(remove_indexes.iter().map(|i| ("songIndexToRemove", i.to_string())));
        self.done("updatePlaylist", &p)?;
        for more in rest.chunks(MAX_IDS) {
            let mut p = one("playlistId", id);
            push_all(&mut p, "songIdToAdd", more);
            self.done("updatePlaylist", &p)?;
        }
        Ok(())
    }

    pub fn delete_playlist(&self, id: &str) -> Result<()> {
        self.done("deletePlaylist", &one("id", id))
    }

    // Media retrieval.

    pub fn stream(&self, id: &str, options: &StreamOptions) -> Result<MediaResponse> {
        let mut p = one("id", id);
        push_opt(&mut p, "maxBitRate", options.max_bit_rate);
        push_opt(&mut p, "format", options.format.as_ref());
        push_opt(&mut p, "timeOffset", options.time_offset);
        push_opt(&mut p, "size", options.size.as_ref());
        if options.estimate_content_length {
            p.push(("estimateContentLength", "true".into()));
        }
        if options.converted {
            p.push(("converted", "true".into()));
        }
        self.media("stream", &p)
    }

    pub fn download(&self, id: &str) -> Result<MediaResponse> {
        self.media("download", &one("id", id))
    }

    /// An HLS playlist, as text.
    pub fn hls(&self, id: &str, bit_rates: &[u32], audio_track: Option<&str>) -> Result<String> {
        let mut p = one("id", id);
        p.extend(bit_rates.iter().map(|b| ("bitRate", b.to_string())));
        push_opt(&mut p, "audioTrack", audio_track);
        let response = self.send("hls.m3u8", &p)?;
        let data = http::read_limited(response.into_body(), MAX_API_BODY)?;
        Ok(String::from_utf8_lossy(&data).into_owned())
    }

    pub fn get_captions(&self, id: &str, format: Option<&str>) -> Result<MediaResponse> {
        let mut p = one("id", id);
        push_opt(&mut p, "format", format);
        self.media("getCaptions", &p)
    }

    pub fn get_cover_art(&self, id: &str, size: Option<u32>) -> Result<MediaResponse> {
        let mut p = one("id", id);
        push_opt(&mut p, "size", size);
        self.media("getCoverArt", &p)
    }

    pub fn get_avatar(&self, username: &str) -> Result<MediaResponse> {
        self.media("getAvatar", &one("username", username))
    }

    pub fn get_lyrics(&self, artist: &str, title: &str) -> Result<PlainLyrics> {
        let p = vec![("artist", artist.to_owned()), ("title", title.to_owned())];
        self.fetch("getLyrics", &p, "lyrics")
    }

    /// Needs the `songLyrics` extension. `enhanced` asks for word timing, from its version 2.
    pub fn get_lyrics_by_song_id(&self, id: &str, enhanced: bool) -> Result<Vec<StructuredLyrics>> {
        let mut p = one("id", id);
        if enhanced {
            p.push(("enhanced", "true".into()));
        }
        self.list("getLyricsBySongId", &p, "lyricsList", "structuredLyrics")
    }

    /// Asks the server whether this client can play a song as it is. `client_info` describes what
    /// the client plays. Needs the `transcoding` extension.
    pub fn get_transcode_decision(
        &self,
        media_id: &str,
        media_type: &str,
        client_info: &Value,
    ) -> Result<TranscodeDecision> {
        let url = self.server.join("rest/getTranscodeDecision");
        let mut request = self.agent.post(url.as_str()).content_type("application/json");
        for (name, value) in self.auth_params()? {
            request = request.query(name, &value);
        }
        request = request.query("mediaId", media_id).query("mediaType", media_type);
        let response = request.send(serde_json::to_vec(client_info)?).map_err(|e| http::transport_error(&e))?;
        http::check_status(&url, &response)?;
        let data = http::read_limited(response.into_body(), MAX_API_BODY)?;
        let mut body = parse_envelope(&data)?;
        Ok(serde_json::from_value(body.get_mut("transcodeDecision").map(Value::take).unwrap_or_else(|| json!({})))?)
    }

    pub fn get_transcode_stream(
        &self,
        media_id: &str,
        media_type: &str,
        params: &str,
        offset: Option<u64>,
    ) -> Result<MediaResponse> {
        let mut p = vec![
            ("mediaId", media_id.to_owned()),
            ("mediaType", media_type.to_owned()),
            ("transcodeParams", params.to_owned()),
        ];
        push_opt(&mut p, "offset", offset);
        self.media("getTranscodeStream", &p)
    }

    // Annotation.

    /// Stars songs, albums and artists; the last two are for tag browsing.
    pub fn star(&self, ids: &[String], album_ids: &[String], artist_ids: &[String]) -> Result<()> {
        self.annotate("star", ids, album_ids, artist_ids)
    }

    pub fn unstar(&self, ids: &[String], album_ids: &[String], artist_ids: &[String]) -> Result<()> {
        self.annotate("unstar", ids, album_ids, artist_ids)
    }

    fn annotate(&self, endpoint: &str, ids: &[String], albums: &[String], artists: &[String]) -> Result<()> {
        let mut p = Vec::new();
        push_all(&mut p, "id", ids);
        push_all(&mut p, "albumId", albums);
        push_all(&mut p, "artistId", artists);
        self.done(endpoint, &p)
    }

    /// 1 to 5, or 0 to remove the rating.
    pub fn set_rating(&self, id: &str, rating: u8) -> Result<()> {
        let p = vec![("id", id.to_owned()), ("rating", rating.min(5).to_string())];
        self.done("setRating", &p)
    }

    /// `time_ms` is when it was listened to; `submission` false means "now playing".
    pub fn scrobble(&self, id: &str, time_ms: Option<i64>, submission: bool) -> Result<()> {
        let mut p = one("id", id);
        push_opt(&mut p, "time", time_ms);
        p.push(("submission", submission.to_string()));
        self.done("scrobble", &p)
    }

    /// `state` is `starting`, `playing`, `paused` or `stopped`. Needs the `playbackReport`
    /// extension.
    pub fn report_playback(
        &self,
        media_id: &str,
        media_type: &str,
        position_ms: u64,
        state: &str,
        rate: f32,
        ignore_scrobble: bool,
    ) -> Result<()> {
        let p = vec![
            ("mediaId", media_id.to_owned()),
            ("mediaType", media_type.to_owned()),
            ("positionMs", position_ms.to_string()),
            ("state", state.to_owned()),
            ("playbackRate", rate.to_string()),
            ("ignoreScrobble", ignore_scrobble.to_string()),
        ];
        self.done("reportPlayback", &p)
    }

    // Sharing.

    pub fn get_shares(&self) -> Result<Vec<Share>> {
        self.list("getShares", &Vec::new(), "shares", "share")
    }

    pub fn create_share(
        &self,
        ids: &[String],
        description: Option<&str>,
        expires_ms: Option<i64>,
    ) -> Result<Vec<Share>> {
        let mut p = Vec::new();
        push_all(&mut p, "id", ids);
        push_opt(&mut p, "description", description);
        push_opt(&mut p, "expires", expires_ms);
        self.list("createShare", &p, "shares", "share")
    }

    pub fn update_share(&self, id: &str, description: Option<&str>, expires_ms: Option<i64>) -> Result<()> {
        let mut p = one("id", id);
        push_opt(&mut p, "description", description);
        push_opt(&mut p, "expires", expires_ms);
        self.done("updateShare", &p)
    }

    pub fn delete_share(&self, id: &str) -> Result<()> {
        self.done("deleteShare", &one("id", id))
    }

    // Podcasts.

    pub fn get_podcasts(&self, id: Option<&str>, include_episodes: bool) -> Result<Vec<PodcastChannel>> {
        let mut p = vec![("includeEpisodes", include_episodes.to_string())];
        push_opt(&mut p, "id", id);
        self.list("getPodcasts", &p, "podcasts", "channel")
    }

    pub fn get_newest_podcasts(&self, count: u32) -> Result<Vec<Song>> {
        self.list("getNewestPodcasts", &one("count", &count.to_string()), "newestPodcasts", "episode")
    }

    pub fn get_podcast_episode(&self, id: &str) -> Result<Song> {
        self.fetch("getPodcastEpisode", &one("id", id), "podcastEpisode")
    }

    pub fn refresh_podcasts(&self) -> Result<()> {
        self.done("refreshPodcasts", &Vec::new())
    }

    pub fn create_podcast_channel(&self, url: &str) -> Result<()> {
        self.done("createPodcastChannel", &one("url", url))
    }

    pub fn delete_podcast_channel(&self, id: &str) -> Result<()> {
        self.done("deletePodcastChannel", &one("id", id))
    }

    pub fn delete_podcast_episode(&self, id: &str) -> Result<()> {
        self.done("deletePodcastEpisode", &one("id", id))
    }

    pub fn download_podcast_episode(&self, id: &str) -> Result<()> {
        self.done("downloadPodcastEpisode", &one("id", id))
    }

    // Jukebox.

    /// `action` is `get`, `status`, `set`, `start`, `stop`, `skip`, `add`, `clear`, `remove`,
    /// `shuffle` or `setGain`.
    pub fn jukebox_control(
        &self,
        action: &str,
        index: Option<usize>,
        offset: Option<u64>,
        ids: &[String],
        gain: Option<f32>,
    ) -> Result<Jukebox> {
        // Adding can go in several requests; each is answered with the jukebox as it then stands.
        let (ids, rest) = if action == "add" { ids.split_at(ids.len().min(MAX_IDS)) } else { (ids, &[][..]) };
        let mut p = one("action", action);
        push_opt(&mut p, "index", index);
        push_opt(&mut p, "offset", offset);
        push_all(&mut p, "id", ids);
        push_opt(&mut p, "gain", gain);
        let key = if action == "get" { "jukeboxPlaylist" } else { "jukeboxStatus" };
        let status = self.fetch("jukeboxControl", &p, key)?;
        if rest.is_empty() { Ok(status) } else { self.jukebox_control(action, None, None, rest, None) }
    }

    // Internet radio.

    pub fn get_internet_radio_stations(&self) -> Result<Vec<RadioStation>> {
        self.list("getInternetRadioStations", &Vec::new(), "internetRadioStations", "internetRadioStation")
    }

    pub fn create_internet_radio_station(&self, stream_url: &str, name: &str, home_page: Option<&str>) -> Result<()> {
        let mut p = vec![("streamUrl", stream_url.to_owned()), ("name", name.to_owned())];
        push_opt(&mut p, "homepageUrl", home_page);
        self.done("createInternetRadioStation", &p)
    }

    pub fn update_internet_radio_station(
        &self,
        id: &str,
        stream_url: &str,
        name: &str,
        home_page: Option<&str>,
    ) -> Result<()> {
        let mut p = vec![("id", id.to_owned()), ("streamUrl", stream_url.to_owned()), ("name", name.to_owned())];
        push_opt(&mut p, "homepageUrl", home_page);
        self.done("updateInternetRadioStation", &p)
    }

    pub fn delete_internet_radio_station(&self, id: &str) -> Result<()> {
        self.done("deleteInternetRadioStation", &one("id", id))
    }

    // Chat.

    pub fn get_chat_messages(&self, since_ms: Option<i64>) -> Result<Vec<ChatMessage>> {
        let mut p = Vec::new();
        push_opt(&mut p, "since", since_ms);
        self.list("getChatMessages", &p, "chatMessages", "chatMessage")
    }

    pub fn add_chat_message(&self, message: &str) -> Result<()> {
        self.done("addChatMessage", &one("message", message))
    }

    // Users.

    pub fn get_user(&self, username: &str) -> Result<User> {
        self.fetch("getUser", &one("username", username), "user")
    }

    pub fn get_users(&self) -> Result<Vec<User>> {
        self.list("getUsers", &Vec::new(), "users", "user")
    }

    /// `fields` are the roles and other settings, by their parameter names.
    pub fn create_user(&self, username: &str, password: &str, email: &str, fields: &Params) -> Result<()> {
        let mut p =
            vec![("username", username.to_owned()), ("password", password.to_owned()), ("email", email.to_owned())];
        p.extend(fields.iter().cloned());
        self.done("createUser", &p)
    }

    pub fn update_user(&self, username: &str, fields: &Params) -> Result<()> {
        let mut p = one("username", username);
        p.extend(fields.iter().cloned());
        self.done("updateUser", &p)
    }

    pub fn delete_user(&self, username: &str) -> Result<()> {
        self.done("deleteUser", &one("username", username))
    }

    pub fn change_password(&self, username: &str, password: &str) -> Result<()> {
        let p = vec![("username", username.to_owned()), ("password", password.to_owned())];
        self.done("changePassword", &p)
    }

    // Bookmarks and the play queue.

    pub fn get_bookmarks(&self) -> Result<Vec<Bookmark>> {
        self.list("getBookmarks", &Vec::new(), "bookmarks", "bookmark")
    }

    pub fn create_bookmark(&self, id: &str, position_ms: u64, comment: Option<&str>) -> Result<()> {
        let mut p = vec![("id", id.to_owned()), ("position", position_ms.to_string())];
        push_opt(&mut p, "comment", comment);
        self.done("createBookmark", &p)
    }

    pub fn delete_bookmark(&self, id: &str) -> Result<()> {
        self.done("deleteBookmark", &one("id", id))
    }

    /// The saved queue, by index when the server can, which keeps repeated songs apart.
    pub fn get_play_queue(&self) -> Result<PlayQueue> {
        if self.supports("indexBasedQueue") {
            self.get_play_queue_by_index()
        } else {
            self.fetch("getPlayQueue", &Vec::new(), "playQueue")
        }
    }

    pub fn get_play_queue_by_index(&self) -> Result<PlayQueue> {
        self.fetch("getPlayQueueByIndex", &Vec::new(), "playQueueByIndex")
    }

    /// Saves the queue; an empty one clears it.
    pub fn save_play_queue(&self, ids: &[String], current: Option<usize>, position_ms: u64) -> Result<()> {
        if self.supports("indexBasedQueue") {
            return self.save_play_queue_by_index(ids, current, position_ms);
        }
        let mut p = vec![("position", position_ms.to_string())];
        push_all(&mut p, "id", ids);
        push_opt(&mut p, "current", current.and_then(|i| ids.get(i)));
        self.done("savePlayQueue", &p)
    }

    pub fn save_play_queue_by_index(&self, ids: &[String], current: Option<usize>, position_ms: u64) -> Result<()> {
        let mut p = vec![("position", position_ms.to_string())];
        push_all(&mut p, "id", ids);
        push_opt(&mut p, "currentIndex", current);
        self.done("savePlayQueueByIndex", &p)
    }

    // Library scanning.

    pub fn get_scan_status(&self) -> Result<ScanStatus> {
        self.fetch("getScanStatus", &Vec::new(), "scanStatus")
    }

    pub fn start_scan(&self, full: bool) -> Result<ScanStatus> {
        let mut p = Vec::new();
        if full {
            // Navidrome's own parameter.
            p.push(("fullScan", "true".to_owned()));
        }
        self.fetch("startScan", &p, "scanStatus")
    }
}

fn search_params(query: &str, counts: [u32; 3], offsets: [u32; 3], folder: Option<&str>) -> Params {
    let mut p = vec![
        ("query", query.to_owned()),
        ("artistCount", counts[0].to_string()),
        ("albumCount", counts[1].to_string()),
        ("songCount", counts[2].to_string()),
        ("artistOffset", offsets[0].to_string()),
        ("albumOffset", offsets[1].to_string()),
        ("songOffset", offsets[2].to_string()),
    ];
    push_opt(&mut p, "musicFolderId", folder);
    p
}

/// Takes out nulls, which some servers send for what they don't have, so that they count as left out.
fn drop_nulls(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|_, field| !field.is_null());
            fields.values_mut().for_each(drop_nulls);
        }
        Value::Array(items) => {
            items.retain(|item| !item.is_null());
            items.iter_mut().for_each(drop_nulls);
        }
        _ => {}
    }
}

/// Unwraps `subsonic-response`, turning a failed one into an error.
fn parse_envelope(data: &[u8]) -> Result<Value> {
    let mut value: Value = serde_json::from_slice(data)?;
    let mut body = value
        .get_mut("subsonic-response")
        .map(Value::take)
        .ok_or_else(|| Error::BadResponse("not a Subsonic server".into()))?;
    if body.get("status").and_then(Value::as_str) == Some("ok") {
        drop_nulls(&mut body);
        return Ok(body);
    }
    let code = body["error"]["code"].as_i64().unwrap_or(0);
    let message: String = body["error"]["message"]
        .as_str()
        .unwrap_or("The server reported an error")
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect();
    Err(match code {
        40 | 44 => Error::Unauthorized,
        50 => Error::Forbidden,
        30 => Error::NotSupported,
        _ => Error::Api { code, message },
    })
}

/// The file name in a `Content-Disposition` header. The caller must still treat it as untrusted.
fn disposition_file_name(value: &str) -> Option<String> {
    // A quoted name can hold the `;` that otherwise ends a part, and `\` before a quote.
    let (mut parts, mut quoted, mut escaped) = (vec![String::new()], false, false);
    for c in value.chars() {
        if c == ';' && !quoted {
            parts.push(String::new());
            continue;
        }
        if c == '"' && !escaped {
            quoted = !quoted;
            continue;
        }
        if quoted && c == '\\' && !escaped {
            escaped = true;
            continue;
        }
        escaped = false;
        parts.last_mut()?.push(c);
    }
    parts.iter().find_map(|part| {
        let (key, name) = part.split_once('=')?;
        let name = name.trim();
        (key.trim().eq_ignore_ascii_case("filename") && !name.is_empty()).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Song;

    /// One null used to lose the whole list.
    #[test]
    fn nulls_count_as_left_out() {
        let answer = br#"{"subsonic-response": {"status": "ok", "randomSongs": {"song": [
            {"id": "1", "title": "One", "album": null, "isDir": null, "genres": null, "duration": null,
             "artists": [null, {"id": null, "name": "Sam"}]},
            null,
            {"id": "2", "title": null}
        ]}}}"#;
        let mut body = parse_envelope(answer).unwrap();
        let songs: Vec<Song> = serde_json::from_value(body["randomSongs"]["song"].take()).unwrap();
        assert_eq!(songs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["1", "2"]);
        assert_eq!((songs[0].title.as_str(), songs[0].artists[0].name.as_str()), ("One", "Sam"));
        assert!(songs[0].album.is_empty() && songs[0].duration.is_none() && songs[1].title.is_empty());
    }

    #[test]
    fn failed_envelopes_become_errors() {
        let bad = br#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"x"}}}"#;
        assert_eq!(parse_envelope(bad), Err(Error::Unauthorized));
        let other =
            br#"{"subsonic-response":{"status":"failed","error":{"code":70,"message":"data\u0007 not found"}}}"#;
        assert_eq!(parse_envelope(other), Err(Error::Api { code: 70, message: "data not found".into() }));
        assert!(parse_envelope(b"<html>").is_err());
    }

    #[test]
    fn download_names_are_read_from_the_header() {
        let name = |value: &str| disposition_file_name(value);
        assert_eq!(name("attachment; filename=\"a.mp3\"").as_deref(), Some("a.mp3"));
        assert_eq!(name("attachment; filename=a.mp3; size=3").as_deref(), Some("a.mp3"));
        assert_eq!(name("attachment; filename=\"One; Two.mp3\"").as_deref(), Some("One; Two.mp3"));
        assert_eq!(name("attachment; Filename=\"Say \\\"Hi\\\".mp3\"").as_deref(), Some("Say \"Hi\".mp3"));
        assert_eq!(name("attachment; filename=\"\""), None);
        assert_eq!(name("inline"), None);
    }

    #[test]
    fn new_passwords_are_never_put_in_the_address() {
        assert!(carries_password(&vec![("username", "a".into()), ("password", "b".into())]));
        assert!(!carries_password(&one("id", "password")));
    }

    #[test]
    fn secrets_are_not_printed() {
        let auth = Auth::Token { username: "someone".into(), password: Zeroizing::new("hunter2".into()) };
        assert!(!format!("{auth:?}").contains("hunter2"));
    }

    /// A server that answers `requests` requests and says what each one asked for.
    fn server(requests: usize) -> (Subsonic, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            (0..requests)
                .map(|_| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut first = String::new();
                    reader.read_line(&mut first).unwrap();
                    let mut header = String::new();
                    let mut length = 0;
                    while reader.read_line(&mut header).unwrap() > 2 {
                        if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap();
                        }
                        header.clear();
                    }
                    // The parameters are in the address or the body.
                    let mut sent = vec![0; length];
                    std::io::Read::read_exact(&mut reader, &mut sent).unwrap();
                    first.push_str(&String::from_utf8(sent).unwrap());
                    let body = r#"{"subsonic-response":{"status":"ok","playlist":{"id":"new"}}}"#;
                    let length = body.len();
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
                        .unwrap();
                    first
                })
                .collect()
        });
        let server = ServerUrl::parse(&address, false).unwrap();
        (Subsonic::new(server, Auth::ApiKey(Zeroizing::new("key".into()))).unwrap(), asked)
    }

    #[test]
    fn long_lists_of_songs_go_in_several_requests() {
        let ids: Vec<String> = (0..MAX_IDS * 2 + 1).map(|_| "s".into()).collect();
        let count = |request: &str, name: &str| request.matches(name).count();

        let (api, asked) = server(3);
        api.update_playlist("p", None, None, None, &ids, &[]).unwrap();
        let sent: Vec<usize> = asked.join().unwrap().iter().map(|r| count(r, "songIdToAdd=")).collect();
        assert_eq!(sent, [MAX_IDS, MAX_IDS, 1]);

        let (api, asked) = server(2);
        api.create_playlist(None, Some("Long"), &ids[..=MAX_IDS]).unwrap();
        let asked = asked.join().unwrap();
        assert_eq!(count(&asked[0], "songId="), MAX_IDS);
        assert!(asked[1].contains("updatePlaylist") && asked[1].contains("playlistId=new"));
        assert_eq!(count(&asked[1], "songIdToAdd="), 1);
    }

    #[test]
    fn legacy_password_needs_https() {
        let server = ServerUrl::parse("http://127.0.0.1:1", false).unwrap();
        let auth = Auth::Password { username: "a".into(), password: Zeroizing::new("b".into()) };
        assert!(matches!(Subsonic::new(server, auth), Err(Error::InsecureAddress)));
    }
}
