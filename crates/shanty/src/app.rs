//! The one window: a list of sections, a list of whatever is open, and what is playing.
//!
//! Everything lives on the UI thread. The state is never borrowed across a dialog, because a
//! dialog runs its own event loop and the timer keeps ticking underneath it.

use std::{
    cell::RefCell,
    collections::HashSet,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use key_chord::KeyChord;
#[cfg(not(target_os = "macos"))]
use quiet_list::QuietList;
use quiet_list::Select;
use shanty_api::{
    Auth, Error, ServerUrl, Subsonic, Zeroizing,
    events::read_events,
    models::{Named, Song},
    native::Native,
    subsonic::MAX_IDS,
};
use shanty_core::{
    audio::State as Audio,
    config::{AuthKind, Server, ServerKind, Settings, Unread},
    queue::Repeat,
    secrets,
};
use wx_utils::{global_hotkeys::GlobalHotkeys, menu_label, post_to_ui, window_geometry};
use wxdragon::prelude::*;

use crate::{
    actions::{Action, Menu as MenuName, menu_may_claim},
    commands, dialogs,
    folders::{self, Library},
    items::Item,
    media::Media,
    playback::{Notice, Player, Playing},
    source::Source,
    tasks,
    text::{clean, clock, count, join},
    views::{Loaded, PAGE, View, media_sections, sections},
};

/// What the main modifier key is called, for spoken hints.
pub const COMMAND: &str = if cfg!(target_os = "macos") { "Command" } else { "Control" };

/// The list of whatever is open.
#[cfg(not(target_os = "macos"))]
type MainList = QuietList<String>;
#[cfg(target_os = "macos")]
type MainList = crate::mac_list::MacList;

const TICK_MS: i32 = 250;

const NOT_CONNECTED: &str = "Not connected to a server. Choose one in File, Servers.";

/// Whether a key press goes back: Backspace, or on a Mac Command+Left Bracket as Finder and
/// browsers there have it.
fn is_back_key(code: i32, control: bool, alt: bool, shift: bool) -> bool {
    !alt && !shift && ((code == WXK_BACK && !control) || (cfg!(target_os = "macos") && control && code == '[' as i32))
}
/// The queue is saved to the server no more often than this.
const SAVE_EVERY: Duration = Duration::from_secs(15);

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Runs `f` with the window, if there is one.
pub fn with_app(f: impl FnOnce(&Rc<App>)) {
    // Cloned out so that nothing stays borrowed while `f` runs.
    let app = APP.with_borrow(Clone::clone);
    if let Some(app) = app {
        f(&app);
    }
}

/// A view that has been opened, and where the user was in it.
struct Page {
    view: View,
    /// The selected row's key, and its place in case that row goes.
    selected: Option<(String, usize)>,
}

pub struct State {
    pub settings: Settings,
    /// Set while the settings file is one that couldn't be read, which mustn't be replaced.
    pub unread: Option<Unread>,
    pub dir: PathBuf,
    pub api: Option<Arc<Subsonic>>,
    /// The media server in use, in place of `api`.
    pub media_library: Option<Arc<Library>>,
    pub native: Option<Arc<Native>>,
    pub admin: bool,
    pub player: Player,
    pub username: String,
    /// The server's libraries (music folders), as this user sees them.
    pub libraries: Vec<Named>,
    sections: Vec<(&'static str, View)>,
    /// One stack of opened views per section.
    stacks: Vec<Vec<Page>>,
    section: usize,
    /// What the list shows, with each row's key.
    items: Vec<(String, Item)>,
    /// How far the current view has been fetched.
    offset: u32,
    /// Whether another page is on its way, so it isn't asked for twice.
    loading_more: bool,
    /// Whether a playlist or jukebox edit is still being saved. The rows' places are out of date
    /// until it is.
    pub editing_list: bool,
    /// The songs last copied, to paste into the queue or a playlist.
    pub copied: Vec<Song>,
    /// Counts view loads, so a slow answer for an old view is dropped.
    generation: u64,
    last_save: Instant,
    /// Where a sonic path starts.
    pub path_start: Option<String>,
    pub cancel_downloads: Arc<AtomicBool>,
    pub media: Option<Media>,
    pub hotkeys: Option<GlobalHotkeys>,
    /// Stopped before the window goes, since a tick for a destroyed window crashes.
    timer: Option<Timer<Frame>>,
}

impl State {
    /// Where music comes from, once connected.
    pub fn source(&self) -> Option<Source> {
        let api = self.api.clone().map(Source::Subsonic);
        api.or_else(|| self.media_library.clone().map(Source::Media))
    }
}

pub struct App {
    pub frame: Frame,
    sections: ListBox,
    heading: StaticText,
    list: MainList,
    now: ListBox,
    live: StaticText,
    previous: Button,
    play: Button,
    next: Button,
    volume: Slider,
    pub state: RefCell<State>,
    /// Counts connections, so work for an old one stops.
    connection: Arc<AtomicU64>,
}

/// The menus. The library switcher is only there when there's more than one library.
fn menu_bar(settings: &Settings, libraries: bool) -> MenuBar {
    let mut bar = MenuBar::builder();
    for name in MenuName::ALL {
        let menu = Menu::builder().build();
        for &action in Action::ALL.iter().filter(|a| a.menu() == name && (libraries || **a != Action::ChooseLibrary)) {
            let shortcut = action
                .chord(&settings.shortcuts)
                .filter(menu_may_claim)
                .map(|c| c.to_shortcut_string())
                .unwrap_or_default();
            let id = match action {
                Action::Exit => ID_EXIT,
                Action::About => ID_ABOUT,
                _ => action.id(),
            };
            menu.append(id, &menu_label(action.label(), &shortcut), "", ItemKind::Normal);
        }
        bar = bar.append(menu, name.title());
    }
    bar.build()
}

fn action_for_id(id: i32) -> Option<Action> {
    match id {
        ID_EXIT => Some(Action::Exit),
        ID_ABOUT => Some(Action::About),
        _ => Action::from_id(id),
    }
}

/// Rows with keys that are unique even when something is listed twice.
fn rows(items: Vec<Item>) -> Vec<(String, Item)> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .enumerate()
        .map(|(row, item)| {
            let mut key = item.key(row);
            if !seen.insert(key.clone()) {
                key = format!("{key}#{row}");
                seen.insert(key.clone());
            }
            (key, item)
        })
        .collect()
}

/// Puts a row that goes up a level above a folder's own rows, so that a folder with one thing in it
/// has somewhere to arrow to. A folder still opens on the first thing in it.
fn add_way_up(items: &mut Vec<Item>, select: Select<String>) -> Select<String> {
    items.insert(0, Item::Up);
    match select {
        // The same keys `show_items` will make.
        Select::Start => rows(items.clone()).get(1).map_or(Select::Start, |(key, _)| Select::Key(key.clone())),
        other => other,
    }
}

/// The key of the row to land on: the one with `key`, or whatever is now at `row` if it has gone.
fn landing<'a>(rows: &'a [(String, Item)], key: &str, row: usize) -> Option<&'a str> {
    let at = rows.iter().position(|(k, _)| k == key).unwrap_or_else(|| row.min(rows.len().saturating_sub(1)));
    rows.get(at).map(|(k, _)| k.as_str())
}

/// A queue to save: where to, the songs, which is current and how far into it.
type Snapshot = (Arc<Subsonic>, Option<Arc<Native>>, Vec<String>, Option<usize>, u64);

/// Saves the queue. One too long for a Subsonic request goes to Navidrome's own API, which takes it
/// in the body.
fn save_queue((api, native, ids, current, position): Snapshot) -> Result<(), Error> {
    match native {
        Some(native) if ids.len() > MAX_IDS => native.save_queue(&ids, current.unwrap_or(0), position),
        _ => api.save_play_queue(&ids, current, position),
    }
}

/// Saves the queue, giving the server a moment but never waiting for long.
pub fn save_queue_briefly(snapshot: Snapshot) {
    let (done, wait) = mpsc::channel();
    let started = thread::Builder::new().name("save".into()).spawn(move || {
        if let Err(error) = save_queue(snapshot) {
            tracing::warn!(%error, "couldn't save the queue");
        }
        let _ = done.send(());
    });
    if started.is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(3));
    }
}

struct Connected {
    api: Subsonic,
    native: Option<Native>,
    admin: bool,
    kind: String,
    libraries: Vec<Named>,
}

/// How long the first connection after Shanty starts keeps trying. Just after launch, waking or
/// signing in, the network or macOS's local network permission may not be ready yet, and the
/// server then looks unreachable for a few seconds.
const STARTUP_PATIENCE: Duration = Duration::from_secs(20);
const RETRY_GAP: Duration = Duration::from_secs(2);
/// How long to look for a media server that isn't where it was.
const MEDIA_SEARCH: Duration = Duration::from_secs(5);

/// Asks the server what it is. With `patient`, a network failure is tried again for a while.
fn reach(api: &Subsonic, patient: bool) -> Result<String, Error> {
    let deadline = Instant::now() + STARTUP_PATIENCE;
    loop {
        match api.connect() {
            Err(Error::Network(why)) if patient && Instant::now() + RETRY_GAP < deadline => {
                tracing::warn!(%why, "couldn't reach the server, trying again");
                thread::sleep(RETRY_GAP);
            }
            result => return result,
        }
    }
}

fn sign_in(server: &Server, patient: bool) -> Result<Connected, String> {
    let secret = secrets::load(&server.id)?.ok_or("No password is saved for this server. Edit it in File, Servers.")?;
    let url = ServerUrl::parse(&server.url, server.allow_insecure).map_err(|e| e.to_string())?;
    let username = server.username.clone();
    let auth = match server.auth {
        AuthKind::Token => Auth::Token { username: username.clone(), password: Zeroizing::new(secret.to_string()) },
        AuthKind::LegacyPassword => {
            Auth::Password { username: username.clone(), password: Zeroizing::new(secret.to_string()) }
        }
        AuthKind::ApiKey => Auth::ApiKey(Zeroizing::new(secret.to_string())),
    };
    let api = Subsonic::new(url.clone(), auth).map_err(|e| e.to_string())?;
    let kind = reach(&api, patient).map_err(|error| {
        tracing::warn!(%error, "couldn't connect to the server");
        error.to_string()
    })?;
    // Navidrome's own API needs the password; an API key only opens the Subsonic one.
    let is_navidrome = kind.to_ascii_lowercase().starts_with("navidrome");
    let native = if is_navidrome && server.auth != AuthKind::ApiKey {
        Native::login(url, &username, &secret)
            .inspect_err(|error| tracing::warn!(%error, "couldn't sign in to the Navidrome API"))
            .ok()
    } else {
        None
    };
    let admin = match &native {
        Some(native) => native.session().is_admin,
        None => !username.is_empty() && api.get_user(&username).is_ok_and(|u| u.admin_role),
    };
    // A server without libraries, or one that won't say, is browsed whole.
    let libraries = api
        .get_music_folders()
        .inspect_err(|error| tracing::warn!(%error, "couldn't fetch the libraries"))
        .unwrap_or_default();
    Ok(Connected { api, native, admin, kind, libraries })
}

impl App {
    pub fn open(settings: Settings, unread: Option<Unread>, dir: PathBuf) -> Rc<Self> {
        let frame = Frame::builder().with_title("Shanty").build();
        window_geometry::apply_defaults(&frame, Size::new(900, 600), Size::new(480, 320));
        frame.set_menu_bar(menu_bar(&settings, false));
        frame.create_status_bar(2, 0, -1, "status");
        let panel = Panel::builder(&frame).build();

        let sections_label = StaticText::builder(&panel).with_label("Sections").build();
        let section_list = ListBox::builder(&panel).with_size(panel.from_dip(Size::new(170, -1))).build();
        section_list.set_name("Sections");
        let heading = StaticText::builder(&panel).with_label("Queue").build();
        let list = MainList::new(&panel, "Queue");
        let now_label = StaticText::builder(&panel).with_label("Now playing").build();
        let now = ListBox::builder(&panel).with_size(panel.from_dip(Size::new(-1, 84))).build();
        now.set_name("Now playing");
        now.append("Nothing playing");
        dialogs::home_and_end(now);
        let previous = Button::builder(&panel).with_label("Previous song").build();
        let play = Button::builder(&panel).with_label("Play").build();
        let next = Button::builder(&panel).with_label("Next song").build();
        let volume_label = StaticText::builder(&panel).with_label("Volume").build();
        let volume = Slider::builder(&panel)
            .with_value(i32::from(settings.volume))
            .with_size(panel.from_dip(Size::new(180, -1)))
            .with_natural_keys(true)
            .build();
        volume.set_name("Volume");
        let live = StaticText::builder(&panel).with_label("").build();
        live_region::set_live_region(&live);

        let gap = panel.from_dip_int(6);
        let left = BoxSizer::builder(Orientation::Vertical).build();
        left.add(&sections_label, 0, SizerFlag::Bottom, gap);
        left.add(&section_list, 1, SizerFlag::Expand, 0);
        let right = BoxSizer::builder(Orientation::Vertical).build();
        right.add(&heading, 0, SizerFlag::Expand | SizerFlag::Bottom, gap);
        right.add(&list, 1, SizerFlag::Expand, 0);
        let top = BoxSizer::builder(Orientation::Horizontal).build();
        top.add_sizer(&left, 0, SizerFlag::Expand | SizerFlag::Right, gap);
        top.add_sizer(&right, 1, SizerFlag::Expand, 0);
        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        for button in [&previous, &play, &next] {
            buttons.add(button, 0, SizerFlag::Right, gap);
        }
        buttons.add(&volume_label, 0, SizerFlag::AlignCenterVertical | SizerFlag::Right, gap);
        buttons.add(&volume, 0, SizerFlag::Right, gap);
        buttons.add(&live, 1, SizerFlag::Expand, 0);
        let all = BoxSizer::builder(Orientation::Vertical).build();
        all.add_sizer(&top, 1, SizerFlag::Expand | SizerFlag::All, gap);
        all.add(&now_label, 0, SizerFlag::Left | SizerFlag::Right, gap);
        all.add(&now, 0, SizerFlag::Expand | SizerFlag::All, gap);
        all.add_sizer(&buttons, 0, SizerFlag::Expand | SizerFlag::All, gap);
        panel.set_sizer(all, true);

        let mut player = Player::new(&settings);
        player.load_loudness(&dir);
        let saved = settings.window;
        let maximized = settings.maximized;
        let app = Rc::new(Self {
            frame,
            sections: section_list,
            heading,
            list,
            now,
            live,
            previous,
            play,
            next,
            volume,
            state: RefCell::new(State {
                settings,
                unread,
                dir,
                api: None,
                media_library: None,
                native: None,
                admin: false,
                player,
                username: String::new(),
                libraries: Vec::new(),
                sections: Vec::new(),
                stacks: Vec::new(),
                section: 0,
                items: Vec::new(),
                offset: 0,
                loading_more: false,
                editing_list: false,
                copied: Vec::new(),
                generation: 0,
                last_save: Instant::now(),
                path_start: None,
                cancel_downloads: Arc::new(AtomicBool::new(false)),
                media: None,
                hotkeys: None,
                timer: None,
            }),
            connection: Arc::new(AtomicU64::new(0)),
        });
        APP.with_borrow_mut(|slot| *slot = Some(Rc::clone(&app)));

        app.bind();
        app.reset_sections();
        window_geometry::restore(
            &app.frame,
            window_geometry::WindowGeometry { rect: saved.map(|[x, y, w, h]| Rect::new(x, y, w, h)), maximized },
        );
        app.frame.show(true);
        app.sections.set_focus();
        app
    }

    fn bind(self: &Rc<Self>) {
        self.frame.on_menu_selected(|event| {
            if let Some(action) = action_for_id(event.get_id()) {
                with_app(|app| app.run(action));
            }
        });
        self.frame.on_close(|event| {
            with_app(|app| app.closing());
            event.skip(true);
        });
        self.sections.on_selection_changed(|_| {
            with_app(|app| {
                if let Some(index) = app.sections.get_selection() {
                    app.show_section(index as usize);
                }
            });
        });
        self.sections.bind_internal(EventType::KEY_DOWN, |event| {
            let data = WindowEventData::new(event);
            let WindowEventData::Keyboard(key) = &data else {
                return;
            };
            let code = key.get_key_code().unwrap_or(0);
            let plain = !key.control_down() && !key.alt_down() && !key.shift_down();
            let mut handled = false;
            if plain {
                with_app(|app| {
                    if let Some(row) = dialogs::move_to_end(&app.sections, code) {
                        app.show_section(row as usize);
                    }
                });
            }
            if plain && (code == WXK_RETURN || code == WXK_NUMPAD_ENTER) {
                with_app(|app| app.open_section());
                handled = true;
            } else if is_back_key(code, key.control_down(), key.alt_down(), key.shift_down()) {
                with_app(|app| app.back());
                handled = true;
            } else if plain && code == WXK_SPACE {
                with_app(|app| app.run(Action::PlayPause));
                handled = true;
            }
            data.skip(!handled);
        });
        self.list.on_key_down(|data| {
            let WindowEventData::Keyboard(key) = data else {
                return false;
            };
            let code = key.get_key_code().unwrap_or(0);
            let mut handled = false;
            with_app(|app| handled = app.list_key(code, key.control_down(), key.alt_down(), key.shift_down()));
            handled
        });
        self.list.on_space(|| {
            with_app(|app| {
                if app.view() == View::Jukebox {
                    app.run(Action::JukeboxToggle);
                } else {
                    app.run(Action::PlayPause);
                }
            });
        });
        self.list.on_activate(|| with_app(|app| app.run(Action::Open)));
        #[cfg(target_os = "macos")]
        self.list.on_return(|command, option, shift| {
            with_app(|app| {
                app.list_key(WXK_RETURN, command, option, shift);
            });
        });
        self.list.on_context_menu(|| with_app(|app| app.context_menu()));
        self.previous.on_click(|_| with_app(|app| app.run(Action::Previous)));
        self.play.on_click(|_| with_app(|app| app.run(Action::PlayPause)));
        self.next.on_click(|_| with_app(|app| app.run(Action::Next)));
        self.volume.on_slider(|_| {
            with_app(|app| {
                // The screen reader reads the slider, so nothing more is said.
                let value = u8::try_from(app.volume.value().clamp(0, 100)).unwrap_or(0);
                app.set_volume(value);
                app.update_now();
            });
        });
    }

    fn set_volume(&self, volume: u8) {
        let state = &mut *self.state.borrow_mut();
        state.player.set_volume(volume);
        // Another device's volume isn't this computer's.
        if state.player.target().is_none() {
            state.settings.volume = state.player.volume;
        }
    }

    /// Starts the timer that follows playback. Closing the window stops it.
    pub fn start_timer(&self) {
        let timer = Timer::new(&self.frame);
        timer.on_tick(|_| with_app(|app| app.tick()));
        timer.start(TICK_MS, false);
        self.state.borrow_mut().timer = Some(timer);
    }

    /// Speaks a message and leaves it in the status bar.
    pub fn say(&self, message: &str) {
        let message = clean(message);
        self.frame.set_status_text(&message, 0);
        live_region::announce(self.live, &message);
    }

    pub fn status(&self, message: &str) {
        self.frame.set_status_text(&clean(message), 0);
    }

    /// An error the user must see.
    pub fn alert(&self, message: &str) {
        self.status(message);
        crate::dialogs::show_error(&self.frame, clean(message), "Shanty");
    }

    /// The server, or a spoken explanation of why there isn't one.
    pub fn api(&self) -> Option<Arc<Subsonic>> {
        let (api, media) = {
            let state = self.state.borrow();
            (state.api.clone(), state.media_library.is_some())
        };
        if api.is_none() {
            self.say(if media { "Media servers don't offer that." } else { NOT_CONNECTED });
        }
        api
    }

    /// Where music comes from, or a spoken explanation of why there isn't anywhere.
    pub fn source(&self) -> Option<Source> {
        let source = self.state.borrow().source();
        if source.is_none() {
            self.say(NOT_CONNECTED);
        }
        source
    }

    pub fn save_settings(&self) {
        let result = {
            let state = &mut *self.state.borrow_mut();
            let kept = state.unread.as_ref().map_or(Ok(()), |unread| unread.set_aside(&state.dir));
            kept.and_then(|()| {
                state.unread = None;
                state.settings.save(&state.dir)
            })
        };
        if let Err(error) = result {
            tracing::error!(%error, "couldn't save the settings");
            self.alert(&format!("Couldn't save the settings: {error}"));
        }
    }

    /// Says why Shanty has started without the settings that are there, and what becomes of them.
    pub fn explain_unread(&self) {
        let message = match &self.state.borrow().unread {
            Some(unread) => format!(
                "Shanty couldn't read its settings, so your servers and preferences aren't loaded. {}. The settings \
                 file hasn't been changed. Close Shanty and open it again to try once more. If you add a server or \
                 change a setting instead, the old file is kept as {}. To find it, choose Help, Open the settings and \
                 log folder.",
                unread.why.trim_end_matches('.'),
                unread.keep_as
            ),
            None => return,
        };
        self.alert(&message);
    }

    /// Redraws the menus after shortcuts change.
    pub fn rebuild_menus(&self) {
        let bar = {
            let state = self.state.borrow();
            menu_bar(&state.settings, state.libraries.len() > 1)
        };
        self.frame.set_menu_bar(bar);
    }

    // Connecting.

    /// Signs in to the active server.
    pub fn connect(self: &Rc<Self>) {
        let server = self.state.borrow().settings.active().cloned();
        let number = self.connection.fetch_add(1, Ordering::SeqCst) + 1;
        // Taken before the queue is cleared.
        let unsaved = self.unsaved_queue();
        {
            let mut state = self.state.borrow_mut();
            state.player.set_server(None);
            state.api = None;
            if let Some(media) = state.media_library.take() {
                media.close();
            }
            state.native = None;
            state.admin = false;
            state.username.clear();
            state.libraries.clear();
            state.path_start = None;
            // Another server wouldn't know these songs.
            state.copied.clear();
        }
        self.reset_sections();
        let Some(server) = server else {
            if let Some(unsaved) = unsaved {
                tasks::spawn(move || save_queue_briefly(unsaved), |()| {});
            }
            self.say(&format!("No server yet. Press {COMMAND} Shift N to add one."));
            return;
        };
        if server.kind == ServerKind::Media {
            self.connect_media(server, number, unsaved);
            return;
        }
        self.say(&format!("Connecting to {}", server.name));
        let app = Rc::clone(self);
        let username = server.username.clone();
        let name = server.name.clone();
        tasks::spawn(
            move || {
                // First, since the same server may be asked for it next.
                if let Some(unsaved) = unsaved {
                    save_queue_briefly(unsaved);
                }
                // Only the first connection is patient, so a wrong address still fails quickly.
                sign_in(&server, number == 1)
            },
            move |result| {
                if app.connection.load(Ordering::SeqCst) != number {
                    return;
                }
                match result {
                    Ok(connected) => app.connected(connected, username, &name, number),
                    Err(error) => app.alert(&format!("Couldn't connect to {name}. {error}")),
                }
            },
        );
    }

    /// Connects to a media server, wherever it is on the network now.
    fn connect_media(self: &Rc<Self>, server: Server, number: u64, unsaved: Option<Snapshot>) {
        self.say(&format!("Connecting to {}", server.name));
        let file = folders::index_file(&self.state.borrow().dir, &server.id);
        let app = Rc::clone(self);
        let (id, name, url) = (server.id.clone(), server.name.clone(), server.url.clone());
        tasks::spawn(
            move || {
                if let Some(unsaved) = unsaved {
                    save_queue_briefly(unsaved);
                }
                // Looking for it again takes a few seconds, which is patience enough when starting.
                let found = folders::reach(&server.url, &server.device, MEDIA_SEARCH)?;
                let location = found.location.to_string();
                Library::open(found, file).map(|library| (library, location))
            },
            move |result: Result<(Library, String), Error>| {
                if app.connection.load(Ordering::SeqCst) != number {
                    return;
                }
                match result {
                    Ok((library, location)) => {
                        if location != url {
                            app.server_moved(&id, location);
                        }
                        app.media_connected(Arc::new(library), &name, number);
                    }
                    Err(error) => app.alert(&format!("Couldn't connect to {name}. {error}")),
                }
            },
        );
    }

    /// Remembers a media server's new address.
    fn server_moved(&self, id: &str, location: String) {
        if let Some(server) = self.state.borrow_mut().settings.servers.iter_mut().find(|s| s.id == id) {
            server.url = location;
        }
        self.save_settings();
    }

    fn media_connected(self: &Rc<Self>, library: Arc<Library>, name: &str, number: u64) {
        {
            let mut state = self.state.borrow_mut();
            state.player.set_server(Some(Source::Media(Arc::clone(&library))));
            state.media_library = Some(Arc::clone(&library));
        }
        self.rebuild_menus();
        self.reset_sections();
        self.say(&format!("Connected to {name}"));
        // Read quietly, so it is ready before a search or a random album is asked for.
        if library.is_stale() {
            let connection = Arc::clone(&self.connection);
            tasks::spawn(
                move || library.refresh(),
                move |result| match result {
                    Ok(index) => tracing::info!(folders = index.folders(), songs = index.songs(), "read the folders"),
                    Err(error) if connection.load(Ordering::SeqCst) == number => {
                        tracing::warn!(%error, "couldn't read the folders");
                    }
                    Err(_) => {}
                },
            );
        }
    }

    fn connected(self: &Rc<Self>, connected: Connected, username: String, name: &str, number: u64) {
        let api = Arc::new(connected.api);
        let native = connected.native.map(Arc::new);
        let sync = {
            let mut state = self.state.borrow_mut();
            state.player.set_server(Some(Source::Subsonic(Arc::clone(&api))));
            state.api = Some(Arc::clone(&api));
            state.native.clone_from(&native);
            state.admin = connected.admin;
            state.username = username;
            state.libraries = connected.libraries;
            state.settings.sync_queue
        };
        self.rebuild_menus();
        self.reset_sections();
        self.say(&format!("Connected to {name}"));
        tracing::info!(kind = connected.kind, "connected");
        if let Some(native) = native {
            self.watch_events(native, number);
        }
        if sync {
            let app = Rc::clone(self);
            tasks::spawn(
                move || api.get_play_queue(),
                move |result| {
                    if app.connection.load(Ordering::SeqCst) != number {
                        return;
                    }
                    match result {
                        Ok(saved) => app.restore_queue(saved, false),
                        Err(Error::NotSupported) => {}
                        Err(error) => tracing::warn!(%error, "couldn't fetch the saved queue"),
                    }
                },
            );
        }
    }

    /// Takes on a queue saved on the server. `asked` is whether the user wanted it right now.
    pub fn restore_queue(&self, saved: shanty_api::models::PlayQueue, asked: bool) {
        if saved.entry.is_empty() {
            if asked {
                self.say("The server has no saved queue.");
            }
            return;
        }
        // Never replace what the user has queued in the meantime.
        if !asked && !self.state.borrow().player.queue.is_empty() {
            return;
        }
        let current =
            saved.current_index.or_else(|| saved.entry.iter().position(|s| s.id == saved.current)).unwrap_or(0);
        let position = saved.position.and_then(|p| u64::try_from(p).ok()).unwrap_or(0);
        let number = saved.entry.len() as i64;
        let by = if saved.changed_by.is_empty() { String::new() } else { format!("saved by {}", saved.changed_by) };
        self.state.borrow_mut().player.restore(saved.entry, current, position);
        self.queue_shown_changed();
        self.say(&join(&[
            format!("Queue restored with {}", count(number, "song", "songs")),
            by,
            "press Space to carry on".into(),
        ]));
    }

    /// Follows Navidrome's event stream for as long as this connection lasts.
    fn watch_events(&self, native: Arc<Native>, number: u64) {
        let connection = Arc::clone(&self.connection);
        let started = thread::Builder::new().name("events".into()).spawn(move || {
            let mut scanning = false;
            while connection.load(Ordering::SeqCst) == number {
                let result = read_events(&native, |event| {
                    if connection.load(Ordering::SeqCst) != number {
                        return false;
                    }
                    if event.name == "scanStatus" {
                        let now = event.data.get("scanning").and_then(serde_json::Value::as_bool) == Some(true);
                        if scanning && !now {
                            post_to_ui(|| with_app(|app| app.say("Library scan finished.")));
                        }
                        scanning = now;
                    }
                    true
                });
                if let Err(error) = result {
                    tracing::debug!(%error, "event stream ended");
                }
                // Wait before trying again, checking often enough to stop promptly.
                for _ in 0..30 {
                    if connection.load(Ordering::SeqCst) != number {
                        return;
                    }
                    thread::sleep(Duration::from_secs(1));
                }
            }
        });
        if let Err(error) = started {
            tracing::warn!(%error, "couldn't follow server events");
        }
    }

    // Libraries.

    /// The library being browsed, as its id and name, if one is chosen. A choice the server no
    /// longer has, or a server with only one library, browses everything.
    fn chosen_library(&self) -> Option<Named> {
        let state = self.state.borrow();
        let id = &state.settings.active()?.library;
        if id.is_empty() || state.libraries.len() < 2 {
            return None;
        }
        state.libraries.iter().find(|l| &l.id == id).cloned()
    }

    /// The id of the library being browsed, or `None` for all of them.
    pub fn library(&self) -> Option<String> {
        self.chosen_library().map(|l| l.id)
    }

    /// A view's title, saying which library it keeps to.
    fn title_of(&self, view: &View) -> String {
        match self.chosen_library() {
            Some(library) if view.by_library() => format!("{} in {}", view.title(), library.name),
            _ => view.title(),
        }
    }

    /// Asks which library to browse.
    fn choose_library(self: &Rc<Self>) {
        let (libraries, current) = {
            let state = self.state.borrow();
            let current = state.settings.active().map(|s| s.library.clone()).unwrap_or_default();
            (state.libraries.clone(), current)
        };
        if libraries.len() < 2 {
            self.say("This server has only one library.");
            return;
        }
        let mut names = vec!["All libraries".to_owned()];
        names.extend(libraries.iter().map(|l| l.name.clone()));
        let selected = libraries.iter().position(|l| l.id == current).map_or(0, |i| i + 1);
        let Some(chosen) = dialogs::choose(&self.frame, "Choose a library", "&Library to browse", &names, selected)
        else {
            return;
        };
        let id = chosen.checked_sub(1).and_then(|i| libraries.get(i)).map(|l| l.id.clone()).unwrap_or_default();
        {
            let mut state = self.state.borrow_mut();
            let active = state.settings.active().map(|s| s.id.clone());
            if let Some(server) = state.settings.servers.iter_mut().find(|s| Some(&s.id) == active.as_ref()) {
                server.library = id;
            }
            // Whatever was open inside a section may be from another library.
            for stack in &mut state.stacks {
                stack.truncate(1);
                if let Some(page) = stack.first_mut() {
                    page.selected = None;
                }
            }
        }
        self.save_settings();
        self.say(&format!("Browsing {}", names[chosen]));
        self.load(false);
    }

    // Sections and views.

    fn reset_sections(self: &Rc<Self>) {
        let names: Vec<&str> = {
            let mut state = self.state.borrow_mut();
            let list = if state.media_library.is_some() { media_sections() } else { sections(state.admin) };
            state.stacks = list.iter().map(|(_, view)| vec![Page { view: view.clone(), selected: None }]).collect();
            state.section = 0;
            state.sections = list;
            state.sections.iter().map(|(name, _)| *name).collect()
        };
        self.sections.clear();
        for name in names {
            self.sections.append(name);
        }
        self.sections.set_selection(0, true);
        self.load(false);
    }

    fn show_section(self: &Rc<Self>, index: usize) {
        {
            let mut state = self.state.borrow_mut();
            if index == state.section || index >= state.stacks.len() {
                return;
            }
            self.remember_selection(&mut state);
            state.section = index;
        }
        self.load(false);
    }

    /// Shows a section by what it opens, for the Go menu.
    fn go_to(self: &Rc<Self>, view: &View) {
        let index = self.state.borrow().sections.iter().position(|(_, v)| v == view);
        if let Some(index) = index {
            self.sections.set_selection(index as u32, true);
            self.show_section(index);
            self.list.set_focus();
        } else {
            self.say(&format!("This server has no {} section.", view.title()));
        }
    }

    /// Goes into the section picked in the sections list, starting at its top however far in it
    /// had been left.
    fn open_section(self: &Rc<Self>) {
        let left_inside = {
            let mut state = self.state.borrow_mut();
            let section = state.section;
            match state.stacks.get_mut(section) {
                Some(stack) if stack.len() > 1 => {
                    stack.truncate(1);
                    true
                }
                _ => false,
            }
        };
        self.list.set_focus();
        if left_inside {
            self.load(true);
        }
    }

    fn remember_selection(&self, state: &mut State) {
        let selected = self.list.selected().zip(self.list.selected_index());
        if let Some(page) = state.stacks.get_mut(state.section).and_then(|s| s.last_mut()) {
            page.selected = selected.or_else(|| page.selected.take());
        }
    }

    pub fn view(&self) -> View {
        let state = self.state.borrow();
        state.stacks.get(state.section).and_then(|s| s.last()).map_or(View::Queue, |p| p.view.clone())
    }

    /// Opens a view on top of the current one.
    pub fn push(self: &Rc<Self>, view: View) {
        {
            let mut state = self.state.borrow_mut();
            self.remember_selection(&mut state);
            let section = state.section;
            if let Some(stack) = state.stacks.get_mut(section) {
                stack.push(Page { view, selected: None });
            }
        }
        self.list.set_focus();
        self.load(true);
    }

    fn back(self: &Rc<Self>) {
        let popped = {
            let mut state = self.state.borrow_mut();
            let section = state.section;
            match state.stacks.get_mut(section) {
                Some(stack) if stack.len() > 1 => stack.pop().is_some(),
                _ => false,
            }
        };
        if popped {
            self.load(true);
        } else {
            self.sections.set_focus();
        }
    }

    /// Fetches the current view afresh. `speak` says what was opened.
    pub fn load(self: &Rc<Self>, speak: bool) {
        let view = self.view();
        let library = self.library();
        let (generation, source, native) = {
            let mut state = self.state.borrow_mut();
            state.generation += 1;
            state.offset = 0;
            state.loading_more = false;
            (state.generation, state.source(), state.native.clone())
        };
        let title = clean(&self.title_of(&view));
        self.heading.set_label(&title.replace('&', "&&"));
        self.list.set_name(&title);
        if let Some(items) = self.player_items(&view) {
            self.show_items(items, self.saved_selection(), speak);
            return;
        }
        let Some(source) = source else {
            self.show_items(vec![Item::Note("Not connected to a server".into())], Select::Start, false);
            return;
        };
        self.show_items(Vec::new(), Select::Start, false);
        self.status(&format!("Loading {title}"));
        let app = Rc::clone(self);
        tasks::spawn(
            move || source.load(&view, native.as_deref(), library.as_deref(), 0),
            move |result| {
                if app.state.borrow().generation != generation {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        let select = app.saved_selection();
                        app.show_loaded(loaded, select, speak);
                    }
                    Err(error) => {
                        app.show_items(vec![Item::Note(format!("Couldn't load: {error}"))], Select::Start, false);
                        app.say(&format!("Couldn't load {title}. {error}"));
                    }
                }
            },
        );
    }

    /// Fetches the current view again after something in it changed, keeping the user's place.
    pub fn reload(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            self.remember_selection(&mut state);
        }
        self.load(false);
    }

    fn saved_selection(&self) -> Select<String> {
        let state = self.state.borrow();
        state
            .stacks
            .get(state.section)
            .and_then(|s| s.last())
            .and_then(|p| p.selected.clone())
            .map_or(Select::Start, |(key, _)| Select::Key(key))
    }

    /// Whether the list shows a folder that was opened from another list.
    fn inside_folder(&self) -> bool {
        let state = self.state.borrow();
        state.stacks.get(state.section).is_some_and(|stack| {
            stack.len() > 1
                && stack.last().is_some_and(|p| matches!(p.view, View::Directory { .. } | View::Indexes { .. }))
        })
    }

    fn show_loaded(&self, loaded: Loaded, select: Select<String>, speak: bool) {
        let mut items = loaded.items;
        let number = items.len() as i64;
        if loaded.more {
            items.push(Item::More);
        }
        if items.is_empty() {
            items.push(Item::Note("Nothing here".into()));
        }
        let select = if self.inside_folder() { add_way_up(&mut items, select) } else { select };
        self.show_items(items, select, false);
        let title = self.title_of(&self.view());
        let message = format!("{title}, {}", count(number, "item", "items"));
        if speak {
            self.say(&message);
        } else {
            self.status(&message);
        }
    }

    fn show_items(&self, items: Vec<Item>, select: Select<String>, speak: bool) {
        let items = rows(items);
        let labels = self.labels(&items);
        let number = labels.len() as i64;
        let select = match select {
            Select::Key(key) => {
                let state = self.state.borrow();
                let page = state.stacks.get(state.section).and_then(|s| s.last());
                let row = page.and_then(|p| p.selected.as_ref()).map_or(0, |(_, row)| *row);
                landing(&items, &key, row).map_or(Select::Start, |k| Select::Key(k.to_owned()))
            }
            other => other,
        };
        self.state.borrow_mut().items = items;
        self.list.update_labelled(labels, select);
        if speak {
            self.say(&format!("{}, {}", self.title_of(&self.view()), count(number, "item", "items")));
        }
    }

    fn labels(&self, items: &[(String, Item)]) -> Vec<(String, String)> {
        let numbered = matches!(self.view(), View::Album { .. });
        items.iter().map(|(k, i)| (k.clone(), clean(&i.label(numbered)))).collect()
    }

    /// Redraws the rows after one of them was changed, keeping the user where they are.
    pub fn redraw(&self) {
        let items = self.items();
        let labels = self.labels(&items);
        self.list.update_labelled(labels, Select::Keep);
    }

    /// Changes every row shown for what `star` and `setRating` know as `id`.
    pub fn change_items(&self, id: &str, change: impl Fn(&mut Item)) {
        for (_, item) in &mut self.state.borrow_mut().items {
            if item.annotation_id() == Some(id) {
                change(item);
            }
        }
        self.redraw();
    }

    fn load_more(self: &Rc<Self>) {
        let view = self.view();
        let library = self.library();
        let (generation, source, native, offset) = {
            let mut state = self.state.borrow_mut();
            if state.loading_more {
                return;
            }
            state.loading_more = true;
            state.offset += PAGE;
            (state.generation, state.source(), state.native.clone(), state.offset)
        };
        let Some(source) = source else {
            self.state.borrow_mut().loading_more = false;
            return;
        };
        self.say("Loading more");
        let app = Rc::clone(self);
        tasks::spawn(
            move || source.load(&view, native.as_deref(), library.as_deref(), offset),
            move |result| {
                if app.state.borrow().generation != generation {
                    return;
                }
                app.state.borrow_mut().loading_more = false;
                match result {
                    Ok(loaded) => {
                        let mut items: Vec<Item> = app
                            .state
                            .borrow()
                            .items
                            .iter()
                            .map(|(_, i)| i.clone())
                            .filter(|i| !matches!(i, Item::More))
                            .collect();
                        let first_new = items.len();
                        let added = loaded.items.len() as i64;
                        items.extend(loaded.items);
                        if loaded.more {
                            items.push(Item::More);
                        }
                        // The same keys `show_items` will make.
                        let select =
                            rows(items.clone()).get(first_new).map_or(Select::Keep, |(k, _)| Select::Key(k.clone()));
                        app.show_items(items, select, false);
                        app.say(&format!("{} more", added));
                    }
                    Err(error) => {
                        app.state.borrow_mut().offset -= PAGE;
                        app.say(&format!("Couldn't load more. {error}"));
                    }
                }
            },
        );
    }

    fn queue_items(&self) -> Vec<Item> {
        let state = self.state.borrow();
        let queue = &state.player.queue;
        let current = queue.current().map(|e| e.key);
        let limit = match state.settings.queue_shown {
            0 => usize::MAX,
            n => n as usize,
        };
        let mut items: Vec<Item> = queue
            .up_next()
            .take(limit)
            .map(|e| Item::Queued { key: e.key, song: e.song.clone(), current: Some(e.key) == current })
            .collect();
        let more = queue.up_next().count() - items.len();
        if more > 0 {
            items.push(Item::Note(format!("{} after these", count(more as i64, "more song", "more songs"))));
        }
        if items.is_empty() {
            let why = if queue.is_empty() { "The queue is empty" } else { "Nothing more in the queue" };
            vec![Item::Note(format!("{why}. Press Enter on a song or album to play it."))]
        } else {
            items
        }
    }

    fn history_items(&self) -> Vec<Item> {
        let state = self.state.borrow();
        let items: Vec<Item> =
            state.player.history.entries().map(|e| Item::Played { key: e.key, song: e.song.clone() }).collect();
        if items.is_empty() { vec![Item::Note("Nothing has been played yet.".into())] } else { items }
    }

    /// The rows of a view the player fills, rather than the server.
    fn player_items(&self, view: &View) -> Option<Vec<Item>> {
        match view {
            View::Queue => Some(self.queue_items()),
            View::History => Some(self.history_items()),
            _ => None,
        }
    }

    /// Redraws the queue or history if it is what the list shows.
    pub fn queue_shown_changed(&self) {
        if let Some(items) = self.player_items(&self.view()) {
            self.show_items(items, Select::Keep, false);
        }
    }

    /// Says what happened and which row the list is now on.
    pub fn say_selected(&self, what: &str) {
        match self.list.selected_label() {
            Some(row) => self.say(&format!("{what}. {row}")),
            None => self.say(what),
        }
    }

    /// Opens the queue on the song that is playing.
    fn go_to_current(self: &Rc<Self>) {
        let current = self.state.borrow().player.queue.current().map(|e| e.key);
        let Some(key) = current else {
            self.say("There is no song in the queue to go to.");
            return;
        };
        self.go_to(&View::Queue);
        self.queue_shown_changed();
        self.select(&format!("queued:{key}"));
        if let Some(row) = self.list.selected_label() {
            self.say(&row);
        }
    }

    /// The selected row and its key.
    pub fn selected(&self) -> Option<(String, Item)> {
        let key = self.list.selected()?;
        let state = self.state.borrow();
        state.items.iter().find(|(k, _)| *k == key).cloned()
    }

    /// Every row, in order.
    pub fn items(&self) -> Vec<(String, Item)> {
        self.state.borrow().items.clone()
    }

    /// Selects a row by key once the view has been fetched again.
    pub fn select_on_load(&self, key: &str) {
        let row = self.list.selected_index().unwrap_or(0);
        let state = &mut *self.state.borrow_mut();
        if let Some(page) = state.stacks.get_mut(state.section).and_then(|s| s.last_mut()) {
            page.selected = Some((key.to_owned(), row));
        }
    }

    /// Selects a row by key, for after it has been moved.
    pub fn select(&self, key: &str) {
        self.list.select(Some(&key.to_owned()));
    }

    // Keys and menus.

    fn list_key(self: &Rc<Self>, code: i32, control: bool, alt: bool, shift: bool) -> bool {
        // The key marked Delete on a Mac keyboard is Backspace, so Command with it removes.
        if cfg!(target_os = "macos") && code == WXK_BACK && control && !alt && !shift {
            self.run(Action::Delete);
            return true;
        }
        if is_back_key(code, control, alt, shift) {
            self.back();
            return true;
        }
        // Shortcuts a menu can't claim, such as Enter and Delete, work while the list has focus.
        let action = {
            let state = self.state.borrow();
            let code = if code == WXK_NUMPAD_ENTER { WXK_RETURN } else { code };
            Action::ALL.iter().copied().find(|a| {
                a.chord(&state.settings.shortcuts)
                    .filter(|c| !menu_may_claim(c))
                    .is_some_and(|c: KeyChord| c.matches(code, control, alt, shift))
            })
        };
        match action {
            Some(action) => {
                self.run(action);
                true
            }
            None => false,
        }
    }

    fn context_menu(self: &Rc<Self>) {
        let Some((_, item)) = self.selected() else {
            return;
        };
        let view = self.view();
        let actions: Vec<(Action, String)> = {
            let state = self.state.borrow();
            Action::ALL
                .iter()
                .copied()
                .filter(|a| commands::applies(*a, &item, &view, &state))
                .map(|a| {
                    // Shown after the name, not claimed as an accelerator.
                    let shortcut = a.chord(&state.settings.shortcuts).map(|c| c.to_display_string());
                    let label = match shortcut {
                        Some(s) => format!("{}  ({s})", a.label()),
                        None => a.label().to_owned(),
                    };
                    (a, label)
                })
                .collect()
        };
        if actions.is_empty() {
            return;
        }
        let mut menu = Menu::builder().build();
        for (action, label) in actions {
            menu.append(action.id(), &label, "", ItemKind::Normal);
        }
        self.list.popup_menu(&mut menu);
        menu.destroy_menu();
    }

    /// Carries out a command, however it was asked for.
    pub fn run(self: &Rc<Self>, action: Action) {
        use Action as A;
        match action {
            A::Exit => self.frame.close(false),
            A::PlayPause => self.with_player(|player, settings| player.toggle(settings)),
            A::Stop => {
                self.state.borrow_mut().player.stop();
                self.update_now();
                self.queue_shown_changed();
            }
            A::Next | A::Previous => {
                let forwards = action == A::Next;
                let moved = {
                    let state = &mut *self.state.borrow_mut();
                    state.player.skip(forwards, &state.settings)
                };
                if !moved {
                    self.say(if forwards { "That is the last song." } else { "That is the first song." });
                }
                self.update_now();
                self.queue_shown_changed();
            }
            A::SeekForward | A::SeekBack => {
                let position = {
                    let mut state = self.state.borrow_mut();
                    state.player.current_song().is_some().then(|| {
                        let step = i64::from(state.settings.seek_step_seconds);
                        state.player.seek_by(if action == A::SeekForward { step } else { -step });
                        state.player.position_ms()
                    })
                };
                match position {
                    Some(ms) => self.say(&clock(ms / 1000)),
                    None => self.say("Nothing to seek in."),
                }
            }
            A::SeekTo => commands::seek_to(self),
            A::VolumeUp | A::VolumeDown => {
                let volume = {
                    let state = self.state.borrow();
                    let step = state.settings.volume_step;
                    if action == A::VolumeUp {
                        state.player.volume.saturating_add(step).min(100)
                    } else {
                        state.player.volume.saturating_sub(step)
                    }
                };
                self.set_volume(volume);
                self.say(&format!("Volume {volume}"));
                self.update_now();
            }
            A::Mute => {
                let muted = self.state.borrow_mut().player.toggle_mute();
                self.say(if muted { "Muted" } else { "Sound on" });
                self.update_now();
            }
            A::Shuffle => {
                let on = {
                    let mut state = self.state.borrow_mut();
                    let on = !state.player.queue.shuffle();
                    state.player.queue.set_shuffle(on);
                    state.player.queue_changed();
                    on
                };
                self.queue_shown_changed();
                let what = if on { "Shuffle on" } else { "Shuffle off" };
                if self.view() == View::Queue {
                    self.say_selected(what);
                } else {
                    self.say(what);
                }
                self.update_now();
            }
            A::Repeat => {
                let repeat = {
                    let mut state = self.state.borrow_mut();
                    state.player.queue.repeat = state.player.queue.repeat.next();
                    state.player.queue_changed();
                    state.player.queue.repeat
                };
                self.say(match repeat {
                    Repeat::Off => "Repeat off",
                    Repeat::All => "Repeat the queue",
                    Repeat::One => "Repeat this song",
                });
                self.queue_shown_changed();
                self.update_now();
            }
            A::SpeakTrack => {
                let text = {
                    let state = self.state.borrow();
                    match state.player.playing() {
                        Some(Playing::Song(s)) => {
                            join(&[s.display_title().to_owned(), s.performer().to_owned(), s.album.clone()])
                        }
                        Some(Playing::Radio(r)) => r.name.clone(),
                        None => "Nothing playing".into(),
                    }
                };
                self.say(&text);
            }
            A::SpeakTime => {
                let text = {
                    let state = self.state.borrow();
                    match state.player.playing() {
                        Some(Playing::Song(song)) => {
                            let position = state.player.position_ms() / 1000;
                            match song.duration.and_then(|d| u64::try_from(d).ok()) {
                                Some(length) => format!(
                                    "{} of {}, {} left",
                                    clock(position),
                                    clock(length),
                                    clock(length.saturating_sub(position))
                                ),
                                None => clock(position),
                            }
                        }
                        Some(Playing::Radio(_)) => {
                            format!("Listening for {}", clock(state.player.position_ms() / 1000))
                        }
                        None => "Nothing playing".into(),
                    }
                };
                self.say(&text);
            }
            A::Back => self.back(),
            A::Refresh => {
                {
                    let mut state = self.state.borrow_mut();
                    self.remember_selection(&mut state);
                }
                self.load(true);
            }
            A::NextPane => {
                if self.sections.has_focus() {
                    self.list.set_focus();
                } else if self.now.has_focus()
                    || [self.previous, self.play, self.next].iter().any(|b| b.has_focus())
                    || self.volume.has_focus()
                {
                    self.sections.set_focus();
                } else {
                    self.now.set_focus();
                }
            }
            A::FocusList => self.list.set_focus(),
            A::GoQueue => self.go_to(&View::Queue),
            A::GoHistory => self.go_to(&View::History),
            A::GoCurrent => self.go_to_current(),
            A::GoArtists => self.go_to(&View::Artists),
            A::GoAlbums => self.go_to(&View::AlbumsMenu),
            A::GoPlaylists => self.go_to(&View::Playlists),
            A::ChooseLibrary => self.choose_library(),
            A::Open if matches!(self.selected(), Some((_, Item::More))) => self.load_more(),
            A::Open if matches!(self.selected(), Some((_, Item::Up))) => self.back(),
            _ => commands::run(self, action),
        }
    }

    fn with_player(&self, change: impl FnOnce(&mut Player, &Settings)) {
        {
            let state = &mut *self.state.borrow_mut();
            change(&mut state.player, &state.settings);
        }
        self.update_now();
    }

    // The timer.

    fn tick(self: &Rc<Self>) {
        let notices = {
            let state = &mut *self.state.borrow_mut();
            state.player.tick(&state.settings)
        };
        for notice in notices {
            match notice {
                Notice::NowPlaying => self.now_playing(),
                Notice::Queue => self.queue_shown_changed(),
                Notice::State => self.update_now(),
                Notice::Error(message) | Notice::Message(message) => {
                    self.say(&message);
                    self.update_now();
                }
                Notice::Lyric(line) => self.say(&line),
            }
        }
        self.sync_media_position();
        self.save_queue_if_due();
    }

    /// Keeps the system's idea of the position right after a seek.
    fn sync_media_position(&self) {
        let media = self.state.borrow_mut().media.take();
        let Some(mut media) = media else { return };
        let (api, playing, status, position) = {
            let state = self.state.borrow();
            (state.api.clone(), state.player.playing().cloned(), state.player.state(), state.player.position_ms())
        };
        media.update(api.as_ref(), playing.as_ref(), status, position);
        self.state.borrow_mut().media = Some(media);
    }

    fn now_playing(self: &Rc<Self>) {
        self.update_now();
        let (song, api, announce, lyrics) = {
            let state = self.state.borrow();
            (
                state.player.current_song().cloned(),
                state.api.clone(),
                state.settings.announce_tracks,
                state.settings.speak_lyrics,
            )
        };
        if announce {
            let text = self.state.borrow().player.playing().map(|p| match p {
                Playing::Song(s) => join(&[s.display_title().to_owned(), s.performer().to_owned()]),
                Playing::Radio(r) => r.name.clone(),
            });
            if let Some(text) = text {
                self.say(&text);
            }
        }
        if let (true, Some(song), Some(api)) = (lyrics, song, api)
            && api.supports("songLyrics")
        {
            let app = Rc::clone(self);
            let id = song.id.clone();
            tasks::spawn(
                move || (api.get_lyrics_by_song_id(&id, false), id),
                move |(result, id)| {
                    if let Ok(lyrics) = result {
                        app.state.borrow_mut().player.set_lyrics(&id, lyrics);
                    }
                },
            );
        }
    }

    /// Brings the "now playing" lines, the title and the media controls up to date.
    pub fn update_now(&self) {
        let volume = i32::from(self.state.borrow().player.volume);
        if self.volume.value() != volume {
            self.volume.set_value(volume);
        }
        let (lines, title, playing, media) = {
            let mut state = self.state.borrow_mut();
            let status = state.player.state();
            let word = match status {
                Audio::Playing => "Playing",
                Audio::Paused => "Paused",
                Audio::Buffering => "Loading",
                Audio::Stopped => "Stopped",
            };
            let (first, second, third) = match state.player.playing() {
                Some(Playing::Song(s)) => {
                    (format!("{word}: {}", s.display_title()), s.performer().to_owned(), s.album.clone())
                }
                Some(Playing::Radio(r)) => (format!("{word}: {}", r.name), "Internet radio".into(), String::new()),
                None => ("Nothing playing".into(), String::new(), String::new()),
            };
            let queue = &state.player.queue;
            let settings = join(&[
                if queue.shuffle() { "Shuffle on".into() } else { "Shuffle off".into() },
                match queue.repeat {
                    Repeat::Off => "repeat off".into(),
                    Repeat::All => "repeat all".into(),
                    Repeat::One => "repeat one".into(),
                },
                if state.player.muted { "muted".into() } else { format!("volume {}", state.player.volume) },
                state.player.target().map(|name| format!("playing on {name}")).unwrap_or_default(),
            ]);
            let title = match state.player.playing() {
                Some(p) if status != Audio::Stopped => format!("{} - Shanty", clean(p.title())),
                _ => "Shanty".into(),
            };
            let current = state.player.playing().cloned();
            let media = state.media.take();
            (
                [clean(&first), clean(&second), clean(&third), settings],
                title,
                (current, status, state.player.position_ms()),
                media,
            )
        };
        // Empty lines would be read as "blank".
        let lines: Vec<&String> = lines.iter().filter(|l| !l.is_empty()).collect();
        if self.now.get_count() as usize == lines.len() {
            for (index, line) in (0u32..).zip(&lines) {
                // Only changed lines are touched, so a screen reader isn't made to repeat the rest.
                if self.now.get_string(index).as_deref() != Some(line.as_str()) {
                    self.now.set_string(index, line);
                }
            }
        } else {
            let selected = self.now.get_selection();
            self.now.clear();
            for line in &lines {
                self.now.append(line);
            }
            if let Some(index) = selected {
                self.now.set_selection(index.min(lines.len().saturating_sub(1) as u32), true);
            }
        }
        if self.frame.get_title() != title {
            self.frame.set_title(&title);
        }
        // The second part of the status bar; messages use the first.
        let format = clean(&self.state.borrow().player.audio_format());
        self.frame.set_status_text(&format, 1);
        let label = if matches!(playing.1, Audio::Playing | Audio::Buffering) { "Pause" } else { "Play" };
        if self.play.get_label() != label {
            self.play.set_label(label);
        }
        if let Some(mut media) = media {
            let api = self.state.borrow().api.clone();
            media.update(api.as_ref(), playing.0.as_ref(), playing.1, playing.2);
            self.state.borrow_mut().media = Some(media);
        }
    }

    // Saving and closing.

    /// What to save of the queue, if it should be saved at all.
    fn queue_snapshot(&self) -> Option<Snapshot> {
        let state = self.state.borrow();
        let api = state.api.clone()?;
        if !state.settings.sync_queue {
            return None;
        }
        let queue = &state.player.queue;
        let position = state.player.place_ms();
        // Podcast episodes can't be part of a saved queue.
        if queue.entries().iter().any(|e| !e.song.channel_id.is_empty()) {
            return None;
        }
        Some((api, state.native.clone(), queue.song_ids(), queue.current_index(), position))
    }

    /// What to save of the queue before it goes, if anything has changed or a song is part way through.
    pub fn unsaved_queue(&self) -> Option<Snapshot> {
        let changed = {
            let state = self.state.borrow();
            state.player.unsaved || state.player.current_song().is_some()
        };
        changed.then(|| self.queue_snapshot()).flatten()
    }

    fn save_queue_if_due(&self) {
        {
            let state = self.state.borrow();
            if !state.player.unsaved || state.last_save.elapsed() < SAVE_EVERY {
                return;
            }
        }
        let snapshot = self.queue_snapshot();
        {
            let mut state = self.state.borrow_mut();
            state.player.unsaved = false;
            state.last_save = Instant::now();
        }
        if let Some(snapshot) = snapshot {
            tasks::spawn(
                move || save_queue(snapshot),
                |result| {
                    if let Err(error) = result {
                        tracing::warn!(%error, "couldn't save the queue");
                    }
                },
            );
        }
    }

    fn closing(&self) {
        // Nothing queued for the UI thread may touch the window from here on.
        let timer = self.state.borrow_mut().timer.take();
        drop(timer);
        APP.with_borrow_mut(|slot| *slot = None);
        let snapshot = self.unsaved_queue();
        let geometry = window_geometry::capture(&self.frame);
        {
            let mut state = self.state.borrow_mut();
            state.settings.window = geometry.rect.map(|r| [r.x, r.y, r.width, r.height]);
            state.settings.maximized = geometry.maximized;
            state.player.shutdown();
            state.cancel_downloads.store(true, Ordering::SeqCst);
            state.media = None;
            state.hotkeys = None;
        }
        self.connection.fetch_add(1, Ordering::SeqCst);
        // Closing isn't a reason to give up on settings that may be readable next time.
        if self.state.borrow().unread.is_none() {
            self.save_settings();
        }
        if let Some(snapshot) = snapshot {
            save_queue_briefly(snapshot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_stays_near_a_row_that_goes() {
        let list = |names: &[&str]| rows(names.iter().map(|n| Item::Note((*n).into())).collect());
        let before = list(&["a", "b", "c"]);
        assert_eq!(landing(&before, "note:b", 1), Some("note:b"));
        // Moved: it is followed.
        assert_eq!(landing(&list(&["b", "a", "c"]), "note:b", 1), Some("note:b"));
        // Deleted: the next one takes its place, or the one before if it was last.
        assert_eq!(landing(&list(&["a", "c"]), "note:b", 1), Some("note:c"));
        assert_eq!(landing(&list(&["a", "b"]), "note:c", 2), Some("note:b"));
        assert_eq!(landing(&[], "note:c", 2), None);
    }

    #[test]
    fn a_folder_opens_on_the_first_thing_in_it_below_the_way_up() {
        let mut items = vec![Item::Note("only".into())];
        let select = add_way_up(&mut items, Select::Start);
        assert!(matches!(items[..], [Item::Up, Item::Note(_)]));
        assert!(matches!(select, Select::Key(key) if key == "note:only"));
        // Coming back to a folder keeps the place that was left.
        let mut items = vec![Item::Note("a".into()), Item::Note("b".into())];
        assert!(matches!(add_way_up(&mut items, Select::Key("note:b".into())), Select::Key(key) if key == "note:b"));
    }
}
