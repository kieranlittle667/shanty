//! A stream that can be read while it downloads.

use std::{
    collections::VecDeque,
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use symphonia::core::io::MediaSource;

/// The most one song may take up in memory.
const MAX_FILE: usize = 768 * 1024 * 1024;
/// How far a live stream's download runs ahead of playback.
const LIVE_AHEAD: usize = 2 * 1024 * 1024;
/// How much of a live stream's past is kept, so format detection can step back.
const LIVE_BEHIND: usize = 256 * 1024;

#[derive(Default)]
struct State {
    data: VecDeque<u8>,
    /// The stream position of `data[0]`, which only moves for live streams.
    start: u64,
    /// The reader's position.
    position: u64,
    done: bool,
    failed: bool,
    cancelled: bool,
    /// Readers that have been replaced and not yet dropped.
    replaced: usize,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Set once format detection is over, since detection must not seek to the end of a file that
    /// is still downloading.
    seekable: AtomicBool,
    length: Option<u64>,
    live: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(guard).unwrap_or_else(PoisonError::into_inner)
    }
}

/// The reading end.
pub struct Buffer(Arc<Shared>);

/// Stops the download and wakes a blocked reader.
#[derive(Clone)]
pub struct Control(Arc<Shared>);

impl Control {
    pub fn cancel(&self) {
        self.0.lock().cancelled = true;
        self.0.changed.notify_all();
    }

    pub fn set_seekable(&self) {
        if self.0.length.is_some() && !self.0.live {
            self.0.seekable.store(true, Ordering::Release);
        }
    }

    /// Whether this is an MP4 file, once enough of it has arrived to tell. Its index may be at the
    /// end, so it can only be opened by seeking.
    pub fn is_mp4(&self) -> bool {
        let mut state = self.0.lock();
        while state.data.len() < 8 && !state.done && !state.cancelled {
            state = self.0.wait(state);
        }
        state.start == 0 && state.data.range(..state.data.len().min(8)).skip(4).eq(b"ftyp")
    }

    /// Another reader, from the start. Not for a live stream, whose past isn't kept, and only for
    /// when the one before is finished with.
    pub fn reread(&self) -> Buffer {
        let mut state = self.0.lock();
        state.position = 0;
        state.replaced += 1;
        if !state.done || state.failed {
            // Detection starts over, and still mustn't look for the end.
            self.0.seekable.store(false, Ordering::Release);
        }
        drop(state);
        Buffer(Arc::clone(&self.0))
    }

    /// Whether all of it has arrived.
    pub fn complete(&self) -> bool {
        let state = self.0.lock();
        state.done && !state.failed
    }

    /// Whether the download broke off, rather than finished.
    pub fn failed(&self) -> bool {
        self.0.lock().failed
    }
}

/// Starts downloading `source` on its own thread.
pub fn start(mut source: Box<dyn Read + Send>, length: Option<u64>, live: bool) -> (Buffer, Control) {
    let shared = Arc::new(Shared {
        state: Mutex::default(),
        changed: Condvar::new(),
        seekable: AtomicBool::new(false),
        length,
        live,
    });
    let filling = Arc::clone(&shared);
    let spawned = thread::Builder::new().name("download".into()).spawn(move || {
        let mut chunk = vec![0u8; 32 * 1024];
        loop {
            let result = source.read(&mut chunk);
            let mut state = filling.lock();
            if state.cancelled {
                break;
            }
            match result {
                Ok(0) => {
                    // A connection that dropped early looks like an end unless the length is known.
                    state.failed = filling.length.is_some_and(|l| (state.data.len() as u64) < l);
                    state.done = true;
                }
                Ok(read) => {
                    state.data.extend(&chunk[..read]);
                    if filling.live {
                        while !state.cancelled
                            && state.start + state.data.len() as u64 > state.position + LIVE_AHEAD as u64
                        {
                            state = filling.wait(state);
                        }
                        let behind = state.position.saturating_sub(state.start) as usize;
                        if behind > LIVE_BEHIND * 2 {
                            let drop = behind - LIVE_BEHIND;
                            state.data.drain(..drop);
                            state.start += drop as u64;
                        }
                    } else if state.data.len() > MAX_FILE {
                        state.failed = true;
                        state.done = true;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    state.failed = true;
                    state.done = true;
                }
            }
            let done = state.done;
            drop(state);
            filling.changed.notify_all();
            if done {
                break;
            }
        }
    });
    if spawned.is_err() {
        let mut state = shared.lock();
        state.done = true;
        state.failed = true;
    }
    (Buffer(Arc::clone(&shared)), Control(shared))
}

impl Read for Buffer {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let shared = &self.0;
        let mut state = shared.lock();
        loop {
            if state.cancelled {
                return Err(io::Error::other("cancelled"));
            }
            let offset =
                state.position.checked_sub(state.start).ok_or_else(|| io::Error::other("position no longer held"))?
                    as usize;
            if offset < state.data.len() {
                let count = out.len().min(state.data.len() - offset);
                for (to, from) in out.iter_mut().zip(state.data.range(offset..offset + count)) {
                    *to = *from;
                }
                state.position += count as u64;
                drop(state);
                shared.changed.notify_all();
                return Ok(count);
            }
            if state.done {
                return Ok(0);
            }
            state = shared.wait(state);
        }
    }
}

impl Seek for Buffer {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let mut state = self.0.lock();
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => state.position.checked_add_signed(n),
            SeekFrom::End(n) => self.0.length.and_then(|l| l.checked_add_signed(n)),
        }
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        if target < state.start {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        }
        // Reading from past what has arrived waits for it.
        state.position = target;
        Ok(target)
    }
}

impl MediaSource for Buffer {
    fn is_seekable(&self) -> bool {
        self.0.seekable.load(Ordering::Acquire)
    }

    fn byte_len(&self) -> Option<u64> {
        // Reporting a length makes format detection look at the end of the file.
        self.is_seekable().then_some(self.0.length).flatten()
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        // Only the last reader's going stops the download.
        if state.replaced > 0 {
            state.replaced -= 1;
            return;
        }
        drop(state);
        Control(Arc::clone(&self.0)).cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_seeks_within_a_download() {
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let (mut buffer, control) = start(Box::new(io::Cursor::new(data.clone())), Some(data.len() as u64), false);
        assert!(!buffer.is_seekable());
        control.set_seekable();
        assert!(buffer.is_seekable());
        buffer.seek(SeekFrom::End(-10)).unwrap();
        let mut tail = Vec::new();
        buffer.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, data[data.len() - 10..]);
        assert!(!control.failed());
    }

    #[test]
    fn a_short_download_is_a_failure() {
        let (mut buffer, control) = start(Box::new(io::Cursor::new(vec![0u8; 10])), Some(20), false);
        let mut all = Vec::new();
        buffer.read_to_end(&mut all).unwrap();
        assert!(control.failed());
    }

    #[test]
    fn live_streams_forget_the_past() {
        let (mut buffer, _control) = start(Box::new(io::repeat(7).take(8 * 1024 * 1024)), None, true);
        let mut chunk = vec![0u8; 64 * 1024];
        let mut total = 0;
        loop {
            let read = buffer.read(&mut chunk).unwrap();
            if read == 0 {
                break;
            }
            total += read;
        }
        assert_eq!(total, 8 * 1024 * 1024);
        assert!(buffer.0.lock().data.len() < 4 * 1024 * 1024);
    }
}
