//! Tags and technical facts of one entry, as label and value lines.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::chrome;
use super::{DialogContext, Outcome, View};
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;
use crate::ui::widgets;

/// The scroll position of lines that have no highlight.
pub(super) struct Scroll {
    offset: usize,
    /// Lines visible at the last draw.
    page: usize,
}

impl Scroll {
    pub fn new() -> Scroll {
        Scroll { offset: 0, page: 1 }
    }

    pub fn reset(&mut self) {
        self.offset = 0;
    }

    pub fn by(&mut self, delta: isize, len: usize) {
        self.offset = self.offset.saturating_add_signed(delta).min(len.saturating_sub(self.page));
    }

    /// Applies a scrolling key. Returns false for any other key.
    pub fn key(&mut self, code: KeyCode, len: usize) -> bool {
        let delta = match code {
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => -(self.page as isize),
            KeyCode::PageDown => self.page as isize,
            KeyCode::Home => isize::MIN,
            KeyCode::End => isize::MAX,
            _ => return false,
        };
        self.by(delta, len);
        true
    }

    /// The indices of the lines to draw in a view of this height.
    pub fn visible(&mut self, height: u16, len: usize) -> std::ops::Range<usize> {
        self.page = usize::from(height).max(1);
        self.by(0, len);
        self.offset..len.min(self.offset + usize::from(height))
    }
}

pub(super) struct FileInfo {
    scroll: Scroll,
}

impl FileInfo {
    pub fn new() -> FileInfo {
        FileInfo { scroll: Scroll::new() }
    }
}

impl View for FileInfo {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
            return Outcome::Close;
        }
        self.scroll.key(key.code, ctx.info.len());
        Outcome::Stay
    }

    fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        self.scroll.by(delta, ctx.info.len());
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        let body = chrome::open(buf, screen, theme, hits, chrome::LARGE, "File info", "Up/Down scroll  Esc close");
        if ctx.info.is_empty() {
            chrome::text(buf, chrome::line(body, 0), "Nothing selected.", theme.dim());
            return;
        }
        // Labels get at most half the width, so values are never pushed out.
        let widest = ctx.info.iter().map(|(label, _)| widgets::width(label)).max().unwrap_or(0);
        let column = widest.min(usize::from(body.width / 2).saturating_sub(2));
        for (n, i) in self.scroll.visible(body.height, ctx.info.len()).enumerate() {
            let (label, value) = &ctx.info[i];
            let row = chrome::line(body, n as u16);
            let label = widgets::pad(&widgets::fit_ellipsis(label, column), column);
            chrome::text(buf, row, &format!("{label}: "), theme.dim());
            let taken = (column as u16 + 2).min(row.width);
            let rest = Rect { x: row.x + taken, width: row.width - taken, ..row };
            chrome::text(buf, rest, value, theme.base());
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

    #[test]
    fn shows_aligned_lines_that_scroll() {
        let mut s = State::new(Path::new("."));
        s.info = (0..60).map(|i| (format!("Label{i}"), format!("value {i} {}", "長".repeat(80)))).collect();
        s.info[0].0 = "A".into();
        let mut d = Dialog::open(DialogKind::FileInfo, &s.ctx());
        let text = screen(&mut d, &s);
        assert!(text.contains("A      : value 0"), "{text}");
        assert!(text.contains("Label1 : value 1") && text.contains('…'));
        assert!(!text.contains("Label59"));
        press(&mut d, &s, KeyCode::End);
        assert!(screen(&mut d, &s).contains("Label59"));
        d.scroll(-1000, &s.ctx());
        assert!(screen(&mut d, &s).contains("value 0"));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Close);
        assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Close);
    }

    #[test]
    fn says_when_there_is_nothing() {
        let s = State::new(Path::new("."));
        let mut d = Dialog::open(DialogKind::FileInfo, &s.ctx());
        assert!(screen(&mut d, &s).contains("Nothing selected."));
    }
}
