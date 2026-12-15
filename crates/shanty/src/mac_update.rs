//! Installing an update on a Mac.
//!
//! ship-shape selects a newer release and checks the disk image's Minisign signature.
//! We copy the app beside the installed one, check its version and Developer ID signature,
//! then quit so a short script can swap the apps and open the new one. This also lets an
//! installation signed with Shanty's original certificate move to Developer ID.

use std::{
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};

use ship_shape::{
    UpdateAvailableResult, UpdateChannel, UpdateCheckOutcome, UpdateError, UpdaterConfig, check_for_updates,
    download_update_file,
    ui::{markdown_to_text, show_update_dialog},
};
use wx_utils::{
    post_to_ui,
    progress::{Ended, run_without_estimate},
};

use crate::app::with_app;

const STAGE_PREFIX: &str = ".shanty-update-";
const BUNDLE_ID: &str = "org.shanty.player";

// Only an installed copy can still use the old certificate.
const LEGACY_SIGNER: &str = r#"certificate leaf = H"31598E0741D18EB21D9EF1CB13D97F5DBDB14491""#;
// Apple's Developer ID intermediate and Developer ID Application leaf, pinned to our team
// so a certificate renewal or a separate release runner doesn't break updates.
const DEVELOPER_ID: &str = concat!(
    "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists ",
    "and certificate leaf[field.1.2.840.113635.100.6.1.13] exists ",
    r#"and certificate leaf[subject.OU] = "2C88QC6Q3G""#,
);

/// How long Shanty gets to quit once the update is ready, before it's ended so the update can go in.
const EXIT_WATCHDOG: Duration = Duration::from_secs(15);

/// Runs after Shanty quits, so it can't be part of it. The paths arrive as arguments and never
/// become part of the script. Keep the original until macOS accepts the launch request.
const INSTALL_SCRIPT: &str = r#"
pid=$1 target=$2 staging=$3 version=$4 result=$5
shift 5
new="$staging/new.app"
old="$staging/previous.app"
trap '' HUP
finish() {
    printf '%s\n' "$1" "$2" > "$result"
    printf '%s\n' "$2"
}
move_bundle() {
    # mv can nest an app inside an occupied destination. Use rename(2) instead.
    [ -d "$1" ] && [ ! -L "$1" ] && [ ! -e "$2" ] && [ ! -L "$2" ] &&
        /usr/bin/perl -e 'rename $ARGV[0], $ARGV[1] or die "rename: $!\n"' "$1" "$2"
}
count=0
while /bin/kill -0 "$pid" 2>/dev/null; do
    count=$((count + 1))
    if [ "$count" -ge 600 ]; then
        finish error "Shanty didn't close within two minutes, so the update wasn't installed."
        /bin/rm -rf "$staging"
        exit 1
    fi
    /bin/sleep 0.2
done
if ! move_bundle "$target" "$old"; then
    finish error "The update couldn't replace the app, so the previous version was kept."
    /bin/rm -rf "$staging"
    /usr/bin/open "$target" "$@"
    exit 1
fi
if ! move_bundle "$new" "$target"; then
    if move_bundle "$old" "$target"; then
        finish error "The new version couldn't be moved into place, so the previous version was kept."
        /bin/rm -rf "$staging"
        /usr/bin/open "$target" "$@"
    else
        finish error "The update failed and the previous version couldn't be put back. It's in $old."
    fi
    exit 1
fi
# The new process may read its result before open returns.
finish ok "$version"
if /usr/bin/open "$target" "$@"; then
    /bin/rm -rf "$staging"
    exit 0
fi
if move_bundle "$target" "$new" && move_bundle "$old" "$target"; then
    finish error "macOS couldn't open the update. The previous version was restored."
    if ! /usr/bin/open "$target" "$@"; then
        finish error "macOS couldn't open either version. The previous version is back at $target."
    fi
else
    finish error "macOS couldn't open the update or restore the previous version. Recover it from $old."
fi
exit 1
"#;

/// One check at a time, so a startup check and Shift+F1 can't download twice.
static ACTIVE: AtomicBool = AtomicBool::new(false);

struct Active;

impl Active {
    fn acquire() -> Option<Self> {
        ACTIVE.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| Self)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// An update ready to go in once Shanty quits.
struct Staged {
    bundle: PathBuf,
    staging: PathBuf,
    version: String,
}

/// Checks for an update and, if there is one and it's wanted, installs it.
pub fn check(config: Arc<UpdaterConfig>, manual: bool) {
    let Some(active) = Active::acquire() else {
        return;
    };
    thread::spawn(move || {
        let outcome = check_for_updates(&config, UpdateChannel::Stable);
        post_to_ui(move || match outcome {
            Ok(UpdateCheckOutcome::UpdateAvailable(result)) => offer(config, active, result),
            Ok(UpdateCheckOutcome::UpToDate(_)) if manual => with_app(|app| {
                wx_utils::show_info(&app.frame, "You have the latest version of Shanty.", "Check for updates");
            }),
            Err(error) if manual => with_app(|app| app.alert(&describe(&error))),
            _ => {}
        });
    });
}

fn offer(config: Arc<UpdaterConfig>, active: Active, result: UpdateAvailableResult) {
    with_app(|app| {
        let notes = markdown_to_text(&result.release_notes);
        let notes = if notes.is_empty() { "No release notes were given.".to_owned() } else { notes };
        if !show_update_dialog(&app.frame, &result.latest_version, &notes, "Shanty") {
            return;
        }
        let relaunch = config.macos_relaunch_env.clone();
        run_without_estimate(
            &app.frame,
            "Shanty Update",
            "Downloading the update...",
            move |progress| {
                let download = download_update_file(
                    &config,
                    &result.download_url,
                    &result.signature_url,
                    progress.cancel_flag(),
                    |done, total| progress.set(done, Some(total)),
                )
                .map_err(|error| describe(&error))?;
                if progress.is_cancelled() {
                    remove_download(&download);
                    return Err(String::new());
                }
                progress.set_message("Checking the update...");
                progress.set(0, None);
                let staged = stage(&download, &result.latest_version);
                remove_download(&download);
                staged
            },
            move |staged, ended| {
                let _active = active;
                match staged {
                    Ok(staged) if ended == Ended::Completed => match install(&staged, &relaunch) {
                        Ok(()) => quit_for_update(),
                        Err(error) => {
                            let _ = fs::remove_dir_all(&staged.staging);
                            with_app(|app| app.alert(&error));
                        }
                    },
                    Ok(staged) => {
                        let _ = fs::remove_dir_all(&staged.staging);
                    }
                    Err(error) if ended == Ended::Completed && !error.is_empty() => {
                        with_app(|app| app.alert(&error));
                    }
                    Err(_) => {}
                }
            },
        );
    });
}

/// Says how an update that went in while Shanty was closed went. Call once, at startup.
pub fn report_last_update() {
    remove_stale_stages();
    let Some(path) = result_path() else { return };
    let Ok(text) = fs::read_to_string(&path) else { return };
    let _ = fs::remove_file(&path);
    let mut lines = text.lines();
    match (lines.next(), lines.next()) {
        (Some("ok"), Some(version)) => {
            with_app(|app| app.say(&format!("Shanty was updated to version {version}.")));
        }
        (Some("error"), Some(reason)) => with_app(|app| app.alert(reason)),
        _ => {}
    }
}

/// Copies the new app out of the verified disk image and puts it beside the installed one.
fn stage(dmg: &Path, tag: &str) -> Result<Staged, String> {
    let version = tag.strip_prefix('v').unwrap_or(tag).to_owned();
    let bundle = installed_bundle()?;
    let parent = bundle.parent().ok_or("Shanty isn't in a folder it can be updated in.")?;
    check_installed(&bundle)?;
    let staging = unique_dir(parent, STAGE_PREFIX).map_err(|error| {
        format!("Shanty can't write to {}, so it can't update itself there: {error}", parent.display())
    })?;
    let staged = (|| {
        let mount = Mount::attach(dmg)?;
        let found = find_app(&mount.point)?;
        run(Command::new("/usr/bin/ditto").arg(&found).arg(staging.join("new.app")))
            .map_err(|error| format!("The update couldn't be copied from its disk image. {error}"))?;
        drop(mount);
        check_bundle(&staging.join("new.app"), &version)
    })();
    match staged {
        Ok(()) => Ok(Staged { bundle, staging, version }),
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// Starts the script that swaps the apps once this process has gone.
fn install(staged: &Staged, relaunch: &[(String, OsString)]) -> Result<(), String> {
    let result = result_path().ok_or("Shanty couldn't find your Library folder.")?;
    let logs = result.parent().ok_or("Shanty couldn't find your Library folder.")?;
    fs::create_dir_all(logs).map_err(|error| error.to_string())?;
    let _ = fs::remove_file(&result);
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("update.log"))
        .map_err(|error| error.to_string())?;
    let _ = writeln!(log, "Installing Shanty {} once Shanty closes.", staged.version);
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", INSTALL_SCRIPT, "shanty-update"])
        .arg(process::id().to_string())
        .arg(&staged.bundle)
        .arg(&staged.staging)
        .arg(&staged.version)
        .arg(&result);
    for (name, value) in relaunch {
        let mut assignment = OsString::from(name);
        assignment.push("=");
        assignment.push(value);
        command.arg("--env").arg(assignment);
    }
    command
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|error| format!("The update couldn't be started: {error}"))?;
    Ok(())
}

/// Quits the usual way, so settings and the queue are saved, but quits regardless after a while.
fn quit_for_update() {
    thread::spawn(|| {
        thread::sleep(EXIT_WATCHDOG);
        process::exit(0);
    });
    with_app(|app| {
        app.say("Installing the update. Shanty will open again in a moment.");
        app.frame.close(true);
    });
    if let Some(app) = wxdragon::app::get_app_instance() {
        app.exit_main_loop();
    }
}

fn installed_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let bundle = exe
        .ancestors()
        .find(|path| path.extension().is_some_and(|ext| ext == "app"))
        .ok_or("This copy of Shanty isn't an app bundle, so it can't update itself.")?
        .to_path_buf();
    if bundle.components().any(|part| part.as_os_str() == "AppTranslocation") {
        return Err("macOS is running Shanty from a temporary location. Quit it, move Shanty to your Applications \
                    folder in Finder, open it from there and try again."
            .into());
    }
    if fs::symlink_metadata(&bundle).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("Shanty is opened through a link, so it can't update itself.".into());
    }
    Ok(bundle)
}

fn verify_signer(bundle: &Path, signer: &str) -> Result<(), String> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", "--all-architectures", "--test-requirement"])
        .arg(format!(r#"=identifier "{BUNDLE_ID}" and ({signer})"#))
        .arg(bundle))
}

fn check_installed(bundle: &Path) -> Result<(), String> {
    if plist_value(bundle, "CFBundleIdentifier")? != BUNDLE_ID {
        return Err("This app isn't Shanty, so it can't update itself.".into());
    }
    verify_signer(bundle, &format!("({DEVELOPER_ID}) or ({LEGACY_SIGNER})")).map_err(|_| {
        "Shanty couldn't verify this copy's signature. Download the new version from the release page instead.".into()
    })
}

fn check_bundle(bundle: &Path, version: &str) -> Result<(), String> {
    if plist_value(bundle, "CFBundleIdentifier")? != BUNDLE_ID {
        return Err("The update contains a different app, so it wasn't installed.".into());
    }
    if plist_value(bundle, "CFBundleShortVersionString")? != version {
        return Err("The update's version doesn't match its release, so it wasn't installed.".into());
    }
    verify_signer(bundle, DEVELOPER_ID).map_err(|error| {
        format!("Shanty couldn't verify the update's Developer ID signature, so it wasn't installed. {error}")
    })
}

fn find_app(root: &Path) -> Result<PathBuf, String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root).map_err(|error| error.to_string())?.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && path.extension().is_some_and(|ext| ext == "app")
            && plist_value(&path, "CFBundleIdentifier").is_ok_and(|id| id == BUNDLE_ID)
        {
            found.push(path);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        _ => Err("The update's disk image doesn't contain exactly one copy of Shanty.".into()),
    }
}

fn plist_value(bundle: &Path, key: &str) -> Result<String, String> {
    let value = output(
        Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", &format!("Print :{key}")])
            .arg(bundle.join("Contents/Info.plist")),
    )?;
    Ok(value.trim().to_owned())
}

/// A disk image attached where Finder won't show it, and detached however this ends.
struct Mount {
    point: PathBuf,
    _dir: TempDir,
}

impl Mount {
    fn attach(dmg: &Path) -> Result<Self, String> {
        let dir = TempDir::new()?;
        let point = dir.0.join("image");
        run(Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountpoint"])
            .arg(&point)
            .arg(dmg))
        .map_err(|error| format!("The update's disk image couldn't be opened. {error}"))?;
        Ok(Self { point, _dir: dir })
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        let detached = Command::new("/usr/bin/hdiutil").arg("detach").arg(&self.point).output();
        if !detached.is_ok_and(|output| output.status.success()) {
            let _ = Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(&self.point).output();
        }
    }
}

/// A private folder in the temporary folder, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        unique_dir(&std::env::temp_dir(), "shanty-update-").map(Self).map_err(|error| error.to_string())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn unique_dir(parent: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = parent.join(format!("{prefix}{name}"));
    fs::DirBuilder::new().mode(0o700).create(&path)?;
    Ok(path)
}

/// ship-shape downloads into a private folder of its own in the temporary folder.
fn remove_download(path: &Path) {
    if let Some(folder) = path.parent()
        && folder.parent() == Some(std::env::temp_dir().as_path())
        && folder.file_name().is_some_and(|name| name.to_string_lossy().starts_with("ship-shape-download-"))
    {
        let _ = fs::remove_dir_all(folder);
    }
}

/// A staged update that never went in, because Shanty was ended before it could start the swap,
/// is removed after a day. A folder holding both apps is a swap that failed halfway, and its
/// previous.app may be the only copy left, so it's never touched.
fn remove_stale_stages() {
    let Ok(bundle) = installed_bundle() else { return };
    let Some(parent) = bundle.parent() else { return };
    let Ok(entries) = fs::read_dir(parent) else { return };
    let day_ago = SystemTime::now() - Duration::from_secs(86_400);
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = entry.file_name().to_string_lossy().starts_with(STAGE_PREFIX)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && !path.join("previous.app").exists();
        let old = entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|time| time < day_ago);
        if ours && old {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn result_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Logs/Shanty/last-update.txt"))
}

fn run(command: &mut Command) -> Result<(), String> {
    output(command).map(|_| ())
}

fn output(command: &mut Command) -> Result<String, String> {
    let output = command.stdin(Stdio::null()).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn describe(error: &UpdateError) -> String {
    match error {
        UpdateError::Verification(_) => "The update's signature didn't match, so it wasn't installed.".into(),
        UpdateError::Http(code) => format!("The update server returned HTTP error {code}."),
        UpdateError::Network(detail) => format!("Couldn't reach the update server: {detail}"),
        UpdateError::Cancelled => String::new(),
        UpdateError::InvalidVersion(detail)
        | UpdateError::InvalidResponse(detail)
        | UpdateError::NoDownload(detail)
        | UpdateError::Io(detail) => detail.clone(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(path: &Path, identifier: &str, version: &str) {
        fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        fs::write(
            path.join("Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
                 <key>CFBundleExecutable</key><string>Shanty</string>\
                 <key>CFBundlePackageType</key><string>APPL</string>\
                 <key>CFBundleIdentifier</key><string>{identifier}</string>\
                 <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
            ),
        )
        .unwrap();
    }

    fn run_script(target: &Path, staging: &Path, pid: u32) -> String {
        run_script_with_open(target, staging, pid, "return 0")
    }

    fn run_script_with_open(target: &Path, staging: &Path, pid: u32, open: &str) -> String {
        let result = staging.with_extension("result");
        let script = format!("open_app() {{\n{open}\n}}\n{}", INSTALL_SCRIPT.replace("/usr/bin/open", "open_app"));
        Command::new("/bin/sh")
            .args(["-c", &script, "test"])
            .arg(pid.to_string())
            .arg(target)
            .arg(staging)
            .arg("9.9.9")
            .arg(&result)
            .status()
            .unwrap();
        fs::read_to_string(result).unwrap()
    }

    fn version_of(bundle: &Path) -> String {
        plist_value(bundle, "CFBundleShortVersionString").unwrap()
    }

    fn finished_pid() -> u32 {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    /// Give SHANTY_TEST_APP a legacy Shanty bundle, SHANTY_TEST_DMG a Developer ID image
    /// and SHANTY_TEST_VERSION its version number. Only a temporary copy is modified.
    #[test]
    #[ignore = "needs a Developer ID release and an old signed copy"]
    fn a_release_image_is_accepted_for_the_installed_copy() {
        let var = |name| std::env::var_os(name).map(PathBuf::from).unwrap();
        let (dmg, installed) = (var("SHANTY_TEST_DMG"), var("SHANTY_TEST_APP"));
        let version = std::env::var("SHANTY_TEST_VERSION").unwrap();
        verify_signer(&installed, LEGACY_SIGNER).unwrap();
        check_installed(&installed).unwrap();
        assert!(check_bundle(&installed, &version_of(&installed)).is_err());

        let root = TempDir::new().unwrap();
        let candidate = root.0.join("new.app");
        let mount = Mount::attach(&dmg).unwrap();
        let found = find_app(&mount.point).unwrap();
        run(Command::new("/usr/bin/ditto").arg(&found).arg(&candidate)).unwrap();
        drop(mount);
        check_bundle(&candidate, &version).unwrap();
        check_installed(&candidate).unwrap();
        assert!(verify_signer(&candidate, &DEVELOPER_ID.replace("2C88QC6Q3G", "ZZZZZZZZZZ")).is_err());
        assert!(verify_signer(&candidate, &DEVELOPER_ID.replace("6.1.13", "6.1.14")).is_err());

        let guide = candidate.join("Contents/Resources/guide.html");
        assert!(fs::symlink_metadata(&guide).unwrap().is_file());
        fs::write(guide, "changed").unwrap();
        assert!(check_bundle(&candidate, &version).is_err());
        assert!(check_installed(&candidate).is_err());
    }

    #[test]
    fn an_ad_hoc_signature_is_refused_even_with_the_right_identifier() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempDir::new().unwrap();
        let app = root.0.join("Shanty.app");
        bundle(&app, BUNDLE_ID, "9.9.9");
        let executable = app.join("Contents/MacOS/Shanty");
        fs::write(&executable, fs::read("/usr/bin/true").unwrap()).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        run(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-", "--identifier", BUNDLE_ID]).arg(&app))
            .unwrap();
        run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app)).unwrap();
        assert!(check_installed(&app).is_err());
        assert!(check_bundle(&app, "9.9.9").is_err());
    }

    #[test]
    fn the_image_must_contain_exactly_one_shanty_app() {
        let root = TempDir::new().unwrap();
        bundle(&root.0.join("Other.app"), "org.example.other", "1.0.0");
        assert!(find_app(&root.0).is_err());
        let app = root.0.join("Shanty.app");
        bundle(&app, BUNDLE_ID, "1.0.0");
        assert_eq!(find_app(&root.0).unwrap(), app);
        bundle(&root.0.join("Shanty2.app"), BUNDLE_ID, "1.0.1");
        assert!(find_app(&root.0).is_err());
    }

    #[test]
    fn script_swaps_the_apps_and_leaves_nothing_behind() {
        let root = TempDir::new().unwrap();
        let target = root.0.join("Shanty with spaces.app");
        bundle(&target, "org.shanty.player", "1.0.0");
        let staging = unique_dir(&root.0, STAGE_PREFIX).unwrap();
        bundle(&staging.join("new.app"), "org.shanty.player", "9.9.9");
        assert_eq!(run_script(&target, &staging, finished_pid()), "ok\n9.9.9\n");
        assert_eq!(version_of(&target), "9.9.9");
        assert!(!staging.exists());
    }

    #[test]
    fn failed_launch_restores_and_reopens_the_previous_version() {
        let root = TempDir::new().unwrap();
        let target = root.0.join("Shanty with spaces.app");
        bundle(&target, BUNDLE_ID, "1.0.0");
        let staging = unique_dir(&root.0, STAGE_PREFIX).unwrap();
        bundle(&staging.join("new.app"), BUNDLE_ID, "9.9.9");
        let open = r#"
            if [ ! -f "$result.first" ]; then
                [ -d "$old" ] && [ "$1" = "$target" ] || exit 2
                /bin/cp "$result" "$result.first"
                return 1
            fi
            [ "$1" = "$target" ] && [ -d "$target" ] || exit 2
            /bin/cp "$result" "$result.retry"
        "#;
        let result = run_script_with_open(&target, &staging, finished_pid(), open);
        assert_eq!(fs::read_to_string(staging.with_extension("result.first")).unwrap(), "ok\n9.9.9\n");
        assert!(result.starts_with("error\n") && result.contains("previous version was restored"), "{result}");
        assert_eq!(fs::read_to_string(staging.with_extension("result.retry")).unwrap(), result);
        assert_eq!(version_of(&target), "1.0.0");
        assert_eq!(version_of(&staging.join("new.app")), "9.9.9");
    }

    #[test]
    fn failed_launch_keeps_the_backup_if_the_recovery_path_is_occupied() {
        let root = TempDir::new().unwrap();
        let target = root.0.join("Shanty.app");
        bundle(&target, BUNDLE_ID, "1.0.0");
        let staging = unique_dir(&root.0, STAGE_PREFIX).unwrap();
        bundle(&staging.join("new.app"), BUNDLE_ID, "9.9.9");
        let open = r#"/bin/mkdir "$new" && return 1"#;
        let result = run_script_with_open(&target, &staging, finished_pid(), open);
        let backup = staging.join("previous.app");
        assert!(result.starts_with("error\n") && result.contains(&*backup.to_string_lossy()), "{result}");
        assert_eq!(version_of(&backup), "1.0.0");
        assert_eq!(version_of(&target), "9.9.9");
        assert_eq!(fs::read_dir(staging.join("new.app")).unwrap().count(), 0);
    }

    #[test]
    fn script_waits_for_shanty_to_quit() {
        let root = TempDir::new().unwrap();
        let target = root.0.join("Shanty.app");
        bundle(&target, "org.shanty.player", "1.0.0");
        let staging = unique_dir(&root.0, STAGE_PREFIX).unwrap();
        bundle(&staging.join("new.app"), "org.shanty.player", "9.9.9");
        let mut running = Command::new("/bin/sleep").arg("1").spawn().unwrap();
        let pid = running.id();
        // Reaped as soon as it ends, as launchd would; a zombie still answers kill -0.
        let reaper = thread::spawn(move || running.wait().unwrap());
        assert_eq!(run_script(&target, &staging, pid), "ok\n9.9.9\n");
        assert!(reaper.is_finished(), "the swap waited for the app to quit");
        reaper.join().unwrap();
    }

    #[test]
    fn script_keeps_the_installed_app_when_the_new_one_is_missing() {
        let root = TempDir::new().unwrap();
        let target = root.0.join("Shanty.app");
        bundle(&target, "org.shanty.player", "1.0.0");
        let staging = unique_dir(&root.0, STAGE_PREFIX).unwrap();
        let result = run_script(&target, &staging, finished_pid());
        assert!(result.starts_with("error\n") && result.contains("previous version was kept"), "{result}");
        assert_eq!(version_of(&target), "1.0.0");
        assert!(!staging.exists());
    }

    #[test]
    fn an_update_for_another_app_or_version_is_refused() {
        let root = TempDir::new().unwrap();
        let app = root.0.join("Shanty.app");
        bundle(&app, "org.example.other", "9.9.9");
        let error = check_bundle(&app, "9.9.9").unwrap_err();
        assert!(error.contains("different app"), "{error}");
        bundle(&app, "org.shanty.player", "9.9.8");
        let error = check_bundle(&app, "9.9.9").unwrap_err();
        assert!(error.contains("version"), "{error}");
    }

    #[test]
    fn an_unsigned_update_is_refused() {
        let root = TempDir::new().unwrap();
        let app = root.0.join("Shanty.app");
        bundle(&app, "org.shanty.player", "9.9.9");
        let error = check_bundle(&app, "9.9.9").unwrap_err();
        assert!(error.contains("signature"), "{error}");
    }
}
