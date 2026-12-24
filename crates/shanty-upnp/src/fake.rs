//! A pretend player on this computer, for tests. It answers the commands a real one does, and
//! fetches whatever address it is given, so the whole path from a server to a speaker is tried.
//! Time passes on its own: a song "lasts" for `play_ms`, whatever the audio holds.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use url::Url;

use crate::xml::{elements, escape};

const AV: &str = "urn:schemas-upnp-org:service:AVTransport:1";
const RC: &str = "urn:schemas-upnp-org:service:RenderingControl:1";

#[derive(Clone, Copy)]
pub struct Config {
    /// Whether it accepts a next song to move on to by itself.
    pub supports_next: bool,
    /// How long each song "plays" for.
    pub play_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self { supports_next: true, play_ms: 1500 }
    }
}

#[derive(Default)]
struct State {
    config: Option<Config>,
    uri: String,
    next: String,
    state: &'static str,
    started: Option<Instant>,
    base_ms: u64,
    volume: u8,
    /// How many more times to take `Play` and do nothing, as a player waking up does.
    asleep: u32,
    /// Fetches songs but never starts them.
    cannot_play: bool,
    /// Every command received, such as `Play` or `Seek 0:00:30`.
    calls: Vec<String>,
    /// What was fetched: the address and how many bytes came.
    fetched: Vec<(String, u64)>,
}

pub struct Fake {
    pub location: Url,
    state: Arc<Mutex<State>>,
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl State {
    fn position(&self) -> u64 {
        match (self.state, self.started) {
            ("PLAYING", Some(at)) => self.base_ms + at.elapsed().as_millis() as u64,
            _ => self.base_ms,
        }
    }

    /// Moves on if the song has finished, as a real player would by itself.
    fn tick(&mut self, shared: &Arc<Mutex<State>>) {
        let play_ms = self.config.map_or(1500, |c| c.play_ms);
        if self.state == "PLAYING" && self.position() >= play_ms {
            if self.next.is_empty() {
                self.state = "STOPPED";
                self.base_ms = 0;
                self.started = None;
            } else {
                self.uri = std::mem::take(&mut self.next);
                self.base_ms = 0;
                self.started = Some(Instant::now());
                fetch(self.uri.clone(), shared);
            }
        }
    }
}

fn fetch(uri: String, shared: &Arc<Mutex<State>>) {
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let mut count = 0;
        if let Ok(response) = agent.get(&uri).call() {
            let mut reader = response.into_body().into_reader();
            let mut buffer = [0u8; 16 * 1024];
            while let Ok(n) = reader.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                count += n as u64;
            }
        }
        lock(&shared).fetched.push((uri, count));
    });
}

impl Fake {
    pub fn start(config: Config) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("an address").port();
        let state =
            Arc::new(Mutex::new(State { config: Some(config), state: "STOPPED", volume: 30, ..State::default() }));
        let serving = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&serving);
                thread::spawn(move || {
                    let _ = handle(stream, &state, port);
                });
            }
        });
        Self { location: Url::parse(&format!("http://127.0.0.1:{port}/description.xml")).expect("a url"), state }
    }

    pub fn calls(&self) -> Vec<String> {
        lock(&self.state).calls.clone()
    }

    /// The addresses fetched and how many bytes came from each, once the fetch has finished.
    pub fn fetched(&self) -> Vec<(String, u64)> {
        lock(&self.state).fetched.clone()
    }

    pub fn volume(&self) -> u8 {
        lock(&self.state).volume
    }

    /// As if in standby: the next `plays` times it is told to play, nothing happens.
    pub fn sleep_through(&self, plays: u32) {
        lock(&self.state).asleep = plays;
    }

    /// As if given a format it can't play.
    pub fn refuse_audio(&self) {
        lock(&self.state).cannot_play = true;
    }

    /// As if someone pressed pause on the player.
    pub fn pause_by_hand(&self) {
        let mut state = lock(&self.state);
        state.base_ms = state.position();
        state.state = "PAUSED_PLAYBACK";
    }

    /// As if someone pressed play on the player.
    pub fn play_by_hand(&self) {
        let mut state = lock(&self.state);
        state.state = "PLAYING";
        state.started = Some(Instant::now());
    }

    /// As if someone pressed stop on the player.
    pub fn stop_by_hand(&self) {
        let mut state = lock(&self.state);
        state.state = "STOPPED";
        state.base_ms = 0;
        state.started = None;
    }
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn envelope(inner: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>{inner}</s:Body></s:Envelope>"
    )
}

fn handle(mut stream: TcpStream, shared: &Arc<Mutex<State>>, port: u16) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte)?;
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or_default().to_owned();
    let header = |name: &str| {
        head.lines().find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    };
    if request.starts_with("GET /description.xml") {
        let name = format!("Fake player {port}");
        return respond(
            &mut stream,
            "200 OK",
            &format!(
                "<?xml version=\"1.0\"?><root xmlns=\"urn:schemas-upnp-org:device-1-0\"><device>\
                 <deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType>\
                 <friendlyName>{name}</friendlyName><UDN>uuid:fake-{port}</UDN><serviceList>\
                 <service><serviceType>{AV}</serviceType><controlURL>/avt</controlURL></service>\
                 <service><serviceType>{RC}</serviceType><controlURL>/rc</controlURL></service>\
                 </serviceList></device></root>"
            ),
        );
    }
    let length: usize = header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body)?;
    let action =
        header("soapaction").unwrap_or_default().trim_matches('"').rsplit('#').next().unwrap_or_default().to_owned();
    let nodes = elements(&String::from_utf8_lossy(&body)).unwrap_or_default();
    let arg = |name: &str| nodes.iter().find(|n| n.name() == name).map(|n| n.text.clone()).unwrap_or_default();
    let mut state = lock(shared);
    state.tick(shared);
    let service = if request.contains("/rc") { RC } else { AV };
    let mut out = String::new();
    match action.as_str() {
        "SetAVTransportURI" => {
            state.calls.push(format!("SetAVTransportURI {}", arg("CurrentURIMetaData").len() > 10));
            state.uri = arg("CurrentURI");
            state.next.clear();
            state.state = "STOPPED";
            state.base_ms = 0;
        }
        "SetNextAVTransportURI" => {
            if !state.config.is_some_and(|c| c.supports_next) {
                let fault = "<s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>\
                             <UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>401</errorCode>\
                             <errorDescription>Invalid Action</errorDescription></UPnPError></detail></s:Fault>";
                return respond(&mut stream, "500 Internal Server Error", &envelope(fault));
            }
            state.calls.push("SetNextAVTransportURI".into());
            state.next = arg("NextURI");
        }
        "Play" => {
            state.calls.push("Play".into());
            if state.asleep > 0 {
                state.asleep -= 1;
            } else if state.state != "PLAYING" {
                if state.state == "STOPPED" {
                    fetch(state.uri.clone(), shared);
                }
                if !state.cannot_play {
                    state.state = "PLAYING";
                    state.started = Some(Instant::now());
                }
            }
        }
        "Pause" => {
            state.calls.push("Pause".into());
            state.base_ms = state.position();
            state.state = "PAUSED_PLAYBACK";
        }
        "Stop" => {
            state.calls.push("Stop".into());
            state.state = "STOPPED";
            state.base_ms = 0;
            state.started = None;
        }
        "Seek" => {
            state.calls.push(format!("Seek {}", arg("Target")));
            state.base_ms = crate::parse_time(&arg("Target")).unwrap_or(0);
            state.started = Some(Instant::now());
        }
        "GetTransportInfo" => {
            out = format!(
                "<CurrentTransportState>{}</CurrentTransportState><CurrentTransportStatus>OK</CurrentTransportStatus>\
                 <CurrentSpeed>1</CurrentSpeed>",
                state.state
            );
        }
        "GetPositionInfo" => {
            let play_ms = state.config.map_or(1500, |c| c.play_ms);
            out = format!(
                "<Track>1</Track><TrackDuration>{}</TrackDuration><TrackURI>{}</TrackURI><RelTime>{}</RelTime>",
                crate::format_time(play_ms),
                crate::xml::escape(&state.uri),
                crate::format_time(state.position())
            );
        }
        "GetVolume" => out = format!("<CurrentVolume>{}</CurrentVolume>", state.volume),
        "SetVolume" => {
            let volume = arg("DesiredVolume").parse().unwrap_or(0);
            state.volume = volume;
            state.calls.push(format!("SetVolume {volume}"));
        }
        _ => {
            return respond(
                &mut stream,
                "500 Internal Server Error",
                &envelope("<s:Fault><detail><UPnPError><errorCode>401</errorCode></UPnPError></detail></s:Fault>"),
            );
        }
    }
    drop(state);
    thread::sleep(Duration::from_millis(1));
    respond(
        &mut stream,
        "200 OK",
        &envelope(&format!("<u:{action}Response xmlns:u=\"{service}\">{out}</u:{action}Response>")),
    )
}

/// A pretend media server, holding one album. It sends no more than two entries at a time, as some
/// real ones send fewer than they are asked for.
pub struct FakeServer {
    pub location: Url,
}

impl FakeServer {
    /// What every song's audio is.
    pub const AUDIO: &'static [u8] = b"not really music";

    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("an address").port();
        let browsing = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let browsing = Arc::clone(&browsing);
                thread::spawn(move || {
                    let _ = serve(stream, port, &browsing);
                });
            }
        });
        Self { location: Url::parse(&format!("http://127.0.0.1:{port}/desc.xml")).expect("a url") }
    }
}

/// What is in each of the pretend server's folders, as DIDL-Lite entries.
fn listing(folder: &str, port: u16) -> Option<Vec<String>> {
    let container = |id: &str, title: &str| {
        format!("<container id=\"{id}\" parentID=\"{folder}\"><dc:title>{title}</dc:title></container>")
    };
    let song = |number: u32, title: &str| {
        format!(
            "<item id=\"{folder}-{number}\" parentID=\"{folder}\"><dc:title>{title}</dc:title>\
             <upnp:artist>Someone</upnp:artist><upnp:album>Album</upnp:album>\
             <upnp:originalTrackNumber>{number}</upnp:originalTrackNumber>\
             <res protocolInfo=\"http-get:*:audio/mpeg:*\" duration=\"0:03:00\">\
             http://127.0.0.1:{port}/{folder}-{number}.mp3</res></item>"
        )
    };
    Some(match folder {
        "0" => vec![container("music", "Music"), container("photo", "Photo")],
        "music" => vec![container("albums", "By Album"), container("folders", "By Folder")],
        "folders" => vec![container("artist", "Artist"), container("discs", "Two discs"), song(9, "Loose")],
        "artist" => vec![container("album", "Album")],
        "album" => vec![song(1, "One"), song(2, "Two"), song(3, "Three")],
        "discs" => vec![container("cd1", "CD1"), container("cd2", "CD 2")],
        "cd1" => vec![song(1, "First"), song(2, "Second")],
        "cd2" => vec![song(1, "Third"), song(2, "Fourth")],
        "albums" | "photo" => Vec::new(),
        _ => return None,
    })
}

fn serve(mut stream: TcpStream, port: u16, browsing: &AtomicUsize) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 || head.len() > 16_384 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let length = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length.min(65_536)];
    stream.read_exact(&mut body)?;
    if head.starts_with("GET /desc.xml ") {
        return respond(
            &mut stream,
            "200 OK",
            "<?xml version=\"1.0\"?><root xmlns=\"urn:schemas-upnp-org:device-1-0\"><device>\
             <deviceType>urn:schemas-upnp-org:device:MediaServer:1</deviceType>\
             <friendlyName>Fake &amp; server</friendlyName><UDN>uuid:fake-server</UDN><serviceList><service>\
             <serviceType>urn:schemas-upnp-org:service:ContentDirectory:1</serviceType>\
             <controlURL>/control</controlURL></service></serviceList></device></root>",
        );
    }
    if head.starts_with("GET ") {
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            FakeServer::AUDIO.len()
        )?;
        return stream.write_all(FakeServer::AUDIO);
    }
    let nodes = elements(&String::from_utf8_lossy(&body)).unwrap_or_default();
    let value = |name: &str| nodes.iter().find(|n| n.name() == name).map(|n| n.text.clone()).unwrap_or_default();
    // As Synology's server can, this answers with another folder if asked for two at once.
    let overlaps = browsing.fetch_add(1, Ordering::SeqCst) > 0;
    thread::sleep(Duration::from_millis(3));
    browsing.fetch_sub(1, Ordering::SeqCst);
    let folder = if overlaps { "music".to_owned() } else { value("ObjectID") };
    let Some(entries) = listing(&folder, port) else {
        let fault = "<s:Fault><detail><UPnPError><errorCode>701</errorCode>\
                     <errorDescription>No such object</errorDescription></UPnPError></detail></s:Fault>";
        return respond(&mut stream, "500 Internal Server Error", &envelope(fault));
    };
    let start = value("StartingIndex").parse::<usize>().unwrap_or(0);
    let sent: Vec<&String> = entries.iter().skip(start).take(2).collect();
    let list = format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">{}\
         </DIDL-Lite>",
        sent.iter().map(|s| s.as_str()).collect::<String>()
    );
    let answer = format!(
        "<u:BrowseResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\"><Result>{}</Result>\
         <NumberReturned>{}</NumberReturned><TotalMatches>{}</TotalMatches></u:BrowseResponse>",
        escape(&list),
        sent.len(),
        entries.len()
    );
    respond(&mut stream, "200 OK", &envelope(&answer))
}
