//! The user guide, the settings folder and the About box.

use std::{process::Command, rc::Rc};

use wx_utils::AboutBoxBuilder;

use crate::app::App;

/// Built from `docs/guide.md`, so the guide is always the one for this version.
const GUIDE: &str = include_str!(concat!(env!("OUT_DIR"), "/guide.html"));

/// Opens a file or folder of ours with whatever the system uses for it.
fn open_path(app: &App, path: &std::path::Path) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    // The path is passed as one argument; no shell is involved.
    if let Err(error) = Command::new(program).arg(path).spawn() {
        app.alert(&format!("Couldn't open {}: {error}", path.display()));
    }
}

pub fn show_guide(app: &Rc<App>) {
    let path = app.state.borrow().dir.join("guide.html");
    match std::fs::write(&path, GUIDE) {
        Ok(()) => open_path(app, &path),
        Err(error) => app.alert(&format!("Couldn't write the guide: {error}")),
    }
}

pub fn open_folder(app: &Rc<App>) {
    let dir = app.state.borrow().dir.clone();
    open_path(app, &dir);
}

/// The version, with the commit for a build that isn't a release.
fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match (env!("SHANTY_IS_DEV"), env!("SHANTY_SHORT_HASH")) {
        ("1", hash) if !hash.is_empty() && hash != "unknown" => format!("{version} ({hash})"),
        _ => version.to_owned(),
    }
}

pub fn about(app: &Rc<App>) {
    AboutBoxBuilder::new(&app.frame)
        .name("Shanty")
        .version(version())
        .description(
            "A screen reader first player for Navidrome and OpenSubsonic servers. \
             Written with substantial help from an AI model.",
        )
        .copyright("Copyright 2026 the Shanty contributors")
        .licence("MIT licence")
        .show();
}
