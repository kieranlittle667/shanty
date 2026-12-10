//! Airfoil reads titles from other programs, and controls them, with a pair of AppleScripts for
//! each. Shanty writes its own, which read a file it keeps of what is playing and run Shanty with
//! a command.

use std::{env, fs, io, path::Path};

/// Airfoil finds scripts by the program's bundle identifier.
const ID: &str = "org.shanty.player";
const NOW_PLAYING: &str = "now-playing.txt";

/// Text as an AppleScript string.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn titles_script(file: &Path) -> String {
    format!(
        "try\n\
         \tset t to paragraphs of (read (POSIX file {}) as \u{ab}class utf8\u{bb})\n\
         \treturn {{item 1 of t, item 2 of t, item 3 of t, (item 4 of t) as integer, missing value}}\n\
         on error\n\
         \treturn {{}}\n\
         end try\n",
        quoted(&file.to_string_lossy())
    )
}

fn remote_script(program: &Path) -> String {
    let program = quoted(&program.to_string_lossy());
    let handlers = [
        ("play", "--play-pause"),
        ("pause", "--play-pause"),
        ("stop", "--stop"),
        ("next_item", "--next"),
        ("previous_item", "--previous"),
        ("restart_item", "--previous"),
        ("volume_up", "--volume-up"),
        ("volume_down", "--volume-down"),
        ("begin_seek_backward", ""),
        ("begin_seek_forward", ""),
        ("end_seek", ""),
        ("mute", ""),
        ("shuffle", ""),
        ("other", ""),
    ];
    handlers
        .iter()
        .map(|(name, option)| {
            let body = if option.is_empty() {
                String::new()
            } else {
                format!("\tdo shell script quoted form of {program} & \" {option}\"\n")
            };
            format!("on remote_{name}()\n{body}end remote_{name}\n")
        })
        .collect()
}

/// Gives Airfoil the scripts, if Airfoil is used here.
pub fn install(dir: &Path) {
    let Some(home) = env::var_os("HOME") else { return };
    let airfoil = Path::new(&home).join("Library/Application Support/Airfoil");
    let Ok(program) = env::current_exe() else { return };
    if !airfoil.is_dir() {
        return;
    }
    let scripts = [
        ("TrackTitles", format!("{ID}.scpt"), titles_script(&dir.join(NOW_PLAYING))),
        ("RemoteControl", format!("dacp.{ID}.scpt"), remote_script(&program)),
    ];
    for (folder, name, script) in scripts {
        let folder = airfoil.join(folder);
        let written = fs::create_dir_all(&folder).and_then(|()| fs::write(folder.join(name), script));
        if let Err(error) = written {
            tracing::warn!(%error, "couldn't add Shanty's scripts to Airfoil");
        }
    }
}

/// Notes what is playing, for the titles script: the title, artist, album and length in seconds.
/// Nothing playing removes the note.
pub fn note(dir: &Path, [title, artist, album]: &[String; 3], seconds: u64) {
    let file = dir.join(NOW_PLAYING);
    let written = if title.is_empty() {
        match fs::remove_file(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    } else {
        fs::write(file, format!("{title}\n{artist}\n{album}\n{seconds}\n"))
    };
    if let Err(error) = written {
        tracing::debug!(%error, "couldn't note what is playing");
    }
}
