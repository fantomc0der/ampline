//! The one-field prompts: add an address, and jump to a time.

use std::path::Path;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::chrome;
use super::text::TextField;
use super::{DialogContext, Outcome, View};
use crate::core::Location;
use crate::ui::action::Action;
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;
use crate::ui::widgets;

/// A labelled field with an optional error below it.
pub(super) fn render_field(
    buf: &mut Buffer,
    body: Rect,
    theme: &Theme,
    label: &str,
    field: &mut TextField,
    error: Option<&str>,
) {
    // In a box this short the label gives way to the field and the error.
    let top = u16::from(body.height >= 3);
    if top == 1 {
        chrome::text(buf, chrome::line(body, 0), label, theme.dim());
    }
    field.render(buf, chrome::line(body, top), theme, true);
    if let Some(error) = error {
        chrome::text(buf, chrome::line(body, top + 1), error, chrome::warn(theme));
    }
}

pub(super) struct AddUrl {
    field: TextField,
}

impl AddUrl {
    pub fn new() -> AddUrl {
        AddUrl { field: TextField::new() }
    }
}

/// A web address, an existing file or folder, or else an address missing its scheme.
fn classify(input: &str) -> Location {
    let parsed = Location::parse(input);
    if parsed.is_url() {
        return parsed;
    }
    let path = Path::new(input);
    if path.exists() {
        Location::File(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
    } else {
        Location::Url(format!("http://{input}"))
    }
}

impl View for AddUrl {
    fn key(&mut self, key: KeyEvent, _ctx: &DialogContext) -> Outcome {
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Enter => {
                let input = self.field.text().trim();
                if input.is_empty() {
                    return Outcome::Stay;
                }
                let locations = vec![classify(input)];
                Outcome::Run(vec![Action::AddLocations { locations, replace: false }])
            }
            _ => {
                self.field.key(key);
                Outcome::Stay
            }
        }
    }

    fn paste(&mut self, text: &str, _ctx: &DialogContext) {
        self.field.paste(text);
    }

    fn scroll(&mut self, _delta: isize, _ctx: &DialogContext) {}

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, _ctx: &DialogContext) {
        let body = chrome::open(buf, screen, theme, hits, chrome::SMALL, "Add address", "Enter add  Esc close");
        render_field(buf, body, theme, "Stream address or file path", &mut self.field, None);
    }
}

pub(super) struct JumpToTime {
    field: TextField,
    error: Option<&'static str>,
}

impl JumpToTime {
    pub fn new() -> JumpToTime {
        JumpToTime { field: TextField::new(), error: None }
    }
}

/// Reads `SS`, `M:SS` or `H:MM:SS`. Fields after the first must be below 60.
fn parse_time(input: &str) -> Option<Duration> {
    let mut total = 0u64;
    let mut parts = 0;
    for part in input.split(':') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u64 = part.parse().ok()?;
        if parts > 0 && value >= 60 {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(value)?;
        parts += 1;
    }
    (parts <= 3).then(|| Duration::from_secs(total))
}

impl View for JumpToTime {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Enter => match parse_time(self.field.text().trim()) {
                Some(time) => {
                    let time = ctx.duration.map_or(time, |end| time.min(end));
                    return Outcome::Run(vec![Action::SeekToTime(time)]);
                }
                None => self.error = Some("Enter a time as SS, M:SS or H:MM:SS."),
            },
            _ => {
                if self.field.key(key) {
                    self.error = None;
                }
            }
        }
        Outcome::Stay
    }

    fn paste(&mut self, text: &str, _ctx: &DialogContext) {
        self.field.paste(text);
        self.error = None;
    }

    fn scroll(&mut self, _delta: isize, _ctx: &DialogContext) {}

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        let length = ctx.duration.map(|d| widgets::format_time(d.as_secs()));
        let hint = match &length {
            Some(length) => format!("Length {length}  Enter jump  Esc close"),
            None => "Enter jump  Esc close".to_string(),
        };
        let body = chrome::open(buf, screen, theme, hits, chrome::SMALL, "Jump to time", &hint);
        render_field(buf, body, theme, "Time (M:SS)", &mut self.field, self.error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::action::DialogKind;
    use crate::ui::dialogs::Dialog;
    use crate::ui::dialogs::testing::*;

    fn submit(kind: DialogKind, s: &State, input: &str) -> Outcome {
        let mut d = Dialog::open(kind, &s.ctx());
        d.handle_paste(input, &s.ctx());
        press(&mut d, s, KeyCode::Enter)
    }

    fn add(location: Location) -> Outcome {
        Outcome::Run(vec![Action::AddLocations { locations: vec![location], replace: false }])
    }

    #[test]
    fn addresses_are_classified() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.mp3");
        std::fs::write(&file, b"").unwrap();
        let s = State::new(dir.path());
        let url = |input: &str| submit(DialogKind::AddUrl, &s, input);
        assert_eq!(url("HTTPS://Radio.example/x\n"), add(Location::Url("HTTPS://Radio.example/x".into())));
        assert_eq!(url("  http://a/b "), add(Location::Url("http://a/b".into())));
        assert_eq!(url(file.to_str().unwrap()), add(Location::File(file.clone())));
        assert_eq!(url(dir.path().to_str().unwrap()), add(Location::File(dir.path().into())));
        assert_eq!(url("radio.example:8000/live"), add(Location::Url("http://radio.example:8000/live".into())));
        assert_eq!(url(""), Outcome::Stay);
        assert_eq!(url(" \n\t"), Outcome::Stay);
    }

    #[test]
    fn times_parse() {
        let secs = |s: &str| parse_time(s).map(|d| d.as_secs());
        assert_eq!(secs("0"), Some(0));
        assert_eq!(secs("90"), Some(90));
        assert_eq!(secs("1:05"), Some(65));
        assert_eq!(secs("75:00"), Some(4500));
        assert_eq!(secs("2:03:04"), Some(7384));
        for bad in ["", ":", "1:", ":30", "1::2", "1:60", "1:60:00", "1:2:3:4", "-5", "+5", "1.5", "a", "1 0", "٣"] {
            assert_eq!(secs(bad), None, "{bad:?}");
        }
        assert_eq!(secs("99999999999999999999"), None);
        assert_eq!(secs("999999999999999999:00:00"), None);
    }

    #[test]
    fn jumping_clamps_to_the_length_and_reports_bad_input() {
        let mut s = State::new(Path::new("."));
        let seek = |secs| Outcome::Run(vec![Action::SeekToTime(Duration::from_secs(secs))]);
        assert_eq!(submit(DialogKind::JumpToTime, &s, "10:00"), seek(600));
        s.duration = Some(Duration::from_secs(245));
        assert_eq!(submit(DialogKind::JumpToTime, &s, "10:00"), seek(245));
        assert_eq!(submit(DialogKind::JumpToTime, &s, "1:00"), seek(60));

        let mut d = Dialog::open(DialogKind::JumpToTime, &s.ctx());
        assert!(screen(&mut d, &s).contains("Length 4:05"));
        type_text(&mut d, &s, "1x");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("Enter a time"));
        assert!(draw(&mut d, &s, 20, 5).0.join("\n").contains("Enter a time"));
        press(&mut d, &s, KeyCode::Backspace);
        assert!(!screen(&mut d, &s).contains("Enter a time"));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), seek(1));
    }
}
