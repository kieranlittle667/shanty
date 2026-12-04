//! The play queue: what's in it, what's playing, and what comes next with shuffle and repeat.

use serde::{Deserialize, Serialize};
use shanty_api::models::Song;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    /// Unique within this queue, so the same song twice stays two rows.
    pub key: u64,
    pub song: Song,
    /// Where this entry falls when shuffle is on.
    rank: u64,
}

#[derive(Debug, Default)]
pub struct Queue {
    entries: Vec<Entry>,
    current: Option<u64>,
    shuffle: bool,
    pub repeat: Repeat,
    next_key: u64,
}

fn random() -> u64 {
    let mut bytes = [0u8; 8];
    // Without randomness shuffle merely keeps the order.
    let _ = getrandom::fill(&mut bytes);
    u64::from_le_bytes(bytes)
}

impl Queue {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current.and_then(|key| self.index_of(key))
    }

    pub fn current(&self) -> Option<&Entry> {
        self.current_index().map(|i| &self.entries[i])
    }

    pub fn index_of(&self, key: u64) -> Option<usize> {
        self.entries.iter().position(|e| e.key == key)
    }

    pub fn song_ids(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.song.id.clone()).collect()
    }

    fn make(&mut self, song: Song) -> Entry {
        self.next_key += 1;
        Entry { key: self.next_key, song, rank: random() }
    }

    /// Replaces the queue. `start` is the entry to play; with shuffle on and no start given, a
    /// random one. Returns its key.
    pub fn replace(&mut self, songs: Vec<Song>, start: Option<usize>) -> Option<u64> {
        let entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        self.entries = entries;
        self.current = match start {
            Some(index) => {
                let key = self.entries.get(index).map(|e| e.key);
                if let Some(entry) = self.entries.get_mut(index) {
                    // The chosen song starts the shuffled order, so all the others still follow.
                    entry.rank = 0;
                }
                key
            }
            None => self.order().first().copied(),
        };
        self.current
    }

    pub fn add(&mut self, songs: Vec<Song>) {
        let entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        self.entries.extend(entries);
    }

    /// Puts songs straight after the current one, in both orders.
    pub fn play_next(&mut self, songs: Vec<Song>) {
        let at = self.current_index().map_or(0, |i| i + 1);
        let after = self.current().map_or(0, |e| e.rank);
        let mut entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        // Ranks just above the current entry's, in order, put them next when shuffled too.
        for (offset, entry) in (1u64..).zip(entries.iter_mut()) {
            entry.rank = after.saturating_add(offset);
        }
        self.entries.splice(at..at, entries);
    }

    /// Removes an entry. If it was current, the following one becomes current.
    pub fn remove(&mut self, key: u64) {
        let Some(index) = self.index_of(key) else {
            return;
        };
        if self.current == Some(key) {
            self.current = self.step(1, false).filter(|k| *k != key);
        }
        self.entries.remove(index);
    }

    /// Moves an entry up (negative) or down. Returns whether it moved.
    pub fn move_by(&mut self, key: u64, by: isize) -> bool {
        let Some(from) = self.index_of(key) else {
            return false;
        };
        let to = from.saturating_add_signed(by).min(self.entries.len() - 1);
        if to == from {
            return false;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
    }

    pub fn select(&mut self, key: u64) -> bool {
        let found = self.index_of(key).is_some();
        if found {
            self.current = Some(key);
        }
        found
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on && !self.shuffle {
            for entry in &mut self.entries {
                entry.rank = random().max(1);
            }
            let current = self.current;
            if let Some(entry) = self.entries.iter_mut().find(|e| Some(e.key) == current) {
                entry.rank = 0;
            }
        }
        self.shuffle = on;
    }

    /// Keys in the order they'll play.
    fn order(&self) -> Vec<u64> {
        let mut entries: Vec<&Entry> = self.entries.iter().collect();
        if self.shuffle {
            entries.sort_by_key(|e| (e.rank, e.key));
        }
        entries.iter().map(|e| e.key).collect()
    }

    fn step(&self, by: isize, wrap: bool) -> Option<u64> {
        let order = self.order();
        if order.is_empty() {
            return None;
        }
        let Some(at) = self.current.and_then(|c| order.iter().position(|k| *k == c)) else {
            return order.first().copied();
        };
        let to = at as isize + by;
        let len = order.len() as isize;
        if (0..len).contains(&to) {
            Some(order[to as usize])
        } else if wrap {
            Some(order[to.rem_euclid(len) as usize])
        } else {
            None
        }
    }

    /// What follows when a song ends by itself, without moving to it.
    pub fn upcoming(&self) -> Option<u64> {
        match self.repeat {
            Repeat::One => self.current,
            Repeat::All => self.step(1, true),
            Repeat::Off => self.step(1, false),
        }
    }

    /// The user asking for the next or previous song, which ignores repeat-one.
    pub fn skip(&mut self, forwards: bool) -> Option<u64> {
        let key = self.step(if forwards { 1 } else { -1 }, self.repeat != Repeat::Off)?;
        self.current = Some(key);
        Some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(names: &[&str]) -> Vec<Song> {
        names.iter().map(|n| Song { id: (*n).into(), title: (*n).into(), ..Song::default() }).collect()
    }

    fn current(q: &Queue) -> &str {
        &q.current().unwrap().song.id
    }

    #[test]
    fn plays_through_and_stops_or_wraps() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b"]), Some(0));
        assert!(q.skip(true).is_some());
        assert_eq!(current(&q), "b");
        assert_eq!(q.upcoming(), None);
        assert_eq!(q.skip(true), None);
        assert_eq!(current(&q), "b");
        q.repeat = Repeat::All;
        q.skip(true);
        assert_eq!(current(&q), "a");
        q.repeat = Repeat::One;
        assert_eq!(q.upcoming(), q.current);
    }

    #[test]
    fn shuffle_plays_every_song_once_starting_with_the_chosen_one() {
        let mut q = Queue::default();
        q.set_shuffle(true);
        q.replace(songs(&["a", "b", "c", "d", "e"]), Some(2));
        let mut seen = vec![current(&q).to_owned()];
        while q.skip(true).is_some() {
            seen.push(current(&q).to_owned());
        }
        assert_eq!(seen[0], "c");
        seen.sort();
        assert_eq!(seen, ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn play_next_comes_next_and_removing_current_moves_on() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b"]), Some(0));
        q.play_next(songs(&["x", "y"]));
        assert_eq!(q.song_ids(), ["a", "x", "y", "b"]);
        let key = q.current().unwrap().key;
        q.remove(key);
        assert_eq!(current(&q), "x");
        assert!(q.move_by(q.entries()[0].key, 1));
        assert_eq!(q.song_ids(), ["y", "x", "b"]);
        assert!(!q.move_by(q.entries()[2].key, 5));
    }

    #[test]
    fn the_same_song_twice_is_two_entries() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "a"]), Some(0));
        assert_ne!(q.entries()[0].key, q.entries()[1].key);
    }
}
