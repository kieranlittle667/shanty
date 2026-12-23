//! Settings, kept as JSON. Passwords and API keys are never part of them: see [`crate::secrets`].

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    path::Path,
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthKind {
    #[default]
    Token,
    ApiKey,
    LegacyPassword,
}

/// What a server speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerKind {
    /// Navidrome and others with the Subsonic API, signed in to.
    #[default]
    Subsonic,
    /// A UPnP or DLNA media server on the local network, which has no sign-in.
    Media,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Server {
    pub kind: ServerKind,
    /// A random id, which names the server's secret in the keychain.
    pub id: String,
    pub name: String,
    /// For a media server, where its description was last found.
    pub url: String,
    /// A media server's own unique name, to find it by if its address changes.
    pub device: String,
    pub username: String,
    pub auth: AuthKind,
    /// Allow plain `http` to another computer.
    pub allow_insecure: bool,
    /// The library (music folder) browsed, by id. Empty browses them all.
    pub library: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplayGainMode {
    #[default]
    Off,
    Track,
    Album,
}

/// How loud every song is made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Normalise {
    #[default]
    Off,
    Quiet,
    Medium,
    Loud,
}

impl Normalise {
    /// The loudness in LUFS that songs are brought to, if this is on.
    pub fn target_lufs(self) -> Option<f32> {
        match self {
            Self::Off => None,
            Self::Quiet => Some(-18.0),
            Self::Medium => Some(-14.0),
            Self::Loud => Some(-10.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub servers: Vec<Server>,
    pub active_server: String,
    /// 0 to 100.
    pub volume: u8,
    /// Kilobits a second to ask the server to transcode to; 0 plays original files.
    pub max_bit_rate: u32,
    pub replay_gain: ReplayGainMode,
    /// Measure each song and play them all at the same loudness. Used instead of ReplayGain.
    pub normalise: Normalise,
    /// Seconds songs overlap at a change; 0 plays them one straight after another.
    pub crossfade_seconds: u32,
    pub scrobble: bool,
    /// Save the play queue on the server, so another device can carry on.
    pub sync_queue: bool,
    pub announce_tracks: bool,
    pub speak_lyrics: bool,
    pub global_hotkeys: bool,
    pub confirm_delete: bool,
    /// Look for a newer version when the program starts.
    pub check_updates: bool,
    pub output_device: String,
    pub download_folder: String,
    pub seek_step_seconds: u32,
    pub volume_step: u8,
    /// How many songs the queue lists, counting the current one; 0 lists them all.
    pub queue_shown: u32,
    pub log_level: String,
    /// Shortcuts the user changed, by action name. An empty string means unbound.
    pub shortcuts: BTreeMap<String, String>,
    /// x, y, width, height.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            servers: Vec::new(),
            active_server: String::new(),
            volume: 80,
            max_bit_rate: 0,
            replay_gain: ReplayGainMode::Off,
            normalise: Normalise::Off,
            crossfade_seconds: 0,
            scrobble: true,
            sync_queue: true,
            announce_tracks: false,
            speak_lyrics: false,
            global_hotkeys: false,
            confirm_delete: true,
            check_updates: true,
            output_device: String::new(),
            download_folder: String::new(),
            seek_step_seconds: 10,
            volume_step: 5,
            queue_shown: 100,
            log_level: "warn".into(),
            shortcuts: BTreeMap::new(),
            window: None,
            maximized: false,
        }
    }
}

/// Settings that are there but couldn't be read. The file is left alone, so that starting again may
/// still read it, and must be set aside before anything is saved in its place.
#[derive(Debug)]
pub struct Unread {
    pub why: String,
    /// The name the file will be given.
    pub keep_as: String,
}

impl Unread {
    fn new(dir: &Path, why: String) -> Self {
        Self { why, keep_as: unused_name(dir) }
    }

    /// Renames the file so that new settings can be saved.
    pub fn set_aside(&self, dir: &Path) -> io::Result<()> {
        match fs::rename(dir.join(FILE_NAME), dir.join(unused_name(dir))) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

/// A name for old settings that doesn't replace any kept before.
fn unused_name(dir: &Path) -> String {
    let taken = |name: &String| dir.join(name).try_exists().unwrap_or(true);
    let mut name = "settings.old.json".to_owned();
    let mut number = 2;
    while taken(&name) && number < 1000 {
        name = format!("settings.old-{number}.json");
        number += 1;
    }
    name
}

impl Settings {
    pub fn active(&self) -> Option<&Server> {
        self.servers.iter().find(|s| s.id == self.active_server).or_else(|| self.servers.first())
    }

    /// Reads the settings in `dir`. A missing file gives the defaults.
    pub fn load(dir: &Path) -> Result<Self, Unread> {
        let path = dir.join(FILE_NAME);
        let mut tries = 0;
        let data = loop {
            match fs::read(&path) {
                Ok(data) => break data,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
                // A backup or virus scanner may have it for a moment.
                Err(_) if tries < 3 => {
                    tries += 1;
                    thread::sleep(Duration::from_millis(100));
                }
                Err(error) => return Err(Unread::new(dir, error.to_string())),
            }
        };
        serde_json::from_slice(&data).map_err(|error| Unread::new(dir, format!("The file is damaged: {error}")))
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        write_private(&dir.join(FILE_NAME), &serde_json::to_vec_pretty(self)?)
    }
}

/// Replaces a file in one step, readable by this user only.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

/// A new random id.
pub fn new_id() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        // Ids only need to differ from each other.
        bytes = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or_default()
            .to_le_bytes();
    }
    format!("{:016x}", u64::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_saved_before_media_servers_are_still_signed_in_to() {
        let old = r#"{"servers":[{"id":"a","name":"Home","url":"https://music.example","username":"sam"}]}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.servers[0].kind, ServerKind::Subsonic);
        let media = Server { kind: ServerKind::Media, device: "uuid:1".into(), ..Server::default() };
        let saved = serde_json::to_string(&media).unwrap();
        assert_eq!(serde_json::from_str::<Server>(&saved).unwrap(), media);
    }

    #[test]
    fn settings_round_trip_and_hold_no_secrets() {
        let dir = std::env::temp_dir().join(format!("shanty-test-{}", new_id()));
        let mut settings = Settings::default();
        settings.servers.push(Server { id: new_id(), name: "Home".into(), ..Server::default() });
        settings.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir).unwrap(), settings);
        let text = fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert!(!text.to_lowercase().contains("password\""), "{text}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_settings_are_kept_each_time() {
        let dir = std::env::temp_dir().join(format!("shanty-test-{}", new_id()));
        assert_eq!(Settings::load(&dir).unwrap(), Settings::default());
        fs::create_dir_all(&dir).unwrap();
        for (damaged, kept) in [("{one", "settings.old.json"), ("{two", "settings.old-2.json")] {
            fs::write(dir.join(FILE_NAME), damaged).unwrap();
            let unread = Settings::load(&dir).unwrap_err();
            assert_eq!(unread.keep_as, kept);
            // Untouched until there is something to save.
            assert_eq!(fs::read_to_string(dir.join(FILE_NAME)).unwrap(), damaged);
            unread.set_aside(&dir).unwrap();
            Settings::default().save(&dir).unwrap();
            assert_eq!(fs::read_to_string(dir.join(kept)).unwrap(), damaged);
            assert_eq!(Settings::load(&dir).unwrap(), Settings::default());
        }
        assert_eq!(fs::read_to_string(dir.join("settings.old.json")).unwrap(), "{one");
        fs::remove_dir_all(dir).unwrap();
    }

    /// Another program has the file open, or its permissions are wrong.
    #[test]
    fn settings_that_cannot_be_read_are_not_taken_for_none() {
        let dir = std::env::temp_dir().join(format!("shanty-test-{}", new_id()));
        let settings = Settings { volume: 12, ..Settings::default() };
        settings.save(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt as _;
            fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap()
        };
        #[cfg(unix)]
        let mode = |mode| {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        };
        #[cfg(unix)]
        mode(0);
        let unread = Settings::load(&dir).unwrap_err();
        #[cfg(windows)]
        {
            // It can't be set aside either while it is held, so nothing may be saved.
            assert!(unread.set_aside(&dir).is_err());
            drop(held);
        }
        #[cfg(unix)]
        mode(0o600);
        // Starting again finds them.
        assert_eq!(Settings::load(&dir).unwrap(), settings);
        unread.set_aside(&dir).unwrap();
        assert!(!path.exists() && dir.join("settings.old.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
