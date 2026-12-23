//! Music on a media server, browsed by folder. The server can't search or pick at random, so its
//! folders are read once into an index, kept in the settings folder, that does both.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use shanty_api::{Error, MediaResponse, Result, models::Song};
use shanty_core::{config::write_private, queue::sample};
use shanty_upnp::{Container, Entry, MediaItem, MediaServer};

use crate::{
    items::Item,
    text::{clean, count},
    views::{Loaded, PAGE, View},
};

/// Folders read at a time while making the index.
const READERS: usize = 4;
/// The most folders read, which stops a server whose folders never end.
const MAX_FOLDERS: usize = 200_000;
const MAX_DEPTH: usize = 32;
/// An index older than this is made again when connecting.
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// Folders with fewer songs than this are singles and strays, not albums.
const ALBUM_SONGS: usize = 3;
/// How many random albums are listed.
const RANDOM_ALBUMS: usize = 50;
const FOLDERS_FOUND: usize = 200;
/// Changed when the saved index would no longer be understood.
const FORMAT: u32 = 1;

fn error(error: shanty_upnp::Error) -> Error {
    use shanty_upnp::Error as E;
    match error {
        E::Network(why) => Error::Network(why),
        E::Rejected(701, _) => Error::BadResponse("the folder has gone. Press F5 in the folder above".into()),
        E::Rejected(code, message) => Error::Api { code: i64::from(code), message },
        E::Invalid(why) => Error::BadResponse(why),
        E::NotLocal => Error::BadAddress("it isn't on the local network"),
    }
}

/// A title without what Synology adds: the track number before it, and the artist and album after.
fn tidy(title: &str, artist: &str, album: &str, track: Option<u32>) -> String {
    let title = title.strip_suffix(&format!("/{artist} - {album}")).unwrap_or(title);
    let numbered = title.split_once(" - ").filter(|(number, rest)| {
        !rest.is_empty()
            && track.is_some()
            && number.bytes().all(|b| b.is_ascii_digit())
            && number.parse::<u32>().ok() == track
    });
    numbered.map_or(title, |(_, rest)| rest).trim().to_owned()
}

fn file_ending(url: &str, content_type: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((_, ending)) if (2..=5).contains(&ending.len()) && ending.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            ending.to_ascii_lowercase()
        }
        _ => shanty_upnp::stream_type(content_type).map_or_else(String::new, |(_, ending)| ending.to_owned()),
    }
}

/// A song as the rest of Shanty knows it. Its address goes where a podcast episode has the id it
/// is streamed by.
fn song(item: MediaItem) -> Song {
    let audio = item.resource;
    Song {
        title: tidy(&item.title, &item.artist, &item.album, item.track),
        id: item.id,
        artist: item.artist,
        album: item.album,
        genre: item.genre,
        year: item.year.map(i64::from),
        track: item.track.map(i64::from),
        size: audio.size.and_then(|s| i64::try_from(s).ok()),
        duration: audio.duration_ms.and_then(|d| i64::try_from(d.div_ceil(1000)).ok()),
        bit_rate: audio.bit_rate.map(i64::from),
        sampling_rate: audio.sample_rate.map(i64::from),
        bit_depth: audio.bit_depth.map(i64::from),
        channel_count: audio.channels.map(i64::from),
        suffix: file_ending(&audio.url, &audio.content_type),
        content_type: audio.content_type,
        stream_id: audio.url,
        ..Song::default()
    }
}

/// A folder's row. `place` says where it is, for a list of folders from all over.
fn directory(id: String, title: String, place: String) -> Item {
    Item::Directory(Song { id, title, is_dir: true, description: place, ..Song::default() })
}

fn row(entry: Entry) -> Item {
    match entry {
        Entry::Container(c) => directory(c.id, c.title, String::new()),
        Entry::Item(i) => Item::Song(song(i)),
    }
}

/// Whether a folder's name says it is one disc of an album, such as "CD1" or "Disc 2 - Live".
fn is_disc(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    ["cd", "disc", "disk"].iter().any(|word| {
        title.strip_prefix(word).is_some_and(|rest| {
            rest.trim_start_matches([' ', '-', '_', '.', '#']).starts_with(|c: char| c.is_ascii_digit())
        })
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Folder {
    id: String,
    title: String,
    /// The folder it is in, by its place in the list. The first folder has none.
    parent: Option<usize>,
}

/// What is kept of a song: enough to find it, list it and play it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Found {
    folder: usize,
    id: String,
    title: String,
    artist: String,
    album: String,
    url: String,
    suffix: String,
    seconds: Option<i64>,
    size: Option<i64>,
    track: Option<i64>,
}

impl Found {
    fn new(folder: usize, song: Song) -> Self {
        Self {
            folder,
            id: song.id,
            title: song.title,
            artist: song.artist,
            album: song.album,
            url: song.stream_id,
            suffix: song.suffix,
            seconds: song.duration,
            size: song.size,
            track: song.track,
        }
    }

    fn song(&self) -> Song {
        Song {
            id: self.id.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            stream_id: self.url.clone(),
            suffix: self.suffix.clone(),
            duration: self.seconds,
            size: self.size,
            track: self.track,
            ..Song::default()
        }
    }
}

/// Every folder and song, as they were when last read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    format: u32,
    /// The container that was read.
    start: String,
    folders: Vec<Folder>,
    songs: Vec<Found>,
}

impl Index {
    pub fn songs(&self) -> usize {
        self.songs.len()
    }

    pub fn folders(&self) -> usize {
        self.folders.len().saturating_sub(1)
    }

    /// The folders a folder is in, outermost first, such as "Flac, Kanye West".
    fn place(&self, folder: usize) -> String {
        let mut names = Vec::new();
        let mut at = self.folders.get(folder).and_then(|f| f.parent);
        while let Some(folder) = at.and_then(|i| self.folders.get(i)) {
            // The first is the server's own list of folders, which says nothing.
            if folder.parent.is_some() {
                names.push(folder.title.as_str());
            }
            at = folder.parent.filter(|_| names.len() < MAX_DEPTH);
        }
        names.reverse();
        names.join(", ")
    }

    fn row(&self, folder: usize) -> Item {
        let found = &self.folders[folder];
        directory(found.id.clone(), found.title.clone(), self.place(folder))
    }

    /// The folders that hold one album each. An album whose discs are in folders of their own is
    /// one album. A folder with other albums inside it isn't one, whatever strays are in it.
    fn albums(&self) -> Vec<usize> {
        let mut direct = vec![0usize; self.folders.len()];
        for song in &self.songs {
            if let Some(count) = direct.get_mut(song.folder) {
                *count += 1;
            }
        }
        // Folders come after the one they are in, so going backwards adds them up.
        let mut whole = direct.clone();
        for (at, folder) in self.folders.iter().enumerate().rev() {
            if let Some(parent) = folder.parent.filter(|p| *p < at) {
                whole[parent] += whole[at];
            }
        }
        let mut inside: Vec<Vec<usize>> = vec![Vec::new(); self.folders.len()];
        for (at, folder) in self.folders.iter().enumerate() {
            if let Some(parent) = folder.parent.filter(|p| *p < at && whole[at] > 0) {
                inside[parent].push(at);
            }
        }
        // Whether everything in a folder's folders is a disc of it.
        let joined = |at: usize| {
            at != 0
                && !inside[at].is_empty()
                && inside[at].iter().all(|&i| inside[i].is_empty() && is_disc(&self.folders[i].title))
        };
        (1..self.folders.len())
            .filter(|&at| {
                let part_of_another = self.folders[at].parent.is_some_and(joined);
                !part_of_another && whole[at] >= ALBUM_SONGS && (inside[at].is_empty() || joined(at))
            })
            .collect()
    }

    /// Folders, then songs, that have every word of `query`.
    fn search(&self, query: &str, offset: usize) -> Loaded {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let has_all = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        let mut items = Vec::new();
        if words.is_empty() {
            return Loaded { items, more: false };
        }
        if offset == 0 {
            let found = (1..self.folders.len()).filter(|&at| has_all(&self.folders[at].title));
            items.extend(found.take(FOLDERS_FOUND).map(|at| self.row(at)));
        }
        let page = PAGE as usize;
        let mut songs = self
            .songs
            .iter()
            .filter(|s| has_all(&format!("{} {} {}", s.title, s.artist, s.album)))
            .skip(offset)
            .take(page + 1)
            .map(|s| Item::Song(s.song()))
            .collect::<Vec<_>>();
        let more = songs.len() > page;
        songs.truncate(page);
        items.extend(songs);
        Loaded { items, more }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Folders waiting to be read, and what has been read so far.
#[derive(Default)]
struct Reading {
    /// Places in the index's folders, and how deep each is.
    waiting: Vec<(usize, usize)>,
    /// How many are being read now.
    busy: usize,
    /// Containers met already, so a folder that holds itself isn't read for ever.
    met: HashSet<String>,
    index: Index,
    failed: Option<Error>,
}

/// A media server's music.
pub struct Library {
    server: MediaServer,
    /// The list of folders.
    start: Container,
    /// Whether the server really has a list of folders. Without one `start` is everything it has,
    /// with each song in it several times over, which is no use for an index.
    by_folder: bool,
    file: PathBuf,
    index: RwLock<Option<Arc<Index>>>,
    /// Held while the index is being made, so it is only made once.
    making: Mutex<()>,
    /// Set when another server is chosen.
    closed: AtomicBool,
}

impl Library {
    /// Finds the server's folders, and any index of them in `file`.
    pub fn open(server: MediaServer, file: PathBuf) -> Result<Self> {
        let folders = find_folders(&server).map_err(error)?;
        let by_folder = folders.is_some();
        let start = folders.unwrap_or_else(|| Container { id: MediaServer::ROOT.into(), title: "Everything".into() });
        let saved = by_folder.then(|| load(&file, &start.id)).flatten().map(Arc::new);
        Ok(Self {
            server,
            start,
            by_folder,
            file,
            index: RwLock::new(saved),
            making: Mutex::new(()),
            closed: AtomicBool::new(false),
        })
    }

    /// Stops anything still being read.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// Whether the index should be made, or made again.
    pub fn is_stale(&self) -> bool {
        let age = fs::metadata(&self.file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok());
        self.by_folder && (self.ready().is_none() || age.is_none_or(|a| a > STALE_AFTER))
    }

    fn ready(&self) -> Option<Arc<Index>> {
        self.index.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The index, made first if there isn't one. Blocks, for a minute or more with a big library.
    pub fn index(&self) -> Result<Arc<Index>> {
        if let Some(index) = self.ready() {
            return Ok(index);
        }
        let _making = lock(&self.making);
        // It may have been made while this waited.
        match self.ready() {
            Some(index) => Ok(index),
            None => self.make(),
        }
    }

    /// Reads every folder again. The old index stays in use until this is done.
    pub fn refresh(&self) -> Result<Arc<Index>> {
        let _making = lock(&self.making);
        self.make()
    }

    fn make(&self) -> Result<Arc<Index>> {
        if !self.by_folder {
            return Err(Error::BadResponse("it doesn't offer a list of folders".into()));
        }
        let index = Arc::new(self.read_all()?);
        // Without a saved copy it is only made again next time.
        if let Err(error) = serde_json::to_vec(&*index).map_err(Into::into).and_then(|d| write_private(&self.file, &d))
        {
            tracing::warn!(%error, "couldn't save the index of folders");
        }
        *self.index.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&index));
        Ok(index)
    }

    fn read_all(&self) -> Result<Index> {
        let first = Folder { id: self.start.id.clone(), title: self.start.title.clone(), parent: None };
        let state = Mutex::new(Reading {
            waiting: vec![(0, 0)],
            met: HashSet::from([first.id.clone()]),
            index: Index { format: FORMAT, start: first.id.clone(), folders: vec![first], songs: Vec::new() },
            ..Reading::default()
        });
        let changed = Condvar::new();
        thread::scope(|scope| {
            for _ in 0..READERS {
                scope.spawn(|| self.read_some(&state, &changed));
            }
        });
        let state = state.into_inner().unwrap_or_else(PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return Err(Error::Network("another server was chosen".into()));
        }
        match state.failed {
            Some(error) => Err(error),
            None => Ok(state.index),
        }
    }

    /// Reads folders until there are none left.
    fn read_some(&self, state: &Mutex<Reading>, changed: &Condvar) {
        loop {
            let (at, depth, id) = {
                let mut reading = lock(state);
                loop {
                    if reading.failed.is_some() || self.closed.load(Ordering::SeqCst) {
                        changed.notify_all();
                        return;
                    }
                    if let Some((at, depth)) = reading.waiting.pop() {
                        reading.busy += 1;
                        break (at, depth, reading.index.folders[at].id.clone());
                    }
                    if reading.busy == 0 {
                        changed.notify_all();
                        return;
                    }
                    reading = changed.wait(reading).unwrap_or_else(PoisonError::into_inner);
                }
            };
            // A NAS that is busy can miss a request, so each gets a second try.
            let listed = self.server.list(&id).or_else(|_| self.server.list(&id));
            let mut reading = lock(state);
            reading.busy -= 1;
            match listed {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Entry::Container(c) => {
                                let room = depth < MAX_DEPTH && reading.index.folders.len() < MAX_FOLDERS;
                                if room && reading.met.insert(c.id.clone()) {
                                    let place = reading.index.folders.len();
                                    reading.index.folders.push(Folder { id: c.id, title: c.title, parent: Some(at) });
                                    reading.waiting.push((place, depth + 1));
                                }
                            }
                            Entry::Item(i) => reading.index.songs.push(Found::new(at, song(i))),
                        }
                    }
                }
                // Gone since it was listed.
                Err(shanty_upnp::Error::Rejected(701, _)) => {}
                Err(why) => reading.failed = Some(error(why)),
            }
            changed.notify_all();
        }
    }

    fn list(&self, id: &str) -> Result<Vec<Item>> {
        Ok(self.server.list(id).map_err(error)?.into_iter().map(row).collect())
    }

    /// Fetches one page of a view, as [`View::load`] does for other servers.
    pub fn load(&self, view: &View, offset: u32) -> Result<Loaded> {
        let items = match view {
            View::Folders => self.list(&self.start.id)?,
            View::WholeServer => self.list(MediaServer::ROOT)?,
            View::Directory { id } => self.list(id)?,
            View::Albums { kind: "random", .. } => {
                let index = self.index()?;
                sample(index.albums(), RANDOM_ALBUMS).into_iter().map(|at| index.row(at)).collect()
            }
            View::Search { query } | View::LegacySearch { query } => {
                return Ok(self.index()?.search(query, offset as usize));
            }
            View::Queue | View::History => Vec::new(),
            _ => return Err(Error::NotSupported),
        };
        Ok(Loaded { items, more: false })
    }

    /// One album at random: its name and its songs.
    pub fn random_album(&self) -> Result<Option<(String, Vec<Song>)>> {
        let index = self.index()?;
        let Some(at) = sample(index.albums(), 1).pop() else {
            return Ok(None);
        };
        let folder = &index.folders[at];
        Ok(Some((clean(&folder.title), self.songs(&folder.id)?)))
    }

    /// Every song in a folder and the folders in it, in order.
    pub fn songs(&self, id: &str) -> Result<Vec<Song>> {
        let mut songs = Vec::new();
        self.add_songs(id, 0, &mut HashSet::new(), &mut songs)?;
        Ok(songs)
    }

    fn add_songs(&self, id: &str, depth: usize, met: &mut HashSet<String>, songs: &mut Vec<Song>) -> Result<()> {
        if depth > MAX_DEPTH || !met.insert(id.to_owned()) {
            return Ok(());
        }
        for item in self.list(id)? {
            match item {
                Item::Directory(d) => self.add_songs(&d.id, depth + 1, met, songs)?,
                Item::Song(s) => songs.push(s),
                _ => {}
            }
        }
        Ok(())
    }

    /// Fetches a song's audio.
    pub fn stream(&self, song: &Song) -> Result<MediaResponse> {
        let stream = self.server.open(&song.stream_id).map_err(error)?;
        Ok(MediaResponse {
            reader: stream.reader,
            content_type: stream.content_type,
            content_length: stream.length,
            file_name: None,
        })
    }
}

/// What was read, such as "4,655 folders and 46,788 songs" without the commas.
pub fn size_of(index: &Index) -> String {
    format!(
        "{} and {}",
        count(index.folders() as i64, "folder", "folders"),
        count(index.songs() as i64, "song", "songs")
    )
}

/// The list of folders a server offers, wherever it keeps it. Servers also list everything by
/// artist, album and so on, and there is no standard way to tell which is which but the name.
fn find_folders(server: &MediaServer) -> shanty_upnp::Result<Option<Container>> {
    let containers = |id: &str| -> shanty_upnp::Result<Vec<Container>> {
        let entries = server.list(id)?;
        Ok(entries
            .into_iter()
            .filter_map(|e| match e {
                Entry::Container(c) => Some(c),
                Entry::Item(_) => None,
            })
            .collect())
    };
    let named = |list: &[Container], words: &[&str]| {
        list.iter()
            .find(|c| {
                let title = c.title.to_lowercase();
                words.iter().any(|w| title.contains(w))
            })
            .cloned()
    };
    let top = containers(MediaServer::ROOT)?;
    // One under Music has only music in it, so is better than one for everything.
    if let Some(music) = named(&top, &["music", "audio"])
        && let Some(folders) = named(&containers(&music.id)?, &["folder"])
    {
        return Ok(Some(folders));
    }
    Ok(named(&top, &["folder"]))
}

fn load(file: &Path, start: &str) -> Option<Index> {
    let data = fs::read(file).ok()?;
    let index: Index = serde_json::from_slice(&data)
        .inspect_err(|error| tracing::warn!(%error, "couldn't read the index of folders"))
        .ok()?;
    let sound = index.folders.iter().enumerate().all(|(at, f)| f.parent.is_none_or(|p| p < at))
        && index.songs.iter().all(|s| s.folder < index.folders.len());
    (index.format == FORMAT && index.start == start && sound).then_some(index)
}

/// Where a server's index is kept.
pub fn index_file(dir: &Path, server_id: &str) -> PathBuf {
    let safe: String = server_id.chars().filter(char::is_ascii_alphanumeric).collect();
    dir.join(format!("folders-{safe}.json"))
}

/// Finds a server again, at the address it had or wherever it has moved to.
pub fn reach(location: &str, device: &str, wait: Duration) -> Result<MediaServer> {
    let known = url::Url::parse(location)
        .map_err(|_| Error::BadAddress("it isn't a web address"))
        .and_then(|l| MediaServer::from_location(&l).map_err(error));
    match known {
        Ok(server) if device.is_empty() || server.id == device => Ok(server),
        // Something else is there now, or nothing is.
        other => {
            let found = shanty_upnp::discover_servers(wait).into_iter().find(|s| !device.is_empty() && s.id == device);
            match (found, other) {
                (Some(server), _) => Ok(server),
                (None, Err(error)) => Err(error),
                (None, Ok(_)) => Err(Error::Network("a different server is at its address now".into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shanty_upnp::fake::FakeServer;

    fn library(name: &str) -> (Library, PathBuf) {
        let fake = FakeServer::start();
        let file = std::env::temp_dir().join(format!("shanty-folders-{}-{name}.json", std::process::id()));
        let _ = fs::remove_file(&file);
        let server = MediaServer::from_location(&fake.location).unwrap();
        (Library::open(server, file.clone()).unwrap(), file)
    }

    fn titles(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                Item::Directory(s) | Item::Song(s) => s.title.clone(),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn folders_are_found_under_music_and_browsed() {
        let (library, _) = library("browse");
        assert!(library.by_folder);
        let top = library.load(&View::Folders, 0).unwrap().items;
        assert_eq!(titles(&top), ["Artist", "Two discs", "Loose"]);
        assert_eq!(titles(&library.load(&View::WholeServer, 0).unwrap().items), ["Music", "Photo"]);
        assert!(matches!(library.load(&View::Playlists, 0), Err(Error::NotSupported)));
    }

    #[test]
    fn a_folder_gives_its_songs_and_those_of_its_folders_in_order() {
        let (library, _) = library("songs");
        let songs = library.songs("discs").unwrap();
        let titles: Vec<_> = songs.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["First", "Second", "Third", "Fourth"]);
        assert_eq!((songs[0].suffix.as_str(), songs[0].duration), ("mp3", Some(180)));
        let mut audio = Vec::new();
        std::io::Read::read_to_end(&mut library.stream(&songs[0]).unwrap().reader, &mut audio).unwrap();
        assert_eq!(audio, FakeServer::AUDIO);
    }

    #[test]
    fn the_index_finds_albums_and_joins_their_discs() {
        let (library, file) = library("index");
        assert!(library.is_stale());
        let index = library.index().unwrap();
        assert_eq!((index.folders(), index.songs()), (5, 8));
        let mut albums: Vec<_> = index.albums().into_iter().map(|at| index.folders[at].title.clone()).collect();
        albums.sort();
        // Not "Artist", which has an album in it, nor each disc by itself.
        assert_eq!(albums, ["Album", "Two discs"]);
        let album = index.folders.iter().position(|f| f.title == "Album").unwrap();
        assert_eq!(index.place(album), "Artist");
        let (_, songs) = library.random_album().unwrap().unwrap();
        assert!(songs.len() >= ALBUM_SONGS);
        // It is there for next time.
        assert!(!library.is_stale());
        assert_eq!(load(&file, "folders").unwrap().songs(), 8);
        assert!(load(&file, "somewhere else").is_none());
        let _ = fs::remove_file(file);
    }

    #[test]
    fn search_finds_folders_first_and_then_songs() {
        let (library, file) = library("search");
        let found = |query: &str| titles(&library.load(&View::Search { query: query.into() }, 0).unwrap().items);
        assert_eq!(found("DISCS two"), ["Two discs"]);
        assert_eq!(found("someone third"), ["Third"]);
        assert_eq!(found("nothing like this"), [""; 0]);
        assert_eq!(found("  "), [""; 0]);
        let _ = fs::remove_file(file);
    }

    /// Reads a real media server and changes nothing on it. A song is played with the sound right
    /// down. Set `SHANTY_TEST_MEDIA_SERVER` to its name, and run with `--ignored --nocapture`.
    #[test]
    #[ignore = "needs a media server on the network"]
    fn live_media_server() {
        use shanty_core::audio::{About, Engine, State, Track};

        let name = std::env::var("SHANTY_TEST_MEDIA_SERVER").expect("the server's name");
        let found = shanty_upnp::discover_servers(Duration::from_secs(4));
        println!("{} media server(s) found", found.len());
        let server = found.into_iter().find(|s| s.name == name).expect("the server");
        let again = reach("http://127.0.0.1:9/desc.xml", &server.id, Duration::from_secs(4)).unwrap();
        assert_eq!(again.id, server.id);

        let file = std::env::temp_dir().join(format!("shanty-folders-{}-live.json", std::process::id()));
        let library = Arc::new(Library::open(server, file.clone()).unwrap());
        println!("folders are in {:?}, {} at the top", library.start, library.list(&library.start.id).unwrap().len());
        let started = std::time::Instant::now();
        let index = library.index().unwrap();
        println!("read {} in {:.0?}", size_of(&index), started.elapsed());
        println!("{} albums, index of {} KB", index.albums().len(), fs::metadata(&file).unwrap().len() / 1024);
        let started = std::time::Instant::now();
        assert_eq!(load(&file, &library.start.id).unwrap().songs(), index.songs());
        println!("loaded again in {:.1?}", started.elapsed());
        let untidy = index.songs.iter().filter(|s| s.title.contains(&format!("/{}", s.artist)) && !s.artist.is_empty());
        println!("{} titles still have the artist after a slash", untidy.count());
        println!("{} songs of no known type", index.songs.iter().filter(|s| s.suffix.is_empty()).count());
        for item in &library.load(&View::Albums { kind: "random", genre: None, years: None }, 0).unwrap().items[..5] {
            println!("  {}", item.label(false));
        }

        let (title, songs) = library.random_album().unwrap().unwrap();
        println!("{title}: {} songs", songs.len());
        for song in songs.iter().take(4) {
            println!("  {}", crate::items::song_label(song));
        }
        let engine = Engine::new(0, "", 0);
        let (media, song) = (Arc::clone(&library), songs[0].clone());
        engine.load(Track {
            token: 1,
            open: Arc::new(move |_| media.stream(&song)),
            gain: 1.0,
            level: None,
            live: false,
            server_seek: false,
            start_ms: 0,
            duration_ms: songs[0].duration.map(|d| d as u64 * 1000),
            about: About::default(),
        });
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(250));
            if engine.status().state == State::Playing && engine.status().position_ms > 1500 {
                break;
            }
        }
        println!("{:?}, {:?}", engine.status(), engine.events());
        assert!(engine.status().position_ms > 1500, "it didn't play");
        engine.stop();
        let _ = fs::remove_file(file);
    }

    #[test]
    fn a_closed_library_stops_reading() {
        let (library, file) = library("closed");
        library.close();
        assert!(library.refresh().is_err());
        assert!(!file.exists());
    }

    #[test]
    fn titles_lose_only_what_the_server_added() {
        let tidy = |title, track| tidy(title, "Someone", "Hits (Japan)", track);
        assert_eq!(tidy("01 - Bailamos/Someone - Hits (Japan)", Some(1)), "Bailamos");
        assert_eq!(tidy("AC/DC medley", Some(1)), "AC/DC medley");
        // A number that isn't the track's is part of the name.
        assert_eq!(tidy("99 - Red Balloons", Some(4)), "99 - Red Balloons");
        assert_eq!(tidy("01 - Bailamos", None), "01 - Bailamos");
    }

    #[test]
    fn discs_are_told_from_albums() {
        for disc in ["CD1", "cd 2", "Disc 3 - Bonus CD", "Disk_01", "DISC-2"] {
            assert!(is_disc(disc), "{disc}");
        }
        for other in ["Discovery", "CD Singles", "Disco 2000", "Album", "1"] {
            assert!(!is_disc(other), "{other}");
        }
    }

    #[test]
    fn file_endings_come_from_the_address_or_the_type() {
        assert_eq!(file_ending("http://a/m/7.FLAC?x=1.y", ""), "flac");
        assert_eq!(file_ending("http://a/stream", "audio/mpeg"), "mp3");
        assert_eq!(file_ending("http://a.b/stream", "audio/strange"), "");
    }
}
