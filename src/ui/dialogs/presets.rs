//! Equalizer presets: apply, save, delete, import and export.

use std::path::PathBuf;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::browser::{Browser, Mode};
use super::chrome;
use super::list::List;
use super::prompt::render_field;
use super::save::{confirmation, render_confirmation, target_path};
use super::text::TextField;
use super::{DialogContext, Outcome, View, typed_char};
use crate::core::Preset;
use crate::eq_presets;
use crate::ui::action::Action;
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;

/// Longest preset name, in characters.
const MAX_NAME: usize = 64;

/// What is on top of the preset list.
enum Step {
    List,
    /// Naming the current curve, to keep it (`export` false) or write it to a file.
    Name { field: TextField, export: bool, error: Option<&'static str> },
    /// Waiting for agreement to replace an exported file.
    Confirm(PathBuf),
    Import(Box<Browser>),
}

pub(super) struct Presets {
    builtin: Vec<Preset>,
    list: List,
    step: Step,
}

impl Presets {
    pub fn new() -> Presets {
        Presets { builtin: eq_presets::builtin(), list: List::new(), step: Step::List }
    }

    fn len(&self, ctx: &DialogContext) -> usize {
        self.builtin.len() + ctx.user_presets.len()
    }

    fn apply(&self, index: usize, ctx: &DialogContext) -> Outcome {
        let preset = self.builtin.iter().chain(ctx.user_presets).nth(index);
        preset.map_or(Outcome::Stay, |p| Outcome::Run(vec![Action::ApplyPreset(p.clone())]))
    }

    fn list_key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        let len = self.len(ctx);
        if self.list.key(key.code, len) {
            return Outcome::Stay;
        }
        let selected = self.list.selected(len);
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Enter => return selected.map_or(Outcome::Stay, |i| self.apply(i, ctx)),
            KeyCode::Delete => {
                let user = selected.and_then(|i| i.checked_sub(self.builtin.len()));
                if let Some(preset) = user.and_then(|i| ctx.user_presets.get(i)) {
                    return Outcome::RunAndStay(vec![Action::DeletePreset(preset.name.clone())]);
                }
            }
            _ => match typed_char(key).map(|c| c.to_ascii_lowercase()) {
                Some('s') => self.ask_name(false),
                Some('e') => self.ask_name(true),
                Some('a') => return Outcome::Run(vec![Action::SaveAutoPreset]),
                Some('i') => {
                    self.step = Step::Import(Box::new(Browser::new(Mode::ImportPresets, ctx.start_dir)));
                }
                _ => {}
            },
        }
        Outcome::Stay
    }

    fn ask_name(&mut self, export: bool) {
        self.step = Step::Name { field: TextField::with_limit(MAX_NAME), export, error: None };
    }

    fn imported(chosen: Option<Vec<PathBuf>>) -> Outcome {
        chosen
            .and_then(|mut paths| paths.pop())
            .map_or(Outcome::Stay, |p| Outcome::Run(vec![Action::ImportPresets(p)]))
    }
}

impl View for Presets {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        match &mut self.step {
            Step::List => return self.list_key(key, ctx),
            Step::Name { field, export, error } => match key.code {
                KeyCode::Esc => self.step = Step::List,
                KeyCode::Enter if *export => {
                    let folder = std::path::absolute(ctx.start_dir).unwrap_or_else(|_| ctx.start_dir.into());
                    match target_path(&folder, field.text(), &["eqf"]) {
                        Ok(path) if path.exists() => self.step = Step::Confirm(path),
                        Ok(path) => return Outcome::Run(vec![Action::ExportPreset(path)]),
                        Err(problem) => *error = Some(problem),
                    }
                }
                KeyCode::Enter => match field.text().trim() {
                    "" => *error = Some("Type a name."),
                    name => return Outcome::Run(vec![Action::SavePreset(name.to_string())]),
                },
                _ => {
                    if field.key(key) {
                        *error = None;
                    }
                }
            },
            Step::Confirm(path) => match confirmation(key) {
                Some(true) => return Outcome::Run(vec![Action::ExportPreset(path.clone())]),
                Some(false) => self.step = Step::List,
                None => {}
            },
            Step::Import(browser) => {
                if key.code == KeyCode::Esc {
                    self.step = Step::List;
                } else {
                    return Self::imported(browser.key(key));
                }
            }
        }
        Outcome::Stay
    }

    fn paste(&mut self, text: &str, _ctx: &DialogContext) {
        if let Step::Name { field, error, .. } = &mut self.step {
            field.paste(text);
            *error = None;
        }
    }

    fn click(&mut self, index: usize, double: bool, ctx: &DialogContext) -> Outcome {
        let len = self.len(ctx);
        match &mut self.step {
            Step::List if index < len => {
                self.list.select(index);
                if double {
                    return self.apply(index, ctx);
                }
            }
            Step::Import(browser) => return Self::imported(browser.click(index, double)),
            _ => {}
        }
        Outcome::Stay
    }

    fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        let len = self.len(ctx);
        match &mut self.step {
            Step::List => self.list.move_by(delta, len),
            Step::Import(browser) => browser.scroll(delta),
            _ => {}
        }
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        let len = self.len(ctx);
        let (size, title, hint) = match &self.step {
            Step::List => (chrome::MEDIUM, "Presets", "s save a auto i import e export Del *yours"),
            Step::Name { export: false, .. } => (chrome::SMALL, "Save preset", "Enter save  Esc back"),
            Step::Name { .. } => (chrome::SMALL, "Export preset", "Enter export  Esc back"),
            Step::Confirm(_) => (chrome::SMALL, "Export preset", "y overwrite  n back"),
            Step::Import(_) => (chrome::LARGE, "Import presets", "Enter import  Esc back"),
        };
        let body = chrome::open(buf, screen, theme, hits, size, title, hint);
        match &mut self.step {
            Step::List => {
                let builtin = &self.builtin;
                self.list.render(buf, body, theme, hits, len, |i| {
                    let text = match builtin.get(i) {
                        Some(preset) => format!("  {}", preset.name),
                        None => format!("* {}", ctx.user_presets[i - builtin.len()].name),
                    };
                    (text, theme.base())
                });
            }
            Step::Name { field, error, .. } => render_field(buf, body, theme, "Name", field, *error),
            Step::Confirm(path) => render_confirmation(buf, body, theme, path),
            Step::Import(browser) => browser.render(buf, body, theme, hits),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::ui::action::DialogKind;
    use crate::ui::dialogs::Dialog;
    use crate::ui::dialogs::testing::*;

    fn preset(name: &str) -> Preset {
        Preset { name: name.into(), preamp_db: 1.0, bands_db: [2.0; 10] }
    }

    fn state(dir: &Path) -> State {
        let mut s = State::new(dir);
        s.user_presets = vec![preset("mine"), preset("other")];
        s
    }

    fn open(s: &State) -> Dialog {
        Dialog::open(DialogKind::Presets, &s.ctx())
    }

    fn run(action: Action) -> Outcome {
        Outcome::Run(vec![action])
    }

    #[test]
    fn applies_built_in_and_user_presets() {
        let s = state(Path::new("."));
        let mut d = open(&s);
        let flat = eq_presets::builtin().remove(0);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), run(Action::ApplyPreset(flat)));
        press(&mut d, &s, KeyCode::End);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), run(Action::ApplyPreset(preset("other"))));
        let text = screen(&mut d, &s);
        assert!(text.contains("* mine") && text.contains("* other"), "{text}");
        let index = eq_presets::builtin().len();
        assert_eq!(d.click_row(index, false, &s.ctx()), Outcome::Stay);
        assert_eq!(d.click_row(index, true, &s.ctx()), run(Action::ApplyPreset(preset("mine"))));
        assert_eq!(d.click_row(999, true, &s.ctx()), Outcome::Stay);
    }

    #[test]
    fn deletes_only_user_presets_and_follows_the_shorter_list() {
        let mut s = state(Path::new("."));
        let mut d = open(&s);
        assert_eq!(press(&mut d, &s, KeyCode::Delete), Outcome::Stay);
        press(&mut d, &s, KeyCode::End);
        let delete = Outcome::RunAndStay(vec![Action::DeletePreset("other".into())]);
        assert_eq!(press(&mut d, &s, KeyCode::Delete), delete);
        s.user_presets.pop();
        assert_eq!(press(&mut d, &s, KeyCode::Enter), run(Action::ApplyPreset(preset("mine"))));
        s.user_presets.clear();
        assert_eq!(press(&mut d, &s, KeyCode::Delete), Outcome::Stay);
        assert!(!screen(&mut d, &s).contains("mine"));
    }

    #[test]
    fn saves_under_a_name_of_limited_length() {
        let s = state(Path::new("."));
        let mut d = open(&s);
        assert_eq!(press(&mut d, &s, KeyCode::Char('s')), Outcome::Stay);
        d.handle_paste("  ", &s.ctx());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("Type a name."));
        assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Stay);
        press(&mut d, &s, KeyCode::Char('s'));
        d.handle_paste(&"n".repeat(100), &s.ctx());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), run(Action::SavePreset("n".repeat(64))));
        let mut d = open(&s);
        assert_eq!(press(&mut d, &s, KeyCode::Char('a')), run(Action::SaveAutoPreset));
    }

    #[test]
    fn imports_an_eqf_file_and_escape_returns_to_the_list() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("set.EQF"), b"").unwrap();
        fs::write(dir.path().join("song.mp3"), b"").unwrap();
        let s = state(dir.path());
        let mut d = open(&s);
        press(&mut d, &s, KeyCode::Char('i'));
        assert!(!screen(&mut d, &s).contains("song.mp3"));
        assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("Flat"));
        press(&mut d, &s, KeyCode::Char('i'));
        press(&mut d, &s, KeyCode::End);
        let import = run(Action::ImportPresets(dir.path().join("set.EQF")));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import);
        assert_eq!(d.click_row(1, true, &s.ctx()), import);
    }

    #[test]
    fn exports_with_the_extension_and_the_same_checks_as_saving() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("old.eqf"), b"").unwrap();
        let s = state(dir.path());
        let export = |name: &str| {
            let mut d = open(&s);
            press(&mut d, &s, KeyCode::Char('e'));
            type_text(&mut d, &s, name);
            let outcome = press(&mut d, &s, KeyCode::Enter);
            (d, outcome)
        };
        for (name, file) in [("new", "new.eqf"), ("b.EQF", "b.EQF")] {
            assert_eq!(export(name).1, run(Action::ExportPreset(dir.path().join(file))));
        }
        for bad in ["", "a/b", "c?"] {
            assert_eq!(export(bad).1, Outcome::Stay);
        }
        let (mut d, outcome) = export("old");
        assert_eq!(outcome, Outcome::Stay);
        assert!(screen(&mut d, &s).contains("Overwrite?"));
        assert_eq!(press(&mut d, &s, KeyCode::Char('n')), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("Flat"));
        let (mut d, _) = export("old");
        assert_eq!(
            press(&mut d, &s, KeyCode::Char('y')),
            run(Action::ExportPreset(dir.path().join("old.eqf")))
        );
    }
}
