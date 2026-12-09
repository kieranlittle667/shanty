//! A small web server that gives one player the songs it is asked to play.
//!
//! Each song is served at an address made of 128 random bits, only to the player's own address,
//! and only for as long as it is published. The server's address and sign-in details never leave
//! this computer.

use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const MAX_HEAD: usize = 8 * 1024;
const MAX_CONNECTIONS: usize = 8;

/// A song's audio on its way.
pub struct Body {
    pub reader: Box<dyn Read + Send>,
    /// Its size in bytes, if known. Without it the player can't skip ahead by itself.
    pub length: Option<u64>,
}

/// Gets a song's audio, whenever the player asks for it.
pub type Open = Arc<dyn Fn() -> io::Result<Body> + Send + Sync>;

#[derive(Clone)]
struct Item {
    content_type: String,
    open: Open,
    /// Whether the player has asked for the audio.
    asked: Arc<AtomicBool>,
}

struct Shared {
    player: IpAddr,
    items: Mutex<HashMap<String, Item>>,
    stopping: AtomicBool,
    connections: AtomicUsize,
}

pub struct Relay {
    shared: Arc<Shared>,
    address: SocketAddr,
}

fn token() -> String {
    let mut bytes = [0u8; 16];
    // Without randomness an address could be guessed, so serve nothing rather than that.
    getrandom::fill(&mut bytes).map_or_else(|_| String::new(), |()| bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The address of this computer that the player can reach.
fn own_address(player: IpAddr) -> io::Result<Ipv4Addr> {
    let IpAddr::V4(player) = player else {
        return Err(io::Error::other("only IPv4 players are supported"));
    };
    // Connecting a datagram socket sends nothing, but makes the system choose the route.
    let probe = UdpSocket::bind("0.0.0.0:0")?;
    probe.connect(SocketAddr::from((player, 9)))?;
    match probe.local_addr()?.ip() {
        IpAddr::V4(own) if !own.is_unspecified() => Ok(own),
        _ => Err(io::Error::other("no route to the player")),
    }
}

impl Relay {
    /// Starts serving `player`, from the address of this computer it can reach.
    pub fn start(player: IpAddr) -> io::Result<Self> {
        Self::start_on(own_address(player)?, player)
    }

    fn start_on(own: Ipv4Addr, player: IpAddr) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((own, 0)))?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Shared {
            player,
            items: Mutex::new(HashMap::new()),
            stopping: AtomicBool::new(false),
            connections: AtomicUsize::new(0),
        });
        let serving = Arc::clone(&shared);
        thread::Builder::new().name("relay".into()).spawn(move || {
            for stream in listener.incoming() {
                if serving.stopping.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                // Anything but the player is turned away without a word.
                if stream.peer_addr().map(|p| p.ip()).ok() != Some(serving.player) {
                    continue;
                }
                if serving.connections.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    serving.connections.fetch_sub(1, Ordering::AcqRel);
                    continue;
                }
                let shared = Arc::clone(&serving);
                let spawned = thread::Builder::new().name("relay-client".into()).spawn(move || {
                    if let Err(error) = serve(stream, &shared) {
                        tracing::debug!(%error, "relay connection ended");
                    }
                    shared.connections.fetch_sub(1, Ordering::AcqRel);
                });
                if spawned.is_err() {
                    serving.connections.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })?;
        Ok(Self { shared, address })
    }

    /// Makes a song available, and returns the address to give the player. `extension` is only
    /// for players that judge a song by its address.
    pub fn publish(&self, content_type: &str, extension: &str, open: Open) -> io::Result<String> {
        let token = token();
        if token.is_empty() {
            return Err(io::Error::other("couldn't make a random address"));
        }
        let extension: String = extension.chars().filter(char::is_ascii_alphanumeric).take(5).collect();
        let name = if extension.is_empty() { token.clone() } else { format!("{token}.{extension}") };
        self.shared
            .items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(token, Item { content_type: content_type.to_owned(), open, asked: Arc::default() });
        Ok(format!("http://{}/{name}", self.address))
    }

    /// Whether the player has asked for the audio of a song given out by `publish`.
    pub fn asked(&self, url: &str) -> bool {
        let items = self.shared.items.lock().unwrap_or_else(PoisonError::into_inner);
        token_of(url).and_then(|t| items.get(&t)).is_some_and(|item| item.asked.load(Ordering::Acquire))
    }

    /// Stops serving a song given out by `publish`.
    pub fn withdraw(&self, url: &str) {
        if let Some(token) = token_of(url) {
            self.shared.items.lock().unwrap_or_else(PoisonError::into_inner).remove(&token);
        }
    }

    /// The address players are given for songs, up to the final slash.
    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        // The server is waiting for a visitor; this one tells it to stop.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
    }
}

/// The 32 hex digits in the last part of an address.
fn token_of(url: &str) -> Option<String> {
    let name = url.rsplit('/').next()?;
    let token = name.split('.').next()?;
    (token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit())).then(|| token.to_owned())
}

/// The request line and headers, as lines.
fn read_head(stream: &mut TcpStream) -> io::Result<Vec<String>> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(io::Error::other("the request was too long"));
        }
        if stream.read(&mut byte)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&head).lines().map(str::to_owned).filter(|l| !l.is_empty()).collect())
}

fn reply(stream: &mut TcpStream, status: &str, headers: &[(&str, String)]) -> io::Result<()> {
    let mut text = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    for (name, value) in headers {
        text += &format!("{name}: {value}\r\n");
    }
    text += "\r\n";
    stream.write_all(text.as_bytes())
}

/// The first byte asked for in `Range: bytes=N-`, or with an end, which is ignored.
fn range_start(lines: &[String]) -> Option<u64> {
    let value = lines.iter().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.trim().eq_ignore_ascii_case("range").then(|| value.trim().to_owned())
    })?;
    let spec = value.strip_prefix("bytes=")?;
    // A list of ranges, or the last bytes, are rare enough to answer with the whole song.
    if spec.contains(',') {
        return None;
    }
    spec.split_once('-')?.0.trim().parse().ok()
}

fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let lines = read_head(&mut stream)?;
    let mut request = lines.first().map(String::as_str).unwrap_or_default().split_whitespace();
    let (method, target) = (request.next().unwrap_or_default(), request.next().unwrap_or_default());
    if method != "GET" && method != "HEAD" {
        return reply(&mut stream, "405 Method Not Allowed", &[("Allow", "GET, HEAD".into())]);
    }
    let item = token_of(target)
        .filter(|_| target.starts_with('/') && !target.contains(".."))
        .and_then(|t| shared.items.lock().unwrap_or_else(PoisonError::into_inner).get(&t).cloned());
    let Some(item) = item else {
        return reply(&mut stream, "404 Not Found", &[]);
    };
    if method == "GET" {
        item.asked.store(true, Ordering::Release);
    }
    let mut body = match (item.open)() {
        Ok(body) => body,
        Err(error) => {
            tracing::warn!(%error, "couldn't get a song for the player");
            return reply(&mut stream, "502 Bad Gateway", &[]);
        }
    };
    let mut headers =
        vec![("Content-Type", item.content_type.clone()), ("transferMode.dlna.org", "Streaming".to_owned())];
    let mut status = "200 OK";
    let mut skip = 0;
    match body.length {
        Some(length) => {
            headers.push(("Accept-Ranges", "bytes".into()));
            headers.push((
                "contentFeatures.dlna.org",
                "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000".into(),
            ));
            match range_start(&lines) {
                Some(start) if start >= length => {
                    return reply(
                        &mut stream,
                        "416 Range Not Satisfiable",
                        &[("Content-Range", format!("bytes */{length}"))],
                    );
                }
                Some(start) if start > 0 => {
                    status = "206 Partial Content";
                    skip = start;
                    headers.push(("Content-Range", format!("bytes {start}-{}/{length}", length - 1)));
                    headers.push(("Content-Length", (length - start).to_string()));
                }
                _ => headers.push(("Content-Length", length.to_string())),
            }
        }
        None => {
            headers.push(("Accept-Ranges", "none".into()));
            headers.push((
                "contentFeatures.dlna.org",
                "DLNA.ORG_OP=00;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000".into(),
            ));
        }
    }
    reply(&mut stream, status, &headers)?;
    if method == "HEAD" {
        return Ok(());
    }
    if skip > 0 {
        io::copy(&mut body.reader.by_ref().take(skip), &mut io::sink())?;
    }
    io::copy(&mut body.reader, &mut stream)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn get(address: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).into_owned()
    }

    fn relay_with(data: &'static [u8], known: bool) -> (Relay, String) {
        // The test visitor is this computer, so it plays the part of the player.
        let own = own_address(IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        let relay = Relay::start(IpAddr::V4(own)).unwrap();
        let open: Open = Arc::new(move || {
            Ok(Body { reader: Box::new(Cursor::new(data)), length: known.then_some(data.len() as u64) })
        });
        let url = relay.publish("audio/flac", "flac", open).unwrap();
        (relay, url)
    }

    #[test]
    fn serves_a_song_whole_and_from_a_byte() {
        let (relay, url) = relay_with(b"0123456789", true);
        let path = url.rsplit_once(&relay.address().to_string()).unwrap().1.to_owned();
        let whole = get(relay.address(), &format!("GET {path} HTTP/1.1\r\n\r\n"));
        assert!(whole.starts_with("HTTP/1.1 200 OK"), "{whole}");
        assert!(whole.contains("Content-Length: 10") && whole.ends_with("0123456789"));
        let part = get(relay.address(), &format!("GET {path} HTTP/1.1\r\nRange: bytes=4-\r\n\r\n"));
        assert!(part.starts_with("HTTP/1.1 206"), "{part}");
        assert!(part.contains("Content-Range: bytes 4-9/10") && part.ends_with("456789"));
        let past = get(relay.address(), &format!("GET {path} HTTP/1.1\r\nRange: bytes=10-\r\n\r\n"));
        assert!(past.starts_with("HTTP/1.1 416"), "{past}");
        let head = get(relay.address(), &format!("HEAD {path} HTTP/1.1\r\n\r\n"));
        assert!(head.contains("Content-Length: 10") && !head.contains("0123"));
    }

    #[test]
    fn a_song_of_unknown_length_is_served_without_ranges() {
        let (relay, url) = relay_with(b"abcdef", false);
        let path = url.rsplit_once(&relay.address().to_string()).unwrap().1.to_owned();
        let answer = get(relay.address(), &format!("GET {path} HTTP/1.1\r\nRange: bytes=2-\r\n\r\n"));
        assert!(answer.starts_with("HTTP/1.1 200 OK") && answer.contains("Accept-Ranges: none"), "{answer}");
        assert!(answer.ends_with("abcdef"));
    }

    #[test]
    fn unknown_withdrawn_and_odd_addresses_are_refused() {
        let (relay, url) = relay_with(b"x", true);
        let path = url.rsplit_once(&relay.address().to_string()).unwrap().1.to_owned();
        assert!(get(relay.address(), "GET /nothing HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
        assert!(get(relay.address(), &format!("POST {path} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 405"));
        relay.withdraw(&url);
        assert!(get(relay.address(), &format!("GET {path} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn only_the_player_may_connect() {
        // Serving a player at another address, the test's own connection is turned away unanswered.
        let relay = Relay::start_on(Ipv4Addr::LOCALHOST, IpAddr::V4(Ipv4Addr::new(10, 9, 9, 9))).unwrap();
        let open: Open = Arc::new(|| Ok(Body { reader: Box::new(Cursor::new(b"x")), length: Some(1) }));
        let url = relay.publish("audio/flac", "flac", open).unwrap();
        let path = url.rsplit_once(&relay.address().to_string()).unwrap().1.to_owned();
        assert!(get(relay.address(), &format!("GET {path} HTTP/1.1\r\n\r\n")).is_empty());
    }
}
