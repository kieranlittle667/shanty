//! Addresses outside the music server, such as internet radio stations. Nothing here sends
//! credentials.

use std::io::Read;

use url::Url;

use crate::{Error, MediaResponse, Result, http, safe_web_link};

const MAX_PLAYLIST: u64 = 256 * 1024;

fn get(address: &str) -> Result<MediaResponse> {
    let address = safe_web_link(address).ok_or(Error::BadAddress("only web addresses can be played"))?;
    let response = http::public_agent().get(&address).call().map_err(|e| http::transport_error(&e))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Error::Http(status));
    }
    let content_type =
        response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let content_length = response.body().content_length();
    Ok(MediaResponse {
        reader: Box::new(response.into_body().into_reader()),
        content_type,
        content_length,
        file_name: None,
    })
}

fn is_playlist(address: &str, content_type: &str) -> bool {
    let path = Url::parse(address).map(|u| u.path().to_ascii_lowercase()).unwrap_or_default();
    ["mpegurl", "scpls"].iter().any(|t| content_type.contains(t))
        || [".m3u", ".m3u8", ".pls"].iter().any(|e| path.ends_with(e))
}

/// The first web address in an M3U or PLS playlist.
fn first_entry(playlist: &str) -> Option<String> {
    playlist.lines().map(str::trim).find_map(|line| {
        let candidate = match line.split_once('=') {
            Some((key, value)) if key.to_ascii_lowercase().starts_with("file") => value,
            _ => line,
        };
        safe_web_link(candidate)
    })
}

/// Opens a radio station, following an M3U or PLS playlist to the stream it names.
pub fn open_radio(address: &str) -> Result<MediaResponse> {
    let mut address = address.to_owned();
    for _ in 0..3 {
        let response = get(&address)?;
        if !is_playlist(&address, &response.content_type) {
            return Ok(response);
        }
        let mut data = Vec::new();
        response
            .reader
            .take(MAX_PLAYLIST)
            .read_to_end(&mut data)
            .map_err(|_| Error::BadResponse("unreadable station playlist".into()))?;
        // Station names are often in an older encoding. The addresses are plain ASCII either way.
        let text = String::from_utf8_lossy(&data);
        if text.contains("#EXT-X-") {
            return Err(Error::BadResponse("HLS stations can't be played".into()));
        }
        address = first_entry(&text).ok_or_else(|| Error::BadResponse("empty station playlist".into()))?;
    }
    Err(Error::BadResponse("station playlists nested too deeply".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlists_give_their_first_web_address() {
        let pls = "[playlist]\nFile1=https://radio.example/stream\nTitle1=x";
        assert_eq!(first_entry(pls).as_deref(), Some("https://radio.example/stream"));
        let m3u = "#EXTM3U\n#EXTINF:-1,x\nfile:///etc/passwd\nhttp://radio.example/a";
        assert_eq!(first_entry(m3u).as_deref(), Some("http://radio.example/a"));
    }

    /// Serves a playlist whose title is Latin-1, then the station it names.
    #[test]
    fn a_playlist_that_is_not_utf8_still_opens() {
        use std::io::{BufRead, BufReader, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let stream = format!("{address}/live");
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let (kind, body) = if request.contains("/live") {
                    ("audio/mpeg", b"music".to_vec())
                } else {
                    let mut body = b"#EXTM3U\n#EXTINF:-1,Caf\xe9\n".to_vec();
                    body.extend(stream.as_bytes());
                    ("audio/x-mpegurl", body)
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(head.as_bytes()).and_then(|()| socket.write_all(&body)).unwrap();
            }
        });
        let mut found = String::new();
        open_radio(&address).unwrap().reader.read_to_string(&mut found).unwrap();
        assert_eq!(found, "music");
        server.join().unwrap();
    }
}
