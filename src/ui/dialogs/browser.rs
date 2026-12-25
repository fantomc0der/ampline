//! The file and folder browser, and the dialogs that are just a browser.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use super::chrome;
use super::list::List;
use super::{DialogContext, Outcome, View, typed_char};
use crate::core::Location;
use crate::playlist::scan::{is_audio_file, is_playlist_file, natural_cmp};
use crate::ui::action::{Action, DialogKind};
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;

/// Most entries one folder listing holds.
const MAX_ENTRIES: usize = 50_000;

/// What a browser lists and what it lets the user take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    OpenFiles,
    AddFiles,
    AddFolder,
    LoadPlaylist,
    /// Folders only, as the place to save into.
    Folders,
    ImportPresets,
}

impl Mode {
    fn shows(self, path: &Path) -> bool {
        match self {
            Mode::OpenFiles | Mode::AddFiles => is_audio_file(path) || is_playlist_file(path),
            Mode::LoadPlaylist => is_playlist_file(path),
            Mode::ImportPresets => {
                path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("eqf"))
            }
            Mode::AddFolder | Mode::Folders => false,
        }
    }

    /// Whether several entries or a whole folder can be taken.
    fn takes_many(self) -> bool {
        matches!(self, Mode::OpenFiles | Mode::AddFiles | Mode::AddFolder)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Parent,
    Folder,
    File,
}

struct Item {
    name: String,
    path: PathBuf,
    kind: Kind,
}

pub(super) struct Browser {
    mode: Mode,
    /// The folder shown, or `None` for the list of drives.
    folder: Option<PathBuf>,
    items: Vec<Item>,
    list: List,
    /// Marked paths, in the order they were marked.
    marked: Vec<PathBuf>,
    error: Option<String>,
}

/// The entries of a folder, folders first, each group in natural order. At most `cap`
/// entries are kept; the flag tells whether some were left out.
fn read_folder(folder: &Path, mode: Mode, cap: usize) -> io::Result<(Vec<Item>, bool)> {
    let mut items = Vec::new();
    let mut cut = false;
    for entry in fs::read_dir(folder)? {
        let Ok(entry) = entry else { continue };
        let Ok(mut kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_symlink() {
            let Ok(target) = fs::metadata(&path) else { continue };
            kind = target.file_type();
        }
        let kind = if kind.is_dir() {
            Kind::Folder
        } else if kind.is_file() && mode.shows(&path) {
            Kind::File
        } else {
            continue;
        };
        if items.len() >= cap {
            cut = true;
            break;
        }
        items.push(Item { name: entry.file_name().to_string_lossy().into_owned(), path, kind });
    }
    items.sort_by(|a, b| {
        (a.kind == Kind::File).cmp(&(b.kind == Kind::File)).then_with(|| natural_cmp(&a.name, &b.name))
    });
    Ok((items, cut))
}

/// The roots of the drives that are present. Empty on systems without drive letters.
fn drives() -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    ('A'..='Z').map(|letter| PathBuf::from(format!("{letter}:\\"))).filter(|root| root.exists()).collect()
}

/// The folder to start in: the one asked for, else the current folder, else the root.
fn starting_folder(wanted: &Path) -> Option<PathBuf> {
    let absolute = |path: &Path| std::path::absolute(path).ok().filter(|p| p.is_dir());
    absolute(wanted)
        .or_else(|| std::env::current_dir().ok().and_then(|p| absolute(&p)))
        .or_else(|| (!cfg!(windows)).then(|| PathBuf::from("/")))
}

impl Browser {
    pub fn new(mode: Mode, start: &Path) -> Browser {
        let mut browser =
            Browser { mode, folder: None, items: Vec::new(), list: List::new(), marked: Vec::new(), error: None };
        browser.show(starting_folder(start));
        browser
    }

    /// The folder shown, or `None` at the list of drives.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    fn show(&mut self, folder: Option<PathBuf>) {
        self.items.clear();
        self.error = None;
        self.list = List::new();
        match &folder {
            None => {
                self.items.extend(drives().into_iter().map(|path| Item {
                    name: path.display().to_string(),
                    path,
                    kind: Kind::Folder,
                }));
            }
            Some(path) => {
                let parent = path.parent().map(Path::to_path_buf);
                if parent.is_some() || cfg!(windows) {
                    let path = parent.unwrap_or_default();
                    self.items.push(Item { name: "..".into(), path, kind: Kind::Parent });
                }
                match read_folder(path, self.mode, MAX_ENTRIES) {
                    Ok((items, cut)) => {
                        self.items.extend(items);
                        if cut {
                            self.error = Some(format!("Only {MAX_ENTRIES} entries are listed."));
                        }
                    }
                    Err(error) => self.error = Some(format!("Cannot read this folder: {error}")),
                }
            }
        }
        self.folder = folder;
    }

    /// Goes up, highlighting the folder just left.
    fn leave(&mut self) {
        let Some(left) = self.folder.clone() else { return };
        let parent = left.parent().map(Path::to_path_buf);
        if parent.is_none() && !cfg!(windows) {
            return;
        }
        self.show(parent);
        if let Some(i) = self.items.iter().position(|item| item.kind != Kind::Parent && item.path == left) {
            self.list.select(i);
        }
    }

    /// Goes into the highlighted folder, or up from `..`. A file stays where it is.
    fn open_folder(&mut self) {
        let Some(i) = self.list.selected(self.items.len()) else { return };
        match self.items[i].kind {
            Kind::Parent => self.leave(),
            Kind::Folder => {
                let path = self.items[i].path.clone();
                self.show(Some(path));
            }
            Kind::File => {}
        }
    }

    /// Enter: returns the marked entries, or else the highlighted one. A folder is
    /// returned only by the dialog that asks for folders; the others go into it.
    fn activate(&mut self) -> Option<Vec<PathBuf>> {
        let item = &self.items[self.list.selected(self.items.len())?];
        let taken = match item.kind {
            Kind::File => true,
            // A drive in the list of drives is a place to go, as `..` is.
            Kind::Folder => self.mode == Mode::AddFolder && self.folder.is_some(),
            Kind::Parent => false,
        };
        if !taken {
            self.open_folder();
            return None;
        }
        if self.marked.is_empty() { Some(vec![item.path.clone()]) } else { Some(self.marked.clone()) }
    }

    /// The marked entries, or else the current folder as a whole.
    fn take_all(&self) -> Option<Vec<PathBuf>> {
        if !self.marked.is_empty() {
            return Some(self.marked.clone());
        }
        self.folder.clone().map(|folder| vec![folder])
    }

    fn toggle_mark(&mut self) {
        let Some(i) = self.list.selected(self.items.len()) else { return };
        let item = &self.items[i];
        // Drives and `..` are places to go, not things to take.
        if item.kind != Kind::Parent && self.folder.is_some() {
            match self.marked.iter().position(|p| *p == item.path) {
                Some(at) => {
                    self.marked.remove(at);
                }
                None => self.marked.push(item.path.clone()),
            }
        }
        self.list.move_by(1, self.items.len());
    }

    fn jump_to(&mut self, letter: char) {
        let len = self.items.len();
        let Some(from) = self.list.selected(len) else { return };
        let lower = |c: char| c.to_lowercase().next();
        let found = (1..=len).map(|step| (from + step) % len).find(|&i| {
            let item = &self.items[i];
            item.kind != Kind::Parent && item.name.chars().next().and_then(lower) == lower(letter)
        });
        if let Some(i) = found {
            self.list.select(i);
        }
    }

    /// Handles a key other than Escape. Returns the paths once the user has chosen.
    pub fn key(&mut self, key: KeyEvent) -> Option<Vec<PathBuf>> {
        if self.list.key(key.code, self.items.len()) {
            return None;
        }
        match key.code {
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.mode.takes_many() {
                    return self.take_all();
                }
            }
            KeyCode::Enter => return self.activate(),
            KeyCode::Right => self.open_folder(),
            KeyCode::Backspace | KeyCode::Left => self.leave(),
            _ => match typed_char(key) {
                Some(' ') if self.mode.takes_many() => self.toggle_mark(),
                Some('a' | 'A') if matches!(self.mode, Mode::OpenFiles | Mode::AddFolder) => {
                    return self.take_all();
                }
                Some(c) => self.jump_to(c),
                None => {}
            },
        }
        None
    }

    pub fn click(&mut self, index: usize, double: bool) -> Option<Vec<PathBuf>> {
        if index >= self.items.len() {
            return None;
        }
        self.list.select(index);
        if !double {
            return None;
        }
        // A double click goes into a folder in every dialog, as it opens a folder in
        // the tree of a system folder dialog.
        if self.items[index].kind == Kind::File {
            return self.activate();
        }
        self.open_folder();
        None
    }

    pub fn scroll(&mut self, delta: isize) {
        self.list.move_by(delta, self.items.len());
    }

    /// Draws the folder path, any error, and the entries.
    pub fn render(&mut self, buf: &mut Buffer, area: Rect, theme: &Theme, hits: &mut HitMap) {
        let mut path = self.folder.as_ref().map_or_else(|| "Drives".into(), |p| p.display().to_string());
        if !self.marked.is_empty() {
            path = format!("{path} ({} marked)", self.marked.len());
        }
        let path = chrome::fit_tail(&path, area.width as usize);
        chrome::text(buf, chrome::line(area, 0), &path, theme.accent());
        let mut top = 1;
        if let Some(error) = &self.error {
            chrome::text(buf, chrome::line(area, 1), error, chrome::warn(theme));
            top = 2;
        }
        let (items, marked) = (&self.items, &self.marked);
        self.list.render(buf, chrome::below(area, top), theme, hits, items.len(), |i| {
            let item = &items[i];
            // `..` can lead to a marked folder, but it is not the marked entry.
            let mark = if item.kind != Kind::Parent && marked.contains(&item.path) { '*' } else { ' ' };
            let slash = if item.kind == Kind::Folder && !item.name.ends_with('\\') { "/" } else { "" };
            let style = if item.kind == Kind::File { theme.base() } else { theme.accent() };
            (format!("{mark} {}{slash}", item.name), style)
        });
    }
}

/// Open files, add files, add folder and load playlist.
pub(super) struct FileDialog {
    browser: Browser,
}

impl FileDialog {
    pub fn new(kind: DialogKind, start: &Path) -> FileDialog {
        let mode = match kind {
            DialogKind::OpenFiles => Mode::OpenFiles,
            DialogKind::AddFolder => Mode::AddFolder,
            DialogKind::LoadPlaylist => Mode::LoadPlaylist,
            _ => Mode::AddFiles,
        };
        FileDialog { browser: Browser::new(mode, start) }
    }

    fn finish(&self, chosen: Option<Vec<PathBuf>>) -> Outcome {
        let Some(mut paths) = chosen else { return Outcome::Stay };
        if self.browser.mode == Mode::LoadPlaylist {
            return paths.pop().map_or(Outcome::Stay, |p| Outcome::Run(vec![Action::LoadPlaylistFile(p)]));
        }
        let locations = paths.into_iter().map(Location::File).collect();
        let replace = self.browser.mode == Mode::OpenFiles;
        Outcome::Run(vec![Action::AddLocations { locations, replace }])
    }
}

impl View for FileDialog {
    fn key(&mut self, key: KeyEvent, _ctx: &DialogContext) -> Outcome {
        if key.code == KeyCode::Esc {
            return Outcome::Close;
        }
        let chosen = self.browser.key(key);
        self.finish(chosen)
    }

    fn click(&mut self, index: usize, double: bool, _ctx: &DialogContext) -> Outcome {
        let chosen = self.browser.click(index, double);
        self.finish(chosen)
    }

    fn scroll(&mut self, delta: isize, _ctx: &DialogContext) {
        self.browser.scroll(delta);
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, _ctx: &DialogContext) {
        let (title, hint) = match self.browser.mode {
            Mode::OpenFiles => ("Open files", "Enter open  Space mark  A take folder/marked  Esc close"),
            Mode::AddFolder => ("Add folder", "Enter add  Right open  Space mark  A this folder  Esc close"),
            Mode::LoadPlaylist => ("Load playlist", "Enter load  Backspace up  Esc close"),
            _ => ("Add files", "Enter add  Space mark  Ctrl+Enter folder/marked  Esc close"),
        };
        let body = chrome::open(buf, screen, theme, hits, chrome::LARGE, title, hint);
        self.browser.render(buf, body, theme, hits);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::dialogs::Dialog;
    use crate::ui::dialogs::testing::*;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["b10", "B2", ".hidden", "B2/inner"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        for name in ["10.mp3", "2.MP3", "cover.jpg", "list.m3u", ".dot.ogg", "x.eqf", "B2/song.flac"] {
            fs::write(dir.path().join(name), b"").unwrap();
        }
        dir
    }

    fn names(mode: Mode, dir: &Path) -> Vec<String> {
        Browser::new(mode, dir).items.into_iter().map(|i| i.name).collect()
    }

    fn open(kind: DialogKind, s: &State) -> Dialog {
        Dialog::open(kind, &s.ctx())
    }

    /// Moves the highlight to the named row of the dialog's listing.
    fn highlight(d: &mut Dialog, s: &State, name: &str) {
        let theme = crate::ui::theme::by_name("classic");
        let area = Rect::new(0, 0, 80, 24);
        press(d, s, KeyCode::Home);
        for _ in 0..50 {
            let mut buf = Buffer::empty(area);
            d.render(&mut buf, area, &theme, &mut HitMap::default(), &s.ctx());
            let selected: String = (0..area.height)
                .flat_map(|y| (0..area.width).map(move |x| (x, y)))
                .filter(|&at| buf[at].bg == theme.selection_bg)
                .map(|at| buf[at].symbol())
                .collect();
            if selected.split_whitespace().any(|w| w.trim_end_matches('/') == name) {
                return;
            }
            press(d, s, KeyCode::Down);
        }
        panic!("{name} is not listed");
    }

    fn added(paths: &[PathBuf], replace: bool) -> Outcome {
        let locations = paths.iter().cloned().map(Location::File).collect();
        Outcome::Run(vec![Action::AddLocations { locations, replace }])
    }

    #[test]
    fn each_mode_filters_and_lists_folders_first_in_natural_order() {
        let dir = tree();
        let folders = ["..", ".hidden", "B2", "b10"];
        let with = |files: &[&str]| folders.iter().chain(files).map(|s| s.to_string()).collect::<Vec<_>>();
        let media = with(&[".dot.ogg", "2.MP3", "10.mp3", "list.m3u"]);
        assert_eq!(names(Mode::OpenFiles, dir.path()), media);
        assert_eq!(names(Mode::AddFiles, dir.path()), media);
        assert_eq!(names(Mode::AddFolder, dir.path()), with(&[]));
        assert_eq!(names(Mode::Folders, dir.path()), with(&[]));
        assert_eq!(names(Mode::LoadPlaylist, dir.path()), with(&["list.m3u"]));
        assert_eq!(names(Mode::ImportPresets, dir.path()), with(&["x.eqf"]));
    }

    #[test]
    fn listings_are_capped() {
        let dir = tree();
        let (items, cut) = read_folder(dir.path(), Mode::OpenFiles, 3).unwrap();
        assert!(cut && items.len() == 3);
        assert!(!read_folder(dir.path(), Mode::OpenFiles, 7).unwrap().1);
    }

    #[test]
    fn enters_folders_and_returns_to_the_parent() {
        let dir = tree();
        let s = State::new(dir.path());
        let mut d = open(DialogKind::AddFiles, &s);
        highlight(&mut d, &s, "B2");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("song.flac"));
        press(&mut d, &s, KeyCode::Backspace);
        assert!(screen(&mut d, &s).contains("10.mp3"));
        // The folder just left stays highlighted.
        press(&mut d, &s, KeyCode::Enter);
        assert!(screen(&mut d, &s).contains("song.flac"));
        press(&mut d, &s, KeyCode::Left);
        highlight(&mut d, &s, "B2");
        press(&mut d, &s, KeyCode::Enter);
        highlight(&mut d, &s, "..");
        press(&mut d, &s, KeyCode::Enter);
        assert!(screen(&mut d, &s).contains("10.mp3"));
    }

    #[test]
    fn enter_on_a_file_returns_it_for_each_mode() {
        let dir = tree();
        let s = State::new(dir.path());
        let song = dir.path().join("10.mp3");
        for (kind, replace) in [(DialogKind::OpenFiles, true), (DialogKind::AddFiles, false)] {
            let mut d = open(kind, &s);
            highlight(&mut d, &s, "10.mp3");
            assert_eq!(press(&mut d, &s, KeyCode::Enter), added(std::slice::from_ref(&song), replace));
        }
        let mut d = open(DialogKind::LoadPlaylist, &s);
        highlight(&mut d, &s, "list.m3u");
        let load = Outcome::Run(vec![Action::LoadPlaylistFile(dir.path().join("list.m3u"))]);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), load);
    }

    #[test]
    fn marks_several_entries() {
        let dir = tree();
        let s = State::new(dir.path());
        let mut d = open(DialogKind::AddFiles, &s);
        highlight(&mut d, &s, "2.MP3");
        press(&mut d, &s, KeyCode::Char(' '));
        press(&mut d, &s, KeyCode::Char(' '));
        press(&mut d, &s, KeyCode::Char(' '));
        press(&mut d, &s, KeyCode::Up);
        press(&mut d, &s, KeyCode::Char(' '));
        assert!(screen(&mut d, &s).contains("(2 marked)"));
        let marked = [dir.path().join("2.MP3"), dir.path().join("list.m3u")];
        assert_eq!(press(&mut d, &s, KeyCode::Enter), added(&marked, false));
        assert_eq!(chord(&mut d, &s, KeyCode::Enter, KeyModifiers::CONTROL), added(&marked, false));
    }

    #[test]
    fn takes_folders_whole() {
        let dir = tree();
        let s = State::new(dir.path());
        let here = [dir.path().to_path_buf()];
        let mut d = open(DialogKind::AddFolder, &s);
        assert_eq!(press(&mut d, &s, KeyCode::Char('a')), added(&here, false));
        assert_eq!(chord(&mut d, &s, KeyCode::Enter, KeyModifiers::CONTROL), added(&here, false));
        highlight(&mut d, &s, "b10");
        press(&mut d, &s, KeyCode::Char(' '));
        assert_eq!(press(&mut d, &s, KeyCode::Char('a')), added(&[dir.path().join("b10")], false));
        assert!(screen(&mut d, &s).contains("Enter add  Right open  Space mark  A this folder  Esc close"));

        let mut d = open(DialogKind::OpenFiles, &s);
        assert_eq!(press(&mut d, &s, KeyCode::Char('a')), added(&here, true));
        // In the other modes `a` is only a letter to jump with.
        let mut d = open(DialogKind::AddFiles, &s);
        assert_eq!(press(&mut d, &s, KeyCode::Char('a')), Outcome::Stay);
        assert_eq!(chord(&mut d, &s, KeyCode::Enter, KeyModifiers::CONTROL), added(&here, false));
        let mut d = open(DialogKind::LoadPlaylist, &s);
        assert_eq!(chord(&mut d, &s, KeyCode::Enter, KeyModifiers::CONTROL), Outcome::Stay);
    }

    #[test]
    fn enter_adds_a_folder_and_right_goes_into_it() {
        let dir = tree();
        let s = State::new(dir.path());
        let (b2, b10) = (dir.path().join("B2"), dir.path().join("b10"));
        let mut d = open(DialogKind::AddFolder, &s);
        highlight(&mut d, &s, "B2");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), added(std::slice::from_ref(&b2), false));
        // With folders marked, Enter adds those and not the highlighted one.
        press(&mut d, &s, KeyCode::Char(' '));
        press(&mut d, &s, KeyCode::Char(' '));
        highlight(&mut d, &s, ".hidden");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), added(&[b2.clone(), b10], false));

        let mut d = open(DialogKind::AddFolder, &s);
        highlight(&mut d, &s, "B2");
        assert_eq!(press(&mut d, &s, KeyCode::Right), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("inner"));
        highlight(&mut d, &s, "inner");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), added(&[b2.join("inner")], false));
        // `..` is a place to go for both keys, and never a folder to add.
        highlight(&mut d, &s, "..");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("b10"));
        highlight(&mut d, &s, "B2");
        press(&mut d, &s, KeyCode::Right);
        highlight(&mut d, &s, "..");
        assert_eq!(press(&mut d, &s, KeyCode::Right), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("b10"));
        // A double click goes into a folder here as well.
        assert_eq!(d.click_row(2, true, &s.ctx()), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("inner"));
    }

    #[test]
    fn right_goes_into_a_folder_and_leaves_a_file_alone() {
        let dir = tree();
        let s = State::new(dir.path());
        let mut d = open(DialogKind::AddFiles, &s);
        highlight(&mut d, &s, "10.mp3");
        assert_eq!(press(&mut d, &s, KeyCode::Right), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("10.mp3"));
        highlight(&mut d, &s, "B2");
        assert_eq!(press(&mut d, &s, KeyCode::Right), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("song.flac"));
    }

    #[test]
    fn a_letter_jumps_to_the_next_entry_starting_with_it() {
        let dir = tree();
        let mut b = Browser::new(Mode::AddFiles, dir.path());
        let at = |b: &Browser| b.items[b.list.selected(b.items.len()).unwrap()].name.clone();
        for expected in ["B2", "b10", "B2"] {
            b.key(key(KeyCode::Char('b')));
            assert_eq!(at(&b), expected);
        }
        b.key(key(KeyCode::Char('L')));
        assert_eq!(at(&b), "list.m3u");
        b.key(key(KeyCode::Char('q')));
        assert_eq!(at(&b), "list.m3u");
    }

    #[test]
    fn clicks_select_and_double_clicks_open() {
        let dir = tree();
        let s = State::new(dir.path());
        let mut d = open(DialogKind::AddFiles, &s);
        assert!(has_row(&draw(&mut d, &s, 80, 24).1, 5));
        assert_eq!(d.click_row(5, false, &s.ctx()), Outcome::Stay);
        assert_eq!(d.click_row(5, true, &s.ctx()), added(&[dir.path().join("2.MP3")], false));
        assert_eq!(d.click_row(2, true, &s.ctx()), Outcome::Stay);
        assert!(screen(&mut d, &s).contains("song.flac"));
        assert_eq!(d.click_row(999, true, &s.ctx()), Outcome::Stay);
    }

    #[test]
    fn a_vanished_folder_shows_an_error_and_allows_going_back() {
        let dir = tree();
        let s = State::new(dir.path());
        let mut d = open(DialogKind::AddFiles, &s);
        highlight(&mut d, &s, "b10");
        fs::remove_dir(dir.path().join("b10")).unwrap();
        press(&mut d, &s, KeyCode::Enter);
        assert!(screen(&mut d, &s).contains("Cannot read this folder"));
        draw(&mut d, &s, 20, 5);
        press(&mut d, &s, KeyCode::Enter);
        let text = screen(&mut d, &s);
        assert!(text.contains("10.mp3") && !text.contains("Cannot read"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_without_permission_shows_an_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tree();
        let locked = dir.path().join("b10");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0)).unwrap();
        // Permissions do not stop a privileged user.
        if fs::read_dir(&locked).is_err() {
            let b = Browser::new(Mode::AddFiles, &locked);
            assert!(b.error.is_some());
            assert_eq!(b.items.len(), 1);
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_missing_start_folder_falls_back_to_the_current_one() {
        let dir = tempfile::tempdir().unwrap();
        let b = Browser::new(Mode::AddFiles, &dir.path().join("gone"));
        assert_eq!(b.folder(), Some(std::env::current_dir().unwrap().as_path()));
        assert!(b.error.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn the_parent_of_a_drive_root_lists_the_drives() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().ancestors().last().unwrap().to_path_buf();
        let mut b = Browser::new(Mode::AddFolder, &root);
        assert_eq!(b.items[0].name, "..");
        b.key(key(KeyCode::Backspace));
        assert_eq!(b.folder(), None);
        assert!(b.items.iter().all(|i| i.kind == Kind::Folder && i.path.parent().is_none()));
        let here = b.list.selected(b.items.len()).unwrap();
        assert!(b.items[here].path.as_os_str().eq_ignore_ascii_case(root.as_os_str()));
        // There is nothing above the drives, and no folder to take or mark.
        b.key(key(KeyCode::Backspace));
        assert_eq!(b.key(key(KeyCode::Char('a'))), None);
        b.key(key(KeyCode::Char(' ')));
        assert!(b.marked.is_empty());
        // Enter goes into a drive and does not add it.
        b.list.select(here);
        assert_eq!(b.key(key(KeyCode::Enter)), None);
        assert!(b.folder().is_some());
    }

    #[cfg(not(windows))]
    #[test]
    fn the_root_has_no_parent() {
        let mut b = Browser::new(Mode::AddFolder, Path::new("/"));
        assert!(b.items.iter().all(|i| i.kind != Kind::Parent));
        b.key(key(KeyCode::Backspace));
        assert_eq!(b.folder(), Some(Path::new("/")));
    }
}
