//! Media servers, such as the one on a NAS: listing their folders and fetching their songs.

use std::{
    collections::{BTreeMap, HashMap},
    io::Read,
    net::IpAddr,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

use quick_xml::{Reader, escape::unescape, events::Event};
use ureq::Agent;
use url::Url;

use crate::{
    Error, Result,
    device::{self, Description, Service, TIMEOUT},
    parse_time,
};

/// A page of a big folder can be several megabytes.
const ANSWER_LIMIT: u64 = 32 * 1024 * 1024;
/// A NAS may have to wake its discs first.
const BROWSE_TIMEOUT: Duration = Duration::from_secs(45);
/// Entries asked for at a time.
const PAGE: u32 = 500;
/// The most entries taken from one folder.
const MAX_ENTRIES: usize = 200_000;
const MAX_DEPTH: usize = 16;

/// Lets one request at a time through to a server, in the order they were made, so that a person
/// browsing waits for one folder to be read and not for thousands.
///
/// Synology's server needs this. Asked for two folders at once, it can answer one with what is in
/// the other, and nothing in the answer gives it away.
#[derive(Default)]
struct Turns {
    /// The next number to give out, and the number whose turn it is.
    numbers: Mutex<(u64, u64)>,
    changed: Condvar,
}

/// Held by whoever's turn it is.
struct Turn<'a>(&'a Turns);

impl Turns {
    /// The turns for the server at `address`, which everything that talks to it shares.
    fn at(address: IpAddr) -> Arc<Self> {
        static ALL: Mutex<BTreeMap<IpAddr, Arc<Turns>>> = Mutex::new(BTreeMap::new());
        Arc::clone(ALL.lock().unwrap_or_else(PoisonError::into_inner).entry(address).or_default())
    }

    fn wait(&self) -> Turn<'_> {
        let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = numbers.0;
        numbers.0 += 1;
        while numbers.1 != mine {
            numbers = self.changed.wait(numbers).unwrap_or_else(PoisonError::into_inner);
        }
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.numbers.lock().unwrap_or_else(PoisonError::into_inner).1 += 1;
        self.0.changed.notify_all();
    }
}

/// A server of music on the local network that needs no sign-in.
#[derive(Clone)]
pub struct MediaServer {
    pub name: String,
    /// The server's unique name, which stays the same when its address changes.
    pub id: String,
    pub address: IpAddr,
    /// Where its description is.
    pub location: Url,
    directory: Service,
    turns: Arc<Turns>,
    agent: Agent,
    /// For songs, which take as long as they take.
    streaming: Agent,
}

impl std::fmt::Debug for MediaServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaServer").field("name", &self.name).field("address", &self.address).finish_non_exhaustive()
    }
}

/// A folder, or a list the server makes up, such as all the albums.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub title: String,
}

/// Where a song's audio is, and what it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resource {
    pub url: String,
    pub content_type: String,
    pub size: Option<u64>,
    pub duration_ms: Option<u64>,
    /// Kilobits a second.
    pub bit_rate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    pub channels: Option<u32>,
}

/// A song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: Option<u32>,
    pub track: Option<u32>,
    pub resource: Resource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Container(Container),
    Item(MediaItem),
}

/// Part of what is in a container.
#[derive(Debug, Clone, Default)]
pub struct Page {
    /// Folders and songs. Pictures and videos are left out.
    pub entries: Vec<Entry>,
    /// How many things the server sent, counting those left out.
    pub sent: u32,
    /// How many there are altogether, if the server says.
    pub total: Option<u32>,
}

/// A song being fetched.
pub struct Stream {
    pub reader: Box<dyn Read + Send>,
    pub content_type: String,
    pub length: Option<u64>,
}

impl MediaServer {
    /// The container that holds everything else.
    pub const ROOT: &'static str = "0";

    /// Reads the description a server published at `location`.
    pub fn from_location(location: &Url) -> Result<Self> {
        Self::from_location_within(location, TIMEOUT)
    }

    pub(crate) fn from_location_within(location: &Url, connect: Duration) -> Result<Self> {
        let about = Description::read(&device::agent(), location, connect)?;
        // Sonos speakers call themselves media servers, but only list what is on the speaker.
        if about.service(":ZoneGroupTopology:")?.is_some() {
            return Err(Error::Invalid("it is a speaker".into()));
        }
        let directory =
            about.service(":ContentDirectory:")?.ok_or_else(|| Error::Invalid("it has nothing to browse".into()))?;
        let address = about.address;
        Ok(Self {
            name: about.top("friendlyName").filter(|n| !n.is_empty()).unwrap_or_else(|| address.to_string()),
            id: about.top("UDN").unwrap_or_else(|| address.to_string()),
            address,
            location: location.clone(),
            directory,
            turns: Turns::at(address),
            agent: device::agent_within(Some(BROWSE_TIMEOUT)),
            streaming: device::agent_within(None),
        })
    }

    /// Up to `count` of the things in a container, from the one numbered `start`.
    pub fn browse(&self, container: &str, start: u32, count: u32) -> Result<Page> {
        let turn = self.turns.wait();
        let answer = device::send(
            &self.agent,
            &self.directory,
            "Browse",
            "",
            &[
                ("ObjectID", container.to_owned()),
                ("BrowseFlag", "BrowseDirectChildren".into()),
                ("Filter", "*".into()),
                ("StartingIndex", start.to_string()),
                ("RequestedCount", count.to_string()),
                ("SortCriteria", String::new()),
            ],
            ANSWER_LIMIT,
        )?;
        drop(turn);
        let number = |name: &str| answer.get(name).and_then(|n| n.trim().parse::<u32>().ok());
        let result = answer.get("Result").ok_or_else(|| Error::Invalid("the folder came without a list".into()))?;
        let (entries, seen) = parse(result)?;
        Ok(Page {
            entries,
            sent: number("NumberReturned").unwrap_or(seen),
            // Nought with something listed means the server doesn't know.
            total: number("TotalMatches").filter(|t| *t > 0 || seen == 0),
        })
    }

    /// Everything directly in a container, in the server's order.
    pub fn list(&self, container: &str) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut start = 0u32;
        loop {
            let page = self.browse(container, start, PAGE)?;
            entries.extend(page.entries);
            start = start.saturating_add(page.sent);
            // Servers may send fewer than asked for, so only an empty page or the total ends it.
            if page.sent == 0 || page.total.is_some_and(|total| start >= total) {
                return Ok(entries);
            }
            if entries.len() >= MAX_ENTRIES {
                return Err(Error::Invalid("the folder is too large".into()));
            }
        }
    }

    /// Fetches a song from an address this server gave.
    pub fn open(&self, address: &str) -> Result<Stream> {
        let url = Url::parse(address).map_err(|_| Error::Invalid("a bad song address".into()))?;
        // A list may only send Shanty to the server it came from.
        if url.scheme() != "http" || url.host() != self.location.host() {
            return Err(Error::NotLocal);
        }
        let response = self
            .streaming
            .get(url.as_str())
            .config()
            .timeout_recv_response(Some(BROWSE_TIMEOUT))
            .build()
            .call()
            .map_err(|e| device::network(&e))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Error::Invalid(format!("the song gave HTTP {status}")));
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let length = response.body().content_length();
        Ok(Stream { reader: Box::new(response.into_body().into_reader()), content_type, length })
    }
}

/// An element's attributes, by local name.
fn attributes(element: &quick_xml::events::BytesStart<'_>) -> HashMap<String, String> {
    element
        .attributes()
        .flatten()
        .map(|a| {
            let name = a.key.as_ref().rsplit(':').next().unwrap_or_default().to_owned();
            let value = unescape(&a.value).map_or_else(|_| a.value.to_string(), |v| v.into_owned());
            (name, value)
        })
        .collect()
}

/// The first resource that is audio fetched over HTTP.
fn resource(attributes: &HashMap<String, String>, url: &str) -> Option<Resource> {
    let mut protocol = attributes.get("protocolInfo")?.split(':');
    let (transport, _, content_type) = (protocol.next()?, protocol.next()?, protocol.next()?);
    let content_type = content_type.to_ascii_lowercase();
    let audio = content_type.starts_with("audio/") || content_type == "application/ogg";
    if transport != "http-get" || !audio || url.is_empty() {
        return None;
    }
    let number = |name: &str| attributes.get(name).and_then(|n| n.trim().parse::<u64>().ok()).filter(|n| *n > 0);
    let small = |name: &str| number(name).and_then(|n| u32::try_from(n).ok());
    Some(Resource {
        url: url.to_owned(),
        content_type,
        size: number("size"),
        duration_ms: attributes.get("duration").and_then(|d| parse_time(d)).filter(|d| *d > 0),
        // UPnP gives this in bytes a second.
        bit_rate: number("bitrate").and_then(|b| u32::try_from(b * 8 / 1000).ok()),
        sample_rate: small("sampleFrequency"),
        bit_depth: small("bitsPerSample"),
        channels: small("nrAudioChannels"),
    })
}

/// The folders and songs in a DIDL-Lite list, and how many things were in it altogether.
fn parse(xml: &str) -> Result<(Vec<Entry>, u32)> {
    /// The thing being read.
    enum Reading {
        Container(Container),
        Item(MediaItem),
    }
    let bad = |why: &str| Error::Invalid(why.to_owned());
    let mut reader = Reader::from_str(xml);
    let mut entries = Vec::new();
    let mut seen = 0u32;
    let mut reading: Option<Reading> = None;
    // Open elements, with their attributes and text.
    let mut stack: Vec<(String, HashMap<String, String>, String)> = Vec::new();
    loop {
        match reader.read_event().map_err(|_| bad("badly formed XML"))? {
            Event::Start(start) => {
                if stack.len() >= MAX_DEPTH {
                    return Err(bad("too deeply nested"));
                }
                let name = start.name().as_ref().rsplit(':').next().unwrap_or_default().to_owned();
                let attributes = attributes(&start);
                let id = || attributes.get("id").cloned().unwrap_or_default();
                match name.as_str() {
                    "container" => {
                        reading = Some(Reading::Container(Container { id: id(), ..Container::default() }));
                    }
                    "item" => reading = Some(Reading::Item(MediaItem { id: id(), ..MediaItem::default() })),
                    _ => {}
                }
                stack.push((name, attributes, String::new()));
            }
            Event::End(_) => {
                let Some((name, attributes, text)) = stack.pop() else {
                    return Err(bad("badly formed XML"));
                };
                let text = text.trim();
                match (name.as_str(), &mut reading) {
                    ("container" | "item", _) => {
                        seen += 1;
                        match reading.take() {
                            Some(Reading::Container(c)) if !c.id.is_empty() => entries.push(Entry::Container(c)),
                            Some(Reading::Item(i)) if !i.resource.url.is_empty() => entries.push(Entry::Item(i)),
                            _ => {}
                        }
                    }
                    ("title", Some(Reading::Container(c))) => text.clone_into(&mut c.title),
                    (_, Some(Reading::Item(item))) => match name.as_str() {
                        "title" => text.clone_into(&mut item.title),
                        // A role, such as composer, marks someone other than the performer.
                        "artist" if item.artist.is_empty() || !attributes.contains_key("role") => {
                            text.clone_into(&mut item.artist);
                        }
                        "creator" if item.artist.is_empty() => text.clone_into(&mut item.artist),
                        "album" => text.clone_into(&mut item.album),
                        "genre" if item.genre.is_empty() => text.clone_into(&mut item.genre),
                        "date" => item.year = text.get(..4).and_then(|y| y.parse().ok()).filter(|y| *y > 0),
                        "originalTrackNumber" => item.track = text.parse().ok().filter(|t| *t > 0),
                        "res" if item.resource.url.is_empty() => {
                            if let Some(found) = resource(&attributes, text) {
                                item.resource = found;
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            Event::Text(text) => {
                if let Some((_, _, buffer)) = stack.last_mut() {
                    buffer.push_str(&text.xml10_content());
                }
            }
            Event::CData(data) => {
                if let Some((_, _, buffer)) = stack.last_mut() {
                    buffer.push_str(&data.xml10_content());
                }
            }
            Event::GeneralRef(reference) => {
                let Some((_, _, buffer)) = stack.last_mut() else {
                    continue;
                };
                match reference.resolve_char_ref() {
                    Ok(Some(c)) => buffer.push(c),
                    _ => {
                        if let Ok(text) = unescape(&format!("&{};", reference.xml10_content())) {
                            buffer.push_str(&text);
                        }
                    }
                }
            }
            Event::DocType(_) => return Err(bad("a document type isn't allowed")),
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(bad("badly formed XML"));
    }
    Ok((entries, seen))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeServer;

    const LIST: &str = r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/"
        xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/">
        <container id="22$1&amp;2" parentID="22" restricted="1"><dc:title>Rock &amp; Roll</dc:title>
        <upnp:class>object.container.storageFolder</upnp:class></container>
        <item id="22$@7" parentID="22" restricted="1"><dc:title>Caf&#233;</dc:title>
        <dc:date>2008-01-01</dc:date><upnp:album>Greatest</upnp:album><upnp:artist>Someone</upnp:artist>
        <upnp:artist role="Composer">Another</upnp:artist><dc:creator>Someone</dc:creator>
        <upnp:originalTrackNumber>3</upnp:originalTrackNumber>
        <res protocolInfo="http-get:*:image/jpeg:*">http://192.168.1.2/a.jpg</res>
        <res protocolInfo="http-get:*:audio/x-flac:*" size="100" bitrate="136125" duration="0:03:33.500"
        nrAudioChannels="2" sampleFrequency="44100">http://192.168.1.2/7.flac?a=1&amp;b=2</res></item>
        <item id="9"><dc:title>Holiday</dc:title>
        <res protocolInfo="http-get:*:image/jpeg:*">http://192.168.1.2/b.jpg</res></item></DIDL-Lite>"#;

    #[test]
    fn reads_folders_and_songs_and_leaves_out_pictures() {
        let (entries, seen) = parse(LIST).unwrap();
        assert_eq!(seen, 3);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], Entry::Container(Container { id: "22$1&2".into(), title: "Rock & Roll".into() }));
        let Entry::Item(song) = &entries[1] else { panic!("not a song") };
        assert_eq!((song.title.as_str(), song.artist.as_str(), song.album.as_str()), ("Café", "Someone", "Greatest"));
        assert_eq!((song.track, song.year), (Some(3), Some(2008)));
        let audio = &song.resource;
        assert_eq!(audio.url, "http://192.168.1.2/7.flac?a=1&b=2");
        assert_eq!(audio.content_type, "audio/x-flac");
        assert_eq!((audio.duration_ms, audio.bit_rate), (Some(213_500), Some(1089)));
        assert_eq!((audio.channels, audio.sample_rate), (Some(2), Some(44_100)));
    }

    #[test]
    fn folders_asked_for_at_once_are_not_mixed_up() {
        let fake = FakeServer::start();
        std::thread::scope(|scope| {
            for (folder, first) in [("0", "music"), ("folders", "artist"), ("discs", "cd1"), ("artist", "album")] {
                // Each finds the server for itself, as switching between servers does.
                let server = MediaServer::from_location(&fake.location).unwrap();
                scope.spawn(move || {
                    for _ in 0..10 {
                        let entries = server.list(folder).unwrap();
                        assert!(matches!(&entries[0], Entry::Container(c) if c.id == first), "{folder}: {entries:?}");
                    }
                });
            }
        });
    }

    #[test]
    fn refuses_a_document_type_and_broken_lists() {
        assert!(parse("<!DOCTYPE a [<!ENTITY x 'y'>]><DIDL-Lite/>").is_err());
        assert!(parse("<DIDL-Lite><item id=\"1\"></DIDL-Lite>").is_err());
        assert_eq!(parse("<DIDL-Lite/>").unwrap(), (Vec::new(), 0));
    }

    #[test]
    fn lists_a_folder_that_comes_in_pages() {
        let fake = FakeServer::start();
        let server = MediaServer::from_location(&fake.location).unwrap();
        assert_eq!(server.name, "Fake & server");
        // The pretend server sends no more than two at a time.
        let titles: Vec<String> = server
            .list("album")
            .unwrap()
            .into_iter()
            .map(|e| match e {
                Entry::Container(c) => c.title,
                Entry::Item(i) => i.title,
            })
            .collect();
        assert_eq!(titles, ["One", "Two", "Three"]);
        assert!(matches!(server.list("missing"), Err(Error::Rejected(701, _))));
    }

    #[test]
    fn fetches_songs_only_from_the_server_itself() {
        let fake = FakeServer::start();
        let server = MediaServer::from_location(&fake.location).unwrap();
        let mut entries = server.list("album").unwrap();
        let Entry::Item(song) = entries.remove(0) else { panic!("not a song") };
        let mut audio = Vec::new();
        server.open(&song.resource.url).unwrap().reader.read_to_end(&mut audio).unwrap();
        assert_eq!(audio, FakeServer::AUDIO);
        assert!(matches!(server.open("http://192.168.1.77/x.mp3"), Err(Error::NotLocal)));
        assert!(matches!(server.open("https://127.0.0.1/x.mp3"), Err(Error::NotLocal)));
    }
}
