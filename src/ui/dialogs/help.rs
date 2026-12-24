//! The key reference, grouped by section and filtered by typing.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::chrome;
use super::info::Scroll;
use super::text::TextField;
use super::{DialogContext, Outcome, View};
use crate::ui::action::HelpRow;
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;
use crate::ui::widgets;

enum Line<'a> {
    Heading(&'a str),
    Row(&'a HelpRow),
}

/// The rows containing every word of the query, under their section headings, with
/// sections in the order they first appear.
fn lines<'a>(help: &'a [HelpRow], query: &str) -> Vec<Line<'a>> {
    let query = query.to_lowercase();
    let matching: Vec<&HelpRow> = help
        .iter()
        .filter(|row| {
            let text = format!("{}\n{}\n{}", row.section, row.keys, row.description).to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        })
        .collect();
    let mut sections: Vec<&str> = Vec::new();
    for row in &matching {
        if !sections.contains(&row.section) {
            sections.push(row.section);
        }
    }
    let mut out = Vec::new();
    for section in sections {
        out.push(Line::Heading(section));
        out.extend(matching.iter().filter(|r| r.section == section).map(|&r| Line::Row(r)));
    }
    out
}

pub(super) struct Help {
    query: TextField,
    scroll: Scroll,
}

impl Help {
    pub fn new() -> Help {
        Help { query: TextField::new(), scroll: Scroll::new() }
    }

    /// Runs an edit of the query; a changed query returns to the top.
    fn edit(&mut self, edit: impl FnOnce(&mut TextField)) {
        let before = self.query.text().to_string();
        edit(&mut self.query);
        if self.query.text() != before {
            self.scroll.reset();
        }
    }
}

impl View for Help {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                let len = lines(ctx.help, self.query.text()).len();
                self.scroll.key(key.code, len);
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

    fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        let len = lines(ctx.help, self.query.text()).len();
        self.scroll.by(delta, len);
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        let hint = "Type to filter  Up/Down scroll  Esc close";
        let body = chrome::open(buf, screen, theme, hits, chrome::LARGE, "Help", hint);
        self.query.render(buf, chrome::line(body, 0), theme, true);
        let area = chrome::below(body, 1);
        let lines = lines(ctx.help, self.query.text());
        if lines.is_empty() {
            chrome::text(buf, chrome::line(area, 0), "No matches.", theme.dim());
        }
        let widest = ctx.help.iter().map(|r| widgets::width(&r.keys)).max().unwrap_or(0);
        let column = widest.min(usize::from(area.width / 2));
        for (n, i) in self.scroll.visible(area.height, lines.len()).enumerate() {
            let row = chrome::line(area, n as u16);
            match lines[i] {
                Line::Heading(section) => chrome::text(buf, row, section, theme.accent()),
                Line::Row(help) => {
                    let keys = widgets::pad(&widgets::fit_ellipsis(&help.keys, column), column);
                    chrome::text(buf, row, &format!("{keys}   {}", help.description), theme.base());
                }
            }
        }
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
        let descriptions: Vec<&'static str> =
            (0..80).map(|i| &*Box::leak(format!("does thing {i:02}").into_boxed_str())).collect();
        s.help = descriptions
            .into_iter()
            .enumerate()
            .map(|(i, description)| HelpRow {
                section: if i % 2 == 0 { "Playback" } else { "Window" },
                keys: if i == 7 { "Ctrl+V, Alt+V".into() } else { format!("K{i}") },
                description,
            })
            .collect();
        s
    }

    fn open(s: &State) -> Dialog {
        Dialog::open(DialogKind::Help, &s.ctx())
    }

    #[test]
    fn every_row_is_reachable_by_scrolling() {
        let s = state();
        for (w, h) in [(80, 24), (40, 5)] {
            let mut d = open(&s);
            let mut seen = draw(&mut d, &s, w, h).0.join("\n");
            for _ in 0..100 {
                press(&mut d, &s, KeyCode::Down);
                seen.push_str(&draw(&mut d, &s, w, h).0.join("\n"));
            }
            for row in &s.help {
                assert!(seen.contains(row.description), "{} at {w}x{h}", row.description);
            }
            assert!(seen.contains("Playback") && seen.contains("Window"));
        }
    }

    #[test]
    fn typing_filters_over_section_keys_and_description() {
        let s = state();
        let mut d = open(&s);
        d.handle_paste("ALT+v", &s.ctx());
        let text = screen(&mut d, &s);
        assert!(text.contains("Ctrl+V, Alt+V   does thing 07") && text.contains("Window"), "{text}");
        assert!(!text.contains("thing 08") && !text.contains("Playback"));
        press(&mut d, &s, KeyCode::Char('x'));
        assert!(screen(&mut d, &s).contains("No matches."));
        chord(&mut d, &s, KeyCode::Char('u'), ratatui::crossterm::event::KeyModifiers::CONTROL);
        type_text(&mut d, &s, "playback 42");
        let text = screen(&mut d, &s);
        assert!(text.contains("does thing 42") && !text.contains("thing 44"), "{text}");
    }
}
