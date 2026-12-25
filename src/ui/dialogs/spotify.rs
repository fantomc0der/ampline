//! The Spotify playlists dialog: signing in with the user's client id, then picking a
//! playlist of the account to replace the playlist with.
//!
//! It draws whatever [`Stage`] the application has at that moment, which can change
//! between any two events, so it keeps only what the user did: the text of its two
//! fields and the highlighted row.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::chrome;
use super::list::List;
use super::text::TextField;
use super::{DialogContext, Outcome, View};
use crate::spotify::{PlaylistSummary, REDIRECT_ADDRESS, Stage, is_client_id};
use crate::ui::action::Action;
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;
use crate::ui::widgets;

const TITLE: &str = "Spotify playlists";
const SIGN_OUT: &str = "Sign out of Spotify";
const NO_PLAYLISTS: &str = "This account has no playlists.";
const BAD_ID: &str = "A Client ID is 32 characters, 0-9 a-f.";
const ID_LABEL: &str = "Client ID of your Spotify app:";
/// Cells a row of the list needs before it names the owner of a playlist.
const OWNER_WIDTH: usize = 50;
/// Cells the long form of the setup steps needs.
const STEPS_WIDTH: u16 = 58;

/// One row of the list of playlists.
#[derive(Clone, Copy)]
enum Row {
    /// The playlist at this position in the stage's list.
    Playlist(usize),
    /// Says that the account has no playlists.
    Empty,
    SignOut,
}

pub(super) struct SpotifyPlaylists {
    client_id: TextField,
    /// Whether the user has edited the client id, and whether a saved one was filled in.
    typed: bool,
    filled: bool,
    /// The dialog's own complaint about the client id.
    bad_id: bool,
    filter: TextField,
    list: List,
}

impl SpotifyPlaylists {
    pub fn new() -> SpotifyPlaylists {
        SpotifyPlaylists {
            client_id: TextField::new(),
            typed: false,
            filled: false,
            bad_id: false,
            filter: TextField::new(),
            list: List::new(),
        }
    }

    /// Takes in a change of stage: a saved client id goes into an untouched field, and
    /// a signed-out account leaves no filter or highlight behind.
    fn sync(&mut self, stage: &Stage) {
        let Stage::SignedOut { client_id, .. } = stage else { return };
        self.filter = TextField::new();
        self.list = List::new();
        if let Some(id) = client_id
            && !self.typed
            && !self.filled
        {
            self.client_id.paste(id);
            self.filled = true;
        }
    }

    /// The rows that match the filter.
    fn rows(&self, playlists: &[PlaylistSummary]) -> Vec<Row> {
        let query = self.filter.text().to_lowercase();
        let found = |text: &str| text.to_lowercase().contains(&query);
        let mut rows: Vec<Row> = playlists
            .iter()
            .enumerate()
            .filter(|(_, p)| found(&p.name) || p.owner.as_deref().is_some_and(found))
            .map(|(i, _)| Row::Playlist(i))
            .collect();
        if playlists.is_empty() && query.is_empty() {
            rows.push(Row::Empty);
        }
        if found(SIGN_OUT) {
            rows.push(Row::SignOut);
        }
        rows
    }

    fn edit_id(&mut self, edit: impl FnOnce(&mut TextField)) {
        let before = self.client_id.text().to_string();
        edit(&mut self.client_id);
        if self.client_id.text() != before {
            self.typed = true;
            self.bad_id = false;
        }
    }

    /// Runs an edit of the filter; a changed filter moves the highlight to the first row.
    fn edit_filter(&mut self, edit: impl FnOnce(&mut TextField)) {
        let before = self.filter.text().to_string();
        edit(&mut self.filter);
        if self.filter.text() != before {
            self.list.select(0);
        }
    }

    fn sign_in(&mut self) -> Outcome {
        let id = self.client_id.text().trim().to_lowercase();
        self.bad_id = !is_client_id(&id);
        if self.bad_id {
            Outcome::Stay
        } else {
            Outcome::RunAndStay(vec![Action::SpotifySignIn(id)])
        }
    }

    fn list_key(&mut self, key: KeyEvent, playlists: &[PlaylistSummary]) -> Outcome {
        let rows = self.rows(playlists);
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Enter => {
                let selected = self.list.selected(rows.len()).map(|i| rows[i]);
                return selected.map_or(Outcome::Stay, |row| activate(row, playlists));
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                self.list.key(key.code, rows.len());
            }
            KeyCode::Home | KeyCode::End if self.filter.text().is_empty() => {
                self.list.key(key.code, rows.len());
            }
            _ => self.edit_filter(|filter| {
                filter.key(key);
            }),
        }
        Outcome::Stay
    }

    fn render_sign_in(
        &mut self,
        buf: &mut Buffer,
        body: Rect,
        theme: &Theme,
        client_id: Option<&str>,
        error: Option<&str>,
    ) {
        let base = theme.base();
        let dim = theme.dim();
        let redirect = format!("   {REDIRECT_ADDRESS}");
        let mut after: &[&str] = &[];
        let above: Vec<(&str, Style)> = if client_id.is_some() && body.height >= 7 {
            after = &["", "Enter opens your web browser."];
            vec![("Ampline is not signed in to Spotify.", base), ("", base), (ID_LABEL, dim)]
        } else if client_id.is_none() && body.height >= 11 && body.width >= STEPS_WIDTH {
            [
                "Spotify asks each user to register an app of their own, once.",
                "It is free, but the account needs Spotify Premium.",
                "",
                "1. Open developer.spotify.com/dashboard and create an app.",
                "2. Give it any name, and this redirect URI exactly:",
                &redirect,
                "3. Agree to Spotify's terms and save.",
                "4. Copy the app's Client ID and paste it here:",
                "",
            ]
            .map(|line| (line, base))
            .to_vec()
        } else if client_id.is_none() && body.height >= 8 {
            [
                "1. Create an app (needs Premium) at",
                "   developer.spotify.com/dashboard",
                "2. Redirect URI, exactly:",
                &redirect,
                "3. Agree to the terms and save.",
                "4. Paste the app's Client ID:",
            ]
            .map(|line| (line, base))
            .to_vec()
        } else if body.height >= 3 {
            vec![(ID_LABEL, dim)]
        } else {
            Vec::new()
        };

        let mut row = 0;
        for (line, style) in above {
            chrome::text(buf, chrome::line(body, row), line, style);
            row += 1;
        }
        self.client_id.render(buf, chrome::line(body, row), theme, true);
        row += 1;
        for line in after {
            chrome::text(buf, chrome::line(body, row), line, base);
            row += 1;
        }
        if let Some(error) = if self.bad_id { Some(BAD_ID) } else { error } {
            paragraph(buf, chrome::below(body, row), error, chrome::warn(theme));
        }
    }

    fn render_list(
        &mut self,
        buf: &mut Buffer,
        body: Rect,
        theme: &Theme,
        hits: &mut HitMap,
        playlists: &[PlaylistSummary],
    ) {
        self.filter.render(buf, chrome::line(body, 0), theme, true);
        let area = chrome::below(body, 1);
        let rows = self.rows(playlists);
        if rows.is_empty() {
            chrome::text(buf, chrome::line(area, 0), "No matches.", theme.dim());
        }
        let width = area.width as usize;
        self.list.render(buf, area, theme, hits, rows.len(), |i| match rows[i] {
            Row::Playlist(at) => (label(&playlists[at], width), theme.base()),
            Row::Empty => (NO_PLAYLISTS.to_string(), theme.dim()),
            Row::SignOut => (SIGN_OUT.to_string(), theme.dim()),
        });
    }
}

fn activate(row: Row, playlists: &[PlaylistSummary]) -> Outcome {
    match row {
        Row::Playlist(at) => {
            let PlaylistSummary { id, name, .. } = playlists[at].clone();
            Outcome::RunAndStay(vec![Action::SpotifyImport { id, name }])
        }
        Row::Empty => Outcome::Stay,
        Row::SignOut => Outcome::RunAndStay(vec![Action::SpotifySignOut]),
    }
}

/// The text of a playlist's row in a list `width` cells wide: the name, the owner when
/// there is room, and the track count at the right with a blank cell after it.
fn label(playlist: &PlaylistSummary, width: usize) -> String {
    let mut left = playlist.name.clone();
    if let Some(owner) = &playlist.owner
        && width >= OWNER_WIDTH
    {
        left.push_str("  by ");
        left.push_str(owner);
    }
    let Some(count) = playlist.tracks.map(|n| n.to_string()) else { return left };
    // A blank cell on each side of the count.
    let Some(room) = width.checked_sub(count.len() + 2) else { return left };
    let left = widgets::pad(&widgets::fit_ellipsis(&left, room), room);
    format!("{left} {count} ")
}

/// Writes text broken at spaces over the rows of an area. A word longer than a row is
/// cut, and so is the last row when the text does not fit.
fn paragraph(buf: &mut Buffer, area: Rect, content: &str, style: Style) {
    let width = area.width as usize;
    let height = area.height as usize;
    let mut lines: Vec<String> = Vec::new();
    for word in content.split_whitespace() {
        let full = lines.len() >= height;
        match lines.last_mut() {
            Some(line) if full || widgets::width(line) + 1 + widgets::width(word) <= width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    for (n, line) in lines.iter().take(height).enumerate() {
        chrome::text(buf, chrome::line(area, n as u16), line, style);
    }
}

fn plain_rows(buf: &mut Buffer, body: Rect, theme: &Theme, lines: &[&str]) {
    for (n, line) in lines.iter().enumerate() {
        chrome::text(buf, chrome::line(body, n as u16), line, theme.base());
    }
}

impl View for SpotifyPlaylists {
    fn key(&mut self, key: KeyEvent, ctx: &DialogContext) -> Outcome {
        self.sync(ctx.spotify);
        match ctx.spotify {
            Stage::Idle | Stage::LoadingPlaylists | Stage::WaitingForBrowser { .. } | Stage::LoadingTracks { .. } => {
                if key.code == KeyCode::Esc {
                    Outcome::Run(vec![Action::SpotifyCancel])
                } else {
                    Outcome::Stay
                }
            }
            Stage::SignedOut { .. } => match key.code {
                KeyCode::Esc => Outcome::Close,
                KeyCode::Enter => self.sign_in(),
                _ => {
                    self.edit_id(|field| {
                        field.key(key);
                    });
                    Outcome::Stay
                }
            },
            Stage::Playlists(playlists) => self.list_key(key, playlists),
            Stage::Failed(_) => match key.code {
                KeyCode::Esc => Outcome::Close,
                KeyCode::Enter => Outcome::RunAndStay(vec![Action::SpotifyRetry]),
                _ => Outcome::Stay,
            },
        }
    }

    fn paste(&mut self, text: &str, ctx: &DialogContext) {
        self.sync(ctx.spotify);
        match ctx.spotify {
            Stage::SignedOut { .. } => self.edit_id(|field| field.paste(text)),
            Stage::Playlists(_) => self.edit_filter(|filter| filter.paste(text)),
            _ => {}
        }
    }

    fn click(&mut self, index: usize, double: bool, ctx: &DialogContext) -> Outcome {
        self.sync(ctx.spotify);
        let Stage::Playlists(playlists) = ctx.spotify else { return Outcome::Stay };
        let Some(&row) = self.rows(playlists).get(index) else { return Outcome::Stay };
        self.list.select(index);
        if double { activate(row, playlists) } else { Outcome::Stay }
    }

    fn scroll(&mut self, delta: isize, ctx: &DialogContext) {
        self.sync(ctx.spotify);
        if let Stage::Playlists(playlists) = ctx.spotify {
            let len = self.rows(playlists).len();
            self.list.move_by(delta, len);
        }
    }

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, ctx: &DialogContext) {
        self.sync(ctx.spotify);
        let hint = match ctx.spotify {
            Stage::Idle | Stage::LoadingPlaylists | Stage::WaitingForBrowser { .. } | Stage::LoadingTracks { .. } => {
                "Esc cancel"
            }
            Stage::SignedOut { .. } => "Enter sign in  Esc close",
            Stage::Playlists(_) => "Enter replace playlist  Esc close",
            Stage::Failed(_) => "Enter try again  Esc close",
        };
        let body = chrome::open(buf, screen, theme, hits, chrome::LARGE, TITLE, hint);
        match ctx.spotify {
            Stage::Idle | Stage::LoadingPlaylists => plain_rows(buf, body, theme, &["Loading your playlists…"]),
            Stage::SignedOut { client_id, error } => {
                self.render_sign_in(buf, body, theme, client_id.as_deref(), error.as_deref());
            }
            Stage::WaitingForBrowser { address } => {
                let lines = [
                    "Sign in with the page in your browser.",
                    "",
                    "If no page opened, go to:",
                    address,
                    "",
                    "Waiting for the browser…",
                ];
                plain_rows(buf, body, theme, &lines);
            }
            Stage::Playlists(playlists) => self.render_list(buf, body, theme, hits, playlists),
            Stage::LoadingTracks { name, done, total } => {
                let count = match total {
                    Some(total) => format!("{done} of {total} tracks"),
                    None => format!("{done} tracks"),
                };
                plain_rows(buf, body, theme, &[&format!("Loading {name}"), &count]);
            }
            Stage::Failed(message) => paragraph(buf, body, message, chrome::warn(theme)),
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
    use crate::ui::hit::Target;

    const ID: &str = "3f9a1c0be27d4458a6c1f09d73e5b812";

    fn state(stage: Stage) -> State {
        let mut s = State::new(Path::new("."));
        s.spotify = stage;
        s
    }

    fn open(s: &State) -> Dialog {
        Dialog::open(DialogKind::SpotifyPlaylists, &s.ctx())
    }

    fn signed_out(client_id: Option<&str>, error: Option<&str>) -> Stage {
        Stage::SignedOut { client_id: client_id.map(str::to_string), error: error.map(str::to_string) }
    }

    fn playlist(id: &str, name: &str, owner: Option<&str>, tracks: Option<usize>) -> PlaylistSummary {
        PlaylistSummary { id: id.into(), name: name.into(), owner: owner.map(str::to_string), tracks }
    }

    fn mixes() -> Vec<PlaylistSummary> {
        vec![
            playlist("liked", "Liked Songs", None, Some(512)),
            playlist("a1", "Morning Coffee", Some("Harbor Radio"), Some(48)),
            playlist("b2", "Night Drive", None, None),
        ]
    }

    fn listed() -> State {
        state(Stage::Playlists(mixes()))
    }

    fn import(id: &str, name: &str) -> Outcome {
        Outcome::RunAndStay(vec![Action::SpotifyImport { id: id.into(), name: name.into() }])
    }

    fn sign_out() -> Outcome {
        Outcome::RunAndStay(vec![Action::SpotifySignOut])
    }

    fn sent(id: &str) -> Outcome {
        Outcome::RunAndStay(vec![Action::SpotifySignIn(id.into())])
    }

    fn text_at(d: &mut Dialog, s: &State, w: u16, h: u16) -> String {
        draw(d, s, w, h).0.join("\n")
    }

    #[test]
    fn every_stage_draws_its_text_and_hint() {
        let loading = |total| Stage::LoadingTracks { name: "Night Drive".into(), done: 100, total };
        let waiting = Stage::WaitingForBrowser { address: "http://127.0.0.1:8898/go".into() };
        let cases: [(Stage, &[&str]); 7] = [
            (Stage::Idle, &["Loading your playlists…", "Esc cancel"]),
            (Stage::LoadingPlaylists, &["Loading your playlists…", "Esc cancel"]),
            (
                waiting,
                &[
                    "Sign in with the page in your browser.",
                    "If no page opened, go to:",
                    "http://127.0.0.1:8898/go",
                    "Waiting for the browser…",
                    "Esc cancel",
                ],
            ),
            (loading(Some(230)), &["Loading Night Drive", "100 of 230 tracks", "Esc cancel"]),
            (loading(None), &["100 tracks"]),
            (Stage::Failed("No connection to Spotify".into()), &["No connection to Spotify", "Enter try again"]),
            (signed_out(None, None), &["Enter sign in  Esc close"]),
        ];
        for (stage, expected) in cases {
            let s = state(stage);
            let text = screen(&mut open(&s), &s);
            assert!(text.contains("SPOTIFY PLAYLISTS"), "{text}");
            for part in expected {
                assert!(text.contains(part), "{part}: {text}");
            }
        }
    }

    #[test]
    fn the_steps_take_the_form_that_fits() {
        let s = state(signed_out(None, None));
        let mut d = open(&s);
        let long = screen(&mut d, &s);
        for line in [
            "register an app of their own, once.",
            "1. Open developer.spotify.com/dashboard and create an app.",
            REDIRECT_ADDRESS,
            "3. Agree to Spotify's terms and save.",
            "4. Copy the app's Client ID and paste it here:",
        ] {
            assert!(long.contains(line), "{long}");
        }
        let compact = text_at(&mut d, &s, 44, 12);
        for line in [
            "1. Create an app (needs Premium) at",
            "developer.spotify.com/dashboard",
            REDIRECT_ADDRESS,
            "3. Agree to the terms and save.",
            "4. Paste the app's Client ID:",
        ] {
            assert!(compact.contains(line), "{compact}");
        }
        assert!(text_at(&mut d, &s, 44, 40).contains("4. Paste the app's Client ID:"));
        let small = text_at(&mut d, &s, 20, 5);
        assert!(small.contains("Client ID of your") && !small.contains("1."), "{small}");
        for (w, h) in [(1, 1), (20, 2), (20, 3), (20, 4), (0, 0)] {
            let (_, hits) = draw(&mut d, &s, w, h);
            assert_eq!(hits.area_of(Target::Dialog).is_some(), w > 0 && h > 0, "{w}x{h}");
        }
    }

    #[test]
    fn a_malformed_id_is_refused_until_edited() {
        let s = state(signed_out(None, None));
        let mut d = open(&s);
        type_text(&mut d, &s, "abc");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert!(screen(&mut d, &s).contains(BAD_ID));
        let narrow = text_at(&mut d, &s, 44, 12);
        assert!(narrow.contains("A Client ID is 32 characters, 0-9") && narrow.contains("a-f."), "{narrow}");
        assert!(text_at(&mut d, &s, 20, 5).contains("A Client ID"));
        press(&mut d, &s, KeyCode::Left);
        assert!(screen(&mut d, &s).contains(BAD_ID));
        press(&mut d, &s, KeyCode::Backspace);
        assert!(!screen(&mut d, &s).contains(BAD_ID));
    }

    #[test]
    fn a_valid_id_is_sent_trimmed_and_in_lower_case() {
        let s = state(signed_out(None, None));
        let mut d = open(&s);
        d.handle_paste(&format!("  {}\n", ID.to_uppercase()), &s.ctx());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sent(ID));
        assert_eq!(press(&mut d, &s, KeyCode::Esc), Outcome::Close);
    }

    #[test]
    fn a_saved_id_is_filled_in_once_and_the_users_text_wins() {
        let mut s = state(Stage::Idle);
        let mut d = open(&s);
        screen(&mut d, &s);
        s.spotify = signed_out(Some(ID), Some("Spotify refused the sign-in"));
        let text = screen(&mut d, &s);
        for part in ["Ampline is not signed in to Spotify.", ID, "Enter opens your web browser.", "refused the sign-in"] {
            assert!(text.contains(part), "{text}");
        }
        press(&mut d, &s, KeyCode::Backspace);
        screen(&mut d, &s);
        s.spotify = Stage::LoadingPlaylists;
        screen(&mut d, &s);
        s.spotify = signed_out(Some(ID), None);
        assert!(!screen(&mut d, &s).contains(ID));
        press(&mut d, &s, KeyCode::Char('2'));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sent(ID));

        let blank = state(signed_out(None, None));
        let mut d = open(&blank);
        type_text(&mut d, &blank, "ff");
        assert!(!screen(&mut d, &s).contains(ID));

        // A key that comes before the first draw acts on the filled field.
        let mut d = open(&s);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sent(ID));
    }

    #[test]
    fn escape_cancels_work_in_progress_and_closes_otherwise() {
        let cancel = Outcome::Run(vec![Action::SpotifyCancel]);
        let busy = [
            Stage::Idle,
            Stage::LoadingPlaylists,
            Stage::WaitingForBrowser { address: "x".into() },
            Stage::LoadingTracks { name: "n".into(), done: 0, total: None },
        ];
        for stage in busy {
            let s = state(stage);
            let mut d = open(&s);
            for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Char('a')] {
                assert_eq!(press(&mut d, &s, code), Outcome::Stay);
            }
            d.scroll(1, &s.ctx());
            assert_eq!(d.click_row(0, true, &s.ctx()), Outcome::Stay);
            assert_eq!(press(&mut d, &s, KeyCode::Esc), cancel);
        }
        for stage in [signed_out(None, None), Stage::Playlists(mixes()), Stage::Failed("x".into())] {
            let s = state(stage);
            assert_eq!(press(&mut open(&s), &s, KeyCode::Esc), Outcome::Close);
        }
    }

    #[test]
    fn enter_tries_again_after_a_failure() {
        let s = state(Stage::Failed("word ".repeat(400) + &"x".repeat(200)));
        let mut d = open(&s);
        let (lines, _) = draw(&mut d, &s, 44, 12);
        assert!(lines.iter().filter(|l| l.contains("word word")).count() > 5, "{lines:?}");
        assert!(lines.join("\n").contains('…'));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::RunAndStay(vec![Action::SpotifyRetry]));
    }

    #[test]
    fn the_list_shows_names_owners_and_counts() {
        let s = listed();
        let mut d = open(&s);
        let text = screen(&mut d, &s);
        for part in ["Liked Songs", "512 ", "Morning Coffee  by Harbor Radio", "48 ", "Night Drive", SIGN_OUT] {
            assert!(text.contains(part), "{text}");
        }
        assert!(text.contains("Enter replace playlist  Esc close"));
        let narrow = text_at(&mut d, &s, 44, 12);
        assert!(narrow.contains("Morning Coffee") && !narrow.contains("Harbor"), "{narrow}");
    }

    #[test]
    fn enter_and_clicks_import_or_sign_out() {
        let s = listed();
        let mut d = open(&s);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("liked", "Liked Songs"));
        press(&mut d, &s, KeyCode::Down);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("a1", "Morning Coffee"));
        press(&mut d, &s, KeyCode::End);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sign_out());
        press(&mut d, &s, KeyCode::Home);
        d.scroll(2, &s.ctx());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("b2", "Night Drive"));
        assert_eq!(d.click_row(1, false, &s.ctx()), Outcome::Stay);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("a1", "Morning Coffee"));
        assert_eq!(d.click_row(2, true, &s.ctx()), import("b2", "Night Drive"));
        assert_eq!(d.click_row(3, true, &s.ctx()), sign_out());
        assert_eq!(d.click_row(4, true, &s.ctx()), Outcome::Stay);
    }

    #[test]
    fn the_filter_matches_names_and_owners_and_the_sign_out_row() {
        let s = listed();
        let mut d = open(&s);
        press(&mut d, &s, KeyCode::Down);
        type_text(&mut d, &s, "NIGHT");
        let text = screen(&mut d, &s);
        assert!(text.contains("Night Drive") && !text.contains("Coffee") && !text.contains(SIGN_OUT), "{text}");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("b2", "Night Drive"));

        // Home goes to the filter while it has text.
        press(&mut d, &s, KeyCode::Home);
        press(&mut d, &s, KeyCode::Delete);
        assert!(screen(&mut d, &s).contains("IGHT"));
        chord(&mut d, &s, KeyCode::Char('u'), ratatui::crossterm::event::KeyModifiers::CONTROL);

        d.handle_paste("harbor", &s.ctx());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("a1", "Morning Coffee"));
        chord(&mut d, &s, KeyCode::Char('u'), ratatui::crossterm::event::KeyModifiers::CONTROL);
        type_text(&mut d, &s, "sign out");
        assert!(!screen(&mut d, &s).contains("No matches."));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sign_out());
        type_text(&mut d, &s, "zzz");
        let text = screen(&mut d, &s);
        assert!(text.contains("No matches.") && !text.contains(SIGN_OUT), "{text}");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert_eq!(d.click_row(0, true, &s.ctx()), Outcome::Stay);
    }

    #[test]
    fn an_empty_account_signs_out_only_from_its_row() {
        let s = state(Stage::Playlists(Vec::new()));
        let mut d = open(&s);
        let (lines, _) = draw(&mut d, &s, 80, 24);
        let at = |part: &str| lines.iter().position(|l| l.contains(part)).unwrap();
        assert!(at(NO_PLAYLISTS) < at(SIGN_OUT));
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        assert_eq!(d.click_row(0, true, &s.ctx()), Outcome::Stay);
        press(&mut d, &s, KeyCode::Down);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sign_out());
    }

    #[test]
    fn signing_out_leaves_no_filter_behind() {
        let mut s = listed();
        let mut d = open(&s);
        type_text(&mut d, &s, "night");
        s.spotify = signed_out(Some(ID), None);
        screen(&mut d, &s);
        s.spotify = Stage::Playlists(mixes());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("liked", "Liked Songs"));
    }

    #[test]
    fn survives_a_list_that_changes() {
        let mut s = listed();
        let mut d = open(&s);
        press(&mut d, &s, KeyCode::End);
        screen(&mut d, &s);
        s.spotify = Stage::Playlists(vec![playlist("c3", "Only One", None, Some(1))]);
        let text = screen(&mut d, &s);
        assert!(!text.contains("Night Drive"), "{text}");
        assert_eq!(press(&mut d, &s, KeyCode::Enter), sign_out());
        assert_eq!(d.click_row(3, true, &s.ctx()), Outcome::Stay);
        press(&mut d, &s, KeyCode::Up);
        assert_eq!(press(&mut d, &s, KeyCode::Enter), import("c3", "Only One"));
        s.spotify = Stage::Playlists(Vec::new());
        assert_eq!(press(&mut d, &s, KeyCode::Enter), Outcome::Stay);
        draw(&mut d, &s, 20, 5);
    }

    #[test]
    fn odd_names_never_run_into_the_count() {
        let s = state(Stage::Playlists(vec![
            playlist("1", &"a".repeat(5000), Some(&"o".repeat(5000)), Some(77)),
            playlist("2", &"日本語👩‍👩‍👧".repeat(500), None, Some(8)),
            playlist("3", "", None, Some(3)),
        ]));
        let mut d = open(&s);
        for (w, h) in [(80, 24), (44, 12), (20, 5), (1, 1)] {
            let (lines, hits) = draw(&mut d, &s, w, h);
            let Some(row) = hits.area_of(Target::DialogRow(0)) else { continue };
            let line: Vec<char> = lines[row.y as usize].chars().collect();
            let inside: String = line[row.x as usize..row.right() as usize].iter().collect();
            assert!(inside.ends_with("… 77 "), "{w}x{h}: {inside:?}");
        }
        let text = screen(&mut d, &s);
        assert!(text.contains("… 8 ") || text.contains("…  8 "), "{text}");
        for stage in [
            Stage::LoadingTracks { name: "日".repeat(5000), done: usize::MAX, total: Some(usize::MAX) },
            Stage::WaitingForBrowser { address: "x".repeat(5000) },
            signed_out(Some(&"f".repeat(5000)), Some(&"e ".repeat(5000))),
        ] {
            let s = state(stage);
            let mut d = open(&s);
            for (w, h) in [(80, 24), (44, 12), (20, 5), (1, 1)] {
                draw(&mut d, &s, w, h);
            }
        }
    }
}
