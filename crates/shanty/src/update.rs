//! Updates, through accessware's `ship-shape`: it reads the releases of one public GitHub
//! repository, and installs nothing whose minisign signature doesn't match the key built in here.

use std::{rc::Rc, sync::Arc};

use homeport::Homeport;
#[cfg_attr(target_os = "macos", allow(unused_imports))]
use ship_shape::{
    InstallKind, UpdateChannel, UpdaterConfig,
    ui::{self, CheckTrigger},
};

use crate::app::App;

/// From `update/repository` and `update/minisign.pub`, by way of the build script.
const REPOSITORY: &str = env!("SHANTY_UPDATE_REPOSITORY");
const PUBLIC_KEY: &str = env!("SHANTY_UPDATE_KEY");

/// What a release calls this system's files: `shanty-windows-x64.zip` and the like.
const ARCH: &str = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };

/// Only the Windows installer is named for the processor alone, `shanty_setup-x64.exe`. A Mac app
/// bundle counts as an installed copy too, and its disk image is `shanty-macos-arm64.dmg`.
fn installer_suffix() -> String {
    if cfg!(windows) { format!("-{ARCH}") } else { format!("-{}-{ARCH}", std::env::consts::OS) }
}

fn install_kind() -> InstallKind {
    // Only the archive is published for Linux, wherever it was unpacked to.
    if cfg!(target_os = "linux") { InstallKind::Portable } else { Homeport::new("Shanty").kind().into() }
}

fn config_for(repository: &str, public_key: &str) -> UpdaterConfig {
    let version = env!("CARGO_PKG_VERSION");
    UpdaterConfig::new(repository, "shanty", "Shanty", public_key, version)
        .with_asset_suffix(format!("-{}-{ARCH}", std::env::consts::OS))
        .with_installer_asset_suffix(installer_suffix())
        .with_install_kind(install_kind())
}

/// `None` when the build wasn't given somewhere to look and a key to check against.
fn config() -> Option<Arc<UpdaterConfig>> {
    if REPOSITORY.is_empty() || PUBLIC_KEY.is_empty() {
        return None;
    }
    let mut config = config_for(REPOSITORY, PUBLIC_KEY);
    if let Some(dir) = std::env::var_os("SHANTY_CONFIG_DIR") {
        config = config.with_macos_relaunch_env("SHANTY_CONFIG_DIR", dir);
    }
    Some(Arc::new(config))
}

pub fn available() -> bool {
    !REPOSITORY.is_empty() && !PUBLIC_KEY.is_empty()
}

/// The check from the Help menu, which always says what it found.
pub fn check_now(app: &Rc<App>) {
    match config() {
        Some(config) => {
            app.say("Checking for updates");
            #[cfg(target_os = "macos")]
            crate::mac_update::check(config, true);
            #[cfg(not(target_os = "macos"))]
            ui::run_update_check(config, &app.frame, UpdateChannel::Stable, CheckTrigger::Manual);
        }
        None => app.alert("This copy of Shanty was built without updates, so it can't check for them."),
    }
}

/// Run once the window is up. Only an update worth offering says anything.
pub fn at_startup(app: &Rc<App>) {
    ui::bring_to_front_after_update(&app.frame);
    #[cfg(target_os = "macos")]
    crate::mac_update::report_last_update();
    if !app.state.borrow().settings.check_updates {
        return;
    }
    if let Some(config) = config() {
        #[cfg(target_os = "macos")]
        crate::mac_update::check(config, false);
        #[cfg(not(target_os = "macos"))]
        ui::run_update_check(config, &app.frame, UpdateChannel::Stable, CheckTrigger::Automatic);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Cursor, Write},
        net::TcpListener,
        sync::atomic::AtomicBool,
        thread,
    };

    use ship_shape::{UpdateError, download_update_file};

    use super::*;

    /// The names a release carries are `shanty-windows-x64.zip`, `shanty_setup-x64.exe`,
    /// `shanty-macos-arm64.dmg` and `shanty-linux-x64.tar.gz`. Looking for `shanty-arm64.dmg` on a Mac
    /// made every update fail with "no matching download asset".
    #[test]
    fn suffixes_match_the_release_file_names() {
        let config = config_for("owner/name", "key");
        let os = std::env::consts::OS;
        assert_eq!(config.asset_suffix, format!("-{os}-{ARCH}"));
        let installer = config.installer_asset_suffix.as_deref().unwrap();
        if cfg!(windows) {
            assert_eq!(installer, format!("-{ARCH}"));
        } else {
            assert_eq!(installer, config.asset_suffix);
        }
    }

    /// Serves `file` at one address and `signature` at any ending in `.minisig`, twice over.
    fn serve(file: Vec<u8>, signature: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let body = if request.contains(".minisig") { signature.as_bytes() } else { &file };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
            }
        });
        address
    }

    /// The promise the updater makes: a file is kept only if our key signed exactly those bytes.
    #[test]
    fn only_a_file_signed_with_our_key_is_accepted() {
        let ours = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let theirs = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let release = b"a new version".to_vec();
        let sign = |key: &minisign::SecretKey| {
            minisign::sign(None, key, Cursor::new(&release), Some("test"), None).unwrap().into_string()
        };
        let fetch = |served: &[u8], signature: String, name: &str| {
            let address = serve(served.to_vec(), signature);
            // The portable kind works on every system. On Windows and Linux it downloads beside the
            // test program; on Linux the other kind needs the program to be an AppImage.
            let config = config_for("owner/name", &ours.pk.to_base64()).with_install_kind(InstallKind::Portable);
            let name = format!("shanty-test-{}-{name}", std::process::id());
            download_update_file(
                &config,
                &format!("{address}/{name}"),
                &format!("{address}/{name}.minisig"),
                &AtomicBool::new(false),
                |_, _| {},
            )
        };

        let accepted = fetch(&release, sign(&ours.sk), "good").unwrap();
        assert_eq!(std::fs::read(&accepted).unwrap(), release);
        std::fs::remove_file(accepted).unwrap();

        let tampered = fetch(b"a bad version", sign(&ours.sk), "tampered");
        assert!(matches!(tampered, Err(UpdateError::Verification(_))), "{tampered:?}");
        let wrong_key = fetch(&release, sign(&theirs.sk), "wrong-key");
        assert!(matches!(wrong_key, Err(UpdateError::Verification(_))), "{wrong_key:?}");
    }
}
