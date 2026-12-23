//! Every command: its menu, its name and its usual shortcut. This table is the one place they are
//! defined, so the menus, the context menu and the shortcut editor always agree.

use std::collections::BTreeMap;

use key_chord::KeyChord;

macro_rules! actions {
    ($($variant:ident = $menu:ident, $label:literal, $default:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Action { $($variant),* }

        impl Action {
            pub const ALL: &'static [Action] = &[$(Action::$variant),*];

            pub fn menu(self) -> Menu {
                match self { $(Action::$variant => Menu::$menu),* }
            }

            /// The menu label, with its mnemonic.
            pub fn label(self) -> &'static str {
                match self { $(Action::$variant => $label),* }
            }

            fn default_shortcut(self) -> &'static str {
                match self { $(Action::$variant => $default),* }
            }

            /// The name used in the settings file.
            pub fn name(self) -> &'static str {
                match self { $(Action::$variant => stringify!($variant)),* }
            }
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    File,
    Playback,
    Item,
    Go,
    Server,
    Help,
}

impl Menu {
    pub const ALL: [Menu; 6] = [Menu::File, Menu::Playback, Menu::Item, Menu::Go, Menu::Server, Menu::Help];

    pub fn title(self) -> &'static str {
        match self {
            Self::File => "&File",
            Self::Playback => "&Playback",
            Self::Item => "&Item",
            Self::Go => "&Go",
            Self::Server => "&Server",
            Self::Help => "&Help",
        }
    }
}

actions! {
    Servers = File, "&Servers…", "Ctrl+Shift+N";
    SwitchServer = File, "S&witch server…", "Ctrl+Shift+E";
    Settings = File, "&Settings…", "Ctrl+,";
    Shortcuts = File, "&Keyboard shortcuts…", "";
    OutputDevice = File, "Sound &output…", "";
    Downloads = File, "Cancel &downloads", "";
    Exit = File, "E&xit", "Ctrl+Q";

    PlayPause = Playback, "&Play or pause", "Ctrl+P";
    Stop = Playback, "&Stop", "Ctrl+.";
    Next = Playback, "&Next song", "Ctrl+Right";
    Previous = Playback, "P&revious song", "Ctrl+Left";
    SeekForward = Playback, "Seek &forward", "Ctrl+Shift+Right";
    SeekBack = Playback, "Seek &back", "Ctrl+Shift+Left";
    SeekTo = Playback, "&Go to time…", "Ctrl+J";
    VolumeUp = Playback, "Volume &up", "Ctrl+Up";
    VolumeDown = Playback, "Volume &down", "Ctrl+Down";
    Mute = Playback, "&Mute", "Ctrl+0";
    Shuffle = Playback, "Shu&ffle", "Ctrl+U";
    Repeat = Playback, "R&epeat", "Ctrl+R";
    SpeakTrack = Playback, "Say &what is playing", "Ctrl+I";
    SpeakTime = Playback, "Say the &time", "Ctrl+T";
    PlayRandomAlbum = Playback, "Play a rand&om album", "Ctrl+Shift+Y";
    Lyrics = Playback, "&Lyrics…", "Ctrl+L";
    BookmarkHere = Playback, "Bookmar&k this position…", "Ctrl+B";
    PlayOn = Playback, "Play on &another device…", "Ctrl+Shift+O";
    SleepTimer = Playback, "Slee&p timer…", "";
    ClearQueue = Playback, "&Clear the queue", "";
    SaveQueue = Playback, "Sa&ve the queue as a playlist…", "";
    LoadQueue = Playback, "Fetch the queue saved on the serv&er", "";

    Open = Item, "&Open", "Enter";
    PlayNow = Item, "&Play", "Ctrl+Enter";
    PlayShuffled = Item, "Play shu&ffled", "";
    PlayNext = Item, "Play &next", "Ctrl+Shift+Enter";
    AddToQueue = Item, "Add to &queue", "Ctrl+E";
    AddToPlaylist = Item, "Add to play&list…", "Ctrl+Shift+A";
    CopySongs = Item, "Cop&y songs", "Ctrl+C";
    PasteSongs = Item, "Pas&te songs", "Ctrl+V";
    MixIn = Item, "&Mix into the queue…", "";
    Star = Item, "&Star or unstar", "Ctrl+S";
    Rate0 = Item, "No rating", "Ctrl+Shift+0";
    Rate1 = Item, "Rate 1 star", "Ctrl+1";
    Rate2 = Item, "Rate 2 stars", "Ctrl+2";
    Rate3 = Item, "Rate 3 stars", "Ctrl+3";
    Rate4 = Item, "Rate 4 stars", "Ctrl+4";
    Rate5 = Item, "Rate 5 stars", "Ctrl+5";
    Download = Item, "&Download", "Ctrl+Shift+D";
    Share = Item, "S&hare…", "Ctrl+Shift+S";
    Properties = Item, "P&roperties…", "Alt+Enter";
    AboutItem = Item, "&Information from the web…", "Ctrl+Shift+I";
    Edit = Item, "&Edit…", "F2";
    UserLibraries = Item, "Libraries this user may use…", "";
    Delete = Item, "De&lete or remove", "Delete";
    MoveUp = Item, "Move &up", "Alt+Up";
    MoveDown = Item, "Move do&wn", "Alt+Down";
    GoToArtist = Item, "Go to &artist", "Ctrl+Shift+R";
    GoToAlbum = Item, "Go to al&bum", "Ctrl+Shift+B";
    Similar = Item, "Si&milar songs", "Ctrl+Shift+M";
    TopSongs = Item, "&Top songs by this artist", "";
    SonicSimilar = Item, "Songs that sound similar", "";
    SonicPathStart = Item, "Start a sonic path here", "";
    SonicPathEnd = Item, "End the sonic path here", "";
    SendToJukebox = Item, "Add to &jukebox", "Ctrl+Shift+J";
    InPlaylists = Item, "Which playlists have this?", "";
    FileTags = Item, "File &tags…", "";
    TranscodeInfo = Item, "How would this be streamed?", "";
    RefreshMetadata = Item, "Fetch artwork and information again", "";
    SaveCover = Item, "Save &cover art…", "";
    UploadImage = Item, "Upload a picture…", "";
    RemoveImage = Item, "Remove the uploaded picture", "";
    ExportPlaylist = Item, "E&xport as M3U…", "";
    CopyLink = Item, "&Copy link", "Ctrl+Shift+C";
    OpenWebPage = Item, "Open web page", "";

    Back = Go, "&Back", "Alt+Left";
    Search = Go, "&Search…", "Ctrl+F";
    FilterYears = Go, "Albums by &year…", "";
    Refresh = Go, "&Refresh", "F5";
    New = Go, "&New…", "Ctrl+N";
    NextPane = Go, "Next &pane", "F6";
    FocusList = Go, "Go to the &list", "Ctrl+Shift+L";
    GoQueue = Go, "&Queue", "Ctrl+Shift+K";
    GoCurrent = Go, "Go to the playing son&g", "Ctrl+Shift+G";
    GoHistory = Go, "&History", "";
    GoArtists = Go, "&Artists", "Ctrl+Shift+T";
    GoAlbums = Go, "A&lbums", "Ctrl+Shift+U";
    GoPlaylists = Go, "&Playlists", "Ctrl+Shift+P";
    ChooseLibrary = Go, "Choose a l&ibrary…", "Ctrl+Shift+F";

    ServerInfo = Server, "Server &information…", "";
    ScanLibrary = Server, "&Scan the library", "";
    FullScan = Server, "&Full scan", "";
    ImportPlaylist = Server, "I&mport a playlist file…", "";
    ChangePassword = Server, "Change my &password…", "";
    NewApiKey = Server, "Create an &API key…", "";
    QuickConnect = Server, "&Quick Connect: approve a code…", "";
    ListenBrainz = Server, "&ListenBrainz and Last.fm…", "";
    RemoveAllMissing = Server, "Forget all missing files", "";
    RescanPlugins = Server, "Rescan p&lugins", "";
    ShowConfig = Server, "Server &configuration…", "";
    SendChat = Server, "Send a c&hat message…", "";
    RefreshPodcasts = Server, "Chec&k podcasts for new episodes", "";
    JukeboxToggle = Server, "&Jukebox: start or stop", "";
    JukeboxShuffle = Server, "Jukebox: shuffle", "";
    JukeboxClear = Server, "Jukebox: clear", "";
    JukeboxVolume = Server, "Jukebox: &volume…", "";

    Help = Help, "User &guide", "F1";
    OpenLogs = Help, "Open the settings and log &folder", "";
    CheckUpdates = Help, "Check for &updates…", "Shift+F1";
    Credits = Help, "&Credits and licences", "";
    About = Help, "&About Shanty", "";
}

/// The first menu id given to actions.
const FIRST_ID: i32 = 7000;

impl Action {
    pub fn id(self) -> i32 {
        FIRST_ID + self as i32
    }

    pub fn from_id(id: i32) -> Option<Self> {
        usize::try_from(id - FIRST_ID).ok().and_then(|i| Self::ALL.get(i).copied())
    }

    /// The shortcut in force: the user's if they set one, otherwise the usual one.
    pub fn chord(self, overrides: &BTreeMap<String, String>) -> Option<KeyChord> {
        match overrides.get(self.name()) {
            Some(own) => KeyChord::parse(own),
            None => KeyChord::parse(self.default_shortcut()),
        }
    }

    #[cfg(test)]
    fn default_chord(self) -> Option<KeyChord> {
        KeyChord::parse(self.default_shortcut())
    }

    /// The label without its mnemonic or ellipsis.
    pub fn plain_label(self) -> String {
        self.label().replace('&', "").trim_end_matches('…').to_owned()
    }
}

/// Whether a menu may claim this shortcut for the whole window. Keys that lists need for
/// themselves are handled by the list instead.
pub fn menu_may_claim(chord: &KeyChord) -> bool {
    // Copy and paste stay with whatever has the focus, so text boxes keep their own on a Mac.
    let copy_or_paste = chord.ctrl && !chord.alt && !chord.shift && matches!(chord.key.as_str(), "C" | "V");
    if copy_or_paste {
        return false;
    }
    let function_key = chord.key.len() > 1 && chord.key.starts_with('F') && chord.key[1..].parse::<u8>().is_ok();
    chord.ctrl || chord.raw_ctrl || chord.alt || function_key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shortcuts_parse_and_never_clash() {
        let mut seen: Vec<(Action, KeyChord)> = Vec::new();
        for &action in Action::ALL {
            if action.default_shortcut().is_empty() {
                continue;
            }
            let chord = action.default_chord().unwrap_or_else(|| panic!("{action:?} has a bad shortcut"));
            if let Some((other, _)) = seen.iter().find(|(_, c)| c.conflicts_with(&chord)) {
                panic!("{action:?} and {other:?} share a shortcut");
            }
            seen.push((action, chord));
        }
    }

    #[test]
    fn ids_round_trip_and_names_are_unique() {
        let mut names = std::collections::HashSet::new();
        for &action in Action::ALL {
            assert_eq!(Action::from_id(action.id()), Some(action));
            assert!(names.insert(action.name()));
        }
    }

    #[test]
    fn list_keys_stay_with_the_list() {
        assert!(!menu_may_claim(&KeyChord::parse("Enter").unwrap()));
        assert!(!menu_may_claim(&KeyChord::parse("Delete").unwrap()));
        assert!(menu_may_claim(&KeyChord::parse("F5").unwrap()));
        assert!(menu_may_claim(&KeyChord::parse("Ctrl+P").unwrap()));
        assert!(!menu_may_claim(&Action::CopySongs.default_chord().unwrap()));
        assert!(!menu_may_claim(&Action::PasteSongs.default_chord().unwrap()));
        assert!(menu_may_claim(&Action::CopyLink.default_chord().unwrap()));
    }
}
