//! Airfoil reads titles from other programs, and controls them, with a pair of AppleScripts for
//! each. Shanty writes its own, which read a file it keeps of what is playing and run Shanty with
//! a command.

use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use shanty_api::Subsonic;

/// Airfoil finds scripts by the program's bundle identifier.
const ID: &str = "org.shanty.player";
const NOW_PLAYING: &str = "now-playing.txt";

// The cover takes at most these three files, each written over for the next song.
const COVER: &str = "cover.tiff";
const COVER_DOWNLOAD: &str = "cover.download";
const COVER_NEW: &str = "cover.new.tiff";
/// The widest and tallest a cover is kept, which makes it about 1.5 MB at most.
const COVER_PIXELS: u32 = 600;
/// The most that is accepted from the server for a cover.
const MAX_DOWNLOAD: u64 = 10 * 1024 * 1024;

/// Text as an AppleScript string.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn titles_script(dir: &Path) -> String {
    let file = |name: &str| quoted(&dir.join(name).to_string_lossy());
    format!(
        "set cover to missing value\n\
         try\n\
         \tset cover to read (POSIX file {}) as \u{ab}class TIFF\u{bb}\n\
         end try\n\
         try\n\
         \tset t to paragraphs of (read (POSIX file {}) as \u{ab}class utf8\u{bb})\n\
         \treturn {{item 1 of t, item 2 of t, item 3 of t, (item 4 of t) as integer, cover}}\n\
         on error\n\
         \treturn {{}}\n\
         end try\n",
        file(COVER),
        file(NOW_PLAYING)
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

/// Gives Airfoil the scripts, if Airfoil is used here, which is what is returned.
pub fn install(dir: &Path) -> bool {
    // Left by a run that didn't close properly.
    remove_covers(dir);
    let Some(home) = env::var_os("HOME") else { return false };
    let airfoil = Path::new(&home).join("Library/Application Support/Airfoil");
    let Ok(program) = env::current_exe() else { return false };
    if !airfoil.is_dir() {
        return false;
    }
    let scripts = [
        ("TrackTitles", format!("{ID}.scpt"), titles_script(dir)),
        ("RemoteControl", format!("dacp.{ID}.scpt"), remote_script(&program)),
    ];
    for (folder, name, script) in scripts {
        let folder = airfoil.join(folder);
        let written = fs::create_dir_all(&folder).and_then(|()| fs::write(folder.join(name), script));
        if let Err(error) = written {
            tracing::warn!(%error, "couldn't add Shanty's scripts to Airfoil");
        }
    }
    true
}

fn remove_covers(dir: &Path) {
    for name in [COVER, COVER_DOWNLOAD, COVER_NEW] {
        let _ = fs::remove_file(dir.join(name));
    }
}

type Wanted = (Arc<Subsonic>, String);

/// Keeps the cover of the song playing where the titles script can read it.
pub struct Cover {
    dir: PathBuf,
    id: String,
    wanted: Sender<Wanted>,
}

impl Cover {
    pub fn new(dir: &Path) -> Self {
        let (wanted, asked) = mpsc::channel();
        let folder = dir.to_owned();
        if thread::Builder::new().name("cover".into()).spawn(move || fetch(&folder, &asked)).is_err() {
            tracing::debug!("couldn't start fetching covers");
        }
        Self { dir: dir.to_owned(), id: String::new(), wanted }
    }

    /// Changes to the cover `id`, or to none.
    pub fn show(&mut self, api: Option<&Arc<Subsonic>>, id: &str) {
        if self.id == id {
            return;
        }
        id.clone_into(&mut self.id);
        // The last song's cover mustn't be shown with this one.
        let _ = fs::remove_file(self.dir.join(COVER));
        if let (Some(api), false) = (api, id.is_empty()) {
            let _ = self.wanted.send((Arc::clone(api), id.to_owned()));
        }
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        remove_covers(&self.dir);
    }
}

/// Fetches covers one at a time, skipping to the newest asked for.
fn fetch(dir: &Path, asked: &Receiver<Wanted>) {
    let mut next = None;
    while let Some((api, id)) = next.take().or_else(|| asked.recv().ok()) {
        if let Some(newer) = asked.try_iter().last() {
            next = Some(newer);
            continue;
        }
        let made = save(dir, &api, &id);
        // A song skipped past while this was fetched doesn't want it.
        next = asked.try_iter().last();
        match made {
            Ok(()) if next.is_none() => {
                let _ = fs::rename(dir.join(COVER_NEW), dir.join(COVER));
            }
            Ok(()) => {}
            Err(error) => tracing::debug!(%error, "couldn't fetch the cover"),
        }
        let _ = fs::remove_file(dir.join(COVER_DOWNLOAD));
        let _ = fs::remove_file(dir.join(COVER_NEW));
    }
}

/// Downloads a cover and turns it into the TIFF Airfoil expects.
fn save(dir: &Path, api: &Subsonic, id: &str) -> io::Result<()> {
    let media = api.get_cover_art(id, Some(COVER_PIXELS)).map_err(io::Error::other)?;
    let download = dir.join(COVER_DOWNLOAD);
    let copied = io::copy(&mut media.reader.take(MAX_DOWNLOAD + 1), &mut fs::File::create(&download)?)?;
    if copied > MAX_DOWNLOAD {
        return Err(io::Error::other("the cover is too big"));
    }
    // The system's image tool, which also holds a server to the size asked for.
    let converted = Command::new("/usr/bin/sips")
        .args(["-s", "format", "tiff", "-Z", &COVER_PIXELS.to_string()])
        .arg(&download)
        .arg("--out")
        .arg(dir.join(COVER_NEW))
        .output()?;
    converted.status.success().then_some(()).ok_or_else(|| io::Error::other("couldn't convert the cover"))
}

/// Text on one line. The titles script reads the note a line at a time, so a title holding a line
/// break would push the length out of place and lose the whole note.
fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c }).collect()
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
        let (title, artist, album) = (one_line(title), one_line(artist), one_line(album));
        fs::write(file, format!("{title}\n{artist}\n{album}\n{seconds}\n"))
    };
    if let Err(error) = written {
        tracing::debug!(%error, "couldn't note what is playing");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_of_the_note_keeps_to_its_line() {
        let dir = env::temp_dir().join(format!("shanty-airfoil-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let playing = ["Two\nLines".to_owned(), "A\r\nB".to_owned(), "C\u{2028}D".to_owned()];
        note(&dir, &playing, 200);
        let written = fs::read_to_string(dir.join(NOW_PLAYING)).unwrap();
        assert_eq!(written, "Two Lines\nA  B\nC D\n200\n");
        fs::remove_dir_all(dir).unwrap();
    }
}
