//! Jump to file: filter the playlist by typing, then play or queue a match.

use std::hash::{DefaultHasher, Hash, Hasher};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use super::chrome;
use super::list::List;
use super::text::TextField;
use super::{DialogContext, Outcome, View};
use crate::ui::action::Action;
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;

pub(super) struct JumpToFile {
    query: TextField,
    list: List,
    /// Rows matching the query, with the query and playlist state they were computed for.
    matches: Vec<usize>,
    computed_for: Option<(String, u64)>,
}

impl JumpToFile {
    pub fn new(ctx: &DialogContext) -> JumpToFile {
        let mut list = List::new();
        list.select(ctx.playlist.current().unwrap_or(0));
        JumpToFile { query: TextField::new(), list, matches: Vec::new(), computed_for: None }
    }

    /// Recomputes the matches when the query or the playlist has changed.
    fn refresh(&mut self, ctx: &DialogContext) {
        let mut hasher = DefaultHasher::new();
        for entry in ctx.playlist.entries() {
            (entry.id, entry.tags_loaded).hash(&mut hasher);
        }
        let stamp = hasher.finish();
        let fresh = self.computed_for.as_ref().is_some_and(|(q, s)| q == self.query.text() && *s == stamp);
        if !fresh {
            self.matches = ctx.playlist.filter(self.query.text());
            self.computed_for = Some((self.query.text().to_string(), stamp));
        }
    }

    fn highlighted(&self) -> Option<usize> {
        self.list.selected(self.matches.len()).map(|i| self.matches[i])
    }

    /// Runs an edit of the query; a changed query moves the highlight to the first match.
    fn edit(&mut self, edit: impl FnOnce(&mut TextField)) {
        let before = self.query.text().to_string();
        edit(&mut self.query);
        if self.query.text() != before {
            self.list.select(0);
        }
    }
}

impl View for JumpToFile {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        self.refresh(ctx);
        let enqueue = match key.code {
            KeyCode::Char('q' | 'Q') => key.modifiers == KeyModifiers::ALT,
            KeyCode::Char('e' | 'E') => key.modifiers == KeyModifiers::CONTROL,
            _ => false,
        };
        if enqueue {
            return self
                .highlighted()
                .map_or(Outcome::Stay, |i| Outcome::RunAndStay(vec![Action::EnqueueIndex(i)]));
        }
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Enter => {
                return self.highlighted().map_or(Outcome::Stay, |i| Outcome::Run(vec![Action::PlayIndex(i)]));
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                self.list.key(key.code, self.matches.len());
            }
            _ => self.edit(|query| {
                query.key(key);
            }),
        }
        Outcome::Stay
    }

    fn paste(&mut self, text: &str, _ctx: &DialogContext) {
        self.edit(|query| query.paste(text));
    }

    fn click(&mut self, index: usize, double: bool, ctx: &DialogContext) -> Outcome {
        self.refresh(ctx);
        let Some(&row) = self.matches.get(index) else { return Outcome::Stay };
        self.list.select(index);
        if double { Outcome::Run(vec![Action::PlayIndex(row)]) } else { Outcome::Stay }
    }

    fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        self.refresh(ctx);
        self.list.move_by(delta, self.matches.len());
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        self.refresh(ctx);
        let hint = "Enter play  Alt+Q queue  Esc close";
        let body = chrome::open(buf, screen, theme, hits, chrome::LARGE, "Jump to file", hint);
        self.query.render(buf, chrome::line(body, 0), theme, true);
        let rows = chrome::below(body, 1);
        if self.matches.is_empty() {
            chrome::text(buf, chrome::line(rows, 0), "No matches.", theme.dim());
        }
        let matches = &self.matches;
        self.list.render(buf, rows, theme, hits, matches.len(), |i| {
            let row = matches[i];
            let title = ctx.playlist.get(row).map_or("", |e| e.title.as_str());
            (format!("{}. {title}", row + 1), theme.base())
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::ui::action::DialogKind;
    use crate::ui::dialogs::Dialog;
    use crate::ui::dialogs::testing::*;

    fn state() -> State {
        let mut s = State::new(Path::new("."));
        s.add(&["Alpha", "Beta", "Gamma", "Alphabet"]);
        s.playlist.set_current(Some(2));
        s
    }

    fn open(s: &State) -> Dialog {
        Dialog::open(DialogKind::JumpToFile, &s.ctx())
    }

    #[test]
    fn opens_on_the_current_entry_with_everything_listed() {
        let s = state();
        let mut d = open(&s);
        let text = screen(&mut d, &s);
        for row in ["1. Alpha", "2. Beta", "3. Gamma", "4. Alphabet"] {
            assert!(text.contains(row), "{text}");
        }
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Run(vec![Action::PlayIndex(2)]));
    }

    #[test]
    fn typing_filters_live_and_enter_plays_the_highlighted_match() {
        let s = state();
        let mut d = open(&s);
        type_text(&mut d, &s, "alp");
        let text = screen(&mut d, &s);
        assert!(text.contains("1. Alpha") && text.contains("4. Alphabet"), "{text}");
        assert!(!text.contains("Beta") && !text.contains("Gamma"));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Run(vec![Action::PlayIndex(0)]));
        press(&mut d, &s, KeyCode::Down);
        press(&mut d, &s, KeyCode::Down);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Run(vec![Action::PlayIndex(3)]));
        assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Close);
    }

    #[test]
    fn enqueue_keys_and_clicks() {
        let s = state();
        let mut d = open(&s);
        d.handle_paste("bet\n", &s.ctx());
        let queued = Outcome::RunAndStay(vec![Action::EnqueueIndex(1)]);
        assert_eq!(chord(&mut d, &s, KeyCode::Char('q'), KeyModifiers::ALT), queued);
        assert_eq!(chord(&mut d, &s, KeyCode::Char('e'), KeyModifiers::CONTROL), queued);
        assert_eq!(d.click_row(1, false, &s.ctx()), Outcome::Stay);
        assert_eq!(d.click_row(1, true, &s.ctx()), Outcome::Run(vec![Action::PlayIndex(3)]));
        assert_eq!(d.click_row(2, true, &s.ctx()), Outcome::Stay);
    }

    #[test]
    fn no_matches_means_enter_does_nothing() {
        let s = state();
        let mut d = open(&s);
        type_text(&mut d, &s, "zzz");
        assert!(screen(&mut d, &s).contains("No matches."));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert_eq!(chord(&mut d, &s, KeyCode::Char('q'), KeyModifiers::ALT), Outcome::Stay);
    }

    #[test]
    fn survives_a_shrinking_playlist() {
        let mut s = state();
        let mut d = open(&s);
        press(&mut d, &s, KeyCode::PageDown);
        screen(&mut d, &s);
        s.playlist.remove_where(|e| e.title != "Beta");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Run(vec![Action::PlayIndex(0)]));
        assert!(screen(&mut d, &s).contains("1. Beta"));
        s.playlist.clear();
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert_eq!(d.click_row(0, true, &s.ctx()), Outcome::Stay);
        draw(&mut d, &s, 20, 5);
    }

    #[test]
    fn new_titles_are_matched_once_tags_arrive() {
        let mut s = state();
        let mut d = open(&s);
        type_text(&mut d, &s, "omega");
        screen(&mut d, &s);
        let id = s.playlist.entries()[1].id;
        s.playlist.update(id, Some("Omega".into()), None);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Run(vec![Action::PlayIndex(1)]));
    }
}
