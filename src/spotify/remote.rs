//! The remote control: what turns the player's requests into calls to Spotify, and
//! what the device then does into updates for the player.
//!
//! [`Remote`] holds all of the reasoning and no thread: it is handed each request
//! with the time it arrived, and is told the time again whenever something may be
//! due. Its tests therefore run on made-up instants with a scripted [`Api`].
//! [`Client`] is the thread around it, started by the first request that needs
//! Spotify.
//!
//! A track is played by telling a device to play that one track. Spotify reports
//! back only when asked, and what it reports can be a few seconds old, so:
//!
//! - The position shown is a clock kept here ([`Clock`]), set when a command is sent
//!   and corrected by what the device reports.
//! - After a command, a report that contradicts it is not believed for a few seconds
//!   ([`SETTLE`]). After that the device is right: a pause or a resume made in the
//!   Spotify app shows in Ampline.
//! - A track counts as started when the device shows it. One that never shows is
//!   reported as failed, and the player goes on to the next.
//! - The end of a track is taken from the clock, so that the next track starts
//!   without first waiting for a report, as long as a recent report showed the device
//!   on that track. When the device shows something else in the middle of a track,
//!   someone took it over: the player is told to stop, and the device is left alone.
//! - The device is paused only while it is believed to play our track. Whatever else
//!   the user started on it is theirs.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::api::WebApi;
use super::{Api, ApiError, Backend, Device, LIKED_SONGS, Playing, PlaylistSummary, Request, Stage, Track, Update};
use crate::core::TrackId;

/// How long after a command a report that contradicts it is taken to be old.
const SETTLE: Duration = Duration::from_secs(4);
/// When the device is first asked whether it took a track.
const FIRST_POLL: Duration = Duration::from_millis(1500);
/// How often it is asked again until it shows the track.
const STARTING_POLL: Duration = Duration::from_millis(1500);
/// A second look soon after the track showed, to set the clock by a settled report.
const SECOND_POLL: Duration = Duration::from_secs(3);
/// How often the device is asked while it plays, and while it is paused.
const PLAYING_POLL: Duration = Duration::from_secs(15);
const PAUSED_POLL: Duration = Duration::from_secs(60);
/// A track that the device does not show after this long has failed.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How far past the time since the command a starting track's position may be.
const START_SLACK: Duration = Duration::from_secs(2);
/// The clock is set once more this long before the end of the track.
const BEFORE_END: Duration = Duration::from_secs(6);
/// Within this of the end, a device that stopped or moved on has finished the track.
const NEAR_END: Duration = Duration::from_secs(3);
/// The next track is asked for this much early, to cover the time the request takes.
const END_EARLY: Duration = Duration::from_millis(200);
/// The clock alone ends a track only when the device showed it this recently.
const FRESH: Duration = Duration::from_secs(20);
/// After a report that could not be fetched, the next try and when to give up.
const RETRY: Duration = Duration::from_secs(2);
const GIVE_UP: Duration = Duration::from_secs(15);
/// The volume is sent when the slider has rested this long.
const VOLUME_DELAY: Duration = Duration::from_millis(300);
/// Waking this long after the time planned means the computer slept.
const SLEEP_GAP: Duration = Duration::from_secs(10);
/// The longest wait Spotify may ask for that a listing sits out.
const MAX_WAIT: Duration = Duration::from_secs(30);
/// The most playlists listed and the most tracks loaded from one playlist.
const MAX_PLAYLISTS: usize = 2_000;
const MAX_TRACKS: usize = 10_000;
/// How long quitting waits for the device to be paused.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
/// The shortest sleep of the worker between two looks at the time.
const MIN_WAIT: Duration = Duration::from_millis(10);
/// How often the worker looks whether the browser came back from the sign-in.
const SIGN_IN_POLL: Duration = Duration::from_millis(100);

/// Where the device is in the track: a position and, while the track runs, the
/// moment that position was true. The worker sets it and the player reads it.
#[derive(Debug, Default)]
pub struct Clock(Mutex<Reading>);

#[derive(Clone, Copy, Debug, Default)]
struct Reading {
    base: Duration,
    since: Option<Instant>,
    limit: Option<Duration>,
}

impl Clock {
    /// The position at `now`, never past the length of the track.
    pub fn at(&self, now: Instant) -> Duration {
        let reading = *self.lock();
        let position = match reading.since {
            Some(since) => reading.base + now.saturating_duration_since(since),
            None => reading.base,
        };
        reading.limit.map_or(position, |limit| position.min(limit))
    }

    /// Sets the position, running from `since` or standing still.
    fn set(&self, base: Duration, since: Option<Instant>) {
        let mut reading = self.lock();
        reading.base = base;
        reading.since = since;
    }

    fn stop(&self, now: Instant) {
        let position = self.at(now);
        self.set(position, None);
    }

    /// Moves to `position`, running on from there if it was running.
    fn jump(&self, position: Duration, now: Instant) {
        let mut reading = self.lock();
        reading.base = position;
        reading.since = reading.since.map(|_| now);
    }

    fn set_limit(&self, limit: Option<Duration>) {
        self.lock().limit = limit;
    }

    #[cfg(test)]
    fn running(&self) -> bool {
        self.lock().since.is_some()
    }

    fn lock(&self) -> MutexGuard<'_, Reading> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What is being read from the account, one page at a time.
enum Library {
    Idle,
    SigningIn,
    Listing { offset: usize, found: Vec<PlaylistSummary> },
    Importing { id: String, name: String, offset: usize, tracks: Vec<Track>, skipped: usize },
}

/// How far the device is with the track it was given.
#[derive(Clone, Debug, PartialEq)]
enum Phase {
    /// Nothing was sent: the track waits, paused, for a resume.
    Held,
    /// The device was told to play from `from` at `since` and has not shown the
    /// track yet. `before` is what it showed until then.
    Starting { since: Instant, from: Duration, before: Option<String> },
    /// The device showed the track.
    Shown,
    /// The track played to its end and the player was told.
    Ended,
}

/// The track the player loaded last.
struct Playback {
    id: TrackId,
    uri: String,
    length: Option<Duration>,
    phase: Phase,
    /// Whether it should be playing, as opposed to paused.
    playing: bool,
    /// The address the device shows for it, which differs from `uri` when Spotify
    /// plays another release of the same recording.
    shown: Option<String>,
    /// Until when a report that contradicts the last command is taken to be old.
    settle: Instant,
    /// When a report last showed the device playing this track.
    seen: Option<Instant>,
    /// Since when reports could not be fetched.
    failing: Option<Instant>,
    /// The computer slept since the device was last seen on this track, so the
    /// clock says nothing about where the track is.
    woke: bool,
}

impl Playback {
    /// Whether the device was told to play this track and may still be at it.
    fn on_device(&self) -> bool {
        match self.phase {
            Phase::Held => false,
            Phase::Starting { .. } | Phase::Shown => self.playing,
            Phase::Ended => true,
        }
    }
}

/// Why a track does not play.
enum Trouble {
    /// This track cannot be played, the next may.
    Skip(String),
    /// Nothing can be played until the user does something.
    Halt(String),
    SignIn,
}

/// Requests in, updates out, with every call to Spotify made through `api`.
pub struct Remote {
    api: Box<dyn Api>,
    clock: Arc<Clock>,
    out: Vec<Update>,
    library: Library,
    /// The playlists listed last, shown again after a load.
    playlists: Vec<PlaylistSummary>,
    track: Option<Playback>,
    /// The device chosen to play on, asked for again after a failure.
    device: Option<Device>,
    /// The device named to the user last.
    announced: Option<String>,
    /// What the device showed at the last report.
    last_item: Option<String>,
    next_poll: Option<Instant>,
    /// Spotify asked for no requests until then.
    not_before: Option<Instant>,
    /// A volume to send, and when.
    volume: Option<(u8, Instant)>,
    /// Until when a reported volume may be older than the one sent.
    volume_settle: Option<Instant>,
    /// Whether the user was told that this device's volume cannot be set.
    fixed_volume_told: bool,
    /// When the next thing is due, as far as was known after the last call.
    wake_by: Option<Instant>,
}

impl Remote {
    pub fn new(api: Box<dyn Api>, clock: Arc<Clock>) -> Remote {
        Remote {
            api,
            clock,
            out: Vec::new(),
            library: Library::Idle,
            playlists: Vec::new(),
            track: None,
            device: None,
            announced: None,
            last_item: None,
            next_poll: None,
            not_before: None,
            volume: None,
            volume_settle: None,
            fixed_volume_told: false,
            wake_by: None,
        }
    }

    /// The updates produced since the last call, oldest first.
    pub fn take_updates(&mut self) -> Vec<Update> {
        std::mem::take(&mut self.out)
    }

    pub fn handle(&mut self, request: Request, now: Instant) {
        self.note_wake(now);
        match request {
            Request::Open => self.open(),
            Request::SignIn { client_id } => self.sign_in(&client_id),
            Request::Cancel => self.cancel(),
            Request::Import { id, name } => self.import(id, name),
            Request::SignOut => self.sign_out(),
            Request::Load { id, uri, start, paused, duration } => self.load(id, uri, start, paused, duration, now),
            Request::Pause => self.pause(now),
            Request::Resume => self.resume(now),
            Request::Stop | Request::Shutdown => self.stop(),
            Request::Seek(position) => self.seek(position, now),
            Request::Volume(percent) => self.volume = Some((percent.min(100), now + VOLUME_DELAY)),
        }
        self.wake_by = self.wait(now).map(|wait| now + wait);
    }

    /// Does what is due at `now`: one page of a listing, a volume that has rested,
    /// a report from the device, the end of the track.
    pub fn tick(&mut self, now: Instant) {
        self.note_wake(now);
        self.step_library(now);
        self.step_volume(now);
        self.step_playback(now);
        self.wake_by = self.wait(now).map(|wait| now + wait);
    }

    /// Notices that the computer slept. Long waits are planned, between two reports
    /// for one, so only waking long after the time planned means that. Whichever of
    /// a request and the time comes first after the sleep sees it.
    fn note_wake(&mut self, now: Instant) {
        let slept = self.wake_by.is_some_and(|by| now.saturating_duration_since(by) > SLEEP_GAP);
        if slept && let Some(track) = &mut self.track {
            // Anything may have happened meanwhile: ask before acting on the clock.
            track.seen = None;
            track.woke = true;
            if self.next_poll.is_some() {
                self.next_poll = Some(now);
            }
        }
    }

    /// How long the worker may sleep when no request arrives, or `None` when
    /// nothing is due until one does.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let free = self.not_before.filter(|until| *until > now).unwrap_or(now);
        let mut next: Option<Instant> = None;
        let mut due = |at: Instant| next = Some(next.map_or(at, |soonest| soonest.min(at)));
        match self.library {
            Library::Idle => {}
            Library::SigningIn => due(now + SIGN_IN_POLL),
            Library::Listing { .. } | Library::Importing { .. } => due(free),
        }
        if let Some((_, at)) = self.volume {
            due(at.max(free));
        }
        if let Some(at) = self.next_poll {
            due(at.max(free));
        }
        if let Some(end) = self.end_at(now).filter(|end| *end > now) {
            due(end);
        }
        next.map(|at| at.saturating_duration_since(now))
    }

    fn stage(&mut self, stage: Stage) {
        self.out.push(Update::Stage(stage));
    }

    fn blocked(&self, now: Instant) -> bool {
        self.not_before.is_some_and(|until| now < until)
    }

    // The account and its playlists

    fn open(&mut self) {
        // While something is under way, the stage sent for it still holds.
        if !matches!(self.library, Library::Idle) {
            return;
        }
        if self.api.signed_in() {
            self.list();
        } else {
            self.signed_out(None);
        }
    }

    fn signed_out(&mut self, error: Option<String>) {
        self.library = Library::Idle;
        let client_id = self.api.client_id();
        self.stage(Stage::SignedOut { client_id, error });
    }

    fn list(&mut self) {
        let liked = PlaylistSummary { id: LIKED_SONGS.to_string(), name: "Liked Songs".to_string(), owner: None, tracks: None };
        self.library = Library::Listing { offset: 0, found: vec![liked] };
        self.stage(Stage::LoadingPlaylists);
    }

    fn sign_in(&mut self, client_id: &str) {
        self.api.cancel_sign_in();
        match self.api.begin_sign_in(client_id) {
            Ok(address) => {
                self.library = Library::SigningIn;
                self.stage(Stage::WaitingForBrowser { address });
            }
            Err(error) => self.signed_out(Some(plain(&error))),
        }
    }

    fn cancel(&mut self) {
        match std::mem::replace(&mut self.library, Library::Idle) {
            Library::Idle => {}
            Library::SigningIn => {
                self.api.cancel_sign_in();
                self.signed_out(None);
            }
            Library::Listing { .. } => self.stage(Stage::Idle),
            Library::Importing { .. } => self.stage(Stage::Playlists(self.playlists.clone())),
        }
    }

    fn import(&mut self, id: String, name: String) {
        if matches!(self.library, Library::SigningIn) {
            return;
        }
        if !self.api.signed_in() {
            self.signed_out(None);
            return;
        }
        self.stage(Stage::LoadingTracks { name: name.clone(), done: 0, total: None });
        self.library = Library::Importing { id, name, offset: 0, tracks: Vec::new(), skipped: 0 };
    }

    fn sign_out(&mut self) {
        if matches!(self.library, Library::SigningIn) {
            self.api.cancel_sign_in();
        }
        // The player is told that its track is over, or it would go on showing it.
        let playing = self.track.as_ref().map(|track| track.id);
        self.stop();
        if let Some(id) = playing {
            self.out.push(Update::Halted { id, message: "Signed out of Spotify".to_string() });
        }
        self.api.sign_out();
        self.playlists.clear();
        self.device = None;
        self.announced = None;
        self.signed_out(None);
    }

    fn step_library(&mut self, now: Instant) {
        match std::mem::replace(&mut self.library, Library::Idle) {
            Library::Idle => {}
            Library::SigningIn => match self.api.poll_sign_in() {
                None => self.library = Library::SigningIn,
                Some(Ok(())) => self.list(),
                Some(Err(error)) => self.signed_out(Some(plain(&error))),
            },
            Library::Listing { offset, mut found } => {
                if self.blocked(now) {
                    self.library = Library::Listing { offset, found };
                    return;
                }
                match self.api.playlists(offset) {
                    Ok(page) => {
                        found.extend(page.items);
                        found.truncate(MAX_PLAYLISTS);
                        match page.next {
                            Some(next) if next > offset && found.len() < MAX_PLAYLISTS => {
                                self.library = Library::Listing { offset: next, found };
                            }
                            _ => {
                                self.playlists = found;
                                self.stage(Stage::Playlists(self.playlists.clone()));
                            }
                        }
                    }
                    Err(ApiError::RateLimited(wait)) if wait <= MAX_WAIT => {
                        self.not_before = Some(now + wait);
                        self.library = Library::Listing { offset, found };
                    }
                    Err(error) => self.library_failed(error),
                }
            }
            Library::Importing { id, name, offset, mut tracks, mut skipped } => {
                if self.blocked(now) {
                    self.library = Library::Importing { id, name, offset, tracks, skipped };
                    return;
                }
                match self.api.tracks(&id, offset) {
                    Ok(page) => {
                        skipped += page.skipped;
                        let room = MAX_TRACKS - tracks.len();
                        tracks.extend(page.items.into_iter().take(room));
                        let full = tracks.len() >= MAX_TRACKS;
                        match page.next {
                            Some(next) if next > offset && !full => {
                                let done = tracks.len() + skipped;
                                self.stage(Stage::LoadingTracks { name: name.clone(), done, total: page.total });
                                self.library = Library::Importing { id, name, offset: next, tracks, skipped };
                            }
                            _ => {
                                // What did not fit counts as left out, like what cannot be played.
                                let skipped = page.total.map_or(skipped, |total| skipped.max(total.saturating_sub(tracks.len())));
                                self.out.push(Update::Imported { name, tracks, skipped });
                                self.stage(Stage::Playlists(self.playlists.clone()));
                            }
                        }
                    }
                    Err(ApiError::RateLimited(wait)) if wait <= MAX_WAIT => {
                        self.not_before = Some(now + wait);
                        self.library = Library::Importing { id, name, offset, tracks, skipped };
                    }
                    Err(ApiError::NotFound) => {
                        self.stage(Stage::Failed("Spotify does not let other programs read this playlist.".to_string()));
                    }
                    Err(error) => self.library_failed(error),
                }
            }
        }
    }

    fn library_failed(&mut self, error: ApiError) {
        match error {
            ApiError::SignedOut => self.signed_out(Some("Sign in to Spotify again.".to_string())),
            other => self.stage(Stage::Failed(other.to_string())),
        }
    }

    // Playback

    fn load(&mut self, id: TrackId, uri: String, start: Duration, paused: bool, duration: Option<Duration>, now: Instant) {
        let previous = self.track.take();
        let was_playing = previous.as_ref().is_some_and(|track| track.on_device() && track.phase != Phase::Ended);
        let before = previous.and_then(|track| track.shown).or_else(|| self.last_item.clone());
        let device = self.device.as_ref().map(|device| device.id.clone());
        self.clock.set_limit(duration);
        self.clock.set(start, None);
        self.next_poll = None;
        self.track = Some(Playback {
            id,
            uri,
            length: duration,
            phase: Phase::Held,
            playing: false,
            shown: None,
            settle: now,
            seen: None,
            failing: None,
            woke: false,
        });
        // Playing the new track replaces the old one. When it does not play, the old
        // one has to be silenced.
        if (paused || !self.start(start, before, now))
            && was_playing
            && let Some(device) = device
        {
            let _ = self.api.pause(&device);
        }
    }

    /// Tells the device to play the track from `position`. On failure the track is
    /// given up and the player told why.
    fn start(&mut self, position: Duration, before: Option<String>, now: Instant) -> bool {
        let Some(track) = &self.track else { return false };
        let uri = track.uri.clone();
        let result = if !self.api.signed_in() {
            Err(Trouble::SignIn)
        } else if let Some(until) = self.not_before.filter(|until| now < *until) {
            Err(Trouble::Halt(ApiError::RateLimited(until - now).to_string()))
        } else {
            self.play_on_device(&uri, position, now)
        };
        match result {
            Ok(()) => {
                if let Some(track) = &mut self.track {
                    track.phase = Phase::Starting { since: now, from: position, before };
                    track.playing = true;
                    track.settle = now + SETTLE;
                    track.failing = None;
                }
                self.clock.set(position, Some(now));
                self.next_poll = Some(now + FIRST_POLL);
                true
            }
            Err(trouble) => {
                self.give_up(trouble, now);
                false
            }
        }
    }

    fn play_on_device(&mut self, uri: &str, position: Duration, now: Instant) -> Result<(), Trouble> {
        let device = self.device_id(now)?;
        let mut result = self.api.play(&device, uri, position);
        match result {
            Err(ApiError::NotFound) => {
                // The device may be gone: look for one again, once.
                self.device = None;
                let device = self.device_id(now)?;
                result = self.api.play(&device, uri, position);
            }
            Err(ApiError::Network(_)) => result = self.api.play(&device, uri, position),
            _ => {}
        }
        result.map_err(|error| self.trouble(error, now))
    }

    /// The device to play on: the one chosen before, or one chosen now.
    fn device_id(&mut self, now: Instant) -> Result<String, Trouble> {
        if let Some(device) = &self.device {
            return Ok(device.id.clone());
        }
        let devices = match self.api.devices() {
            Ok(devices) => devices,
            Err(ApiError::NotFound) => Vec::new(),
            Err(error) => return Err(self.trouble(error, now)),
        };
        let device = choose(devices)?;
        let id = device.id.clone();
        self.device = Some(device);
        self.fixed_volume_told = false;
        Ok(id)
    }

    fn trouble(&mut self, error: ApiError, now: Instant) -> Trouble {
        match error {
            ApiError::SignedOut => Trouble::SignIn,
            ApiError::NotFound => Trouble::Skip("Not available on Spotify".to_string()),
            ApiError::Forbidden(reason) if reason.is_empty() => Trouble::Halt("Spotify refused to play".to_string()),
            ApiError::Forbidden(reason) => Trouble::Halt(reason),
            ApiError::RateLimited(wait) => {
                self.not_before = Some(now + wait);
                Trouble::Halt(error.to_string())
            }
            other => Trouble::Halt(other.to_string()),
        }
    }

    /// Forgets the track without touching the device, and tells the player why.
    fn give_up(&mut self, trouble: Trouble, now: Instant) {
        let Some(track) = self.track.take() else { return };
        let id = track.id;
        self.clock.stop(now);
        self.next_poll = None;
        self.out.push(match trouble {
            Trouble::Skip(message) => Update::Failed { id, message },
            Trouble::Halt(message) => {
                self.device = None;
                Update::Halted { id, message }
            }
            Trouble::SignIn => Update::SignInNeeded { id },
        });
    }

    fn pause_device(&mut self) -> Result<(), ApiError> {
        match &self.device {
            Some(device) => self.api.pause(&device.id),
            None => Ok(()),
        }
    }

    fn pause(&mut self, now: Instant) {
        let Some(track) = &mut self.track else { return };
        if !track.playing || track.phase == Phase::Ended {
            return;
        }
        track.playing = false;
        track.settle = now + SETTLE;
        if matches!(track.phase, Phase::Starting { .. }) {
            // Whether the device took the track is not known yet. A resume starts
            // it again from here, which is right either way.
            track.phase = Phase::Held;
            self.next_poll = None;
        } else {
            self.next_poll = Some(now + SETTLE + Duration::from_millis(200));
        }
        self.clock.stop(now);
        match self.pause_device() {
            Err(ApiError::Network(_)) => self.out.push(Update::Notice("No connection to Spotify".to_string())),
            Err(ApiError::RateLimited(wait)) => {
                self.not_before = Some(now + wait);
                self.out.push(Update::Notice("Spotify is busy: pause it there".to_string()));
            }
            // A device that is paused already, or gone, refuses. Both are fine.
            _ => {}
        }
    }

    fn resume(&mut self, now: Instant) {
        let Some(track) = &self.track else { return };
        if track.playing || track.phase == Phase::Ended {
            return;
        }
        // Playing the track from here, and not just "resume", so that the device
        // plays this track whatever it holds by now.
        let before = self.last_item.clone();
        self.start(self.clock.at(now), before, now);
    }

    fn seek(&mut self, position: Duration, now: Instant) {
        let Some(track) = &mut self.track else { return };
        self.clock.jump(position, now);
        match track.phase {
            Phase::Held | Phase::Ended => return,
            Phase::Starting { ref mut since, ref mut from, .. } => {
                *since = now;
                *from = position;
            }
            Phase::Shown => {}
        }
        track.settle = now + SETTLE;
        self.next_poll = Some(now + SETTLE + Duration::from_millis(200));
        let Some(device) = &self.device else { return };
        match self.api.seek(&device.id, position) {
            Err(ApiError::Network(_)) => self.out.push(Update::Notice("No connection to Spotify".to_string())),
            Err(ApiError::RateLimited(wait)) => self.not_before = Some(now + wait),
            _ => {}
        }
    }

    /// Forgets the track, and silences the device if it may be playing it.
    fn stop(&mut self) {
        if let Some(track) = self.track.take()
            && track.on_device()
        {
            // After the last track this also keeps Spotify from playing on by itself.
            let _ = self.pause_device();
        }
        self.clock.set_limit(None);
        self.clock.set(Duration::ZERO, None);
        self.next_poll = None;
        self.volume = None;
    }

    fn step_volume(&mut self, now: Instant) {
        let Some((percent, at)) = self.volume else { return };
        if now < at || self.blocked(now) {
            return;
        }
        self.volume = None;
        if !self.track.as_ref().is_some_and(Playback::on_device) {
            return;
        }
        let Some(device) = &mut self.device else { return };
        if device.volume.is_none() {
            if !self.fixed_volume_told {
                self.fixed_volume_told = true;
                self.out.push(Update::Notice("This device sets its own volume".to_string()));
            }
            return;
        }
        if self.api.set_volume(&device.id, percent).is_ok() {
            device.volume = Some(percent);
            self.volume_settle = Some(now + SETTLE);
        }
    }

    /// When the clock reaches the end of a track that plays and was shown.
    fn end_at(&self, now: Instant) -> Option<Instant> {
        let track = self.track.as_ref().filter(|track| track.playing && track.phase == Phase::Shown)?;
        let left = track.length?.saturating_sub(self.clock.at(now) + END_EARLY);
        Some(now + left)
    }

    fn step_playback(&mut self, now: Instant) {
        if self.end_at(now).is_some_and(|end| end <= now)
            && let Some(track) = &self.track
        {
            let fresh = track.seen.is_some_and(|seen| now.saturating_duration_since(seen) <= FRESH);
            if fresh || self.blocked(now) {
                self.ended(now);
                return;
            }
            // The device was not seen on this track lately: ask before moving on.
            if track.failing.is_none() {
                self.next_poll = Some(now);
            }
        }
        if self.next_poll.is_some_and(|at| at <= now) && !self.blocked(now) {
            self.poll(now);
        }
    }

    fn ended(&mut self, now: Instant) {
        let Some(track) = &mut self.track else { return };
        track.phase = Phase::Ended;
        track.playing = false;
        let id = track.id;
        self.clock.stop(now);
        self.next_poll = None;
        self.out.push(Update::Ended { id });
    }

    fn poll(&mut self, now: Instant) {
        let report = self.api.playing();
        let Some(track) = &mut self.track else { return };
        match report {
            Ok(report) => {
                track.failing = None;
                self.observe(report, now);
            }
            Err(ApiError::Network(_)) => {
                let since = *track.failing.get_or_insert(now);
                if now.saturating_duration_since(since) >= GIVE_UP {
                    self.give_up(Trouble::Halt("No connection to Spotify".to_string()), now);
                } else {
                    self.next_poll = Some(now + RETRY);
                }
            }
            Err(ApiError::RateLimited(wait)) => {
                self.not_before = Some(now + wait);
                self.next_poll = Some(now + wait);
            }
            Err(ApiError::SignedOut) => self.give_up(Trouble::SignIn, now),
            Err(other) => self.give_up(Trouble::Halt(other.to_string()), now),
        }
    }

    /// Takes in what the device reports.
    fn observe(&mut self, report: Option<Playing>, now: Instant) {
        let item = report.as_ref().and_then(|report| report.uri.clone());
        let position = self.clock.at(now);
        let Some(track) = &mut self.track else { return };
        let mut just_shown = false;
        if let Phase::Starting { since, from, before } = &track.phase {
            let elapsed = now.saturating_duration_since(*since);
            let ours = report.as_ref().is_some_and(|report| match &report.uri {
                None => false,
                Some(uri) if *uri == track.uri || track.shown.as_ref() == Some(uri) => true,
                // Another address is another release of the same recording, when
                // none is known for this track yet, it is new since the command, and
                // it plays where the command said to start. Anything else is what
                // the device held before.
                Some(uri) => {
                    track.shown.is_none()
                        && report.playing
                        && before.as_ref() != Some(uri)
                        && report.progress + START_SLACK >= *from
                        && report.progress <= *from + elapsed + START_SLACK
                }
            });
            if !ours {
                self.last_item = item;
                if elapsed >= START_TIMEOUT {
                    self.give_up(Trouble::Skip("Spotify did not start this track".to_string()), now);
                } else {
                    self.next_poll = Some(now + STARTING_POLL);
                }
                return;
            }
            track.phase = Phase::Shown;
            track.shown = item.clone();
            just_shown = true;
        }
        self.last_item = item.clone();
        if track.phase != Phase::Shown {
            return;
        }
        let near_end = !track.woke && track.length.is_some_and(|length| position + NEAR_END >= length);
        track.woke = false;
        let Some(report) = report.filter(|report| report.uri.is_some() && report.uri == track.shown) else {
            // The device shows something else, or nothing.
            if track.playing && near_end {
                self.ended(now);
            } else {
                let message = if item.is_some() { "Spotify is playing something else" } else { "Spotify stopped playing" };
                self.give_up(Trouble::Halt(message.to_string()), now);
            }
            return;
        };
        if let Some(length) = report.duration {
            track.length = Some(length);
            self.clock.set_limit(Some(length));
        }
        let settled = now >= track.settle;
        let id = track.id;
        let mut finished = false;
        match (track.playing, report.playing) {
            (true, true) => {
                track.seen = Some(now);
                if settled {
                    self.clock.set(report.progress, Some(now));
                }
            }
            (true, false) => {
                let at_end = track.length.is_some_and(|length| report.progress + NEAR_END / 2 >= length);
                if near_end && (report.progress.is_zero() || at_end) {
                    finished = true;
                } else if settled {
                    track.playing = false;
                    self.clock.set(report.progress, None);
                    self.out.push(Update::Paused { id });
                }
            }
            (false, true) => {
                if settled {
                    track.playing = true;
                    track.seen = Some(now);
                    self.clock.set(report.progress, Some(now));
                    self.out.push(Update::Resumed { id });
                }
            }
            (false, false) => {
                if settled {
                    self.clock.set(report.progress, None);
                }
            }
        }
        if finished {
            self.ended(now);
            return;
        }
        self.follow(&report, just_shown, id, now);
        self.schedule(now);
        if just_shown {
            self.next_poll = self.next_poll.map(|at| at.min(now + SECOND_POLL));
        }
    }

    /// Keeps up with the device the track is on and its volume.
    fn follow(&mut self, report: &Playing, just_shown: bool, id: TrackId, now: Instant) {
        let moved = match (&self.device, &report.device_id) {
            (Some(device), Some(id)) => device.id != *id,
            (None, Some(_)) => true,
            _ => false,
        };
        if moved && let Some(device_id) = &report.device_id {
            self.device = Some(Device {
                id: device_id.clone(),
                name: report.device_name.clone(),
                active: true,
                computer: false,
                volume: report.volume,
            });
            self.fixed_volume_told = false;
        }
        let quiet = self.volume.is_none() && self.volume_settle.is_none_or(|until| now >= until);
        let mut heard = report.volume.filter(|_| moved);
        if let Some(device) = &mut self.device {
            device.name.clone_from(&report.device_name);
            if quiet && device.volume != report.volume {
                device.volume = report.volume;
                heard = report.volume;
            }
        }
        if just_shown {
            self.out.push(Update::Started { id, device: report.device_name.clone(), volume: report.volume });
        } else if let Some(percent) = heard {
            self.out.push(Update::Volume(percent));
        }
        if self.announced.as_deref() != Some(report.device_name.as_str()) && !report.device_name.is_empty() {
            self.announced = Some(report.device_name.clone());
            self.out.push(Update::Notice(format!("Playing on {}", report.device_name)));
        }
    }

    /// When the device is asked next, going by what the track is doing.
    fn schedule(&mut self, now: Instant) {
        let Some(track) = &self.track else {
            self.next_poll = None;
            return;
        };
        self.next_poll = match track.phase {
            Phase::Held | Phase::Ended => None,
            Phase::Starting { .. } => Some(now + STARTING_POLL),
            Phase::Shown if !track.playing => Some(now + PAUSED_POLL),
            Phase::Shown => {
                let left = track.length.map(|length| length.saturating_sub(self.clock.at(now)));
                let before_end = left.filter(|left| *left > BEFORE_END).map(|left| left - BEFORE_END);
                Some(now + before_end.map_or(PLAYING_POLL, |wait| wait.min(PLAYING_POLL)))
            }
        };
    }
}

/// The device to play on: the active one, else the only computer, else the only
/// device. With several and none of them active, a guess could start music on a
/// speaker in another room.
fn choose(devices: Vec<Device>) -> Result<Device, Trouble> {
    if let Some(active) = devices.iter().find(|device| device.active) {
        return Ok(active.clone());
    }
    let mut computers = devices.iter().filter(|device| device.computer);
    if let (Some(only), None) = (computers.next(), computers.next()) {
        return Ok(only.clone());
    }
    match devices.as_slice() {
        [] => Err(Trouble::Halt("No device: open the Spotify app".to_string())),
        [only] => Ok(only.clone()),
        _ => Err(Trouble::Halt("Pick a device in the Spotify app".to_string())),
    }
}

/// An error of the sign-in in its own words, which already name what went wrong.
fn plain(error: &ApiError) -> String {
    match error {
        ApiError::Other(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Drops the requests that a later one in the same batch makes pointless, so that a
/// slow connection never works through commands the user has already replaced.
fn coalesce(batch: Vec<Request>) -> Vec<Request> {
    let playback = |request: &Request| {
        matches!(request, Request::Load { .. } | Request::Pause | Request::Resume | Request::Stop | Request::Seek(_))
    };
    let mut kept: Vec<Request> = Vec::with_capacity(batch.len());
    for request in batch {
        match request {
            Request::Load { .. } | Request::Stop | Request::Shutdown => kept.retain(|earlier| !playback(earlier)),
            Request::Seek(_) => kept.retain(|earlier| !matches!(earlier, Request::Seek(_))),
            Request::Volume(_) => kept.retain(|earlier| !matches!(earlier, Request::Volume(_))),
            _ => {}
        }
        kept.push(request);
    }
    kept
}

/// Makes the [`Api`] of a worker, on the worker's thread.
type MakeApi = Arc<dyn Fn() -> Box<dyn Api> + Send + Sync>;

struct Worker {
    requests: Sender<Request>,
    updates: Receiver<Update>,
    done: Receiver<()>,
}

/// The backend the player uses: a [`Remote`] on a thread of its own, which starts
/// with the first request that needs Spotify.
pub struct Client {
    make: MakeApi,
    worker: Option<Worker>,
    clock: Arc<Clock>,
    /// The track loaded last, to tell the player when the worker is lost.
    loaded: Option<TrackId>,
    /// Updates made here, for when the worker is lost.
    pending: VecDeque<Update>,
}

impl Client {
    /// The client of the program: its worker talks to Spotify itself, with the
    /// sign-in kept in the configuration folder `dir`.
    pub fn new(dir: PathBuf) -> Client {
        Client::with(move || Box::new(WebApi::new(&dir)))
    }

    /// A client whose worker talks to Spotify through what `make` returns.
    pub fn with(make: impl Fn() -> Box<dyn Api> + Send + Sync + 'static) -> Client {
        Client { make: Arc::new(make), worker: None, clock: Arc::new(Clock::default()), loaded: None, pending: VecDeque::new() }
    }

    fn spawn(&mut self) -> bool {
        let (requests, inbox) = mpsc::channel();
        let (outbox, updates) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let make = Arc::clone(&self.make);
        let clock = Arc::clone(&self.clock);
        let spawned = thread::Builder::new().name("ampline-spotify".to_string()).spawn(move || {
            run(Remote::new(make(), clock), &inbox, &outbox);
            let _ = finished.send(());
        });
        self.worker = spawned.is_ok().then_some(Worker { requests, updates, done });
        self.worker.is_some()
    }

    /// Tells the player that the worker is gone. The next request starts another.
    fn lost(&mut self) {
        self.worker = None;
        let message = "Spotify stopped working".to_string();
        if let Some(id) = self.loaded.take() {
            self.pending.push_back(Update::Halted { id, message: message.clone() });
        }
        self.pending.push_back(Update::Stage(Stage::Failed(message)));
    }
}

impl Backend for Client {
    fn send(&mut self, request: Request) {
        // The position follows at once, and not when the worker gets to the request.
        match &request {
            Request::Load { id, start, duration, .. } => {
                self.loaded = Some(*id);
                self.clock.set_limit(*duration);
                self.clock.set(*start, None);
            }
            Request::Seek(position) => self.clock.jump(*position, Instant::now()),
            Request::Stop | Request::Shutdown => {
                self.loaded = None;
                self.clock.set(Duration::ZERO, None);
            }
            _ => {}
        }
        if self.worker.is_none() {
            // Nothing reaches for Spotify until the user asks for something of it.
            let needed = matches!(
                request,
                Request::Open | Request::SignIn { .. } | Request::Import { .. } | Request::SignOut | Request::Load { .. }
            );
            if !needed {
                return;
            }
            if !self.spawn() {
                self.lost();
                return;
            }
        }
        let Some(worker) = &self.worker else { return };
        let last = request == Request::Shutdown;
        if worker.requests.send(request).is_err() {
            self.lost();
        } else if last {
            let _ = worker.done.recv_timeout(SHUTDOWN_WAIT);
            self.worker = None;
        }
    }

    fn try_recv(&mut self) -> Option<Update> {
        if let Some(update) = self.pending.pop_front() {
            return Some(update);
        }
        match self.worker.as_ref()?.updates.try_recv() {
            Ok(update) => Some(update),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.lost();
                self.pending.pop_front()
            }
        }
    }

    fn position(&self) -> Duration {
        self.clock.at(Instant::now())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            let _ = worker.requests.send(Request::Shutdown);
        }
    }
}

/// The worker: requests as they come, and whatever is due in between.
fn run(mut remote: Remote, requests: &Receiver<Request>, updates: &Sender<Update>) {
    loop {
        let first = match remote.wait(Instant::now()) {
            None => match requests.recv() {
                Ok(request) => Some(request),
                Err(_) => Some(Request::Shutdown),
            },
            Some(wait) => match requests.recv_timeout(wait.max(MIN_WAIT)) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => Some(Request::Shutdown),
            },
        };
        let batch: Vec<Request> = first.into_iter().chain(requests.try_iter()).collect();
        for request in coalesce(batch) {
            let last = request == Request::Shutdown;
            remote.handle(request, Instant::now());
            if last {
                return;
            }
        }
        remote.tick(Instant::now());
        for update in remote.take_updates() {
            if updates.send(update).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spotify::Page;

    const A: &str = "spotify:track:AAAAAAAAAAAAAAAAAAAAAA";
    const B: &str = "spotify:track:BBBBBBBBBBBBBBBBBBBBBB";
    const OTHER: &str = "spotify:track:ZZZZZZZZZZZZZZZZZZZZZZ";
    const LENGTH: Duration = Duration::from_secs(200);

    /// What the scripted Spotify answers, and what it was asked.
    struct Script {
        calls: Vec<String>,
        client_id: Option<String>,
        signed_in: bool,
        begin: Result<String, ApiError>,
        sign_in: VecDeque<Option<Result<(), ApiError>>>,
        playlists: VecDeque<Result<Page<PlaylistSummary>, ApiError>>,
        tracks: VecDeque<Result<Page<Track>, ApiError>>,
        devices: Result<Vec<Device>, ApiError>,
        play: VecDeque<Result<(), ApiError>>,
        pause: VecDeque<Result<(), ApiError>>,
        /// Reports in order; the last one is given again and again.
        playing: VecDeque<Result<Option<Playing>, ApiError>>,
        /// With no reports scripted: a device that is on this track exactly where
        /// the clock says, as one that does what it is told would be.
        agrees: Option<(String, Arc<Clock>)>,
        now: Option<Instant>,
    }

    impl Default for Script {
        fn default() -> Script {
            Script {
                calls: Vec::new(),
                client_id: Some("c".repeat(32)),
                signed_in: true,
                begin: Ok("http://127.0.0.1:8898/".to_string()),
                sign_in: VecDeque::new(),
                playlists: VecDeque::new(),
                tracks: VecDeque::new(),
                devices: Ok(vec![device("pc", "Desk", true, true)]),
                play: VecDeque::new(),
                pause: VecDeque::new(),
                playing: VecDeque::new(),
                agrees: None,
                now: None,
            }
        }
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Script>>);

    impl Fake {
        fn script(&self) -> MutexGuard<'_, Script> {
            self.0.lock().unwrap()
        }

        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.script().calls)
        }

        fn report(&self, report: Option<Playing>) {
            let mut script = self.script();
            script.agrees = None;
            script.playing.clear();
            script.playing.push_back(Ok(report));
        }

        fn agree(&self, uri: &str, clock: &Arc<Clock>) {
            let mut script = self.script();
            script.playing.clear();
            script.agrees = Some((uri.to_string(), Arc::clone(clock)));
        }
    }

    impl Api for Fake {
        fn client_id(&self) -> Option<String> {
            self.script().client_id.clone()
        }

        fn signed_in(&self) -> bool {
            self.script().signed_in
        }

        fn begin_sign_in(&mut self, client_id: &str) -> Result<String, ApiError> {
            let mut script = self.script();
            script.calls.push(format!("begin {client_id}"));
            if script.begin.is_ok() {
                script.client_id = Some(client_id.to_string());
            }
            script.begin.clone()
        }

        fn poll_sign_in(&mut self) -> Option<Result<(), ApiError>> {
            let mut script = self.script();
            let answer = script.sign_in.pop_front().flatten();
            if answer == Some(Ok(())) {
                script.signed_in = true;
            }
            answer
        }

        fn cancel_sign_in(&mut self) {
            self.script().calls.push("cancel".to_string());
        }

        fn sign_out(&mut self) {
            let mut script = self.script();
            script.calls.push("sign out".to_string());
            script.signed_in = false;
        }

        fn playlists(&mut self, offset: usize) -> Result<Page<PlaylistSummary>, ApiError> {
            let mut script = self.script();
            script.calls.push(format!("playlists {offset}"));
            script.playlists.pop_front().unwrap_or(Err(ApiError::Other("no more pages scripted".into())))
        }

        fn tracks(&mut self, playlist: &str, offset: usize) -> Result<Page<Track>, ApiError> {
            let mut script = self.script();
            script.calls.push(format!("tracks {playlist} {offset}"));
            script.tracks.pop_front().unwrap_or(Err(ApiError::Other("no more pages scripted".into())))
        }

        fn devices(&mut self) -> Result<Vec<Device>, ApiError> {
            let mut script = self.script();
            script.calls.push("devices".to_string());
            script.devices.clone()
        }

        fn play(&mut self, device: &str, uri: &str, position: Duration) -> Result<(), ApiError> {
            let mut script = self.script();
            script.calls.push(format!("play {device} {} {}", &uri[14..15], position.as_millis()));
            script.play.pop_front().unwrap_or(Ok(()))
        }

        fn pause(&mut self, device: &str) -> Result<(), ApiError> {
            let mut script = self.script();
            script.calls.push(format!("pause {device}"));
            script.pause.pop_front().unwrap_or(Ok(()))
        }

        fn seek(&mut self, device: &str, position: Duration) -> Result<(), ApiError> {
            self.script().calls.push(format!("seek {device} {}", position.as_millis()));
            Ok(())
        }

        fn set_volume(&mut self, device: &str, percent: u8) -> Result<(), ApiError> {
            self.script().calls.push(format!("volume {device} {percent}"));
            Ok(())
        }

        fn playing(&mut self) -> Result<Option<Playing>, ApiError> {
            let mut script = self.script();
            script.calls.push("playing".to_string());
            if script.playing.len() > 1 {
                return script.playing.pop_front().unwrap();
            }
            if let Some(report) = script.playing.front() {
                return report.clone();
            }
            Ok(script.agrees.as_ref().and_then(|(uri, clock)| {
                let now = script.now.unwrap();
                shows(uri, clock.running(), clock.at(now).as_millis() as u64)
            }))
        }
    }

    fn device(id: &str, name: &str, active: bool, computer: bool) -> Device {
        Device { id: id.to_string(), name: name.to_string(), active, computer, volume: Some(70) }
    }

    fn shows(uri: &str, playing: bool, progress_ms: u64) -> Option<Playing> {
        Some(Playing {
            uri: Some(uri.to_string()),
            playing,
            progress: Duration::from_millis(progress_ms),
            duration: Some(LENGTH),
            device_id: Some("pc".to_string()),
            device_name: "Desk".to_string(),
            volume: Some(70),
        })
    }

    fn summary(id: &str) -> PlaylistSummary {
        PlaylistSummary { id: id.to_string(), name: format!("List {id}"), owner: None, tracks: Some(3) }
    }

    fn track(n: usize) -> Track {
        Track { uri: format!("spotify:track:{n:022}"), title: format!("Artist - Song {n}"), duration: Some(LENGTH) }
    }

    fn page<T>(items: Vec<T>, skipped: usize, total: usize, next: Option<usize>) -> Result<Page<T>, ApiError> {
        Ok(Page { items, skipped, total: Some(total), next })
    }

    /// A remote, its scripted Spotify, and a time that only moves when told to.
    struct Rig {
        remote: Remote,
        fake: Fake,
        clock: Arc<Clock>,
        zero: Instant,
        now: Instant,
    }

    impl Rig {
        fn new() -> Rig {
            let fake = Fake::default();
            let clock = Arc::new(Clock::default());
            let zero = Instant::now();
            Rig { remote: Remote::new(Box::new(fake.clone()), Arc::clone(&clock)), fake, clock, zero, now: zero }
        }

        fn send(&mut self, request: Request) -> Vec<Update> {
            self.fake.script().now = Some(self.now);
            self.remote.handle(request, self.now);
            self.remote.take_updates()
        }

        /// Moves the time on by `ms` and lets the remote do what is due.
        fn after(&mut self, ms: u64) -> Vec<Update> {
            self.now += Duration::from_millis(ms);
            self.fake.script().now = Some(self.now);
            self.remote.tick(self.now);
            self.remote.take_updates()
        }

        /// Moves the time on as the worker would: from one thing that is due to the next.
        fn pass(&mut self, ms: u64) -> Vec<Update> {
            let mut updates = Vec::new();
            let end = self.now + Duration::from_millis(ms);
            while self.now < end {
                let step = self.remote.wait(self.now).unwrap_or(Duration::from_secs(5)).max(MIN_WAIT);
                self.now = (self.now + step).min(end);
                self.fake.script().now = Some(self.now);
                self.remote.tick(self.now);
                updates.extend(self.remote.take_updates());
            }
            updates
        }

        fn load(&mut self, id: TrackId, uri: &str) -> Vec<Update> {
            self.send(Request::Load { id, uri: uri.to_string(), start: Duration::ZERO, paused: false, duration: Some(LENGTH) })
        }

        /// Loads `uri` and lets the device show it. From then on the device does
        /// what it is told, until a test scripts a report.
        fn playing(&mut self, id: TrackId, uri: &str) {
            assert_eq!(self.load(id, uri), []);
            self.fake.agree(uri, &self.clock);
            let updates = self.after(1500);
            assert!(updates.contains(&Update::Started { id, device: "Desk".into(), volume: Some(70) }), "{updates:?}");
            self.fake.calls();
        }

        fn position_ms(&self) -> u128 {
            self.clock.at(self.now).as_millis()
        }

        fn ms(&self) -> u128 {
            (self.now - self.zero).as_millis()
        }
    }

    fn stages(updates: &[Update]) -> Vec<Stage> {
        updates.iter().filter_map(|update| if let Update::Stage(stage) = update { Some(stage.clone()) } else { None }).collect()
    }

    #[test]
    fn opening_says_where_the_user_stands() {
        let mut rig = Rig::new();
        rig.fake.script().signed_in = false;
        rig.fake.script().client_id = None;
        assert_eq!(rig.send(Request::Open), [Update::Stage(Stage::SignedOut { client_id: None, error: None })]);
        rig.fake.script().client_id = Some("abc".into());
        assert_eq!(rig.send(Request::Open), [Update::Stage(Stage::SignedOut { client_id: Some("abc".into()), error: None })]);
        assert_eq!(rig.fake.calls(), [] as [&str; 0], "nothing is asked of Spotify while signed out");

        rig.fake.script().signed_in = true;
        rig.fake.script().playlists.push_back(page(vec![summary("one")], 0, 1, None));
        assert_eq!(rig.send(Request::Open), [Update::Stage(Stage::LoadingPlaylists)]);
        let listed = rig.after(0);
        let [Update::Stage(Stage::Playlists(list))] = listed.as_slice() else { panic!("{listed:?}") };
        assert_eq!(list.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), [LIKED_SONGS, "one"]);
        assert_eq!(list[0].name, "Liked Songs");
        assert_eq!(rig.remote.wait(rig.now), None, "nothing is due once the list is there");
    }

    #[test]
    fn playlists_are_listed_over_several_pages() {
        let mut rig = Rig::new();
        rig.fake.script().playlists.extend([
            page(vec![summary("a"), summary("b")], 0, 5, Some(2)),
            page(vec![summary("c"), summary("d")], 0, 5, Some(4)),
            page(vec![summary("e")], 0, 5, None),
        ]);
        rig.send(Request::Open);
        assert_eq!(rig.after(0), []);
        assert_eq!(rig.after(0), []);
        let listed = rig.after(0);
        let [Update::Stage(Stage::Playlists(list))] = listed.as_slice() else { panic!("{listed:?}") };
        assert_eq!(list.len(), 6);
        assert_eq!(rig.fake.calls(), ["playlists 0", "playlists 2", "playlists 4"]);
    }

    #[test]
    fn a_listing_that_never_ends_is_cut_off() {
        let mut rig = Rig::new();
        // A page that points at itself, and one that goes on for ever.
        rig.fake.script().playlists.push_back(page(vec![summary("a")], 0, 9, Some(0)));
        rig.send(Request::Open);
        assert_eq!(stages(&rig.after(0)).len(), 1, "a page that leads nowhere new ends the listing");

        for n in 0..100 {
            rig.fake.script().playlists.push_back(page((0..50).map(|i| summary(&format!("{n}-{i}"))).collect(), 0, 99_999, Some((n + 1) * 50)));
        }
        rig.send(Request::Open);
        let listed = rig.pass(1000);
        let Some(Stage::Playlists(list)) = stages(&listed).pop() else { panic!("{listed:?}") };
        assert_eq!(list.len(), MAX_PLAYLISTS);
    }

    #[test]
    fn a_failed_listing_says_why_and_can_be_tried_again() {
        let mut rig = Rig::new();
        rig.fake.script().playlists.push_back(Err(ApiError::Network("dns".into())));
        rig.send(Request::Open);
        assert_eq!(rig.after(0), [Update::Stage(Stage::Failed("No connection to Spotify".into()))]);
        rig.fake.script().playlists.push_back(page(vec![], 0, 0, None));
        assert_eq!(rig.send(Request::Open), [Update::Stage(Stage::LoadingPlaylists)]);
        assert!(matches!(rig.after(0).as_slice(), [Update::Stage(Stage::Playlists(_))]));

        // A sign-in Spotify no longer accepts leads back to the sign-in.
        rig.fake.script().playlists.push_back(Err(ApiError::SignedOut));
        rig.send(Request::Open);
        let again = Stage::SignedOut { client_id: Some("c".repeat(32)), error: Some("Sign in to Spotify again.".into()) };
        assert_eq!(rig.after(0), [Update::Stage(again)]);
    }

    #[test]
    fn a_short_wait_asked_by_spotify_is_sat_out() {
        let mut rig = Rig::new();
        rig.fake.script().playlists.extend([Err(ApiError::RateLimited(Duration::from_secs(3))), page(vec![summary("a")], 0, 1, None)]);
        rig.send(Request::Open);
        assert_eq!(rig.after(0), []);
        assert_eq!(rig.remote.wait(rig.now), Some(Duration::from_secs(3)));
        assert_eq!(rig.after(2900), []);
        assert_eq!(rig.fake.calls(), ["playlists 0"], "no request is made during the wait");
        assert!(matches!(rig.after(100).as_slice(), [Update::Stage(Stage::Playlists(_))]));

        rig.fake.script().playlists.push_back(Err(ApiError::RateLimited(Duration::from_secs(600))));
        rig.send(Request::Open);
        assert_eq!(rig.after(0), [Update::Stage(Stage::Failed("Spotify is busy, try again in 10 min".into()))]);
    }

    #[test]
    fn signing_in_waits_for_the_browser() {
        let mut rig = Rig::new();
        rig.fake.script().signed_in = false;
        rig.fake.script().sign_in.extend([None, None, Some(Ok(()))]);
        rig.fake.script().playlists.push_back(page(vec![summary("a")], 0, 1, None));
        let id = "d".repeat(32);
        assert_eq!(
            rig.send(Request::SignIn { client_id: id.clone() }),
            [Update::Stage(Stage::WaitingForBrowser { address: "http://127.0.0.1:8898/".into() })]
        );
        assert_eq!(rig.remote.wait(rig.now), Some(SIGN_IN_POLL));
        assert_eq!(rig.after(100), []);
        assert_eq!(rig.send(Request::Open), [], "opening the dialog again leaves the sign-in alone");
        assert_eq!(rig.after(100), []);
        assert_eq!(rig.after(100), [Update::Stage(Stage::LoadingPlaylists)]);
        assert!(matches!(rig.after(0).as_slice(), [Update::Stage(Stage::Playlists(_))]));
        assert_eq!(rig.fake.calls(), ["cancel", &format!("begin {id}"), "playlists 0"]);
    }

    #[test]
    fn a_sign_in_that_fails_or_is_cancelled_leads_back_to_the_client_id() {
        let mut rig = Rig::new();
        rig.fake.script().signed_in = false;
        rig.fake.script().client_id = None;
        rig.fake.script().begin = Err(ApiError::Other("A Client ID is 32 characters, 0-9 a-f.".into()));
        assert_eq!(
            rig.send(Request::SignIn { client_id: "nope".into() }),
            [Update::Stage(Stage::SignedOut { client_id: None, error: Some("A Client ID is 32 characters, 0-9 a-f.".into()) })]
        );

        let id = "d".repeat(32);
        rig.fake.script().begin = Ok("http://127.0.0.1:8898/".into());
        rig.fake.script().sign_in.push_back(Some(Err(ApiError::Other("Spotify sign-in was refused".into()))));
        rig.send(Request::SignIn { client_id: id.clone() });
        assert_eq!(
            rig.after(100),
            [Update::Stage(Stage::SignedOut { client_id: Some(id.clone()), error: Some("Spotify sign-in was refused".into()) })]
        );
        assert_eq!(rig.remote.wait(rig.now), None);

        rig.send(Request::SignIn { client_id: id.clone() });
        rig.fake.calls();
        assert_eq!(rig.send(Request::Cancel), [Update::Stage(Stage::SignedOut { client_id: Some(id), error: None })]);
        assert_eq!(rig.fake.calls(), ["cancel"]);
        assert_eq!(rig.after(100), [], "a cancelled sign-in is not waited for");
    }

    fn listed(rig: &mut Rig) {
        rig.fake.script().playlists.push_back(page(vec![summary("a")], 0, 1, None));
        rig.send(Request::Open);
        rig.after(0);
        rig.fake.calls();
    }

    #[test]
    fn a_playlist_is_loaded_page_by_page() {
        let mut rig = Rig::new();
        listed(&mut rig);
        rig.fake.script().tracks.extend([
            page(vec![track(1), track(2)], 1, 5, Some(100)),
            page(vec![track(3)], 1, 5, None),
        ]);
        let name = "Road trip".to_string();
        assert_eq!(
            rig.send(Request::Import { id: "a".into(), name: name.clone() }),
            [Update::Stage(Stage::LoadingTracks { name: name.clone(), done: 0, total: None })]
        );
        assert_eq!(rig.after(0), [Update::Stage(Stage::LoadingTracks { name: name.clone(), done: 3, total: Some(5) })]);
        let done = rig.after(0);
        let [Update::Imported { name: got, tracks, skipped }, Update::Stage(Stage::Playlists(list))] = done.as_slice() else {
            panic!("{done:?}")
        };
        assert_eq!((got.as_str(), tracks.len(), *skipped, list.len()), ("Road trip", 3, 2, 2));
        assert_eq!(tracks[2], track(3));
        assert_eq!(rig.fake.calls(), ["tracks a 0", "tracks a 100"]);
        assert_eq!(rig.remote.wait(rig.now), None);
    }

    #[test]
    fn a_load_can_be_cancelled_and_can_fail_without_a_result() {
        let mut rig = Rig::new();
        listed(&mut rig);
        rig.fake.script().tracks.push_back(page(vec![track(1)], 0, 300, Some(100)));
        rig.send(Request::Import { id: "a".into(), name: "A".into() });
        rig.after(0);
        let cancelled = rig.send(Request::Cancel);
        assert!(matches!(cancelled.as_slice(), [Update::Stage(Stage::Playlists(_))]), "{cancelled:?}");
        assert_eq!(rig.after(0), []);
        assert_eq!(rig.fake.calls(), ["tracks a 0"], "no page is read after the cancel");

        rig.fake.script().tracks.extend([page(vec![track(1)], 0, 300, Some(100)), Err(ApiError::Network("reset".into()))]);
        rig.send(Request::Import { id: "a".into(), name: "A".into() });
        rig.after(0);
        assert_eq!(rig.after(0), [Update::Stage(Stage::Failed("No connection to Spotify".into()))]);

        rig.fake.script().tracks.push_back(Err(ApiError::NotFound));
        rig.send(Request::Import { id: "a".into(), name: "A".into() });
        assert_eq!(
            rig.after(0),
            [Update::Stage(Stage::Failed("Spotify does not let other programs read this playlist.".into()))]
        );

        rig.fake.script().signed_in = false;
        let refused = rig.send(Request::Import { id: "a".into(), name: "A".into() });
        assert!(matches!(refused.as_slice(), [Update::Stage(Stage::SignedOut { .. })]), "{refused:?}");
    }

    #[test]
    fn a_playlist_longer_than_the_limit_is_cut_and_the_rest_counted() {
        let mut rig = Rig::new();
        listed(&mut rig);
        for n in 0..101 {
            rig.fake.script().tracks.push_back(page((0..100).map(|i| track(n * 100 + i)).collect(), 0, 10_100, Some((n + 1) * 100)));
        }
        rig.send(Request::Import { id: "a".into(), name: "A".into() });
        let updates = rig.pass(2000);
        let Some(Update::Imported { tracks, skipped, .. }) = updates.iter().find(|u| matches!(u, Update::Imported { .. })) else {
            panic!("nothing loaded")
        };
        assert_eq!((tracks.len(), *skipped), (MAX_TRACKS, 100));
        assert_eq!(rig.fake.calls().len(), 100, "the page after the limit is not asked for");
    }

    #[test]
    fn the_device_is_the_active_one_or_the_only_sensible_one() {
        let pick = |devices: Vec<Device>| choose(devices).map(|device| device.id).map_err(|trouble| match trouble {
            Trouble::Halt(message) => message,
            _ => "other".to_string(),
        });
        let (phone, pc, tv) = (device("phone", "Phone", false, false), device("pc", "Desk", false, true), device("tv", "TV", false, false));
        let active = |mut device: Device| {
            device.active = true;
            device
        };
        assert_eq!(pick(vec![pc.clone(), active(phone.clone())]), Ok("phone".into()));
        assert_eq!(pick(vec![phone.clone(), pc.clone(), tv.clone()]), Ok("pc".into()));
        assert_eq!(pick(vec![phone.clone()]), Ok("phone".into()));
        assert_eq!(pick(vec![]), Err("No device: open the Spotify app".into()));
        assert_eq!(pick(vec![phone.clone(), tv]), Err("Pick a device in the Spotify app".into()));
        assert_eq!(pick(vec![pc.clone(), device("pc2", "Laptop", false, true)]), Err("Pick a device in the Spotify app".into()));
    }

    #[test]
    fn a_track_plays_on_the_device_and_the_clock_follows() {
        let mut rig = Rig::new();
        assert_eq!(rig.load(1, A), []);
        assert_eq!(rig.fake.calls(), ["devices", "play pc A 0"]);
        assert_eq!(rig.after(1000), [], "the device is not asked at once");
        assert_eq!(rig.position_ms(), 1000);

        rig.fake.report(shows(A, true, 1300));
        let started = rig.after(500);
        assert_eq!(
            started,
            [Update::Started { id: 1, device: "Desk".into(), volume: Some(70) }, Update::Notice("Playing on Desk".into())]
        );
        // The second look comes soon, and sets the clock by the device.
        rig.fake.report(shows(A, true, 4200));
        assert_eq!(rig.after(3000), []);
        assert_eq!(rig.position_ms(), 4200);
        assert_eq!(rig.fake.calls(), ["playing", "playing"]);

        // From then on the device is asked four times a minute.
        rig.pass(60_000);
        assert_eq!(rig.fake.calls().len(), 4);
    }

    #[test]
    fn pause_resume_and_seek_reach_the_device() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.after(8500);
        rig.fake.calls();
        assert_eq!(rig.send(Request::Pause), []);
        assert_eq!(rig.fake.calls(), ["pause pc"]);
        assert_eq!(rig.position_ms(), 10_000);
        rig.pass(5000);
        assert_eq!(rig.position_ms(), 10_000, "a paused clock stands");
        assert_eq!(rig.send(Request::Pause), [], "a second pause asks nothing");
        rig.fake.calls();

        // Resuming names the track and the place, whatever the device holds by now.
        assert_eq!(rig.send(Request::Resume), []);
        assert_eq!(rig.fake.calls(), ["play pc A 10000"]);
        assert_eq!(rig.after(1500), [Update::Started { id: 1, device: "Desk".into(), volume: Some(70) }]);
        assert_eq!(rig.position_ms(), 11_500);

        assert_eq!(rig.send(Request::Seek(Duration::from_secs(100))), []);
        assert_eq!(rig.fake.calls(), ["playing", "seek pc 100000"]);
        assert_eq!(rig.position_ms(), 100_000);
        rig.after(1000);
        assert_eq!(rig.position_ms(), 101_000);

        assert_eq!(rig.send(Request::Stop), []);
        assert_eq!(rig.fake.calls(), ["pause pc"]);
        assert_eq!(rig.position_ms(), 0);
        assert_eq!(rig.remote.wait(rig.now), None, "a stopped remote asks nothing");
        assert_eq!(rig.pass(60_000), []);
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
    }

    #[test]
    fn a_track_loaded_paused_waits_for_the_resume() {
        let mut rig = Rig::new();
        let start = Duration::from_secs(42);
        assert_eq!(rig.send(Request::Load { id: 1, uri: A.into(), start, paused: true, duration: Some(LENGTH) }), []);
        assert_eq!(rig.pass(30_000), []);
        assert_eq!(rig.fake.calls(), [] as [&str; 0], "nothing is sent for a track that waits");
        assert_eq!(rig.position_ms(), 42_000);
        rig.send(Request::Seek(Duration::from_secs(50)));
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
        rig.send(Request::Resume);
        assert_eq!(rig.fake.calls(), ["devices", "play pc A 50000"]);
        rig.after(1000);
        assert_eq!(rig.position_ms(), 51_000);

        // A stop while it waits leaves the device alone too.
        let mut rig = Rig::new();
        rig.send(Request::Load { id: 1, uri: A.into(), start, paused: true, duration: Some(LENGTH) });
        rig.send(Request::Stop);
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
    }

    #[test]
    fn an_old_report_never_undoes_a_newer_command() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.after(5000);
        rig.send(Request::Pause);
        // Spotify still says "playing" for a moment.
        rig.fake.report(shows(A, true, 7000));
        rig.remote.next_poll = Some(rig.now);
        assert_eq!(rig.after(1000), []);
        assert_eq!(rig.position_ms(), 6500, "the paused clock is not moved by it");

        rig.send(Request::Resume);
        rig.fake.report(shows(A, false, 6500));
        assert_eq!(rig.after(1500), [Update::Started { id: 1, device: "Desk".into(), volume: Some(70) }]);
        assert_eq!(rig.position_ms(), 8000, "an old \"paused\" does not stop the clock");

        rig.send(Request::Seek(Duration::from_secs(90)));
        rig.fake.report(shows(A, true, 9000));
        rig.remote.next_poll = Some(rig.now);
        assert_eq!(rig.after(1000), []);
        assert_eq!(rig.position_ms(), 91_000, "a position from before the seek is not taken");
    }

    #[test]
    fn the_first_report_may_still_show_the_track_before() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.after(5000);
        rig.fake.calls();
        assert_eq!(rig.load(2, B), []);
        assert_eq!(rig.fake.calls(), ["play pc B 0"], "the device chosen is used again");
        // The device still shows the old track: not a takeover, and not the start.
        rig.fake.report(shows(A, true, 6500));
        assert_eq!(rig.after(1500), []);
        rig.fake.report(shows(B, true, 2800));
        assert_eq!(rig.after(1500), [Update::Started { id: 2, device: "Desk".into(), volume: Some(70) }]);
    }

    #[test]
    fn another_release_of_the_same_recording_counts_as_the_track() {
        let mut rig = Rig::new();
        rig.load(1, A);
        rig.fake.report(shows(OTHER, true, 1400));
        let started = rig.after(1500);
        assert!(matches!(started.first(), Some(Update::Started { id: 1, .. })), "{started:?}");
        rig.fake.report(shows(OTHER, true, 20_000));
        assert_eq!(rig.pass(20_000), [], "its address is the track's from then on");
        assert!(rig.position_ms().abs_diff(21_500) < 2000);
    }

    #[test]
    fn something_that_played_before_is_not_taken_for_the_track() {
        let mut rig = Rig::new();
        rig.load(1, A);
        // What the user played an hour ago, far into it, or paused: not ours.
        rig.fake.report(shows(OTHER, true, 95_000));
        assert_eq!(rig.after(1500), []);
        rig.fake.report(shows(OTHER, false, 0));
        assert_eq!(rig.after(1500), []);
        rig.fake.report(None);
        assert_eq!(rig.after(1500), []);
        // It never shows: this track failed, and the device is not touched for it.
        rig.fake.calls();
        let failed = rig.pass(6000);
        assert_eq!(failed, [Update::Failed { id: 1, message: "Spotify did not start this track".into() }]);
        assert!(!rig.fake.calls().iter().any(|call| call.starts_with("pause")));
        assert_eq!(rig.remote.wait(rig.now), None);
    }

    #[test]
    fn the_end_comes_from_the_clock_when_the_device_was_seen_lately() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Seek(Duration::from_secs(180)));
        // One look six seconds before the end sets the clock: the device is half a
        // second behind.
        rig.pass(13_000);
        rig.fake.report(shows(A, true, 193_500));
        assert_eq!(rig.pass(1000), []);
        assert_eq!(rig.fake.calls().last().map(String::as_str), Some("playing"));
        assert_eq!(rig.position_ms(), 193_500);
        rig.fake.agree(A, &rig.clock);
        let from = rig.ms();
        let mut ended = Vec::new();
        while ended.is_empty() {
            ended = rig.pass(100);
        }
        assert_eq!(ended, [Update::Ended { id: 1 }]);
        assert_eq!(rig.ms() - from, 6300, "the track ends when the corrected clock says so, a little early");
        assert_eq!(rig.position_ms(), 199_800);
        rig.fake.calls();

        // The next track replaces it; nothing is paused in between.
        rig.load(2, B);
        assert_eq!(rig.fake.calls(), ["play pc B 0"]);
    }

    #[test]
    fn after_the_last_track_the_device_is_paused() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Seek(Duration::from_secs(195)));
        assert_eq!(rig.pass(6000), [Update::Ended { id: 1 }]);
        rig.fake.calls();
        rig.send(Request::Stop);
        assert_eq!(rig.fake.calls(), ["pause pc"], "so that Spotify does not play on by itself");
    }

    #[test]
    fn a_device_that_finished_by_itself_ends_the_track() {
        for report in [shows(A, false, 0), shows(A, false, 199_500), shows(OTHER, true, 300), None] {
            let mut rig = Rig::new();
            rig.playing(1, A);
            // The device says the track is a little shorter than the playlist did.
            rig.send(Request::Seek(Duration::from_secs(196)));
            rig.fake.report(report.clone());
            rig.remote.track.as_mut().unwrap().seen = None;
            rig.remote.next_poll = Some(rig.now + Duration::from_secs(2));
            assert_eq!(rig.after(2000), [Update::Ended { id: 1 }], "{report:?}");
        }
    }

    #[test]
    fn something_else_on_the_device_stops_ampline_and_is_left_alone() {
        for (report, message) in [(shows(OTHER, true, 4000), "Spotify is playing something else"), (None, "Spotify stopped playing")] {
            let mut rig = Rig::new();
            rig.playing(1, A);
            rig.fake.report(report);
            let updates = rig.pass(20_000);
            assert_eq!(updates, [Update::Halted { id: 1, message: message.into() }]);
            rig.fake.calls();
            // Stopping and quitting now pause nothing: what plays is not ours.
            rig.send(Request::Stop);
            rig.send(Request::Shutdown);
            assert_eq!(rig.fake.calls(), [] as [&str; 0]);
            assert_eq!(rig.pass(60_000), []);
        }
    }

    #[test]
    fn a_pause_or_resume_made_elsewhere_shows() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.fake.report(shows(A, false, 30_000));
        assert_eq!(rig.pass(20_000), [Update::Paused { id: 1 }]);
        assert_eq!(rig.position_ms(), 30_000);
        rig.after(5000);
        assert_eq!(rig.position_ms(), 30_000);

        rig.fake.report(shows(A, true, 31_000));
        assert_eq!(rig.pass(61_000), [Update::Resumed { id: 1 }]);
        rig.fake.calls();
        rig.send(Request::Pause);
        assert_eq!(rig.fake.calls(), ["pause pc"], "and the player's own pause works again");
    }

    #[test]
    fn a_track_that_moved_to_another_device_is_followed() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        let mut moved = shows(A, true, 20_000).unwrap();
        moved.device_id = Some("kitchen".into());
        moved.device_name = "Kitchen".into();
        moved.volume = Some(40);
        rig.fake.report(Some(moved));
        let updates = rig.pass(20_000);
        assert_eq!(updates, [Update::Volume(40), Update::Notice("Playing on Kitchen".into())]);
        rig.fake.calls();
        rig.send(Request::Pause);
        assert_eq!(rig.fake.calls(), ["pause kitchen"]);
    }

    #[test]
    fn what_keeps_a_track_from_playing_is_told_apart() {
        let cases: [(Result<(), ApiError>, Update); 5] = [
            (Err(ApiError::Forbidden("Playing needs Spotify Premium".into())), Update::Halted { id: 1, message: "Playing needs Spotify Premium".into() }),
            (Err(ApiError::Forbidden(String::new())), Update::Halted { id: 1, message: "Spotify refused to play".into() }),
            (Err(ApiError::RateLimited(Duration::from_secs(30))), Update::Halted { id: 1, message: "Spotify is busy, try again in 30 s".into() }),
            (Err(ApiError::SignedOut), Update::SignInNeeded { id: 1 }),
            (Err(ApiError::Other("odd".into())), Update::Halted { id: 1, message: "Spotify: odd".into() }),
        ];
        for (answer, update) in cases {
            let mut rig = Rig::new();
            rig.fake.script().play.push_back(answer);
            assert_eq!(rig.load(1, A), [update]);
            assert_eq!(rig.remote.next_poll, None);
            assert_eq!(rig.pass(30_000), []);
        }

        // The device may be gone: one is looked for again, once. A track that is
        // still not found is skipped.
        let mut rig = Rig::new();
        rig.fake.script().play.extend([Err(ApiError::NotFound), Ok(())]);
        assert_eq!(rig.load(1, A), []);
        assert_eq!(rig.fake.calls(), ["devices", "play pc A 0", "devices", "play pc A 0"]);
        let mut rig = Rig::new();
        rig.fake.script().play.extend([Err(ApiError::NotFound), Err(ApiError::NotFound)]);
        assert_eq!(rig.load(1, A), [Update::Failed { id: 1, message: "Not available on Spotify".into() }]);

        // A connection that fails once is tried again; twice stops.
        let mut rig = Rig::new();
        rig.fake.script().play.extend([Err(ApiError::Network("x".into())), Ok(())]);
        assert_eq!(rig.load(1, A), []);
        let mut rig = Rig::new();
        rig.fake.script().play.extend([Err(ApiError::Network("x".into())), Err(ApiError::Network("x".into()))]);
        assert_eq!(rig.load(1, A), [Update::Halted { id: 1, message: "No connection to Spotify".into() }]);
    }

    #[test]
    fn without_a_device_or_a_sign_in_nothing_plays() {
        let mut rig = Rig::new();
        rig.fake.script().devices = Ok(Vec::new());
        assert_eq!(rig.load(1, A), [Update::Halted { id: 1, message: "No device: open the Spotify app".into() }]);
        assert_eq!(rig.fake.calls(), ["devices"]);
        // The devices are looked up again at the next try.
        rig.fake.script().devices = Ok(vec![device("pc", "Desk", false, true)]);
        assert_eq!(rig.load(2, A), []);
        assert_eq!(rig.fake.calls(), ["devices", "play pc A 0"]);

        let mut rig = Rig::new();
        rig.fake.script().signed_in = false;
        assert_eq!(rig.load(1, A), [Update::SignInNeeded { id: 1 }]);
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
    }

    #[test]
    fn a_wait_asked_by_spotify_holds_for_the_next_track_too() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.fake.script().play.push_back(Err(ApiError::RateLimited(Duration::from_secs(60))));
        assert_eq!(rig.load(2, B), [Update::Halted { id: 2, message: "Spotify is busy, try again in 60 s".into() }]);
        assert_eq!(rig.fake.calls(), ["play pc B 0", "pause pc"], "the track before is silenced");
        rig.after(20_000);
        assert_eq!(rig.load(3, B), [Update::Halted { id: 3, message: "Spotify is busy, try again in 40 s".into() }]);
        assert_eq!(rig.fake.calls(), [] as [&str; 0], "nothing is sent during the wait");
        rig.after(41_000);
        assert_eq!(rig.load(4, B), []);
    }

    #[test]
    fn a_wait_at_the_end_of_a_track_still_ends_it() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Seek(Duration::from_secs(150)));
        rig.fake.script().playing = VecDeque::from([Err(ApiError::RateLimited(Duration::from_secs(120)))]);
        let ended = rig.pass(60_000);
        assert_eq!(ended, [Update::Ended { id: 1 }], "the clock is all there is to go by");
        assert_eq!(rig.fake.calls().iter().filter(|call| *call == "playing").count(), 1);
    }

    #[test]
    fn a_lost_connection_stops_after_a_while_and_not_at_once() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.fake.script().playing = VecDeque::from([Err(ApiError::Network("down".into()))]);
        assert_eq!(rig.pass(2500 + 14_000), [], "the clock runs on while the connection is tried again");
        assert_eq!(rig.pass(4000), [Update::Halted { id: 1, message: "No connection to Spotify".into() }]);

        // One that comes back in time is as if nothing happened.
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.fake.script().playing = VecDeque::from([Err(ApiError::Network("down".into()))]);
        rig.pass(8000);
        rig.fake.report(shows(A, true, 9500));
        assert_eq!(rig.pass(30_000), []);
        assert!(rig.remote.track.as_ref().unwrap().failing.is_none());
    }

    #[test]
    fn after_a_sleep_the_device_is_asked_before_anything_else() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.after(1000);
        // The computer slept for an hour. Spotify plays something else by now.
        rig.fake.report(shows(OTHER, true, 5000));
        let woke = rig.after(3_600_000);
        assert_eq!(woke, [Update::Halted { id: 1, message: "Spotify is playing something else".into() }]);

        // The same when a key press is the first thing after the sleep.
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.after(1000);
        rig.fake.report(shows(OTHER, true, 5000));
        rig.now += Duration::from_secs(3600);
        assert_eq!(rig.send(Request::Volume(50)), []);
        assert_eq!(rig.after(0), [Update::Halted { id: 1, message: "Spotify is playing something else".into() }]);

        // Or it still shows our track, paused where the lid closed.
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.after(1000);
        rig.fake.report(shows(A, false, 3000));
        assert_eq!(rig.after(3_600_000), [Update::Paused { id: 1 }]);
        assert_eq!(rig.position_ms(), 3000);
    }

    #[test]
    fn a_whole_track_plays_through_on_the_planned_waits_alone() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        let ended = rig.pass(LENGTH.as_millis() as u64);
        assert_eq!(ended, [Update::Ended { id: 1 }], "the long waits between reports are not taken for a sleep");
        assert_eq!(rig.position_ms(), 199_800);
        let polls = rig.fake.calls().iter().filter(|call| *call == "playing").count();
        assert!((12..=16).contains(&polls), "{polls} reports were asked for");

        // Reports that fail shortly before the end change nothing about that: the
        // device is asked again, and has finished two seconds early.
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Seek(Duration::from_secs(180)));
        rig.pass(13_900);
        let down = || Err(ApiError::Network("x".into()));
        rig.fake.script().playing = VecDeque::from([down(), down(), Ok(shows(A, false, 0))]);
        assert_eq!(rig.pass(4500), [Update::Ended { id: 1 }], "a device that finished is not taken for one that was paused");
        assert_eq!(rig.position_ms(), 198_000);
    }

    #[test]
    fn what_the_device_played_meanwhile_is_not_taken_for_the_resumed_track() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.pass(105_000);
        rig.send(Request::Pause);
        rig.after(1000);
        // The user plays another song in the Spotify app, then resumes in Ampline.
        // The first report still shows that song.
        rig.send(Request::Resume);
        rig.fake.report(shows(OTHER, true, 30_000));
        assert_eq!(rig.after(1500), []);
        assert_eq!(rig.after(1500), []);
        rig.fake.agree(A, &rig.clock);
        let started = rig.pass(1500);
        assert_eq!(started, [Update::Started { id: 1, device: "Desk".into(), volume: Some(70) }]);
        assert_eq!(rig.pass(30_000), [], "and the track is not given up for the song before");

        // The same on a track that plays as another release: its address is known.
        let mut rig = Rig::new();
        rig.load(1, A);
        rig.fake.report(shows(B, true, 1400));
        assert!(matches!(rig.after(1500).first(), Some(Update::Started { id: 1, .. })));
        rig.fake.report(shows(B, true, 50_000));
        rig.pass(50_000);
        rig.send(Request::Pause);
        rig.after(1000);
        rig.send(Request::Resume);
        rig.fake.report(shows(OTHER, true, rig.position_ms() as u64 + 500));
        assert_eq!(rig.after(1500), [], "a third address is not a release of this track, wherever it plays");
        rig.fake.report(shows(B, true, rig.position_ms() as u64));
        assert!(matches!(rig.after(1500).first(), Some(Update::Started { id: 1, .. })));
    }

    #[test]
    fn the_same_track_twice_in_a_row_starts_again() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Seek(Duration::from_secs(195)));
        assert_eq!(rig.pass(6000), [Update::Ended { id: 1 }]);
        // The report still shows the first run at its end, then stopped at zero.
        assert_eq!(rig.load(2, A), []);
        rig.fake.report(shows(A, true, 199_900));
        assert_eq!(rig.after(1500), [Update::Started { id: 2, device: "Desk".into(), volume: Some(70) }]);
        rig.fake.report(shows(A, false, 0));
        rig.remote.next_poll = Some(rig.now + Duration::from_millis(1500));
        assert_eq!(rig.after(1500), [], "the old run's end is not the new run's");
        assert_eq!(rig.fake.calls().last().map(String::as_str), Some("playing"));
        assert_eq!(rig.position_ms(), 3000);
        rig.fake.agree(A, &rig.clock);
        assert_eq!(rig.pass(3000), []);
        assert_eq!(rig.position_ms(), 6000);
    }

    #[test]
    fn the_volume_is_sent_when_the_slider_rests() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        for percent in [50, 40, 30] {
            rig.send(Request::Volume(percent));
            rig.after(100);
        }
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
        assert_eq!(rig.after(250), []);
        assert_eq!(rig.fake.calls(), ["volume pc 30"]);
        // A report from before the change does not move the slider back.
        rig.remote.next_poll = Some(rig.now);
        assert_eq!(rig.after(100), []);
        // A change made on the device does, once the dust has settled.
        let mut louder = shows(A, true, 30_000).unwrap();
        louder.volume = Some(90);
        rig.fake.report(Some(louder));
        assert_eq!(rig.pass(20_000), [Update::Volume(90)]);

        // Nothing is sent when no track of ours is on the device.
        rig.send(Request::Stop);
        rig.fake.calls();
        rig.send(Request::Volume(10));
        assert_eq!(rig.pass(1000), []);
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
    }

    #[test]
    fn a_device_with_its_own_volume_is_said_once() {
        let mut rig = Rig::new();
        rig.fake.script().devices = Ok(vec![Device { volume: None, ..device("pc", "Desk", true, true) }]);
        rig.load(1, A);
        let mut fixed = shows(A, true, 1500).unwrap();
        fixed.volume = None;
        rig.fake.report(Some(fixed));
        assert!(rig.after(1500).contains(&Update::Started { id: 1, device: "Desk".into(), volume: None }));
        rig.fake.calls();
        rig.send(Request::Volume(20));
        assert_eq!(rig.after(300), [Update::Notice("This device sets its own volume".into())]);
        rig.send(Request::Volume(30));
        assert_eq!(rig.after(300), []);
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
    }

    #[test]
    fn signing_out_and_quitting_silence_our_track() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        let out = rig.send(Request::SignOut);
        assert_eq!(
            out,
            [
                Update::Halted { id: 1, message: "Signed out of Spotify".into() },
                Update::Stage(Stage::SignedOut { client_id: Some("c".repeat(32)), error: None })
            ],
            "the player is told that its track is over"
        );
        assert_eq!(rig.fake.calls(), ["pause pc", "sign out"]);
        assert_eq!(rig.pass(30_000), []);

        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Shutdown);
        assert_eq!(rig.fake.calls(), ["pause pc"]);

        // A track of ours that is paused already needs nothing.
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.send(Request::Pause);
        rig.fake.calls();
        rig.send(Request::Shutdown);
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
    }

    #[test]
    fn a_pause_that_does_not_get_through_is_said() {
        let mut rig = Rig::new();
        rig.playing(1, A);
        rig.fake.script().pause.push_back(Err(ApiError::Network("x".into())));
        assert_eq!(rig.send(Request::Pause), [Update::Notice("No connection to Spotify".into())]);
        // The device plays on, and once that is certain Ampline shows it.
        rig.fake.report(shows(A, true, 9000));
        assert_eq!(rig.pass(5000), [Update::Resumed { id: 1 }]);

        // A device that is paused already refuses, which is no trouble.
        rig.fake.script().pause.push_back(Err(ApiError::Forbidden("Restriction violated".into())));
        assert_eq!(rig.send(Request::Pause), []);
    }

    #[test]
    fn a_pause_before_the_track_showed_holds_it() {
        let mut rig = Rig::new();
        rig.load(1, A);
        rig.after(500);
        rig.send(Request::Pause);
        assert_eq!(rig.fake.calls(), ["devices", "play pc A 0", "pause pc"]);
        assert_eq!(rig.pass(30_000), [], "a held track neither fails nor is asked about");
        assert_eq!(rig.fake.calls(), [] as [&str; 0]);
        rig.send(Request::Resume);
        assert_eq!(rig.fake.calls(), ["play pc A 500"]);
    }

    #[test]
    fn requests_that_a_later_one_replaces_are_dropped() {
        let load = |id| Request::Load { id, uri: A.into(), start: Duration::ZERO, paused: false, duration: None };
        let seek = |secs| Request::Seek(Duration::from_secs(secs));
        assert_eq!(
            coalesce(vec![load(1), Request::Pause, seek(1), Request::Volume(10), load(2), seek(2), seek(3), Request::Volume(20)]),
            [load(2), seek(3), Request::Volume(20)]
        );
        assert_eq!(coalesce(vec![load(1), Request::Open, seek(5), Request::Stop]), [Request::Open, Request::Stop]);
        assert_eq!(coalesce(vec![Request::Pause, Request::Resume]), [Request::Pause, Request::Resume]);
        assert_eq!(coalesce(vec![load(1), Request::Shutdown]), [Request::Shutdown]);
        let library = vec![Request::Open, Request::Cancel, Request::Import { id: "a".into(), name: "A".into() }, Request::SignOut];
        assert_eq!(coalesce(library.clone()), library);
        assert_eq!(coalesce(Vec::new()), []);
    }

    /// Waits for an update of the worker, which runs on real time.
    fn next(client: &mut Client) -> Update {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(update) = client.try_recv() {
                return update;
            }
            assert!(Instant::now() < deadline, "the worker did not answer");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_worker_starts_with_the_first_request_that_needs_spotify() {
        let fake = Fake::default();
        fake.script().playlists.push_back(page(vec![summary("a")], 0, 1, None));
        let made = Arc::new(Mutex::new(0));
        let (api, count) = (fake.clone(), Arc::clone(&made));
        let mut client = Client::with(move || {
            *count.lock().unwrap() += 1;
            Box::new(api.clone())
        });
        for request in [Request::Pause, Request::Resume, Request::Stop, Request::Seek(Duration::ZERO), Request::Volume(5), Request::Cancel] {
            client.send(request);
        }
        assert_eq!(client.try_recv(), None);
        assert_eq!(client.position(), Duration::ZERO);
        assert_eq!(*made.lock().unwrap(), 0, "none of these is a reason to reach for Spotify");
        client.send(Request::Shutdown);
        assert_eq!(*made.lock().unwrap(), 0);

        client.send(Request::Open);
        assert_eq!(next(&mut client), Update::Stage(Stage::LoadingPlaylists));
        assert!(matches!(next(&mut client), Update::Stage(Stage::Playlists(_))));
        assert_eq!(*made.lock().unwrap(), 1);

        client.send(Request::Load { id: 3, uri: A.into(), start: Duration::ZERO, paused: false, duration: Some(LENGTH) });
        fake.report(shows(A, true, 1500));
        assert_eq!(next(&mut client), Update::Started { id: 3, device: "Desk".into(), volume: Some(70) });
        assert_eq!(next(&mut client), Update::Notice("Playing on Desk".into()));
        assert!(client.position() >= Duration::from_secs(1));

        // Quitting pauses the device before the program ends.
        fake.calls();
        client.send(Request::Shutdown);
        assert_eq!(fake.calls(), ["pause pc"]);
        assert_eq!(client.try_recv(), None);
    }

    #[test]
    fn a_worker_that_dies_is_reported_and_replaced() {
        struct Broken;
        impl Api for Broken {
            fn client_id(&self) -> Option<String> {
                None
            }
            fn signed_in(&self) -> bool {
                panic!("the worker dies here, as a test");
            }
            fn begin_sign_in(&mut self, _: &str) -> Result<String, ApiError> {
                unreachable!()
            }
            fn poll_sign_in(&mut self) -> Option<Result<(), ApiError>> {
                None
            }
            fn cancel_sign_in(&mut self) {}
            fn sign_out(&mut self) {}
            fn playlists(&mut self, _: usize) -> Result<Page<PlaylistSummary>, ApiError> {
                unreachable!()
            }
            fn tracks(&mut self, _: &str, _: usize) -> Result<Page<Track>, ApiError> {
                unreachable!()
            }
            fn devices(&mut self) -> Result<Vec<Device>, ApiError> {
                unreachable!()
            }
            fn play(&mut self, _: &str, _: &str, _: Duration) -> Result<(), ApiError> {
                unreachable!()
            }
            fn pause(&mut self, _: &str) -> Result<(), ApiError> {
                unreachable!()
            }
            fn seek(&mut self, _: &str, _: Duration) -> Result<(), ApiError> {
                unreachable!()
            }
            fn set_volume(&mut self, _: &str, _: u8) -> Result<(), ApiError> {
                unreachable!()
            }
            fn playing(&mut self) -> Result<Option<Playing>, ApiError> {
                unreachable!()
            }
        }

        let made = Arc::new(Mutex::new(0));
        let count = Arc::clone(&made);
        let mut client = Client::with(move || {
            *count.lock().unwrap() += 1;
            Box::new(Broken)
        });
        client.send(Request::Load { id: 9, uri: A.into(), start: Duration::ZERO, paused: false, duration: None });
        assert_eq!(next(&mut client), Update::Halted { id: 9, message: "Spotify stopped working".into() });
        assert_eq!(next(&mut client), Update::Stage(Stage::Failed("Spotify stopped working".into())));
        assert_eq!(client.try_recv(), None);
        client.send(Request::Open);
        assert!(matches!(next(&mut client), Update::Stage(Stage::Failed(_))));
        assert_eq!(*made.lock().unwrap(), 2, "the next request starts a new worker");
    }
}
