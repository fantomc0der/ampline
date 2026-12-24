//! A single-line text field.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use unicode_segmentation::UnicodeSegmentation;

use super::typed_char;
use crate::ui::theme::Theme;
use crate::ui::widgets;

/// Most characters a field holds unless told otherwise.
const MAX_CHARS: usize = 4096;

/// Text being edited, with a cursor on a grapheme boundary.
pub(super) struct TextField {
    text: String,
    /// Byte offset of the cursor.
    cursor: usize,
    max_chars: usize,
    /// First grapheme shown.
    first: usize,
}

impl TextField {
    pub fn new() -> TextField {
        TextField::with_limit(MAX_CHARS)
    }

    pub fn with_limit(max_chars: usize) -> TextField {
        TextField { text: String::new(), cursor: 0, max_chars, first: 0 }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Applies an editing key. Returns false when the key means nothing to a field.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(c) = typed_char(key) {
            self.insert(std::iter::once(c));
            return true;
        }
        match key.code {
            KeyCode::Left => self.cursor = self.previous(),
            KeyCode::Right => self.cursor = self.next(),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace if ctrl => self.delete_word(),
            KeyCode::Backspace => self.remove(self.previous(), self.cursor),
            KeyCode::Delete => self.remove(self.cursor, self.next()),
            KeyCode::Char('u') if ctrl => self.remove(0, self.text.len()),
            KeyCode::Char('w') if ctrl => self.delete_word(),
            // Some terminals send Backspace as Ctrl+H.
            KeyCode::Char('h') if ctrl => self.remove(self.previous(), self.cursor),
            _ => return false,
        }
        true
    }

    /// Inserts pasted text on one line, without control characters.
    pub fn paste(&mut self, text: &str) {
        self.insert(text.chars().map(|c| if matches!(c, '\r' | '\n' | '\t') { ' ' } else { c }));
    }

    fn insert(&mut self, chars: impl Iterator<Item = char>) {
        let room = self.max_chars.saturating_sub(self.text.chars().count());
        let added: String = chars.filter(|c| !c.is_control()).take(room).collect();
        self.text.insert_str(self.cursor, &added);
        self.cursor = self.boundary_from(self.cursor + added.len());
    }

    /// The first grapheme boundary at or after a byte offset.
    fn boundary_from(&self, offset: usize) -> usize {
        self.text.grapheme_indices(true).map(|(i, _)| i).find(|&i| i >= offset).unwrap_or(self.text.len())
    }

    fn previous(&self) -> usize {
        self.text.grapheme_indices(true).map(|(i, _)| i).take_while(|&i| i < self.cursor).last().unwrap_or(0)
    }

    fn next(&self) -> usize {
        self.boundary_from(self.cursor + 1)
    }

    fn remove(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        // Joining the two sides can form one cluster, so the cursor is snapped again.
        self.cursor = self.boundary_from(from);
    }

    fn delete_word(&mut self) {
        let before = self.text[..self.cursor].trim_end();
        let start = before.rfind(char::is_whitespace).map_or(0, |i| {
            i + before[i..].chars().next().map_or(0, char::len_utf8)
        });
        self.remove(start, self.cursor);
    }

    /// Draws one row, scrolled so that the cursor is visible.
    pub fn render(&mut self, buf: &mut Buffer, area: Rect, theme: &Theme, focused: bool) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        widgets::fill(buf, area, theme.base());
        let room = area.width as usize;
        // Clusters without a width of their own take a blank cell, so the cursor shows on them.
        let cells: Vec<(&str, usize)> = self
            .text
            .graphemes(true)
            .map(|g| match widgets::width(g) {
                0 => (" ", 1),
                w => (g, w),
            })
            .collect();
        let at = self.text[..self.cursor].graphemes(true).count().min(cells.len());
        let at_width = cells.get(at).map_or(1, |c| c.1);
        let span = |from: usize, to: usize| cells[from..to].iter().map(|c| c.1).sum::<usize>();

        self.first = self.first.min(at);
        let mut before = span(self.first, at);
        while self.first < at && before + at_width > room {
            before -= cells[self.first].1;
            self.first += 1;
        }
        let mut shown = span(self.first, cells.len()) + usize::from(at == cells.len());
        while self.first > 0 && shown + cells[self.first - 1].1 <= room {
            self.first -= 1;
            shown += cells[self.first].1;
        }

        let mut x = 0;
        for (i, &(symbol, w)) in cells.iter().enumerate().skip(self.first) {
            if x + w > room {
                break;
            }
            let style = if focused && i == at { theme.selection() } else { theme.base() };
            buf.set_string(area.x + x as u16, area.y, symbol, style);
            x += w;
        }
        // The end of the text, or a wide character in a field too narrow for it.
        if focused && (at == cells.len() || at_width > room) {
            let column = if at_width > room { 0 } else { x.min(room - 1) };
            buf.set_string(area.x + column as u16, area.y, " ", theme.selection());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dialogs::testing::key;
    use crate::ui::theme;

    fn field(text: &str) -> TextField {
        let mut f = TextField::new();
        f.paste(text);
        f
    }

    fn press(f: &mut TextField, code: KeyCode) {
        f.key(key(code));
    }

    fn ctrl(f: &mut TextField, code: KeyCode) {
        f.key(KeyEvent::new(code, KeyModifiers::CONTROL));
    }

    /// Draws the field and returns the row and the column of the cursor cell.
    fn draw(f: &mut TextField, width: u16) -> (String, Option<u16>) {
        let theme = theme::by_name("classic");
        let mut buf = Buffer::empty(Rect::new(0, 0, width, 1));
        let full = buf.area;
        f.render(&mut buf, full, &theme, true);
        let mut row = String::new();
        let mut cursor = None;
        let mut x = 0;
        while x < width {
            let cell = &buf[(x, 0)];
            if cell.bg == theme.selection_bg && cursor.is_none() {
                cursor = Some(x);
            }
            row.push_str(cell.symbol());
            x += widgets::width(cell.symbol()).max(1) as u16;
        }
        (row, cursor)
    }

    #[test]
    fn cursor_moves_and_deletes_by_grapheme() {
        let mut f = field("a日e\u{301}👩‍👩‍👧z");
        press(&mut f, KeyCode::Left);
        press(&mut f, KeyCode::Left);
        press(&mut f, KeyCode::Backspace);
        assert_eq!(f.text(), "a日👩‍👩‍👧z");
        press(&mut f, KeyCode::Delete);
        assert_eq!(f.text(), "a日z");
        press(&mut f, KeyCode::Home);
        press(&mut f, KeyCode::Right);
        press(&mut f, KeyCode::Delete);
        assert_eq!(f.text(), "az");
        press(&mut f, KeyCode::End);
        press(&mut f, KeyCode::Backspace);
        assert_eq!(f.text(), "a");
        for code in [KeyCode::Right, KeyCode::Delete, KeyCode::Home, KeyCode::Left, KeyCode::Backspace] {
            press(&mut f, code);
        }
        assert_eq!(f.text(), "a");
    }

    #[test]
    fn typing_a_combining_mark_keeps_the_cursor_on_a_boundary() {
        let mut f = field("ex");
        press(&mut f, KeyCode::Left);
        press(&mut f, KeyCode::Char('\u{301}'));
        press(&mut f, KeyCode::Char('y'));
        assert_eq!(f.text(), "e\u{301}yx");
        let mut flags = field("🇯x🇵");
        press(&mut flags, KeyCode::Left);
        press(&mut flags, KeyCode::Backspace);
        press(&mut flags, KeyCode::Char('!'));
        assert_eq!(flags.text(), "🇯🇵!");
    }

    #[test]
    fn word_and_line_deletion() {
        let mut f = field("one two  three  ");
        ctrl(&mut f, KeyCode::Char('w'));
        assert_eq!(f.text(), "one two  ");
        ctrl(&mut f, KeyCode::Backspace);
        assert_eq!(f.text(), "one ");
        ctrl(&mut f, KeyCode::Char('u'));
        assert_eq!(f.text(), "");
        ctrl(&mut f, KeyCode::Char('w'));
        assert_eq!(f.text(), "");
    }

    #[test]
    fn control_characters_and_shortcuts_are_not_inserted() {
        let mut f = TextField::new();
        for c in ['\u{1b}', '\u{7}', '\r', '\n', '\t', '\u{9b}'] {
            press(&mut f, KeyCode::Char(c));
        }
        ctrl(&mut f, KeyCode::Char('e'));
        f.key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT));
        assert_eq!(f.text(), "");
        f.key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        assert_eq!(f.text(), "@");
    }

    #[test]
    fn pasted_text_becomes_one_clean_line() {
        let f = field("a\r\nb\tc\u{1b}[31md\u{0}");
        assert_eq!(f.text(), "a  b c[31md");
        let mut big = field(&"日\n".repeat(400_000));
        assert_eq!(big.text().chars().count(), MAX_CHARS);
        press(&mut big, KeyCode::Char('x'));
        big.paste("more");
        assert_eq!(big.text().chars().count(), MAX_CHARS);
        draw(&mut big, 10);
    }

    #[test]
    fn scrolls_so_the_cursor_is_visible_without_splitting_clusters() {
        let mut f = field("abcdefgh");
        assert_eq!(draw(&mut f, 5), ("efgh ".into(), Some(4)));
        press(&mut f, KeyCode::Home);
        assert_eq!(draw(&mut f, 5), ("abcde".into(), Some(0)));

        let mut f = field("日本語テキストe\u{301}👩‍👩‍👧x");
        for width in 1..12 {
            press(&mut f, KeyCode::End);
            for _ in 0..12 {
                let (row, cursor) = draw(&mut f, width);
                assert!(cursor.is_some(), "width {width}: {row:?}");
                assert!(widgets::width(&row) <= width as usize);
                press(&mut f, KeyCode::Left);
            }
            for _ in 0..12 {
                assert!(draw(&mut f, width).1.is_some());
                press(&mut f, KeyCode::Right);
            }
        }
    }

    #[test]
    fn an_unfocused_field_has_no_cursor() {
        let mut f = field("ab");
        let theme = theme::by_name("classic");
        let mut buf = Buffer::empty(Rect::new(0, 0, 5, 1));
        let full = buf.area;
        f.render(&mut buf, full, &theme, false);
        assert!((0..5).all(|x| buf[(x, 0)].bg != theme.selection_bg));
    }
}
