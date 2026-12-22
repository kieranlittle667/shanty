//! Saving downloads. Names come from the server, so none of them is trusted.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// The biggest download accepted.
const MAX_DOWNLOAD: u64 = 16 * 1024 * 1024 * 1024;
const MAX_NAME_BYTES: usize = 180;

const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Whether a character would reorder text around it, which can disguise a file's extension.
fn is_direction_control(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Turns any text into one safe file name, never a path.
pub fn safe_file_name(name: &str) -> String {
    safe_name_within(name, MAX_NAME_BYTES)
}

/// [`safe_file_name`], in at most `limit` bytes.
fn safe_name_within(name: &str, limit: usize) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && !is_direction_control(*c))
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect();
    // Leading dots hide files; Windows drops trailing dots and spaces.
    let mut result = cleaned.trim_matches(|c| c == '.' || c == ' ').to_owned();
    let first = result.split('.').next().unwrap_or_default().trim().to_ascii_lowercase();
    if RESERVED.contains(&first.as_str()) {
        result.insert(0, '_');
    }
    if result.len() > limit {
        let (stem, extension) = split_extension(&result);
        let keep = limit.saturating_sub(extension.len());
        let mut end = keep.min(stem.len());
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        result = format!("{}{extension}", stem[..end].trim_end_matches(['.', ' ']));
    }
    if result.is_empty() { "download".into() } else { result }
}

/// Endings of files that are only ever played or shown.
const MEDIA: [&str; 28] = [
    "aac", "aif", "aiff", "ape", "avi", "dff", "dsf", "flac", "m4a", "m4b", "m4v", "mka", "mkv", "mov", "mp2", "mp3",
    "mp4", "mpc", "oga", "ogg", "ogv", "opus", "shn", "wav", "webm", "wma", "wv", "tta",
];

/// A safe name for downloaded music. A server that names a "song" `setup.exe` gets
/// `setup.exe.download`, which nothing will run.
pub fn safe_media_name(name: &str) -> String {
    let safe = safe_file_name(name);
    let known = safe.rsplit_once('.').is_some_and(|(_, ext)| MEDIA.contains(&ext.to_ascii_lowercase().as_str()));
    if known {
        return safe;
    }
    // Shortened first, so that the ending is never what is cut off.
    const ENDING: &str = ".download";
    format!("{}{ENDING}", safe_name_within(name, MAX_NAME_BYTES - ENDING.len()))
}

/// Splits `name.ext` into `name` and `.ext`. Long or odd extensions don't count.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= 8 => name.split_at(at),
        _ => (name, ""),
    }
}

/// Makes a new file in `dir`, adding " (2)" and so on rather than replace one.
fn create_new(dir: &Path, name: &str) -> io::Result<(File, PathBuf)> {
    let name = safe_file_name(name);
    let (stem, extension) = split_extension(&name);
    for attempt in 1..1000 {
        let candidate = if attempt == 1 { name.clone() } else { format!("{stem} ({attempt}){extension}") };
        let path = dir.join(candidate);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// Copies `reader` into a new file in `dir`. A failed or cancelled download leaves nothing behind.
pub fn save_download(
    dir: &Path,
    name: &str,
    mut reader: impl Read,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let (mut file, path) = create_new(dir, name)?;
    let mut copy = || -> io::Result<()> {
        let mut buffer = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                return file.flush();
            }
            total += read as u64;
            if total > MAX_DOWNLOAD {
                return Err(io::Error::from(io::ErrorKind::FileTooLarge));
            }
            file.write_all(&buffer[..read])?;
            progress(total);
        }
    };
    match copy() {
        Ok(()) => Ok(path),
        Err(error) => {
            drop(file);
            if let Err(e) = fs::remove_file(&path) {
                tracing::warn!(error = %e, "couldn't remove an unfinished download");
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_leave_the_folder_or_hit_devices() {
        for bad in ["../../etc/passwd", "..\\..\\x", "C:\\Windows\\a.exe", "/abs", "..", "", "a\u{202e}gpj.exe"] {
            let name = safe_file_name(bad);
            assert!(!name.contains(['/', '\\', ':', '\u{202e}']), "{bad} -> {name}");
            assert!(!name.starts_with('.') && !name.is_empty(), "{bad} -> {name}");
        }
        assert_eq!(safe_file_name("con.mp3"), "_con.mp3");
        assert_eq!(safe_file_name("NUL"), "_NUL");
        assert_eq!(safe_file_name("song. "), "song");
        let long = format!("{}.flac", "é".repeat(300));
        let short = safe_file_name(&long);
        assert!(short.len() <= MAX_NAME_BYTES && short.ends_with(".flac"));
    }

    #[test]
    fn only_media_keeps_its_ending() {
        assert_eq!(safe_media_name("01 Song.FLAC"), "01 Song.FLAC");
        for bad in ["setup.exe", "a.mp3.lnk", "run.bat", "noending", "x.hta"] {
            assert!(safe_media_name(bad).ends_with(".download"), "{bad}");
        }
        for length in 160..200 {
            for ending in [".exe", ".mp3.lnk", ".exe .", ""] {
                let name = safe_media_name(&format!("{}{ending}", "a".repeat(length)));
                assert!(name.ends_with(".download"), "{length} {ending}: {name}");
                assert!(name.len() <= MAX_NAME_BYTES, "{length} {ending}: {name}");
            }
        }
    }

    #[test]
    fn downloads_never_overwrite_and_clean_up_when_cancelled() {
        let dir = std::env::temp_dir().join(format!("shanty-dl-{}", crate::config::new_id()));
        let go = AtomicBool::new(false);
        let first = save_download(&dir, "a.txt", &b"one"[..], &go, |_| {}).unwrap();
        let second = save_download(&dir, "a.txt", &b"two"[..], &go, |_| {}).unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"one");
        assert_eq!(second.file_name().unwrap(), "a (2).txt");
        let stop = AtomicBool::new(true);
        assert!(save_download(&dir, "b.txt", &b"x"[..], &stop, |_| {}).is_err());
        assert!(!dir.join("b.txt").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
