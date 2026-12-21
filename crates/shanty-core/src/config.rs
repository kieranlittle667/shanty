//! Settings, kept as JSON. Passwords and API keys are never part of them: see [`crate::secrets`].

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    path::Path,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Server {
    /// A random id, which names the server's secret in the keychain.
    pub id: String,
    pub name: String,
    pub url: String,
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

impl Settings {
    pub fn active(&self) -> Option<&Server> {
        self.servers.iter().find(|s| s.id == self.active_server).or_else(|| self.servers.first())
    }

    /// Reads the settings in `dir`. A missing file gives the defaults. A damaged one is set aside,
    /// so it isn't silently overwritten, and gives the defaults too.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|_| {
                tracing::warn!("settings file is damaged, so it has been set aside");
                if let Err(error) = fs::rename(&path, dir.join("settings.damaged.json")) {
                    tracing::warn!(%error, "couldn't set the settings file aside");
                }
                Self::default()
            }),
            Err(_) => Self::default(),
        }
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
    fn settings_round_trip_and_hold_no_secrets() {
        let dir = std::env::temp_dir().join(format!("shanty-test-{}", new_id()));
        let mut settings = Settings::default();
        settings.servers.push(Server { id: new_id(), name: "Home".into(), ..Server::default() });
        settings.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), settings);
        let text = fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        assert!(!text.to_lowercase().contains("password\""), "{text}");
        fs::write(dir.join(FILE_NAME), "{nonsense").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        assert!(dir.join("settings.damaged.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
