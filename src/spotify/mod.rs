//! Spotify playlists: signing in, reading the account's playlists, and playing their
//! tracks by remote control.
//!
//! Ampline does not decode Spotify's audio. A track plays on a Spotify device of the
//! user's account (the Spotify app on this computer, a phone, a speaker) and Ampline
//! tells that device what to do through Spotify's Web API, with a client id the user
//! registered themselves. Nothing here runs until the user asks for it: the worker
//! thread starts with the first request, and only then is the saved sign-in read.
//!
//! The player talks to a [`Backend`] with [`Request`]s and hears back through
//! [`Update`]s. The real backend is [`remote::Client`], a thread around
//! [`remote::Remote`], which does its network calls through an [`Api`]. Tests give the
//! player a scripted backend and the remote a scripted `Api`, so none of them reaches
//! Spotify.

pub mod api;
pub mod auth;
pub mod remote;

use std::fmt;
use std::time::Duration;

use crate::core::TrackId;
use crate::playlist::tags;

/// Port of the redirect address the user registers with their Spotify app. The
/// sign-in listener takes it when it is free and any other port when it is not, which
/// Spotify allows on a loopback address.
pub const REDIRECT_PORT: u16 = 8898;
/// Path of the redirect address. This part must match the registration exactly.
pub const REDIRECT_PATH: &str = "/callback";
/// The redirect address as the user has to enter it on Spotify's site.
pub const REDIRECT_ADDRESS: &str = "http://127.0.0.1:8898/callback";

/// Id under which the tracks the user saved ("Liked Songs") are listed and loaded.
pub const LIKED_SONGS: &str = "liked";

/// Longest name or title kept from Spotify, in characters.
const MAX_NAME_CHARS: usize = 256;

/// Whether this is a well-formed client id: 32 hexadecimal digits.
pub fn is_client_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Text from Spotify made safe to draw: no control characters or escape sequences, no
/// characters that reorder the text around them, and not longer than a title needs.
pub fn clean_name(text: &str) -> String {
    let reorders = |c: char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}');
    let visible: String = text.chars().filter(|&c| !reorders(c)).collect();
    let mut clean = tags::clean_text(&visible);
    if let Some((end, _)) = clean.char_indices().nth(MAX_NAME_CHARS) {
        clean.truncate(end);
        clean.truncate(clean.trim_end().len());
    }
    clean
}

/// One playlist of the account, as the picker lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistSummary {
    /// Spotify's id of the playlist, or [`LIKED_SONGS`].
    pub id: String,
    pub name: String,
    /// Who owns it, when that is someone other than the user.
    pub owner: Option<String>,
    /// How many tracks it holds, when Spotify said.
    pub tracks: Option<usize>,
}

/// One track of a playlist that can be played.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    /// `spotify:track:` and the id.
    pub uri: String,
    /// "Artist - Title", already cleaned.
    pub title: String,
    pub duration: Option<Duration>,
}

/// Where the user stands on the way to a list of playlists. The dialog draws this.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Stage {
    /// Nothing has been asked for yet.
    #[default]
    Idle,
    /// Not signed in: the dialog asks for the client id, which is filled in when one
    /// was given before. `error` says why the last attempt did not work.
    SignedOut { client_id: Option<String>, error: Option<String> },
    /// The browser was sent to Spotify. `address` is where to go when no page opened.
    WaitingForBrowser { address: String },
    LoadingPlaylists,
    Playlists(Vec<PlaylistSummary>),
    /// A playlist's tracks are being read, `done` of `total` so far.
    LoadingTracks { name: String, done: usize, total: Option<usize> },
    /// Something other than the sign-in failed. Trying again starts over.
    Failed(String),
}

/// What the player asks of the backend.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    // The account and its playlists
    /// The dialog was opened: say where the user stands, and list the playlists when
    /// signed in.
    Open,
    /// Sign in with this client id: remember it, open the browser and wait for it.
    SignIn { client_id: String },
    /// Give up the sign-in, listing or import in progress.
    Cancel,
    /// Read all tracks of a playlist. Answered with [`Update::Imported`].
    Import { id: String, name: String },
    /// Forget the sign-in. The client id is kept.
    SignOut,

    // Playback
    /// Play this track from `start`, in place of whatever plays. With `paused`
    /// nothing is sent to the device until [`Request::Resume`].
    Load { id: TrackId, uri: String, start: Duration, paused: bool, duration: Option<Duration> },
    Pause,
    Resume,
    /// Stop the track: the device is paused and the track forgotten.
    Stop,
    Seek(Duration),
    /// Set the device's volume in percent.
    Volume(u8),
    /// The program is ending: pause the device if it plays our track, then end.
    Shutdown,
}

/// What the backend tells the player. Updates about a track carry the id of its
/// [`Request::Load`], and the player ignores those of a track it has moved on from.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Stage(Stage),
    /// A playlist was read: `tracks` in order, and `skipped` items that cannot be
    /// played here (podcast episodes, local files, tracks Spotify no longer has).
    Imported { name: String, tracks: Vec<Track>, skipped: usize },
    /// The device took the track. `volume` is the device's, when it can be set.
    Started { id: TrackId, device: String, volume: Option<u8> },
    /// The track played to its end.
    Ended { id: TrackId },
    /// This track cannot be played; the next one may.
    Failed { id: TrackId, message: String },
    /// Playing cannot go on (no device, no connection, another program took the
    /// device over, the account may not play): stop on this track.
    Halted { id: TrackId, message: String },
    /// Playing needs a sign-in first: stop on this track and offer the dialog.
    SignInNeeded { id: TrackId },
    /// The device was paused from somewhere else.
    Paused { id: TrackId },
    /// The device was set playing again from somewhere else.
    Resumed { id: TrackId },
    /// The device's volume, when it differs from what the player was told.
    Volume(u8),
    /// A message for the title line.
    Notice(String),
}

/// What the player needs of Spotify. Nothing may block here: `send` hands the request
/// to a worker, and `try_recv` returns at once.
pub trait Backend: Send {
    fn send(&mut self, request: Request);

    fn try_recv(&mut self) -> Option<Update>;

    /// Where the device is in the track that was loaded last.
    fn position(&self) -> Duration;
}

/// The backend of a player that was given none: it answers that Spotify is not
/// available, and plays nothing.
#[derive(Debug, Default)]
pub struct Unavailable {
    updates: std::collections::VecDeque<Update>,
}

impl Backend for Unavailable {
    fn send(&mut self, request: Request) {
        let message = "Spotify is not available here".to_string();
        match request {
            Request::Open | Request::SignIn { .. } | Request::Import { .. } => {
                self.updates.push_back(Update::Stage(Stage::Failed(message)));
            }
            Request::Load { id, .. } => self.updates.push_back(Update::Halted { id, message }),
            _ => {}
        }
    }

    fn try_recv(&mut self) -> Option<Update> {
        self.updates.pop_front()
    }

    fn position(&self) -> Duration {
        Duration::ZERO
    }
}

/// Why a call to Spotify did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// There is no sign-in, or Spotify no longer accepts it.
    SignedOut,
    /// Spotify refused (403), with its reason: for the player calls most often an
    /// account without Premium.
    Forbidden(String),
    /// Spotify does not know the device, the playlist or the track (404).
    NotFound,
    /// Too many requests (429). Nothing should be sent for this long.
    RateLimited(Duration),
    /// Spotify could not be reached, or did not answer in time.
    Network(String),
    /// Anything else, with a short description.
    Other(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::SignedOut => f.write_str("Not signed in to Spotify"),
            ApiError::Forbidden(reason) if reason.is_empty() => f.write_str("Spotify refused the request"),
            ApiError::Forbidden(reason) => write!(f, "Spotify: {reason}"),
            ApiError::NotFound => f.write_str("Spotify did not find it"),
            ApiError::RateLimited(wait) => {
                let secs = wait.as_secs().max(1);
                if secs >= 120 {
                    write!(f, "Spotify is busy, try again in {} min", secs.div_ceil(60))
                } else {
                    write!(f, "Spotify is busy, try again in {secs} s")
                }
            }
            ApiError::Network(_) => f.write_str("No connection to Spotify"),
            ApiError::Other(what) => write!(f, "Spotify: {what}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// Some items of a longer list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Items of this page that were left out because they cannot be used.
    pub skipped: usize,
    /// How many items the whole list has, when Spotify said.
    pub total: Option<usize>,
    /// Offset of the next page, or `None` after the last one.
    pub next: Option<usize>,
}

/// A device Spotify can play on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// The device playback is on, or was on last.
    pub active: bool,
    /// A computer, as opposed to a phone or a speaker.
    pub computer: bool,
    /// Its volume in percent, or `None` when the volume cannot be set from outside.
    pub volume: Option<u8>,
}

/// What a device is doing, as Spotify reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playing {
    /// Address of the track, when there is one.
    pub uri: Option<String>,
    pub playing: bool,
    pub progress: Duration,
    /// Length of that track as the device plays it, which can differ a little from
    /// the length the playlist gave.
    pub duration: Option<Duration>,
    pub device_id: Option<String>,
    pub device_name: String,
    /// The device's volume in percent, or `None` when it cannot be set from outside.
    pub volume: Option<u8>,
}

/// The calls to Spotify the remote makes. Each one may block for a few seconds, and is
/// therefore made on the worker thread only.
pub trait Api: Send {
    /// The client id given before, if any. Reads no more than the saved sign-in.
    fn client_id(&self) -> Option<String>;

    /// Whether a sign-in is saved. Spotify may still refuse it.
    fn signed_in(&self) -> bool;

    /// Remembers the client id, starts listening for the browser and opens it.
    /// Returns the address to show for opening by hand.
    fn begin_sign_in(&mut self, client_id: &str) -> Result<String, ApiError>;

    /// How the sign-in is going: `None` while the browser has not come back. Returns
    /// at once.
    fn poll_sign_in(&mut self) -> Option<Result<(), ApiError>>;

    fn cancel_sign_in(&mut self);

    /// Forgets the sign-in and keeps the client id.
    fn sign_out(&mut self);

    /// One page of the account's playlists, starting at `offset`.
    fn playlists(&mut self, offset: usize) -> Result<Page<PlaylistSummary>, ApiError>;

    /// One page of a playlist's playable tracks. `playlist` is an id, or
    /// [`LIKED_SONGS`].
    fn tracks(&mut self, playlist: &str, offset: usize) -> Result<Page<Track>, ApiError>;

    /// The devices that take commands.
    fn devices(&mut self) -> Result<Vec<Device>, ApiError>;

    /// Plays one track on a device, from `position`, in place of whatever plays.
    fn play(&mut self, device: &str, uri: &str, position: Duration) -> Result<(), ApiError>;

    fn pause(&mut self, device: &str) -> Result<(), ApiError>;

    fn seek(&mut self, device: &str, position: Duration) -> Result<(), ApiError>;

    fn set_volume(&mut self, device: &str, percent: u8) -> Result<(), ApiError>;

    /// What is playing now, or `None` when nothing is and no device is active.
    fn playing(&mut self) -> Result<Option<Playing>, ApiError>;
}

/// What the tests of the player and of the interface use in place of Spotify.
#[cfg(test)]
pub mod testing {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A backend that records what it is asked and reports what a test says.
    #[derive(Clone, Default)]
    pub struct Scripted(Arc<Mutex<Script>>);

    #[derive(Default)]
    struct Script {
        requests: Vec<Request>,
        updates: VecDeque<Update>,
        position: Duration,
    }

    impl Scripted {
        /// What was asked since the last call.
        pub fn requests(&self) -> Vec<Request> {
            std::mem::take(&mut self.0.lock().unwrap().requests)
        }

        pub fn report(&self, update: Update) {
            self.0.lock().unwrap().updates.push_back(update);
        }

        /// Sets where the device is in the track, in seconds.
        pub fn at(&self, secs: u64) {
            self.0.lock().unwrap().position = Duration::from_secs(secs);
        }
    }

    impl Backend for Scripted {
        fn send(&mut self, request: Request) {
            self.0.lock().unwrap().requests.push(request);
        }

        fn try_recv(&mut self) -> Option<Update> {
            self.0.lock().unwrap().updates.pop_front()
        }

        fn position(&self) -> Duration {
            self.0.lock().unwrap().position
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_id_is_32_hex_digits() {
        assert!(is_client_id("3f9a1c0be27d4458a6c1f09d73e5b812"));
        assert!(is_client_id("3F9A1C0BE27D4458A6C1F09D73E5B812"));
        for bad in ["", "3f9a1c0be27d4458a6c1f09d73e5b81", "3f9a1c0be27d4458a6c1f09d73e5b8123", "3f9a1c0be27d4458a6c1f09d73e5b81g", "3f9a1c0be27d4458a6c1f09d73e5b81 "] {
            assert!(!is_client_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn names_from_spotify_cannot_disturb_the_terminal() {
        assert_eq!(clean_name("  Road\ttrip \n"), "Road trip");
        assert_eq!(clean_name("a\u{1b}[31mb\u{7}c"), "abc");
        assert_eq!(clean_name("safe\u{202e}txt.exe\u{2066}x\u{2069}\u{200f}"), "safetxt.exex");
        assert_eq!(clean_name(""), "");
        let long = clean_name(&"長 ".repeat(1000));
        assert_eq!(long.chars().count(), MAX_NAME_CHARS - 1);
        assert!(!long.ends_with(' '));
    }

    #[test]
    fn errors_read_as_short_messages() {
        assert_eq!(ApiError::RateLimited(Duration::from_secs(30)).to_string(), "Spotify is busy, try again in 30 s");
        assert_eq!(ApiError::RateLimited(Duration::from_secs(290)).to_string(), "Spotify is busy, try again in 5 min");
        assert_eq!(ApiError::RateLimited(Duration::ZERO).to_string(), "Spotify is busy, try again in 1 s");
        assert_eq!(ApiError::Network("dns".into()).to_string(), "No connection to Spotify");
        assert_eq!(ApiError::Forbidden(String::new()).to_string(), "Spotify refused the request");
    }

    #[test]
    fn without_a_backend_spotify_says_it_is_not_available() {
        let mut none = Unavailable::default();
        none.send(Request::Pause);
        assert_eq!(none.try_recv(), None);
        none.send(Request::Open);
        assert!(matches!(none.try_recv(), Some(Update::Stage(Stage::Failed(_)))));
        none.send(Request::Load { id: 7, uri: "spotify:track:4iV5W9uYEdYUVa79Axb7Rh".into(), start: Duration::ZERO, paused: false, duration: None });
        assert!(matches!(none.try_recv(), Some(Update::Halted { id: 7, .. })));
        assert_eq!(none.position(), Duration::ZERO);
    }
}
