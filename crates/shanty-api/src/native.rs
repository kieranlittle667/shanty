//! Navidrome's own REST API, under `api/` and `auth/`, which does what the Subsonic API can't:
//! users, players, libraries, smart playlists, playlist files, missing files, plugins and more.
//!
//! Resources are returned as JSON values, because their shape changes between Navidrome versions.

use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};
use ureq::{Agent, Body, http::Response};
use zeroize::Zeroizing;

use crate::{
    Error, Result, ServerUrl,
    http::{self, MAX_API_BODY},
};

/// The header Navidrome reads the session token from, and refreshes it in.
const AUTH_HEADER: &str = "X-ND-Authorization";
/// The biggest picture Navidrome accepts for a playlist, artist or radio station is smaller.
const MAX_UPLOAD: usize = 20 * 1024 * 1024;

/// Which page of a list to fetch, in the form Navidrome's web player asks.
#[derive(Debug, Clone, Default)]
pub struct Page {
    pub start: u64,
    pub end: u64,
    pub sort: String,
    pub descending: bool,
    /// Field filters, such as `("name", "abba")` or `("missing", "false")`.
    pub filters: Vec<(String, String)>,
}

impl Page {
    pub fn new(start: u64, count: u64, sort: &str) -> Self {
        Self { start, end: start + count, sort: sort.to_owned(), ..Self::default() }
    }

    pub fn filter(mut self, name: &str, value: impl ToString) -> Self {
        self.filters.push((name.to_owned(), value.to_string()));
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct Items {
    pub items: Vec<Value>,
    /// How many there are in all, when the server says.
    pub total: Option<u64>,
}

/// Who signed in.
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub user_id: String,
    pub username: String,
    pub name: String,
    pub is_admin: bool,
}

pub struct Native {
    server: ServerUrl,
    agent: Agent,
    token: Mutex<Zeroizing<String>>,
    session: Session,
}

/// The playlist a `.nsp` file describes: its rules sit at the top level of the file, beside the
/// name and comment, where the server expects them under `rules`.
fn nsp_playlist(data: &[u8], file_name: &str) -> Result<Value> {
    let Ok(Value::Object(mut rules)) = serde_json::from_slice(data) else {
        return Err(Error::BadResponse("the file isn't a smart playlist".into()));
    };
    let name = rules.remove("name").filter(|n| n.as_str().is_some_and(|n| !n.is_empty()));
    let comment = rules.remove("comment").unwrap_or(Value::String(String::new()));
    let public = rules.remove("public").unwrap_or(Value::Bool(false));
    if !rules.contains_key("all") && !rules.contains_key("any") {
        return Err(Error::BadResponse("the file has no rules".into()));
    }
    Ok(json!({
        "name": name.unwrap_or_else(|| json!(file_name)),
        "comment": comment,
        "public": public,
        "rules": rules,
    }))
}

/// Percent encodes one path segment, so an id can never add segments or a query.
fn segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn post_credentials(server: &ServerUrl, path: &str, username: &str, password: &str) -> Result<Value> {
    let url = server.join(path);
    let body = Zeroizing::new(serde_json::to_vec(&json!({ "username": username, "password": password }))?);
    let response = http::api_agent()
        .post(url.as_str())
        .content_type("application/json")
        .send(body.as_slice())
        .map_err(|e| http::transport_error(&e))?;
    http::check_status(&url, &response)?;
    Ok(serde_json::from_slice(&http::read_limited(response.into_body(), MAX_API_BODY)?)?)
}

impl Native {
    pub fn login(server: ServerUrl, username: &str, password: &str) -> Result<Self> {
        let reply = post_credentials(&server, "auth/login", username, password)?;
        Self::from_reply(server, &reply)
    }

    /// Makes the first administrator of a server that has none, and signs in as them.
    pub fn create_admin(server: ServerUrl, username: &str, password: &str) -> Result<Self> {
        let reply = post_credentials(&server, "auth/createAdmin", username, password)?;
        Self::from_reply(server, &reply)
    }

    fn from_reply(server: ServerUrl, reply: &Value) -> Result<Self> {
        let get = |key: &str| reply[key].as_str().unwrap_or_default().to_owned();
        let token = get("token");
        if token.is_empty() {
            return Err(Error::BadResponse("no session token".into()));
        }
        Ok(Self {
            server,
            agent: http::api_agent(),
            token: Mutex::new(Zeroizing::new(token)),
            session: Session {
                user_id: get("id"),
                username: get("username"),
                name: get("name"),
                is_admin: reply["isAdmin"].as_bool().unwrap_or(false),
            },
        })
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    fn bearer(&self) -> String {
        let token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        format!("Bearer {}", token.as_str())
    }

    fn finish(
        &self,
        url: &url::Url,
        result: std::result::Result<Response<Body>, ureq::Error>,
    ) -> Result<Response<Body>> {
        let response = result.map_err(|e| http::transport_error(&e))?;
        if let Some(fresh) = response.headers().get(AUTH_HEADER).and_then(|v| v.to_str().ok()) {
            let mut token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
            *token = Zeroizing::new(fresh.trim_start_matches("Bearer ").to_owned());
        }
        http::check_status(url, &response)?;
        Ok(response)
    }

    fn url(&self, path: &str) -> url::Url {
        self.server.join(&format!("api/{path}"))
    }

    fn get_raw(&self, path: &str, query: &[(String, String)], accept: &str) -> Result<Response<Body>> {
        let url = self.url(path);
        let mut request = self.agent.get(url.as_str()).header(AUTH_HEADER, self.bearer()).header("Accept", accept);
        for (name, value) in query {
            request = request.query(name, value);
        }
        self.finish(&url, request.call())
    }

    fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        content_type: &str,
        body: &[u8],
    ) -> Result<Response<Body>> {
        let url = self.url(path);
        let result = match method {
            Method::Post | Method::Put => {
                let mut request =
                    if method == Method::Post { self.agent.post(url.as_str()) } else { self.agent.put(url.as_str()) };
                request = request.header(AUTH_HEADER, self.bearer()).content_type(content_type);
                for (name, value) in query {
                    request = request.query(name, value);
                }
                request.send(body)
            }
            Method::Delete => {
                let mut request = self.agent.delete(url.as_str()).header(AUTH_HEADER, self.bearer());
                for (name, value) in query {
                    request = request.query(name, value);
                }
                request.call()
            }
        };
        self.finish(&url, result)
    }

    fn json_of(response: Response<Body>) -> Result<Value> {
        let data = http::read_limited(response.into_body(), MAX_API_BODY)?;
        if data.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&data)?)
    }

    fn get(&self, path: &str, query: &[(String, String)]) -> Result<Value> {
        Self::json_of(self.get_raw(path, query, "application/json")?)
    }

    fn write(&self, method: Method, path: &str, body: &Value) -> Result<Value> {
        let body = Zeroizing::new(serde_json::to_vec(body)?);
        Self::json_of(self.send(method, path, &[], "application/json", &body)?)
    }

    fn remove(&self, path: &str, query: &[(String, String)]) -> Result<()> {
        self.send(Method::Delete, path, query, "", &[]).map(drop)
    }

    // Generic resources: `song`, `album`, `artist`, `genre`, `tag`, `scrobble`, `user`, `player`,
    // `transcoding`, `radio`, `share`, `playlist`, `library`, `plugin`, `missing`, `translation`.

    pub fn list(&self, resource: &str, page: &Page) -> Result<Items> {
        self.list_path(&segment(resource), page)
    }

    fn list_path(&self, path: &str, page: &Page) -> Result<Items> {
        let mut query = vec![("_start".to_owned(), page.start.to_string())];
        if page.end > page.start {
            query.push(("_end".into(), page.end.to_string()));
        }
        if !page.sort.is_empty() {
            query.push(("_sort".into(), page.sort.clone()));
            query.push(("_order".into(), if page.descending { "DESC" } else { "ASC" }.into()));
        }
        query.extend(page.filters.iter().cloned());
        let response = self.get_raw(path, &query, "application/json")?;
        let total = response.headers().get("x-total-count").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
        let items = match Self::json_of(response)? {
            Value::Array(items) => items,
            Value::Null => Vec::new(),
            _ => return Err(Error::BadResponse("expected a list".into())),
        };
        Ok(Items { items, total })
    }

    pub fn item(&self, resource: &str, id: &str) -> Result<Value> {
        self.get(&format!("{}/{}", segment(resource), segment(id)), &[])
    }

    pub fn create(&self, resource: &str, body: &Value) -> Result<Value> {
        self.write(Method::Post, &segment(resource), body)
    }

    pub fn update(&self, resource: &str, id: &str, body: &Value) -> Result<Value> {
        self.write(Method::Put, &format!("{}/{}", segment(resource), segment(id)), body)
    }

    pub fn delete(&self, resource: &str, id: &str) -> Result<()> {
        self.remove(&format!("{}/{}", segment(resource), segment(id)), &[])
    }

    // Playlists.

    /// Makes a playlist from the contents of an M3U file, and returns it as M3U.
    pub fn import_m3u(&self, m3u: &[u8]) -> Result<()> {
        if m3u.len() > MAX_UPLOAD {
            return Err(Error::TooLarge);
        }
        self.send(Method::Post, "playlist", &[], "audio/x-mpegurl", m3u).map(drop)
    }

    /// Makes a smart playlist from a `.nsp` file, which is not an M3U and so needs sending as its
    /// rules. `file_name` names it if the file doesn't.
    pub fn import_nsp(&self, data: &[u8], file_name: &str) -> Result<()> {
        if data.len() > MAX_UPLOAD {
            return Err(Error::TooLarge);
        }
        self.create("playlist", &nsp_playlist(data, file_name)?).map(drop)
    }

    pub fn export_m3u(&self, playlist_id: &str) -> Result<Vec<u8>> {
        let path = format!("playlist/{}/tracks", segment(playlist_id));
        let response = self.get_raw(&path, &[], "audio/x-mpegurl")?;
        http::read_limited(response.into_body(), MAX_API_BODY)
    }

    pub fn playlist_tracks(&self, playlist_id: &str, page: &Page) -> Result<Items> {
        self.list_path(&format!("playlist/{}/tracks", segment(playlist_id)), page)
    }

    pub fn playlist_track(&self, playlist_id: &str, position: &str) -> Result<Value> {
        self.get(&format!("playlist/{}/tracks/{}", segment(playlist_id), segment(position)), &[])
    }

    /// Adds songs, whole albums, whole artists or discs (`{albumId, discNumber}`).
    pub fn add_to_playlist(
        &self,
        playlist_id: &str,
        song_ids: &[String],
        album_ids: &[String],
        artist_ids: &[String],
        discs: &[Value],
    ) -> Result<u64> {
        let body = json!({ "ids": song_ids, "albumIds": album_ids, "artistIds": artist_ids, "discs": discs });
        let reply = self.write(Method::Post, &format!("playlist/{}/tracks", segment(playlist_id)), &body)?;
        Ok(reply["added"].as_u64().unwrap_or(0))
    }

    /// `positions` are the tracks' ids within the playlist.
    pub fn remove_from_playlist(&self, playlist_id: &str, positions: &[String]) -> Result<()> {
        let query: Vec<_> = positions.iter().map(|p| ("id".to_owned(), p.clone())).collect();
        self.remove(&format!("playlist/{}/tracks", segment(playlist_id)), &query)
    }

    /// Moves the track at `position` so that it ends up at `new_position`, both counted from 1.
    pub fn move_in_playlist(&self, playlist_id: &str, position: usize, new_position: usize) -> Result<()> {
        let path = format!("playlist/{}/tracks/{position}", segment(playlist_id));
        self.write(Method::Put, &path, &json!({ "insert_before": new_position.to_string() })).map(drop)
    }

    pub fn song_playlists(&self, song_id: &str) -> Result<Vec<Value>> {
        match self.get(&format!("song/{}/playlists", segment(song_id)), &[])? {
            Value::Array(items) => Ok(items),
            _ => Ok(Vec::new()),
        }
    }

    // Pictures, for `playlist`, `artist` and `radio`.

    pub fn upload_image(&self, resource: &str, id: &str, file_name: &str, data: &[u8]) -> Result<()> {
        if data.len() > MAX_UPLOAD {
            return Err(Error::TooLarge);
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Io("no random numbers available".into()))?;
        let boundary: String = random.iter().map(|b| format!("{b:02x}")).collect();
        // Quotes and line breaks would end the header early.
        let name: String = file_name.chars().filter(|c| !c.is_control() && !matches!(c, '"' | '\\')).collect();
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let path = format!("{}/{}/image", segment(resource), segment(id));
        let content_type = format!("multipart/form-data; boundary={boundary}");
        self.send(Method::Post, &path, &[], &content_type, &body).map(drop)
    }

    pub fn delete_image(&self, resource: &str, id: &str) -> Result<()> {
        self.remove(&format!("{}/{}/image", segment(resource), segment(id)), &[])
    }

    // The queue Navidrome's web player shares between devices.

    pub fn queue(&self) -> Result<Value> {
        self.get("queue", &[])
    }

    pub fn save_queue(&self, song_ids: &[String], current: usize, position_ms: u64) -> Result<()> {
        let body = json!({ "ids": song_ids, "current": current, "position": position_ms });
        self.write(Method::Post, "queue", &body).map(drop)
    }

    /// Changes only the parts given.
    pub fn update_queue(
        &self,
        song_ids: Option<&[String]>,
        current: Option<usize>,
        position_ms: Option<u64>,
    ) -> Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(ids) = song_ids {
            body.insert("ids".into(), json!(ids));
        }
        if let Some(current) = current {
            body.insert("current".into(), json!(current));
        }
        if let Some(position) = position_ms {
            body.insert("position".into(), json!(position));
        }
        self.write(Method::Put, "queue", &Value::Object(body)).map(drop)
    }

    pub fn clear_queue(&self) -> Result<()> {
        self.remove("queue", &[])
    }

    // Maintenance and information.

    /// Forgets missing files. An empty list means all of them.
    pub fn delete_missing(&self, ids: &[String]) -> Result<()> {
        let query: Vec<_> = ids.iter().map(|id| ("id".to_owned(), id.clone())).collect();
        self.remove("missing", &query)
    }

    pub fn keep_alive(&self) -> Result<()> {
        self.get("keepalive/keepalive", &[]).map(drop)
    }

    /// When Navidrome last sent its anonymous usage report.
    pub fn insights(&self) -> Result<Value> {
        self.get("insights/status", &[])
    }

    /// A file's raw tags. Administrators only.
    pub fn inspect(&self, song_id: &str) -> Result<Value> {
        self.get("inspect", &[("id".into(), song_id.into())])
    }

    pub fn config(&self) -> Result<Value> {
        self.get("config/config", &[])
    }

    /// Fetches artwork and outside information again. `kind` is Navidrome's short form: `ar`
    /// artist, `al` album, `mf` song, `pl` playlist, `ra` radio station.
    pub fn refresh_metadata(&self, kind: &str, id: &str) -> Result<()> {
        let path = format!("metadata/{}/{}/refresh", segment(kind), segment(id));
        self.send(Method::Post, &path, &[], "application/json", &[]).map(drop)
    }

    pub fn user_libraries(&self, user_id: &str) -> Result<Value> {
        self.get(&format!("user/{}/library", segment(user_id)), &[])
    }

    pub fn set_user_libraries(&self, user_id: &str, library_ids: &[i64]) -> Result<()> {
        let path = format!("user/{}/library", segment(user_id));
        self.write(Method::Put, &path, &json!({ "libraryIds": library_ids })).map(drop)
    }

    pub fn rescan_plugins(&self) -> Result<()> {
        self.send(Method::Post, "plugin/rescan", &[], "application/json", &[]).map(drop)
    }

    // Quick Connect: approving another app's sign-in with a short code.

    pub fn quick_connect_lookup(&self, code: &str) -> Result<Value> {
        self.get("quickconnect", &[("code".into(), code.into())])
    }

    pub fn quick_connect_authorize(&self, code: &str) -> Result<()> {
        self.write(Method::Post, "quickconnect/authorize", &json!({ "code": code })).map(drop)
    }

    /// The live event stream, which [`crate::events::read_events`] reads.
    pub(crate) fn event_stream(&self) -> Result<Response<Body>> {
        self.get_raw("events", &[], "text/event-stream")
    }

    /// Whether the account is linked to `lastfm` or `listenbrainz`.
    pub fn scrobbler_link_status(&self, service: &str) -> Result<Value> {
        self.get(&format!("{}/link", segment(service)), &[])
    }

    /// Stores a ListenBrainz token on the server.
    pub fn link_listenbrainz(&self, token: &str) -> Result<()> {
        self.write(Method::Put, "listenbrainz/link", &json!({ "token": token })).map(drop)
    }

    pub fn unlink_scrobbler(&self, service: &str) -> Result<()> {
        self.remove(&format!("{}/link", segment(service)), &[])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Post,
    Put,
    Delete,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smart_playlist_file_becomes_rules() {
        let file = br#"{"name":"Loved","all":[{"is":{"loved":true}}],"sort":"title","limit":25}"#;
        let made = nsp_playlist(file, "from file").unwrap();
        assert_eq!(made["name"], "Loved");
        assert_eq!(made["rules"]["all"][0]["is"]["loved"], true);
        assert_eq!(made["rules"]["limit"], 25);
        assert!(made["rules"].get("name").is_none());
        let unnamed = nsp_playlist(br#"{"any":[]}"#, "from file").unwrap();
        assert_eq!(unnamed["name"], "from file");
        assert!(nsp_playlist(b"#EXTM3U", "x").is_err());
        assert!(nsp_playlist(br#"{"name":"x"}"#, "x").is_err());
    }

    #[test]
    fn ids_cannot_escape_their_path_segment() {
        assert_eq!(segment("../user?x=1#"), "%2E%2E%2Fuser%3Fx%3D1%23");
        assert_eq!(segment("aB9-_~"), "aB9-_~");
    }
}
