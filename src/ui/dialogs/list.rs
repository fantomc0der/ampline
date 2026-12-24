//! A scrolling list with a highlighted row.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::chrome;
use crate::ui::hit::{HitMap, Target};
use crate::ui::theme::Theme;
use crate::ui::widgets;

/// Highlight and scroll position. The number of rows is passed in on every use, because
/// the data behind a list can change while its dialog is open.
pub(super) struct List {
    selected: usize,
    offset: usize,
    /// Rows visible at the last draw.
    page: usize,
}

impl List {
    pub fn new() -> List {
        List { selected: 0, offset: 0, page: 10 }
    }

    /// The highlighted row, or `None` when the list is empty.
    pub fn selected(&self, len: usize) -> Option<usize> {
        len.checked_sub(1).map(|last| self.selected.min(last))
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index;
    }

    pub fn page(&self) -> usize {
        self.page.max(1)
    }

    pub fn move_by(&mut self, delta: isize, len: usize) {
        let last = len.saturating_sub(1);
        self.selected = self.selected.min(last).saturating_add_signed(delta).min(last);
    }

    /// Applies a navigation key. Returns false for any other key.
    pub fn key(&mut self, code: KeyCode, len: usize) -> bool {
        let page = self.page() as isize;
        match code {
            KeyCode::Up => self.move_by(-1, len),
            KeyCode::Down => self.move_by(1, len),
            KeyCode::PageUp => self.move_by(-page, len),
            KeyCode::PageDown => self.move_by(page, len),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = len.saturating_sub(1),
            _ => return false,
        }
        true
    }

    /// Draws the visible rows and records each one for the mouse. `row` gives the text
    /// and style of a row; the highlighted one takes the selection style.
    pub fn render(
        &mut self,
        buf: &mut Buffer,
        area: Rect,
        theme: &Theme,
        hits: &mut HitMap,
        len: usize,
        mut row: impl FnMut(usize) -> (String, Style),
    ) {
        let height = area.height as usize;
        if height == 0 || area.width == 0 {
            return;
        }
        self.page = height;
        let selected = self.selected(len).unwrap_or(0);
        self.selected = selected;
        self.offset = self.offset.min(selected).max((selected + 1).saturating_sub(height));
        self.offset = self.offset.min(len.saturating_sub(height));
        for (n, i) in (self.offset..len).take(height).enumerate() {
            let line = chrome::line(area, n as u16);
            let (content, mut style) = row(i);
            if i == selected {
                style = theme.selection();
                widgets::fill(buf, line, style);
            }
            chrome::text(buf, line, &content, style);
            hits.push(line, Target::DialogRow(i));
        }
    }

    /// Scrolls up far enough to show the row above the highlight, for a heading.
    pub fn reveal_above(&mut self) {
        if self.page > 1 && self.selected > 0 && self.offset >= self.selected {
            self.offset = self.selected - 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme;

    #[test]
    fn highlight_stays_in_range_and_visible() {
        let theme = theme::by_name("classic");
        let mut list = List::new();
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 3));
        let full = buf.area;
        let mut hits = HitMap::default();
        list.key(KeyCode::End, 10);
        list.render(&mut buf, full, &theme, &mut hits, 10, |i| (format!("row {i} long"), Style::new()));
        assert_eq!(list.selected(10), Some(9));
        assert_eq!(hits.area_of(Target::DialogRow(9)), Some(Rect::new(0, 2, 6, 1)));
        assert_eq!(hits.area_of(Target::DialogRow(6)), None);
        assert_eq!((0..6).map(|x| buf[(x, 2)].symbol()).collect::<String>(), "row 9…");
        list.key(KeyCode::PageUp, 10);
        assert_eq!(list.selected(10), Some(6));
        assert_eq!(list.selected(3), Some(2));
        assert_eq!(list.selected(0), None);
        list.key(KeyCode::Down, 0);
        list.move_by(isize::MIN, 5);
        assert_eq!(list.selected(5), Some(0));
        list.move_by(isize::MAX, 5);
        assert_eq!(list.selected(5), Some(4));
        assert!(!list.key(KeyCode::Enter, 5));
    }
}
