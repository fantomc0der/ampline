//! Pop-up menus: the main menu, the visualizer options and the playlist commands, whole
//! or one group at a time.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::chrome;
use super::list::List;
use super::{DialogContext, Outcome, View, typed_char};
use crate::config::{FalloffSpeed, ScopeStyle, VisMode, VisStyle};
use crate::playlist::model::SortKey;
use crate::ui::action::{Action, DialogKind, MenuKind};
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;
use crate::ui::widgets;

/// What is drawn in front of a command that shows a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// A setting that is on or off.
    Check(bool),
    /// One of several choices.
    Radio(bool),
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Heading(&'static str),
    Command { letter: char, label: String, action: Action, mark: Option<Mark> },
}

fn command(letter: char, label: &str, action: Action) -> Row {
    Row::Command { letter, label: label.to_string(), action, mark: None }
}

fn check(letter: char, label: &str, action: Action, on: bool) -> Row {
    Row::Command { letter, label: label.to_string(), action, mark: Some(Mark::Check(on)) }
}

fn radio(letter: char, label: &str, action: Action, chosen: bool) -> Row {
    Row::Command { letter, label: label.to_string(), action, mark: Some(Mark::Radio(chosen)) }
}

fn speed_name(speed: FalloffSpeed) -> &'static str {
    match speed {
        FalloffSpeed::Slower => "slower",
        FalloffSpeed::Slow => "slow",
        FalloffSpeed::Moderate => "moderate",
        FalloffSpeed::Fast => "fast",
        FalloffSpeed::Faster => "faster",
    }
}

fn add_rows() -> Vec<Row> {
    let open = Action::OpenDialog;
    vec![
        command('f', "Files", open(DialogKind::AddFiles)),
        command('d', "Folder", open(DialogKind::AddFolder)),
        command('u', "Address", open(DialogKind::AddUrl)),
        command('y', "Spotify playlist", open(DialogKind::SpotifyPlaylists)),
    ]
}

fn remove_rows() -> Vec<Row> {
    vec![
        command('r', "Selected", Action::RemoveSelected),
        command('c', "Crop to selected", Action::CropSelected),
        command('m', "Missing files", Action::RemoveMissing),
        command('p', "Duplicates", Action::RemoveDuplicates),
        command('x', "Clear", Action::ClearPlaylist),
    ]
}

fn select_rows() -> Vec<Row> {
    vec![
        command('a', "All", Action::SelectAll),
        command('n', "None", Action::SelectNone),
        command('i', "Invert", Action::InvertSelection),
    ]
}

fn misc_rows() -> Vec<Row> {
    vec![
        command('t', "Sort by title", Action::Sort(SortKey::Title)),
        command('e', "Sort by file name", Action::Sort(SortKey::FileName)),
        command('h', "Sort by path", Action::Sort(SortKey::Path)),
        command('v', "Reverse", Action::ReversePlaylist),
        command('z', "Randomize", Action::RandomizePlaylist),
        command('o', "File info", Action::OpenDialog(DialogKind::FileInfo)),
    ]
}

fn list_rows() -> Vec<Row> {
    vec![
        command('l', "Load", Action::OpenDialog(DialogKind::LoadPlaylist)),
        command('s', "Save", Action::OpenDialog(DialogKind::SavePlaylist)),
    ]
}

fn main_rows(ctx: &DialogContext) -> Vec<Row> {
    let open = Action::OpenDialog;
    let config = ctx.config;
    let playlist = ctx.playlist;
    vec![
        Row::Heading("Play"),
        command('o', "Open files", open(DialogKind::OpenFiles)),
        command('u', "Add an address", open(DialogKind::AddUrl)),
        command('j', "Jump to file", open(DialogKind::JumpToFile)),
        command('t', "Jump to time", open(DialogKind::JumpToTime)),
        command('i', "File info", open(DialogKind::FileInfo)),
        Row::Heading("Show"),
        check('e', "Equalizer", Action::ToggleEqualizer, config.show_equalizer),
        check('p', "Playlist editor", Action::TogglePlaylist, config.show_playlist),
        check('c', "Compact mode", Action::ToggleCompact, config.compact),
        Row::Heading("Options"),
        check('s', "Shuffle", Action::ToggleShuffle, playlist.shuffle()),
        check('r', "Repeat", Action::ToggleRepeat, playlist.repeat()),
        check('m', "Manual playlist advance", Action::ToggleManualAdvance, playlist.manual_advance()),
        check('a', "Stop after the current track", Action::ToggleStopAfterCurrent, playlist.stop_after_current()),
        check('d', "Show the time remaining", Action::ToggleTimeMode, config.time_remaining),
        Row::Heading("More"),
        command('v', "Visualizer options", open(DialogKind::Menu(MenuKind::Visualizer))),
        command('l', "Playlist commands", open(DialogKind::Menu(MenuKind::Playlist))),
        command('h', "Next theme", Action::NextTheme),
        command('k', "Key reference", open(DialogKind::Help)),
        command('q', "Quit", Action::Quit),
    ]
}

fn visualizer_rows(ctx: &DialogContext) -> Vec<Row> {
    let config = ctx.config;
    let mode = |letter, label, mode| radio(letter, label, Action::SetVisMode(mode), config.vis_mode == mode);
    let bars = |letter, label, style| radio(letter, label, Action::SetVisStyle(style), config.vis_style == style);
    let trace = |letter, label, style| radio(letter, label, Action::SetScopeStyle(style), config.scope_style == style);
    vec![
        Row::Heading("Mode"),
        mode('s', "Spectrum analyzer", VisMode::Spectrum),
        mode('o', "Oscilloscope", VisMode::Scope),
        mode('x', "Off", VisMode::Off),
        Row::Heading("Analyzer"),
        bars('n', "Normal", VisStyle::Normal),
        bars('f', "Fire", VisStyle::Fire),
        bars('l', "Line", VisStyle::Line),
        check('p', "Peaks", Action::ToggleVisualizerPeaks, config.vis_peaks),
        Row::Heading("Oscilloscope"),
        trace('d', "Dots", ScopeStyle::Dots),
        trace('i', "Lines", ScopeStyle::Lines),
        trace('b', "Solid", ScopeStyle::Solid),
        Row::Heading("Falloff"),
        command('a', &format!("Analyzer: {}", speed_name(config.vis_falloff)), Action::NextVisFalloff),
        command('k', &format!("Peaks: {}", speed_name(config.peak_falloff)), Action::NextPeakFalloff),
    ]
}

fn rows(kind: MenuKind, ctx: &DialogContext) -> Vec<Row> {
    match kind {
        MenuKind::Main => main_rows(ctx),
        MenuKind::Visualizer => visualizer_rows(ctx),
        MenuKind::Add => add_rows(),
        MenuKind::Remove => remove_rows(),
        MenuKind::Select => select_rows(),
        MenuKind::Misc => misc_rows(),
        MenuKind::List => list_rows(),
        MenuKind::Playlist => {
            let groups = [
                ("Add", add_rows()),
                ("Remove", remove_rows()),
                ("Select", select_rows()),
                ("Misc", misc_rows()),
                ("List", list_rows()),
            ];
            groups.into_iter().flat_map(|(name, rows)| std::iter::once(Row::Heading(name)).chain(rows)).collect()
        }
    }
}

fn title(kind: MenuKind) -> &'static str {
    match kind {
        MenuKind::Main => "Menu",
        MenuKind::Visualizer => "Visualizer",
        MenuKind::Playlist => "Playlist",
        MenuKind::Add => "Add",
        MenuKind::Remove => "Remove",
        MenuKind::Select => "Select",
        MenuKind::Misc => "Misc",
        MenuKind::List => "List",
    }
}

fn row_text(row: &Row, marks: bool) -> String {
    match row {
        Row::Heading(name) => format!(" {name}"),
        Row::Command { letter, label, mark, .. } => {
            let mark = match mark {
                Some(Mark::Check(true)) => "■ ",
                Some(Mark::Check(false)) => "□ ",
                Some(Mark::Radio(true)) => "● ",
                Some(Mark::Radio(false)) => "○ ",
                None if marks => "  ",
                None => "",
            };
            format!("  {mark}{letter}  {label} ")
        }
    }
}

pub(super) struct Menu {
    kind: MenuKind,
    list: List,
    /// The cell the menu was opened from, or `None` to center it.
    anchor: Option<(u16, u16)>,
}

impl Menu {
    pub fn new(kind: MenuKind, ctx: &DialogContext) -> Menu {
        let mut list = List::new();
        let first = rows(kind, ctx).iter().position(|r| matches!(r, Row::Command { .. })).unwrap_or(0);
        list.select(first);
        Menu { kind, list, anchor: ctx.anchor }
    }

    fn selected(&self, rows: &[Row]) -> usize {
        self.list.selected(rows.len()).unwrap_or(0)
    }

    /// Moves by commands, passing over headings and stopping at either end.
    fn step(&mut self, delta: isize, rows: &[Row]) {
        let mut at = self.selected(rows);
        for _ in 0..delta.unsigned_abs().min(rows.len()) {
            let next = if delta < 0 {
                (0..at).rev().find(|&i| matches!(rows[i], Row::Command { .. }))
            } else {
                (at + 1..rows.len()).find(|&i| matches!(rows[i], Row::Command { .. }))
            };
            let Some(next) = next else { break };
            at = next;
        }
        self.list.select(at);
    }

    /// Runs a command. A command that shows a setting keeps the menu open, so the
    /// change can be seen and others made.
    fn run(&mut self, index: usize, rows: &[Row]) -> Outcome {
        match rows.get(index) {
            Some(Row::Command { action, mark, .. }) => {
                self.list.select(index);
                let stay = mark.is_some() || matches!(action, Action::NextVisFalloff | Action::NextPeakFalloff);
                if stay { Outcome::RunAndStay(vec![action.clone()]) } else { Outcome::Run(vec![action.clone()]) }
            }
            _ => Outcome::Stay,
        }
    }
}

impl View for Menu {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        let rows = rows(self.kind, ctx);
        let page = self.list.page() as isize;
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Enter => return self.run(self.selected(&rows), &rows),
            KeyCode::Up => self.step(-1, &rows),
            KeyCode::Down => self.step(1, &rows),
            KeyCode::PageUp => self.step(-page, &rows),
            KeyCode::PageDown => self.step(page, &rows),
            KeyCode::Home => self.step(isize::MIN, &rows),
            KeyCode::End => self.step(isize::MAX, &rows),
            _ => {
                if let Some(typed) = typed_char(key).map(|c| c.to_ascii_lowercase()) {
                    let found = rows.iter().position(|r| matches!(r, Row::Command { letter, .. } if *letter == typed));
                    if let Some(index) = found {
                        return self.run(index, &rows);
                    }
                }
            }
        }
        Outcome::Stay
    }

    fn click(&mut self, index: usize, _double: bool, ctx: &DialogContext) -> Outcome {
        let rows = rows(self.kind, ctx);
        self.run(index, &rows)
    }

    fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        let rows = rows(self.kind, ctx);
        self.step(delta, &rows);
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        let rows = rows(self.kind, ctx);
        let marks = rows.iter().any(|r| matches!(r, Row::Command { mark: Some(_), .. }));
        let texts: Vec<String> = rows.iter().map(|r| row_text(r, marks)).collect();
        let title = title(self.kind);
        let width = texts.iter().map(|t| widgets::width(t)).max().unwrap_or(0).max(title.len() + 8);
        let body = chrome::popup(buf, screen, theme, hits, title, (width as u16, rows.len() as u16), self.anchor);
        self.list.reveal_above();
        // Headings are drawn by the list too, so their mouse regions run nothing.
        self.list.render(buf, body, theme, hits, rows.len(), |i| match &rows[i] {
            Row::Heading(_) => (texts[i].clone(), theme.dim()),
            Row::Command { .. } => (texts[i].clone(), theme.base()),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::Path;

    use super::*;
    use crate::ui::dialogs::Dialog;
    use crate::ui::dialogs::testing::*;
    use crate::ui::hit::Target;

    const KINDS: [MenuKind; 8] = [
        MenuKind::Main,
        MenuKind::Visualizer,
        MenuKind::Playlist,
        MenuKind::Add,
        MenuKind::Remove,
        MenuKind::Select,
        MenuKind::Misc,
        MenuKind::List,
    ];

    fn open(s: &State, kind: MenuKind) -> Dialog {
        Dialog::open(DialogKind::Menu(kind), &s.ctx())
    }

    fn outcome(row: &Row) -> Outcome {
        let Row::Command { action, mark, .. } = row else { return Outcome::Stay };
        let stay = mark.is_some() || matches!(action, Action::NextVisFalloff | Action::NextPeakFalloff);
        if stay { Outcome::RunAndStay(vec![action.clone()]) } else { Outcome::Run(vec![action.clone()]) }
    }

    #[test]
    fn every_command_runs_by_letter_enter_and_click() {
        let s = State::new(Path::new("."));
        for kind in KINDS {
            let mut letters = HashSet::new();
            let mut walker = open(&s, kind);
            for (index, row) in rows(kind, &s.ctx()).into_iter().enumerate() {
                let Row::Command { letter, ref label, .. } = row else {
                    assert_eq!(open(&s, kind).click_row(index, false, &s.ctx()), Outcome::Stay);
                    continue;
                };
                assert!(letters.insert(letter), "{letter} is used twice in {kind:?}");
                let run = outcome(&row);
                assert_eq!(press(&mut open(&s, kind), &s, KeyCode::Char(letter)), run);
                assert_eq!(press(&mut open(&s, kind), &s, KeyCode::Char(letter.to_ascii_uppercase())), run);
                assert_eq!(open(&s, kind).click_row(index, false, &s.ctx()), run);
                // Walking down visits every command and never a heading.
                assert_eq!(press(&mut walker, &s, KeyCode::Enter), run, "{label}");
                press(&mut walker, &s, KeyCode::Down);
            }
            assert!(!letters.is_empty());
        }
    }

    #[test]
    fn the_playlist_menu_holds_every_group() {
        let s = State::new(Path::new("."));
        let whole = rows(MenuKind::Playlist, &s.ctx());
        let groups = [MenuKind::Add, MenuKind::Remove, MenuKind::Select, MenuKind::Misc, MenuKind::List];
        let parts: Vec<Row> = groups.into_iter().flat_map(|kind| rows(kind, &s.ctx())).collect();
        let commands: Vec<Row> = whole.into_iter().filter(|r| matches!(r, Row::Command { .. })).collect();
        assert_eq!(commands, parts);
        assert_eq!(commands.len(), 20);
    }

    #[test]
    fn settings_show_their_state_and_keep_the_menu_open() {
        let mut s = State::new(Path::new("."));
        let mut d = open(&s, MenuKind::Main);
        let text = screen(&mut d, &s);
        assert!(text.contains("□ s  Shuffle"), "{text}");
        assert!(text.contains("■ e  Equalizer"), "{text}");
        assert!(text.contains("  o  Open files"), "{text}");
        assert_eq!(press(&mut d, &s, KeyCode::Char('s')), Outcome::RunAndStay(vec![Action::ToggleShuffle]));
        s.playlist.set_shuffle(true);
        assert!(screen(&mut d, &s).contains("■ s  Shuffle"));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::RunAndStay(vec![Action::ToggleShuffle]), "the highlight follows");

        s.config.vis_mode = VisMode::Scope;
        s.config.vis_falloff = FalloffSpeed::Faster;
        let mut d = open(&s, MenuKind::Visualizer);
        let text = screen(&mut d, &s);
        assert!(text.contains("● o  Oscilloscope") && text.contains("○ s  Spectrum analyzer"), "{text}");
        assert!(text.contains("a  Analyzer: faster"), "{text}");
        assert_eq!(press(&mut d, &s, KeyCode::Char('a')), Outcome::RunAndStay(vec![Action::NextVisFalloff]));
        assert_eq!(press(&mut d, &s, KeyCode::Char('f')), Outcome::RunAndStay(vec![Action::SetVisStyle(VisStyle::Fire)]));
    }

    #[test]
    fn highlight_stays_on_commands_and_in_view() {
        let s = State::new(Path::new("."));
        let mut d = open(&s, MenuKind::Playlist);
        press(&mut d, &s, KeyCode::End);
        let (lines, hits) = draw(&mut d, &s, 30, 5);
        assert!(lines.join("\n").contains("s  Save"));
        assert!(has_row(&hits, 24));
        press(&mut d, &s, KeyCode::Home);
        press(&mut d, &s, KeyCode::Up);
        assert!(draw(&mut d, &s, 30, 5).0.join("\n").contains("Add"));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Run(vec![Action::OpenDialog(DialogKind::AddFiles)]));
    }

    #[test]
    fn a_menu_is_as_large_as_its_rows_and_opens_at_its_anchor() {
        let mut s = State::new(Path::new("."));
        let mut d = open(&s, MenuKind::Select);
        let (lines, hits) = draw(&mut d, &s, 40, 12);
        let area = hits.area_of(Target::Dialog).unwrap();
        assert_eq!((area.width, area.height), (16, 5));
        assert_eq!((area.x, area.y), (12, 3), "centered without an anchor");
        assert_eq!(lines[3], format!("{:12}╒═══ SELECT ═══╕{:12}", "", ""));
        assert_eq!(lines[4], format!("{:12}│  a  All      │{:12}", "", ""));

        // Below the anchor when there is room, above it otherwise, and always on screen.
        let mut place = |anchor: (u16, u16)| {
            s.anchor = Some(anchor);
            let mut d = open(&s, MenuKind::Select);
            let area = draw(&mut d, &s, 40, 12).1.area_of(Target::Dialog).unwrap();
            (area.x, area.y)
        };
        assert_eq!(place((2, 0)), (2, 1));
        assert_eq!(place((2, 10)), (2, 5));
        assert_eq!(place((38, 3)), (24, 4));
        assert_eq!(place((200, 200)), (24, 6));
    }
}
