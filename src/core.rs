//! Types shared by the audio pipeline, the player controller and the UI.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

/// Number of equalizer bands.
pub const EQ_BANDS: usize = 10;

/// Center frequency of each equalizer band in Hz, low to high.
pub const EQ_FREQS: [f32; EQ_BANDS] = [
    60.0, 170.0, 310.0, 600.0, 1_000.0, 3_000.0, 6_000.0, 12_000.0, 14_000.0, 16_000.0,
];

/// Largest boost or cut of a band or the preamp, in dB.
pub const EQ_MAX_DB: f32 = 12.0;

/// Frames carried by one audio block between the engine and the output callback.
pub const BLOCK_FRAMES: usize = 256;

/// One stereo frame: left, right.
pub type Frame = [f32; 2];

/// Identifies one load of a playlist entry by the engine. A new id is issued every time
/// a track is handed to the engine, so the same file played twice has two ids.
pub type TrackId = u64;

/// Where a playlist entry's audio comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Location {
    File(PathBuf),
    Url(String),
    /// A track on Spotify, as its `spotify:track:` address. It is not decoded here:
    /// a Spotify device plays it and the player controls that device.
    Spotify(String),
}

/// What begins the address of a Spotify track.
const SPOTIFY_TRACK: &str = "spotify:track:";

impl Location {
    /// Classifies user input: anything starting with `http://` or `https://`
    /// (in any case) is a URL, the address of a Spotify track is that track, and
    /// everything else a file path.
    pub fn parse(input: &str) -> Location {
        let lower = input.trim_start().to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            Location::Url(input.trim().to_string())
        } else if let Some(track) = Location::spotify(input) {
            track
        } else {
            Location::File(PathBuf::from(input))
        }
    }

    /// The Spotify track this text is the address of: `spotify:track:` and the 22
    /// letters and digits of its id, with nothing else around it but spaces.
    pub fn spotify(input: &str) -> Option<Location> {
        let text = input.trim();
        let id = text.strip_prefix(SPOTIFY_TRACK)?;
        let valid = id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric());
        valid.then(|| Location::Spotify(text.to_string()))
    }

    pub fn is_url(&self) -> bool {
        matches!(self, Location::Url(_))
    }

    pub fn is_spotify(&self) -> bool {
        matches!(self, Location::Spotify(_))
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Location::File(path) => write!(f, "{}", path.display()),
            Location::Url(url) | Location::Spotify(url) => f.write_str(url),
        }
    }
}

/// Technical facts about an opened track.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TrackInfo {
    /// Sample rate of the source in Hz.
    pub sample_rate: u32,
    /// Channel count of the source before conversion to stereo.
    pub channels: u16,
    /// Average bitrate in kbit/s when known.
    pub bitrate_kbps: Option<u32>,
    /// Total length when known. Streams have none.
    pub duration: Option<Duration>,
    /// Short codec name such as "MP3" or "FLAC".
    pub codec: String,
    /// False for streams and other sources that cannot seek.
    pub seekable: bool,
}

/// Equalizer state. Gains are in dB within `-EQ_MAX_DB..=EQ_MAX_DB`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqSettings {
    /// When false the equalizer and preamp are bypassed; slider values are kept.
    pub enabled: bool,
    /// Load a preset saved for a specific track when that track starts.
    pub auto: bool,
    pub preamp_db: f32,
    pub bands_db: [f32; EQ_BANDS],
}

impl Default for EqSettings {
    fn default() -> Self {
        EqSettings { enabled: false, auto: false, preamp_db: 0.0, bands_db: [0.0; EQ_BANDS] }
    }
}

impl EqSettings {
    /// Returns a copy with every gain forced into range and non-finite values reset to 0.
    pub fn sanitized(mut self) -> Self {
        self.preamp_db = sanitize_db(self.preamp_db);
        for band in &mut self.bands_db {
            *band = sanitize_db(*band);
        }
        self
    }
}

fn sanitize_db(db: f32) -> f32 {
    if db.is_finite() { db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 }
}

/// A named equalizer curve.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preset {
    pub name: String,
    pub preamp_db: f32,
    pub bands_db: [f32; EQ_BANDS],
}

/// Requests from the player controller to the engine thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Drop whatever is playing or buffered and start this track.
    /// `start` is the offset to begin at; `paused` loads without producing sound.
    Load { id: TrackId, location: Location, start: Duration, paused: bool },
    /// The track to continue with, without a gap, when the current one ends.
    /// `None` means playback ends after the current track.
    SetNext(Option<(TrackId, Location)>),
    Pause,
    Resume,
    /// Stop playback and forget the current and the next track.
    Stop,
    /// Seek within the current track.
    Seek(Duration),
    /// End the engine thread.
    Shutdown,
}

/// Notifications from the engine thread to the player controller.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The track became audible. Sent for `Load` and for gapless transitions.
    TrackStarted { id: TrackId, info: TrackInfo },
    /// The last audio of the track has been played.
    TrackEnded { id: TrackId },
    /// Nothing is left to play: the final track ended and no next track was set.
    PlaybackFinished,
    /// The track could not be opened or decoding failed for good.
    TrackFailed { id: TrackId, message: String },
    /// A stream announced a new title.
    StreamTitle { id: TrackId, title: String },
    /// The output device failed. Playback is stopped.
    OutputError(String),
}

/// Lock-free state shared between the UI, the engine thread and the output callback.
#[derive(Debug)]
pub struct Shared {
    volume: AtomicU32,
    balance: AtomicU32,
    /// Frames of the audible track that have been sent to the device, at `device_rate`.
    pub position_frames: AtomicU64,
    /// Sample rate of the output device in Hz. 0 until an output is open.
    pub device_rate: AtomicU32,
    /// Id of the track currently audible. 0 when none.
    pub audible_track: AtomicU64,
    /// Bumped on every seek, stop or load. Blocks tagged with an older epoch are dropped.
    pub epoch: AtomicU32,
    /// The newest epoch the engine thread has acted on. Until it catches up with
    /// `epoch`, `position_frames` still describes the audio from before the command.
    pub acked_epoch: AtomicU32,
    pub paused: AtomicBool,
    /// Count of output underruns since start.
    pub underruns: AtomicU32,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            volume: AtomicU32::new(1.0f32.to_bits()),
            balance: AtomicU32::new(0.0f32.to_bits()),
            position_frames: AtomicU64::new(0),
            device_rate: AtomicU32::new(0),
            audible_track: AtomicU64::new(0),
            epoch: AtomicU32::new(0),
            acked_epoch: AtomicU32::new(0),
            paused: AtomicBool::new(false),
            underruns: AtomicU32::new(0),
        }
    }
}

impl Shared {
    /// Linear volume in `0.0..=1.0`.
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        let v = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        self.volume.store(v.to_bits(), Ordering::Relaxed);
    }

    /// Balance in `-1.0..=1.0`: -1 is full left, 0 center, 1 full right.
    pub fn balance(&self) -> f32 {
        f32::from_bits(self.balance.load(Ordering::Relaxed))
    }

    pub fn set_balance(&self, balance: f32) {
        let b = if balance.is_finite() { balance.clamp(-1.0, 1.0) } else { 0.0 };
        self.balance.store(b.to_bits(), Ordering::Relaxed);
    }

    /// Whether the engine thread has acted on the command that was given this epoch.
    pub fn acked(&self, epoch: u32) -> bool {
        self.acked_epoch.load(Ordering::Acquire).wrapping_sub(epoch) as i32 >= 0
    }

    /// Position within the audible track, or zero when the device rate is unknown.
    pub fn position(&self) -> Duration {
        let rate = self.device_rate.load(Ordering::Relaxed);
        if rate == 0 {
            return Duration::ZERO;
        }
        let frames = self.position_frames.load(Ordering::Relaxed);
        Duration::from_secs_f64(frames as f64 / rate as f64)
    }
}

/// File extensions (lower case, without the dot) the decoder can play.
#[cfg(not(feature = "opus"))]
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "mp2", "mp1", "flac", "ogg", "oga", "wav", "wave", "aif", "aiff", "m4a", "m4b", "mp4",
    "aac",
];

/// File extensions (lower case, without the dot) the decoder can play.
#[cfg(feature = "opus")]
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "mp2", "mp1", "flac", "ogg", "oga", "wav", "wave", "aif", "aiff", "m4a", "m4b", "mp4",
    "aac", "opus",
];

/// File extensions (lower case, without the dot) recognized as playlists.
pub const PLAYLIST_EXTENSIONS: &[&str] = &["m3u", "m3u8", "pls"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_parse_distinguishes_urls_from_paths() {
        assert_eq!(Location::parse("HTTP://example.com/a"), Location::Url("HTTP://example.com/a".into()));
        assert_eq!(Location::parse(" https://x/y "), Location::Url("https://x/y".into()));
        assert_eq!(Location::parse("C:\\music\\a.mp3"), Location::File(PathBuf::from("C:\\music\\a.mp3")));
        assert_eq!(Location::parse("httpfile.mp3"), Location::File(PathBuf::from("httpfile.mp3")));
        assert_eq!(Location::parse(""), Location::File(PathBuf::new()));
    }

    #[test]
    fn only_the_address_of_a_spotify_track_is_one() {
        let uri = "spotify:track:4iV5W9uYEdYUVa79Axb7Rh";
        assert_eq!(Location::parse(uri), Location::Spotify(uri.into()));
        assert_eq!(Location::parse(&format!("  {uri}\t")), Location::Spotify(uri.into()));
        assert_eq!(Location::parse(uri).to_string(), uri);
        assert!(Location::parse(uri).is_spotify() && !Location::parse(uri).is_url());
        for other in [
            "spotify:track:4iV5W9uYEdYUVa79Axb7R",
            "spotify:track:4iV5W9uYEdYUVa79Axb7Rh0",
            "spotify:track:4iV5W9uYEdYUVa79Axb7R/",
            "spotify:track:4iV5W9uYEdYUVa79Axb7R\u{e9}",
            "spotify:album:4iV5W9uYEdYUVa79Axb7Rh",
            "spotify:playlist:4iV5W9uYEdYUVa79Axb7Rh",
            "SPOTIFY:TRACK:4iV5W9uYEdYUVa79Axb7Rh",
            "spotify:track:",
            "x spotify:track:4iV5W9uYEdYUVa79Axb7Rh",
        ] {
            assert_eq!(Location::parse(other), Location::File(PathBuf::from(other)), "{other}");
        }
    }

    #[test]
    fn eq_settings_sanitize_clamps_and_resets() {
        let mut eq = EqSettings { preamp_db: f32::NAN, ..Default::default() };
        eq.bands_db[0] = 99.0;
        eq.bands_db[1] = f32::NEG_INFINITY;
        eq.bands_db[2] = -40.0;
        let eq = eq.sanitized();
        assert_eq!(eq.preamp_db, 0.0);
        assert_eq!(eq.bands_db[0], EQ_MAX_DB);
        assert_eq!(eq.bands_db[1], 0.0);
        assert_eq!(eq.bands_db[2], -EQ_MAX_DB);
    }

    #[test]
    fn shared_volume_and_balance_are_clamped() {
        let shared = Shared::default();
        shared.set_volume(9.0);
        assert_eq!(shared.volume(), 1.0);
        shared.set_volume(f32::NAN);
        assert_eq!(shared.volume(), 0.0);
        shared.set_balance(-7.0);
        assert_eq!(shared.balance(), -1.0);
        shared.set_balance(f32::INFINITY);
        assert_eq!(shared.balance(), 0.0);
    }

    #[test]
    fn shared_position_is_zero_without_a_device() {
        let shared = Shared::default();
        shared.position_frames.store(48_000, Ordering::Relaxed);
        assert_eq!(shared.position(), Duration::ZERO);
        shared.device_rate.store(48_000, Ordering::Relaxed);
        assert_eq!(shared.position(), Duration::from_secs(1));
    }
}
