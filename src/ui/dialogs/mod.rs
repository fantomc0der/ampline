//! Modal dialogs.
//!
//! While a dialog is open the application sends it every key press and mouse event and
//! draws it on top of the panes. A dialog never touches the player: it answers with an
//! [`Outcome`] carrying the [`Action`]s to run.

mod browser;
mod chrome;
mod help;
mod info;
mod jump;
mod list;
mod menu;
mod presets;
mod prompt;
mod save;
mod spotify;
mod text;

use std::path::Path;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

use super::action::{Action, DialogKind, HelpRow};
use super::hit::HitMap;
use super::theme::Theme;
use crate::config::Config;
use crate::core::Preset;
use crate::playlist::model::Playlist;
use crate::spotify::Stage;

/// Read-only application state a dialog may need.
pub struct DialogContext<'a> {
    pub playlist: &'a Playlist,
    /// The settings, which the menus show the state of.
    pub config: &'a Config,
    pub user_presets: &'a [Preset],
    /// The cell a menu opens at when the mouse asked for it, or `None` to center it.
    pub anchor: Option<(u16, u16)>,
    /// Folder the file browser starts in.
    pub start_dir: &'a Path,
    /// Rows of the key reference.
    pub help: &'a [HelpRow],
    /// Label and value lines for the file info dialog (already cleaned text).
    pub info: &'a [(String, String)],
    /// Length of the current track, for the jump-to-time prompt. None when unknown.
    pub duration: Option<Duration>,
    /// Where the user stands with Spotify, which the playlists dialog draws.
    pub spotify: &'a Stage,
}

/// What the application should do after an event.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Keep the dialog open.
    Stay,
    /// Close the dialog, changing nothing.
    Close,
    /// Close the dialog, then carry out these actions in order.
    Run(Vec<Action>),
    /// Carry out these actions and keep the dialog open.
    RunAndStay(Vec<Action>),
}

/// The behavior each kind of dialog provides.
trait View {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome;

    fn paste(&mut self, _text: &str, _ctx: &DialogContext) {}

    fn click(&mut self, _index: usize, _double: bool, _ctx: &DialogContext) -> Outcome {
        Outcome::Stay
    }

    fn scroll(&mut self, delta: isize, ctx: &DialogContext);

    /// `screen` is already clipped to the buffer and not empty.
    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext);
}

/// An open dialog.
pub struct Dialog {
    kind: DialogKind,
    view: Box<dyn View>,
}

impl Dialog {
    /// Opens the dialog of this kind in its initial state.
    pub fn open(kind: DialogKind, ctx: &DialogContext) -> Dialog {
        let view: Box<dyn View> = match kind {
            DialogKind::OpenFiles | DialogKind::AddFiles | DialogKind::AddFolder | DialogKind::LoadPlaylist => {
                Box::new(browser::FileDialog::new(kind, ctx.start_dir))
            }
            DialogKind::AddUrl => Box::new(prompt::AddUrl::new()),
            DialogKind::JumpToFile => Box::new(jump::JumpToFile::new(ctx)),
            DialogKind::JumpToTime => Box::new(prompt::JumpToTime::new()),
            DialogKind::SavePlaylist => Box::new(save::SavePlaylist::new(ctx.start_dir)),
            DialogKind::Presets => Box::new(presets::Presets::new()),
            DialogKind::FileInfo => Box::new(info::FileInfo::new()),
            DialogKind::Menu(kind) => Box::new(menu::Menu::new(kind, ctx)),
            DialogKind::Help => Box::new(help::Help::new()),
            DialogKind::SpotifyPlaylists => Box::new(spotify::SpotifyPlaylists::new()),
        };
        Dialog { kind, view }
    }

    /// The kind this dialog was opened as.
    pub fn kind(&self) -> DialogKind {
        self.kind
    }

    /// Handles a key press. Key releases are ignored.
    pub fn handle_key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        if key.kind == KeyEventKind::Release {
            return Outcome::Stay;
        }
        self.view.key(key, ctx)
    }

    /// Handles pasted text: it goes to the focused text field, if any.
    pub fn handle_paste(&mut self, text: &str, ctx: &DialogContext) {
        self.view.paste(text, ctx);
    }

    /// Handles a click on the list row recorded as `Target::DialogRow(index)`.
    pub fn click_row(&mut self, index: usize, double: bool, ctx: &DialogContext) -> Outcome {
        self.view.click(index, double, ctx)
    }

    /// Handles the mouse wheel: scrolls the list by rows.
    pub fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        self.view.scroll(delta, ctx);
    }

    /// Draws the dialog centered on `screen` and records its mouse regions.
    pub fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        let screen = screen.intersection(buf.area);
        if !screen.is_empty() {
            self.view.render(buf, screen, theme, hits, ctx);
        }
    }
}

/// The character a key press types. Ctrl or Alt alone make a shortcut instead; both
/// together are how AltGr arrives.
fn typed_char(key: KeyEvent) -> Option<char> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char(c) if ctrl == alt && !c.is_control() => Some(c),
        _ => None,
    }
}

/// Fixtures shared by the dialog tests.
#[cfg(test)]
mod testing {
    use super::*;
    use crate::core::Location;
    use crate::playlist::model::Entry;
    use crate::ui::hit::Target;
    use crate::ui::theme;

    pub struct State {
        pub playlist: Playlist,
        pub config: Config,
        pub anchor: Option<(u16, u16)>,
        pub user_presets: Vec<Preset>,
        pub start_dir: std::path::PathBuf,
        pub help: Vec<HelpRow>,
        pub info: Vec<(String, String)>,
        pub duration: Option<Duration>,
        pub spotify: Stage,
    }

    impl State {
        pub fn new(start_dir: &Path) -> State {
            State {
                playlist: Playlist::with_seed(1),
                config: Config::default(),
                anchor: None,
                user_presets: Vec::new(),
                start_dir: start_dir.to_path_buf(),
                help: Vec::new(),
                info: Vec::new(),
                duration: None,
                spotify: Stage::Idle,
            }
        }

        pub fn add(&mut self, titles: &[&str]) {
            let entries = titles
                .iter()
                .map(|t| Entry::new(Location::parse(&format!("{t}.mp3")), t.to_string(), None))
                .collect();
            self.playlist.add(entries);
        }

        pub fn ctx(&self) -> DialogContext<'_> {
            DialogContext {
                playlist: &self.playlist,
                config: &self.config,
                anchor: self.anchor,
                user_presets: &self.user_presets,
                start_dir: &self.start_dir,
                help: &self.help,
                info: &self.info,
                duration: self.duration,
                spotify: &self.spotify,
            }
        }
    }

    pub fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    pub fn press(d: &mut Dialog, s: &State, code: KeyCode) -> Outcome {
        d.handle_key(key(code), &s.ctx())
    }

    pub fn chord(d: &mut Dialog, s: &State, code: KeyCode, modifiers: KeyModifiers) -> Outcome {
        d.handle_key(KeyEvent::new(code, modifiers), &s.ctx())
    }

    pub fn type_text(d: &mut Dialog, s: &State, text: &str) {
        for c in text.chars() {
            press(d, s, KeyCode::Char(c));
        }
    }

    /// Draws the dialog and returns the screen lines and the mouse regions.
    pub fn draw(d: &mut Dialog, s: &State, w: u16, h: u16) -> (Vec<String>, HitMap) {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        let full = buf.area;
        let mut hits = HitMap::default();
        d.render(&mut buf, full, &theme::by_name("classic"), &mut hits, &s.ctx());
        let lines = (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect()).collect();
        (lines, hits)
    }

    pub fn screen(d: &mut Dialog, s: &State) -> String {
        draw(d, s, 80, 24).0.join("\n")
    }

    pub fn has_row(hits: &HitMap, index: usize) -> bool {
        hits.area_of(Target::DialogRow(index)).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::ui::action::MenuKind;
    use crate::ui::hit::Target;
    use crate::ui::theme;

    const KINDS: [DialogKind; 15] = [
        DialogKind::OpenFiles,
        DialogKind::AddFiles,
        DialogKind::AddFolder,
        DialogKind::AddUrl,
        DialogKind::JumpToFile,
        DialogKind::JumpToTime,
        DialogKind::LoadPlaylist,
        DialogKind::SavePlaylist,
        DialogKind::Presets,
        DialogKind::FileInfo,
        DialogKind::Menu(MenuKind::Main),
        DialogKind::Menu(MenuKind::Visualizer),
        DialogKind::Menu(MenuKind::Playlist),
        DialogKind::Help,
        DialogKind::SpotifyPlaylists,
    ];

    fn state(dir: &Path) -> State {
        std::fs::create_dir(dir.join("sub")).unwrap();
        for name in ["a.mp3", "list.m3u", "p.eqf"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let mut s = State::new(dir);
        s.add(&["one", "two", "日本語の長い曲名 👩‍👩‍👧"]);
        s.user_presets = vec![Preset { name: "mine".into(), preamp_db: 0.0, bands_db: [0.0; 10] }];
        s.help = vec![HelpRow { section: "Playback", keys: "Z".into(), description: "Previous" }];
        s.info = vec![("Title".into(), "one".into())];
        s.duration = Some(Duration::from_secs(100));
        s.spotify = Stage::Playlists(Vec::new());
        s
    }

    fn render_all_sizes(d: &mut Dialog, s: &State) {
        for (w, h) in [(80, 24), (20, 5), (1, 1), (0, 0), (2, 2), (3, 40), (200, 3)] {
            let (_, hits) = draw(d, s, w, h);
            assert_eq!(hits.is_empty(), w == 0 || h == 0, "{:?} at {w}x{h}", d.kind());
            if w > 0 && h > 0 {
                assert!(hits.area_of(Target::Dialog).is_some());
            }
        }
        // A screen reaching outside the buffer is clipped to it.
        let mut buf = Buffer::empty(Rect::new(5, 5, 10, 4));
        let mut hits = HitMap::default();
        d.render(&mut buf, Rect::new(0, 0, 100, 100), &theme::by_name("mono"), &mut hits, &s.ctx());
    }

    #[test]
    fn every_kind_opens_renders_and_closes_on_escape() {
        let dir = tempfile::tempdir().unwrap();
        let s = state(dir.path());
        for kind in KINDS {
            let mut d = Dialog::open(kind, &s.ctx());
            assert_eq!(d.kind(), kind);
            render_all_sizes(&mut d, &s);
            assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Close, "{kind:?}");
        }
    }

    #[test]
    fn every_kind_survives_a_sweep_of_keys() {
        let dir = tempfile::tempdir().unwrap();
        let s = state(dir.path());
        let empty = State::new(&dir.path().join("sub"));
        let mut codes: Vec<KeyCode> = "abcdefghijklmnopqrstuvwxyzAY0159 :/.?*".chars().map(KeyCode::Char).collect();
        codes.extend([
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::PageDown,
            KeyCode::PageUp,
            KeyCode::End,
            KeyCode::Home,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Delete,
            KeyCode::Backspace,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Enter,
            KeyCode::Down,
            KeyCode::Enter,
            KeyCode::F(1),
            KeyCode::F(12),
            KeyCode::Esc,
            KeyCode::Enter,
        ]);
        for kind in KINDS {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::SHIFT] {
                let mut d = Dialog::open(kind, &s.ctx());
                for (i, &code) in codes.iter().enumerate() {
                    let state = if i % 7 == 0 { &empty } else { &s };
                    chord(&mut d, state, code, modifiers);
                    draw(&mut d, state, 20, 5);
                    d.scroll(if i % 2 == 0 { 3 } else { -2 }, &state.ctx());
                    d.click_row(i, i % 3 == 0, &state.ctx());
                    if i % 11 == 0 {
                        d.handle_paste("x\n\u{1b}[31m日", &state.ctx());
                    }
                }
                d.scroll(isize::MAX, &s.ctx());
                d.scroll(isize::MIN, &s.ctx());
                d.click_row(usize::MAX, true, &s.ctx());
                render_all_sizes(&mut d, &s);
            }
        }
    }

    #[test]
    fn key_releases_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let s = state(dir.path());
        for kind in KINDS {
            let mut d = Dialog::open(kind, &s.ctx());
            let before = screen(&mut d, &s);
            for code in [KeyCode::Esc, KeyCode::Enter, KeyCode::Down, KeyCode::Char('a'), KeyCode::Tab] {
                let release = KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Release);
                assert_eq!(d.handle_key(release, &s.ctx()), Outcome::Stay, "{kind:?} {code:?}");
            }
            assert_eq!(screen(&mut d, &s), before, "{kind:?}");
        }
    }
}
