//! The key map: which key does what in which pane, and the key reference generated from it.
//!
//! The classic player's shortcuts are kept wherever a terminal can deliver them. Those it
//! cannot deliver reliably have these alternatives:
//!
//! | Classic | Why it is unreliable | Alternative |
//! |---|---|---|
//! | Ctrl+J | arrives as Enter | G |
//! | Ctrl+V | often taken as paste | Alt+V |
//! | Ctrl+I | is Tab | * |
//! | Ctrl+Shift+Delete | modifiers get lost | Ctrl+N, or the playlist menu |
//! | Alt+F (main menu) | some terminals keep Alt for their own menus | F9, or M |
//! | Ctrl+Shift+R | same as Ctrl+R | Alt+R |
//! | Ctrl+Shift+1, 2, 3 | not reported | Alt+1, Alt+2, Alt+3 |
//! | Tab (preamp down) | Tab changes panes | ~ |
//! | Numeric keypad | arrives as plain digits | digits in the main and playlist panes |
//! | Ctrl+0 (keypad) | not reported | Ctrl+L, or U |
//!
//! Shortcuts with no meaning in a terminal are listed in [`UNBOUND_CLASSIC`].

use std::sync::OnceLock;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::action::{Action, DialogKind, HelpRow, MenuKind};
use super::layout::Pane;
use crate::playlist::model::SortKey;

/// Where a binding applies. Pane bindings win over `Global` when that pane has focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Context {
    Global,
    Main,
    Equalizer,
    Playlist,
}

/// One key bound to one action.
#[derive(Clone, Debug)]
pub struct Binding {
    /// Where the binding applies.
    pub context: Context,
    /// The key. Letters are stored in lower case, with SHIFT in `modifiers`.
    pub code: KeyCode,
    /// Modifiers that must be held. Printable characters other than letters carry no SHIFT.
    pub modifiers: KeyModifiers,
    /// What the key does.
    pub action: Action,
    /// Heading in the key reference, for example "Playback".
    pub section: &'static str,
    /// Line in the key reference.
    pub description: &'static str,
}

/// Classic shortcuts that are deliberately unbound, as (shortcut, reason).
pub const UNBOUND_CLASSIC: &[(&str, &str)] = &[
    ("Ctrl+A (always on top)", "A terminal program does not control its window; in the playlist it selects all"),
    ("Ctrl+D (double size)", "The terminal sets the text size; in the playlist it clears the selection"),
    ("Ctrl+E (EasyMove)", "The terminal window is moved by the window system"),
    ("Ctrl+E (edit entry path)", "Playlist entries cannot be edited in place"),
    ("Alt+W (show or hide main window)", "The main pane is always shown; Ctrl+W makes it compact"),
    ("Alt+M (minimize)", "A terminal program does not control its window"),
    ("Alt+V (video)", "There is no video window; Alt+V stands in for Ctrl+V"),
    ("Alt+L (media library)", "There is no media library"),
    ("Alt+T (minibrowser)", "There is no minibrowser"),
    ("Ctrl+H (recently played)", "There is no play history"),
    ("Ctrl+P (preferences)", "Settings live in the configuration file"),
    ("Ctrl+K, Ctrl+Shift+K (visualization plugin)", "There are no plugins; Alt+K opens the visualizer options"),
    ("Ctrl+Alt+N (new instance)", "Start the program again in another terminal"),
    ("Ctrl+Alt+G (HTML playlist)", "HTML playlists are not generated"),
    ("Ctrl+Alt+keys and media keys (global hotkeys)", "A terminal only receives keys while it has focus"),
];

const PLAYBACK: &str = "Playback";
const VOLUME: &str = "Volume and balance";
const FILES: &str = "Files";
const PLAYLIST: &str = "Playlist";
const EQUALIZER: &str = "Equalizer";
const VIEW: &str = "View";

/// The order of the sections in the key reference.
const SECTIONS: [&str; 6] = [PLAYBACK, VOLUME, FILES, PLAYLIST, EQUALIZER, VIEW];

const NONE: KeyModifiers = KeyModifiers::NONE;
const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;
const ALT: KeyModifiers = KeyModifiers::ALT;

struct Table(Vec<Binding>);

impl Table {
    fn bind(
        &mut self,
        context: Context,
        section: &'static str,
        keys: &[(KeyCode, KeyModifiers)],
        action: Action,
        description: &'static str,
    ) {
        for &(code, modifiers) in keys {
            self.0.push(Binding { context, code, modifiers, action: action.clone(), section, description });
        }
    }
}

fn ch(c: char) -> (KeyCode, KeyModifiers) {
    (KeyCode::Char(c), NONE)
}

fn key(code: KeyCode) -> (KeyCode, KeyModifiers) {
    (code, NONE)
}

fn shift(c: char) -> (KeyCode, KeyModifiers) {
    (KeyCode::Char(c), SHIFT)
}

fn ctrl(c: char) -> (KeyCode, KeyModifiers) {
    (KeyCode::Char(c), CTRL)
}

fn alt(c: char) -> (KeyCode, KeyModifiers) {
    (KeyCode::Char(c), ALT)
}

fn global(t: &mut Table) {
    use Action::*;
    use Context::Global;
    use DialogKind as D;
    use KeyCode::{F, Insert, Left, Right, Tab};

    let mut bind = |section, keys: &[(KeyCode, KeyModifiers)], action, description| {
        t.bind(Global, section, keys, action, description);
    };

    bind(PLAYBACK, &[ch('z')], Previous, "Previous track");
    bind(PLAYBACK, &[ch('x')], Play, "Play");
    bind(PLAYBACK, &[ch('c')], Pause, "Pause");
    bind(PLAYBACK, &[ch('v')], Stop, "Stop");
    bind(PLAYBACK, &[ch('b')], Next, "Next track");
    bind(PLAYBACK, &[shift('v')], StopWithFade, "Stop with fadeout");
    bind(PLAYBACK, &[ctrl('v'), alt('v')], ToggleStopAfterCurrent, "Stop after the current track");
    bind(PLAYBACK, &[key(Left)], SeekBy(-5), "Back 5 seconds");
    bind(PLAYBACK, &[key(Right)], SeekBy(5), "Forward 5 seconds");
    bind(PLAYBACK, &[(Left, CTRL)], SeekBy(-60), "Back 1 minute");
    bind(PLAYBACK, &[(Right, CTRL)], SeekBy(60), "Forward 1 minute");
    bind(PLAYBACK, &[ch('s')], ToggleShuffle, "Toggle shuffle");
    bind(PLAYBACK, &[ch('r')], ToggleRepeat, "Toggle repeat");
    bind(PLAYBACK, &[shift('r')], ToggleManualAdvance, "Toggle manual playlist advance");
    bind(PLAYBACK, &[ctrl('t'), ch('t')], ToggleTimeMode, "Elapsed or remaining time");
    bind(PLAYBACK, &[ctrl('z')], FirstTrack, "Start of the playlist");
    bind(PLAYBACK, &[ctrl('b')], LastTrack, "End of the playlist");

    bind(VOLUME, &[ch('='), ch('+')], VolumeBy(1), "Volume up");
    bind(VOLUME, &[ch('-'), ch('_')], VolumeBy(-1), "Volume down");
    bind(VOLUME, &[ch('[')], BalanceBy(-5), "Balance left");
    bind(VOLUME, &[ch(']')], BalanceBy(5), "Balance right");

    bind(FILES, &[ch('l')], OpenDialog(D::OpenFiles), "Open files");
    bind(FILES, &[shift('l'), key(Insert)], OpenDialog(D::AddFolder), "Add a folder");
    bind(FILES, &[ctrl('l'), ctrl('o'), ch('u')], OpenDialog(D::AddUrl), "Add an address");
    bind(FILES, &[ch('j'), key(F(3))], OpenDialog(D::JumpToFile), "Jump to file");
    bind(FILES, &[ctrl('j'), ch('g')], OpenDialog(D::JumpToTime), "Jump to time");
    bind(FILES, &[alt('3'), key(F(10))], OpenDialog(D::FileInfo), "File info");

    bind(VIEW, &[key(Tab)], FocusNext, "Next pane");
    bind(VIEW, &[(Tab, SHIFT)], FocusPrevious, "Previous pane");
    bind(VIEW, &[alt('g'), key(F(2))], ToggleEqualizer, "Show or hide the equalizer");
    bind(VIEW, &[alt('e'), key(F(4))], TogglePlaylist, "Show or hide the playlist");
    bind(VIEW, &[ctrl('w'), key(F(8))], ToggleCompact, "Compact mode");
    bind(VIEW, &[key(F(5))], CycleVisualizer, "Spectrum, oscilloscope or off");
    bind(VIEW, &[key(F(7))], ToggleVisualizerPeaks, "Toggle visualizer peaks");
    bind(VIEW, &[alt('s'), key(F(6))], NextTheme, "Next theme");
    bind(VIEW, &[key(F(1)), ch('?')], OpenDialog(D::Help), "Key reference");
    bind(VIEW, &[alt('k')], OpenDialog(D::Menu(MenuKind::Visualizer)), "Visualizer options");
    bind(VIEW, &[alt('f'), key(F(9)), ch('m')], OpenDialog(D::Menu(MenuKind::Main)), "Main menu");
    bind(VIEW, &[ctrl('q'), ctrl('c')], Quit, "Quit");
}

/// The numeric keypad layout on plain digits, bound in the main and playlist panes.
fn keypad(t: &mut Table, context: Context) {
    use Action::*;
    use DialogKind as D;

    let playlist = context == Context::Playlist;
    let mut bind = |section, c, action, main: &'static str, list: &'static str| {
        t.bind(context, section, &[ch(c)], action, if playlist { list } else { main });
    };

    bind(PLAYBACK, '1', JumpTracks(-10), "10 tracks back (main pane)", "10 tracks back (playlist)");
    bind(PLAYBACK, '3', JumpTracks(10), "10 tracks forward (main pane)", "10 tracks forward (playlist)");
    bind(VOLUME, '2', VolumeBy(-1), "Volume down (main pane)", "Volume down (playlist)");
    bind(VOLUME, '8', VolumeBy(1), "Volume up (main pane)", "Volume up (playlist)");
    bind(PLAYBACK, '4', Previous, "Previous track (main pane)", "Previous track (playlist)");
    bind(PLAYBACK, '5', Play, "Play (main pane)", "Play (playlist)");
    bind(PLAYBACK, '6', Next, "Next track (main pane)", "Next track (playlist)");
    bind(PLAYBACK, '7', SeekBy(-5), "Back 5 seconds (main pane)", "Back 5 seconds (playlist)");
    bind(PLAYBACK, '9', SeekBy(5), "Forward 5 seconds (main pane)", "Forward 5 seconds (playlist)");
    bind(FILES, '0', OpenDialog(D::OpenFiles), "Open files (main pane)", "Open files (playlist)");
    bind(FILES, '.', OpenDialog(D::JumpToFile), "Jump to file (main pane)", "Jump to file (playlist)");
}

fn main_pane(t: &mut Table) {
    use Action::*;
    use Context::Main;
    use KeyCode::{Down, End, Home, Up};

    t.bind(Main, VOLUME, &[key(Up)], VolumeBy(1), "Volume up (main pane)");
    t.bind(Main, VOLUME, &[key(Down)], VolumeBy(-1), "Volume down (main pane)");
    t.bind(Main, PLAYBACK, &[ch(' ')], Pause, "Pause (main pane)");
    t.bind(Main, PLAYBACK, &[key(Home)], FirstTrack, "Start of the playlist (main pane)");
    t.bind(Main, PLAYBACK, &[key(End)], LastTrack, "End of the playlist (main pane)");
    t.bind(Main, VIEW, &[ch('q')], Quit, "Quit (main pane)");
    t.bind(Main, FILES, &[ch('i')], OpenDialog(DialogKind::FileInfo), "File info (main pane)");
    keypad(t, Main);
}

fn playlist_pane(t: &mut Table) {
    use Action::*;
    use DialogKind as D;
    use KeyCode::{Delete, Down, End, Enter, Home, PageDown, PageUp, Up};

    let mut bind = |section, keys: &[(KeyCode, KeyModifiers)], action, description| {
        t.bind(Context::Playlist, section, keys, action, description);
    };

    bind(PLAYLIST, &[key(Up)], CursorBy(-1), "Cursor up (playlist)");
    bind(PLAYLIST, &[key(Down)], CursorBy(1), "Cursor down (playlist)");
    bind(PLAYLIST, &[(Up, SHIFT)], ExtendBy(-1), "Extend the selection up (playlist)");
    bind(PLAYLIST, &[(Down, SHIFT)], ExtendBy(1), "Extend the selection down (playlist)");
    bind(PLAYLIST, &[key(Home)], CursorHome, "First entry (playlist)");
    bind(PLAYLIST, &[key(End)], CursorEnd, "Last entry (playlist)");
    bind(PLAYLIST, &[key(PageUp)], CursorPage(-1), "Page up (playlist)");
    bind(PLAYLIST, &[key(PageDown)], CursorPage(1), "Page down (playlist)");
    bind(PLAYLIST, &[key(Enter)], PlayCursor, "Play the entry under the cursor (playlist)");
    bind(PLAYLIST, &[key(Delete)], RemoveSelected, "Remove the selection (playlist)");
    bind(PLAYLIST, &[(Delete, CTRL), ch('k')], CropSelected, "Keep only the selection (playlist)");
    bind(PLAYLIST, &[(Delete, ALT)], RemoveMissing, "Remove missing files (playlist)");
    bind(PLAYLIST, &[(Up, ALT)], MoveSelected(-1), "Move the selection up (playlist)");
    bind(PLAYLIST, &[(Down, ALT)], MoveSelected(1), "Move the selection down (playlist)");
    bind(PLAYLIST, &[ctrl('a')], SelectAll, "Select all (playlist)");
    bind(PLAYLIST, &[ctrl('d')], SelectNone, "Select none (playlist)");
    bind(PLAYLIST, &[ctrl('i'), ch('*')], InvertSelection, "Invert the selection (playlist)");
    bind(FILES, &[ch('l')], OpenDialog(D::AddFiles), "Add files (playlist)");
    bind(PLAYLIST, &[ctrl('n')], ClearPlaylist, "Clear the playlist (playlist)");
    bind(PLAYLIST, &[ctrl('o')], OpenDialog(D::LoadPlaylist), "Load a playlist (playlist)");
    bind(PLAYLIST, &[ctrl('s')], OpenDialog(D::SavePlaylist), "Save the playlist (playlist)");
    bind(PLAYLIST, &[ctrl('r')], ReversePlaylist, "Reverse the order (playlist)");
    bind(PLAYLIST, &[alt('r')], RandomizePlaylist, "Randomize the order (playlist)");
    bind(PLAYLIST, &[alt('1')], Sort(SortKey::Title), "Sort by title (playlist)");
    bind(PLAYLIST, &[alt('2')], Sort(SortKey::FileName), "Sort by file name (playlist)");
    bind(PLAYLIST, &[alt('3')], Sort(SortKey::Path), "Sort by path (playlist)");
    bind(PLAYLIST, &[ch('q')], EnqueueSelected, "Queue or unqueue the selection (playlist)");
    bind(PLAYLIST, &[ch(' ')], ScrollToCurrent, "Scroll to the current track (playlist)");
    bind(FILES, &[ch('i')], OpenDialog(D::FileInfo), "File info (playlist)");
    let menu = OpenDialog(D::Menu(MenuKind::Playlist));
    bind(PLAYLIST, &[key(KeyCode::F(9)), ch('m')], menu, "Playlist menu (playlist)");
    keypad(t, Context::Playlist);
}

fn equalizer_pane(t: &mut Table) {
    use Action::*;
    use DialogKind as D;

    const BANDS: [(char, char, &str, &str); 10] = [
        ('1', 'q', "Raise band 1 (equalizer)", "Lower band 1 (equalizer)"),
        ('2', 'w', "Raise band 2 (equalizer)", "Lower band 2 (equalizer)"),
        ('3', 'e', "Raise band 3 (equalizer)", "Lower band 3 (equalizer)"),
        ('4', 'r', "Raise band 4 (equalizer)", "Lower band 4 (equalizer)"),
        ('5', 't', "Raise band 5 (equalizer)", "Lower band 5 (equalizer)"),
        ('6', 'y', "Raise band 6 (equalizer)", "Lower band 6 (equalizer)"),
        ('7', 'u', "Raise band 7 (equalizer)", "Lower band 7 (equalizer)"),
        ('8', 'i', "Raise band 8 (equalizer)", "Lower band 8 (equalizer)"),
        ('9', 'o', "Raise band 9 (equalizer)", "Lower band 9 (equalizer)"),
        ('0', 'p', "Raise band 10 (equalizer)", "Lower band 10 (equalizer)"),
    ];

    let mut bind = |keys: &[(KeyCode, KeyModifiers)], action, description| {
        t.bind(Context::Equalizer, EQUALIZER, keys, action, description);
    };

    for (band, &(up, _, description, _)) in BANDS.iter().enumerate() {
        bind(&[ch(up)], EqBandBy(band, 1.0), description);
    }
    for (band, &(_, down, _, description)) in BANDS.iter().enumerate() {
        bind(&[ch(down)], EqBandBy(band, -1.0), description);
    }
    bind(&[ch('`')], EqPreampBy(1.0), "Raise the preamp (equalizer)");
    bind(&[ch('~')], EqPreampBy(-1.0), "Lower the preamp (equalizer)");
    bind(&[ch('n')], ToggleEq, "Equalizer on or off (equalizer)");
    bind(&[ch('a')], ToggleEqAuto, "Auto-load presets on or off (equalizer)");
    bind(&[ch('s')], OpenDialog(D::Presets), "Presets (equalizer)");
    bind(&[ch('f')], EqFlat, "Flatten the curve (equalizer)");
    bind(&[ch(' ')], Pause, "Pause (equalizer)");
}

/// Every binding.
pub fn bindings() -> &'static [Binding] {
    static BINDINGS: OnceLock<Vec<Binding>> = OnceLock::new();
    BINDINGS.get_or_init(|| {
        let mut table = Table(Vec::new());
        global(&mut table);
        main_pane(&mut table);
        playlist_pane(&mut table);
        equalizer_pane(&mut table);
        table.0
    })
}

/// Brings the ways terminals report one key to the form the table stores.
fn normalize(code: KeyCode, mut modifiers: KeyModifiers) -> (KeyCode, KeyModifiers) {
    match code {
        KeyCode::BackTab => (KeyCode::Tab, modifiers | SHIFT),
        KeyCode::Char(c) if c.is_alphabetic() => {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) if c.is_uppercase() => (KeyCode::Char(l), modifiers | SHIFT),
                _ => (code, modifiers),
            }
        }
        KeyCode::Char(_) => {
            modifiers.remove(SHIFT);
            (code, modifiers)
        }
        _ => (code, modifiers),
    }
}

/// The action for a key press while `focus` has the keyboard and no dialog is open.
/// Returns None for key releases, for unmapped keys, and for anything else that should do nothing.
pub fn lookup(focus: Pane, key: KeyEvent) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let (code, modifiers) = normalize(key.code, key.modifiers);
    let pane = match focus {
        Pane::Main => Context::Main,
        Pane::Equalizer => Context::Equalizer,
        Pane::Playlist => Context::Playlist,
    };
    [pane, Context::Global].into_iter().find_map(|context| {
        bindings()
            .iter()
            .find(|b| b.context == context && b.code == code && b.modifiers == modifiers)
            .map(|b| b.action.clone())
    })
}

/// Human-readable name of a key, for example "Shift+V", "Ctrl+Left", "F1", "Space", "`".
pub fn key_label(code: KeyCode, modifiers: KeyModifiers) -> String {
    let (code, modifiers) = normalize(code, modifiers);
    let mut label = String::new();
    for (modifier, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] {
        if modifiers.contains(modifier) {
            label.push_str(name);
        }
    }
    match code {
        KeyCode::Char(' ') => label.push_str("Space"),
        KeyCode::Char(c) => label.extend(c.to_uppercase()),
        KeyCode::F(n) => label.push_str(&format!("F{n}")),
        other => label.push_str(&format!("{other:?}")),
    }
    label
}

/// The key reference, generated from [`bindings()`]: one row per (context, action), listing all of
/// its keys joined with ", ", grouped by section.
pub fn help_rows() -> Vec<HelpRow> {
    let mut rows: Vec<(Context, &Action, HelpRow)> = Vec::new();
    for b in bindings() {
        let label = key_label(b.code, b.modifiers);
        match rows.iter_mut().find(|(context, action, _)| *context == b.context && **action == b.action) {
            Some((_, _, row)) => {
                row.keys.push_str(", ");
                row.keys.push_str(&label);
            }
            None => {
                let row = HelpRow { section: b.section, keys: label, description: b.description };
                rows.push((b.context, &b.action, row));
            }
        }
    }
    let mut rows: Vec<HelpRow> = rows.into_iter().map(|(_, _, row)| row).collect();
    // The equalizer's arrow keys depend on pane state, so the application handles them itself.
    for (keys, description) in
        [("Left, Right", "Select a slider"), ("Up, Down", "Raise or lower the selected slider")]
    {
        rows.push(HelpRow { section: EQUALIZER, keys: keys.to_string(), description });
    }
    rows.sort_by_key(|row| SECTIONS.iter().position(|s| *s == row.section));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    use DialogKind as D;
    use KeyCode::{
        BackTab, Char, Delete, Down, End, Enter, Esc, Home, Insert, Left, Null, PageDown, PageUp, Right, Tab, Up, F,
    };

    const ALL: &[Pane] = &[Pane::Main, Pane::Equalizer, Pane::Playlist];
    const MAIN: &[Pane] = &[Pane::Main];
    const EQ: &[Pane] = &[Pane::Equalizer];
    const LIST: &[Pane] = &[Pane::Playlist];
    const NOT_EQ: &[Pane] = &[Pane::Main, Pane::Playlist];
    const NOT_LIST: &[Pane] = &[Pane::Main, Pane::Equalizer];

    type Case = (&'static [Pane], KeyCode, KeyModifiers, Action);

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn expected() -> Vec<Case> {
        let c = |panes: &'static [Pane], (code, modifiers): (KeyCode, KeyModifiers), action| {
            (panes, code, modifiers, action)
        };
        let mut cases = vec![
            c(ALL, ch('z'), Previous),
            c(ALL, ch('x'), Play),
            c(ALL, ch('c'), Pause),
            c(ALL, ch('v'), Stop),
            c(ALL, ch('b'), Next),
            c(ALL, shift('v'), StopWithFade),
            c(ALL, ctrl('v'), ToggleStopAfterCurrent),
            c(ALL, alt('v'), ToggleStopAfterCurrent),
            c(ALL, key(Left), SeekBy(-5)),
            c(ALL, key(Right), SeekBy(5)),
            c(ALL, (Left, CTRL), SeekBy(-60)),
            c(ALL, (Right, CTRL), SeekBy(60)),
            c(NOT_EQ, ch('s'), ToggleShuffle),
            c(NOT_EQ, ch('r'), ToggleRepeat),
            c(ALL, shift('r'), ToggleManualAdvance),
            c(ALL, ctrl('t'), ToggleTimeMode),
            c(NOT_EQ, ch('t'), ToggleTimeMode),
            c(ALL, ctrl('z'), FirstTrack),
            c(ALL, ctrl('b'), LastTrack),
            c(ALL, ch('='), VolumeBy(1)),
            c(ALL, ch('+'), VolumeBy(1)),
            c(ALL, ch('-'), VolumeBy(-1)),
            c(ALL, ch('_'), VolumeBy(-1)),
            c(ALL, ch('['), BalanceBy(-5)),
            c(ALL, ch(']'), BalanceBy(5)),
            c(NOT_LIST, ch('l'), OpenDialog(D::OpenFiles)),
            c(ALL, shift('l'), OpenDialog(D::AddFolder)),
            c(ALL, key(Insert), OpenDialog(D::AddFolder)),
            c(ALL, ctrl('l'), OpenDialog(D::AddUrl)),
            c(NOT_LIST, ctrl('o'), OpenDialog(D::AddUrl)),
            c(NOT_EQ, ch('u'), OpenDialog(D::AddUrl)),
            c(ALL, ch('j'), OpenDialog(D::JumpToFile)),
            c(ALL, key(F(3)), OpenDialog(D::JumpToFile)),
            c(ALL, ctrl('j'), OpenDialog(D::JumpToTime)),
            c(ALL, ch('g'), OpenDialog(D::JumpToTime)),
            c(NOT_LIST, alt('3'), OpenDialog(D::FileInfo)),
            c(ALL, key(F(10)), OpenDialog(D::FileInfo)),
            c(ALL, key(Tab), FocusNext),
            c(ALL, (Tab, SHIFT), FocusPrevious),
            c(ALL, (BackTab, SHIFT), FocusPrevious),
            c(ALL, key(BackTab), FocusPrevious),
            c(ALL, alt('g'), ToggleEqualizer),
            c(ALL, key(F(2)), ToggleEqualizer),
            c(ALL, alt('e'), TogglePlaylist),
            c(ALL, key(F(4)), TogglePlaylist),
            c(ALL, ctrl('w'), ToggleCompact),
            c(ALL, key(F(8)), ToggleCompact),
            c(ALL, key(F(5)), CycleVisualizer),
            c(ALL, key(F(7)), ToggleVisualizerPeaks),
            c(ALL, alt('s'), NextTheme),
            c(ALL, key(F(6)), NextTheme),
            c(ALL, key(F(1)), OpenDialog(D::Help)),
            c(ALL, ch('?'), OpenDialog(D::Help)),
            c(ALL, alt('k'), OpenDialog(D::Menu(MenuKind::Visualizer))),
            c(ALL, alt('f'), OpenDialog(D::Menu(MenuKind::Main))),
            c(NOT_LIST, key(F(9)), OpenDialog(D::Menu(MenuKind::Main))),
            c(NOT_LIST, ch('m'), OpenDialog(D::Menu(MenuKind::Main))),
            c(LIST, key(F(9)), OpenDialog(D::Menu(MenuKind::Playlist))),
            c(LIST, ch('m'), OpenDialog(D::Menu(MenuKind::Playlist))),
            c(ALL, ctrl('q'), Quit),
            c(ALL, ctrl('c'), Quit),
            // Main pane
            c(MAIN, key(Up), VolumeBy(1)),
            c(MAIN, key(Down), VolumeBy(-1)),
            c(MAIN, ch(' '), Pause),
            c(MAIN, key(Home), FirstTrack),
            c(MAIN, key(End), LastTrack),
            c(MAIN, ch('q'), Quit),
            c(MAIN, ch('i'), OpenDialog(D::FileInfo)),
            // Playlist pane
            c(LIST, key(Up), CursorBy(-1)),
            c(LIST, key(Down), CursorBy(1)),
            c(LIST, (Up, SHIFT), ExtendBy(-1)),
            c(LIST, (Down, SHIFT), ExtendBy(1)),
            c(LIST, key(Home), CursorHome),
            c(LIST, key(End), CursorEnd),
            c(LIST, key(PageUp), CursorPage(-1)),
            c(LIST, key(PageDown), CursorPage(1)),
            c(LIST, key(Enter), PlayCursor),
            c(LIST, key(Delete), RemoveSelected),
            c(LIST, (Delete, CTRL), CropSelected),
            c(LIST, ch('k'), CropSelected),
            c(LIST, (Delete, ALT), RemoveMissing),
            c(LIST, (Up, ALT), MoveSelected(-1)),
            c(LIST, (Down, ALT), MoveSelected(1)),
            c(LIST, ctrl('a'), SelectAll),
            c(LIST, ctrl('d'), SelectNone),
            c(LIST, ctrl('i'), InvertSelection),
            c(LIST, ch('*'), InvertSelection),
            c(LIST, ch('l'), OpenDialog(D::AddFiles)),
            c(LIST, ctrl('n'), ClearPlaylist),
            c(LIST, ctrl('o'), OpenDialog(D::LoadPlaylist)),
            c(LIST, ctrl('s'), OpenDialog(D::SavePlaylist)),
            c(LIST, ctrl('r'), ReversePlaylist),
            c(LIST, alt('r'), RandomizePlaylist),
            c(LIST, alt('1'), Sort(SortKey::Title)),
            c(LIST, alt('2'), Sort(SortKey::FileName)),
            c(LIST, alt('3'), Sort(SortKey::Path)),
            c(LIST, ch('q'), EnqueueSelected),
            c(LIST, ch(' '), ScrollToCurrent),
            c(LIST, ch('i'), OpenDialog(D::FileInfo)),
            // Equalizer pane
            c(EQ, ch('`'), EqPreampBy(1.0)),
            c(EQ, ch('~'), EqPreampBy(-1.0)),
            c(EQ, ch('n'), ToggleEq),
            c(EQ, ch('a'), ToggleEqAuto),
            c(EQ, ch('s'), OpenDialog(D::Presets)),
            c(EQ, ch('f'), EqFlat),
            c(EQ, ch(' '), Pause),
        ];
        for (band, (up, down)) in "1234567890".chars().zip("qwertyuiop".chars()).enumerate() {
            cases.push(c(EQ, ch(up), EqBandBy(band, 1.0)));
            cases.push(c(EQ, ch(down), EqBandBy(band, -1.0)));
        }
        let keypad = [
            ('1', JumpTracks(-10)),
            ('2', VolumeBy(-1)),
            ('3', JumpTracks(10)),
            ('4', Previous),
            ('5', Play),
            ('6', Next),
            ('7', SeekBy(-5)),
            ('8', VolumeBy(1)),
            ('9', SeekBy(5)),
            ('0', OpenDialog(D::OpenFiles)),
            ('.', OpenDialog(D::JumpToFile)),
        ];
        for (digit, action) in keypad {
            cases.push(c(NOT_EQ, ch(digit), action));
        }
        cases
    }

    #[test]
    fn every_shortcut_maps_to_its_action_in_its_panes() {
        for (panes, code, modifiers, action) in expected() {
            for &pane in panes {
                for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
                    let event = KeyEvent::new_with_kind(code, modifiers, kind);
                    assert_eq!(lookup(pane, event), Some(action.clone()), "{pane:?} {code:?} {modifiers:?}");
                }
            }
        }
    }

    #[test]
    fn the_table_holds_nothing_the_cases_do_not_cover() {
        let cases = expected();
        for b in bindings() {
            let covered = cases.iter().any(|(panes, code, modifiers, action)| {
                let in_context = match b.context {
                    Context::Global => true,
                    Context::Main => panes.contains(&Pane::Main),
                    Context::Equalizer => panes.contains(&Pane::Equalizer),
                    Context::Playlist => panes.contains(&Pane::Playlist),
                };
                in_context && normalize(*code, *modifiers) == (b.code, b.modifiers) && *action == b.action
            });
            assert!(covered, "{b:?}");
        }
    }

    #[test]
    fn every_alternative_for_an_undeliverable_shortcut_is_bound() {
        let alternatives: &[(Context, (KeyCode, KeyModifiers), Action)] = &[
            (Context::Global, ch('g'), OpenDialog(D::JumpToTime)),
            (Context::Global, alt('v'), ToggleStopAfterCurrent),
            (Context::Playlist, ch('*'), InvertSelection),
            (Context::Playlist, ctrl('n'), ClearPlaylist),
            (Context::Playlist, ch('m'), OpenDialog(D::Menu(MenuKind::Playlist))),
            (Context::Global, ch('m'), OpenDialog(D::Menu(MenuKind::Main))),
            (Context::Global, key(F(9)), OpenDialog(D::Menu(MenuKind::Main))),
            (Context::Playlist, alt('r'), RandomizePlaylist),
            (Context::Playlist, alt('1'), Sort(SortKey::Title)),
            (Context::Playlist, alt('2'), Sort(SortKey::FileName)),
            (Context::Playlist, alt('3'), Sort(SortKey::Path)),
            (Context::Equalizer, ch('~'), EqPreampBy(-1.0)),
            (Context::Global, ctrl('l'), OpenDialog(D::AddUrl)),
            (Context::Global, ch('u'), OpenDialog(D::AddUrl)),
            (Context::Main, ch('5'), Play),
            (Context::Playlist, ch('5'), Play),
        ];
        for (context, (code, modifiers), action) in alternatives {
            assert!(
                bindings().iter().any(|b| b.context == *context
                    && b.code == *code
                    && b.modifiers == *modifiers
                    && b.action == *action),
                "{context:?} {code:?} {modifiers:?}"
            );
        }
    }

    #[test]
    fn upper_case_and_shift_are_the_same_key() {
        for &pane in ALL {
            for (c, modifiers) in [('V', SHIFT), ('V', NONE), ('v', SHIFT)] {
                assert_eq!(lookup(pane, press(Char(c), modifiers)), Some(StopWithFade));
            }
            for modifiers in [NONE, SHIFT] {
                assert_eq!(lookup(pane, press(Char('?'), modifiers)), Some(OpenDialog(D::Help)));
            }
        }
        assert_eq!(lookup(Pane::Playlist, press(Char('*'), SHIFT)), Some(InvertSelection));
    }

    #[test]
    fn releases_do_nothing() {
        for b in bindings() {
            for &pane in ALL {
                let event = KeyEvent::new_with_kind(b.code, b.modifiers, KeyEventKind::Release);
                assert_eq!(lookup(pane, event), None, "{b:?}");
            }
        }
    }

    #[test]
    fn unmapped_keys_do_nothing() {
        let unmapped = [
            key(F(12)),
            ch('é'),
            ch('É'),
            ch('\u{0}'),
            (Char('x'), CTRL | ALT),
            key(Null),
            key(Esc),
            (Char('R'), CTRL),
            (Delete, CTRL | SHIFT),
            (Char('z'), KeyModifiers::SUPER),
        ];
        for (code, modifiers) in unmapped {
            for &pane in ALL {
                assert_eq!(lookup(pane, press(code, modifiers)), None, "{pane:?} {code:?} {modifiers:?}");
            }
        }
    }

    #[test]
    fn no_key_is_bound_twice_in_a_context() {
        let table = bindings();
        for (i, a) in table.iter().enumerate() {
            assert_eq!(normalize(a.code, a.modifiers), (a.code, a.modifiers), "{a:?}");
            for b in &table[i + 1..] {
                assert!(
                    (a.context, a.code, a.modifiers) != (b.context, b.code, b.modifiers),
                    "{a:?} and {b:?}"
                );
            }
        }
    }

    #[test]
    fn help_and_bindings_cover_each_other() {
        let rows = help_rows();
        let has_key = |row: &HelpRow, label: &str| row.keys.split(", ").any(|k| k == label);
        for b in bindings() {
            let label = key_label(b.code, b.modifiers);
            assert!(
                rows.iter()
                    .any(|r| r.section == b.section && r.description == b.description && has_key(r, &label)),
                "{b:?}"
            );
        }
        let listed: usize = rows.iter().map(|r| r.keys.split(", ").count()).sum();
        // The four equalizer arrows are the only keys listed without a binding.
        assert_eq!(listed, bindings().len() + 4);

        let mut groups: Vec<(Context, &Action)> = Vec::new();
        for b in bindings() {
            if !groups.contains(&(b.context, &b.action)) {
                groups.push((b.context, &b.action));
            }
        }
        assert_eq!(rows.len(), groups.len() + 2);
    }

    #[test]
    fn help_is_grouped_by_section_and_joins_keys() {
        let rows = help_rows();
        let mut sections: Vec<&str> = rows.iter().map(|r| r.section).collect();
        sections.dedup();
        assert_eq!(sections, SECTIONS);
        assert!(rows.iter().any(|r| r.keys == "Ctrl+V, Alt+V"));
        assert!(rows.iter().any(|r| r.keys == "Up, 8" && r.description == "Volume up (main pane)"));
    }

    #[test]
    fn keys_have_readable_names() {
        for (code, modifiers, label) in [
            (Char('z'), NONE, "Z"),
            (Char('v'), SHIFT, "Shift+V"),
            (Char('V'), NONE, "Shift+V"),
            (Left, CTRL, "Ctrl+Left"),
            (F(1), NONE, "F1"),
            (Char(' '), NONE, "Space"),
            (Char('`'), NONE, "`"),
            (BackTab, NONE, "Shift+Tab"),
            (PageUp, NONE, "PageUp"),
            (Delete, ALT, "Alt+Delete"),
            (Char('x'), CTRL | ALT, "Ctrl+Alt+X"),
        ] {
            assert_eq!(key_label(code, modifiers), label);
        }
    }
}
