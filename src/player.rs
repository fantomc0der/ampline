//! The player controller: ties the playlist, the engine and the settings together and
//! implements the transport behavior (what Play, Previous, Next and the end of a track do).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::audio::engine::Engine;
use crate::config::{Config, EqConfig, PLAYLIST_FILE};
use crate::core::{Command, EqSettings, Event, Location, Preset, TrackId, TrackInfo};
use crate::eq_presets;
use crate::playlist::files::{self, PlaylistItem};
use crate::playlist::model::{Advance, Entry, EntryId, Playlist};
use crate::playlist::{scan, tags};
use crate::spotify::Stage;

/// Whether audio is playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlayState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// The track handed to the engine for playing now.
#[derive(Clone, Debug)]
struct Now {
    id: TrackId,
    entry: EntryId,
    /// Known once the engine reports the track audible.
    info: Option<TrackInfo>,
    /// Title announced by a stream.
    stream_title: Option<String>,
}

/// The track the engine was told to continue with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Planned {
    id: TrackId,
    entry: EntryId,
}

/// Balance values this close to the middle snap to it.
const BALANCE_SNAP: f32 = 0.1;
/// What the title line shows when there is no track.
pub const IDLE_TITLE: &str = concat!("ampline ", env!("CARGO_PKG_VERSION"));

pub struct Player {
    engine: Engine,
    events: Receiver<Event>,
    pub playlist: Playlist,
    pub config: Config,
    state: PlayState,
    now: Option<Now>,
    planned: Option<Planned>,
    /// Plans that were replaced but may already be on their way to the listener.
    stale_plans: VecDeque<Planned>,
    /// The planned track could not be opened; it is skipped when the current one ends.
    planned_failed: bool,
    /// The playing entry was removed from the playlist. `playlist.current()` then names
    /// the entry to play next, not the one being heard.
    detached: bool,
    /// Consecutive tracks that could not be played.
    failures: usize,
    next_id: TrackId,
    eq: EqSettings,
    fade: Option<Instant>,
    /// A position asked for, with the epoch of the command, shown until the engine
    /// has acted on that command.
    pending_position: Option<(Duration, u32)>,
    /// Offset to start at when the restored track is first played.
    resume_at: Option<(EntryId, Duration)>,
    notices: VecDeque<String>,
    /// The engine thread is gone (it panicked); nothing can be played any more.
    engine_lost: bool,
    tag_requests: Option<Sender<(EntryId, PathBuf)>>,
    tag_results: Receiver<(EntryId, Option<String>, Option<Duration>)>,
    /// Where the user stands with Spotify, for the playlists dialog.
    spotify_stage: Stage,
}

impl Player {
    /// Creates a player around a running engine, applying the saved settings.
    pub fn new(engine: Engine, events: Receiver<Event>, mut config: Config) -> Player {
        config.sanitize();
        let mut playlist = Playlist::new();
        playlist.set_shuffle(config.shuffle);
        playlist.set_repeat(config.repeat);
        playlist.set_manual_advance(config.manual_advance);
        let eq = config.eq.to_settings();
        let (tag_requests, tag_results) = spawn_tag_reader();
        let mut player = Player {
            engine,
            events,
            playlist,
            config,
            state: PlayState::Stopped,
            now: None,
            planned: None,
            stale_plans: VecDeque::new(),
            planned_failed: false,
            detached: false,
            failures: 0,
            next_id: 1,
            eq,
            fade: None,
            pending_position: None,
            resume_at: None,
            notices: VecDeque::new(),
            engine_lost: false,
            tag_requests,
            tag_results,
            spotify_stage: Stage::Idle,
        };
        player.engine.set_eq(&eq);
        player.apply_volume(1.0);
        player.engine.shared().set_balance(player.config.balance as f32 / 100.0);
        player
    }

    /// Where the user stands with Spotify.
    pub fn spotify_stage(&self) -> &Stage {
        &self.spotify_stage
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn eq(&self) -> &EqSettings {
        &self.eq
    }

    /// The next message for the status line, if any.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notices.pop_front()
    }

    /// Row of the entry being heard, unless it was removed from the playlist.
    pub fn playing_index(&self) -> Option<usize> {
        let now = self.now.as_ref().filter(|_| !self.detached)?;
        self.playlist.index_of(now.entry)
    }

    /// Queues a message for the status line.
    pub fn notice(&mut self, text: impl Into<String>) {
        if self.notices.len() < 32 {
            self.notices.push_back(text.into());
        }
    }

    fn fresh_id(&mut self) -> TrackId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // ---- Transport ----

    /// Play: starts when stopped, resumes when paused, restarts the track when playing.
    /// Returns false when there is nothing to play, so the caller can offer to open files.
    pub fn play(&mut self) -> bool {
        match self.state {
            PlayState::Paused => {
                self.engine.send(Command::Resume);
                self.state = PlayState::Playing;
                true
            }
            PlayState::Stopped | PlayState::Playing => {
                if self.playlist.current().is_none() {
                    self.playlist.advance(Advance::Manual);
                }
                if self.playlist.current().is_none() {
                    return false;
                }
                self.failures = 0;
                self.start_current(false);
                true
            }
        }
    }

    /// Pause: toggles between playing and paused; starts playback when stopped.
    pub fn pause(&mut self) -> bool {
        match self.state {
            PlayState::Playing => {
                self.cancel_fade();
                self.engine.send(Command::Pause);
                self.state = PlayState::Paused;
                true
            }
            PlayState::Paused => {
                self.engine.send(Command::Resume);
                self.state = PlayState::Playing;
                true
            }
            PlayState::Stopped => self.play(),
        }
    }

    /// Stop: silences at once and returns to the start of the track, which stays current.
    pub fn stop(&mut self) {
        self.cancel_fade();
        self.engine.send(Command::Stop);
        self.state = PlayState::Stopped;
        self.now = None;
        self.planned = None;
        self.stale_plans.clear();
        self.planned_failed = false;
        self.detached = false;
        self.failures = 0;
        self.pending_position = None;
    }

    /// Fades the volume out over the configured time, then stops.
    pub fn stop_with_fade(&mut self) {
        if self.state == PlayState::Playing && self.fade.is_none() {
            self.fade = Some(Instant::now());
        } else if self.state == PlayState::Paused {
            self.stop();
        }
    }

    fn cancel_fade(&mut self) {
        if self.fade.take().is_some() {
            self.apply_volume(1.0);
        }
    }

    pub fn toggle_stop_after_current(&mut self) -> bool {
        let on = !self.playlist.stop_after_current();
        self.playlist.set_stop_after_current(on);
        self.plan_next();
        on
    }

    /// Next: with repeat off on the last track, playback stops.
    pub fn next(&mut self) {
        // After the playing entry was removed, the pointer already names what follows.
        let found = if self.detached { self.playlist.current() } else { self.playlist.advance(Advance::Manual) };
        match found {
            Some(_) => self.moved(),
            None => self.stop(),
        }
    }

    /// Previous: always the previous track, even in the middle of one.
    pub fn previous(&mut self) {
        if self.playlist.previous().is_some() {
            self.moved();
        }
    }

    /// Moves the current track by rows (10 tracks back or forward).
    pub fn jump_tracks(&mut self, delta: isize) {
        if self.playlist.jump(delta).is_some() {
            self.moved();
        }
    }

    pub fn first_track(&mut self) {
        if !self.playlist.is_empty() {
            self.playlist.set_current(Some(0));
            self.moved();
        }
    }

    pub fn last_track(&mut self) {
        if let Some(last) = self.playlist.len().checked_sub(1) {
            self.playlist.set_current(Some(last));
            self.moved();
        }
    }

    /// The playlist pointer was moved by the user: play the entry it names, unless
    /// playback is stopped, in which case the entry is only selected.
    ///
    /// The pointer must already be where it belongs. Setting it again here would
    /// start a fresh shuffle order on every step.
    fn moved(&mut self) {
        self.failures = 0;
        if self.state == PlayState::Stopped {
            self.detached = false;
        } else {
            self.start_current(false);
        }
    }

    /// Plays a playlist row now, whatever the state.
    pub fn play_index(&mut self, index: usize) {
        if index < self.playlist.len() {
            self.playlist.set_current(Some(index));
            self.failures = 0;
            self.start_current(false);
        }
    }

    /// Hands the current playlist entry to the engine.
    fn start_current(&mut self, paused: bool) {
        self.cancel_fade();
        let Some(entry) = self.playlist.current().and_then(|i| self.playlist.get(i)) else {
            self.stop();
            return;
        };
        let (entry_id, location) = (entry.id, entry.location.clone());
        let start = match self.resume_at.take() {
            Some((id, offset)) if id == entry_id => offset,
            _ => Duration::ZERO,
        };
        let id = self.fresh_id();
        let epoch = self.engine.send(Command::Load { id, location, start, paused });
        self.now = Some(Now { id, entry: entry_id, info: None, stream_title: None });
        self.state = if paused { PlayState::Paused } else { PlayState::Playing };
        self.detached = false;
        self.planned = None;
        self.stale_plans.clear();
        self.planned_failed = false;
        self.pending_position = Some((start, epoch));
        self.plan_next();
    }

    /// Tells the engine which track follows the current one, if that changed.
    fn plan_next(&mut self) {
        if self.now.is_none() {
            return;
        }
        let index = if self.detached { self.playlist.current() } else { self.playlist.peek_next(Advance::Auto) };
        let wanted = index.and_then(|i| self.playlist.get(i)).map(|e| (e.id, e.location.clone()));
        if wanted.as_ref().map(|w| w.0) == self.planned.map(|p| p.entry) {
            return;
        }
        if let Some(old) = self.planned.take() {
            self.stale_plans.push_back(old);
            while self.stale_plans.len() > 4 {
                self.stale_plans.pop_front();
            }
        }
        self.planned_failed = false;
        match wanted {
            Some((entry, location)) => {
                let id = self.fresh_id();
                self.engine.send(Command::SetNext(Some((id, location))));
                self.planned = Some(Planned { id, entry });
            }
            None => {
                self.engine.send(Command::SetNext(None));
            }
        }
    }

    /// Call after any change to the playlist's content, order or modes.
    pub fn playlist_changed(&mut self) {
        if let Some(now) = &self.now
            && !self.detached
            && self.playlist.index_of(now.entry).is_none()
        {
            self.detached = true;
        }
        self.plan_next();
    }

    // ---- Seeking ----

    /// Length of the playing track, when known.
    pub fn duration(&self) -> Option<Duration> {
        let now = self.now.as_ref()?;
        now.info
            .as_ref()
            .and_then(|i| i.duration)
            .or_else(|| self.playlist.index_of(now.entry).and_then(|i| self.playlist.get(i)).and_then(|e| e.duration))
    }

    /// Whether the playing track can seek. Unknown until the engine has opened it.
    pub fn seekable(&self) -> bool {
        self.now.as_ref().and_then(|n| n.info.as_ref()).is_some_and(|i| i.seekable)
    }

    /// Position in the playing track.
    pub fn position(&self) -> Duration {
        if self.state == PlayState::Stopped {
            return Duration::ZERO;
        }
        match self.pending_position {
            Some((target, epoch)) if !self.engine.shared().acked(epoch) => target,
            _ => self.engine.shared().position(),
        }
    }

    pub fn seek_to(&mut self, target: Duration) {
        if self.state == PlayState::Stopped || !self.seekable() {
            return;
        }
        let target = match self.duration() {
            Some(duration) => target.min(duration),
            None => target,
        };
        let epoch = self.engine.send(Command::Seek(target));
        self.pending_position = Some((target, epoch));
    }

    /// Seeks relative to the current position, clamped to the track.
    pub fn seek_by(&mut self, seconds: i32) {
        let position = self.position();
        let delta = Duration::from_secs(seconds.unsigned_abs() as u64);
        let target = if seconds < 0 { position.saturating_sub(delta) } else { position.saturating_add(delta) };
        self.seek_to(target);
    }

    /// Seeks to a fraction of the track between 0 and 1.
    pub fn seek_to_fraction(&mut self, fraction: f32) {
        if let Some(duration) = self.duration() {
            let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
            self.seek_to(duration.mul_f32(fraction));
        }
    }

    /// Position as a fraction of the track, or `None` when the track cannot seek.
    pub fn seek_fraction(&self) -> Option<f32> {
        if !self.seekable() {
            return None;
        }
        let duration = self.duration()?.as_secs_f32();
        (duration > 0.0).then(|| (self.position().as_secs_f32() / duration).clamp(0.0, 1.0))
    }

    // ---- Volume and balance ----

    /// Volume in percent.
    pub fn volume(&self) -> u8 {
        self.config.volume
    }

    /// Sets the volume in percent, clamped. Returns the value set.
    pub fn set_volume(&mut self, percent: i32) -> u8 {
        self.config.volume = percent.clamp(0, 100) as u8;
        self.apply_volume(self.fade_gain());
        self.config.volume
    }

    /// Changes the volume by a number of steps of the configured size.
    pub fn volume_by(&mut self, steps: i8) -> u8 {
        let step = self.config.volume_step.max(1) as i32;
        self.set_volume(self.config.volume as i32 + steps as i32 * step)
    }

    /// Sends the volume to the output. The slider is squared so its lower half is usable.
    fn apply_volume(&mut self, fade: f32) {
        let linear = self.config.volume as f32 / 100.0;
        self.engine.shared().set_volume(linear * linear * fade);
    }

    /// Balance in percent: -100 is full left, 100 full right.
    pub fn balance(&self) -> i8 {
        self.config.balance
    }

    pub fn set_balance(&mut self, percent: i32) -> i8 {
        self.config.balance = percent.clamp(-100, 100) as i8;
        self.engine.shared().set_balance(self.config.balance as f32 / 100.0);
        self.config.balance
    }

    pub fn balance_by(&mut self, percent: i8) -> i8 {
        self.set_balance(self.config.balance as i32 + percent as i32)
    }

    /// Sets the balance from a slider position between -1 and 1, snapping to the middle.
    pub fn set_balance_fraction(&mut self, fraction: f32) -> i8 {
        let fraction = if fraction.is_finite() { fraction.clamp(-1.0, 1.0) } else { 0.0 };
        let snapped = if fraction.abs() < BALANCE_SNAP { 0.0 } else { fraction };
        self.set_balance((snapped * 100.0).round() as i32)
    }

    // ---- Modes ----

    pub fn toggle_shuffle(&mut self) -> bool {
        let on = !self.playlist.shuffle();
        self.playlist.set_shuffle(on);
        self.config.shuffle = on;
        self.plan_next();
        on
    }

    pub fn toggle_repeat(&mut self) -> bool {
        let on = !self.playlist.repeat();
        self.playlist.set_repeat(on);
        self.config.repeat = on;
        self.plan_next();
        on
    }

    pub fn toggle_manual_advance(&mut self) -> bool {
        let on = !self.playlist.manual_advance();
        self.playlist.set_manual_advance(on);
        self.config.manual_advance = on;
        self.plan_next();
        on
    }

    pub fn toggle_time_mode(&mut self) -> bool {
        self.config.time_remaining = !self.config.time_remaining;
        self.config.time_remaining
    }

    // ---- Equalizer ----

    /// Replaces the equalizer settings and sends them to the output.
    pub fn set_eq(&mut self, eq: EqSettings) {
        self.eq = eq.sanitized();
        self.config.eq = EqConfig::from_settings(&self.eq);
        self.engine.set_eq(&self.eq);
    }

    pub fn apply_preset(&mut self, preset: &Preset) {
        let mut eq = self.eq;
        eq.preamp_db = preset.preamp_db;
        eq.bands_db = preset.bands_db;
        self.set_eq(eq);
    }

    fn current_curve(&self, name: &str) -> Preset {
        Preset { name: name.to_string(), preamp_db: self.eq.preamp_db, bands_db: self.eq.bands_db }
    }

    /// Saves the current curve as a user preset, replacing one with the same name.
    pub fn save_preset(&mut self, name: &str) {
        let name = tags::clean_text(name);
        if name.is_empty() {
            return;
        }
        let preset = self.current_curve(&name);
        match self.config.presets.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&name)) {
            Some(existing) => *existing = preset,
            None => self.config.presets.push(preset),
        }
        self.config.sanitize();
    }

    pub fn delete_preset(&mut self, name: &str) {
        self.config.presets.retain(|p| p.name != name);
    }

    /// The name of the built-in or user preset the current curve matches, if any.
    pub fn matching_preset(&self) -> Option<String> {
        let same = |p: &Preset| {
            (p.preamp_db - self.eq.preamp_db).abs() < 0.05
                && p.bands_db.iter().zip(self.eq.bands_db).all(|(a, b)| (a - b).abs() < 0.05)
        };
        self.config.presets.iter().find(|p| same(p)).map(|p| p.name.clone()).or_else(|| {
            eq_presets::builtin().into_iter().find(|p| same(p)).map(|p| p.name)
        })
    }

    /// The key under which a per-track preset is stored: the file name or the address.
    fn auto_key(location: &Location) -> String {
        match location {
            Location::File(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Location::Url(url) | Location::Spotify(url) => url.clone(),
        }
    }

    fn now_location(&self) -> Option<&Location> {
        let now = self.now.as_ref()?;
        self.playlist.index_of(now.entry).and_then(|i| self.playlist.get(i)).map(|e| &e.location)
    }

    /// Saves the current curve as the preset loaded whenever the current track plays
    /// with "auto" on. Returns false when no track is playing.
    pub fn save_auto_preset(&mut self) -> bool {
        let Some(key) = self.now_location().map(Self::auto_key).filter(|k| !k.is_empty()) else {
            return false;
        };
        let preset = self.current_curve(&key);
        self.config.auto_presets.insert(key, preset);
        self.config.sanitize();
        true
    }

    fn load_auto_preset(&mut self) {
        if !self.eq.auto {
            return;
        }
        let preset = self.now_location().map(Self::auto_key).and_then(|key| self.config.auto_presets.get(&key).cloned());
        if let Some(preset) = preset {
            self.apply_preset(&preset);
        }
    }

    /// Adds the presets of an `.eqf` file to the user presets. Returns how many were read.
    pub fn import_presets(&mut self, path: &Path) -> anyhow::Result<usize> {
        let metadata = std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
        anyhow::ensure!(metadata.len() <= 4 * 1024 * 1024, "{} is too large to be a preset file", path.display());
        let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let presets = eq_presets::read_eqf(&bytes)?;
        let count = presets.len();
        for preset in presets {
            match self.config.presets.iter_mut().find(|p| p.name == preset.name) {
                Some(existing) => *existing = preset,
                None => self.config.presets.push(preset),
            }
        }
        self.config.sanitize();
        Ok(count)
    }

    /// Writes the current curve to an `.eqf` file, named after the file.
    pub fn export_preset(&self, path: &Path) -> anyhow::Result<()> {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Preset".to_string());
        let bytes = eq_presets::write_eqf(&[self.current_curve(&name)]);
        std::fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))
    }

    // ---- Playlist content ----

    /// Adds files, folders (searched for audio), playlists and stream addresses. With
    /// `replace` the playlist is emptied first and the first new entry plays.
    /// Returns how many entries were added.
    pub fn add_locations(&mut self, locations: Vec<Location>, replace: bool) -> usize {
        let mut entries = Vec::new();
        for location in locations {
            match location {
                Location::Url(_) | Location::Spotify(_) => entries.push(self.entry_for(location, None, None)),
                Location::File(path) => {
                    if path.is_dir() {
                        for file in scan::scan_dir(&path, true) {
                            entries.push(self.entry_for(Location::File(file), None, None));
                        }
                    } else if scan::is_playlist_file(&path) {
                        match files::load(&path) {
                            Ok(items) => {
                                for item in items {
                                    entries.push(self.entry_for(item.location, item.title, item.duration));
                                }
                            }
                            Err(error) => self.notice(format!("{error:#}")),
                        }
                    } else {
                        entries.push(self.entry_for(Location::File(absolute(&path)), None, None));
                    }
                }
            }
        }
        let count = entries.len();
        if replace {
            if count == 0 {
                return 0;
            }
            self.stop();
            self.playlist.clear();
        }
        let range = self.playlist.add(entries);
        self.request_tags(range.clone());
        if replace {
            self.playlist.set_current(Some(0));
            self.start_current(false);
        } else {
            if self.playlist.current().is_none() && self.state == PlayState::Stopped && count > 0 {
                self.playlist.set_current(Some(0));
            }
            self.playlist_changed();
        }
        count
    }

    fn entry_for(&self, location: Location, title: Option<String>, duration: Option<Duration>) -> Entry {
        let title = title.map(|t| tags::clean_text(&t)).filter(|t| !t.is_empty()).unwrap_or_else(|| tags::fallback_title(&location));
        Entry::new(location, title, duration)
    }

    /// Asks the background reader for the tags of file entries in a range of rows.
    fn request_tags(&mut self, range: std::ops::Range<usize>) {
        let Some(requests) = &self.tag_requests else { return };
        for index in range {
            if let Some(entry) = self.playlist.get(index)
                && let Location::File(path) = &entry.location
                && !entry.tags_loaded
            {
                let _ = requests.send((entry.id, path.clone()));
            }
        }
    }

    /// Replaces the playlist with the contents of a playlist file, without starting playback.
    pub fn load_playlist_file(&mut self, path: &Path) -> anyhow::Result<usize> {
        let items = files::load(path)?;
        self.stop();
        self.playlist.clear();
        let entries = items.into_iter().map(|i| self.entry_for(i.location, i.title, i.duration)).collect();
        let range = self.playlist.add(entries);
        let count = range.len();
        self.request_tags(range);
        self.playlist.set_current(if count > 0 { Some(0) } else { None });
        Ok(count)
    }

    fn playlist_items(&self) -> Vec<PlaylistItem> {
        self.playlist
            .entries()
            .iter()
            .map(|e| PlaylistItem { location: e.location.clone(), title: Some(e.title.clone()), duration: e.duration })
            .collect()
    }

    pub fn save_playlist_file(&self, path: &Path) -> anyhow::Result<()> {
        files::save(path, &self.playlist_items())
    }

    /// Removes entries whose file no longer exists. Streams are kept.
    pub fn remove_missing(&mut self) -> usize {
        let removed = self.playlist.remove_where(|e| match &e.location {
            Location::File(path) => !path.exists(),
            Location::Url(_) | Location::Spotify(_) => false,
        });
        self.playlist_changed();
        removed
    }

    // ---- Session ----

    /// Writes the settings and the playlist to the configuration folder.
    pub fn save_session(&mut self, dir: &Path) -> anyhow::Result<()> {
        self.config.shuffle = self.playlist.shuffle();
        self.config.repeat = self.playlist.repeat();
        self.config.manual_advance = self.playlist.manual_advance();
        self.config.eq = EqConfig::from_settings(&self.eq);
        self.config.current_index = self.playlist.current();
        self.config.position_secs = self.position().as_secs_f64();
        self.config.save(dir)?;
        files::save(&dir.join(PLAYLIST_FILE), &self.playlist_items())
    }

    /// Loads the playlist saved by [`Player::save_session`] and selects the track that
    /// was current. Playback stays stopped.
    pub fn restore_session(&mut self, dir: &Path) {
        let path = dir.join(PLAYLIST_FILE);
        if !path.is_file() {
            return;
        }
        let index = self.config.current_index;
        match self.load_playlist_file(&path) {
            Ok(_) => {
                let index = index.filter(|i| *i < self.playlist.len());
                if index.is_some() {
                    self.playlist.set_current(index);
                    self.playlist.set_cursor(index.unwrap_or(0));
                }
                if self.config.resume_position
                    && self.config.position_secs > 0.0
                    && let Some(entry) = index.and_then(|i| self.playlist.get(i))
                {
                    self.resume_at = Some((entry.id, Duration::from_secs_f64(self.config.position_secs)));
                }
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
    }

    // ---- Readouts ----

    /// Technical facts about the playing track, once the engine has opened it.
    pub fn info(&self) -> Option<&TrackInfo> {
        self.now.as_ref().and_then(|n| n.info.as_ref())
    }

    /// The time display: elapsed, or remaining with a leading minus when that mode is
    /// on and the length is known.
    pub fn time_text(&self) -> String {
        let position = self.position().as_secs();
        match self.duration() {
            Some(duration) if self.config.time_remaining && self.state != PlayState::Stopped => {
                let left = duration.as_secs().saturating_sub(position);
                format!("-{}:{:02}", left / 60, left % 60)
            }
            _ => format!("{}:{:02}", position / 60, position % 60),
        }
    }

    /// The title line: position in the playlist, title and length of the current entry,
    /// or the name and version of the program when there is none.
    pub fn title(&self) -> String {
        let playing = self.now.as_ref().filter(|_| !self.detached).and_then(|n| self.playlist.index_of(n.entry));
        let Some(index) = playing.or_else(|| self.playlist.current()) else {
            return IDLE_TITLE.to_string();
        };
        let Some(entry) = self.playlist.get(index) else { return IDLE_TITLE.to_string() };
        let stream_title = self.now.as_ref().filter(|n| n.entry == entry.id).and_then(|n| n.stream_title.as_deref());
        let title = match stream_title {
            Some(stream) if stream != entry.title => format!("{stream} [{}]", entry.title),
            _ => entry.title.clone(),
        };
        match entry.duration {
            Some(duration) => {
                let secs = duration.as_secs();
                format!("{}. {title} ({}:{:02})", index + 1, secs / 60, secs % 60)
            }
            None => format!("{}. {title}", index + 1),
        }
    }

    // ---- Engine events ----

    fn fade_gain(&self) -> f32 {
        match self.fade {
            Some(started) => {
                let length = Duration::from_millis(self.config.fade_out_ms.max(1) as u64);
                (1.0 - started.elapsed().as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0)
            }
            None => 1.0,
        }
    }

    /// Processes engine events, finished tag reads and the fade-out. Call once per frame.
    pub fn tick(&mut self) {
        if self.fade.is_some() {
            let gain = self.fade_gain();
            if gain <= 0.0 {
                self.stop();
            } else {
                self.apply_volume(gain);
            }
        }
        while let Ok((entry, title, duration)) = self.tag_results.try_recv() {
            self.playlist.update(entry, title, duration);
        }
        loop {
            match self.events.try_recv() {
                Ok(event) => self.handle_event(event),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.engine_lost = true;
                    break;
                }
            }
        }
    }

    /// True once the audio engine has stopped running, which only a bug in a decoder
    /// can cause. The program should save and exit.
    pub fn engine_lost(&self) -> bool {
        self.engine_lost
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::TrackStarted { id, info } => self.on_started(id, info),
            Event::TrackEnded { .. } => {}
            Event::PlaybackFinished => self.on_finished(),
            Event::TrackFailed { id, message } => self.on_failed(id, message),
            Event::StreamTitle { id, title } => {
                if let Some(now) = self.now.as_mut().filter(|n| n.id == id) {
                    now.stream_title = Some(title);
                }
            }
            Event::OutputError(message) => self.notice(message),
        }
    }

    fn on_started(&mut self, id: TrackId, info: TrackInfo) {
        if let Some(now) = self.now.as_mut().filter(|n| n.id == id) {
            now.info = Some(info.clone());
        } else if let Some(plan) = self.planned.filter(|p| p.id == id) {
            // The planned track followed on without a gap: move the playlist to it.
            self.planned = None;
            if self.detached {
                self.detached = false;
            } else {
                let advanced = self.playlist.advance(Advance::Auto);
                if advanced.and_then(|i| self.playlist.get(i)).map(|e| e.id) != Some(plan.entry) {
                    self.playlist.set_current(self.playlist.index_of(plan.entry));
                }
            }
            self.now = Some(Now { id, entry: plan.entry, info: Some(info.clone()), stream_title: None });
            self.pending_position = None;
        } else if let Some(plan) = self.stale_plans.iter().copied().find(|p| p.id == id) {
            // A plan that was replaced too late to stop: follow what is actually heard.
            self.playlist.set_current(self.playlist.index_of(plan.entry));
            self.detached = self.playlist.index_of(plan.entry).is_none();
            self.now = Some(Now { id, entry: plan.entry, info: Some(info.clone()), stream_title: None });
            self.planned = None;
            self.pending_position = None;
        } else {
            return;
        }
        self.failures = 0;
        if let Some(now) = &self.now
            && info.duration.is_some()
            && self.playlist.index_of(now.entry).and_then(|i| self.playlist.get(i)).is_some_and(|e| e.duration.is_none())
        {
            self.playlist.update(now.entry, None, info.duration);
        }
        self.load_auto_preset();
        self.plan_next();
    }

    /// The engine has nothing left to play.
    fn on_finished(&mut self) {
        if self.state == PlayState::Stopped {
            return;
        }
        self.planned = None;
        let failed = std::mem::take(&mut self.planned_failed);
        self.now = None;
        let next = if self.detached { self.playlist.current() } else { self.playlist.advance(Advance::Auto) };
        match next {
            Some(_) if failed => self.skip_unplayable(),
            // The plan did not reach the engine before the audio ran out: start it now.
            Some(_) => self.start_current(false),
            None => self.stop(),
        }
    }

    fn on_failed(&mut self, id: TrackId, message: String) {
        if self.planned.is_some_and(|p| p.id == id) {
            self.notice(message);
            self.planned_failed = true;
            return;
        }
        if self.now.as_ref().is_some_and(|n| n.id == id) {
            self.notice(message);
            self.skip_unplayable();
        }
    }

    /// The current entry cannot be played: move on, and give up once every entry has
    /// failed in a row.
    fn skip_unplayable(&mut self) {
        self.failures += 1;
        if self.failures >= self.playlist.len().max(1) {
            self.failures = 0;
            self.stop();
            self.notice("Nothing in the playlist could be played.");
            return;
        }
        match self.playlist.advance(Advance::Manual) {
            Some(_) => self.start_current(false),
            None => self.stop(),
        }
    }
}

/// An absolute form of a path, without touching the file system beyond the current folder.
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

type TagRequest = (EntryId, PathBuf);
type TagResult = (EntryId, Option<String>, Option<Duration>);

/// Starts the thread that reads tags so large playlists appear at once and fill in.
fn spawn_tag_reader() -> (Option<Sender<TagRequest>>, Receiver<TagResult>) {
    let (request_tx, request_rx) = mpsc::channel::<TagRequest>();
    let (result_tx, result_rx) = mpsc::channel::<TagResult>();
    let spawned = thread::Builder::new().name("ampline-tags".into()).spawn(move || {
        for (entry, path) in request_rx {
            let result = match tags::read_tags(&path) {
                Ok(info) => {
                    let has_title = info.title.is_some();
                    let fallback = tags::fallback_title(&Location::File(path));
                    (entry, has_title.then(|| tags::display_title(&info, &fallback)), info.duration)
                }
                Err(_) => (entry, None, None),
            };
            if result_tx.send(result).is_err() {
                break;
            }
        }
    });
    (spawned.ok().map(|_| request_tx), result_rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::engine::OutputKind;
    use crate::audio::testutil::write_wav;
    use crate::core::Frame;

    const RATE: u32 = 8_000;

    struct Rig {
        player: Player,
        dir: tempfile::TempDir,
    }

    /// Frames in each track of a rig: longer than the output ring holds, so the next
    /// track is not queued the moment the current one starts.
    const TRACK: u64 = 3 * RATE as u64;

    /// How much faster than real time the tests play audio. The engine thread looks
    /// for events every few milliseconds, so audio must not run away from it.
    const SPEED: f64 = 25.0;

    /// A player with `count` three-second tracks named 1.wav, 2.wav and so on.
    fn rig(count: usize) -> Rig {
        rig_with(count, Config::default())
    }

    fn rig_with(count: usize, config: Config) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut player = Player::new(engine, events, config);
        let locations = (1..=count).map(|n| track(dir.path(), &format!("{n}.wav"), TRACK)).collect();
        player.add_locations(locations, false);
        Rig { player, dir }
    }

    fn track(dir: &Path, name: &str, frames: u64) -> Location {
        let path = dir.join(name);
        write_wav(&path, RATE, frames, |f| (f % 1000) as i16);
        Location::File(path)
    }

    /// Pulls audio at [`SPEED`] times real time, like a very fast sound card.
    struct Pacer {
        begun: Instant,
        pulled: u64,
    }

    impl Pacer {
        fn new() -> Pacer {
            Pacer { begun: Instant::now(), pulled: 0 }
        }

        /// Pulls the audio that is due and returns how many frames held sound.
        fn pull(&mut self, player: &Player) -> usize {
            let due = (self.begun.elapsed().as_secs_f64() * RATE as f64 * SPEED) as u64;
            let mut buffer = [[0.0f32; 2] as Frame; 100];
            let mut sounded = 0;
            while self.pulled < due {
                sounded += player.engine().pull(&mut buffer);
                self.pulled += buffer.len() as u64;
            }
            thread::yield_now();
            sounded
        }
    }

    /// Plays audio until the condition holds.
    fn run(player: &mut Player, what: &str, done: impl Fn(&Player) -> bool) {
        let mut pacer = Pacer::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            player.tick();
            if done(player) {
                return;
            }
            pacer.pull(player);
            assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        }
    }

    /// Plays about this many frames of audio.
    fn play_for(player: &mut Player, frames: usize) {
        let mut pacer = Pacer::new();
        let mut played = 0;
        let deadline = Instant::now() + Duration::from_secs(20);
        while played < frames {
            player.tick();
            played += pacer.pull(player);
            assert!(Instant::now() < deadline, "timed out playing audio");
        }
        thread::sleep(Duration::from_millis(10));
        player.tick();
    }

    fn started(player: &Player) -> bool {
        player.info().is_some()
    }

    fn current(player: &Player) -> Option<usize> {
        player.playlist.current()
    }

    #[test]
    fn play_on_an_empty_playlist_reports_nothing_to_play() {
        let mut rig = rig(0);
        assert!(!rig.player.play());
        assert!(!rig.player.pause());
        assert_eq!(rig.player.state(), PlayState::Stopped);
        rig.player.next();
        rig.player.previous();
        rig.player.jump_tracks(10);
        rig.player.first_track();
        rig.player.last_track();
        rig.player.seek_by(5);
        rig.player.stop_with_fade();
        rig.player.stop();
        rig.player.play_index(3);
        rig.player.tick();
        assert_eq!(rig.player.title(), IDLE_TITLE);
        assert_eq!(rig.player.time_text(), "0:00");
        assert_eq!(rig.player.seek_fraction(), None);
    }

    #[test]
    fn play_pause_and_stop_follow_the_classic_rules() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        assert!(p.play());
        assert_eq!(p.state(), PlayState::Playing);
        assert_eq!(current(p), Some(0));
        run(p, "track 1 audible", started);
        play_for(p, 2_000);
        assert!(p.position() >= Duration::from_millis(200));

        p.pause();
        assert_eq!(p.state(), PlayState::Paused);
        let paused_at = p.position();
        p.pause();
        assert_eq!(p.state(), PlayState::Playing);
        assert!(p.position() >= paused_at);

        // Play while playing restarts the track.
        play_for(p, 1_000);
        p.play();
        assert_eq!(current(p), Some(0));
        assert_eq!(p.position(), Duration::ZERO);

        // Play while paused resumes without restarting.
        run(p, "restarted track audible", started);
        play_for(p, 2_000);
        p.pause();
        let paused_at = p.position();
        p.play();
        assert_eq!(p.state(), PlayState::Playing);
        assert!(p.position() >= paused_at);

        p.stop();
        assert_eq!(p.state(), PlayState::Stopped);
        assert_eq!(p.position(), Duration::ZERO);
        assert_eq!(current(p), Some(0), "the track stays current");
        assert_eq!(p.time_text(), "0:00");

        // Pause while stopped starts playback.
        assert!(p.pause());
        assert_eq!(p.state(), PlayState::Playing);
    }

    #[test]
    fn previous_always_goes_back_and_restarts_the_first_track() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        p.play_index(1);
        run(p, "track 2 audible", started);
        play_for(p, 4_000);
        p.previous();
        assert_eq!(current(p), Some(0), "previous mid-track goes to the previous track");
        assert_eq!(p.state(), PlayState::Playing);
        run(p, "track 1 audible", started);
        play_for(p, 3_000);
        p.previous();
        assert_eq!(current(p), Some(0), "on the first track with repeat off it restarts");
        assert_eq!(p.position(), Duration::ZERO);
        p.toggle_repeat();
        p.previous();
        assert_eq!(current(p), Some(2), "with repeat on it wraps to the last track");
    }

    #[test]
    fn next_and_previous_while_stopped_only_select() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        assert_eq!(current(p), Some(0), "the first entry added is current");
        p.next();
        assert_eq!(current(p), Some(1));
        assert_eq!(p.state(), PlayState::Stopped);
        p.previous();
        assert_eq!(current(p), Some(0));
        assert_eq!(p.state(), PlayState::Stopped);
        p.jump_tracks(10);
        assert_eq!(current(p), Some(2), "a jump is clamped to the list");
        p.jump_tracks(-10);
        assert_eq!(current(p), Some(0));
        p.last_track();
        assert_eq!(current(p), Some(2));
        p.first_track();
        assert_eq!(current(p), Some(0));
        assert_eq!(p.state(), PlayState::Stopped);
        assert!(p.title().starts_with("1. 1"));
    }

    #[test]
    fn next_on_the_last_track_stops_unless_repeat_is_on() {
        let mut rig = rig(2);
        let p = &mut rig.player;
        p.play_index(1);
        p.next();
        assert_eq!(p.state(), PlayState::Stopped);
        assert_eq!(current(p), Some(1));
        p.toggle_repeat();
        p.play_index(1);
        p.next();
        assert_eq!(p.state(), PlayState::Playing);
        assert_eq!(current(p), Some(0));
    }

    #[test]
    fn tracks_advance_by_themselves_and_stop_at_the_end() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        p.play();
        run(p, "track 2 current", |p| current(p) == Some(1) && started(p));
        assert_eq!(p.state(), PlayState::Playing);
        assert!(p.position() < Duration::from_millis(2_500), "position restarts with the new track");
        run(p, "track 3 current", |p| current(p) == Some(2));
        run(p, "stopped at the end", |p| p.state() == PlayState::Stopped);
        assert_eq!(current(p), Some(2), "the last track stays current");
        assert_eq!(p.take_notice(), None);
    }

    #[test]
    fn repeat_wraps_to_the_first_track() {
        let mut rig = rig(2);
        let p = &mut rig.player;
        p.toggle_repeat();
        p.play_index(1);
        run(p, "wrapped to track 1", |p| current(p) == Some(0) && started(p));
        assert_eq!(p.state(), PlayState::Playing);
        run(p, "on to track 2 again", |p| current(p) == Some(1));
    }

    #[test]
    fn manual_advance_plays_one_track_and_with_repeat_loops_it() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        p.toggle_manual_advance();
        p.play_index(1);
        run(p, "stopped after one track", |p| p.state() == PlayState::Stopped);
        assert_eq!(current(p), Some(1));

        p.toggle_repeat();
        p.play_index(1);
        run(p, "track 2 audible", started);
        play_for(p, TRACK as usize + 4_000);
        assert_eq!(p.state(), PlayState::Playing);
        assert_eq!(current(p), Some(1), "the same track plays again");
        assert!(p.position() < Duration::from_millis(2_900));
        // Next still moves on by hand.
        p.next();
        assert_eq!(current(p), Some(2));
    }

    #[test]
    fn stop_after_current_is_one_shot() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        p.play();
        run(p, "track 1 audible", started);
        assert!(p.toggle_stop_after_current());
        run(p, "stopped after track 1", |p| p.state() == PlayState::Stopped);
        assert_eq!(current(p), Some(0), "the pointer stays on the finished track");
        assert!(!p.playlist.stop_after_current(), "the flag clears itself");
        p.play();
        run(p, "plays on normally afterwards", |p| current(p) == Some(1));
    }

    #[test]
    fn seeking_is_clamped_to_the_track() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, Config::default());
        p.add_locations(vec![track(dir.path(), "long.wav", 30 * RATE as u64), track(dir.path(), "b.wav", RATE as u64)], false);
        p.seek_by(5);
        assert_eq!(p.position(), Duration::ZERO, "seeking while stopped does nothing");
        p.play();
        run(&mut p, "audible", started);
        assert_eq!(p.duration(), Some(Duration::from_secs(30)));

        p.seek_to(Duration::ZERO);
        p.seek_by(5);
        p.seek_by(5);
        assert_eq!(p.position(), Duration::from_secs(10), "quick presses add up");
        p.seek_by(-60);
        assert_eq!(p.position(), Duration::ZERO);
        p.seek_to_fraction(0.5);
        assert_eq!(p.position(), Duration::from_secs(15));
        play_for(&mut p, 400);
        let position = p.position();
        assert!(position >= Duration::from_secs(15) && position < Duration::from_secs(16), "{position:?}");
        assert!((p.seek_fraction().unwrap() - 0.5).abs() < 0.02);
        p.seek_to_fraction(f32::NAN);
        assert_eq!(p.position(), Duration::ZERO);

        // Past the end is clamped to the end, and the next track follows.
        p.seek_by(i32::MAX);
        assert_eq!(p.position(), Duration::from_secs(30));
        run(&mut p, "next track after seeking to the end", |p| current(p) == Some(1));
    }

    #[test]
    fn volume_and_balance_step_and_clamp() {
        let mut rig = rig(0);
        let p = &mut rig.player;
        assert_eq!(p.volume(), 78);
        assert_eq!(p.volume_by(1), 80);
        assert_eq!(p.volume_by(100), 100);
        assert_eq!(p.engine().shared().volume(), 1.0);
        assert_eq!(p.volume_by(-128), 0);
        assert_eq!(p.engine().shared().volume(), 0.0);
        assert_eq!(p.set_volume(50), 50);
        assert_eq!(p.engine().shared().volume(), 0.25, "the slider is squared");
        assert_eq!(p.set_volume(i32::MAX), 100);
        assert_eq!(p.set_volume(i32::MIN), 0);

        assert_eq!(p.balance_by(-5), -5);
        assert_eq!(p.balance_by(-128), -100);
        assert_eq!(p.engine().shared().balance(), -1.0);
        assert_eq!(p.balance_by(127), 27);
        assert_eq!(p.set_balance(1000), 100);
        assert_eq!(p.set_balance_fraction(0.05), 0, "near the middle snaps to it");
        assert_eq!(p.set_balance_fraction(-0.5), -50);
        assert_eq!(p.set_balance_fraction(f32::NAN), 0);
        assert_eq!(p.engine().shared().balance(), 0.0);
    }

    #[test]
    fn stop_with_fade_lowers_the_volume_then_stops_and_restores_it() {
        let config = Config { fade_out_ms: 300, volume: 100, ..Config::default() };
        let mut rig = rig_with(2, config);
        let p = &mut rig.player;
        p.stop_with_fade();
        assert_eq!(p.state(), PlayState::Stopped, "nothing to fade while stopped");
        p.play();
        run(p, "audible", started);
        p.stop_with_fade();
        assert_eq!(p.state(), PlayState::Playing);
        thread::sleep(Duration::from_millis(150));
        p.tick();
        let during = p.engine().shared().volume();
        assert!(during > 0.0 && during < 1.0, "fading: {during}");
        thread::sleep(Duration::from_millis(200));
        p.tick();
        assert_eq!(p.state(), PlayState::Stopped);
        assert_eq!(p.engine().shared().volume(), 1.0, "volume is restored for the next play");
        assert_eq!(p.volume(), 100);
        assert_eq!(current(p), Some(0));

        // Pausing in the middle of a fade cancels it.
        p.play();
        run(p, "audible again", started);
        p.stop_with_fade();
        p.pause();
        assert_eq!(p.state(), PlayState::Paused);
        thread::sleep(Duration::from_millis(350));
        p.tick();
        assert_eq!(p.state(), PlayState::Paused);
        assert_eq!(p.engine().shared().volume(), 1.0);
    }

    #[test]
    fn shuffle_can_be_toggled_mid_track_and_plays_everything_once() {
        let mut rig = rig(5);
        let p = &mut rig.player;
        p.play_index(2);
        run(p, "audible", started);
        assert!(p.toggle_shuffle());
        let mut heard = vec![2];
        for _ in 0..4 {
            let before = current(p);
            run(p, "another track", |p| current(p) != before);
            heard.push(current(p).unwrap());
        }
        heard.sort_unstable();
        assert_eq!(heard, vec![0, 1, 2, 3, 4], "every track once before any repeats");
        run(p, "stopped after the shuffled pass", |p| p.state() == PlayState::Stopped);
        assert!(!p.toggle_shuffle());
    }

    #[test]
    fn next_and_previous_walk_one_shuffle_order() {
        let mut rig = rig(6);
        let p = &mut rig.player;
        p.toggle_shuffle();
        p.play_index(2);
        let mut walk = vec![2];
        for _ in 0..5 {
            p.next();
            walk.push(current(p).unwrap());
        }
        let mut sorted = walk.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2, 3, 4, 5], "Next visits every track once: {walk:?}");
        // Previous retraces the same order and stays on its first entry.
        for step in (0..5).rev() {
            p.previous();
            assert_eq!(current(p), Some(walk[step]), "back to step {step} of {walk:?}");
        }
        p.previous();
        assert_eq!(current(p), Some(2));
        // Forward again follows the same order, and Play does not reshuffle either.
        p.next();
        assert_eq!(current(p), Some(walk[1]));
        p.play();
        p.next();
        assert_eq!(current(p), Some(walk[2]));
        // The same holds while stopped, where the tracks are only selected.
        p.stop();
        p.next();
        assert_eq!((current(p), p.state()), (Some(walk[3]), PlayState::Stopped));
        p.previous();
        assert_eq!(current(p), Some(walk[2]));
        // With repeat off the walk ends after the last entry.
        for _ in 0..3 {
            p.next();
        }
        assert_eq!(current(p), Some(walk[5]));
        p.play();
        p.next();
        assert_eq!(p.state(), PlayState::Stopped, "the end of the shuffled list stops playback");
    }

    #[test]
    fn a_failed_pass_does_not_count_against_the_next_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, Config::default());
        let bad = dir.path().join("bad.mp3");
        std::fs::write(&bad, "not audio").unwrap();
        p.add_locations(vec![Location::File(bad), track(dir.path(), "good.wav", TRACK)], false);
        // One failure, then the user stops: the count starts over.
        p.play();
        run(&mut p, "skipped to the good track", |p| current(p) == Some(1) && started(p));
        p.stop();
        while p.take_notice().is_some() {}
        p.play_index(0);
        run(&mut p, "skipped to the good track again", |p| current(p) == Some(1) && started(p));
        assert_eq!(p.state(), PlayState::Playing);
        let mut notices = Vec::new();
        while let Some(notice) = p.take_notice() {
            notices.push(notice);
        }
        assert_eq!(notices.len(), 1, "only the unplayable file is reported: {notices:?}");
    }

    #[test]
    fn a_following_stream_that_fails_after_the_track_ended_is_skipped() {
        // The server hangs up without answering, after the track before it has ended.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let keep = thread::spawn(move || {
            let socket = listener.accept();
            thread::sleep(Duration::from_millis(400));
            drop(socket);
        });
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, Config::default());
        p.add_locations(
            vec![track(dir.path(), "a.wav", 2_000), Location::Url(format!("http://{address}/")), track(dir.path(), "c.wav", TRACK)],
            false,
        );
        p.play();
        run(&mut p, "the track after the dead stream", |p| current(p) == Some(2) && started(p));
        run(&mut p, "the end of the list", |p| p.state() == PlayState::Stopped);
        let _ = keep.join();
    }

    #[test]
    fn a_playlist_of_unplayable_files_stops_after_one_pass() {
        for repeat in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
            let mut p = Player::new(engine, events, Config::default());
            let bad: Vec<Location> = (0..4)
                .map(|n| {
                    let path = dir.path().join(format!("bad{n}.mp3"));
                    std::fs::write(&path, "not audio").unwrap();
                    Location::File(path)
                })
                .collect();
            p.add_locations(bad, false);
            if repeat {
                p.toggle_repeat();
            }
            p.play();
            run(&mut p, "gave up", |p| p.state() == PlayState::Stopped);
            let mut notices = Vec::new();
            while let Some(notice) = p.take_notice() {
                notices.push(notice);
            }
            assert!(notices.len() <= 5, "one pass only (repeat {repeat}): {notices:?}");
            assert!(!notices.is_empty());
            p.tick();
            assert_eq!(p.state(), PlayState::Stopped);
        }
    }

    #[test]
    fn unplayable_files_between_good_ones_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, Config::default());
        let bad = dir.path().join("bad.mp3");
        std::fs::write(&bad, "not audio").unwrap();
        let missing = Location::File(dir.path().join("missing.wav"));
        p.add_locations(
            vec![track(dir.path(), "a.wav", 4_000), Location::File(bad), missing, track(dir.path(), "d.wav", 4_000)],
            false,
        );
        p.play();
        run(&mut p, "reached the last track", |p| current(p) == Some(3) && started(p));
        assert_eq!(p.state(), PlayState::Playing);
        run(&mut p, "stopped at the end", |p| p.state() == PlayState::Stopped);
        let mut notices = 0;
        while p.take_notice().is_some() {
            notices += 1;
        }
        assert_eq!(notices, 2, "one message per unplayable file");
    }

    #[test]
    fn removing_the_playing_entry_keeps_it_playing_then_moves_to_its_replacement() {
        let mut rig = rig(4);
        let p = &mut rig.player;
        p.play_index(1);
        run(p, "audible", started);
        p.playlist.select_only(1);
        assert_eq!(p.playlist.remove_selected(), 1);
        p.playlist_changed();
        assert_eq!(p.state(), PlayState::Playing, "the removed track plays to its end");
        assert_eq!(p.playlist.len(), 3);
        assert_eq!(current(p), Some(1), "the row now holds what was track 3");
        let replacement = p.playlist.get(1).unwrap().title.clone();
        assert_eq!(replacement, "3");
        assert!(p.title().starts_with("2. 3"), "{}", p.title());
        run(p, "replacement audible", |p| started(p) && !p.detached);
        assert_eq!(current(p), Some(1));
        run(p, "then the one after", |p| current(p) == Some(2));

        // Clearing the playlist while playing stops when the track ends.
        p.playlist.clear();
        p.playlist_changed();
        assert_eq!(p.state(), PlayState::Playing);
        run(p, "stopped with nothing left", |p| p.state() == PlayState::Stopped);
        assert_eq!(p.title(), IDLE_TITLE);
    }

    #[test]
    fn next_after_removing_the_playing_entry_plays_its_replacement() {
        let mut rig = rig(3);
        let p = &mut rig.player;
        p.play_index(0);
        run(p, "audible", started);
        p.playlist.select_only(0);
        p.playlist.remove_selected();
        p.playlist_changed();
        p.next();
        assert_eq!(current(p), Some(0));
        assert_eq!(p.playlist.get(0).unwrap().title, "2");
        assert_eq!(p.state(), PlayState::Playing);
    }

    #[test]
    fn time_display_shows_elapsed_or_remaining() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, Config::default());
        p.add_locations(vec![track(dir.path(), "long.wav", 125 * RATE as u64)], false);
        assert_eq!(p.time_text(), "0:00");
        assert!(p.toggle_time_mode());
        assert_eq!(p.time_text(), "0:00", "stopped: no remaining time");
        p.play();
        run(&mut p, "audible", started);
        assert_eq!(p.time_text(), "-2:05");
        p.seek_to(Duration::from_secs(65));
        assert_eq!(p.time_text(), "-1:00");
        assert!(!p.toggle_time_mode());
        assert_eq!(p.time_text(), "1:05");
        assert_eq!(p.title(), "1. long (2:05)");
    }

    #[test]
    fn unknown_length_falls_back_to_elapsed_time_and_no_seek_bar() {
        let mut rig = rig(1);
        let p = &mut rig.player;
        p.toggle_time_mode();
        p.play();
        // Before the engine reports the track, nothing is known about it.
        assert_eq!(p.seek_fraction(), None);
        assert!(!p.seekable());
        let text = p.time_text();
        assert!(text == "0:00" || text == "-0:01", "{text}");
        p.seek_by(5);
        assert_eq!(p.position(), Duration::ZERO, "no seeking before the track is known to seek");
    }

    #[test]
    fn folders_and_playlists_expand_and_titles_come_from_tags_or_names() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("music");
        std::fs::create_dir_all(music.join("sub")).unwrap();
        track(&music, "10 ten.wav", 100);
        track(&music, "2 two.wav", 100);
        track(&music.join("sub"), "deep_track.wav", 100);
        std::fs::write(music.join("notes.txt"), "x").unwrap();
        let list = dir.path().join("list.m3u");
        std::fs::write(&list, "#EXTM3U\n#EXTINF:12,From The List\nmusic/2 two.wav\nhttp://radio.example/stream\n").unwrap();

        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, Config::default());
        assert_eq!(p.add_locations(vec![Location::File(music.clone())], false), 3);
        let titles: Vec<&str> = p.playlist.entries().iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["2 two", "10 ten", "deep track"], "natural order, text files ignored");
        assert_eq!(p.state(), PlayState::Stopped, "adding does not start playback");

        assert_eq!(p.add_locations(vec![Location::File(list)], false), 2);
        let entry = p.playlist.get(3).unwrap();
        assert_eq!(entry.title, "From The List");
        assert_eq!(entry.duration, Some(Duration::from_secs(12)));
        assert_eq!(entry.location, Location::File(music.join("2 two.wav")));
        assert!(p.playlist.get(4).unwrap().location.is_url());

        // Replacing with nothing usable leaves the playlist alone.
        assert_eq!(p.add_locations(vec![Location::File(dir.path().join("empty-dir-that-is-missing"))], false), 1);
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        assert_eq!(p.add_locations(vec![Location::File(dir.path().join("empty"))], true), 0);
        assert_eq!(p.playlist.len(), 6);

        // Replacing starts the first new entry.
        assert_eq!(p.add_locations(vec![Location::File(music.join("sub"))], true), 1);
        assert_eq!(p.playlist.len(), 1);
        assert_eq!(p.state(), PlayState::Playing);

        // Lengths arrive from the background tag reader.
        run(&mut p, "duration read", |p| p.playlist.get(0).unwrap().duration.is_some());
        assert_eq!(p.remove_missing(), 0);
        std::fs::remove_file(music.join("sub").join("deep_track.wav")).ok();
    }

    #[test]
    fn session_round_trips_playlist_position_and_settings() {
        let config_dir = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        {
            let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
            let mut p = Player::new(engine, events, Config::default());
            p.add_locations(
                vec![track(dir.path(), "a.wav", RATE as u64), track(dir.path(), "b.wav", 20 * RATE as u64), Location::Url("http://radio.example/live".into())],
                false,
            );
            p.set_volume(40);
            p.set_balance(-30);
            p.toggle_shuffle();
            p.toggle_repeat();
            p.toggle_time_mode();
            let mut eq = *p.eq();
            eq.enabled = true;
            eq.bands_db[2] = 6.0;
            eq.preamp_db = -3.0;
            p.set_eq(eq);
            p.save_preset("  Mine\u{1b}[31m  ");
            p.config.resume_position = true;
            p.play_index(1);
            run(&mut p, "audible", started);
            p.seek_to(Duration::from_secs(7));
            p.save_session(config_dir.path()).unwrap();
        }
        let (config, note) = Config::load(config_dir.path());
        assert_eq!(note, crate::config::LoadNote::Loaded);
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut p = Player::new(engine, events, config);
        p.restore_session(config_dir.path());
        assert_eq!(p.playlist.len(), 3);
        assert_eq!(current(&p), Some(1));
        assert_eq!(p.playlist.cursor(), 1);
        assert_eq!(p.state(), PlayState::Stopped, "restoring does not start playback");
        assert_eq!(p.volume(), 40);
        assert_eq!(p.balance(), -30);
        assert_eq!(p.engine().shared().balance(), -0.3);
        assert!(p.playlist.shuffle() && p.playlist.repeat());
        assert!(p.config.time_remaining);
        assert!(p.eq().enabled);
        assert_eq!(p.eq().bands_db[2], 6.0);
        assert_eq!(p.eq().preamp_db, -3.0);
        assert_eq!(p.config.presets.len(), 1);
        assert_eq!(p.config.presets[0].name, "Mine", "escape sequences never reach a stored name");
        assert_eq!(p.matching_preset().as_deref(), Some("Mine"));
        assert_eq!(p.playlist.get(0).unwrap().title, "a");
        assert!(p.playlist.get(2).unwrap().location.is_url());

        // The saved offset applies to the first play of the restored track only.
        p.play();
        run(&mut p, "audible", started);
        let position = p.position();
        assert!(position >= Duration::from_secs(7) && position < Duration::from_secs(8), "{position:?}");
        p.play();
        assert_eq!(p.position(), Duration::ZERO);
    }

    #[test]
    fn restoring_tolerates_a_missing_or_stale_session() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let config = Config { current_index: Some(99), position_secs: 50.0, resume_position: true, ..Config::default() };
        let mut p = Player::new(engine, events, config);
        p.restore_session(dir.path());
        assert!(p.playlist.is_empty());
        std::fs::write(dir.path().join(PLAYLIST_FILE), "#EXTM3U\nmissing-file.wav\n").unwrap();
        p.restore_session(dir.path());
        assert_eq!(p.playlist.len(), 1);
        assert_eq!(current(&p), Some(0), "an index past the end falls back to the first entry");
        p.play();
        run(&mut p, "gave up on the missing file", |p| p.state() == PlayState::Stopped);
    }

    #[test]
    fn presets_apply_save_delete_import_and_export() {
        let mut rig = rig(1);
        let dir = rig.dir.path().to_path_buf();
        let p = &mut rig.player;
        let rock = eq_presets::builtin().into_iter().find(|x| x.name == "Rock").unwrap();
        p.apply_preset(&rock);
        assert_eq!(p.eq().bands_db, rock.bands_db);
        assert_eq!(p.matching_preset().as_deref(), Some("Rock"));
        assert!(!p.eq().enabled, "applying a preset does not switch the equalizer on");

        p.save_preset("Mine");
        p.save_preset("mine");
        p.save_preset("   ");
        assert_eq!(p.config.presets.len(), 1, "same name replaces, empty names are refused");
        let file = dir.join("out.eqf");
        p.export_preset(&file).unwrap();
        p.delete_preset("mine");
        assert!(p.config.presets.is_empty());
        assert_eq!(p.import_presets(&file).unwrap(), 1);
        assert_eq!(p.config.presets[0].name, "out");
        for (a, b) in p.config.presets[0].bands_db.iter().zip(rock.bands_db) {
            assert!((a - b).abs() <= 0.2, "{a} vs {b}");
        }
        assert!(p.import_presets(&dir.join("1.wav")).is_err());
        assert!(p.import_presets(&dir.join("nope.eqf")).is_err());
        assert!(p.export_preset(&dir.join("no-such-dir").join("x.eqf")).is_err());

        // Per-track presets load when "auto" is on.
        assert!(!p.save_auto_preset(), "nothing is playing");
        p.play();
        run(p, "audible", started);
        assert!(p.save_auto_preset());
        let mut eq = *p.eq();
        eq.bands_db = [0.0; 10];
        eq.auto = true;
        p.set_eq(eq);
        p.play();
        run(p, "audible again with its preset", |p| started(p) && p.eq().bands_db == rock.bands_db);
    }

    #[test]
    fn stream_titles_show_in_the_title_line() {
        let mut rig = rig(1);
        let p = &mut rig.player;
        p.play();
        run(p, "audible", started);
        let id = p.now.as_ref().unwrap().id;
        p.handle_event(Event::StreamTitle { id, title: "Artist - Song".into() });
        p.handle_event(Event::StreamTitle { id: id + 100, title: "Someone Else".into() });
        assert_eq!(p.title(), "1. Artist - Song [1] (0:03)");
        p.handle_event(Event::OutputError("device gone".into()));
        assert_eq!(p.take_notice().as_deref(), Some("device gone"));
        // Events for tracks that are no longer wanted are ignored.
        p.handle_event(Event::TrackStarted { id: 9_999, info: TrackInfo::default() });
        p.handle_event(Event::TrackFailed { id: 9_999, message: "x".into() });
        p.handle_event(Event::TrackEnded { id: 9_999 });
        assert_eq!(p.state(), PlayState::Playing);
        assert_eq!(p.take_notice(), None);
    }
}
