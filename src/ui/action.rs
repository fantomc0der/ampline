//! Everything the user can ask the player to do. Keys, mouse clicks and dialogs all
//! produce [`Action`]s, and the application carries them out in one place.

use std::path::PathBuf;
use std::time::Duration;

use super::layout::Pane;
use crate::config::{ScopeStyle, VisMode, VisStyle};
use crate::core::{Location, Preset};
use crate::playlist::model::SortKey;

/// The dialogs that can be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogKind {
    /// Pick files or a folder to play, replacing the playlist.
    OpenFiles,
    /// Pick files to append to the playlist.
    AddFiles,
    /// Pick a folder to append to the playlist.
    AddFolder,
    /// Type a stream or file address to append.
    AddUrl,
    /// Filter the playlist by typing and jump to a match.
    JumpToFile,
    /// Type a time to seek to.
    JumpToTime,
    LoadPlaylist,
    SavePlaylist,
    /// Choose, save, delete, import or export equalizer presets.
    Presets,
    /// Tags and technical facts of the playlist entry under the cursor.
    FileInfo,
    /// A pop-up menu.
    Menu(MenuKind),
    /// The key reference.
    Help,
    /// The playlists of the user's Spotify account, with the sign-in before them.
    SpotifyPlaylists,
}

/// The pop-up menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuKind {
    /// Opening files, what is shown, the playback options and the other menus.
    Main,
    /// What the visualizer shows and how.
    Visualizer,
    /// Every playlist command: the five groups below under headings.
    Playlist,
    Add,
    Remove,
    Select,
    Misc,
    List,
}

/// One thing for the application to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    // Transport
    Previous,
    Play,
    Pause,
    Stop,
    Next,
    StopWithFade,
    /// Arm or disarm stopping when the current track ends.
    ToggleStopAfterCurrent,
    /// Seek relative to the current position, in seconds.
    SeekBy(i32),
    /// Seek to a fraction of the track between 0 and 1.
    SeekTo(f32),
    SeekToTime(Duration),
    /// Move the current track by this many playlist rows.
    JumpTracks(isize),
    FirstTrack,
    LastTrack,
    /// Change the volume by this many steps (the step size is a setting).
    VolumeBy(i8),
    /// Set the volume to a fraction between 0 and 1.
    SetVolume(f32),
    /// Change the balance by this many percent.
    BalanceBy(i8),
    /// Set the balance between -1 (left) and 1 (right).
    SetBalance(f32),
    ToggleShuffle,
    ToggleRepeat,
    ToggleManualAdvance,
    /// Switch the time display between elapsed and remaining.
    ToggleTimeMode,

    // View
    ToggleEqualizer,
    TogglePlaylist,
    ToggleCompact,
    FocusNext,
    FocusPrevious,
    Focus(Pane),
    /// Cycle the visualizer: spectrum, oscilloscope, off.
    CycleVisualizer,
    ToggleVisualizerPeaks,
    SetVisMode(VisMode),
    /// How the spectrum analyzer is colored.
    SetVisStyle(VisStyle),
    /// How the oscilloscope trace is drawn.
    SetScopeStyle(ScopeStyle),
    /// Step to the next speed at which the analyzer bars fall, wrapping around.
    NextVisFalloff,
    /// The same for the peak markers.
    NextPeakFalloff,
    NextTheme,
    OpenDialog(DialogKind),
    Quit,

    // Playlist cursor and selection
    /// Move the cursor by rows and select only the row it lands on.
    CursorBy(isize),
    /// Move the cursor by rows and extend the selection from the anchor.
    ExtendBy(isize),
    CursorHome,
    CursorEnd,
    CursorPage(isize),
    /// Select only this row (a plain click).
    SelectRow(usize),
    /// Toggle this row's selection (a Ctrl click).
    ToggleRow(usize),
    /// Select from the anchor to this row (a Shift click).
    SelectRangeTo(usize),
    SelectAll,
    SelectNone,
    InvertSelection,
    /// Scroll the playlist view by rows without moving the cursor.
    ScrollPlaylist(isize),
    ScrollToCurrent,

    // Playlist content
    /// Play the entry under the cursor.
    PlayCursor,
    /// Play this playlist row.
    PlayIndex(usize),
    /// Queue or unqueue the selected entries to play next.
    EnqueueSelected,
    EnqueueIndex(usize),
    RemoveSelected,
    CropSelected,
    ClearPlaylist,
    RemoveMissing,
    RemoveDuplicates,
    /// Move the selected entries up (negative) or down.
    MoveSelected(isize),
    Sort(SortKey),
    ReversePlaylist,
    RandomizePlaylist,
    /// Add files, folders, playlists or stream addresses. With `replace` the playlist
    /// is cleared first and playback starts with the first new entry.
    AddLocations { locations: Vec<Location>, replace: bool },
    LoadPlaylistFile(PathBuf),
    SavePlaylistFile(PathBuf),

    // Spotify
    /// Sign in to Spotify with this client id.
    SpotifySignIn(String),
    /// Give up the sign-in, the listing or the loading in progress.
    SpotifyCancel,
    /// Ask again where the user stands, after a failure.
    SpotifyRetry,
    /// Replace the playlist with the tracks of this Spotify playlist.
    SpotifyImport { id: String, name: String },
    SpotifySignOut,

    // Equalizer
    ToggleEq,
    ToggleEqAuto,
    /// Change a band by dB.
    EqBandBy(usize, f32),
    /// Set a band to a gain in dB.
    EqSetBand(usize, f32),
    EqPreampBy(f32),
    EqSetPreamp(f32),
    /// Set every band, but not the preamp, to a gain in dB.
    EqSetAll(f32),
    /// Set every band and the preamp to 0 dB.
    EqFlat,
    ApplyPreset(Preset),
    /// Save the current curve as a user preset with this name, replacing one of the same name.
    SavePreset(String),
    DeletePreset(String),
    /// Save the current curve as the auto-load preset of the current track.
    SaveAutoPreset,
    ImportPresets(PathBuf),
    /// Write the current curve to a preset file.
    ExportPreset(PathBuf),
}

/// One line of the key reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpRow {
    /// Heading the row is listed under, for example "Playback".
    pub section: &'static str,
    /// The key or keys, for example "Z" or "Ctrl+V, Alt+V".
    pub keys: String,
    pub description: &'static str,
}
