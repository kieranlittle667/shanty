//! What each command does to the selected row.

use std::{path::PathBuf, rc::Rc, sync::Arc, sync::atomic::Ordering};

use serde_json::{Value, json};
use shanty_api::{AlbumQuery, Error, Result, Subsonic, models::Song, native::Native, safe_web_link};
use shanty_core::{files, queue::sample};
use wxdragon::prelude::*;

use crate::{
    actions::Action,
    app::{App, State},
    dialogs::{self, check, form, text},
    folders,
    items::{Item, field, record_id},
    source::Source,
    tasks,
    text::{clean, count, details, join, parse_clock, strip_html},
    views::{View, songs_of},
};

/// Whether a command only needs the songs themselves, which is all a media server has. The rest are
/// for things a Subsonic server keeps, such as stars and playlists.
fn for_files(action: Action) -> bool {
    use Action as A;
    matches!(
        action,
        A::Open
            | A::PlayNow
            | A::PlayShuffled
            | A::PlayNext
            | A::AddToQueue
            | A::MixIn
            | A::CopySongs
            | A::PasteSongs
            | A::Download
            | A::Properties
            | A::Delete
            | A::MoveUp
            | A::MoveDown
    )
}

/// Whether a command makes sense for a row, which is what the context menu lists.
pub fn applies(action: Action, item: &Item, view: &View, state: &State) -> bool {
    use Action as A;
    if state.media_library.is_some() && !for_files(action) {
        return false;
    }
    let native = state.native.is_some();
    let api = state.api.as_deref();
    let supports = |name: &str| api.is_some_and(|a| a.supports(name));
    let is_song = item.song().is_some();
    let record = |name: &str| matches!(item, Item::Record { resource, .. } if *resource == name);
    let in_jukebox = *view == View::Jukebox;
    let own_playlist_view = matches!(view, View::Playlist { .. });
    match action {
        A::Open => !matches!(item, Item::Note(_)),
        A::PlayNow | A::PlayNext | A::AddToQueue | A::MixIn => {
            item.playable() && !(matches!(item, Item::Radio(_)) && action != A::PlayNow)
        }
        A::PlayShuffled => {
            !in_jukebox
                && matches!(
                    item,
                    Item::Song(_)
                        | Item::Entry { .. }
                        | Item::Artist(_)
                        | Item::Album(_)
                        | Item::Playlist(_)
                        | Item::Genre(_)
                        | Item::Directory(_)
                )
        }
        A::AddToPlaylist => item.playable() && !matches!(item, Item::Radio(_) | Item::Episode(_)),
        A::CopySongs => item.playable() && !matches!(item, Item::Radio(_) | Item::Episode(_)),
        A::PasteSongs => !state.copied.is_empty() && matches!(view, View::Queue | View::Playlist { .. }),
        A::SendToJukebox => item.playable() && !in_jukebox && !matches!(item, Item::Radio(_) | Item::Episode(_)),
        A::Star | A::Rate0 | A::Rate1 | A::Rate2 | A::Rate3 | A::Rate4 | A::Rate5 => {
            item.annotation_id().is_some() && !matches!(item, Item::Episode(_))
        }
        A::Download => item.playable() && !matches!(item, Item::Radio(_)),
        A::Share => {
            matches!(item, Item::Album(_) | Item::Playlist(_)) || (is_song && !matches!(item, Item::Episode(_)))
        }
        A::Properties => !matches!(item, Item::Note(_) | Item::Link { .. } | Item::Up | Item::More),
        A::AboutItem => is_song || matches!(item, Item::Artist(_) | Item::Album(_)),
        A::Edit => {
            matches!(item, Item::Playlist(p) if !p.readonly || native)
                || matches!(item, Item::Radio(_) | Item::Share(_) | Item::Bookmark(_) | Item::User(_))
                || record("user")
                || record("player")
                || record("library")
                || record("transcoding")
                || record("plugin")
        }
        A::UserLibraries => record("user") && native,
        A::Delete => {
            matches!(item, Item::Queued { .. } | Item::Played { .. } | Item::Radio(_))
                || matches!(item, Item::Share(_) | Item::Bookmark(_))
                || matches!(item, Item::Playlist(p) if !p.readonly || native)
                || matches!(item, Item::Channel(_) | Item::Episode(_) | Item::User(_))
                || (matches!(item, Item::Entry { .. }) && (own_playlist_view || in_jukebox))
                || ["user", "player", "library", "transcoding", "missing"].iter().any(|r| record(r))
        }
        A::MoveUp | A::MoveDown => {
            matches!(item, Item::Queued { .. }) || (matches!(item, Item::Entry { .. }) && own_playlist_view)
        }
        A::GoToArtist => matches!(item, Item::Album(_)) || is_song,
        A::GoToAlbum => item.song().is_some_and(|s| !s.album_id.is_empty()),
        A::Similar => is_song || matches!(item, Item::Artist(_) | Item::Album(_)),
        A::TopSongs => matches!(item, Item::Artist(_)) || item.song().is_some_and(|s| !s.artist.is_empty()),
        A::SonicSimilar | A::SonicPathStart => is_song && supports("sonicSimilarity"),
        A::SonicPathEnd => is_song && supports("sonicSimilarity") && state.path_start.is_some(),
        A::InPlaylists | A::FileTags => native && is_song && !matches!(item, Item::Episode(_)),
        A::TranscodeInfo => is_song && supports("transcoding"),
        A::RefreshMetadata => {
            native && (is_song || matches!(item, Item::Artist(_) | Item::Album(_) | Item::Playlist(_)))
        }
        A::SaveCover => !cover_id(item).is_empty(),
        A::UploadImage | A::RemoveImage => {
            native && matches!(item, Item::Playlist(_) | Item::Artist(_) | Item::Radio(_))
        }
        A::ExportPlaylist => native && matches!(item, Item::Playlist(_)),
        A::CopyLink => matches!(item, Item::Share(_) | Item::Radio(_) | Item::Channel(_)),
        A::OpenWebPage => web_link(item).is_some(),
        _ => false,
    }
}

fn cover_id(item: &Item) -> &str {
    match item {
        Item::Album(a) => &a.cover_art,
        Item::Artist(a) => &a.cover_art,
        Item::Playlist(p) => &p.cover_art,
        Item::Radio(r) => &r.cover_art,
        Item::Channel(c) => &c.cover_art,
        _ => item.song().map_or("", |s| &s.cover_art),
    }
}

/// A web address belonging to the row, only if it is safe to hand to a browser.
fn web_link(item: &Item) -> Option<String> {
    let link = match item {
        Item::Share(s) => &s.url,
        Item::Radio(r) => &r.home_page_url,
        Item::Channel(c) => &c.url,
        _ => return None,
    };
    safe_web_link(link)
}

/// Runs a request off the UI thread. A failure is shown to the user.
pub fn background<T: Send + 'static>(
    app: &Rc<App>,
    doing: &str,
    work: impl FnOnce() -> Result<T> + Send + 'static,
    done: impl FnOnce(&Rc<App>, T) + 'static,
) {
    app.status(doing);
    let app = Rc::clone(app);
    let doing = doing.to_owned();
    tasks::spawn(work, move |result| match result {
        Ok(value) => done(&app, value),
        Err(Error::NotSupported) => app.alert("This server doesn't offer that."),
        Err(error) => app.alert(&format!("{doing} failed. {error}")),
    });
}

/// Runs a change, says `message`, and fetches the view again.
pub fn change(app: &Rc<App>, doing: &str, message: &'static str, work: impl FnOnce() -> Result<()> + Send + 'static) {
    background(app, doing, work, move |app, ()| {
        app.reload();
        app.say(message);
    });
}

/// Whether an edit by position is still on its way, so another would hit the wrong row.
fn still_editing(app: &App) -> bool {
    let busy = app.state.borrow().editing_list;
    if busy {
        app.say("Still saving the last change.");
    }
    busy
}

/// As [`change`], for an edit that names a row by its place in the list.
fn edit_list(
    app: &Rc<App>,
    doing: &'static str,
    message: impl Into<String>,
    work: impl FnOnce() -> Result<()> + Send + 'static,
) {
    let message = message.into();
    app.state.borrow_mut().editing_list = true;
    app.status(doing);
    let app = Rc::clone(app);
    tasks::spawn(work, move |result| {
        app.state.borrow_mut().editing_list = false;
        match result {
            Ok(()) => {
                app.reload();
                app.say(&message);
            }
            Err(error) => app.alert(&format!("{doing} failed. {error}")),
        }
    });
}

fn confirm(app: &App, question: &str) -> bool {
    if !app.state.borrow().settings.confirm_delete {
        return true;
    }
    dialogs::confirm(&app.frame, clean(question), "Shanty")
}

fn native(app: &App) -> Option<Arc<Native>> {
    let native = app.state.borrow().native.clone();
    if native.is_none() {
        app.alert("This needs a Navidrome server, signed in to with a password rather than an API key.");
    }
    native
}

fn copy(app: &App, text: &str, message: &str) {
    if Clipboard::get().set_text(text) {
        app.say(message);
    } else {
        app.alert("Couldn't use the clipboard.");
    }
}

pub fn run(app: &Rc<App>, action: Action) {
    use Action as A;
    // Commands that don't need a selected row.
    match action {
        A::Servers => return crate::servers::manage(app),
        A::SwitchServer => return crate::servers::switch(app),
        A::PlayRandomAlbum => return play_random_album(app),
        A::ServerInfo | A::ScanLibrary | A::FullScan if app.state.borrow().media_library.is_some() => {
            return media_server_command(app, action);
        }
        A::Settings => return crate::prefs::settings(app),
        A::Shortcuts => return crate::prefs::shortcuts(app),
        A::OutputDevice => return crate::prefs::output_device(app),
        A::PlayOn => return crate::prefs::play_on(app),
        A::Downloads => return cancel_downloads(app),
        A::Help => return crate::help::show_guide(app),
        A::OpenLogs => return crate::help::open_folder(app),
        A::CheckUpdates => return crate::update::check_now(app),
        A::Credits => return crate::help::show_credits(app),
        A::About => return crate::help::about(app),
        A::Lyrics => return lyrics(app),
        A::BookmarkHere => return bookmark_here(app),
        A::SleepTimer => return crate::prefs::sleep_timer(app),
        A::ClearQueue => return clear_queue(app),
        A::SaveQueue => return save_queue_as_playlist(app),
        A::LoadQueue => return fetch_queue(app),
        // Works on an empty queue or playlist too, where there's no song to be on.
        A::PasteSongs => return paste_songs(app),
        A::Search => return search(app),
        A::FilterYears => return filter_years(app),
        A::New => return crate::admin::new_thing(app),
        A::ServerInfo
        | A::ScanLibrary
        | A::FullScan
        | A::ImportPlaylist
        | A::ChangePassword
        | A::NewApiKey
        | A::QuickConnect
        | A::ListenBrainz
        | A::RemoveAllMissing
        | A::RescanPlugins
        | A::ShowConfig
        | A::SendChat
        | A::RefreshPodcasts
        | A::JukeboxToggle
        | A::JukeboxShuffle
        | A::JukeboxClear
        | A::JukeboxVolume => return crate::admin::server_command(app, action),
        _ => {}
    }
    let Some((_, item)) = app.selected() else {
        app.say("Nothing is selected.");
        return;
    };
    let view = app.view();
    if !applies(action, &item, &view, &app.state.borrow()) {
        app.say(&format!("{} isn't available here.", action.plain_label()));
        return;
    }
    match action {
        A::Open => open(app, &item),
        A::PlayNow => play_now(app, &item),
        A::PlayShuffled => play_shuffled(app, &item),
        A::PlayNext => enqueue(app, &item, true),
        A::AddToQueue => enqueue(app, &item, false),
        A::MixIn => mix_into_queue(app, &item),
        A::AddToPlaylist => add_to_playlist(app, &item),
        A::CopySongs => copy_songs(app, &item),
        A::SendToJukebox => send_to_jukebox(app, &item),
        A::Star => star(app, &item),
        A::Rate0 => rate(app, &item, 0),
        A::Rate1 => rate(app, &item, 1),
        A::Rate2 => rate(app, &item, 2),
        A::Rate3 => rate(app, &item, 3),
        A::Rate4 => rate(app, &item, 4),
        A::Rate5 => rate(app, &item, 5),
        A::Download => download(app, &item),
        A::Share => share(app, &item),
        A::Properties => properties(app, &item),
        A::AboutItem => about_item(app, &item),
        A::Edit => crate::admin::edit(app, &item),
        A::UserLibraries => crate::admin::user_libraries(app, &item),
        A::Delete => delete(app, &item),
        A::MoveUp => move_row(app, &item, false),
        A::MoveDown => move_row(app, &item, true),
        A::GoToArtist => go_to_artist(app, &item),
        A::GoToAlbum => {
            if let Some(song) = item.song() {
                app.push(View::Album { id: song.album_id.clone() });
            }
        }
        A::Similar => {
            let id = match &item {
                Item::Artist(a) => a.id.clone(),
                Item::Album(a) => a.id.clone(),
                _ => item.song().map(|s| s.id.clone()).unwrap_or_default(),
            };
            app.push(View::Similar { id });
        }
        A::TopSongs => {
            let (artist, id) = match &item {
                Item::Artist(a) => (a.name.clone(), a.id.clone()),
                _ => item.song().map(|s| (s.artist.clone(), s.artist_id.clone())).unwrap_or_default(),
            };
            app.push(View::TopSongs { artist, id });
        }
        A::SonicSimilar => {
            if let Some(song) = item.song() {
                app.push(View::SonicSimilar { id: song.id.clone() });
            }
        }
        A::SonicPathStart => {
            if let Some(song) = item.song() {
                app.state.borrow_mut().path_start = Some(song.id.clone());
                app.say(&format!("Path starts at {}. Now choose where it ends.", song.display_title()));
            }
        }
        A::SonicPathEnd => {
            let start = app.state.borrow().path_start.clone();
            if let (Some(start), Some(song)) = (start, item.song()) {
                app.push(View::SonicPath { start, end: song.id.clone() });
            }
        }
        A::InPlaylists => in_playlists(app, &item),
        A::FileTags => file_tags(app, &item),
        A::TranscodeInfo => transcode_info(app, &item),
        A::RefreshMetadata => refresh_metadata(app, &item),
        A::SaveCover => save_cover(app, &item),
        A::UploadImage => upload_image(app, &item),
        A::RemoveImage => remove_image(app, &item),
        A::ExportPlaylist => export_playlist(app, &item),
        A::CopyLink => {
            let link = match &item {
                Item::Share(s) => s.url.clone(),
                Item::Radio(r) => r.stream_url.clone(),
                Item::Channel(c) => c.url.clone(),
                _ => String::new(),
            };
            copy(app, &clean(&link), "Link copied");
        }
        A::OpenWebPage => {
            if let Some(link) = web_link(&item)
                && !wxdragon::utils::launch_default_browser(&link, wxdragon::utils::BrowserLaunchFlags::Default)
            {
                app.alert("Couldn't open the web browser.");
            }
        }
        _ => {}
    }
}

// Opening and playing.

fn open(app: &Rc<App>, item: &Item) {
    match item {
        Item::Link { view, .. } => {
            if matches!(view, View::Albums { kind: "byYear", .. }) {
                filter_years(app);
            } else {
                app.push(view.clone());
            }
        }
        Item::Artist(a) => app.push(View::Artist { id: a.id.clone(), name: a.name.clone() }),
        Item::Album(a) => app.push(View::Album { id: a.id.clone() }),
        Item::Playlist(p) => app.push(View::Playlist { id: p.id.clone() }),
        Item::Genre(g) => app.push(View::GenreMenu { genre: g.value.clone() }),
        Item::Folder(f) => app.push(View::Indexes { folder: f.id.clone() }),
        Item::Directory(d) => app.push(View::Directory { id: d.id.clone() }),
        Item::Channel(c) => app.push(View::Channel { id: c.id.clone() }),
        Item::Song(_)
        | Item::Episode(_)
        | Item::Queued { .. }
        | Item::Played { .. }
        | Item::Entry { .. }
        | Item::Radio(_)
        | Item::Bookmark(_) => {
            play_now(app, item);
        }
        Item::Chat(m) => dialogs::show_text(&app.frame, &clean(&m.username), &clean(&m.message)),
        Item::Share(_) | Item::User(_) | Item::Record { .. } => properties(app, item),
        Item::Up | Item::More | Item::Note(_) => {}
    }
}

/// Whether a row is a podcast episode the server doesn't have, so it can't be played. If so, says
/// what to do about it.
fn not_downloaded(app: &App, item: &Item) -> bool {
    let missing = matches!(item, Item::Episode(episode) if !episode.is_downloaded());
    if missing {
        app.alert("The server hasn't downloaded this episode yet. Choose Download in the Item menu to fetch it first.");
    }
    missing
}

fn play_now(app: &Rc<App>, item: &Item) {
    match item {
        Item::Radio(station) => {
            app.state.borrow_mut().player.play_radio(station.clone());
            app.say(&format!("Tuning in to {}", station.name));
            app.update_now();
        }
        Item::Queued { key, .. } => {
            {
                let state = &mut *app.state.borrow_mut();
                state.player.play_entry(*key, &state.settings, 0);
            }
            app.update_now();
            app.queue_shown_changed();
            // With announcements on, the new song is spoken anyway.
            if !app.state.borrow().settings.announce_tracks {
                app.say_selected("Playing");
            }
        }
        // Played again from the history, without losing what is waiting.
        Item::Played { song, .. } => {
            {
                let state = &mut *app.state.borrow_mut();
                if let Some(key) = state.player.queue.play_next(vec![song.clone()]) {
                    state.player.play_entry(key, &state.settings, 0);
                }
            }
            app.update_now();
            app.queue_shown_changed();
        }
        Item::Entry { position, .. } if app.view() == View::Jukebox => {
            let Some(api) = app.api() else { return };
            let position = *position;
            change(app, "Skipping the jukebox", "Playing on the server", move || {
                api.jukebox_control("skip", Some(position), None, &[], None)?;
                api.jukebox_control("start", None, None, &[], None).map(drop)
            });
        }
        Item::Bookmark(bookmark) => {
            let position = u64::try_from(bookmark.position).unwrap_or(0);
            {
                let state = &mut *app.state.borrow_mut();
                state.player.play_from(bookmark.entry.clone(), position, &state.settings);
            }
            app.update_now();
            app.queue_shown_changed();
        }
        Item::Song(_) | Item::Entry { .. } => {
            // Play the whole list from here, so it carries on to the next song.
            let (songs, start) = listed_songs(app);
            start_playing(app, songs, Some(start));
        }
        Item::Episode(episode) => {
            if not_downloaded(app, item) {
                return;
            }
            start_playing(app, vec![episode.clone()], Some(0));
        }
        _ => {
            let Some(source) = app.source() else { return };
            let item = item.clone();
            let library = app.library();
            background(
                app,
                "Fetching songs",
                move || source.songs_of(&item, library.as_deref()),
                |app, songs| {
                    if songs.is_empty() {
                        app.say("There are no songs there.");
                    } else {
                        start_playing(app, songs, None);
                    }
                },
            );
        }
    }
}

/// The songs listed in the current view, and where the selected one is among them.
fn listed_songs(app: &Rc<App>) -> (Vec<Song>, usize) {
    let mut songs = Vec::new();
    let mut start = 0;
    let selected = app.selected().map(|(k, _)| k);
    for (key, row) in app.items() {
        if let Item::Song(s) | Item::Entry { song: s, .. } = row {
            if Some(&key) == selected.as_ref() {
                start = songs.len();
            }
            songs.push(s);
        }
    }
    (songs, start)
}

/// Turns shuffle on and plays a playlist, album or anything else with songs from a random one.
/// On a song, the whole list it is in is shuffled.
fn play_shuffled(app: &Rc<App>, item: &Item) {
    if matches!(item, Item::Song(_) | Item::Entry { .. }) {
        let (songs, _) = listed_songs(app);
        start_shuffled(app, songs);
        return;
    }
    let Some(source) = app.source() else { return };
    let item = item.clone();
    let library = app.library();
    background(app, "Fetching songs", move || source.songs_of(&item, library.as_deref()), start_shuffled);
}

fn start_shuffled(app: &Rc<App>, songs: Vec<Song>) {
    if songs.is_empty() {
        app.say("There are no songs there.");
        return;
    }
    let was_on = {
        let state = &mut *app.state.borrow_mut();
        let was_on = state.player.queue.shuffle();
        // Turned on first, so the new queue is shuffled as it is made and starts on a random song.
        state.player.queue.set_shuffle(true);
        state.player.play_songs(songs, None, &state.settings);
        was_on
    };
    app.update_now();
    app.queue_shown_changed();
    if !was_on {
        app.say("Shuffle on");
    }
}

fn play_random_album(app: &Rc<App>) {
    let Some(source) = app.source() else { return };
    let library = app.library();
    background(
        app,
        "Choosing an album",
        move || match source {
            Source::Media(media) => media.random_album(),
            Source::Subsonic(api) => {
                let query =
                    AlbumQuery { kind: "random".into(), size: 1, music_folder: library, ..AlbumQuery::default() };
                let list = match api.get_album_list2(&query) {
                    Err(Error::NotSupported) => api.get_album_list(&query)?,
                    other => other?,
                };
                let Some(album) = list.into_iter().next() else { return Ok(None) };
                let name = join(&[album.display_name().to_owned(), album.performer().to_owned()]);
                Ok(Some((name, api.get_album(&album.id)?.song)))
            }
        },
        |app, album| match album {
            Some((name, songs)) if !songs.is_empty() => {
                let number = songs.len() as i64;
                start_playing(app, songs, None);
                app.say(&format!("Playing {name}, {}", count(number, "song", "songs")));
            }
            _ => app.say("There are no albums to choose from."),
        },
    );
}

/// The commands of the Server menu that a media server has an answer to.
fn media_server_command(app: &Rc<App>, action: Action) {
    let (media, server) = {
        let state = app.state.borrow();
        (state.media_library.clone(), state.settings.active().cloned())
    };
    let (Some(media), Some(server)) = (media, server) else { return };
    let ask_again = action != Action::ServerInfo;
    if ask_again {
        app.say("Reading the server's folders. This can take a minute or two.");
    }
    background(
        app,
        "Reading the folders",
        move || if ask_again { media.refresh() } else { media.index() },
        move |app, index| {
            let size = folders::size_of(&index);
            if ask_again {
                app.say(&format!("Finished reading {size}"));
            } else {
                let text = format!("Name: {}\nType: media server\nAddress: {}\nMusic: {size}", server.name, server.url);
                dialogs::show_text(&app.frame, "Server information", &text);
            }
        },
    );
}

fn start_playing(app: &Rc<App>, songs: Vec<Song>, start: Option<usize>) {
    {
        let state = &mut *app.state.borrow_mut();
        state.player.play_songs(songs, start, &state.settings);
    }
    app.update_now();
    app.queue_shown_changed();
}

fn enqueue(app: &Rc<App>, item: &Item, next: bool) {
    if not_downloaded(app, item) {
        return;
    }
    let Some(source) = app.source() else { return };
    let item = item.clone();
    let library = app.library();
    background(
        app,
        "Fetching songs",
        move || source.songs_of(&item, library.as_deref()),
        move |app, songs| {
            if songs.is_empty() {
                app.say("There are no songs there.");
                return;
            }
            let number = songs.len() as i64;
            {
                let mut state = app.state.borrow_mut();
                if next {
                    state.player.queue.play_next(songs);
                } else {
                    state.player.queue.add(songs);
                }
                state.player.queue_changed();
            }
            app.queue_shown_changed();
            let place = if next { "to play next" } else { "to the queue" };
            app.say(&format!("Added {} {place}", count(number, "song", "songs")));
        },
    );
}

/// Spreads some of a playlist, or anything else with songs, through the queue's waiting songs.
fn mix_into_queue(app: &Rc<App>, item: &Item) {
    if not_downloaded(app, item) {
        return;
    }
    let Some(source) = app.source() else { return };
    let Some(answers) =
        form(&app.frame, "Mix into the queue", vec![text("&Songs to mix in (0 for all of them)", "10")])
    else {
        return;
    };
    let wanted = match answers.trimmed(0).parse::<usize>() {
        Ok(0) => usize::MAX,
        Ok(number) => number,
        Err(_) => return app.alert("Enter a number of songs."),
    };
    let item = item.clone();
    let library = app.library();
    background(
        app,
        "Fetching songs",
        move || source.songs_of(&item, library.as_deref()),
        move |app, songs| {
            if songs.is_empty() {
                app.say("There are no songs there.");
                return;
            }
            let added = {
                let mut state = app.state.borrow_mut();
                // Songs already in the queue aren't added a second time.
                let present: std::collections::HashSet<String> =
                    state.player.queue.entries().iter().map(|e| e.song.id.clone()).collect();
                let fresh = songs.into_iter().filter(|s| !present.contains(&s.id)).collect();
                let added = state.player.queue.mix_in(sample(fresh, wanted));
                if added > 0 {
                    state.player.queue_changed();
                }
                added
            };
            app.queue_shown_changed();
            if added == 0 {
                app.say("Nothing new to mix in. Every song is already in the queue.");
            } else {
                app.say(&format!("Mixed {} into the queue", count(added as i64, "song", "songs")));
            }
        },
    );
}

fn clear_queue(app: &Rc<App>) {
    if app.state.borrow().player.queue.is_empty() {
        app.say("The queue is already empty.");
        return;
    }
    if !confirm(app, "Clear the whole queue?") {
        return;
    }
    {
        let mut state = app.state.borrow_mut();
        state.player.stop();
        state.player.queue.clear();
        state.player.queue_changed();
    }
    app.update_now();
    app.queue_shown_changed();
    app.say("Queue cleared");
}

fn save_queue_as_playlist(app: &Rc<App>) {
    let ids = app.state.borrow().player.queue.song_ids();
    if ids.is_empty() {
        app.say("The queue is empty.");
        return;
    }
    let Some(api) = app.api() else { return };
    let Some(name) = dialogs::ask_text(&app.frame, "Save the queue", "Playlist &name", "") else {
        return;
    };
    change(app, "Saving the playlist", "Playlist saved", move || {
        api.create_playlist(None, Some(&name), &ids).map(drop)
    });
}

fn fetch_queue(app: &Rc<App>) {
    let Some(api) = app.api() else { return };
    background(
        app,
        "Fetching the queue",
        move || api.get_play_queue(),
        |app, saved| {
            app.restore_queue(saved, true);
            app.update_now();
        },
    );
}

pub fn seek_to(app: &Rc<App>) {
    if app.state.borrow().player.current_song().is_none() {
        app.say("Nothing to seek in.");
        return;
    }
    let Some(entered) = dialogs::ask_text(&app.frame, "Go to time", "&Time, such as 1:30", "") else {
        return;
    };
    match parse_clock(&entered) {
        Some(seconds) => app.state.borrow_mut().player.seek_to(seconds.saturating_mul(1000)),
        None => app.alert("Enter a time such as 90 or 1:30."),
    }
}

fn lyrics(app: &Rc<App>) {
    // The song that is playing, or the selected one.
    let song = app
        .state
        .borrow()
        .player
        .current_song()
        .cloned()
        .or_else(|| app.selected().and_then(|(_, i)| i.song().cloned()));
    let Some(song) = song else {
        app.say("Nothing playing or selected.");
        return;
    };
    let Some(api) = app.api() else { return };
    let title = song.display_title().to_owned();
    background(
        app,
        "Fetching lyrics",
        move || fetch_lyrics(&api, &song),
        move |app, text| {
            if text.trim().is_empty() {
                app.say("No lyrics for this song.");
            } else {
                dialogs::show_text(&app.frame, &clean(&format!("Lyrics for {title}")), &text);
            }
        },
    );
}

fn fetch_lyrics(api: &Subsonic, song: &Song) -> Result<String> {
    if api.supports("songLyrics") {
        let all = api.get_lyrics_by_song_id(&song.id, true)?;
        let text: Vec<String> = all
            .iter()
            .map(|l| {
                let lines: Vec<String> = l.line.iter().map(|line| clean(&line.value)).collect();
                let heading = if all.len() > 1 {
                    format!("{}\n", join(&[l.lang.clone(), l.kind.clone()]))
                } else {
                    String::new()
                };
                format!("{heading}{}", lines.join("\n"))
            })
            .collect();
        if !text.is_empty() {
            return Ok(text.join("\n\n"));
        }
    }
    Ok(strip_html(&api.get_lyrics(&song.artist, &song.title)?.value))
}

fn bookmark_here(app: &Rc<App>) {
    let current = {
        let state = app.state.borrow();
        state.player.current_song().cloned().map(|s| (s, state.player.position_ms()))
    };
    let Some((song, position)) = current else {
        app.say("Play something to bookmark it.");
        return;
    };
    let Some(api) = app.api() else { return };
    let Some(answers) = form(&app.frame, "Add a bookmark", vec![text("&Comment", "")]) else {
        return;
    };
    let comment = answers.trimmed(0);
    change(app, "Saving the bookmark", "Bookmark saved", move || {
        api.create_bookmark(&song.id, position, (!comment.is_empty()).then_some(comment.as_str()))
    });
}

// Searching.

fn search(app: &Rc<App>) {
    // In a list of Navidrome records, search narrows that list.
    if let View::Records { resource, filter } = app.view() {
        if let Some(answers) = form(&app.frame, "Filter", vec![text("&Name contains", filter)]) {
            app.push(View::Records { resource, filter: answers.trimmed(0) });
        }
        return;
    }
    let mut fields = vec![text("&Search for", "")];
    if app.state.borrow().media_library.is_none() {
        fields.push(check("Search song &titles only, the old way", false));
    }
    let Some(answers) = form(&app.frame, "Search", fields) else {
        return;
    };
    let query = answers.trimmed(0);
    if query.is_empty() {
        return;
    }
    app.push(if answers.checked(1) { View::LegacySearch { query } } else { View::Search { query } });
}

fn filter_years(app: &Rc<App>) {
    if app.api().is_none() {
        return;
    }
    let Some(answers) = form(&app.frame, "Albums by year", vec![text("&From year", "1970"), text("&To year", "1979")])
    else {
        return;
    };
    match (answers.trimmed(0).parse(), answers.trimmed(1).parse()) {
        (Ok(from), Ok(to)) => app.push(View::Albums { kind: "byYear", genre: None, years: Some((from, to)) }),
        _ => app.alert("Enter both years as numbers."),
    }
}

// Marking and organising.

fn star(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let Some(id) = item.annotation_id().map(str::to_owned) else { return };
    let starred = item.starred();
    let song_id = id.clone();
    let mut ids = [Vec::new(), Vec::new(), Vec::new()];
    ids[match item {
        Item::Album(_) => 1,
        Item::Artist(_) => 2,
        _ => 0,
    }]
    .push(id);
    background(
        app,
        "Saving",
        move || {
            let [songs, albums, artists] = &ids;
            if starred { api.unstar(songs, albums, artists) } else { api.star(songs, albums, artists) }
        },
        move |app, ()| {
            let mark = (!starred).then(|| "now".to_owned());
            app.state.borrow_mut().player.change_song(&song_id, |s| s.starred.clone_from(&mark));
            app.change_items(&song_id, |item| match item {
                Item::Artist(a) => a.starred.clone_from(&mark),
                Item::Album(a) => a.starred.clone_from(&mark),
                Item::Directory(s)
                | Item::Song(s)
                | Item::Queued { song: s, .. }
                | Item::Played { song: s, .. }
                | Item::Entry { song: s, .. } => s.starred.clone_from(&mark),
                Item::Bookmark(b) => b.entry.starred.clone_from(&mark),
                _ => {}
            });
            app.say(if starred { "Unstarred" } else { "Starred" });
        },
    );
}

fn rate(app: &Rc<App>, item: &Item, rating: u8) {
    let Some(api) = app.api() else { return };
    let Some(id) = item.annotation_id().map(str::to_owned) else { return };
    background(
        app,
        "Saving the rating",
        {
            let id = id.clone();
            move || api.set_rating(&id, rating)
        },
        move |app, ()| {
            let mark = (rating > 0).then_some(i64::from(rating));
            app.state.borrow_mut().player.change_song(&id, |s| s.user_rating = mark);
            app.change_items(&id, |item| match item {
                Item::Artist(a) => a.user_rating = mark,
                Item::Album(a) => a.user_rating = mark,
                Item::Directory(s)
                | Item::Song(s)
                | Item::Queued { song: s, .. }
                | Item::Played { song: s, .. }
                | Item::Entry { song: s, .. } => s.user_rating = mark,
                Item::Bookmark(b) => b.entry.user_rating = mark,
                _ => {}
            });
            app.say(&if rating == 0 { "Rating removed".into() } else { format!("Rated {rating}") });
        },
    );
}

fn add_to_playlist(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let item = item.clone();
    let library = app.library();
    let worker = Arc::clone(&api);
    background(
        app,
        "Fetching playlists",
        move || Ok((songs_of(&item, &worker, library.as_deref())?, worker.get_playlists(None)?)),
        move |app, (songs, playlists)| {
            let ids: Vec<String> = songs.into_iter().map(|s| s.id).collect();
            if ids.is_empty() {
                app.say("There are no songs there.");
                return;
            }
            let playlists: Vec<_> = playlists.into_iter().filter(|p| !p.readonly).collect();
            let mut names = vec!["New playlist…".to_owned()];
            names.extend(playlists.iter().map(|p| clean(&p.name)));
            let Some(chosen) = dialogs::choose(&app.frame, "Add to playlist", "Playlist", &names, 0) else {
                return;
            };
            match chosen.checked_sub(1).and_then(|i| playlists.get(i)) {
                Some(playlist) => {
                    let id = playlist.id.clone();
                    change(app, "Adding to the playlist", "Added to the playlist", move || {
                        api.update_playlist(&id, None, None, None, &ids, &[])
                    });
                }
                None => {
                    let Some(name) = dialogs::ask_text(&app.frame, "New playlist", "Playlist &name", "") else {
                        return;
                    };
                    change(app, "Creating the playlist", "Playlist created", move || {
                        api.create_playlist(None, Some(&name), &ids).map(drop)
                    });
                }
            }
        },
    );
}

/// Remembers a row's songs, to be pasted into the queue or a playlist.
fn copy_songs(app: &Rc<App>, item: &Item) {
    let Some(source) = app.source() else { return };
    let item = item.clone();
    let library = app.library();
    background(
        app,
        "Fetching songs",
        move || source.songs_of(&item, library.as_deref()),
        |app, songs| {
            if songs.is_empty() {
                app.say("There are no songs there.");
                return;
            }
            let number = songs.len() as i64;
            app.state.borrow_mut().copied = songs;
            app.say(&format!("Copied {}", count(number, "song", "songs")));
        },
    );
}

/// Puts the copied songs after the selected row of the queue or of a playlist.
fn paste_songs(app: &Rc<App>) {
    let songs = app.state.borrow().copied.clone();
    if songs.is_empty() {
        app.say("No songs have been copied.");
        return;
    }
    let pasted = format!("Pasted {}", count(songs.len() as i64, "song", "songs"));
    let selected = app.selected();
    match app.view() {
        View::Queue => {
            {
                let mut state = app.state.borrow_mut();
                match selected {
                    Some((_, Item::Queued { key, .. })) => state.player.queue.insert_after(key, songs),
                    _ => state.player.queue.add(songs),
                }
                state.player.queue_changed();
            }
            app.queue_shown_changed();
            app.say(&pasted);
        }
        View::Playlist { id } => paste_into_playlist(app, id, selected, songs, pasted),
        _ => app.say("Songs can be pasted into the queue or a playlist."),
    }
}

fn paste_into_playlist(app: &Rc<App>, id: String, selected: Option<(String, Item)>, songs: Vec<Song>, pasted: String) {
    if still_editing(app) {
        return;
    }
    let Some(api) = app.api() else { return };
    let native = app.state.borrow().native.clone();
    let mut ids: Vec<String> = app
        .items()
        .into_iter()
        .filter_map(|(_, i)| match i {
            Item::Entry { song, .. } => Some(song.id),
            _ => None,
        })
        .collect();
    let at = match selected {
        Some((key, Item::Entry { position, .. })) => {
            app.select_on_load(&key);
            position + 1
        }
        _ => ids.len(),
    };
    let added: Vec<String> = songs.into_iter().map(|s| s.id).collect();
    let length = ids.len();
    edit_list(app, "Pasting", pasted, move || {
        if at >= length {
            return api.update_playlist(&id, None, None, None, &added, &[]);
        }
        match native {
            // Adding puts songs at the end, so each is then moved up to its place.
            Some(native) => {
                let count = native.add_to_playlist(&id, &added, &[], &[], &[])?;
                for offset in 0..usize::try_from(count).unwrap_or(0) {
                    native.move_in_playlist(&id, length + offset + 1, at + offset + 1)?;
                }
                Ok(())
            }
            None => {
                ids.splice(at..at, added);
                // Creating over an existing playlist replaces its songs.
                api.create_playlist(Some(&id), None, &ids).map(drop)
            }
        }
    });
}

fn send_to_jukebox(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let item = item.clone();
    let library = app.library();
    background(
        app,
        "Adding to the jukebox",
        move || {
            let ids: Vec<String> = songs_of(&item, &api, library.as_deref())?.into_iter().map(|s| s.id).collect();
            if !ids.is_empty() {
                api.jukebox_control("add", None, None, &ids, None)?;
            }
            Ok(ids.len() as i64)
        },
        |app, number| {
            if number == 0 {
                app.say("There are no songs there.");
            } else {
                app.say(&format!("Added {} to the jukebox", count(number, "song", "songs")));
            }
        },
    );
}

fn delete(app: &Rc<App>, item: &Item) {
    if let Item::Queued { key, .. } = item {
        {
            let mut state = app.state.borrow_mut();
            state.player.queue.remove(*key);
            state.player.queue_changed();
        }
        app.queue_shown_changed();
        app.update_now();
        app.say_selected("Removed");
        return;
    }
    if let Item::Played { key, .. } = item {
        app.state.borrow_mut().player.history.remove(*key);
        app.queue_shown_changed();
        app.say_selected("Removed");
        return;
    }
    let Some(api) = app.api() else { return };
    match item.clone() {
        Item::Entry { .. } if still_editing(app) => {}
        Item::Entry { position, .. } => match app.view() {
            View::Playlist { id } => edit_list(app, "Removing the song", "Removed from the playlist", move || {
                api.update_playlist(&id, None, None, None, &[], &[position])
            }),
            View::Jukebox => edit_list(app, "Removing the song", "Removed from the jukebox", move || {
                api.jukebox_control("remove", Some(position), None, &[], None).map(drop)
            }),
            _ => {}
        },
        Item::Playlist(p) => {
            if confirm(app, &format!("Delete the playlist {}?", p.name)) {
                change(app, "Deleting the playlist", "Playlist deleted", move || api.delete_playlist(&p.id));
            }
        }
        Item::Radio(r) => {
            if confirm(app, &format!("Delete the station {}?", r.name)) {
                change(app, "Deleting the station", "Station deleted", move || {
                    api.delete_internet_radio_station(&r.id)
                });
            }
        }
        Item::Share(s) => {
            if confirm(app, "Delete this share? Its link will stop working.") {
                change(app, "Deleting the share", "Share deleted", move || api.delete_share(&s.id));
            }
        }
        Item::Bookmark(b) => {
            if confirm(app, &format!("Delete the bookmark in {}?", b.entry.display_title())) {
                change(app, "Deleting the bookmark", "Bookmark deleted", move || api.delete_bookmark(&b.entry.id));
            }
        }
        Item::Channel(c) => {
            if confirm(app, &format!("Delete the podcast {} and its episodes from the server?", c.title)) {
                change(app, "Deleting the podcast", "Podcast deleted", move || api.delete_podcast_channel(&c.id));
            }
        }
        Item::Episode(e) => {
            if confirm(app, &format!("Delete the episode {} from the server?", e.title)) {
                change(app, "Deleting the episode", "Episode deleted", move || api.delete_podcast_episode(&e.id));
            }
        }
        Item::User(u) => {
            if confirm(app, &format!("Delete the user {}? This can't be undone.", u.username)) {
                change(app, "Deleting the user", "User deleted", move || api.delete_user(&u.username));
            }
        }
        Item::Record { resource, value } => {
            let Some(native) = native(app) else { return };
            let id = record_id(&value);
            let name = ["userName", "name", "title", "path"]
                .iter()
                .map(|f| field(&value, f))
                .find(|v| !v.is_empty())
                .unwrap_or("this record");
            let question = if resource == "missing" {
                format!("Forget the missing file {name}? Its play counts and ratings go too.")
            } else {
                format!("Delete {name}? This can't be undone.")
            };
            if confirm(app, &question) {
                change(app, "Deleting", "Deleted", move || {
                    if resource == "missing" { native.delete_missing(&[id]) } else { native.delete(resource, &id) }
                });
            }
        }
        _ => {}
    }
}

fn move_row(app: &Rc<App>, item: &Item, down: bool) {
    let by = if down { 1 } else { -1 };
    match item {
        Item::Queued { key, .. } => {
            let moved = {
                let mut state = app.state.borrow_mut();
                let moved = state.player.queue.move_waiting(*key, by);
                if moved {
                    state.player.queue_changed();
                }
                let queue = &state.player.queue;
                moved.then(|| queue.up_next().position(|e| e.key == *key)).flatten()
            };
            app.queue_shown_changed();
            let current = app.state.borrow().player.queue.current().map(|e| e.key);
            match moved {
                Some(place) => {
                    let title = item.song().map_or("", |s| s.display_title());
                    app.say(&format!("{title}, {place} after the playing song"));
                }
                None if current == Some(*key) => app.say("The playing song can't be moved"),
                None => app.say(if down { "Already last" } else { "Already first" }),
            }
        }
        Item::Entry { .. } if still_editing(app) => {}
        Item::Entry { position, .. } => {
            let View::Playlist { id } = app.view() else { return };
            let ids: Vec<String> = app
                .items()
                .into_iter()
                .filter_map(|(_, i)| match i {
                    Item::Entry { song, .. } => Some(song.id),
                    _ => None,
                })
                .collect();
            let from = *position;
            let Some(to) = from.checked_add_signed(by).filter(|to| *to < ids.len()) else {
                app.say(if down { "Already last" } else { "Already first" });
                return;
            };
            let Some(api) = app.api() else { return };
            let native = app.state.borrow().native.clone();
            app.state.borrow_mut().editing_list = true;
            app.status("Moving");
            let app = Rc::clone(app);
            tasks::spawn(
                move || match native {
                    Some(native) => native.move_in_playlist(&id, from + 1, to + 1),
                    None => {
                        let mut ids = ids;
                        ids.swap(from, to);
                        // Creating over an existing playlist replaces its songs.
                        api.create_playlist(Some(&id), None, &ids).map(drop)
                    }
                },
                move |result: Result<()>| {
                    app.state.borrow_mut().editing_list = false;
                    if let Err(error) = result {
                        app.alert(&format!("Moving failed. {error}"));
                        return;
                    }
                    // The selection follows the song once the list is back.
                    app.select_on_load(&format!("entry:{to}"));
                    app.load(false);
                    app.say(&format!("Position {}", to + 1));
                },
            );
        }
        _ => {}
    }
}

fn go_to_artist(app: &Rc<App>, item: &Item) {
    let (id, name) = match item {
        Item::Album(a) => (a.artist_id.clone(), a.performer().to_owned()),
        _ => item.song().map(|s| (s.artist_id.clone(), s.performer().to_owned())).unwrap_or_default(),
    };
    if id.is_empty() {
        app.say("The server doesn't say which artist this is.");
    } else {
        app.push(View::Artist { id, name });
    }
}

// Sharing, downloading and details.

pub fn download_folder(app: &App) -> Option<PathBuf> {
    let chosen = app.state.borrow().settings.download_folder.clone();
    if !chosen.is_empty() {
        return Some(PathBuf::from(chosen));
    }
    std::env::home_dir().map(|home| home.join("Downloads").join("Shanty"))
}

fn cancel_downloads(app: &Rc<App>) {
    let flag = {
        let mut state = app.state.borrow_mut();
        std::mem::take(&mut state.cancel_downloads)
    };
    flag.store(true, Ordering::SeqCst);
    app.say("Downloads cancelled");
}

fn download(app: &Rc<App>, item: &Item) {
    let Some(source) = app.source() else { return };
    let Some(folder) = download_folder(app) else {
        app.alert("Choose a download folder in Settings.");
        return;
    };
    // An episode the server doesn't have yet is fetched by the server first.
    if let Item::Episode(e) = item
        && !e.is_downloaded()
    {
        let Some(api) = app.api() else { return };
        let id = e.id.clone();
        change(app, "Asking the server to fetch the episode", "The server is fetching the episode", move || {
            api.download_podcast_episode(&id)
        });
        return;
    }
    let cancel = Arc::clone(&app.state.borrow().cancel_downloads);
    let item = item.clone();
    let library = app.library();
    app.say("Downloading");
    let app = Rc::clone(app);
    tasks::spawn(
        move || -> std::result::Result<(usize, PathBuf), String> {
            let songs = source.songs_of(&item, library.as_deref()).map_err(|e| e.to_string())?;
            for song in &songs {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".into());
                }
                let response = source.download(song).map_err(|e| e.to_string())?;
                let name = response
                    .file_name
                    .clone()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| format!("{} - {}.{}", song.performer(), song.display_title(), song.suffix));
                files::save_download(&folder, &files::safe_media_name(&name), response.reader, &cancel, |_| {})
                    .map_err(|e| e.to_string())?;
            }
            Ok((songs.len(), folder))
        },
        move |result| match result {
            Ok((number, folder)) => {
                app.say(&format!("Downloaded {} to {}", count(number as i64, "file", "files"), folder.display()))
            }
            Err(error) => app.say(&format!("Download stopped. {error}")),
        },
    );
}

/// When a share should stop working, from a number of days. `None` if nothing was entered.
pub fn expiry(days: &str) -> std::result::Result<Option<i64>, &'static str> {
    let days = days.trim();
    if days.is_empty() {
        return Ok(None);
    }
    let from_now = || {
        let days: i64 = days.parse().ok().filter(|d| *d > 0)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(now.as_millis()).ok()?.checked_add(days.checked_mul(86_400_000)?)
    };
    from_now().map(Some).ok_or("Enter how many days until it expires as a whole number, such as 7, or leave it empty.")
}

fn share(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let id = match item {
        Item::Album(a) => a.id.clone(),
        Item::Playlist(p) => p.id.clone(),
        _ => item.song().map(|s| s.id.clone()).unwrap_or_default(),
    };
    let Some(answers) = form(
        &app.frame,
        "Share: anyone with the link can listen",
        vec![text("&Description", ""), text("&Expires after this many days (empty for the server's usual)", "")],
    ) else {
        return;
    };
    let description = answers.trimmed(0);
    let expires = match expiry(&answers.text(1)) {
        Ok(expires) => expires,
        Err(why) => return app.alert(why),
    };
    background(
        app,
        "Creating the share",
        move || api.create_share(&[id], (!description.is_empty()).then_some(description.as_str()), expires),
        |app, shares| match shares.first() {
            Some(share) => copy(app, &clean(&share.url), "Share created and its link copied"),
            None => app.alert("The server didn't return a link."),
        },
    );
}

fn properties(app: &Rc<App>, item: &Item) {
    let text = details(&item.to_value());
    dialogs::show_text(&app.frame, "Properties", &text);
}

fn about_item(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let item = item.clone();
    background(
        app,
        "Fetching information",
        move || match &item {
            Item::Artist(a) => api.get_artist_info2(&a.id, Some(10), false),
            Item::Album(a) => api.get_album_info2(&a.id),
            _ => {
                let artist = item.song().map(|s| s.artist_id.clone()).unwrap_or_default();
                api.get_artist_info2(&artist, Some(10), false)
            }
        },
        |app, info| {
            let similar: Vec<String> = info.similar_artist.iter().map(|a| a.name.clone()).collect();
            let parts = [
                strip_html(&info.biography),
                strip_html(&info.notes),
                if similar.is_empty() { String::new() } else { format!("Similar artists: {}", join(&similar)) },
                safe_web_link(&info.last_fm_url).map(|l| format!("Last.fm: {l}")).unwrap_or_default(),
            ];
            let text: Vec<_> = parts.into_iter().filter(|p| !p.is_empty()).collect();
            if text.is_empty() {
                app.say("The server has no information about this.");
            } else {
                dialogs::show_text(&app.frame, "Information", &text.join("\n\n"));
            }
        },
    );
}

fn in_playlists(app: &Rc<App>, item: &Item) {
    let (Some(native), Some(song)) = (native(app), item.song()) else { return };
    let id = song.id.clone();
    background(
        app,
        "Looking through playlists",
        move || native.song_playlists(&id),
        |app, found| {
            let names: Vec<String> = found.iter().map(|v| clean(field(v, "name"))).collect();
            if names.is_empty() {
                app.say("No playlist has this song.");
            } else {
                dialogs::show_text(&app.frame, "Playlists with this song", &names.join("\n"));
            }
        },
    );
}

fn file_tags(app: &Rc<App>, item: &Item) {
    let (Some(native), Some(song)) = (native(app), item.song()) else { return };
    let id = song.id.clone();
    background(
        app,
        "Reading the file's tags",
        move || native.inspect(&id),
        |app, value| {
            dialogs::show_text(&app.frame, "File tags", &details(&value));
        },
    );
}

fn transcode_info(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let Some(song) = item.song() else { return };
    let id = song.id.clone();
    let limit = u64::from(app.state.borrow().settings.max_bit_rate) * 1000;
    let client: Value = json!({
        "name": shanty_api::CLIENT_NAME,
        "platform": std::env::consts::OS,
        "maxAudioBitrate": limit,
        "maxTranscodingAudioBitrate": limit,
        "directPlayProfiles": [{
            "containers": ["mp3", "flac", "ogg", "mp4", "m4a", "aac", "wav", "aiff", "mka"],
            "audioCodecs": ["mp3", "flac", "vorbis", "aac", "alac", "pcm"],
            "protocols": ["http"],
            "maxAudioChannels": 2
        }],
        "transcodingProfiles": [{ "container": "mp3", "audioCodec": "mp3", "protocol": "http", "maxAudioChannels": 2 }],
        "codecProfiles": []
    });
    background(
        app,
        "Asking the server",
        move || api.get_transcode_decision(&id, "song", &client),
        |app, decision| {
            let value = serde_json::to_value(&decision).unwrap_or(Value::Null);
            dialogs::show_text(&app.frame, "How this would be streamed", &details(&value));
        },
    );
}

/// Navidrome's short name for the kind of thing a row is, and its id.
fn kind_and_id(item: &Item) -> Option<(&'static str, &'static str, String)> {
    Some(match item {
        Item::Artist(a) => ("ar", "artist", a.id.clone()),
        Item::Album(a) => ("al", "album", a.id.clone()),
        Item::Playlist(p) => ("pl", "playlist", p.id.clone()),
        Item::Radio(r) => ("ra", "radio", r.id.clone()),
        _ => ("mf", "song", item.song()?.id.clone()),
    })
}

fn refresh_metadata(app: &Rc<App>, item: &Item) {
    let (Some(native), Some((kind, _, id))) = (native(app), kind_and_id(item)) else { return };
    change(app, "Asking the server", "The server is fetching it again", move || native.refresh_metadata(kind, &id));
}

fn save_cover(app: &Rc<App>, item: &Item) {
    let Some(api) = app.api() else { return };
    let Some(folder) = download_folder(app) else { return };
    let id = cover_id(item).to_owned();
    let name = match item {
        Item::Album(a) => a.display_name().to_owned(),
        Item::Artist(a) => a.name.clone(),
        Item::Playlist(p) => p.name.clone(),
        Item::Radio(r) => r.name.clone(),
        Item::Channel(c) => c.title.clone(),
        _ => item.song().map(|s| s.display_title().to_owned()).unwrap_or_default(),
    };
    background(
        app,
        "Saving the cover",
        move || {
            let response = api.get_cover_art(&id, None)?;
            let extension = match response.content_type.as_str() {
                t if t.contains("png") => "png",
                t if t.contains("webp") => "webp",
                t if t.contains("gif") => "gif",
                _ => "jpg",
            };
            let name = files::safe_file_name(&format!("{name}.{extension}"));
            files::save_download(&folder, &name, response.reader, &Default::default(), |_| {})
                .map_err(|e| Error::Io(e.to_string()))
        },
        |app, path| app.say(&format!("Saved to {}", path.display())),
    );
}

/// Asks for a file to open.
pub fn pick_file(app: &App, title: &str, wildcard: &str) -> Option<PathBuf> {
    let dialog = FileDialog::builder(&app.frame)
        .with_message(title)
        .with_wildcard(wildcard)
        .with_style(FileDialogStyle::Open | FileDialogStyle::FileMustExist)
        .build();
    let path = (dialog.show_modal() == ID_OK).then(|| dialog.get_path()).flatten();
    dialog.destroy();
    path.map(PathBuf::from)
}

/// Reads a file the user chose, refusing anything implausibly large.
pub fn read_small_file(path: &std::path::Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 10 * 1024 * 1024;
    let length = std::fs::metadata(path).map_err(|e| Error::Io(e.to_string()))?.len();
    if length > LIMIT {
        return Err(Error::TooLarge);
    }
    std::fs::read(path).map_err(|e| Error::Io(e.to_string()))
}

fn upload_image(app: &Rc<App>, item: &Item) {
    let (Some(native), Some((_, resource, id))) = (native(app), kind_and_id(item)) else { return };
    let Some(path) = pick_file(app, "Choose a picture", "Pictures|*.jpg;*.jpeg;*.png;*.webp;*.gif") else {
        return;
    };
    change(app, "Uploading the picture", "Picture uploaded", move || {
        let data = read_small_file(&path)?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        native.upload_image(resource, &id, &name, &data)
    });
}

fn remove_image(app: &Rc<App>, item: &Item) {
    let (Some(native), Some((_, resource, id))) = (native(app), kind_and_id(item)) else { return };
    if confirm(app, "Remove the uploaded picture?") {
        change(app, "Removing the picture", "Picture removed", move || native.delete_image(resource, &id));
    }
}

fn export_playlist(app: &Rc<App>, item: &Item) {
    let (Some(native), Item::Playlist(playlist)) = (native(app), item) else { return };
    let Some(folder) = download_folder(app) else { return };
    let (id, name) = (playlist.id.clone(), playlist.name.clone());
    background(
        app,
        "Exporting",
        move || {
            let data = native.export_m3u(&id)?;
            let name = files::safe_file_name(&format!("{name}.m3u"));
            files::save_download(&folder, &name, data.as_slice(), &Default::default(), |_| {})
                .map_err(|e| Error::Io(e.to_string()))
        },
        |app, path| app.say(&format!("Saved to {}", path.display())),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_only_expires_as_asked() {
        assert_eq!(expiry(" "), Ok(None));
        assert!(matches!(expiry(" 7 "), Ok(Some(at)) if at > 0));
        for wrong in ["seven", "0", "-1", "1.5", "9223372036854775807"] {
            assert!(expiry(wrong).is_err(), "{wrong}");
        }
    }
}
