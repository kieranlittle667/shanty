//! The play queue: what's in it, what's playing, and what comes next with shuffle and repeat.

use std::collections::{HashMap, VecDeque};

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
}

/// The entries are kept in the order they play, which is the order they are shown in. Turning
/// shuffle on reorders them, as Apple Music does, and `original` remembers the order to go back to.
#[derive(Debug, Default)]
pub struct Queue {
    entries: Vec<Entry>,
    current: Option<u64>,
    /// While nothing is current, how many entries are behind us: all of them, once the current one
    /// has been removed from the end.
    passed: usize,
    /// Keys in the order before shuffling, while shuffle is on.
    original: Option<Vec<u64>>,
    pub repeat: Repeat,
    next_key: u64,
}

/// How many played songs are remembered.
const HISTORY: usize = 500;

/// What has been played, most recent first. It lasts until Shanty closes.
#[derive(Debug, Default)]
pub struct History {
    entries: VecDeque<Entry>,
    next_key: u64,
}

impl History {
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter()
    }

    pub fn add(&mut self, song: Song) {
        // Stopping a song and then playing it again lists it once.
        if !song.id.is_empty() && self.entries.front().is_some_and(|e| e.song.id == song.id) {
            return;
        }
        self.next_key += 1;
        self.entries.push_front(Entry { key: self.next_key, song });
        self.entries.truncate(HISTORY);
    }

    pub fn remove(&mut self, key: u64) {
        self.entries.retain(|e| e.key != key);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Changes every copy of a song, such as when it is starred.
    pub fn change_song(&mut self, id: &str, change: impl Fn(&mut Song)) {
        self.entries.iter_mut().filter(|e| e.song.id == id).for_each(|e| change(&mut e.song));
    }
}

fn random() -> u64 {
    let mut bytes = [0u8; 8];
    // Without randomness shuffle merely keeps the order.
    let _ = getrandom::fill(&mut bytes);
    u64::from_le_bytes(bytes)
}

/// Shuffles in place, leaving the first `fixed` entries where they are.
fn shuffle_after(entries: &mut [Entry], fixed: usize) {
    let fixed = fixed.min(entries.len());
    let tail = &mut entries[fixed..];
    for i in (1..tail.len()).rev() {
        // The bias of a remainder is far too small to matter for 64 random bits.
        let j = (random() % (i as u64 + 1)) as usize;
        tail.swap(i, j);
    }
}

/// Some of `songs`, or anything else, chosen at random, in a random order. `count` is how many at
/// most.
pub fn sample<T>(mut songs: Vec<T>, count: usize) -> Vec<T> {
    for i in (1..songs.len()).rev() {
        let j = (random() % (i as u64 + 1)) as usize;
        songs.swap(i, j);
    }
    songs.truncate(count);
    songs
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
        self.original.is_some()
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
        Entry { key: self.next_key, song }
    }

    /// Replaces the queue. `start` is the entry to play; with shuffle on and no start given, a
    /// random one. Returns its key.
    pub fn replace(&mut self, songs: Vec<Song>, start: Option<usize>) -> Option<u64> {
        let mut entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        self.passed = 0;
        if self.shuffle() {
            self.original = Some(entries.iter().map(|e| e.key).collect());
            // The chosen song starts the shuffled order, so all the others still follow.
            let fixed = match start.filter(|i| *i < entries.len()) {
                Some(index) => {
                    entries.swap(0, index);
                    1
                }
                None => 0,
            };
            shuffle_after(&mut entries, fixed);
            self.current = entries.first().map(|e| e.key);
            self.entries = entries;
        } else {
            self.current = start.and_then(|i| entries.get(i)).or(entries.first()).map(|e| e.key);
            self.entries = entries;
        }
        self.current
    }

    pub fn add(&mut self, songs: Vec<Song>) {
        let entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        if let Some(original) = &mut self.original {
            original.extend(entries.iter().map(|e| e.key));
        }
        self.entries.extend(entries);
    }

    /// The current song and everything that will play after it, in order.
    pub fn up_next(&self) -> impl Iterator<Item = &Entry> {
        let at = self.current_index().unwrap_or(self.passed.min(self.entries.len()));
        let (before, from) = self.entries.split_at(at);
        // Repeating the queue comes round to the start again.
        let again = if self.repeat == Repeat::All { before } else { &[] };
        from.iter().chain(again)
    }

    /// Moves a waiting song up or down among those still to play. The current song stays put.
    pub fn move_waiting(&mut self, key: u64, by: isize) -> bool {
        let Some(mut at) = self.index_of(key) else {
            return false;
        };
        // Work in the displayed order. With repeat all, adjacent rows can be at
        // opposite ends of the stored queue.
        let len = self.entries.len();
        let current = self.current_index();
        let start = current.unwrap_or(self.passed.min(len));
        let count = if self.repeat == Repeat::All { len } else { len - start };
        let from = (at + len - start) % len;
        let Some(to) = from.checked_add_signed(by) else {
            return false;
        };
        if from == to || from >= count || to >= count || (current.is_some() && (from == 0 || to == 0)) {
            return false;
        }
        for _ in 0..from.abs_diff(to) {
            let next = if by > 0 { (at + 1) % len } else { (at + len - 1) % len };
            self.entries.swap(at, next);
            at = next;
        }
        true
    }

    /// Spreads `songs` through the songs still waiting to play. The one playing, and anything
    /// already played, stay where they are, as does the order of what was waiting. Each new song
    /// goes somewhere in its own share of what is left, so they are far apart but not at fixed
    /// steps. Returns how many were added.
    pub fn mix_in(&mut self, songs: Vec<Song>) -> usize {
        let count = songs.len();
        if count == 0 {
            return 0;
        }
        let start = self.current_index().map_or(self.passed.min(self.entries.len()), |i| i + 1);
        let waiting: Vec<Entry> = self.entries.drain(start..).collect();
        let total = waiting.len() + count;
        let mut places = (0..count).map(|k| {
            let from = k * total / count;
            let to = ((k + 1) * total / count).max(from + 1);
            from + (random() % (to - from) as u64) as usize
        });
        let mut next_place = places.next();
        let (mut waiting, mut songs) = (waiting.into_iter(), songs.into_iter());
        let mut added = Vec::with_capacity(count);
        for position in 0..total {
            if next_place == Some(position) {
                next_place = places.next();
                if let Some(song) = songs.next() {
                    let entry = self.make(song);
                    added.push(entry.key);
                    self.entries.push(entry);
                }
            } else if let Some(entry) = waiting.next() {
                self.entries.push(entry);
            }
        }
        if let Some(original) = &mut self.original {
            original.extend(added);
        }
        count
    }

    /// Puts songs straight after the current one, in both orders. Returns the first one's key.
    pub fn play_next(&mut self, songs: Vec<Song>) -> Option<u64> {
        let at = self.current_index().map_or(self.passed.min(self.entries.len()), |i| i + 1);
        let entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        if let Some(original) = &mut self.original {
            let behind = if self.passed > 0 { original.len() } else { 0 };
            let after = self.current.and_then(|c| original.iter().position(|k| *k == c)).map_or(behind, |i| i + 1);
            original.splice(after..after, entries.iter().map(|e| e.key));
        }
        let first = entries.first().map(|e| e.key);
        self.entries.splice(at..at, entries);
        first
    }

    /// Puts songs straight after the entry `key`, or at the end if there is no such entry.
    pub fn insert_after(&mut self, key: u64, songs: Vec<Song>) {
        let Some(index) = self.index_of(key) else {
            return self.add(songs);
        };
        let entries: Vec<_> = songs.into_iter().map(|s| self.make(s)).collect();
        if let Some(original) = &mut self.original {
            let after = original.iter().position(|k| *k == key).map_or(original.len(), |i| i + 1);
            original.splice(after..after, entries.iter().map(|e| e.key));
        }
        self.entries.splice(index + 1..index + 1, entries);
    }

    /// Removes an entry. If it was current, the following one becomes current.
    pub fn remove(&mut self, key: u64) {
        let Some(index) = self.index_of(key) else {
            return;
        };
        let was_current = self.current == Some(key);
        if was_current {
            self.current = self.step(1, self.repeat == Repeat::All).filter(|k| *k != key);
        }
        self.entries.remove(index);
        if self.current.is_none() {
            if was_current {
                self.passed = index;
            } else if index < self.passed {
                self.passed -= 1;
            }
        }
        if let Some(original) = &mut self.original {
            original.retain(|k| *k != key);
        }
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

    /// Changes every copy of a song, such as when it is starred.
    pub fn change_song(&mut self, id: &str, change: impl Fn(&mut Song)) {
        self.entries.iter_mut().filter(|e| e.song.id == id).for_each(|e| change(&mut e.song));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.passed = 0;
        self.current = None;
        if self.original.is_some() {
            self.original = Some(Vec::new());
        }
    }

    pub fn select(&mut self, key: u64) -> bool {
        let found = self.index_of(key).is_some();
        if found {
            self.current = Some(key);
        }
        found
    }

    /// Reorders the queue: the current song first and the rest at random, or back to the order
    /// they were in before.
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle() {
            return;
        }
        if on {
            self.original = Some(self.entries.iter().map(|e| e.key).collect());
            let current = self.current_index();
            if let Some(index) = current {
                self.entries.swap(0, index);
            }
            shuffle_after(&mut self.entries, if current.is_some() { 1 } else { self.passed });
        } else if let Some(original) = self.original.take() {
            // Looked up rather than searched for, which would stall on a very long queue.
            let places: HashMap<u64, usize> = original.into_iter().zip(0..).collect();
            self.entries.sort_by_key(|e| places.get(&e.key).copied());
        }
    }

    fn step(&self, by: isize, wrap: bool) -> Option<u64> {
        let order = &self.entries;
        if order.is_empty() {
            return None;
        }
        let Some(at) = self.current.and_then(|c| order.iter().position(|e| e.key == c)) else {
            let to = if by > 0 || self.passed == 0 { Some(self.passed) } else { self.passed.checked_sub(1) };
            let found = to.and_then(|to| order.get(to));
            return found.or_else(|| order.first().filter(|_| wrap)).map(|e| e.key);
        };
        let to = at as isize + by;
        let len = order.len() as isize;
        if (0..len).contains(&to) {
            Some(order[to as usize].key)
        } else if wrap {
            Some(order[to.rem_euclid(len) as usize].key)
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

    fn ids(q: &Queue) -> Vec<String> {
        q.entries().iter().map(|e| e.song.id.clone()).collect()
    }

    #[test]
    fn songs_are_inserted_after_the_entry_named() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "c"]), Some(1));
        let first = q.entries()[0].key;
        q.insert_after(first, songs(&["x", "y"]));
        assert_eq!(ids(&q), ["a", "x", "y", "b", "c"]);
        assert_eq!(current(&q), "b", "the song playing doesn't change");
        q.insert_after(u64::MAX, songs(&["z"]));
        assert_eq!(ids(&q), ["a", "x", "y", "b", "c", "z"], "an entry that has gone means the end");
    }

    #[test]
    fn mixed_in_songs_are_spread_through_what_is_waiting() {
        let waiting: Vec<String> = (0..30).map(|n| format!("w{n}")).collect();
        for _ in 0..50 {
            let mut q = Queue::default();
            let all: Vec<&str> = std::iter::once("now").chain(waiting.iter().map(String::as_str)).collect();
            q.replace(songs(&all), Some(0));
            assert_eq!(q.mix_in(songs(&["x0", "x1", "x2"])), 3);
            let order = ids(&q);
            assert_eq!(order.len(), 34);
            assert_eq!(order[0], "now", "the song playing stays first");
            // What was waiting keeps its order.
            let kept: Vec<_> = order.iter().filter(|id| id.starts_with('w')).cloned().collect();
            assert_eq!(kept, waiting);
            // One new song in each third of what follows the one playing.
            let places: Vec<usize> =
                (0..3).map(|n| order.iter().position(|id| *id == format!("x{n}")).unwrap()).collect();
            assert!(places.windows(2).all(|w| w[0] < w[1]), "{places:?}");
            for (n, place) in places.iter().enumerate() {
                assert!((n * 11 + 1..=n * 11 + 11).contains(place), "{places:?}");
            }
        }
    }

    #[test]
    fn mixing_into_a_queue_with_nothing_waiting_adds_them_at_the_end() {
        let mut q = Queue::default();
        q.replace(songs(&["a"]), Some(0));
        q.mix_in(songs(&["x", "y"]));
        assert_eq!(ids(&q), ["a", "x", "y"]);
        let mut empty = Queue::default();
        assert_eq!(empty.mix_in(songs(&["x"])), 1);
        assert_eq!(empty.mix_in(Vec::new()), 0);
    }

    #[test]
    fn mixed_in_songs_keep_what_has_played_and_follow_shuffle_off() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "c", "d"]), Some(2));
        q.mix_in(songs(&["x"]));
        assert_eq!(&ids(&q)[..3], ["a", "b", "c"]);
        assert_eq!(current(&q), "c");
        q.set_shuffle(true);
        q.mix_in(songs(&["y"]));
        q.set_shuffle(false);
        let order = ids(&q);
        assert!(order.contains(&"x".to_owned()) && order.contains(&"y".to_owned()));
        assert_eq!(order.len(), 6);
    }

    #[test]
    fn a_sample_is_some_of_the_songs_once_each() {
        let names: Vec<String> = (0..20).map(|n| format!("s{n}")).collect();
        let all = songs(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let picked = sample(all.clone(), 5);
        assert_eq!(picked.len(), 5);
        let mut unique: Vec<_> = picked.iter().map(|s| s.id.clone()).collect();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 5);
        assert_eq!(sample(all, 100).len(), 20);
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
    fn shuffle_reorders_the_list_and_off_restores_it() {
        let names: Vec<String> = (0..30).map(|i| format!("s{i:02}")).collect();
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut q = Queue::default();
        q.replace(songs(&list), Some(7));
        q.set_shuffle(true);
        assert!(q.shuffle());
        // The playing song leads, nothing is lost, and the list is no longer in order.
        assert_eq!(q.song_ids()[0], "s07");
        assert_eq!(current(&q), "s07");
        let mut sorted = q.song_ids();
        sorted.sort();
        assert_eq!(sorted, names);
        assert_ne!(q.song_ids(), names);
        q.set_shuffle(false);
        assert_eq!(q.song_ids(), names);
        assert_eq!(current(&q), "s07");
    }

    #[test]
    fn songs_added_while_shuffled_keep_their_place_when_it_is_turned_off() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "c"]), Some(0));
        q.set_shuffle(true);
        q.add(songs(&["z"]));
        q.play_next(songs(&["n"]));
        assert_eq!(q.song_ids()[..2], ["a", "n"]);
        let b = q.entries().iter().find(|e| e.song.id == "b").unwrap().key;
        q.remove(b);
        q.set_shuffle(false);
        assert_eq!(q.song_ids(), ["a", "n", "c", "z"]);
    }

    #[test]
    fn replacing_while_shuffled_starts_with_the_chosen_song() {
        let mut q = Queue::default();
        q.set_shuffle(true);
        q.replace(songs(&["a", "b", "c", "d"]), Some(2));
        assert_eq!(q.song_ids()[0], "c");
        q.set_shuffle(false);
        assert_eq!(q.song_ids(), ["a", "b", "c", "d"]);
        assert_eq!(current(&q), "c");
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

    fn up_next(q: &Queue) -> Vec<&str> {
        q.up_next().map(|e| e.song.id.as_str()).collect()
    }

    #[test]
    fn up_next_starts_at_the_current_song_and_comes_round_when_repeating() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "c", "d"]), Some(2));
        assert_eq!(up_next(&q), ["c", "d"]);
        q.repeat = Repeat::All;
        assert_eq!(up_next(&q), ["c", "d", "a", "b"]);
    }

    #[test]
    fn waiting_songs_move_but_never_past_the_current_one() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "c", "d"]), Some(1));
        let key = |q: &Queue, i: usize| q.entries()[i].key;
        assert!(!q.move_waiting(key(&q, 1), 1));
        assert!(!q.move_waiting(key(&q, 2), -1));
        assert!(!q.move_waiting(key(&q, 0), 1));
        assert!(q.move_waiting(key(&q, 2), 1));
        assert_eq!(q.song_ids(), ["a", "b", "d", "c"]);
    }

    #[test]
    fn waiting_songs_follow_the_displayed_order_when_the_queue_repeats() {
        let mut q = Queue { repeat: Repeat::All, ..Queue::default() };
        q.replace(songs(&["a", "b", "c", "d"]), Some(2));
        let first = q.entries()[0].key;
        let last = q.entries()[3].key;
        assert_eq!(up_next(&q), ["c", "d", "a", "b"]);
        assert!(q.move_waiting(last, 1));
        assert_eq!(up_next(&q), ["c", "a", "d", "b"]);
        assert!(q.move_waiting(last, -1));
        assert_eq!(up_next(&q), ["c", "d", "a", "b"]);
        assert!(q.move_waiting(first, -1));
        assert_eq!(up_next(&q), ["c", "a", "d", "b"]);
        assert!(!q.move_waiting(first, -1));
        assert_eq!(q.current_index(), Some(2));
    }

    #[test]
    fn a_waiting_song_cannot_move_into_the_played_part_of_the_queue() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b"]), Some(1));
        q.remove(q.current().unwrap().key);
        q.add(songs(&["c", "d"]));
        assert!(!q.move_waiting(q.entries()[1].key, -1));
        assert_eq!(up_next(&q), ["c", "d"]);
    }

    #[test]
    fn history_is_newest_first_and_does_not_grow_forever() {
        let mut history = History::default();
        for song in songs(&["a", "b"]) {
            history.add(song);
        }
        assert_eq!(history.entries().next().map(|e| e.song.id.as_str()), Some("b"));
        for _ in 0..HISTORY {
            history.add(Song::default());
        }
        assert_eq!(history.entries().count(), HISTORY);
    }

    #[test]
    fn removing_the_playing_song_from_the_end_leaves_nothing_up_next() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "c"]), Some(2));
        q.remove(q.current().unwrap().key);
        assert!(up_next(&q).is_empty());
        assert_eq!(q.upcoming(), None);
        q.add(songs(&["d"]));
        assert_eq!(up_next(&q), ["d"]);
        q.play_next(songs(&["n"]));
        assert_eq!(up_next(&q), ["n", "d"]);
        // A played song taken out doesn't bring another back.
        q.remove(q.entries()[0].key);
        assert_eq!(up_next(&q), ["n", "d"]);
        assert!(q.skip(true).is_some());
        assert_eq!(current(&q), "n");
    }

    #[test]
    fn removing_the_last_song_while_repeating_comes_round() {
        let mut q = Queue { repeat: Repeat::All, ..Queue::default() };
        q.replace(songs(&["a", "b"]), Some(1));
        q.remove(q.current().unwrap().key);
        assert_eq!(current(&q), "a");
    }

    #[test]
    fn a_change_to_a_song_reaches_every_copy() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "b", "a"]), Some(0));
        let mut history = History::default();
        history.add(q.entries()[0].song.clone());
        history.add(q.entries()[0].song.clone());
        assert_eq!(history.entries().count(), 1);
        let star = |s: &mut Song| s.starred = Some("now".into());
        q.change_song("a", star);
        history.change_song("a", star);
        assert_eq!(q.entries().iter().filter(|e| e.song.starred.is_some()).count(), 2);
        assert!(history.entries().all(|e| e.song.starred.is_some()));
    }

    #[test]
    fn the_same_song_twice_is_two_entries() {
        let mut q = Queue::default();
        q.replace(songs(&["a", "a"]), Some(0));
        assert_ne!(q.entries()[0].key, q.entries()[1].key);
    }
}
