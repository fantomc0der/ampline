//! The playlist: entries, selection, playback order, queue and readouts.
//!
//! Pure data and logic: nothing here touches files, audio or the screen. Entries are
//! addressed by row index, which changes with edits, or by [`EntryId`], which does not.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::core::Location;

/// Identifies an entry for as long as it is in the playlist. Ids are never reused.
pub type EntryId = u64;

/// One row of the playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Assigned by the playlist on insert; callers pass 0.
    pub id: EntryId,
    /// Where the audio comes from.
    pub location: Location,
    /// Display title.
    pub title: String,
    /// Length, when known.
    pub duration: Option<Duration>,
    /// Whether the row is selected.
    pub selected: bool,
    /// Whether [`Playlist::update`] has delivered tag results for this entry.
    pub tags_loaded: bool,
}

impl Entry {
    /// An unselected entry without an id, ready to be added to a playlist.
    pub fn new(location: Location, title: String, duration: Option<Duration>) -> Entry {
        Entry { id: 0, location, title, duration, selected: false, tags_loaded: false }
    }
}

/// What [`Playlist::sort`] orders by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    /// The display title.
    Title,
    /// The file name alone.
    FileName,
    /// The folder, then the file name.
    Path,
}

/// Why playback is moving to the next entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// The track ended by itself.
    Auto,
    /// The user pressed Next.
    Manual,
}

/// The move that `advance` is about to make.
#[derive(Clone, Copy)]
enum Step {
    /// Stop playback.
    End,
    /// Play the current row again.
    Stay(usize),
    /// Play the queued entry at this row.
    Queued(usize),
    /// Go to this row in visible order.
    Row(usize),
    /// Go to this position of the shuffle permutation.
    Walk(usize),
    /// Start the prepared shuffle cycle.
    NewCycle,
}

/// xorshift64* generator.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        // The state must not be zero.
        Rng((seed ^ 0x9E37_79B9_7F4A_7C15).max(1))
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `0..n`. `n` must not be 0.
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

/// An ordered list of entries together with everything that decides what plays next.
///
/// Every editing operation keeps the current entry, the cursor, the selection and the
/// selection anchor attached to their entries. When such an entry is removed, its role
/// passes to the entry now at that row, or to the last row.
pub struct Playlist {
    entries: Vec<Entry>,
    /// Row of every entry id.
    rows: HashMap<EntryId, usize>,
    next_id: EntryId,
    current: Option<usize>,
    cursor: usize,
    anchor: usize,
    shuffle: bool,
    repeat: bool,
    manual_advance: bool,
    stop_after_current: bool,
    /// Shuffle permutation of all entry ids. Empty while shuffle is off.
    order: Vec<EntryId>,
    /// Last position of `order` that was played. `None` before the first one.
    walk: Option<usize>,
    /// The permutation that follows `order`, prepared while the walk is at its end.
    next_order: Vec<EntryId>,
    queue: Vec<EntryId>,
    rng: Rng,
}

impl Default for Playlist {
    fn default() -> Playlist {
        Playlist::new()
    }
}

impl Playlist {
    /// An empty playlist whose random choices are seeded from the clock.
    pub fn new() -> Playlist {
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        Playlist::with_seed(seed)
    }

    /// An empty playlist with reproducible random choices.
    pub fn with_seed(seed: u64) -> Playlist {
        Playlist {
            entries: Vec::new(),
            rows: HashMap::new(),
            next_id: 1,
            current: None,
            cursor: 0,
            anchor: 0,
            shuffle: false,
            repeat: false,
            manual_advance: false,
            stop_after_current: false,
            order: Vec::new(),
            walk: None,
            next_order: Vec::new(),
            queue: Vec::new(),
            rng: Rng::new(seed),
        }
    }

    // Reading

    /// All entries in visible order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry at a row.
    pub fn get(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    /// The row of an entry.
    pub fn index_of(&self, id: EntryId) -> Option<usize> {
        self.rows.get(&id).copied()
    }

    /// The row of the entry that is playing or would play.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// Picks the current entry; an out of range row means none. With shuffle on, a
    /// fresh permutation starting at this entry replaces the old one.
    pub fn set_current(&mut self, index: Option<usize>) {
        self.current = index.filter(|&i| i < self.len());
        if self.shuffle {
            self.new_walk();
        }
    }

    /// The keyboard cursor row: less than `len`, or 0 when empty.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Moves the keyboard cursor, clamped to the list.
    pub fn set_cursor(&mut self, index: usize) {
        self.cursor = self.clamp_row(index);
    }

    // Editing

    /// Appends entries and returns the rows they occupy.
    pub fn add(&mut self, entries: Vec<Entry>) -> Range<usize> {
        let start = self.len();
        self.insert(start, entries);
        start..self.len()
    }

    /// Inserts entries before row `at`, which is clamped to the list.
    pub fn insert(&mut self, at: usize, mut entries: Vec<Entry>) {
        if entries.is_empty() {
            return;
        }
        let old_len = self.len();
        let at = at.min(old_len);
        let count = entries.len();
        let mut ids = Vec::with_capacity(count);
        for entry in &mut entries {
            entry.id = self.next_id;
            ids.push(self.next_id);
            self.next_id += 1;
        }
        let shift = |row: usize| if row >= at { row + count } else { row };
        self.current = self.current.map(shift);
        if old_len > 0 {
            self.cursor = shift(self.cursor);
            self.anchor = shift(self.anchor);
        }
        self.entries.splice(at..at, entries);
        self.reindex();
        if self.shuffle {
            self.mix_into_unplayed(ids);
            self.prepare_cycle();
        }
    }

    /// Stores tag results for an entry and marks it as loaded. `None` keeps the
    /// present value. Unknown ids are ignored.
    pub fn update(&mut self, id: EntryId, title: Option<String>, duration: Option<Duration>) {
        let Some(row) = self.index_of(id) else {
            return;
        };
        let entry = &mut self.entries[row];
        if let Some(title) = title {
            entry.title = title;
        }
        if duration.is_some() {
            entry.duration = duration;
        }
        entry.tags_loaded = true;
    }

    /// Removes the selected entries and returns how many there were.
    pub fn remove_selected(&mut self) -> usize {
        self.remove_where(|entry| entry.selected)
    }

    /// Removes everything that is not selected and returns how many that was.
    pub fn crop_selected(&mut self) -> usize {
        self.remove_where(|entry| !entry.selected)
    }

    /// Removes the entries the predicate accepts and returns how many there were. The
    /// predicate is called once per entry, in visible order.
    pub fn remove_where(&mut self, mut predicate: impl FnMut(&Entry) -> bool) -> usize {
        let remove: Vec<bool> = self.entries.iter().map(&mut predicate).collect();
        let removed = remove.iter().filter(|&&r| r).count();
        if removed == 0 {
            return 0;
        }
        let new_len = self.len() - removed;
        let moved = |row: usize| {
            let kept_before = remove[..row].iter().filter(|&&r| !r).count();
            kept_before.min(new_len.saturating_sub(1))
        };
        self.current = self.current.map(moved).filter(|_| new_len > 0);
        self.cursor = moved(self.cursor);
        self.anchor = moved(self.anchor);
        let mut flags = remove.iter();
        self.entries.retain(|_| !flags.next().copied().unwrap_or(false));
        self.reindex();

        let rows = &self.rows;
        self.queue.retain(|id| rows.contains_key(id));
        if self.shuffle {
            let played = self.walk.map_or(0, |w| {
                self.order[..=w].iter().filter(|id| rows.contains_key(id)).count()
            });
            self.order.retain(|id| rows.contains_key(id));
            self.walk = played.checked_sub(1);
            self.next_order.clear();
            self.prepare_cycle();
        }
        removed
    }

    /// Removes entries whose location appears earlier in the list and returns how many
    /// there were.
    pub fn remove_duplicates(&mut self) -> usize {
        let mut seen = HashSet::new();
        let repeated: Vec<bool> =
            self.entries.iter().map(|e| !seen.insert(&e.location)).collect();
        let mut repeated = repeated.into_iter();
        self.remove_where(|_| repeated.next().unwrap_or(false))
    }

    /// Removes every entry. Modes are kept.
    pub fn clear(&mut self) {
        self.remove_where(|_| true);
    }

    /// Moves all selected entries `delta` rows, keeping their spacing. The movement
    /// stops when the selection reaches either end of the list. Returns whether
    /// anything moved.
    pub fn move_selected(&mut self, delta: isize) -> bool {
        let selected = self.selected_indices();
        let (Some(&first), Some(&last)) = (selected.first(), selected.last()) else {
            return false;
        };
        let delta = delta.clamp(-(first as isize), (self.len() - 1 - last) as isize);
        if delta == 0 {
            return false;
        }
        let mut slots: Vec<Option<usize>> = vec![None; self.len()];
        for &row in &selected {
            slots[row.wrapping_add_signed(delta)] = Some(row);
        }
        let mut others = (0..self.len()).filter(|&row| !self.entries[row].selected);
        let order = slots.into_iter().filter_map(|slot| slot.or_else(|| others.next())).collect();
        self.reorder(order);
        true
    }

    /// Sorts the list, ignoring case and comparing runs of digits by value. Entries
    /// with equal keys keep their relative order.
    pub fn sort(&mut self, key: SortKey) {
        let keys: Vec<(String, String)> =
            self.entries.iter().map(|entry| sort_key(entry, key)).collect();
        let mut order: Vec<usize> = (0..self.len()).collect();
        order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        self.reorder(order);
    }

    /// Reverses the visible order.
    pub fn reverse(&mut self) {
        self.reorder((0..self.len()).rev().collect());
    }

    /// Puts the visible list in a random order.
    pub fn randomize(&mut self) {
        let mut order: Vec<usize> = (0..self.len()).collect();
        self.rng.shuffle(&mut order);
        self.reorder(order);
    }

    // Selection

    /// Selects every entry.
    pub fn select_all(&mut self) {
        self.entries.iter_mut().for_each(|e| e.selected = true);
    }

    /// Deselects every entry.
    pub fn select_none(&mut self) {
        self.entries.iter_mut().for_each(|e| e.selected = false);
    }

    /// Swaps selected and unselected entries.
    pub fn invert_selection(&mut self) {
        self.entries.iter_mut().for_each(|e| e.selected = !e.selected);
    }

    /// Selects just this row and moves the cursor and the range anchor to it. An out
    /// of range row does nothing.
    pub fn select_only(&mut self, index: usize) {
        if index >= self.len() {
            return;
        }
        self.select_none();
        self.entries[index].selected = true;
        self.cursor = index;
        self.anchor = index;
    }

    /// Flips the selection of a row and moves the range anchor to it. An out of range
    /// row does nothing.
    pub fn toggle_selected(&mut self, index: usize) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.selected = !entry.selected;
            self.anchor = index;
        }
    }

    /// Replaces the selection with the rows from the anchor to `index`, which is
    /// clamped to the list.
    pub fn select_range_to(&mut self, index: usize) {
        let index = self.clamp_row(index);
        let range = self.anchor.min(index)..=self.anchor.max(index);
        for (row, entry) in self.entries.iter_mut().enumerate() {
            entry.selected = range.contains(&row);
        }
    }

    /// Selected rows in ascending order.
    pub fn selected_indices(&self) -> Vec<usize> {
        (0..self.len()).filter(|&row| self.entries[row].selected).collect()
    }

    // Modes

    /// Whether playback follows a shuffled order.
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Turns shuffle on or off. Turning it on builds a permutation that starts at the
    /// current entry. The visible order is unaffected.
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            self.new_walk();
        } else {
            self.order.clear();
            self.next_order.clear();
            self.walk = None;
        }
    }

    /// Whether playback wraps around at the end.
    pub fn repeat(&self) -> bool {
        self.repeat
    }

    /// Turns repeat on or off.
    pub fn set_repeat(&mut self, on: bool) {
        self.repeat = on;
    }

    /// Whether a finished track stays the current one instead of moving on.
    pub fn manual_advance(&self) -> bool {
        self.manual_advance
    }

    /// Turns manual playlist advance on or off. With repeat on it loops one track.
    pub fn set_manual_advance(&mut self, on: bool) {
        self.manual_advance = on;
    }

    /// Whether playback stops when the current track ends.
    pub fn stop_after_current(&self) -> bool {
        self.stop_after_current
    }

    /// Arms or disarms the one-shot stop at the end of the current track.
    pub fn set_stop_after_current(&mut self, on: bool) {
        self.stop_after_current = on;
    }

    // Playback order

    /// The row [`advance`](Playlist::advance) would return, without changing anything.
    pub fn peek_next(&self, advance: Advance) -> Option<usize> {
        match self.plan(advance) {
            Step::End => None,
            Step::Stay(row) | Step::Queued(row) | Step::Row(row) => Some(row),
            Step::Walk(position) => self.index_of(self.order[position]),
            Step::NewCycle => self.next_order.first().and_then(|&id| self.index_of(id)),
        }
    }

    /// Moves to the entry that plays next and returns its row. `None` means playback
    /// stops, and the current entry stays.
    ///
    /// Queued entries come before the shuffled or visible order. `Auto` also honors
    /// stop-after-current (clearing the flag) and manual advance.
    pub fn advance(&mut self, advance: Advance) -> Option<usize> {
        let step = self.plan(advance);
        if advance == Advance::Auto && self.stop_after_current {
            self.stop_after_current = false;
            return None;
        }
        let row = match step {
            Step::End => return None,
            Step::Stay(row) => row,
            Step::Row(row) => row,
            Step::Queued(row) => {
                let id = self.entries[row].id;
                self.queue.retain(|&queued| queued != id);
                if self.shuffle {
                    self.pull_forward(id);
                }
                row
            }
            Step::Walk(position) => {
                self.walk = Some(position);
                self.index_of(self.order[position])?
            }
            Step::NewCycle => {
                self.order = std::mem::take(&mut self.next_order);
                self.walk = Some(0);
                self.index_of(*self.order.first()?)?
            }
        };
        self.current = Some(row);
        self.prepare_cycle();
        Some(row)
    }

    /// Moves to the entry before the current one and returns its row; `None` only on
    /// an empty list.
    ///
    /// With shuffle on this walks back through the permutation and stays on its first
    /// entry. Without it, the first row wraps to the last when repeat is on.
    pub fn previous(&mut self) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        let row = if self.shuffle {
            let position = match (self.current, self.walk) {
                (Some(current), Some(walk)) if self.order[walk] == self.entries[current].id => {
                    walk.saturating_sub(1)
                }
                // Current is outside the walk, so go back to where the walk stands.
                (Some(_), Some(walk)) => walk,
                _ => 0,
            };
            self.walk = Some(position);
            self.index_of(self.order[position])?
        } else {
            match self.current {
                None => 0,
                Some(0) if self.repeat => self.len() - 1,
                Some(row) => row.saturating_sub(1),
            }
        };
        self.current = Some(row);
        self.prepare_cycle();
        Some(row)
    }

    /// Moves the current entry `delta` rows in visible order, stopping at the ends.
    /// Without a current entry it counts from the first row. Returns the new row.
    pub fn jump(&mut self, delta: isize) -> Option<usize> {
        if self.is_empty() {
            return None;
        }
        let row = self.current.unwrap_or(0).saturating_add_signed(delta);
        self.set_current(Some(self.clamp_row(row)));
        self.current
    }

    // Queue

    /// Adds an entry to the end of the queue, or takes it out if it is already queued.
    /// Unknown ids are ignored.
    pub fn enqueue(&mut self, id: EntryId) {
        if let Some(position) = self.queue_position(id) {
            self.queue.remove(position);
        } else if self.rows.contains_key(&id) {
            self.queue.push(id);
        }
    }

    /// Queued entry ids, next to play first.
    pub fn queue(&self) -> &[EntryId] {
        &self.queue
    }

    /// The 0-based place of an entry in the queue.
    pub fn queue_position(&self, id: EntryId) -> Option<usize> {
        self.queue.iter().position(|&queued| queued == id)
    }

    /// Empties the queue.
    pub fn clear_queue(&mut self) {
        self.queue.clear();
    }

    // Readouts

    /// The sum of all known lengths, and whether any length is unknown.
    pub fn total_duration(&self) -> (Duration, bool) {
        sum_durations(self.entries.iter())
    }

    /// Like [`total_duration`](Playlist::total_duration), for the selected entries.
    pub fn selected_duration(&self) -> (Duration, bool) {
        sum_durations(self.entries.iter().filter(|e| e.selected))
    }

    /// Rows whose title or location contains every whitespace-separated word of the
    /// query, ignoring case. An empty query matches all rows.
    pub fn filter(&self, query: &str) -> Vec<usize> {
        let query = fold(query);
        let words: Vec<&str> = query.split_whitespace().collect();
        (0..self.len())
            .filter(|&row| {
                if words.is_empty() {
                    return true;
                }
                let entry = &self.entries[row];
                // Words hold no whitespace, so none can match across the line break.
                let text = fold(&format!("{}\n{}", entry.title, entry.location));
                words.iter().all(|word| text.contains(word))
            })
            .collect()
    }

    // Internals

    fn clamp_row(&self, row: usize) -> usize {
        row.min(self.len().saturating_sub(1))
    }

    fn current_id(&self) -> Option<EntryId> {
        self.current.map(|row| self.entries[row].id)
    }

    fn reindex(&mut self) {
        self.rows.clear();
        self.rows.extend(self.entries.iter().enumerate().map(|(row, e)| (e.id, row)));
    }

    /// Rearranges the entries so that row `i` holds what was at row `order[i]`.
    fn reorder(&mut self, order: Vec<usize>) {
        let mut new_row = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            new_row[old] = new;
        }
        let moved = |row: usize| new_row.get(row).copied().unwrap_or(0);
        self.current = self.current.map(moved);
        self.cursor = moved(self.cursor);
        self.anchor = moved(self.anchor);
        let mut old: Vec<Option<Entry>> =
            std::mem::take(&mut self.entries).into_iter().map(Some).collect();
        self.entries = order.iter().filter_map(|&row| old[row].take()).collect();
        self.reindex();
    }

    fn plan(&self, advance: Advance) -> Step {
        if advance == Advance::Auto {
            if self.stop_after_current || (self.manual_advance && !self.repeat) {
                return Step::End;
            }
            if let (true, Some(row)) = (self.manual_advance, self.current) {
                return Step::Stay(row);
            }
        }
        if let Some(row) = self.queue.iter().find_map(|&id| self.index_of(id)) {
            return Step::Queued(row);
        }
        if self.is_empty() {
            return Step::End;
        }
        if self.shuffle {
            let position = match self.current {
                Some(_) => self.walk.map_or(0, |w| w + 1),
                None => 0,
            };
            if position < self.order.len() {
                Step::Walk(position)
            } else if self.repeat {
                Step::NewCycle
            } else {
                Step::End
            }
        } else {
            match self.current {
                None => Step::Row(0),
                Some(row) if row + 1 < self.len() => Step::Row(row + 1),
                Some(_) if self.repeat => Step::Row(0),
                Some(_) => Step::End,
            }
        }
    }

    /// Replaces the shuffle walk with a new permutation starting at the current entry.
    fn new_walk(&mut self) {
        self.order = self.entries.iter().map(|e| e.id).collect();
        self.rng.shuffle(&mut self.order);
        self.walk = None;
        if let Some(id) = self.current_id()
            && let Some(position) = self.order.iter().position(|&other| other == id)
        {
            self.order.swap(0, position);
            self.walk = Some(0);
        }
        self.next_order.clear();
        self.prepare_cycle();
    }

    /// Spreads new ids at random over the unplayed part of the permutation, leaving
    /// the ids already there in their relative order.
    fn mix_into_unplayed(&mut self, mut new: Vec<EntryId>) {
        self.rng.shuffle(&mut new);
        let mut old = self.order.split_off(self.walk.map_or(0, |w| w + 1)).into_iter();
        let mut new = new.into_iter();
        while old.len() + new.len() > 0 {
            let take_old = self.rng.below(old.len() + new.len()) < old.len();
            self.order.extend(if take_old { old.next() } else { new.next() });
        }
        self.next_order.clear();
    }

    /// Makes a not yet played entry the latest step of the walk, so that it is not
    /// played a second time in this cycle.
    fn pull_forward(&mut self, id: EntryId) {
        let target = self.walk.map_or(0, |w| w + 1);
        if let Some(position) = self.order.iter().position(|&other| other == id)
            && position >= target
        {
            self.order.remove(position);
            self.order.insert(target, id);
            self.walk = Some(target);
        }
    }

    /// Keeps `next_order` ready while the walk is at its end, so that peeking and
    /// advancing agree. It does not begin with the current entry.
    fn prepare_cycle(&mut self) {
        let at_end = self.walk.is_some_and(|w| w + 1 == self.order.len());
        if !self.shuffle || !at_end {
            self.next_order.clear();
            return;
        }
        let current = self.current_id();
        let len = self.order.len();
        let usable = self.next_order.len() == len
            && (len == 1 || self.next_order.first().copied() != current);
        if usable {
            return;
        }
        self.next_order.clone_from(&self.order);
        self.rng.shuffle(&mut self.next_order);
        if len > 1 && self.next_order.first().copied() == current {
            let other = 1 + self.rng.below(len - 1);
            self.next_order.swap(0, other);
        }
    }
}

fn sum_durations<'a>(entries: impl Iterator<Item = &'a Entry>) -> (Duration, bool) {
    entries.fold((Duration::ZERO, false), |(sum, unknown), entry| match entry.duration {
        Some(length) => (sum.saturating_add(length), unknown),
        None => (sum, true),
    })
}

/// Lowercases for case-insensitive comparison.
fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    // Both lowercase forms of sigma compare as one.
    text.chars().flat_map(char::to_lowercase).map(|c| if c == 'ς' { 'σ' } else { c }).collect()
}

/// A string whose ordinary ordering is case-insensitive natural ordering: every run of
/// digits is written as its length without leading zeros, followed by those digits.
fn natural_key(text: &str) -> String {
    let folded = fold(text);
    let mut key = String::with_capacity(folded.len() + 16);
    let mut rest = folded.as_str();
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        key.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let digits = rest[..end].trim_start_matches('0');
        // The leading '0' keeps numbers where digits sort relative to other characters.
        key.push('0');
        let length = digits.len() as u32;
        for shift in [12, 8, 4, 0] {
            key.push(char::from(b'a' + ((length >> shift) & 0xF) as u8));
        }
        key.push_str(digits);
        rest = &rest[end..];
    }
    key.push_str(rest);
    key
}

/// The folder and file name of a location.
fn split_location(location: &Location) -> (String, String) {
    match location {
        Location::File(path) => {
            let folder = path.parent().map(|p| p.to_string_lossy());
            let name = path.file_name().map(|n| n.to_string_lossy());
            (
                folder.unwrap_or_default().replace(std::path::is_separator, "\u{1}"),
                name.unwrap_or_default().into_owned(),
            )
        }
        Location::Url(url) => {
            let (folder, name) = url.rsplit_once('/').unwrap_or(("", url));
            (folder.replace('/', "\u{1}"), name.to_string())
        }
        Location::Spotify(uri) => (String::new(), uri.clone()),
    }
}

fn sort_key(entry: &Entry, key: SortKey) -> (String, String) {
    match key {
        SortKey::Title => (natural_key(&entry.title), String::new()),
        SortKey::FileName => (natural_key(&split_location(&entry.location).1), String::new()),
        SortKey::Path => {
            let (folder, name) = split_location(&entry.location);
            (natural_key(&folder), natural_key(&name))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;

    fn entry(title: &str) -> Entry {
        let location = Location::File(PathBuf::from(format!("music/{title}.mp3")));
        Entry::new(location, title.to_string(), Some(Duration::from_secs(60)))
    }

    fn list(titles: &[&str]) -> Playlist {
        let mut playlist = Playlist::with_seed(7);
        playlist.add(titles.iter().map(|t| entry(t)).collect());
        playlist
    }

    fn numbered(n: usize) -> Playlist {
        let mut playlist = Playlist::with_seed(11);
        playlist.add((0..n).map(|i| entry(&i.to_string())).collect());
        playlist
    }

    fn titles(playlist: &Playlist) -> Vec<&str> {
        playlist.entries().iter().map(|e| e.title.as_str()).collect()
    }

    fn id(playlist: &Playlist, row: usize) -> EntryId {
        playlist.get(row).unwrap().id
    }

    fn current_title(playlist: &Playlist) -> Option<&str> {
        playlist.current().map(|row| playlist.entries()[row].title.as_str())
    }

    /// Advances, checking that the peek announced the same row.
    fn step(playlist: &mut Playlist, how: Advance) -> Option<usize> {
        let peeked = playlist.peek_next(how);
        let row = playlist.advance(how);
        assert_eq!(peeked, row);
        row
    }

    /// Titles of the next `n` manual advances.
    fn walk(playlist: &mut Playlist, n: usize) -> Vec<String> {
        (0..n)
            .map(|_| {
                let row = step(playlist, Advance::Manual).unwrap();
                playlist.entries()[row].title.clone()
            })
            .collect()
    }

    fn sorted(mut items: Vec<String>) -> Vec<String> {
        items.sort();
        items
    }

    #[test]
    fn every_method_works_on_an_empty_list() {
        for shuffle in [false, true] {
            for repeat in [false, true] {
                let mut p = Playlist::with_seed(1);
                p.set_shuffle(shuffle);
                p.set_repeat(repeat);
                assert!(p.is_empty() && p.entries().is_empty());
                assert_eq!(p.len(), 0);
                assert!(p.get(0).is_none() && p.index_of(1).is_none());
                p.set_current(Some(3));
                assert_eq!(p.current(), None);
                p.set_cursor(9);
                assert_eq!(p.cursor(), 0);
                assert_eq!(p.add(Vec::new()), 0..0);
                p.insert(5, Vec::new());
                p.update(1, Some("x".into()), None);
                assert_eq!(p.remove_selected() + p.crop_selected() + p.remove_duplicates(), 0);
                assert_eq!(p.remove_where(|_| true), 0);
                p.clear();
                assert!(!p.move_selected(1) && !p.move_selected(-1));
                for key in [SortKey::Title, SortKey::FileName, SortKey::Path] {
                    p.sort(key);
                }
                p.reverse();
                p.randomize();
                p.select_all();
                p.select_none();
                p.invert_selection();
                p.select_only(0);
                p.toggle_selected(0);
                p.select_range_to(4);
                assert!(p.selected_indices().is_empty());
                p.set_manual_advance(true);
                p.set_stop_after_current(true);
                assert!(p.manual_advance() && p.stop_after_current());
                assert_eq!((p.shuffle(), p.repeat()), (shuffle, repeat));
                assert_eq!(step(&mut p, Advance::Auto), None);
                p.set_manual_advance(false);
                assert_eq!(step(&mut p, Advance::Auto), None);
                assert_eq!(step(&mut p, Advance::Manual), None);
                assert_eq!(p.previous(), None);
                assert_eq!(p.jump(10), None);
                p.enqueue(1);
                p.clear_queue();
                assert!(p.queue().is_empty() && p.queue_position(1).is_none());
                assert_eq!(p.total_duration(), (Duration::ZERO, false));
                assert_eq!(p.selected_duration(), (Duration::ZERO, false));
                assert!(p.filter("").is_empty() && p.filter("a").is_empty());
            }
        }
        assert!(Playlist::new().is_empty());
        assert!(Playlist::default().is_empty());
    }

    #[test]
    fn single_entry_in_every_mode() {
        for shuffle in [false, true] {
            for repeat in [false, true] {
                for manual in [false, true] {
                    let mut p = list(&["a"]);
                    p.set_shuffle(shuffle);
                    p.set_repeat(repeat);
                    p.set_manual_advance(manual);
                    assert_eq!(step(&mut p, Advance::Manual), Some(0));
                    let again = repeat.then_some(0);
                    for _ in 0..3 {
                        assert_eq!(step(&mut p, Advance::Auto), again);
                        assert_eq!(step(&mut p, Advance::Manual), again);
                        assert_eq!(p.previous(), Some(0));
                        assert_eq!(p.current(), Some(0));
                    }
                }
            }
        }
    }

    #[test]
    fn add_insert_and_update() {
        let mut p = list(&["a", "b"]);
        assert_eq!((p.cursor(), p.current()), (0, None));
        p.set_current(Some(1));
        p.set_cursor(1);
        p.insert(0, vec![entry("c")]);
        p.insert(99, vec![entry("d")]);
        assert_eq!(titles(&p), ["c", "a", "b", "d"]);
        assert_eq!((current_title(&p), p.cursor()), (Some("b"), 2));
        assert_eq!(p.add(vec![entry("e")]), 4..5);
        let mut ids: Vec<_> = p.entries().iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 5);
        assert!(!ids.contains(&0));

        let b = id(&p, 2);
        p.update(b, Some("B".into()), None);
        let updated = p.get(2).unwrap();
        assert_eq!((updated.title.as_str(), updated.duration), ("B", Some(Duration::from_secs(60))));
        assert!(updated.tags_loaded);
        p.update(b, None, Some(Duration::from_secs(5)));
        assert_eq!(p.get(2).unwrap().title, "B");
        assert_eq!(p.get(2).unwrap().duration, Some(Duration::from_secs(5)));
        p.clear();
        p.add(vec![entry("f")]);
        assert!(!ids.contains(&id(&p, 0)));
        assert_eq!(p.index_of(b), None);
    }

    #[test]
    fn remove_crop_clear_and_missing_files() {
        let mut p = list(&["a", "b", "c", "d", "e"]);
        p.select_only(1);
        p.toggle_selected(3);
        assert_eq!(p.remove_selected(), 2);
        assert_eq!(titles(&p), ["a", "c", "e"]);
        p.select_only(1);
        assert_eq!(p.crop_selected(), 2);
        assert_eq!(titles(&p), ["c"]);
        p.clear();
        assert!(p.is_empty());
        assert_eq!((p.current(), p.cursor()), (None, 0));

        let mut p = list(&["a", "gone", "b", "gone2"]);
        let mut seen = 0;
        let removed = p.remove_where(|e| {
            seen += 1;
            e.title.starts_with("gone")
        });
        assert_eq!((removed, seen), (2, 4));
        assert_eq!(titles(&p), ["a", "b"]);
        assert_eq!(p.index_of(id(&p, 1)), Some(1));
    }

    #[test]
    fn duplicates_keep_the_first() {
        let mut p = list(&["a", "b", "a", "c", "b", "a"]);
        let first = id(&p, 0);
        p.set_current(Some(4));
        assert_eq!(p.remove_duplicates(), 3);
        assert_eq!(titles(&p), ["a", "b", "c"]);
        assert_eq!(id(&p, 0), first);
        assert!(p.current().unwrap() < p.len());
    }

    #[test]
    fn removal_keeps_current_and_cursor_right() {
        let mut p = list(&["a", "b", "c", "d", "e"]);
        p.set_current(Some(2));
        p.set_cursor(3);
        p.remove_where(|e| e.title == "a" || e.title == "b");
        assert_eq!((current_title(&p), p.cursor()), (Some("c"), 1));
        p.remove_where(|e| e.title == "c");
        assert_eq!((current_title(&p), p.cursor()), (Some("d"), 0));
        p.set_current(Some(1));
        p.set_cursor(1);
        p.remove_where(|e| e.title == "e");
        assert_eq!((current_title(&p), p.cursor()), (Some("d"), 0));
        p.remove_where(|_| true);
        assert_eq!((p.current(), p.cursor()), (None, 0));
    }

    #[test]
    fn moving_the_selection_stops_at_the_edges() {
        let mut p = list(&["a", "b", "c", "d", "e"]);
        assert!(!p.move_selected(1));
        p.select_only(1);
        p.toggle_selected(3);
        p.set_current(Some(1));
        assert!(p.move_selected(-1));
        assert_eq!(titles(&p), ["b", "a", "d", "c", "e"]);
        assert_eq!((current_title(&p), p.cursor()), (Some("b"), 0));
        assert!(!p.move_selected(-1));
        assert!(p.move_selected(isize::MAX));
        assert_eq!(titles(&p), ["a", "c", "b", "e", "d"]);
        assert_eq!(p.selected_indices(), [2, 4]);
        assert!(!p.move_selected(1));
        assert!(!p.move_selected(0));
        assert!(p.move_selected(isize::MIN));
        assert_eq!(p.selected_indices(), [0, 2]);
        p.select_all();
        assert!(!p.move_selected(1) && !p.move_selected(-1));
    }

    #[test]
    fn selection_and_anchor() {
        let mut p = list(&["a", "b", "c", "d", "e"]);
        p.select_only(3);
        assert_eq!((p.cursor(), p.selected_indices()), (3, vec![3]));
        p.select_range_to(1);
        assert_eq!(p.selected_indices(), [1, 2, 3]);
        p.select_range_to(99);
        assert_eq!(p.selected_indices(), [3, 4]);
        p.toggle_selected(3);
        assert_eq!(p.selected_indices(), [4]);
        p.select_range_to(1);
        assert_eq!(p.selected_indices(), [1, 2, 3]);
        p.invert_selection();
        assert_eq!(p.selected_indices(), [0, 4]);
        p.select_all();
        assert_eq!(p.selected_indices().len(), 5);
        p.select_none();
        p.select_only(9);
        p.toggle_selected(9);
        assert!(p.selected_indices().is_empty());
        // The anchor follows its entry through a reorder.
        p.select_only(0);
        p.reverse();
        p.select_range_to(3);
        assert_eq!(p.selected_indices(), [3, 4]);
    }

    #[test]
    fn sort_by_title_is_natural_and_case_insensitive() {
        let mut p = list(&["track 10", "Track 2", "alpha", "Beta", "track 002", "10", "9", "éb", "Éa"]);
        p.set_current(Some(0));
        p.set_cursor(3);
        p.select_only(3);
        p.sort(SortKey::Title);
        assert_eq!(
            titles(&p),
            ["9", "10", "alpha", "Beta", "Track 2", "track 002", "track 10", "Éa", "éb"]
        );
        assert_eq!(current_title(&p), Some("track 10"));
        assert_eq!(p.get(p.cursor()).unwrap().title, "Beta");
        assert_eq!(p.selected_indices(), [p.cursor()]);
    }

    #[test]
    fn sort_by_file_name_and_path() {
        let at = |path: &str| Entry::new(Location::File(path.into()), path.to_string(), None);
        let mut p = Playlist::with_seed(1);
        p.add(vec![
            at("b/2.mp3"),
            at("a b/1.mp3"),
            at("a/10.mp3"),
            at("a/sub/0.mp3"),
            at("a/9.mp3"),
            Entry::new(Location::Url("http://h/x/3.mp3".into()), "url".into(), None),
        ]);
        p.sort(SortKey::FileName);
        assert_eq!(titles(&p), ["a/sub/0.mp3", "a b/1.mp3", "b/2.mp3", "url", "a/9.mp3", "a/10.mp3"]);
        p.sort(SortKey::Path);
        assert_eq!(titles(&p), ["a/9.mp3", "a/10.mp3", "a/sub/0.mp3", "a b/1.mp3", "b/2.mp3", "url"]);
    }

    #[test]
    fn reverse_and_randomize_keep_attachments() {
        let mut p = numbered(20);
        let before: Vec<String> = titles(&p).iter().map(|t| t.to_string()).collect();
        p.set_current(Some(4));
        p.set_cursor(6);
        p.reverse();
        assert_eq!(titles(&p)[0], "19");
        assert_eq!((p.current(), p.cursor()), (Some(15), 13));
        p.randomize();
        assert_ne!(titles(&p), before);
        assert_eq!(current_title(&p), Some("4"));
        assert_eq!(p.get(p.cursor()).unwrap().title, "6");
        let after = titles(&p).iter().map(|t| t.to_string()).collect();
        assert_eq!(sorted(after), sorted(before));
    }

    #[test]
    fn linear_order_and_repeat() {
        let mut p = list(&["a", "b", "c"]);
        assert_eq!(step(&mut p, Advance::Auto), Some(0));
        assert_eq!(step(&mut p, Advance::Auto), Some(1));
        assert_eq!(step(&mut p, Advance::Manual), Some(2));
        assert_eq!(step(&mut p, Advance::Auto), None);
        assert_eq!(p.current(), Some(2));
        p.set_repeat(true);
        assert_eq!(step(&mut p, Advance::Auto), Some(0));
        assert_eq!(p.previous(), Some(2));
        p.set_repeat(false);
        assert_eq!(p.previous(), Some(1));
        assert_eq!(p.previous(), Some(0));
        assert_eq!(p.previous(), Some(0));
        p.set_current(None);
        assert_eq!(p.previous(), Some(0));
        p.set_current(Some(7));
        assert_eq!(p.current(), None);
    }

    #[test]
    fn jump_is_clamped() {
        let mut p = numbered(25);
        assert_eq!(p.jump(10), Some(10));
        assert_eq!(p.jump(10), Some(20));
        assert_eq!(p.jump(10), Some(24));
        assert_eq!(p.jump(isize::MIN), Some(0));
        assert_eq!(p.jump(isize::MAX), Some(24));
        p.set_shuffle(true);
        assert_eq!(p.jump(-10), Some(14));
        let played = walk(&mut p, 24);
        assert!(!played.contains(&"14".to_string()));
    }

    #[test]
    fn stop_after_current_and_manual_advance() {
        let mut p = list(&["a", "b", "c"]);
        p.set_current(Some(0));
        p.set_stop_after_current(true);
        assert_eq!(p.peek_next(Advance::Manual), Some(1));
        assert_eq!(step(&mut p, Advance::Auto), None);
        assert!(!p.stop_after_current());
        assert_eq!(p.current(), Some(0));
        p.set_stop_after_current(true);
        assert_eq!(step(&mut p, Advance::Manual), Some(1));
        assert!(p.stop_after_current());
        p.set_stop_after_current(false);

        p.set_manual_advance(true);
        p.enqueue(id(&p, 2));
        assert_eq!(step(&mut p, Advance::Auto), None);
        p.set_repeat(true);
        assert_eq!(step(&mut p, Advance::Auto), Some(1));
        assert_eq!(p.queue().len(), 1);
        assert_eq!(step(&mut p, Advance::Manual), Some(2));
    }

    #[test]
    fn queue_plays_first() {
        let mut p = list(&["a", "b", "c", "d"]);
        p.set_current(Some(0));
        let (b, c, d) = (id(&p, 1), id(&p, 2), id(&p, 3));
        p.enqueue(d);
        p.enqueue(b);
        p.enqueue(c);
        p.enqueue(c);
        p.enqueue(999);
        assert_eq!(p.queue(), [d, b]);
        assert_eq!((p.queue_position(b), p.queue_position(c)), (Some(1), None));
        assert_eq!(step(&mut p, Advance::Auto), Some(3));
        assert_eq!(step(&mut p, Advance::Manual), Some(1));
        assert_eq!(step(&mut p, Advance::Auto), Some(2));
        p.enqueue(b);
        p.clear_queue();
        assert!(p.queue().is_empty());
    }

    #[test]
    fn removed_entries_leave_the_queue() {
        let mut p = list(&["a", "b", "c"]);
        let b = id(&p, 1);
        p.set_current(Some(0));
        p.enqueue(b);
        p.remove_where(|e| e.id == b);
        assert!(p.queue().is_empty());
        p.enqueue(b);
        assert!(p.queue().is_empty());
        assert_eq!(step(&mut p, Advance::Auto), Some(1));
        assert_eq!(current_title(&p), Some("c"));
    }

    #[test]
    fn shuffle_plays_each_once_from_the_current_entry() {
        let mut p = numbered(30);
        let visible: Vec<EntryId> = p.entries().iter().map(|e| e.id).collect();
        p.set_current(Some(12));
        p.set_shuffle(true);
        let mut played = vec!["12".to_string()];
        played.extend(walk(&mut p, 29));
        assert_eq!(step(&mut p, Advance::Manual), None);
        assert_eq!(step(&mut p, Advance::Auto), None);
        assert_eq!(current_title(&p), Some(played[29].as_str()));
        let mut unique = sorted(played.clone());
        unique.dedup();
        assert_eq!(unique.len(), 30);
        assert_ne!(played[1..], sorted(played[1..].to_vec()));
        assert_eq!(p.entries().iter().map(|e| e.id).collect::<Vec<_>>(), visible);

        for expected in played.iter().rev().skip(1) {
            p.previous();
            assert_eq!(current_title(&p), Some(expected.as_str()));
        }
        p.previous();
        assert_eq!(current_title(&p), Some("12"));
        assert_eq!(walk(&mut p, 29), played[1..]);
    }

    #[test]
    fn shuffle_with_no_current_entry() {
        let mut p = numbered(10);
        p.set_shuffle(true);
        p.set_shuffle(true);
        let mut played = walk(&mut p, 10);
        played = sorted(played);
        played.dedup();
        assert_eq!(played.len(), 10);
        p.set_current(None);
        let first = p.peek_next(Advance::Auto);
        assert_eq!(p.previous(), first);
        p.set_shuffle(false);
        let row = p.current().unwrap();
        assert_eq!(p.peek_next(Advance::Manual), (row + 1 < 10).then(|| row + 1));
    }

    #[test]
    fn shuffle_repeat_reshuffles_without_an_immediate_repeat() {
        for seed in 0..50 {
            let mut p = Playlist::with_seed(seed);
            p.add(["a", "b", "c"].iter().map(|t| entry(t)).collect());
            p.set_shuffle(true);
            p.set_repeat(true);
            let mut last = String::new();
            for _ in 0..6 {
                let cycle = walk(&mut p, 3);
                assert_ne!(cycle[0], last);
                last = cycle[2].clone();
                assert_eq!(sorted(cycle), ["a", "b", "c"]);
            }
        }
    }

    #[test]
    fn previous_stays_inside_the_new_cycle() {
        let mut p = numbered(5);
        p.set_shuffle(true);
        p.set_repeat(true);
        walk(&mut p, 5);
        let first = walk(&mut p, 1);
        p.previous();
        assert_eq!(current_title(&p), Some(first[0].as_str()));
    }

    #[test]
    fn added_entries_join_the_unplayed_part() {
        let mut positions = HashSet::new();
        for seed in 0..40 {
            let mut p = Playlist::with_seed(seed);
            p.add((0..6).map(|i| entry(&i.to_string())).collect());
            p.set_current(Some(0));
            p.set_shuffle(true);
            let mut played = vec!["0".to_string()];
            played.extend(walk(&mut p, 2));
            p.insert(0, vec![entry("new")]);
            let rest = walk(&mut p, 4);
            assert_eq!(step(&mut p, Advance::Manual), None);
            positions.insert(rest.iter().position(|t| t == "new").unwrap());
            played.extend(rest);
            assert_eq!(sorted(played), ["0", "1", "2", "3", "4", "5", "new"]);
        }
        assert_eq!(positions.len(), 4);
    }

    #[test]
    fn adding_at_the_end_of_a_cycle_continues_with_the_new_entry() {
        let mut p = numbered(3);
        p.set_shuffle(true);
        p.set_repeat(true);
        walk(&mut p, 3);
        p.add(vec![entry("new")]);
        assert_eq!(walk(&mut p, 1), ["new"]);
    }

    #[test]
    fn removal_leaves_the_rest_of_the_walk_alone() {
        let mut p = numbered(8);
        p.set_current(Some(0));
        p.set_shuffle(true);
        let full = {
            let mut titles = vec!["0".to_string()];
            titles.extend(walk(&mut p, 7));
            titles
        };
        for _ in 0..4 {
            p.previous();
        }
        assert_eq!(current_title(&p), Some(full[3].as_str()));
        let gone = [full[1].clone(), full[3].clone(), full[5].clone()];
        p.remove_where(|e| gone.contains(&e.title));
        p.previous();
        assert_eq!(current_title(&p), Some(full[2].as_str()));
        assert_eq!(walk(&mut p, 3), [full[4].clone(), full[6].clone(), full[7].clone()]);
    }

    #[test]
    fn removing_everything_while_shuffled() {
        for repeat in [false, true] {
            let mut p = numbered(6);
            p.set_shuffle(true);
            p.set_repeat(repeat);
            walk(&mut p, 6);
            p.enqueue(id(&p, 2));
            p.select_all();
            assert_eq!(p.remove_selected(), 6);
            assert_eq!(step(&mut p, Advance::Manual), None);
            assert_eq!(step(&mut p, Advance::Auto), None);
            assert_eq!(p.previous(), None);
            p.add(vec![entry("x"), entry("y")]);
            assert_eq!(sorted(walk(&mut p, 2)), ["x", "y"]);
        }
    }

    #[test]
    fn queued_entries_count_as_played_in_shuffle() {
        for seed in 0..30 {
            let mut p = Playlist::with_seed(seed);
            p.add((0..6).map(|i| entry(&i.to_string())).collect());
            p.set_current(Some(0));
            p.set_shuffle(true);
            p.enqueue(id(&p, 4));
            let mut played = vec!["0".to_string()];
            played.extend(walk(&mut p, 5));
            assert_eq!(played[1], "4");
            assert_eq!(step(&mut p, Advance::Manual), None);
            assert_eq!(sorted(played), ["0", "1", "2", "3", "4", "5"]);
        }
    }

    #[test]
    fn previous_after_a_queued_replay_returns_to_the_walk() {
        let mut p = numbered(5);
        p.set_current(Some(0));
        p.set_shuffle(true);
        let second = walk(&mut p, 1);
        p.enqueue(id(&p, 0));
        assert_eq!(walk(&mut p, 1), ["0"]);
        p.previous();
        assert_eq!(current_title(&p), Some(second[0].as_str()));
    }

    #[test]
    fn durations_with_unknown_lengths() {
        let mut p = list(&["a", "b"]);
        p.add(vec![Entry::new(Location::parse("http://radio/s"), "radio".into(), None)]);
        assert_eq!(p.total_duration(), (Duration::from_secs(120), true));
        assert_eq!(p.selected_duration(), (Duration::ZERO, false));
        p.select_only(0);
        assert_eq!(p.selected_duration(), (Duration::from_secs(60), false));
        p.toggle_selected(2);
        assert_eq!(p.selected_duration(), (Duration::from_secs(60), true));
    }

    #[test]
    fn filter_matches_all_words_in_any_case_and_script() {
        let mut p = list(&[
            "Beyoncé - Halo",
            "ÉCOLE nocturne",
            "坂本龍一 - 戦場のメリークリスマス",
            "Party 🎉 Mix",
            "Cafe\u{301} Tacvba",
            "ΟΔΟΣ",
        ]);
        p.add(vec![Entry::new(Location::parse("http://Radio.example/Jazz"), "Live".into(), None)]);
        assert_eq!(p.filter(""), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(p.filter("   \t "), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(p.filter("é"), [0, 1]);
        assert_eq!(p.filter("É"), [0, 1]);
        assert_eq!(p.filter("HALO  beyon"), [0]);
        assert_eq!(p.filter("halo école"), Vec::<usize>::new());
        assert_eq!(p.filter("メリー 坂本"), [2]);
        assert_eq!(p.filter("🎉 party"), [3]);
        assert_eq!(p.filter("CAFE\u{301}"), [4]);
        assert_eq!(p.filter("οδοσ"), [5]);
        assert_eq!(p.filter("jazz LIVE"), [6]);
        assert_eq!(p.filter("music halo"), [0]);
    }

    #[test]
    fn fifty_thousand_entries_sort_and_filter_quickly() {
        let mut p = Playlist::with_seed(3);
        p.add(
            (0..50_000)
                .map(|i| {
                    let n = (i * 7919) % 50_000;
                    let location = format!("C:/Music/Artist {}/Album {}/{n:05} Söng.mp3", n % 500, n % 37);
                    Entry::new(Location::File(location.into()), format!("Artist {} - Söng {n}", n % 500), None)
                })
                .collect(),
        );
        p.set_shuffle(true);
        p.set_current(Some(100));
        // Generous on purpose: each step takes a fraction of a second, and many times that when
        // the other tests share a core with it. A step that grew with the square of the list
        // would take minutes.
        let limit = Duration::from_secs(5);
        for key in [SortKey::Title, SortKey::FileName, SortKey::Path] {
            p.randomize();
            let start = Instant::now();
            p.sort(key);
            assert!(start.elapsed() < limit, "{key:?} took {:?}", start.elapsed());
        }
        let start = Instant::now();
        let found = p.filter("söng ARTIST 49");
        assert!(start.elapsed() < limit, "filter took {:?}", start.elapsed());
        assert!(!found.is_empty());
    }
}
