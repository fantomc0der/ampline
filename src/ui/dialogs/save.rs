//! Saving the playlist: a folder, a file name, and a check before overwriting.

use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::browser::{Browser, Mode};
use super::chrome;
use super::text::TextField;
use super::{DialogContext, Outcome, View, typed_char};
use crate::ui::action::Action;
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;

/// The file a typed name stands for inside `folder`. A name without one of the
/// `extensions` gets the first of them.
pub(super) fn target_path(folder: &Path, name: &str, extensions: &[&str]) -> Result<PathBuf, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.");
    }
    if name.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c)) {
        return Err(r#"A name cannot contain \ / : * ? " < > |"#);
    }
    let known = Path::new(name)
        .extension()
        .is_some_and(|ext| extensions.iter().any(|known| ext.eq_ignore_ascii_case(known)));
    let path = if known { folder.join(name) } else { folder.join(format!("{name}.{}", extensions[0])) };
    if path.is_dir() {
        return Err("A folder has that name.");
    }
    Ok(path)
}

/// The answer to an overwrite question: yes, no, or not answered.
pub(super) fn confirmation(key: KeyEvent) -> Option<bool> {
    match key.code {
        KeyCode::Enter => Some(true),
        KeyCode::Esc => Some(false),
        _ => match typed_char(key)? {
            'y' | 'Y' => Some(true),
            'n' | 'N' => Some(false),
            _ => None,
        },
    }
}

pub(super) fn render_confirmation(buf: &mut Buffer, body: Rect, theme: &Theme, path: &Path) {
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    chrome::text(buf, chrome::line(body, 0), "Overwrite? y/n", chrome::warn(theme));
    chrome::text(buf, chrome::line(body, 1), &name, theme.base());
}

pub(super) struct SavePlaylist {
    browser: Browser,
    name: TextField,
    naming: bool,
    error: Option<&'static str>,
    /// An existing file waiting for the user to agree to replace it.
    confirm: Option<PathBuf>,
}

impl SavePlaylist {
    pub fn new(start: &Path) -> SavePlaylist {
        SavePlaylist {
            browser: Browser::new(Mode::Folders, start),
            name: TextField::new(),
            naming: true,
            error: None,
            confirm: None,
        }
    }

    fn save(&mut self) -> Outcome {
        let Some(folder) = self.browser.folder() else {
            self.error = Some("Choose a drive first.");
            return Outcome::Stay;
        };
        match target_path(folder, self.name.text(), &["m3u8", "m3u", "pls"]) {
            Ok(path) if path.exists() => self.confirm = Some(path),
            Ok(path) => return Outcome::Run(vec![Action::SavePlaylistFile(path)]),
            Err(error) => self.error = Some(error),
        }
        Outcome::Stay
    }
}

impl View for SavePlaylist {
    fn key(&mut self, key: KeyEvent, _ctx: &DialogContext) -> Outcome {
        if let Some(path) = &self.confirm {
            match confirmation(key) {
                Some(true) => return Outcome::Run(vec![Action::SavePlaylistFile(path.clone())]),
                Some(false) => self.confirm = None,
                None => {}
            }
            return Outcome::Stay;
        }
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Tab | KeyCode::BackTab => self.naming = !self.naming,
            KeyCode::Enter if self.naming => return self.save(),
            _ if self.naming => {
                if self.name.key(key) {
                    self.error = None;
                }
            }
            _ => {
                self.browser.key(key);
                self.error = None;
            }
        }
        Outcome::Stay
    }

    fn paste(&mut self, text: &str, _ctx: &DialogContext) {
        if self.naming && self.confirm.is_none() {
            self.name.paste(text);
            self.error = None;
        }
    }

    fn click(&mut self, index: usize, double: bool, _ctx: &DialogContext) -> Outcome {
        if self.confirm.is_none() {
            self.naming = false;
            self.browser.click(index, double);
        }
        Outcome::Stay
    }

    fn scroll(&mut self, delta: isize, _ctx: &DialogContext) {
        if self.confirm.is_none() {
            self.browser.scroll(delta);
        }
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, _ctx: &DialogContext) {
        let hint = "Tab folders/name  Enter save  Esc close";
        let body = chrome::open(buf, screen, theme, hits, chrome::LARGE, "Save playlist", hint);
        if let Some(path) = &self.confirm {
            render_confirmation(buf, body, theme, path);
            return;
        }
        // The name row and any error sit at the bottom, under the folders.
        let below = 1 + u16::from(self.error.is_some());
        let folders = Rect { height: body.height.saturating_sub(below), ..body };
        self.browser.render(buf, folders, theme, hits);
        let bottom = chrome::below(body, folders.height);
        let row = chrome::line(bottom, 0);
        let label = if self.naming { theme.accent() } else { theme.dim() };
        chrome::text(buf, row, "Name: ", label);
        let taken = row.width.min(6);
        let field = Rect { x: row.x + taken, width: row.width - taken, ..row };
        self.name.render(buf, field, theme, self.naming);
        if let Some(error) = self.error {
            chrome::text(buf, chrome::line(bottom, 1), error, chrome::warn(theme));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::ui::action::DialogKind;
    use crate::ui::dialogs::Dialog;
    use crate::ui::dialogs::testing::*;

    fn open(s: &State) -> Dialog {
        Dialog::open(DialogKind::SavePlaylist, &s.ctx())
    }

    fn saved(path: PathBuf) -> Outcome {
        Outcome::Run(vec![Action::SavePlaylistFile(path)])
    }

    fn submit(s: &State, name: &str) -> (Dialog, Outcome) {
        let mut d = open(s);
        type_text(&mut d, s, name);
        let outcome = press(&mut d, s, KeyCode::Enter);
        (d, outcome)
    }

    #[test]
    fn refuses_empty_and_invalid_names() {
        let dir = tempfile::tempdir().unwrap();
        let s = State::new(dir.path());
        for name in ["", "   "] {
            let (mut d, outcome) = submit(&s, name);
            assert_eq!(outcome, Outcome::Stay);
            assert!(screen(&mut d, &s).contains("Type a name."));
            assert!(draw(&mut d, &s, 20, 5).0.join("\n").contains("Type a name."));
        }
        for bad in ["a/b", "a\\b", "c:d", "e*", "f?", "\"g", "h<", "i>", "j|k", "../x"] {
            let (mut d, outcome) = submit(&s, bad);
            assert_eq!(outcome, Outcome::Stay, "{bad}");
            assert!(screen(&mut d, &s).contains("cannot contain"));
        }
        assert!(target_path(dir.path(), "a\u{7}", &["m3u8"]).is_err());
        fs::create_dir(dir.path().join("d.m3u")).unwrap();
        assert_eq!(submit(&s, "d.m3u").1, Outcome::Stay);
    }

    #[test]
    fn appends_the_extension_only_when_needed() {
        let dir = tempfile::tempdir().unwrap();
        let s = State::new(dir.path());
        for (name, file) in [
            ("mix", "mix.m3u8"),
            (" mix.v2 ", "mix.v2.m3u8"),
            ("a.M3U", "a.M3U"),
            ("a.m3u8", "a.m3u8"),
            ("a.pls", "a.pls"),
            ("日本 😀", "日本 😀.m3u8"),
        ] {
            assert_eq!(submit(&s, name).1, saved(dir.path().join(file)), "{name}");
        }
    }

    #[test]
    fn asks_before_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.m3u8"), b"").unwrap();
        let s = State::new(dir.path());
        for no in [KeyCode::Char('n'), KeyCode::Esc] {
            let (mut d, outcome) = submit(&s, "old");
            assert_eq!(outcome, Outcome::Stay);
            assert!(screen(&mut d, &s).contains("Overwrite?"));
            assert_eq!(press(&mut d, &s, KeyCode::Char('x')), Outcome::Stay);
            assert_eq!(press(&mut d, &s, no), Outcome::Stay);
            let text = screen(&mut d, &s);
            assert!(!text.contains("Overwrite?") && text.contains("Name: old"), "{text}");
        }
        for yes in [KeyCode::Char('y'), KeyCode::Enter] {
            let (mut d, _) = submit(&s, "old");
            assert_eq!(press(&mut d, &s, yes), saved(dir.path().join("old.m3u8")));
        }
    }

    #[test]
    fn tab_switches_to_the_folders() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("song.mp3"), b"").unwrap();
        let s = State::new(dir.path());
        let mut d = open(&s);
        assert!(!screen(&mut d, &s).contains("song.mp3"));
        press(&mut d, &s, KeyCode::Tab);
        d.handle_paste("ignored", &s.ctx());
        type_text(&mut d, &s, "s");
        press(&mut d, &s, KeyCode::Enter);
        press(&mut d, &s, KeyCode::Tab);
        type_text(&mut d, &s, "in");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), saved(dir.path().join("sub").join("in.m3u8")));
        assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Close);
    }
}
