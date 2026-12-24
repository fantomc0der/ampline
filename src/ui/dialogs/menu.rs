//! The playlist commands as a menu.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::chrome;
use super::list::List;
use super::{DialogContext, Outcome, View, typed_char};
use crate::playlist::model::SortKey;
use crate::ui::action::{Action, DialogKind};
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;

enum Row {
    Heading(&'static str),
    Command(char, &'static str, Action),
}

fn rows() -> Vec<Row> {
    use Row::{Command, Heading};
    let open = Action::OpenDialog;
    vec![
        Heading("Add"),
        Command('f', "Files", open(DialogKind::AddFiles)),
        Command('d', "Folder", open(DialogKind::AddFolder)),
        Command('u', "Address", open(DialogKind::AddUrl)),
        Heading("Remove"),
        Command('r', "Selected", Action::RemoveSelected),
        Command('c', "Crop to selected", Action::CropSelected),
        Command('m', "Missing files", Action::RemoveMissing),
        Command('p', "Duplicates", Action::RemoveDuplicates),
        Command('x', "Clear", Action::ClearPlaylist),
        Heading("Select"),
        Command('a', "All", Action::SelectAll),
        Command('n', "None", Action::SelectNone),
        Command('i', "Invert", Action::InvertSelection),
        Heading("Sort"),
        Command('t', "By title", Action::Sort(SortKey::Title)),
        Command('e', "By file name", Action::Sort(SortKey::FileName)),
        Command('h', "By path", Action::Sort(SortKey::Path)),
        Command('v', "Reverse", Action::ReversePlaylist),
        Command('z', "Randomize", Action::RandomizePlaylist),
        Heading("List"),
        Command('l', "Load", open(DialogKind::LoadPlaylist)),
        Command('s', "Save", open(DialogKind::SavePlaylist)),
    ]
}

pub(super) struct PlaylistMenu {
    rows: Vec<Row>,
    list: List,
}

impl PlaylistMenu {
    pub fn new() -> PlaylistMenu {
        let mut list = List::new();
        list.select(1);
        PlaylistMenu { rows: rows(), list }
    }

    fn selected(&self) -> usize {
        self.list.selected(self.rows.len()).unwrap_or(0)
    }

    /// Moves by commands, passing over headings and stopping at either end.
    fn step(&mut self, delta: isize) {
        let mut at = self.selected();
        for _ in 0..delta.unsigned_abs().min(self.rows.len()) {
            let next = if delta < 0 {
                (0..at).rev().find(|&i| matches!(self.rows[i], Row::Command(..)))
            } else {
                (at + 1..self.rows.len()).find(|&i| matches!(self.rows[i], Row::Command(..)))
            };
            let Some(next) = next else { break };
            at = next;
        }
        self.list.select(at);
    }

    fn run(&self, index: usize) -> Outcome {
        match self.rows.get(index) {
            Some(Row::Command(_, _, action)) => Outcome::Run(vec![action.clone()]),
            _ => Outcome::Stay,
        }
    }
}

impl View for PlaylistMenu {
    fn key(&mut self, key: KeyEvent, _ctx: &DialogContext) -> Outcome {
        let page = self.list.page() as isize;
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Enter => return self.run(self.selected()),
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::PageUp => self.step(-page),
            KeyCode::PageDown => self.step(page),
            KeyCode::Home => self.step(isize::MIN),
            KeyCode::End => self.step(isize::MAX),
            _ => {
                if let Some(typed) = typed_char(key).map(|c| c.to_ascii_lowercase()) {
                    let found =
                        self.rows.iter().position(|r| matches!(r, Row::Command(c, ..) if *c == typed));
                    if let Some(index) = found {
                        return self.run(index);
                    }
                }
            }
        }
        Outcome::Stay
    }

    fn click(&mut self, index: usize, _double: bool, _ctx: &DialogContext) -> Outcome {
        self.run(index)
    }

    fn scroll(&mut self, delta: isize, _ctx: &DialogContext) {
        self.step(delta);
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, _ctx: &DialogContext) {
        let hint = "Enter or letter run  Esc close";
        let body = chrome::open(buf, screen, theme, hits, chrome::MEDIUM, "Playlist", hint);
        self.list.reveal_above();
        let rows = &self.rows;
        // Headings are drawn by the list too, so their mouse regions run nothing.
        self.list.render(buf, body, theme, hits, rows.len(), |i| match &rows[i] {
            Row::Heading(name) => (name.to_string(), theme.accent()),
            Row::Command(letter, label, _) => (format!("  {letter}  {label}"), theme.base()),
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

    fn open(s: &State) -> Dialog {
        Dialog::open(DialogKind::PlaylistMenu, &s.ctx())
    }

    #[test]
    fn every_command_runs_by_mnemonic_enter_and_click() {
        let s = State::new(Path::new("."));
        let mut letters = HashSet::new();
        let mut walker = open(&s);
        for (index, row) in rows().into_iter().enumerate() {
            let Row::Command(letter, label, action) = row else {
                assert_eq!(open(&s).click_row(index, false, &s.ctx()), Outcome::Stay);
                continue;
            };
            assert!(letters.insert(letter), "{letter} is used twice");
            let run = Outcome::Run(vec![action]);
            assert_eq!(press(&mut open(&s), &s, KeyCode::Char(letter)), run);
            assert_eq!(press(&mut open(&s), &s, KeyCode::Char(letter.to_ascii_uppercase())), run);
            assert_eq!(open(&s).click_row(index, false, &s.ctx()), run);
            // Walking down visits every command and never a heading.
            assert_eq!(press(&mut walker, &s, KeyCode::Enter), run, "{label}");
            press(&mut walker, &s, KeyCode::Down);
        }
        assert_eq!(letters.len(), 18);
    }

    #[test]
    fn highlight_stays_on_commands_and_in_view() {
        let s = State::new(Path::new("."));
        let mut d = open(&s);
        press(&mut d, &s, KeyCode::End);
        let (lines, hits) = draw(&mut d, &s, 20, 5);
        assert!(lines.join("\n").contains("s  Save"));
        assert!(has_row(&hits, 22));
        press(&mut d, &s, KeyCode::Home);
        press(&mut d, &s, KeyCode::Up);
        assert!(draw(&mut d, &s, 20, 5).0.join("\n").contains("Add"));
        assert_eq!(
            press(&mut d, &s, KeyCode::Enter),
            Outcome::Run(vec![Action::OpenDialog(DialogKind::AddFiles)])
        );
    }
}
