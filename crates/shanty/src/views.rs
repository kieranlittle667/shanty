//! What the main list can show, and how each is fetched.

use shanty_api::{
    AlbumQuery, Error, Result, Subsonic,
    models::Song,
    native::{Native, Page},
};

use crate::items::Item;

/// Rows fetched at a time from long lists.
pub const PAGE: u32 = 500;

#[derive(Debug, Clone, PartialEq)]
pub enum View {
    /// The play queue, filled from the player rather than the server.
    Queue,
    /// What has been played, also from the player.
    History,
    Artists,
    Artist {
        id: String,
        name: String,
    },
    AlbumsMenu,
    Albums {
        kind: &'static str,
        genre: Option<String>,
        years: Option<(i64, i64)>,
    },
    Album {
        id: String,
    },
    Playlists,
    Playlist {
        id: String,
    },
    SongsMenu,
    Random {
        genre: Option<String>,
        years: Option<(i64, i64)>,
    },
    Genres,
    GenreMenu {
        genre: String,
    },
    GenreSongs {
        genre: String,
    },
    Starred,
    Search {
        query: String,
    },
    LegacySearch {
        query: String,
    },
    Folders,
    Indexes {
        folder: String,
    },
    Directory {
        id: String,
    },
    Radio,
    Podcasts,
    Channel {
        id: String,
    },
    NewestEpisodes,
    Bookmarks,
    Shares,
    NowPlaying,
    Videos,
    Chat,
    Users,
    Jukebox,
    Similar {
        id: String,
    },
    TopSongs {
        artist: String,
        id: String,
    },
    SonicSimilar {
        id: String,
    },
    SonicPath {
        start: String,
        end: String,
    },
    AdminMenu,
    Records {
        resource: &'static str,
        filter: String,
    },
}

/// The list down the side, with what each opens.
pub fn sections(administrator: bool) -> Vec<(&'static str, View)> {
    let mut list = vec![
        ("Queue", View::Queue),
        ("History", View::History),
        ("Artists", View::Artists),
        ("Albums", View::AlbumsMenu),
        ("Playlists", View::Playlists),
        ("Songs", View::SongsMenu),
        ("Genres", View::Genres),
        ("Starred", View::Starred),
        ("Folders", View::Folders),
        ("Internet radio", View::Radio),
        ("Podcasts", View::Podcasts),
        ("Bookmarks", View::Bookmarks),
        ("Shares", View::Shares),
        ("Now playing", View::NowPlaying),
        ("Jukebox", View::Jukebox),
    ];
    if administrator {
        list.push(("Administration", View::AdminMenu));
    }
    list
}

fn link(title: &str, view: View) -> Item {
    Item::Link { title: title.into(), view }
}

fn albums(kind: &'static str) -> View {
    View::Albums { kind, genre: None, years: None }
}

/// The result of loading a view.
pub struct Loaded {
    pub items: Vec<Item>,
    /// Whether another page may follow.
    pub more: bool,
}

fn all(items: Vec<Item>) -> Result<Loaded> {
    Ok(Loaded { items, more: false })
}

fn paged(items: Vec<Item>) -> Result<Loaded> {
    let more = items.len() >= PAGE as usize;
    Ok(Loaded { items, more })
}

fn songs(list: Vec<Song>) -> Vec<Item> {
    list.into_iter().map(|s| if s.is_dir { Item::Directory(s) } else { Item::Song(s) }).collect()
}

impl View {
    pub fn title(&self) -> String {
        match self {
            Self::Queue => "Queue".into(),
            Self::History => "History".into(),
            Self::Artists => "Artists".into(),
            Self::Artist { name, .. } => format!("Albums by {name}"),
            Self::AlbumsMenu => "Albums".into(),
            Self::Albums { kind, genre, years } => match (*kind, genre, years) {
                ("byGenre", Some(genre), _) => format!("{genre} albums"),
                ("byYear", _, Some((from, to))) => format!("Albums from {from} to {to}"),
                ("newest", ..) => "Recently added albums".into(),
                ("recent", ..) => "Recently played albums".into(),
                ("frequent", ..) => "Most played albums".into(),
                ("highest", ..) => "Highest rated albums".into(),
                ("random", ..) => "Random albums".into(),
                ("starred", ..) => "Starred albums".into(),
                ("alphabeticalByArtist", ..) => "Albums by artist".into(),
                _ => "Albums by name".into(),
            },
            Self::Album { .. } => "Songs".into(),
            Self::Playlists => "Playlists".into(),
            Self::Playlist { .. } => "Playlist songs".into(),
            Self::SongsMenu => "Songs".into(),
            Self::Random { .. } => "Random songs".into(),
            Self::Genres => "Genres".into(),
            Self::GenreMenu { genre } => genre.clone(),
            Self::GenreSongs { genre } => format!("{genre} songs"),
            Self::Starred => "Starred".into(),
            Self::Search { query } | Self::LegacySearch { query } => format!("Search results for {query}"),
            Self::Folders => "Music folders".into(),
            Self::Indexes { .. } | Self::Directory { .. } => "Folder".into(),
            Self::Radio => "Internet radio".into(),
            Self::Podcasts => "Podcasts".into(),
            Self::Channel { .. } => "Episodes".into(),
            Self::NewestEpisodes => "Newest episodes".into(),
            Self::Bookmarks => "Bookmarks".into(),
            Self::Shares => "Shares".into(),
            Self::NowPlaying => "Now playing".into(),
            Self::Videos => "Videos".into(),
            Self::Chat => "Chat".into(),
            Self::Users => "Users".into(),
            Self::Jukebox => "Jukebox".into(),
            Self::Similar { .. } => "Similar songs".into(),
            Self::TopSongs { artist, .. } => format!("Top songs by {artist}"),
            Self::SonicSimilar { .. } => "Songs that sound similar".into(),
            Self::SonicPath { .. } => "Sonic path".into(),
            Self::AdminMenu => "Administration".into(),
            Self::Records { resource, .. } => match *resource {
                "user" => "Users",
                "player" => "Players and API keys",
                "library" => "Libraries",
                "transcoding" => "Transcoding",
                "plugin" => "Plugins",
                "missing" => "Missing files",
                "tag" => "Tags",
                "scrobble" => "Listening history",
                _ => "Records",
            }
            .into(),
        }
    }

    /// Whether the view shows only the chosen library, when one is chosen.
    pub fn by_library(&self) -> bool {
        matches!(
            self,
            Self::Artists
                | Self::Albums { .. }
                | Self::Random { .. }
                | Self::GenreSongs { .. }
                | Self::Starred
                | Self::Search { .. }
                | Self::Folders
        )
    }

    /// Fetches one page, starting `offset` items in. `library` is the music folder to keep to, or
    /// `None` for all of them. Blocks.
    pub fn load(&self, api: &Subsonic, native: Option<&Native>, library: Option<&str>, offset: u32) -> Result<Loaded> {
        match self {
            // Filled by the window.
            Self::Queue | Self::History => all(Vec::new()),
            Self::Artists => all(api.get_artists(library)?.into_iter().map(Item::Artist).collect()),
            Self::Artist { id, name } => {
                let artist = api.get_artist(id)?;
                let mut items = vec![link("Top songs", View::TopSongs { artist: name.clone(), id: id.clone() })];
                items.extend(artist.album.into_iter().map(Item::Album));
                all(items)
            }
            Self::AlbumsMenu => all(vec![
                link("All albums by name", albums("alphabeticalByName")),
                link("All albums by artist", albums("alphabeticalByArtist")),
                link("Recently added", albums("newest")),
                link("Recently played", albums("recent")),
                link("Most played", albums("frequent")),
                link("Highest rated", albums("highest")),
                link("Starred", albums("starred")),
                link("Random", albums("random")),
                link("By year or decade…", View::Albums { kind: "byYear", genre: None, years: Some((3000, 0)) }),
            ]),
            Self::Albums { kind, genre, years } => {
                let query = AlbumQuery {
                    kind: (*kind).into(),
                    size: PAGE,
                    offset,
                    from_year: years.map(|y| y.0),
                    to_year: years.map(|y| y.1),
                    genre: genre.clone(),
                    music_folder: library.map(str::to_owned),
                };
                let list = match api.get_album_list2(&query) {
                    Err(Error::NotSupported) => api.get_album_list(&query)?,
                    other => other?,
                };
                let items: Vec<_> = list.into_iter().map(Item::Album).collect();
                // A random list has no next page, only another shuffle.
                if *kind == "random" { all(items) } else { paged(items) }
            }
            Self::Album { id } => all(songs(api.get_album(id)?.song)),
            Self::Playlists => all(api.get_playlists(None)?.into_iter().map(Item::Playlist).collect()),
            Self::Playlist { id } => all(api
                .get_playlist(id)?
                .entry
                .into_iter()
                .enumerate()
                .map(|(position, song)| Item::Entry { song, position })
                .collect()),
            Self::SongsMenu => all(vec![
                link("Random songs", View::Random { genre: None, years: None }),
                link("Starred", View::Starred),
                link("Newest podcast episodes", View::NewestEpisodes),
                link("Videos", View::Videos),
            ]),
            Self::Random { genre, years } => all(songs(api.get_random_songs(
                100,
                genre.as_deref(),
                years.map(|y| y.0),
                years.map(|y| y.1),
                library,
            )?)),
            Self::Genres => {
                let mut genres = api.get_genres()?;
                genres.sort_by_key(|g| g.value.to_lowercase());
                all(genres.into_iter().map(Item::Genre).collect())
            }
            Self::GenreMenu { genre } => all(vec![
                link("Albums", View::Albums { kind: "byGenre", genre: Some(genre.clone()), years: None }),
                link("Songs", View::GenreSongs { genre: genre.clone() }),
                link("Random songs", View::Random { genre: Some(genre.clone()), years: None }),
            ]),
            Self::GenreSongs { genre } => paged(songs(api.get_songs_by_genre(genre, PAGE, offset, library)?)),
            Self::Starred => {
                let starred = api.get_starred2(library)?;
                let mut items: Vec<Item> = starred.artist.into_iter().map(Item::Artist).collect();
                items.extend(starred.album.into_iter().map(Item::Album));
                items.extend(songs(starred.song));
                all(items)
            }
            Self::Search { query } => {
                // The first page has artists and albums too; later pages are more songs.
                let counts = if offset == 0 { [30, 50, PAGE] } else { [0, 0, PAGE] };
                let found = api.search3(query, counts, [0, 0, offset], library)?;
                let more = found.song.len() >= PAGE as usize;
                let mut items: Vec<Item> = found.artist.into_iter().map(Item::Artist).collect();
                items.extend(found.album.into_iter().map(Item::Album));
                items.extend(songs(found.song));
                Ok(Loaded { items, more })
            }
            Self::LegacySearch { query } => {
                let found = api.search(None, None, None, Some(query), PAGE, offset, None)?;
                paged(songs(found.matches))
            }
            Self::Folders => all(api
                .get_music_folders()?
                .into_iter()
                .filter(|f| library.is_none_or(|id| f.id == id))
                .map(Item::Folder)
                .collect()),
            Self::Indexes { folder } => {
                let indexes = api.get_indexes(Some(folder), None)?;
                let mut items: Vec<Item> = indexes
                    .index
                    .into_iter()
                    .flat_map(|i| i.artist)
                    .map(|a| Item::Directory(Song { id: a.id, title: a.name, is_dir: true, ..Song::default() }))
                    .collect();
                items.extend(songs(indexes.child));
                all(items)
            }
            Self::Directory { id } => all(songs(api.get_music_directory(id)?.child)),
            Self::Radio => all(api.get_internet_radio_stations()?.into_iter().map(Item::Radio).collect()),
            Self::Podcasts => all(api.get_podcasts(None, false)?.into_iter().map(Item::Channel).collect()),
            Self::Channel { id } => {
                all(api.get_podcasts(Some(id), true)?.into_iter().flat_map(|c| c.episode).map(Item::Episode).collect())
            }
            Self::NewestEpisodes => all(api.get_newest_podcasts(100)?.into_iter().map(Item::Episode).collect()),
            Self::Bookmarks => all(api.get_bookmarks()?.into_iter().map(Item::Bookmark).collect()),
            Self::Shares => all(api.get_shares()?.into_iter().map(Item::Share).collect()),
            Self::NowPlaying => all(api
                .get_now_playing()?
                .into_iter()
                .map(|song| {
                    if song.username.is_empty() {
                        Item::Song(song)
                    } else {
                        let mut song = song;
                        // Read the listener first.
                        song.title = format!("{} is playing {}", song.username, song.display_title());
                        Item::Song(song)
                    }
                })
                .collect()),
            Self::Videos => all(songs(api.get_videos()?)),
            Self::Chat => all(api.get_chat_messages(None)?.into_iter().map(Item::Chat).collect()),
            Self::Users => all(api.get_users()?.into_iter().map(Item::User).collect()),
            Self::Jukebox => {
                let jukebox = api.jukebox_control("get", None, None, &[], None)?;
                let state = if jukebox.playing { "playing" } else { "stopped" };
                let mut items = vec![Item::Note(format!(
                    "Jukebox {state}, volume {} percent. Space starts or stops it.",
                    (jukebox.gain * 100.0).round()
                ))];
                items.extend(jukebox.entry.into_iter().enumerate().map(|(position, song)| {
                    let mut song = song;
                    if jukebox.playing && position as i64 == jukebox.current_index {
                        song.title = format!("Playing: {}", song.display_title());
                    }
                    Item::Entry { song, position }
                }));
                all(items)
            }
            Self::Similar { id } => all(songs(api.get_similar_songs2(id, 100)?)),
            Self::TopSongs { artist, id } => all(songs(api.get_top_songs(artist, Some(id), 50)?)),
            Self::SonicSimilar { id } => {
                all(songs(api.get_sonic_similar_tracks(id, 100)?.into_iter().map(|m| m.entry).collect()))
            }
            Self::SonicPath { start, end } => {
                all(songs(api.find_sonic_path(start, end, 25)?.into_iter().map(|m| m.entry).collect()))
            }
            Self::AdminMenu => {
                let records = |title: &str, resource: &'static str| {
                    link(title, View::Records { resource, filter: String::new() })
                };
                all(vec![
                    records("Users", "user"),
                    records("Players and API keys", "player"),
                    records("Libraries", "library"),
                    records("Transcoding", "transcoding"),
                    records("Plugins", "plugin"),
                    records("Missing files", "missing"),
                    records("Tags", "tag"),
                    records("Listening history", "scrobble"),
                    link("Users, through the Subsonic API", View::Users),
                    link("Chat", View::Chat),
                ])
            }
            Self::Records { resource, filter } => {
                let native = native.ok_or(Error::NotSupported)?;
                let sort = match *resource {
                    "user" => "userName",
                    "missing" => "path",
                    "tag" => "tagValue",
                    "scrobble" => "submission_time",
                    "plugin" => "id",
                    _ => "name",
                };
                let mut page = Page::new(u64::from(offset), u64::from(PAGE), sort);
                page.descending = *resource == "scrobble";
                if !filter.is_empty() {
                    page = page.filter("name", filter);
                }
                let found = native.list(resource, &page)?;
                let items = found.items.into_iter().map(|value| Item::Record { resource, value }).collect();
                paged(items)
            }
        }
    }
}

/// The songs a row stands for, for playing or adding to a list. A genre keeps to `library`.
/// Blocks.
pub fn songs_of(item: &Item, api: &Subsonic, library: Option<&str>) -> Result<Vec<Song>> {
    Ok(match item {
        Item::Album(a) => api.get_album(&a.id)?.song,
        Item::Artist(a) => {
            let mut songs = Vec::new();
            for album in api.get_artist(&a.id)?.album {
                songs.extend(api.get_album(&album.id)?.song);
            }
            songs
        }
        Item::Playlist(p) => api.get_playlist(&p.id)?.entry,
        Item::Genre(g) => genre_songs(api, &g.value, library)?,
        Item::Directory(d) => directory_songs(api, &d.id, 0)?,
        Item::Record { value, .. } => {
            let id = crate::items::field(value, "mediaFileId");
            if id.is_empty() { Vec::new() } else { vec![api.get_song(id)?] }
        }
        _ => item.song().cloned().into_iter().collect(),
    })
}

/// Every song of a genre, which the server only hands out a page at a time.
fn genre_songs(api: &Subsonic, genre: &str, library: Option<&str>) -> Result<Vec<Song>> {
    let mut songs = Vec::new();
    // The limit stops a server that ignores the offset from being asked for ever.
    for page in 0..200 {
        let found = api.get_songs_by_genre(genre, PAGE, page * PAGE, library)?;
        let last = found.len() < PAGE as usize;
        songs.extend(found);
        if last {
            break;
        }
    }
    Ok(songs)
}

fn directory_songs(api: &Subsonic, id: &str, depth: u32) -> Result<Vec<Song>> {
    let mut songs = Vec::new();
    // The limit stops a folder that contains itself.
    if depth > 8 {
        return Ok(songs);
    }
    for child in api.get_music_directory(id)?.child {
        if child.is_dir {
            songs.extend(directory_songs(api, &child.id, depth + 1)?);
        } else {
            songs.push(child);
        }
    }
    Ok(songs)
}
