//! Shanty: a screen reader first, keyboard driven player for Navidrome and OpenSubsonic servers.

// No console window behind the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod admin;
#[cfg(target_os = "macos")]
mod airfoil;
mod app;
mod commands;
mod dialogs;
mod folders;
mod help;
mod items;
#[cfg(target_os = "macos")]
mod mac_list;
#[cfg(target_os = "macos")]
mod mac_update;
mod media;
mod playback;
mod prefs;
mod servers;
mod source;
mod tasks;
mod text;
mod update;
mod views;

use doorbell::Ring;
use homeport::Homeport;
use logkeeper::Logkeeper;
use shanty_core::config::Settings;
use wx_utils::post_to_ui;
use wxdragon::prelude::*;

fn main() {
    // One copy at a time: a second start brings the first forward, or tells it what to do.
    let commands: Vec<String> = std::env::args().skip(1).filter(|a| media::OPTIONS.contains(&a.as_str())).collect();
    // The copies find each other through the temporary folder, which a remote login isn't told.
    #[cfg(target_os = "macos")]
    if !commands.is_empty() && std::env::var_os("TMPDIR").is_none() {
        rerun_with_temp_dir(&commands);
        return;
    }
    let door = match doorbell::ring("shanty", &commands) {
        Ok(Ring::Delivered) => return,
        // Nothing is running to be told.
        Ok(Ring::First(_)) if !commands.is_empty() => return,
        Ok(Ring::First(door)) => Some(door),
        Err(_) => None,
    };
    let dir = match Homeport::new("Shanty").with_config_override("SHANTY_CONFIG_DIR").create_config_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("Shanty can't create its settings folder: {error}");
            std::process::exit(1);
        }
    };
    let (settings, unread) = match Settings::load(&dir) {
        Ok(settings) => (settings, None),
        Err(unread) => (Settings::default(), Some(unread)),
    };
    #[cfg(target_os = "macos")]
    let airfoil_dir = dir.clone();
    let _log = Logkeeper::new(&dir, "shanty")
        .with_crates(["shanty", "shanty_core", "shanty_api", "shanty_upnp"])
        .init(prefs::log_level(&settings.log_level));
    if let Some(unread) = &unread {
        tracing::error!(why = unread.why, "couldn't read the settings");
    }

    let started = wxdragon::main(move |_| {
        let window = app::App::open(settings, unread, dir);
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut media = media::Media::new(window.frame.get_handle().cast());
        #[cfg(target_os = "macos")]
        if let Some(media) = &mut media {
            media.use_airfoil(airfoil_dir);
        }
        window.state.borrow_mut().media = media;
        window.start_timer();
        media::apply_hotkeys(&window);
        update::at_startup(&window);
        if let Some(door) = door {
            door.listen(|message| {
                if !message.is_empty() {
                    for option in &message {
                        media::remote(option);
                    }
                    return;
                }
                post_to_ui(|| {
                    app::with_app(|app| {
                        app.frame.iconize(false);
                        app.frame.raise();
                    });
                });
            });
        }
        if window.state.borrow().unread.is_some() {
            // Once the window is up, so that it is read out.
            post_to_ui(|| app::with_app(|app| app.explain_unread()));
        } else if window.state.borrow().settings.servers.is_empty() {
            window.say(&format!("Welcome to Shanty. Press {} Shift N to add your server.", app::COMMAND));
        } else {
            window.connect();
        }
    });
    if let Err(error) = started {
        tracing::error!(%error, "couldn't start the interface");
        std::process::exit(1);
    }
}

/// Starts again knowing where the user's temporary folder is.
#[cfg(target_os = "macos")]
fn rerun_with_temp_dir(commands: &[String]) {
    use std::process::Command;
    let Ok(found) = Command::new("getconf").arg("DARWIN_USER_TEMP_DIR").output() else { return };
    let folder = String::from_utf8_lossy(&found.stdout);
    let Ok(program) = std::env::current_exe() else { return };
    if !folder.trim().is_empty() {
        let _ = Command::new(program).args(commands).env("TMPDIR", folder.trim()).status();
    }
}
