//! The application: owns the player and the screen state, turns terminal events into
//! [`Action`]s, carries them out and draws the panes.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use ratatui::DefaultTerminal;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode,
    KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::crossterm::{execute, queue};
use ratatui::layout::Rect;

use super::action::{Action, DialogKind, HelpRow, MenuKind};
use super::dialogs::{Dialog, DialogContext, Outcome};
use super::eq_pane::{self, EqView};
use super::hit::{HitMap, Target};
use super::layout::{Layout, Pane};
use super::main_pane::{self, MainView, Status, VisData};
use super::playlist_pane::{self, PlaylistView};
use super::theme::{self, Theme};
use super::{closing, keymap, widgets};
use crate::audio::engine::{Engine, OutputKind};
use crate::cli::Args;
use crate::config::{Config, FalloffSpeed, LoadNote, VisMode};
use crate::core::{EQ_BANDS, EQ_MAX_DB, Frame, Location};
use crate::player::{PlayState, Player};
use crate::playlist::model::SortKey;
use crate::playlist::tags;
use crate::spotify::{self, Request};
use crate::vis::{Analyzer, Bar, Falloff};

/// Time between steps of the scrolling title.
pub const MARQUEE_STEP: Duration = Duration::from_millis(220);
/// How long a status message for a setting (volume, balance, equalizer) stays up.
pub const STATUS_TIME: Duration = Duration::from_millis(1500);
/// How long an error or other notice stays up.
pub const NOTICE_TIME: Duration = Duration::from_secs(5);
/// How long a button stays drawn pressed after it was used.
pub const PRESS_TIME: Duration = Duration::from_millis(150);
/// The time is lit for this long, then dark for as long, while playback is paused.
pub const BLINK_TIME: Duration = Duration::from_secs(1);
/// Two presses on the same cell within this time make a double click.
pub const DOUBLE_CLICK: Duration = Duration::from_millis(400);

const WHEEL_ROWS: isize = 3;
const FRAME_PLAYING: Duration = Duration::from_millis(33);
const FRAME_IDLE: Duration = Duration::from_millis(100);
/// Lines of pasted text looked at for paths and addresses.
const PASTE_LINES: usize = 2000;

const BAND_NAMES: [&str; EQ_BANDS] =
    ["60 Hz", "170 Hz", "310 Hz", "600 Hz", "1 kHz", "3 kHz", "6 kHz", "12 kHz", "14 kHz", "16 kHz"];

/// What the pressed mouse button is holding.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// A slider and the area it had when it was grabbed. The pointer keeps controlling
    /// it wherever it goes until the button is released.
    Slider(Target, Rect),
    /// Playlist rows being moved. `collapse` selects only the pressed row if the
    /// button comes up without any movement.
    Rows { row: usize, moved: bool, collapse: bool },
    /// The playlist's scrollbar, the area it had when it was grabbed, and the cell of
    /// its thumb that the pointer holds.
    Scrollbar { area: Rect, grab: usize },
}

pub struct App {
    pub player: Player,
    config_dir: PathBuf,
    theme: Theme,
    focus: Pane,
    area: Rect,
    layout: Layout,
    hits: HitMap,
    dialog: Option<Dialog>,
    /// Folder the open dialog's file browser starts in.
    dialog_dir: PathBuf,
    /// Lines of the file info dialog.
    info: Vec<(String, String)>,
    help: Vec<HelpRow>,
    /// First visible playlist row.
    scroll: usize,
    /// Bring the cursor into view at the next draw.
    follow_cursor: bool,
    /// Equalizer slider under the keyboard cursor: 0 is the preamp.
    eq_selected: usize,
    preset_name: Option<String>,
    analyzer: Analyzer,
    vis_frames: Vec<Frame>,
    last_state: PlayState,
    last_draw: Option<Instant>,
    /// A message shown in place of the title until the given time.
    status: Option<(String, Instant)>,
    /// The title being scrolled and when its scroll began.
    marquee: (String, Instant),
    drag: Option<Drag>,
    /// Where a held seek bar points. The seek happens on release.
    seek_target: Option<f32>,
    last_click: Option<(Instant, u16, u16)>,
    /// Where the menu being opened should appear: set while a mouse press is handled.
    anchor: Option<(u16, u16)>,
    /// The button drawn pressed, and until when.
    pressed: Option<(Target, Instant)>,
    /// When playback was paused, which is where the blinking of the time starts.
    paused_since: Option<Instant>,
    /// The theme to save when the one in use was only given on the command line.
    saved_theme: Option<String>,
    quit: bool,
}

fn falloff(speed: FalloffSpeed) -> Falloff {
    match speed {
        FalloffSpeed::Slower => Falloff::Slower,
        FalloffSpeed::Slow => Falloff::Slow,
        FalloffSpeed::Moderate => Falloff::Moderate,
        FalloffSpeed::Fast => Falloff::Fast,
        FalloffSpeed::Faster => Falloff::Faster,
    }
}

fn next_speed(speed: FalloffSpeed) -> FalloffSpeed {
    match speed {
        FalloffSpeed::Slower => FalloffSpeed::Slow,
        FalloffSpeed::Slow => FalloffSpeed::Moderate,
        FalloffSpeed::Moderate => FalloffSpeed::Fast,
        FalloffSpeed::Fast => FalloffSpeed::Faster,
        FalloffSpeed::Faster => FalloffSpeed::Slower,
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn db_text(db: f32) -> String {
    let db = db + 0.0;
    if db > 0.0 { format!("+{db:.1} dB") } else { format!("{db:.1} dB") }
}

impl App {
    pub fn new(player: Player, config_dir: PathBuf) -> App {
        let mut analyzer = Analyzer::new(player.engine().sample_rate());
        analyzer.set_falloff(falloff(player.config.vis_falloff), falloff(player.config.peak_falloff));
        let now = Instant::now();
        let mut app = App {
            theme: theme::by_name(&player.config.theme),
            player,
            config_dir,
            focus: Pane::Main,
            area: Rect::default(),
            layout: Layout::default(),
            hits: HitMap::default(),
            dialog: None,
            dialog_dir: PathBuf::new(),
            info: Vec::new(),
            help: keymap::help_rows(),
            scroll: 0,
            follow_cursor: true,
            eq_selected: 0,
            preset_name: None,
            analyzer,
            vis_frames: Vec::new(),
            last_state: PlayState::Stopped,
            last_draw: None,
            status: None,
            marquee: (String::new(), now),
            drag: None,
            seek_target: None,
            last_click: None,
            anchor: None,
            pressed: None,
            paused_since: None,
            saved_theme: None,
            quit: false,
        };
        app.preset_name = app.player.matching_preset();
        app
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn focus(&self) -> Pane {
        self.focus
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// The mouse regions of the last draw.
    pub fn hits(&self) -> &HitMap {
        &self.hits
    }

    /// The open dialog, if any.
    pub fn dialog(&self) -> Option<DialogKind> {
        self.dialog.as_ref().map(Dialog::kind)
    }

    /// The message currently replacing the title.
    pub fn status(&self) -> Option<&str> {
        self.status.as_ref().map(|(text, _)| text.as_str())
    }

    /// First visible playlist row.
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Time between frames: faster while something moves on screen.
    pub fn frame_time(&self) -> Duration {
        if self.player.state() == PlayState::Playing { FRAME_PLAYING } else { FRAME_IDLE }
    }

    /// Saves the settings and the playlist. A theme given on the command line is for
    /// the session only, unless the user picked a theme after that.
    pub fn save(&mut self) -> anyhow::Result<()> {
        let session = self.saved_theme.clone().map(|saved| std::mem::replace(&mut self.player.config.theme, saved));
        let result = self.player.save_session(&self.config_dir);
        if let Some(theme) = session {
            self.player.config.theme = theme;
        }
        result
    }

    fn say(&mut self, text: impl Into<String>, now: Instant) {
        self.status = Some((text.into(), now + STATUS_TIME));
    }

    fn report<T>(&mut self, result: anyhow::Result<T>, now: Instant) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.status = Some((tags::clean_text(&format!("{error:#}")), now + NOTICE_TIME));
                None
            }
        }
    }

    // ---- Per-frame work ----

    /// Advances the player and feeds the visualizer. Call once per frame, before drawing.
    pub fn tick(&mut self, now: Instant) {
        self.player.tick();
        let state = self.player.state();
        self.vis_frames.clear();
        self.player.engine_mut().read_vis(&mut self.vis_frames);
        match state {
            PlayState::Playing => {
                self.analyzer.set_sample_rate(self.player.engine().sample_rate());
                self.analyzer.push(&self.vis_frames);
            }
            PlayState::Stopped if self.last_state != PlayState::Stopped => self.analyzer.clear(),
            _ => {}
        }
        match state {
            PlayState::Paused if self.paused_since.is_none() => self.paused_since = Some(now),
            PlayState::Paused => {}
            _ => self.paused_since = None,
        }
        if self.pressed.is_some_and(|(_, until)| now >= until) {
            self.pressed = None;
        }
        self.last_state = state;
        if self.status.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.status = None;
        }
        if self.player.take_spotify_loaded() {
            // The playlist asked for has arrived: the dialog has done its work.
            if self.dialog.as_ref().is_some_and(|dialog| dialog.kind() == DialogKind::SpotifyPlaylists) {
                self.dialog = None;
            }
            self.player.playlist.set_cursor(0);
            self.scroll = 0;
            self.follow_cursor = true;
        }
        if self.player.take_sign_in_wanted() {
            self.status = Some(("Sign in to Spotify to play this".to_string(), now + NOTICE_TIME));
            if self.dialog.is_none() {
                self.open_dialog(DialogKind::SpotifyPlaylists, now);
            }
        }
        if self.status.is_none()
            && let Some(notice) = self.player.take_notice()
        {
            self.status = Some((tags::clean_text(&notice), now + NOTICE_TIME));
        }
    }

    fn refresh_layout(&mut self) {
        let config = &self.player.config;
        self.layout = Layout::compute(self.area, config.show_equalizer, config.show_playlist, config.compact);
        if !self.layout.visible().contains(&self.focus) {
            self.focus = Pane::Main;
        }
    }

    /// The time for the display: minutes in two digits at least, dark while stopped
    /// and in every other second of a pause. The colon always shows.
    fn time_display(&self, now: Instant) -> String {
        let text = self.player.time_text();
        let (sign, rest) = text.strip_prefix('-').map_or(("", text.as_str()), |rest| ("-", rest));
        let (minutes, seconds) = rest.split_once(':').unwrap_or(("0", "00"));
        let lit = match (self.player.state(), self.paused_since) {
            (PlayState::Stopped, _) => false,
            (PlayState::Paused, Some(since)) => {
                (now.saturating_duration_since(since).as_millis() / BLINK_TIME.as_millis()).is_multiple_of(2)
            }
            _ => true,
        };
        if lit {
            format!("{sign}{minutes:0>2}:{seconds}")
        } else {
            format!("{}:  ", " ".repeat(minutes.len().max(2)))
        }
    }

    fn playlist_rows(&self) -> usize {
        self.layout.playlist.map_or(10, playlist_pane::visible_rows).max(1)
    }

    /// Draws everything into `buf` and records the mouse regions.
    pub fn draw(&mut self, buf: &mut Buffer, area: Rect, now: Instant) {
        self.area = area.intersection(buf.area);
        self.hits.clear();
        self.refresh_layout();
        if self.area.is_empty() {
            return;
        }
        widgets::fill(buf, self.area, self.theme.base());
        let dt = self.last_draw.map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        self.last_draw = Some(now);

        let geometry = main_pane::Geometry::new(self.layout.main);
        let config = &self.player.config;
        let (bars, scope): (Vec<Bar>, Vec<f32>) = match config.vis_mode {
            _ if self.layout.compact => (Vec::new(), Vec::new()),
            VisMode::Spectrum => (self.analyzer.spectrum(geometry.spectrum_bars(), dt).to_vec(), Vec::new()),
            VisMode::Scope => (Vec::new(), self.analyzer.scope(geometry.scope_points())),
            VisMode::Off => (Vec::new(), Vec::new()),
        };
        let vis = match config.vis_mode {
            _ if self.layout.compact => VisData::Off,
            VisMode::Spectrum => VisData::Spectrum { bars: &bars, peaks: config.vis_peaks, style: config.vis_style },
            VisMode::Scope => VisData::Scope(&scope, config.scope_style),
            VisMode::Off => VisData::Off,
        };

        let (title, title_step) = match &self.status {
            Some((text, _)) => (text.clone(), 0),
            None => {
                let title = self.player.title();
                if self.marquee.0 != title {
                    self.marquee = (title.clone(), now);
                }
                let elapsed = now.saturating_duration_since(self.marquee.1);
                (title, (elapsed.as_millis() / MARQUEE_STEP.as_millis()) as usize)
            }
        };
        let time = self.time_display(now);
        let state = self.player.state();
        let info = self.player.info();
        let view = MainView {
            status: match state {
                PlayState::Playing => Status::Playing,
                PlayState::Paused => Status::Paused,
                PlayState::Stopped => Status::Stopped,
            },
            time: &time,
            title: &title,
            title_step,
            kbps: info.and_then(|i| i.bitrate_kbps),
            khz: info.map(|i| (i.sample_rate + 500) / 1000).filter(|khz| *khz > 0),
            channels: info.map(|i| i.channels),
            vis,
            seek: self
                .seek_target
                .filter(|_| self.player.seekable())
                .or_else(|| self.player.seek_fraction())
                .filter(|_| state != PlayState::Stopped),
            volume: self.player.volume() as f32 / 100.0,
            balance: config.balance as f32 / 100.0,
            shuffle: self.player.playlist.shuffle(),
            repeat: self.player.playlist.repeat(),
            manual_advance: self.player.playlist.manual_advance(),
            stop_after_current: self.player.playlist.stop_after_current(),
            equalizer_shown: config.show_equalizer,
            playlist_shown: config.show_playlist,
            focused: self.focus == Pane::Main && self.dialog.is_none(),
            pressed: self.pressed.map(|(target, _)| target),
        };
        if self.layout.compact {
            main_pane::render_compact(buf, self.layout.main, &view, &self.theme, &mut self.hits);
        } else {
            main_pane::render(buf, self.layout.main, &view, &self.theme, &mut self.hits);
        }

        if let Some(rect) = self.layout.equalizer {
            let view = EqView {
                eq: self.player.eq(),
                focused: self.focus == Pane::Equalizer && self.dialog.is_none(),
                selected: self.eq_selected,
                preset: self.preset_name.as_deref(),
            };
            eq_pane::render(buf, rect, &view, &self.theme, &mut self.hits);
        }

        if let Some(rect) = self.layout.playlist {
            let rows = playlist_pane::visible_rows(rect);
            let playlist = &self.player.playlist;
            self.scroll = if self.follow_cursor {
                playlist_pane::scroll_to_show(self.scroll, playlist.cursor(), rows, playlist.len())
            } else {
                playlist_pane::scroll_by(self.scroll, 0, rows, playlist.len())
            };
            self.follow_cursor = false;
            let view = PlaylistView {
                playlist,
                scroll: self.scroll,
                focused: self.focus == Pane::Playlist && self.dialog.is_none(),
            };
            playlist_pane::render(buf, rect, &view, &self.theme, &mut self.hits);
        }

        if let Some(dialog) = self.dialog.as_mut() {
            let ctx = DialogContext {
                playlist: &self.player.playlist,
                config: &self.player.config,
                anchor: self.anchor,
                user_presets: &self.player.config.presets,
                start_dir: &self.dialog_dir,
                help: &self.help,
                info: &self.info,
                duration: self.player.duration(),
                spotify: self.player.spotify_stage(),
            };
            dialog.render(buf, self.area, &self.theme, &mut self.hits, &ctx);
        }
    }

    // ---- Dialogs ----

    /// Runs `f` with the open dialog and the state it may read.
    fn with_dialog<R>(&mut self, f: impl FnOnce(&mut Dialog, &DialogContext) -> R) -> Option<R> {
        let mut dialog = self.dialog.take()?;
        let ctx = DialogContext {
            playlist: &self.player.playlist,
            config: &self.player.config,
            anchor: self.anchor,
            user_presets: &self.player.config.presets,
            start_dir: &self.dialog_dir,
            help: &self.help,
            info: &self.info,
            duration: self.player.duration(),
            spotify: self.player.spotify_stage(),
        };
        let result = f(&mut dialog, &ctx);
        self.dialog = Some(dialog);
        Some(result)
    }

    fn apply_outcome(&mut self, outcome: Option<Outcome>, now: Instant) {
        match outcome {
            None | Some(Outcome::Stay) => {}
            Some(Outcome::Close) => self.dialog = None,
            Some(Outcome::Run(actions)) => {
                self.dialog = None;
                for action in actions {
                    self.execute(action, now);
                }
            }
            Some(Outcome::RunAndStay(actions)) => {
                for action in actions {
                    self.execute(action, now);
                }
            }
        }
    }

    fn start_dir(&self) -> PathBuf {
        self.player
            .config
            .last_dir
            .clone()
            .filter(|dir| dir.is_dir())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn open_dialog(&mut self, kind: DialogKind, now: Instant) {
        self.info.clear();
        if kind == DialogKind::FileInfo {
            self.info = self.file_info();
            if self.info.is_empty() {
                self.say("No track to show", now);
                return;
            }
        }
        if kind == DialogKind::SpotifyPlaylists {
            // The first thing in the program to reach for Spotify: until the user
            // asks for their playlists, no sign-in is read and nothing is sent.
            self.player.spotify_request(Request::Open);
        }
        self.dialog_dir = self.start_dir();
        self.drag = None;
        self.seek_target = None;
        self.dialog = None;
        let ctx = DialogContext {
            playlist: &self.player.playlist,
            config: &self.player.config,
            anchor: self.anchor,
            user_presets: &self.player.config.presets,
            start_dir: &self.dialog_dir,
            help: &self.help,
            info: &self.info,
            duration: self.player.duration(),
            spotify: self.player.spotify_stage(),
        };
        self.dialog = Some(Dialog::open(kind, &ctx));
    }

    /// Label and value lines about the entry under the playlist cursor, or about the
    /// current track when the playlist does not have the focus.
    fn file_info(&self) -> Vec<(String, String)> {
        let playlist = &self.player.playlist;
        let playing = self.player.playing_index();
        let index = if self.focus == Pane::Playlist {
            Some(playlist.cursor())
        } else {
            playing.or_else(|| playlist.current()).or(Some(playlist.cursor()))
        };
        let Some(entry) = index.and_then(|i| playlist.get(i)) else {
            return Vec::new();
        };
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut push = |label: &str, value: Option<String>| {
            if let Some(value) = value.map(|v| tags::clean_text(&v)).filter(|v| !v.is_empty()) {
                rows.push((label.to_string(), value));
            }
        };
        push("Entry", Some(entry.title.clone()));
        push("Location", Some(entry.location.to_string()));
        let mut length = entry.duration;
        if let Location::File(path) = &entry.location {
            match tags::read_tags(path) {
                Ok(tag) => {
                    push("Artist", tag.artist);
                    push("Title", tag.title);
                    push("Album", tag.album);
                    push("Year", tag.year);
                    push("Genre", tag.genre);
                    push("Track", tag.track.map(|n| n.to_string()));
                    push("Comment", tag.comment);
                    push("Bitrate", tag.bitrate_kbps.map(|k| format!("{k} kbps")));
                    push("Sample rate", tag.sample_rate.map(|r| format!("{r} Hz")));
                    push("Channels", tag.channels.map(|c| c.to_string()));
                    length = length.or(tag.duration);
                }
                Err(_) => push("Tags", Some("not readable".to_string())),
            }
        }
        push("Length", length.map(|d| widgets::format_time(d.as_secs())));
        if entry.location.is_spotify() {
            if index == playing {
                push("Plays on", self.player.spotify_device().map(str::to_string));
            }
        } else if index == playing
            && let Some(info) = self.player.info()
        {
            push("Codec", Some(info.codec.clone()));
            push("Seekable", Some(if info.seekable { "yes" } else { "no" }.to_string()));
        }
        rows
    }

    // ---- Input ----

    /// Handles one terminal event. `now` is the time it arrived.
    pub fn handle_event(&mut self, event: Event, now: Instant) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key, now),
            Event::Mouse(mouse) => self.on_mouse(mouse, now),
            Event::Paste(text) => self.on_paste(&text, now),
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent, now: Instant) {
        if self.dialog.is_some() {
            let outcome = self.with_dialog(|dialog, ctx| dialog.handle_key(key, ctx));
            self.apply_outcome(outcome, now);
            return;
        }
        if self.focus == Pane::Equalizer && key.modifiers.is_empty() && self.eq_key(key.code, now) {
            return;
        }
        if let Some(action) = keymap::lookup(self.focus, key) {
            self.execute(action, now);
        }
    }

    /// The arrow keys in the equalizer: left and right pick a slider, up and down move it.
    fn eq_key(&mut self, code: KeyCode, now: Instant) -> bool {
        let step = |selected: usize, db: f32| {
            if selected == 0 { Action::EqPreampBy(db) } else { Action::EqBandBy(selected - 1, db) }
        };
        match code {
            KeyCode::Left => self.eq_selected = self.eq_selected.saturating_sub(1),
            KeyCode::Right => self.eq_selected = (self.eq_selected + 1).min(EQ_BANDS),
            KeyCode::Up => self.execute(step(self.eq_selected, 1.0), now),
            KeyCode::Down => self.execute(step(self.eq_selected, -1.0), now),
            _ => return false,
        }
        true
    }

    fn on_paste(&mut self, text: &str, now: Instant) {
        if self.dialog.is_some() {
            self.with_dialog(|dialog, ctx| dialog.handle_paste(text, ctx));
            return;
        }
        // Files dropped on a terminal arrive as pasted paths, one per line, often quoted.
        let locations: Vec<Location> = text
            .lines()
            .take(PASTE_LINES)
            .map(|line| line.trim().trim_matches(|c| c == '"' || c == '\''))
            .filter(|line| !line.is_empty() && !line.chars().any(char::is_control))
            .map(Location::parse)
            .filter(|location| match location {
                Location::Url(_) | Location::Spotify(_) => true,
                Location::File(path) => path.exists(),
            })
            .collect();
        if !locations.is_empty() {
            self.execute(Action::AddLocations { locations, replace: false }, now);
        }
    }

    fn on_mouse(&mut self, mouse: MouseEvent, now: Instant) {
        let (x, y) = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.on_press(x, y, mouse.modifiers, now),
            MouseEventKind::Down(MouseButton::Right) => self.on_context(x, y, now),
            MouseEventKind::Drag(MouseButton::Left) => self.on_drag(x, y, now),
            MouseEventKind::Up(MouseButton::Left) => self.on_release(now),
            MouseEventKind::ScrollUp => self.on_wheel(x, y, 1, now),
            MouseEventKind::ScrollDown => self.on_wheel(x, y, -1, now),
            _ => {}
        }
    }

    fn on_press(&mut self, x: u16, y: u16, modifiers: KeyModifiers, now: Instant) {
        let double = self
            .last_click
            .is_some_and(|(at, cx, cy)| cx == x && cy == y && now.saturating_duration_since(at) <= DOUBLE_CLICK);
        self.last_click = if double { None } else { Some((now, x, y)) };
        self.drag = None;
        let hit = self.hits.at(x, y);
        if let Some(kind) = self.dialog() {
            match hit {
                Some((Target::DialogRow(index), _)) => {
                    let outcome = self.with_dialog(|dialog, ctx| dialog.click_row(index, double, ctx));
                    self.apply_outcome(outcome, now);
                }
                Some((Target::Dialog, _)) => {}
                // A press beside a menu puts it away; other dialogs stay until answered.
                _ if matches!(kind, DialogKind::Menu(_)) => self.dialog = None,
                _ => {}
            }
            return;
        }
        let Some((target, rect)) = hit else {
            return;
        };
        if let Some(pane) = self.pane_at(x, y) {
            self.focus = pane;
        }
        let shift = modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = modifiers.contains(KeyModifiers::CONTROL);
        // Menus open under the control that asked for them.
        self.anchor = Some((rect.x, rect.y));
        let action = self.press_action(target, rect, (x, y), (shift, ctrl), double, now);
        if let Some(action) = action {
            self.execute(action, now);
        }
        self.anchor = None;
    }

    fn pane_at(&self, x: u16, y: u16) -> Option<Pane> {
        [
            (Some(self.layout.main), Pane::Main),
            (self.layout.equalizer, Pane::Equalizer),
            (self.layout.playlist, Pane::Playlist),
        ]
        .into_iter()
        .find(|(area, _)| area.is_some_and(|a| a.contains((x, y).into())))
        .map(|(_, pane)| pane)
    }

    /// The right button opens the menu of whatever is under the pointer, and puts an
    /// open menu away.
    fn on_context(&mut self, x: u16, y: u16, now: Instant) {
        self.drag = None;
        if let Some(kind) = self.dialog() {
            if matches!(kind, DialogKind::Menu(_)) {
                self.dialog = None;
            }
            return;
        }
        let Some((target, _)) = self.hits.at(x, y) else {
            return;
        };
        let pane = self.pane_at(x, y);
        if let Some(pane) = pane {
            self.focus = pane;
        }
        let kind = match (target, pane) {
            (Target::Visualizer | Target::VisMenu, _) => MenuKind::Visualizer,
            (_, Some(Pane::Playlist)) => MenuKind::Playlist,
            _ => MenuKind::Main,
        };
        self.anchor = Some((x, y));
        self.execute(Action::OpenDialog(DialogKind::Menu(kind)), now);
        self.anchor = None;
    }

    /// What a press of the left button on a control does, or `None` when the press
    /// was dealt with here. Shift and Ctrl give the transport buttons their second and
    /// third meanings.
    fn press_action(
        &mut self,
        target: Target,
        rect: Rect,
        (x, y): (u16, u16),
        (shift, ctrl): (bool, bool),
        double: bool,
        now: Instant,
    ) -> Option<Action> {
        let menu = |kind| Action::OpenDialog(DialogKind::Menu(kind));
        let action = match target {
            Target::Seek | Target::Volume | Target::Balance | Target::EqPreamp | Target::EqBand(_) => {
                match target {
                    Target::EqPreamp => self.eq_selected = 0,
                    Target::EqBand(band) => self.eq_selected = band + 1,
                    _ => {}
                }
                self.drag = Some(Drag::Slider(target, rect));
                self.slide(target, rect, x, y, now);
                return None;
            }
            Target::Pane(_) | Target::Dialog | Target::DialogRow(_) => return None,
            Target::TitleBar(Pane::Main) if double => Action::ToggleCompact,
            Target::TitleBar(_) => return None,
            Target::Shade => Action::ToggleCompact,
            Target::Close(Pane::Equalizer) => Action::ToggleEqualizer,
            Target::Close(Pane::Playlist) => Action::TogglePlaylist,
            Target::Close(Pane::Main) => return None,
            Target::MainMenu => menu(MenuKind::Main),
            Target::FileInfo => Action::OpenDialog(DialogKind::FileInfo),
            Target::VisMenu => menu(MenuKind::Visualizer),
            Target::Previous if ctrl => Action::FirstTrack,
            Target::Previous if shift => Action::SeekBy(-5),
            Target::Previous => Action::Previous,
            Target::Play if ctrl => Action::OpenDialog(DialogKind::AddUrl),
            Target::Play if shift => Action::OpenDialog(DialogKind::OpenFiles),
            Target::Play => Action::Play,
            Target::Pause => Action::Pause,
            Target::Stop if ctrl => Action::ToggleStopAfterCurrent,
            Target::Stop if shift => Action::StopWithFade,
            Target::Stop => Action::Stop,
            Target::Next if ctrl => Action::LastTrack,
            Target::Next if shift => Action::SeekBy(5),
            Target::Next => Action::Next,
            Target::Open if ctrl => Action::OpenDialog(DialogKind::AddUrl),
            Target::Open if shift => Action::OpenDialog(DialogKind::AddFolder),
            Target::Open => Action::OpenDialog(DialogKind::OpenFiles),
            Target::Shuffle => Action::ToggleShuffle,
            Target::Repeat => Action::ToggleRepeat,
            Target::ToggleEqualizer => Action::ToggleEqualizer,
            Target::TogglePlaylist => Action::TogglePlaylist,
            Target::Time => Action::ToggleTimeMode,
            Target::Visualizer => Action::CycleVisualizer,
            Target::EqEnabled => Action::ToggleEq,
            Target::EqAuto => Action::ToggleEqAuto,
            Target::EqPresets => Action::OpenDialog(DialogKind::Presets),
            Target::EqScale(db) => Action::EqSetAll(f32::from(db)),
            Target::PlaylistButton(index) => playlist_pane::buttons().into_iter().nth(index)?.1,
            Target::PlaylistScrollbar => {
                let grab = playlist_pane::scrollbar_grab(rect, y, self.scroll, self.player.playlist.len());
                self.drag = Some(Drag::Scrollbar { area: rect, grab });
                self.scroll_to_thumb(rect, y, grab);
                return None;
            }
            Target::PlaylistRow(row) => {
                if double {
                    Action::PlayIndex(row)
                } else if shift {
                    Action::SelectRangeTo(row)
                } else if ctrl {
                    Action::ToggleRow(row)
                } else {
                    // Pressing a row that is part of a larger selection keeps the
                    // selection so it can be dragged; a plain click collapses it on release.
                    let selected = self.player.playlist.get(row).is_some_and(|e| e.selected);
                    let many = selected && self.player.playlist.selected_indices().len() > 1;
                    self.drag = Some(Drag::Rows { row, moved: false, collapse: many });
                    if many {
                        self.player.playlist.set_cursor(row);
                        return None;
                    }
                    Action::SelectRow(row)
                }
            }
        };
        Some(action)
    }

    /// Applies a slider at the pointer position. Positions outside the slider clamp to its ends.
    fn slide(&mut self, target: Target, rect: Rect, x: u16, y: u16, now: Instant) {
        match target {
            Target::Seek => {
                let fraction = widgets::hslider_value(rect, x, main_pane::seek_thumb(rect.width));
                if let Some(duration) = self.player.duration() {
                    self.seek_target = Some(fraction);
                    let to = duration.mul_f32(fraction).as_secs();
                    let text = format!(
                        "Seek to: {}/{} ({:.0}%)",
                        widgets::format_time(to),
                        widgets::format_time(duration.as_secs()),
                        fraction * 100.0
                    );
                    self.say(text, now);
                }
            }
            Target::Volume => {
                self.execute(Action::SetVolume(widgets::hslider_value(rect, x, main_pane::THUMB)), now);
            }
            Target::Balance => {
                let value = widgets::hslider_value(rect, x, main_pane::THUMB);
                self.execute(Action::SetBalance(value * 2.0 - 1.0), now);
            }
            Target::EqPreamp => self.execute(Action::EqSetPreamp(eq_pane::db_at(rect, y)), now),
            Target::EqBand(band) => self.execute(Action::EqSetBand(band, eq_pane::db_at(rect, y)), now),
            _ => {}
        }
    }

    /// Scrolls the playlist to where the held thumb of its scrollbar points. The cursor
    /// stays where it is, as it does for the wheel.
    fn scroll_to_thumb(&mut self, area: Rect, y: u16, grab: usize) {
        if let Some(scroll) = playlist_pane::scrollbar_scroll(area, y, grab, self.scroll, self.player.playlist.len()) {
            self.scroll = scroll;
            self.follow_cursor = false;
        }
    }

    fn on_drag(&mut self, x: u16, y: u16, now: Instant) {
        match self.drag {
            Some(Drag::Slider(target, rect)) => self.slide(target, rect, x, y, now),
            Some(Drag::Scrollbar { area, grab }) => self.scroll_to_thumb(area, y, grab),
            Some(Drag::Rows { row, collapse, .. }) => {
                if let Some((Target::PlaylistRow(over), _)) = self.hits.at(x, y)
                    && over != row
                {
                    self.execute(Action::MoveSelected(over as isize - row as isize), now);
                    self.drag = Some(Drag::Rows { row: over, moved: true, collapse });
                }
            }
            None => {}
        }
    }

    fn on_release(&mut self, now: Instant) {
        match self.drag.take() {
            Some(Drag::Slider(Target::Seek, _)) => {
                if let Some(fraction) = self.seek_target.take() {
                    self.status = None;
                    self.execute(Action::SeekTo(fraction), now);
                }
            }
            Some(Drag::Rows { row, moved: false, collapse: true }) => self.execute(Action::SelectRow(row), now),
            _ => {}
        }
    }

    /// The wheel: `direction` is 1 for up (away from the user) and -1 for down.
    fn on_wheel(&mut self, x: u16, y: u16, direction: i8, now: Instant) {
        if self.dialog.is_some() {
            self.with_dialog(|dialog, ctx| dialog.scroll(-(direction as isize) * WHEEL_ROWS, ctx));
            return;
        }
        let action = match self.hits.at(x, y).map(|(target, _)| target) {
            None => return,
            Some(
                Target::PlaylistRow(_)
                | Target::PlaylistScrollbar
                | Target::PlaylistButton(_)
                | Target::Pane(Pane::Playlist),
            ) => {
                Action::ScrollPlaylist(-(direction as isize) * WHEEL_ROWS)
            }
            Some(Target::EqBand(band)) => Action::EqBandBy(band, direction as f32),
            Some(Target::EqPreamp) => Action::EqPreampBy(direction as f32),
            Some(Target::Pane(Pane::Equalizer) | Target::EqEnabled | Target::EqAuto | Target::EqPresets) => return,
            Some(Target::Balance) => Action::BalanceBy(direction * 5),
            Some(Target::Seek) => Action::SeekBy(direction as i32 * 5),
            Some(_) => Action::VolumeBy(direction),
        };
        self.execute(action, now);
    }

    // ---- Actions ----

    fn move_cursor(&mut self, to: usize, extend: bool) {
        let playlist = &mut self.player.playlist;
        let Some(last) = playlist.len().checked_sub(1) else {
            return;
        };
        let to = to.min(last);
        if extend {
            playlist.select_range_to(to);
            playlist.set_cursor(to);
        } else {
            playlist.select_only(to);
        }
        self.follow_cursor = true;
    }

    fn eq_changed(&mut self, mut change: impl FnMut(&mut crate::core::EqSettings)) {
        let mut eq = *self.player.eq();
        change(&mut eq);
        self.player.set_eq(eq);
        self.preset_name = self.player.matching_preset();
    }

    fn balance_text(balance: i8) -> String {
        match balance {
            0 => "Balance: Center".to_string(),
            b if b < 0 => format!("Balance: {}% Left", -(b as i32)),
            b => format!("Balance: {b}% Right"),
        }
    }

    fn count(n: usize, what: &str) -> String {
        if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
    }

    /// Carries out one action.
    pub fn execute(&mut self, action: Action, now: Instant) {
        let cursor = self.player.playlist.cursor();
        let button = match action {
            Action::Previous => Some(Target::Previous),
            Action::Play => Some(Target::Play),
            Action::Pause => Some(Target::Pause),
            Action::Stop | Action::StopWithFade => Some(Target::Stop),
            Action::Next => Some(Target::Next),
            _ => None,
        };
        if let Some(button) = button {
            self.pressed = Some((button, now + PRESS_TIME));
        }
        match action {
            Action::Previous => self.player.previous(),
            Action::Play => {
                if !self.player.play() {
                    self.open_dialog(DialogKind::OpenFiles, now);
                }
            }
            Action::Pause => {
                self.player.pause();
            }
            Action::Stop => self.player.stop(),
            Action::Next => self.player.next(),
            Action::StopWithFade => self.player.stop_with_fade(),
            Action::ToggleStopAfterCurrent => {
                let on = self.player.toggle_stop_after_current();
                self.say(format!("Stop after current track: {}", on_off(on)), now);
            }
            Action::SeekBy(seconds) => {
                // The five-second step of the keys and the wheel is a setting.
                let step = self.player.config.seek_step_secs as i32;
                self.player.seek_by(if seconds.abs() == 5 { seconds.signum() * step } else { seconds });
            }
            Action::SeekTo(fraction) => self.player.seek_to_fraction(fraction),
            Action::SeekToTime(time) => self.player.seek_to(time),
            Action::JumpTracks(delta) => self.player.jump_tracks(delta),
            Action::FirstTrack => self.player.first_track(),
            Action::LastTrack => self.player.last_track(),
            Action::VolumeBy(steps) => {
                let volume = self.player.volume_by(steps);
                self.say(format!("Volume: {volume}%"), now);
            }
            Action::SetVolume(fraction) => {
                let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
                let volume = self.player.set_volume((fraction * 100.0).round() as i32);
                self.say(format!("Volume: {volume}%"), now);
            }
            Action::BalanceBy(percent) => {
                let balance = self.player.balance_by(percent);
                self.say(Self::balance_text(balance), now);
            }
            Action::SetBalance(fraction) => {
                let balance = self.player.set_balance_fraction(fraction);
                self.say(Self::balance_text(balance), now);
            }
            Action::ToggleShuffle => {
                let on = self.player.toggle_shuffle();
                self.say(format!("Shuffle: {}", on_off(on)), now);
            }
            Action::ToggleRepeat => {
                let on = self.player.toggle_repeat();
                self.say(format!("Repeat: {}", on_off(on)), now);
            }
            Action::ToggleManualAdvance => {
                let on = self.player.toggle_manual_advance();
                self.say(format!("Manual playlist advance: {}", on_off(on)), now);
            }
            Action::ToggleTimeMode => {
                self.player.toggle_time_mode();
            }

            Action::ToggleEqualizer => {
                self.player.config.show_equalizer = !self.player.config.show_equalizer;
                self.refresh_layout();
            }
            Action::TogglePlaylist => {
                self.player.config.show_playlist = !self.player.config.show_playlist;
                self.refresh_layout();
            }
            Action::ToggleCompact => {
                self.player.config.compact = !self.player.config.compact;
                self.refresh_layout();
            }
            Action::FocusNext => self.focus = self.layout.cycle_focus(self.focus, true),
            Action::FocusPrevious => self.focus = self.layout.cycle_focus(self.focus, false),
            Action::Focus(pane) => {
                if self.layout.visible().contains(&pane) {
                    self.focus = pane;
                }
            }
            Action::CycleVisualizer => {
                let (mode, name) = match self.player.config.vis_mode {
                    VisMode::Spectrum => (VisMode::Scope, "oscilloscope"),
                    VisMode::Scope => (VisMode::Off, "off"),
                    VisMode::Off => (VisMode::Spectrum, "spectrum"),
                };
                self.player.config.vis_mode = mode;
                self.say(format!("Visualizer: {name}"), now);
            }
            Action::ToggleVisualizerPeaks => {
                self.player.config.vis_peaks = !self.player.config.vis_peaks;
                self.say(format!("Visualizer peaks: {}", on_off(self.player.config.vis_peaks)), now);
            }
            Action::SetVisMode(mode) => self.player.config.vis_mode = mode,
            Action::SetVisStyle(style) => self.player.config.vis_style = style,
            Action::SetScopeStyle(style) => self.player.config.scope_style = style,
            Action::NextVisFalloff | Action::NextPeakFalloff => {
                let config = &mut self.player.config;
                if action == Action::NextVisFalloff {
                    config.vis_falloff = next_speed(config.vis_falloff);
                } else {
                    config.peak_falloff = next_speed(config.peak_falloff);
                }
                self.analyzer.set_falloff(falloff(config.vis_falloff), falloff(config.peak_falloff));
            }
            Action::NextTheme => {
                let name = theme::next_name(&self.player.config.theme);
                self.player.config.theme = name.to_string();
                self.saved_theme = None;
                self.theme = theme::by_name(name);
                self.say(format!("Theme: {name}"), now);
            }
            Action::OpenDialog(kind) => self.open_dialog(kind, now),
            Action::Quit => self.quit = true,

            Action::CursorBy(delta) => self.move_cursor(cursor.saturating_add_signed(delta), false),
            Action::ExtendBy(delta) => self.move_cursor(cursor.saturating_add_signed(delta), true),
            Action::CursorHome => self.move_cursor(0, false),
            Action::CursorEnd => self.move_cursor(usize::MAX, false),
            Action::CursorPage(pages) => {
                let rows = self.playlist_rows().saturating_sub(1).max(1) as isize;
                self.move_cursor(cursor.saturating_add_signed(pages.saturating_mul(rows)), false);
            }
            Action::SelectRow(row) => self.player.playlist.select_only(row),
            Action::ToggleRow(row) => {
                self.player.playlist.toggle_selected(row);
                self.player.playlist.set_cursor(row);
            }
            Action::SelectRangeTo(row) => {
                self.player.playlist.select_range_to(row);
                self.player.playlist.set_cursor(row);
            }
            Action::SelectAll => self.player.playlist.select_all(),
            Action::SelectNone => self.player.playlist.select_none(),
            Action::InvertSelection => self.player.playlist.invert_selection(),
            Action::ScrollPlaylist(delta) => {
                let (rows, len) = (self.playlist_rows(), self.player.playlist.len());
                self.scroll = playlist_pane::scroll_by(self.scroll, delta, rows, len);
                self.follow_cursor = false;
            }
            Action::ScrollToCurrent => {
                if let Some(index) = self.player.playing_index().or_else(|| self.player.playlist.current()) {
                    self.player.playlist.set_cursor(index);
                    self.follow_cursor = true;
                }
            }

            Action::PlayCursor => {
                if !self.player.playlist.is_empty() {
                    self.player.play_index(cursor);
                }
            }
            Action::PlayIndex(row) => {
                self.player.play_index(row);
                self.move_cursor(row, false);
            }
            Action::EnqueueSelected => {
                let ids: Vec<_> = self
                    .player
                    .playlist
                    .selected_indices()
                    .into_iter()
                    .filter_map(|i| self.player.playlist.get(i).map(|e| e.id))
                    .collect();
                for id in ids {
                    self.player.playlist.enqueue(id);
                }
                self.player.playlist_changed();
            }
            Action::EnqueueIndex(row) => {
                if let Some(id) = self.player.playlist.get(row).map(|e| e.id) {
                    self.player.playlist.enqueue(id);
                    self.player.playlist_changed();
                }
            }
            Action::RemoveSelected => {
                let removed = self.player.playlist.remove_selected();
                self.after_removal(removed, now);
            }
            Action::CropSelected => {
                let removed = self.player.playlist.crop_selected();
                self.after_removal(removed, now);
            }
            Action::ClearPlaylist => {
                self.player.playlist.clear();
                self.player.playlist_changed();
                self.say("Playlist cleared", now);
            }
            Action::RemoveMissing => {
                let removed = self.player.remove_missing();
                self.say(format!("Removed {}", Self::count(removed, "missing file")), now);
                self.follow_cursor = true;
            }
            Action::RemoveDuplicates => {
                let removed = self.player.playlist.remove_duplicates();
                self.player.playlist_changed();
                self.say(format!("Removed {}", Self::count(removed, "duplicate")), now);
                self.follow_cursor = true;
            }
            Action::MoveSelected(delta) => {
                if self.player.playlist.move_selected(delta) {
                    self.player.playlist_changed();
                    self.follow_cursor = true;
                }
            }
            Action::Sort(SortKey::FileName | SortKey::Path) if self.player.spotify_list() => {
                self.say("Spotify tracks have no file names", now);
            }
            Action::Sort(key) => {
                self.player.playlist.sort(key);
                self.player.playlist_changed();
            }
            Action::ReversePlaylist => {
                self.player.playlist.reverse();
                self.player.playlist_changed();
            }
            Action::RandomizePlaylist => {
                self.player.playlist.randomize();
                self.player.playlist_changed();
            }
            Action::AddLocations { locations, replace } => {
                if let Some(Location::File(path)) = locations.iter().find(|l| !l.is_url()) {
                    let dir = if path.is_dir() { Some(path.as_path()) } else { path.parent() };
                    if let Some(dir) = dir.filter(|d| d.is_dir()) {
                        self.player.config.last_dir = Some(dir.to_path_buf());
                    }
                }
                let before = self.player.playlist.len();
                let added = self.player.add_locations(locations, replace);
                if added == 0 {
                    // The player may have said why already, as for a Spotify playlist
                    // that takes no files.
                    if !self.player.has_notice() {
                        self.say("Nothing playable was found", now);
                    }
                } else {
                    self.say(format!("Added {}", Self::count(added, "entry").replace("entrys", "entries")), now);
                    if !replace {
                        self.player.playlist.set_cursor(before);
                    }
                    self.follow_cursor = true;
                }
            }
            Action::LoadPlaylistFile(path) => {
                self.remember_dir(&path);
                let result = self.player.load_playlist_file(&path);
                if let Some(count) = self.report(result, now) {
                    self.say(format!("Loaded {}", Self::count(count, "entry").replace("entrys", "entries")), now);
                    self.scroll = 0;
                    self.follow_cursor = true;
                }
            }
            Action::SpotifySignIn(client_id) => self.player.spotify_request(Request::SignIn { client_id }),
            Action::SpotifyCancel => self.player.spotify_request(Request::Cancel),
            Action::SpotifyRetry => self.player.spotify_request(Request::Open),
            Action::SpotifyImport { id, name } => self.player.spotify_request(Request::Import { id, name }),
            Action::SpotifySignOut => self.player.spotify_request(Request::SignOut),
            Action::SavePlaylistFile(path) => {
                self.remember_dir(&path);
                let result = self.player.save_playlist_file(&path);
                if self.report(result, now).is_some() {
                    self.say(format!("Saved {}", tags::clean_text(&path.display().to_string())), now);
                }
            }

            Action::ToggleEq => {
                self.eq_changed(|eq| eq.enabled = !eq.enabled);
                self.say(format!("Equalizer: {}", on_off(self.player.eq().enabled)), now);
            }
            Action::ToggleEqAuto => {
                self.eq_changed(|eq| eq.auto = !eq.auto);
                self.say(format!("Auto-load presets: {}", on_off(self.player.eq().auto)), now);
            }
            Action::EqBandBy(band, db) => self.set_band(band, |old| old + db, now),
            Action::EqSetBand(band, db) => self.set_band(band, |_| db, now),
            Action::EqPreampBy(db) => self.set_preamp(|old| old + db, now),
            Action::EqSetPreamp(db) => self.set_preamp(|_| db, now),
            Action::EqSetAll(db) => {
                self.eq_changed(|eq| eq.bands_db = [db; EQ_BANDS]);
                self.say(format!("EQ: all bands {}", db_text(db)), now);
            }
            Action::EqFlat => {
                self.eq_changed(|eq| {
                    eq.preamp_db = 0.0;
                    eq.bands_db = [0.0; EQ_BANDS];
                });
                self.say("Equalizer: flat", now);
            }
            Action::ApplyPreset(preset) => {
                self.player.apply_preset(&preset);
                self.preset_name = self.player.matching_preset();
                self.say(format!("Preset: {}", tags::clean_text(&preset.name)), now);
            }
            Action::SavePreset(name) => {
                self.player.save_preset(&name);
                self.preset_name = self.player.matching_preset();
                self.say(format!("Saved preset: {}", tags::clean_text(&name)), now);
            }
            Action::DeletePreset(name) => {
                self.player.delete_preset(&name);
                self.preset_name = self.player.matching_preset();
            }
            Action::SaveAutoPreset => {
                let text = if self.player.remote() {
                    "EQ has no effect on Spotify tracks"
                } else if self.player.save_auto_preset() {
                    "Saved as this track's preset"
                } else {
                    "No track is playing"
                };
                self.say(text, now);
            }
            Action::ImportPresets(path) => {
                let result = self.player.import_presets(&path);
                if let Some(count) = self.report(result, now) {
                    self.say(format!("Imported {}", Self::count(count, "preset")), now);
                }
            }
            Action::ExportPreset(path) => {
                let result = self.player.export_preset(&path);
                if self.report(result, now).is_some() {
                    self.say(format!("Saved {}", tags::clean_text(&path.display().to_string())), now);
                }
            }
        }
    }

    fn after_removal(&mut self, removed: usize, now: Instant) {
        self.player.playlist_changed();
        if removed > 0 {
            self.say(format!("Removed {}", Self::count(removed, "entry").replace("entrys", "entries")), now);
        }
        self.follow_cursor = true;
    }

    fn remember_dir(&mut self, file: &Path) {
        if let Some(dir) = file.parent().filter(|d| d.is_dir()) {
            self.player.config.last_dir = Some(dir.to_path_buf());
        }
    }

    fn set_band(&mut self, band: usize, value: impl Fn(f32) -> f32, now: Instant) {
        if band >= EQ_BANDS {
            return;
        }
        self.eq_changed(|eq| {
            let db = value(eq.bands_db[band]);
            eq.bands_db[band] = if db.is_finite() { db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 };
        });
        let db = self.player.eq().bands_db[band];
        self.say(format!("EQ: {} {}", BAND_NAMES[band], db_text(db)), now);
    }

    fn set_preamp(&mut self, value: impl Fn(f32) -> f32, now: Instant) {
        self.eq_changed(|eq| {
            let db = value(eq.preamp_db);
            eq.preamp_db = if db.is_finite() { db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 };
        });
        let db = self.player.eq().preamp_db;
        self.say(format!("EQ: Preamp {}", db_text(db)), now);
    }
}

// ---- Startup and the terminal ----

/// Builds the application from the command line: loads the settings and the last
/// playlist, opens the audio output and adds the items named on the command line.
/// `output` overrides the audio output (tests use a manual one).
pub fn start(args: &Args, output: Option<OutputKind>) -> anyhow::Result<App> {
    if let Some(name) = &args.theme {
        let names: Vec<&str> = theme::builtin().iter().map(|t| t.name).collect();
        anyhow::ensure!(
            names.iter().any(|n| n.eq_ignore_ascii_case(name.trim())),
            "unknown theme '{}' (available: {})",
            tags::clean_text(name),
            names.join(", ")
        );
    }
    let dir = Config::dir(args.config_dir.as_deref());
    let (mut config, note) = Config::load(&dir);
    let saved_theme = args.theme.as_ref().map(|_| config.theme.clone());
    if let Some(name) = &args.theme {
        config.theme = theme::by_name(name).name.to_string();
    }

    let mut notices = Vec::new();
    if let LoadNote::Corrupt { backup, error } = note {
        notices.push(format!("Settings could not be read ({error}); using defaults. Old file kept as {}", backup.display()));
    }
    let kind = output.unwrap_or(if args.null_audio { OutputKind::Null } else { OutputKind::Device });
    let (engine, events) = match Engine::start(kind) {
        Ok(started) => started,
        Err(error) if kind == OutputKind::Device => {
            notices.push(format!("No sound device, playing silently: {error:#}"));
            Engine::start(OutputKind::Null).context("cannot start the audio engine")?
        }
        Err(error) => return Err(error.context("cannot start the audio engine")),
    };

    let mut player = Player::new(engine, events, config);
    player.set_spotify(Box::new(spotify::remote::Client::new(dir.clone())));
    player.restore_session(&dir);
    if !args.items.is_empty() {
        let locations = args
            .items
            .iter()
            .map(|item| match item.to_str() {
                Some(text) => Location::parse(text),
                None => Location::File(PathBuf::from(item)),
            })
            .collect();
        if player.add_locations(locations, !args.enqueue) == 0 {
            notices.push("Nothing playable was found on the command line".to_string());
        }
    }
    for notice in notices {
        player.notice(notice);
    }
    let mut app = App::new(player, dir);
    app.saved_theme = saved_theme;
    Ok(app)
}

/// Gives the terminal's mouse and paste handling back. Each mode is released on its
/// own, because releasing one that was never taken can fail (on Windows, the mouse).
fn leave_modes(out: &mut impl Write) {
    let _ = execute!(out, DisableBracketedPaste);
    let _ = execute!(out, DisableMouseCapture);
}

/// The message of the last panic on a thread other than the one that runs the screen.
static BACKGROUND_PANIC: Mutex<Option<String>> = Mutex::new(None);

fn note_background_panic(message: String) {
    if let Ok(mut slot) = BACKGROUND_PANIC.lock() {
        *slot = Some(message);
    }
}

fn background_panic() -> Option<String> {
    BACKGROUND_PANIC.lock().ok().and_then(|slot| slot.clone())
}

/// Runs the player in the terminal until the user quits.
pub fn run(args: &Args) -> anyhow::Result<()> {
    let mut app = start(args, None)?;
    closing::watch();
    let mouse = app.player.config.mouse && !args.no_mouse;
    let mut terminal = ratatui::try_init().context("cannot set up the terminal (is this an interactive terminal?)")?;
    // ratatui's own hook restores the screen; ours runs first and releases the mouse.
    // A panic on another thread must not touch the terminal while the screen is still
    // being drawn: tag reading recovers from its panics, and when the audio engine dies
    // the event loop notices and leaves in the normal way.
    let screen_thread = std::thread::current().id();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == screen_thread {
            leave_modes(&mut io::stdout());
            previous(info);
        } else {
            note_background_panic(info.to_string());
        }
    }));

    let result = (|| -> anyhow::Result<()> {
        execute!(io::stdout(), EnableBracketedPaste)?;
        if mouse {
            execute!(io::stdout(), EnableMouseCapture)?;
        }
        event_loop(&mut terminal, &mut app)
    })();
    leave_modes(&mut io::stdout());
    ratatui::restore();
    let saved = app.save().context("cannot save the settings");
    app.player.shutdown();
    result.and(saved)
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> anyhow::Result<()> {
    loop {
        let now = Instant::now();
        app.tick(now);
        queue!(io::stdout(), BeginSynchronizedUpdate)?;
        let drawn = terminal.draw(|frame| {
            let area = frame.area();
            app.draw(frame.buffer_mut(), area, now);
        });
        execute!(io::stdout(), EndSynchronizedUpdate)?;
        drawn?;
        if app.should_quit() || closing::asked() {
            return Ok(());
        }
        if app.player.engine_lost() {
            let detail = background_panic().map(|panic| format!(": {panic}")).unwrap_or_default();
            anyhow::bail!("the audio engine stopped unexpectedly{detail}");
        }
        let deadline = now + app.frame_time();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if !event::poll(left)? {
                break;
            }
            app.handle_event(event::read()?, Instant::now());
            if app.should_quit() || closing::asked() {
                return Ok(());
            }
            if left.is_zero() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::testutil::write_wav;
    use crate::config::{ScopeStyle, VisStyle};
    use crate::core::EqSettings;

    const RATE: u32 = 8_000;

    struct Rig {
        app: App,
        music: tempfile::TempDir,
        _config: tempfile::TempDir,
        t: Instant,
    }

    fn track(dir: &Path, name: &str, seconds: u64) -> Location {
        let path = dir.join(name);
        write_wav(&path, RATE, seconds * RATE as u64, |f| ((f % 50) as i16 - 25) * 400);
        Location::File(path)
    }

    /// An app with `count` three-second tracks named 1.wav, 2.wav and so on, stopped.
    fn rig(count: usize) -> Rig {
        let music = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: RATE }).unwrap();
        let mut player = Player::new(engine, events, Config::default());
        let locations = (1..=count).map(|n| track(music.path(), &format!("{n}.wav"), 3)).collect();
        player.add_locations(locations, false);
        // Lengths are read in the background; wait so every screen is the same.
        let begun = Instant::now();
        while player.playlist.entries().iter().any(|e| e.duration.is_none()) {
            player.tick();
            assert!(begun.elapsed() < Duration::from_secs(10), "tags were never read");
            std::thread::sleep(Duration::from_millis(1));
        }
        let app = App::new(player, config.path().to_path_buf());
        Rig { app, music, _config: config, t: Instant::now() }
    }

    impl Rig {
        /// Draws at this size and returns the screen rows as text.
        fn screen(&mut self, w: u16, h: u16) -> Vec<String> {
            let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
            let area = buf.area;
            self.app.tick(self.t);
            self.app.draw(&mut buf, area, self.t);
            (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect()
        }

        fn text(&mut self, w: u16, h: u16) -> String {
            self.screen(w, h).join("\n")
        }

        fn advance(&mut self, by: Duration) {
            self.t += by;
        }

        fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
            self.app.handle_event(Event::Key(KeyEvent::new(code, modifiers)), self.t);
        }

        fn press(&mut self, code: KeyCode) {
            self.key(code, KeyModifiers::NONE);
        }

        fn type_text(&mut self, text: &str) {
            for c in text.chars() {
                self.press(KeyCode::Char(c));
            }
        }

        fn mouse(&mut self, kind: MouseEventKind, x: u16, y: u16, modifiers: KeyModifiers) {
            self.app.handle_event(Event::Mouse(MouseEvent { kind, column: x, row: y, modifiers }), self.t);
        }

        fn down(&mut self, x: u16, y: u16) {
            self.mouse(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE);
        }

        fn drag(&mut self, x: u16, y: u16) {
            self.mouse(MouseEventKind::Drag(MouseButton::Left), x, y, KeyModifiers::NONE);
        }

        fn up(&mut self, x: u16, y: u16) {
            self.mouse(MouseEventKind::Up(MouseButton::Left), x, y, KeyModifiers::NONE);
        }

        /// A press and release, well after any earlier click so it is never a double click.
        fn click(&mut self, x: u16, y: u16) {
            self.advance(Duration::from_secs(1));
            self.down(x, y);
            self.up(x, y);
        }

        fn area(&self, target: Target) -> Rect {
            self.app.hits().area_of(target).unwrap_or_else(|| panic!("{target:?} is not on screen"))
        }

        fn click_on(&mut self, target: Target) {
            let area = self.area(target);
            self.click(area.x, area.y);
        }

        /// Plays audio at up to 25 times real time until the condition holds.
        ///
        /// It sleeps between pulls and never makes up for lost time, for the reason given at
        /// `Pacer` in the player's tests: the engine works on its own thread, and on a busy
        /// machine the audio must not run ahead of it.
        fn run(&mut self, what: &str, done: impl Fn(&App) -> bool) {
            /// The most audio pulled at once: what is due for 2 ms.
            const BURST: u64 = RATE as u64 * 25 / 500;
            let begun = Instant::now();
            let mut pulled = 0u64;
            let mut buffer = [[0.0f32; 2] as Frame; 100];
            loop {
                self.app.tick(self.t);
                if done(&self.app) {
                    return;
                }
                let due = (begun.elapsed().as_secs_f64() * RATE as f64 * 25.0) as u64;
                pulled = pulled.max(due.saturating_sub(BURST));
                while pulled < due {
                    self.app.player.engine().pull(&mut buffer);
                    pulled += buffer.len() as u64;
                }
                std::thread::sleep(Duration::from_millis(1));
                assert!(begun.elapsed() < Duration::from_secs(20), "timed out waiting for: {what}");
            }
        }

        fn run_until_audible(&mut self) {
            self.run("audible", |app| app.player.info().is_some());
        }
    }

    const ALL_DIALOGS: [DialogKind; 15] = [
        DialogKind::OpenFiles,
        DialogKind::AddFiles,
        DialogKind::AddFolder,
        DialogKind::AddUrl,
        DialogKind::JumpToFile,
        DialogKind::JumpToTime,
        DialogKind::LoadPlaylist,
        DialogKind::SavePlaylist,
        DialogKind::Presets,
        DialogKind::FileInfo,
        DialogKind::Menu(MenuKind::Main),
        DialogKind::Menu(MenuKind::Visualizer),
        DialogKind::Menu(MenuKind::Playlist),
        DialogKind::Help,
        DialogKind::SpotifyPlaylists,
    ];

    #[test]
    fn every_size_and_every_dialog_draws_and_takes_input_without_panicking() {
        let mut rig = rig(3);
        rig.app.player.config.last_dir = Some(rig.music.path().to_path_buf());
        for (w, h) in [(80, 24), (120, 40), (40, 10), (10, 3), (1, 1), (0, 0), (300, 100)] {
            for compact in [false, true] {
                rig.app.player.config.compact = compact;
                rig.screen(w, h);
                for kind in ALL_DIALOGS {
                    rig.app.execute(Action::OpenDialog(kind), rig.t);
                    assert_eq!(rig.app.dialog(), Some(kind));
                    rig.screen(w, h);
                    rig.down(0, 0);
                    rig.drag(w, h);
                    rig.up(w, h);
                    rig.mouse(MouseEventKind::ScrollDown, w / 2, h / 2, KeyModifiers::NONE);
                    rig.mouse(MouseEventKind::ScrollUp, w / 2, h / 2, KeyModifiers::NONE);
                    rig.screen(w, h);
                    rig.press(KeyCode::Esc);
                    if rig.app.dialog().is_some() {
                        rig.press(KeyCode::Esc);
                    }
                    assert_eq!(rig.app.dialog(), None, "{kind:?} closes with Escape");
                }
            }
        }
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        assert_eq!(rig.app.player.playlist.len(), 3);
    }

    #[test]
    fn a_dialog_shows_nothing_of_the_panes_under_it() {
        // An equalizer thumb between two rows is drawn in reverse video and the entry
        // being played in bold. A dialog drawn over either must look as it does over
        // anything else, down to the last attribute of every cell.
        let frame = |uneven: bool, kind: DialogKind| {
            let mut rig = rig(12);
            rig.app.player.playlist.set_current(Some(if uneven { 5 } else { 0 }));
            for band in 0..EQ_BANDS {
                let db = if uneven { band as f32 - 4.5 } else { 0.0 };
                rig.app.execute(Action::EqSetBand(band, db), rig.t);
            }
            rig.screen(80, 30);
            rig.app.execute(Action::OpenDialog(kind), rig.t);
            let mut buf = Buffer::empty(Rect::new(0, 0, 80, 30));
            let full = buf.area;
            rig.app.tick(rig.t);
            rig.app.draw(&mut buf, full, rig.t);
            let dialog = rig.area(Target::Dialog);
            let cells: Vec<_> = dialog.positions().map(|at| (at, buf[at].clone())).collect();
            (dialog, cells)
        };
        for kind in [DialogKind::Help, DialogKind::Menu(MenuKind::Playlist), DialogKind::Menu(MenuKind::Visualizer)] {
            let ((area, over_plain), (same_area, over_uneven)) = (frame(false, kind), frame(true, kind));
            assert_eq!(area, same_area);
            assert!(area.width > 20 && area.height > 10, "{kind:?} covers part of the panes: {area:?}");
            for ((at, plain), (_, uneven)) in over_plain.iter().zip(&over_uneven) {
                assert_eq!(plain, uneven, "{kind:?} at {at:?}");
            }
        }
    }

    #[test]
    fn the_main_pane_shows_the_state_of_the_player() {
        let mut rig = rig(4);
        /// Lit segments of the time on the first row of the display.
        fn lit(rig: &mut Rig) -> usize {
            rig.screen(80, 30)[1].chars().take(42).filter(|c| "┏┓┃━".contains(*c)).count()
        }
        let text = rig.text(80, 30);
        assert!(text.contains("■"), "stopped symbol:\n{text}");
        assert!(text.contains("1. 1 (0:03)"));
        assert_eq!(lit(&mut rig), 0, "the time is dark while stopped");
        assert!(rig.screen(80, 30)[1].contains("▪"), "but its colon shows");
        assert!(text.contains("PLAYLIST EDITOR") && text.contains("─ 4 tracks ─"));

        rig.press(KeyCode::Char('x'));
        rig.run_until_audible();
        rig.run("some audio", |app| app.player.position() > Duration::from_millis(1_100));
        let rows = rig.screen(80, 30);
        assert!(rows[1].starts_with("│O  ▶ "), "{}", rows[1]);
        assert!(rows[1].contains("1. 1 (0:03)"));
        assert!(rows[1].contains("┏━━┓ ┏━━┓ ▪ ┏━━┓    ╻"), "00:01 in segment digits: {}", rows[1]);
        assert!(rows[3].contains("256  kbps") && rows[3].contains("8  kHz") && rows[3].contains("stereo"), "{}", rows[3]);
        assert!(rows[5].contains("VOL") && rows[5].contains("BAL") && rows[5].contains("EQ") && rows[5].contains("PL"));
        let display: String = rows[5].chars().take(42).collect();
        assert!(display.chars().any(|c| "▁▂▃▄▅▆▇█".contains(c)), "spectrum bars: {display}");
        assert!(rows[6].contains("▄") && rows[7].contains("▀"), "seek bar: {}\n{}", rows[6], rows[7]);
        assert!(rows[8].contains("SHUFFLE") && rows[8].contains("REPEAT"));
        assert!(rows[21].starts_with("│ 1. 1 "), "the first entry: {}", rows[21]);
        assert!(rows[21].ends_with("0:03 │"));
        assert!(rows[28].contains("/0:12"), "total time in the footer: {}", rows[28]);

        rig.press(KeyCode::Char('c'));
        assert!(rig.text(80, 30).contains("▮▮"));
        // The time blinks while paused: lit for a second, dark for a second.
        assert!(lit(&mut rig) > 0);
        rig.advance(BLINK_TIME);
        assert_eq!(lit(&mut rig), 0);
        assert!(rig.screen(80, 30)[1].contains("▪"));
        rig.advance(BLINK_TIME);
        assert!(lit(&mut rig) > 0);
        // The compact bar keeps the essentials on one line.
        let bar = rig.text(60, 1);
        assert!(bar.contains("1. 1 (0:03)") && bar.contains("0:01"), "{bar}");
    }

    #[test]
    fn the_title_scrolls_with_the_clock_and_gives_way_to_status_messages() {
        let mut rig = rig(0);
        let title = "A title that is much too long to fit: 日本語のタイトル with emoji 🎵 and combining e\u{301} marks at the end";
        let path = rig.music.path().join("x.wav");
        write_wav(&path, RATE, 100, |_| 0);
        rig.app.player.playlist.add(vec![crate::playlist::model::Entry::new(Location::File(path), title.to_string(), None)]);
        rig.app.player.playlist.set_current(Some(0));

        let first = rig.screen(80, 24)[1].clone();
        assert_eq!(rig.screen(80, 24)[1], first, "the same instant draws the same frame");
        assert!(first.contains("1. A title that is much too long"), "{first}");
        rig.advance(MARQUEE_STEP);
        let second = rig.screen(80, 24)[1].clone();
        assert!(second.contains(" A title that is much too long") && !second.contains("1. A title"), "{second}");
        rig.advance(MARQUEE_STEP * 3);
        assert!(rig.screen(80, 24)[1].contains(" title that is much"));
        // Every row keeps its frame however the wide characters fall.
        for step in 0..150 {
            rig.advance(MARQUEE_STEP);
            let rows = rig.screen(80, 24);
            assert!(rows[1].starts_with('│') && rows[1].ends_with('│'), "step {step}: {}", rows[1]);
        }

        rig.press(KeyCode::Char('='));
        assert_eq!(rig.app.status(), Some("Volume: 80%"));
        assert!(rig.screen(80, 24)[1].contains("Volume: 80%"));
        rig.press(KeyCode::Char(']'));
        assert!(rig.screen(80, 24)[1].contains("Balance: 5% Right"));
        rig.advance(STATUS_TIME - Duration::from_millis(1));
        assert!(rig.screen(80, 24)[1].contains("Balance: 5% Right"));
        rig.advance(Duration::from_millis(1));
        let back = rig.screen(80, 24)[1].clone();
        assert!(!back.contains("Balance") && rig.app.status().is_none(), "{back}");
        rig.press(KeyCode::Char('['));
        assert_eq!(rig.app.status(), Some("Balance: Center"));
    }

    #[test]
    fn pane_toggles_and_compact_mode_change_the_layout() {
        let mut rig = rig(2);
        rig.screen(80, 40);
        assert!(rig.app.layout().equalizer.is_some() && rig.app.layout().playlist.is_some());
        rig.press(KeyCode::Tab);
        assert_eq!(rig.app.focus(), Pane::Equalizer);
        rig.press(KeyCode::F(2));
        assert_eq!(rig.app.layout().equalizer, None);
        assert_eq!(rig.app.focus(), Pane::Main, "focus leaves a pane that was hidden");
        assert!(!rig.text(80, 40).contains("equalizer"));
        rig.press(KeyCode::Tab);
        assert_eq!(rig.app.focus(), Pane::Playlist);
        rig.key(KeyCode::Char('e'), KeyModifiers::ALT);
        assert_eq!(rig.app.layout().playlist, None);
        assert_eq!(rig.app.focus(), Pane::Main);
        rig.press(KeyCode::Tab);
        assert_eq!(rig.app.focus(), Pane::Main, "nothing else to focus");
        rig.press(KeyCode::F(2));
        rig.press(KeyCode::F(4));
        rig.key(KeyCode::Tab, KeyModifiers::SHIFT);
        assert_eq!(rig.app.focus(), Pane::Playlist);

        rig.key(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert!(rig.app.layout().compact);
        assert_eq!(rig.app.layout().main.height, 1);
        let rows = rig.screen(80, 40);
        assert!(rows[0].contains("1. 1 (0:03)"), "{}", rows[0]);
        assert!(rows[1].contains("PLAYLIST EDITOR"), "the playlist moves up under the bar: {}", rows[1]);
        rig.key(KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert!(!rig.app.layout().compact);

        rig.press(KeyCode::F(6));
        assert_eq!(rig.app.player.config.theme, "amber");
        assert_eq!(rig.app.status(), Some("Theme: amber"));
        rig.press(KeyCode::F(5));
        assert_eq!(rig.app.player.config.vis_mode, VisMode::Scope);
        rig.screen(80, 40);
        rig.press(KeyCode::F(5));
        rig.press(KeyCode::F(5));
        assert_eq!(rig.app.player.config.vis_mode, VisMode::Spectrum);
    }

    #[test]
    fn equalizer_sliders_move_by_key_and_by_drag() {
        let mut rig = rig(1);
        rig.screen(80, 40);
        rig.press(KeyCode::Tab);
        assert_eq!(rig.app.focus(), Pane::Equalizer);
        let eq = |rig: &Rig| *rig.app.player.eq();

        rig.press(KeyCode::Down);
        assert_eq!(eq(&rig).preamp_db, -1.0, "the preamp is selected first");
        assert_eq!(rig.app.status(), Some("EQ: Preamp -1.0 dB"));
        rig.press(KeyCode::Left);
        rig.press(KeyCode::Right);
        rig.press(KeyCode::Up);
        rig.press(KeyCode::Up);
        assert_eq!(eq(&rig).bands_db[0], 2.0);
        assert_eq!(rig.app.status(), Some("EQ: 60 Hz +2.0 dB"));
        for _ in 0..30 {
            rig.press(KeyCode::Right);
            rig.press(KeyCode::Up);
        }
        assert_eq!(eq(&rig).bands_db[9], 12.0, "the selection stops at the last band and the gain at +12");
        // The classic number-row keys still work, and arrows with Ctrl still seek.
        rig.press(KeyCode::Char('2'));
        assert_eq!(eq(&rig).bands_db[1], 2.0);
        rig.key(KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(eq(&rig).bands_db[9], 12.0);

        assert!(!eq(&rig).enabled);
        rig.press(KeyCode::Char('n'));
        assert!(eq(&rig).enabled);
        assert_eq!(rig.app.status(), Some("Equalizer: on"));
        rig.press(KeyCode::Char('a'));
        assert!(eq(&rig).auto);
        rig.press(KeyCode::Char('f'));
        assert_eq!(eq(&rig), EqSettings { enabled: true, auto: true, preamp_db: 0.0, bands_db: [0.0; 10] });
        assert!(rig.text(80, 40).contains("Flat"));

        // Grab band 4 at its top, then leave the slider in every direction.
        let slot = rig.area(Target::EqBand(3));
        rig.down(slot.x, slot.y);
        assert_eq!(eq(&rig).bands_db[3], 12.0);
        rig.drag(0, slot.bottom() + 20);
        assert_eq!(eq(&rig).bands_db[3], -12.0, "a drag that leaves the slider keeps controlling it");
        rig.drag(79, 0);
        assert_eq!(eq(&rig).bands_db[3], 12.0);
        rig.drag(slot.x + 30, slot.y + slot.height / 2);
        assert_eq!(eq(&rig).bands_db[3], 0.0, "the middle snaps to flat");
        assert_eq!(eq(&rig).bands_db[4], 0.0, "the neighbors never move");
        rig.drag(slot.x, slot.bottom() - 1);
        rig.up(0, 0);
        assert_eq!(eq(&rig).bands_db[3], -12.0);
        rig.drag(slot.x, slot.y);
        assert_eq!(eq(&rig).bands_db[3], -12.0, "nothing is held after the release");

        let preamp = rig.area(Target::EqPreamp);
        rig.click(preamp.x, preamp.y);
        assert_eq!(eq(&rig).preamp_db, 12.0);
        rig.mouse(MouseEventKind::ScrollDown, preamp.x, preamp.y, KeyModifiers::NONE);
        assert_eq!(eq(&rig).preamp_db, 11.0);
        rig.mouse(MouseEventKind::ScrollUp, slot.x, slot.y, KeyModifiers::NONE);
        assert_eq!(eq(&rig).bands_db[3], -11.0);

        rig.click_on(Target::EqEnabled);
        assert!(!eq(&rig).enabled);
        rig.click_on(Target::EqAuto);
        assert!(!eq(&rig).auto);
        // The marks of the scale set every band at once and leave the preamp alone.
        let preamp = eq(&rig).preamp_db;
        rig.click_on(Target::EqScale(-12));
        assert_eq!(eq(&rig).bands_db, [-12.0; EQ_BANDS]);
        assert_eq!(rig.app.status(), Some("EQ: all bands -12.0 dB"));
        rig.click_on(Target::EqScale(0));
        assert_eq!(eq(&rig).bands_db, [0.0; EQ_BANDS]);
        assert_eq!(eq(&rig).preamp_db, preamp);
        rig.click_on(Target::EqPresets);
        assert_eq!(rig.app.dialog(), Some(DialogKind::Presets));
    }

    #[test]
    fn the_playlist_follows_the_cursor_and_answers_the_mouse() {
        let mut rig = rig(0);
        let file = rig.music.path().join("t.wav");
        write_wav(&file, RATE, 3 * RATE as u64, |_| 0);
        let entries = (1..=40)
            .map(|n| crate::playlist::model::Entry::new(Location::File(file.clone()), format!("Song {n}"), Some(Duration::from_secs(61))))
            .collect();
        rig.app.player.playlist.add(entries);
        // 80x33 leaves the playlist thirteen rows: nine of them entries.
        rig.screen(80, 33);
        let rows = rig.app.playlist_rows();
        assert_eq!(rows, 9);
        rig.click_on(Target::Pane(Pane::Playlist));
        assert_eq!(rig.app.focus(), Pane::Playlist);
        let selected = |rig: &Rig| rig.app.player.playlist.selected_indices();
        let cursor = |rig: &Rig| rig.app.player.playlist.cursor();

        for step in 1..=20 {
            rig.press(KeyCode::Down);
            rig.screen(80, 33);
            assert_eq!(cursor(&rig), step);
            assert!(rig.app.scroll() <= step && step < rig.app.scroll() + rows, "cursor on screen at {step}");
        }
        assert_eq!(selected(&rig), vec![20]);
        assert_eq!(rig.app.scroll(), 12);
        rig.key(KeyCode::Up, KeyModifiers::SHIFT);
        rig.key(KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(selected(&rig), vec![18, 19, 20]);
        assert!(rig.text(80, 33).contains("3:03/40:40"), "selected and total time in the footer");
        rig.press(KeyCode::PageUp);
        assert_eq!(cursor(&rig), 10);
        rig.press(KeyCode::End);
        rig.screen(80, 33);
        assert_eq!((cursor(&rig), rig.app.scroll()), (39, 31));
        rig.press(KeyCode::Home);
        rig.screen(80, 33);
        assert_eq!((cursor(&rig), rig.app.scroll()), (0, 0));
        rig.press(KeyCode::Up);
        assert_eq!(cursor(&rig), 0);

        // The wheel scrolls the view without moving the cursor.
        let row = rig.area(Target::PlaylistRow(2));
        rig.mouse(MouseEventKind::ScrollDown, row.x, row.y, KeyModifiers::NONE);
        rig.screen(80, 33);
        assert_eq!((cursor(&rig), rig.app.scroll()), (0, 3));
        for _ in 0..30 {
            rig.mouse(MouseEventKind::ScrollDown, row.x, row.y, KeyModifiers::NONE);
        }
        rig.screen(80, 33);
        assert_eq!(rig.app.scroll(), 31, "never past the end");
        for _ in 0..30 {
            rig.mouse(MouseEventKind::ScrollUp, row.x, row.y, KeyModifiers::NONE);
        }
        rig.screen(80, 33);
        assert_eq!(rig.app.scroll(), 0);

        // Click selects, Ctrl+click toggles, Shift+click selects a range.
        let at = |rig: &Rig, index: usize| rig.area(Target::PlaylistRow(index));
        let r4 = at(&rig, 4);
        rig.click(r4.x + 5, r4.y);
        assert_eq!((selected(&rig), cursor(&rig)), (vec![4], 4));
        let r6 = at(&rig, 6);
        rig.advance(Duration::from_secs(1));
        rig.mouse(MouseEventKind::Down(MouseButton::Left), r6.x, r6.y, KeyModifiers::CONTROL);
        assert_eq!(selected(&rig), vec![4, 6]);
        let r8 = at(&rig, 8);
        rig.mouse(MouseEventKind::Down(MouseButton::Left), r8.x, r8.y, KeyModifiers::SHIFT);
        assert_eq!(selected(&rig), vec![6, 7, 8]);
        assert_eq!(rig.app.player.state(), PlayState::Stopped, "single clicks never start playback");

        // A plain click inside the selection collapses it when the button comes up.
        let r7 = at(&rig, 7);
        rig.advance(Duration::from_secs(1));
        rig.down(r7.x, r7.y);
        assert_eq!(selected(&rig), vec![6, 7, 8]);
        rig.up(r7.x, r7.y);
        assert_eq!(selected(&rig), vec![7]);

        // Dragging moves the selected rows.
        rig.advance(Duration::from_secs(1));
        rig.down(r7.x, r7.y);
        rig.drag(r7.x, r7.y - 2);
        rig.up(r7.x, r7.y - 2);
        assert_eq!(rig.app.player.playlist.get(5).unwrap().title, "Song 8");
        assert_eq!(selected(&rig), vec![5]);

        // A double click plays the row.
        rig.screen(80, 33);
        let r2 = at(&rig, 2);
        rig.advance(Duration::from_secs(1));
        rig.down(r2.x, r2.y);
        rig.up(r2.x, r2.y);
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        rig.advance(Duration::from_millis(200));
        rig.down(r2.x, r2.y);
        assert_eq!(rig.app.player.state(), PlayState::Playing);
        assert_eq!(rig.app.player.playlist.current(), Some(2));
        let text = rig.screen(80, 33);
        assert!(text.iter().any(|row| row.contains(" 3. Song 3 ") && row.contains("1:01")), "index, title and time:\n{}", text.join("\n"));
        // The entry being played is told by its color.
        let playing = at(&rig, 2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 33));
        let full = buf.area;
        rig.app.draw(&mut buf, full, rig.t);
        assert_eq!(buf[(playing.x + 4, playing.y)].fg, theme::by_name("classic").current);
        // Two slow clicks are not a double click.
        let r3 = at(&rig, 3);
        rig.click(r3.x, r3.y);
        rig.click(r3.x, r3.y);
        assert_eq!(rig.app.player.playlist.current(), Some(2));

        // Enter plays the row under the cursor; Delete removes the selection.
        rig.press(KeyCode::Enter);
        assert_eq!(rig.app.player.playlist.current(), Some(3));
        rig.press(KeyCode::Delete);
        assert_eq!(rig.app.player.playlist.len(), 39);
        assert_eq!(rig.app.status(), Some("Removed 1 entry"));
        rig.key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(selected(&rig).len(), 39);

        // Each footer button opens its menu right above itself.
        rig.screen(80, 33);
        let button = rig.area(Target::PlaylistButton(2));
        rig.click_on(Target::PlaylistButton(2));
        assert_eq!(rig.app.dialog(), Some(DialogKind::Menu(MenuKind::Select)));
        rig.screen(80, 33);
        let menu = rig.area(Target::Dialog);
        assert_eq!((menu.x, menu.bottom()), (button.x, button.y));
        rig.press(KeyCode::Char('n'));
        assert_eq!(rig.app.dialog(), None);
        assert_eq!(selected(&rig).len(), 0, "the menu's command ran");
        rig.click_on(Target::PlaylistButton(4));
        assert_eq!(rig.app.dialog(), Some(DialogKind::Menu(MenuKind::List)));
    }

    #[test]
    fn the_playlist_scrollbar_is_held_and_dragged_by_the_mouse() {
        let mut rig = rig(0);
        let file = rig.music.path().join("t.wav");
        write_wav(&file, RATE, 3 * RATE as u64, |_| 0);
        let entries = (1..=40)
            .map(|n| crate::playlist::model::Entry::new(Location::File(file.clone()), format!("Song {n}"), Some(Duration::from_secs(61))))
            .collect();
        rig.app.player.playlist.add(entries);
        rig.app.player.playlist.select_only(3);
        // 80x33 shows nine of the forty entries, so the thumb is two cells of nine and
        // has eight places: offsets 0, 4, 9, 13, 18, 22, 27 and 31.
        rig.screen(80, 33);
        let bar = rig.area(Target::PlaylistScrollbar);
        assert_eq!((bar.width, bar.height), (1, 9));
        let state = |rig: &Rig| (rig.app.player.playlist.selected_indices(), rig.app.player.playlist.cursor());
        let held = state(&rig);
        let volume = rig.app.player.volume();
        // The offset of the list and the rows of the bar that show the thumb.
        let shown = |rig: &mut Rig| {
            let screen = rig.screen(80, 33);
            let thumb: Vec<u16> =
                (0..bar.height).filter(|&i| screen[(bar.y + i) as usize].chars().nth(bar.x as usize) == Some('█')).collect();
            (rig.app.scroll(), thumb)
        };
        assert_eq!(shown(&mut rig), (0, vec![0, 1]));
        assert_ne!(rig.app.focus(), Pane::Playlist);

        // A press on the thumb holds it by the cell pressed and moves nothing.
        rig.down(bar.x, bar.y + 1);
        assert_eq!(rig.app.focus(), Pane::Playlist);
        assert_eq!(shown(&mut rig), (0, vec![0, 1]));
        rig.drag(bar.x, bar.y + 2);
        assert_eq!(shown(&mut rig), (4, vec![1, 2]));
        // The pointer keeps hold wherever it goes, and the list stops at both ends.
        rig.drag(0, 32);
        assert_eq!(shown(&mut rig), (31, vec![7, 8]));
        rig.drag(79, 0);
        assert_eq!(shown(&mut rig), (0, vec![0, 1]));
        rig.drag(40, bar.y + 4);
        assert_eq!(shown(&mut rig), (13, vec![3, 4]));
        assert_eq!(state(&rig), held, "the cursor and the selection stay where they were");
        rig.up(40, bar.y + 4);
        rig.drag(bar.x, bar.bottom() - 1);
        assert_eq!(shown(&mut rig), (13, vec![3, 4]), "nothing is held after the release");

        // A press on the track brings the thumb there, held by its middle.
        rig.down(bar.x, bar.bottom() - 1);
        assert_eq!(shown(&mut rig), (31, vec![7, 8]));
        assert!(rig.text(80, 33).contains("40. Song 40"));
        rig.drag(bar.x, bar.y + 3);
        assert_eq!(shown(&mut rig), (9, vec![2, 3]));
        let by_scrollbar = rig.screen(80, 33);
        rig.drag(bar.x, bar.y);
        rig.up(bar.x, bar.y);
        assert_eq!(shown(&mut rig), (0, vec![0, 1]));

        // The wheel over the scrollbar scrolls the list, as it does beside it, and the
        // screen is the same however an offset was reached.
        for _ in 0..3 {
            rig.mouse(MouseEventKind::ScrollDown, bar.x, bar.y + 5, KeyModifiers::NONE);
        }
        assert_eq!(rig.app.scroll(), 9);
        assert_eq!(rig.app.player.volume(), volume);
        assert_eq!(rig.screen(80, 33), by_scrollbar);
        // A list between two places of the thumb is not moved by a click on the thumb.
        rig.mouse(MouseEventKind::ScrollDown, bar.x, bar.y, KeyModifiers::NONE);
        let between = shown(&mut rig);
        assert_eq!(between, (12, vec![3, 4]));
        rig.down(bar.x, bar.y + 4);
        rig.drag(bar.x - 1, bar.y + 4);
        rig.up(bar.x - 1, bar.y + 4);
        assert_eq!(shown(&mut rig), between);
        assert_eq!(state(&rig), held);

        // A list that comes to fit its rows while the thumb is held has nothing to drag.
        rig.down(bar.x, bar.y + 4);
        rig.app.player.playlist.remove_where(|entry| !entry.title.ends_with('1'));
        rig.drag(bar.x, bar.bottom() - 1);
        assert_eq!(shown(&mut rig), (0, vec![]));
        assert!(rig.app.hits().area_of(Target::PlaylistScrollbar).is_none());
        rig.drag(bar.x, bar.y);
        rig.up(bar.x, bar.y);
        assert_eq!(rig.app.player.playlist.len(), 4);
    }

    #[test]
    fn the_playlist_scrollbar_gives_way_to_menus_and_dialogs() {
        let mut rig = rig(0);
        let file = rig.music.path().join("t.wav");
        write_wav(&file, RATE, 3 * RATE as u64, |_| 0);
        let entries = (1..=40)
            .map(|n| crate::playlist::model::Entry::new(Location::File(file.clone()), format!("Song {n}"), Some(Duration::from_secs(61))))
            .collect();
        rig.app.player.playlist.add(entries);
        rig.screen(80, 33);
        let bar = rig.area(Target::PlaylistScrollbar);

        // The right button opens the playlist menu there, as anywhere in the pane.
        rig.mouse(MouseEventKind::Down(MouseButton::Right), bar.x, bar.y + 4, KeyModifiers::NONE);
        assert_eq!(rig.app.dialog(), Some(DialogKind::Menu(MenuKind::Playlist)));
        rig.press(KeyCode::Esc);
        // A press on the scrollbar beside an open menu puts the menu away and takes
        // hold of nothing.
        rig.click_on(Target::PlaylistButton(0));
        assert_eq!(rig.app.dialog(), Some(DialogKind::Menu(MenuKind::Add)));
        rig.screen(80, 33);
        assert!(!rig.area(Target::Dialog).contains((bar.x, bar.bottom() - 1).into()));
        rig.down(bar.x, bar.bottom() - 1);
        assert_eq!(rig.app.dialog(), None);
        rig.drag(bar.x, bar.y + 4);
        rig.up(bar.x, bar.y + 4);
        rig.screen(80, 33);
        assert_eq!(rig.app.scroll(), 0);

        // Under a dialog the scrollbar is out of reach.
        rig.press(KeyCode::F(1));
        assert_eq!(rig.app.dialog(), Some(DialogKind::Help));
        rig.screen(80, 33);
        for y in bar.y..bar.bottom() {
            rig.down(bar.x, y);
            rig.drag(bar.x, bar.bottom() - 1);
            rig.up(bar.x, bar.bottom() - 1);
        }
        rig.press(KeyCode::Esc);
        assert_eq!(rig.app.dialog(), None);
        rig.screen(80, 33);
        assert_eq!(rig.app.scroll(), 0);
    }

    #[test]
    fn main_pane_buttons_and_sliders_answer_clicks() {
        let mut rig = rig(0);
        let locations = (1..=3).map(|n| track(rig.music.path(), &format!("long{n}.wav"), 30)).collect();
        rig.app.player.add_locations(locations, false);
        rig.screen(80, 40);
        let state = |rig: &Rig| rig.app.player.state();
        let current = |rig: &Rig| rig.app.player.playlist.current();

        rig.click_on(Target::Play);
        assert_eq!(state(&rig), PlayState::Playing);
        rig.click_on(Target::Pause);
        assert_eq!(state(&rig), PlayState::Paused);
        rig.click_on(Target::Pause);
        assert_eq!(state(&rig), PlayState::Playing);
        rig.click_on(Target::Next);
        assert_eq!(current(&rig), Some(1));
        rig.click_on(Target::Previous);
        assert_eq!(current(&rig), Some(0));
        rig.click_on(Target::Stop);
        assert_eq!(state(&rig), PlayState::Stopped);
        rig.click_on(Target::Shuffle);
        assert!(rig.app.player.playlist.shuffle());
        rig.click_on(Target::Shuffle);
        rig.click_on(Target::Repeat);
        assert!(rig.app.player.playlist.repeat());
        rig.click_on(Target::Time);
        assert!(rig.app.player.config.time_remaining);
        rig.click_on(Target::Visualizer);
        assert_eq!(rig.app.player.config.vis_mode, VisMode::Scope);

        let volume = rig.area(Target::Volume);
        rig.click(volume.x, volume.y);
        assert_eq!(rig.app.player.volume(), 0);
        rig.click(volume.right() - 1, volume.y);
        assert_eq!(rig.app.player.volume(), 100);
        rig.down(volume.x, volume.y);
        rig.drag(volume.right() + 30, volume.y + 9);
        assert_eq!(rig.app.player.volume(), 100, "a drag past the end clamps");
        rig.drag(0, 0);
        assert_eq!(rig.app.player.volume(), 0);
        rig.up(0, 0);
        rig.mouse(MouseEventKind::ScrollUp, volume.x, volume.y, KeyModifiers::NONE);
        assert_eq!(rig.app.player.volume(), 2, "the wheel changes the volume");

        let balance = rig.area(Target::Balance);
        rig.click(balance.x, balance.y);
        assert_eq!(rig.app.player.balance(), -100);
        rig.click(balance.right() - 1, balance.y);
        assert_eq!(rig.app.player.balance(), 100);
        rig.click(balance.x + balance.width / 2, balance.y);
        assert_eq!(rig.app.player.balance(), 0);

        // The seek bar shows where it would go while held and seeks on release.
        rig.click_on(Target::Play);
        rig.run_until_audible();
        rig.screen(80, 40);
        let seek = rig.area(Target::Seek);
        rig.advance(Duration::from_secs(1));
        rig.down(seek.x + seek.width / 2, seek.y);
        let held = rig.app.status().unwrap().to_string();
        assert!(held.starts_with("Seek to: 0:1") && held.contains("/0:30 (5"), "{held}");
        assert!(rig.app.player.position() < Duration::from_secs(5), "no seek while the button is held");
        rig.drag(seek.right() + 50, 0);
        assert_eq!(rig.app.status(), Some("Seek to: 0:30/0:30 (100%)"));
        rig.drag(seek.x + seek.width / 4, seek.y + 3);
        rig.up(0, 0);
        let position = rig.app.player.position();
        assert!(position > Duration::from_secs(6) && position < Duration::from_secs(9), "{position:?}");
        assert_eq!(rig.app.status(), None);

        // The seek keys move by the configured step; a minute is always a minute.
        rig.app.execute(Action::SeekToTime(Duration::ZERO), rig.t);
        rig.app.player.config.seek_step_secs = 3;
        rig.press(KeyCode::Right);
        rig.press(KeyCode::Right);
        assert_eq!(rig.app.player.position(), Duration::from_secs(6));
        rig.press(KeyCode::Left);
        assert_eq!(rig.app.player.position(), Duration::from_secs(3));
        rig.key(KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(rig.app.player.position(), Duration::from_secs(30), "clamped to the end of the track");
        rig.click_on(Target::Stop);

        rig.click_on(Target::TogglePlaylist);
        assert_eq!(rig.app.layout().playlist, None);
        rig.click_on(Target::ToggleEqualizer);
        assert_eq!(rig.app.layout().equalizer, None);
        rig.screen(80, 40);
        rig.click_on(Target::Open);
        assert_eq!(rig.app.dialog(), Some(DialogKind::OpenFiles));
    }

    #[test]
    fn clicks_outside_every_widget_do_nothing() {
        let mut rig = rig(3);
        rig.app.player.config.show_playlist = false;
        rig.screen(200, 60);
        let before = (rig.app.player.volume(), rig.app.player.balance(), *rig.app.player.eq(), rig.app.focus());
        // Right of the capped panes and below them there is nothing.
        for (x, y) in [(150, 3), (199, 59), (0, 59), (150, 12), (5000, 5000)] {
            rig.click(x, y);
            rig.down(x, y);
            rig.drag(3, 3);
            rig.up(3, 3);
            rig.mouse(MouseEventKind::ScrollUp, x, y, KeyModifiers::NONE);
            rig.mouse(MouseEventKind::Down(MouseButton::Right), x, y, KeyModifiers::NONE);
            rig.mouse(MouseEventKind::Moved, x, y, KeyModifiers::NONE);
        }
        let after = (rig.app.player.volume(), rig.app.player.balance(), *rig.app.player.eq(), rig.app.focus());
        assert_eq!(before, after);
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        assert_eq!(rig.app.dialog(), None);

        // On a one-cell terminal only the compact bar's first cell exists.
        rig.screen(1, 1);
        for (x, y) in [(0, 0), (1, 1), (80, 24)] {
            rig.click(x, y);
            rig.down(x, y);
            rig.drag(40, 12);
            rig.up(40, 12);
            rig.mouse(MouseEventKind::ScrollDown, x, y, KeyModifiers::NONE);
        }
        rig.screen(1, 1);
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        assert_eq!(rig.app.dialog(), None);
    }

    #[test]
    fn menus_open_from_the_mouse_and_the_keys() {
        let mut rig = rig(3);
        rig.screen(80, 40);
        let right = |rig: &mut Rig, x: u16, y: u16| {
            rig.mouse(MouseEventKind::Down(MouseButton::Right), x, y, KeyModifiers::NONE);
        };
        let menu = |kind| Some(DialogKind::Menu(kind));

        // The right button opens the menu of what is under the pointer, at the pointer.
        let vis = rig.area(Target::Visualizer);
        right(&mut rig, vis.x + 3, vis.y);
        assert_eq!(rig.app.dialog(), menu(MenuKind::Visualizer));
        rig.screen(80, 40);
        let area = rig.area(Target::Dialog);
        assert_eq!((area.x, area.y), (vis.x + 3, vis.y + 1));
        // A press beside a menu puts it away and does nothing else.
        rig.click(78, 38);
        assert_eq!(rig.app.dialog(), None);
        assert_eq!(rig.app.focus(), Pane::Main);

        rig.screen(80, 40);
        let row = rig.area(Target::PlaylistRow(1));
        right(&mut rig, row.x + 4, row.y);
        assert_eq!(rig.app.dialog(), menu(MenuKind::Playlist));
        assert_eq!(rig.app.focus(), Pane::Playlist);
        right(&mut rig, 0, 0);
        assert_eq!(rig.app.dialog(), None, "the right button puts a menu away too");
        right(&mut rig, 60, 1);
        assert_eq!(rig.app.dialog(), menu(MenuKind::Main));

        // Settings change in place; the other menus open from the main one.
        rig.press(KeyCode::Char('s'));
        assert!(rig.app.player.playlist.shuffle());
        assert_eq!(rig.app.dialog(), menu(MenuKind::Main));
        assert!(rig.text(80, 40).contains("■ s  Shuffle"));
        rig.press(KeyCode::Char('v'));
        assert_eq!(rig.app.dialog(), menu(MenuKind::Visualizer));
        let defaults = Config::default();
        for c in "obfak".chars() {
            rig.press(KeyCode::Char(c));
        }
        let config = &rig.app.player.config;
        assert_eq!((config.vis_mode, config.scope_style, config.vis_style), (VisMode::Scope, ScopeStyle::Solid, VisStyle::Fire));
        assert_eq!(config.vis_falloff, next_speed(defaults.vis_falloff));
        assert_eq!(config.peak_falloff, next_speed(defaults.peak_falloff));
        assert_eq!(rig.app.dialog(), menu(MenuKind::Visualizer));
        rig.press(KeyCode::Esc);

        // The letters beside the display.
        for (target, dialog) in [
            (Target::MainMenu, DialogKind::Menu(MenuKind::Main)),
            (Target::VisMenu, DialogKind::Menu(MenuKind::Visualizer)),
            (Target::FileInfo, DialogKind::FileInfo),
        ] {
            rig.screen(80, 40);
            rig.click_on(target);
            assert_eq!(rig.app.dialog(), Some(dialog));
            rig.press(KeyCode::Esc);
        }

        // The keys: the playlist has its own menu on the key that opens the main one.
        rig.app.execute(Action::Focus(Pane::Main), rig.t);
        rig.key(KeyCode::Char('f'), KeyModifiers::ALT);
        assert_eq!(rig.app.dialog(), menu(MenuKind::Main));
        rig.press(KeyCode::Esc);
        rig.key(KeyCode::Char('k'), KeyModifiers::ALT);
        assert_eq!(rig.app.dialog(), menu(MenuKind::Visualizer));
        rig.press(KeyCode::Esc);
        rig.press(KeyCode::Char('m'));
        assert_eq!(rig.app.dialog(), menu(MenuKind::Main));
        rig.press(KeyCode::Esc);
        rig.app.execute(Action::Focus(Pane::Playlist), rig.t);
        rig.press(KeyCode::F(9));
        assert_eq!(rig.app.dialog(), menu(MenuKind::Playlist));
    }

    #[test]
    fn shift_and_ctrl_give_the_transport_buttons_other_meanings() {
        let mut rig = rig(3);
        rig.screen(80, 40);
        let click = |rig: &mut Rig, target: Target, modifiers: KeyModifiers| {
            let area = rig.area(target);
            rig.advance(Duration::from_secs(1));
            rig.mouse(MouseEventKind::Down(MouseButton::Left), area.x, area.y, modifiers);
            rig.mouse(MouseEventKind::Up(MouseButton::Left), area.x, area.y, modifiers);
        };
        click(&mut rig, Target::Next, KeyModifiers::CONTROL);
        assert_eq!(rig.app.player.playlist.current(), Some(2), "the end of the list");
        click(&mut rig, Target::Previous, KeyModifiers::CONTROL);
        assert_eq!(rig.app.player.playlist.current(), Some(0), "the start of the list");
        click(&mut rig, Target::Stop, KeyModifiers::CONTROL);
        assert!(rig.app.player.playlist.stop_after_current());
        click(&mut rig, Target::Stop, KeyModifiers::CONTROL);
        assert!(!rig.app.player.playlist.stop_after_current());
        for (target, modifiers, dialog) in [
            (Target::Open, KeyModifiers::SHIFT, DialogKind::AddFolder),
            (Target::Open, KeyModifiers::CONTROL, DialogKind::AddUrl),
            (Target::Play, KeyModifiers::SHIFT, DialogKind::OpenFiles),
            (Target::Play, KeyModifiers::CONTROL, DialogKind::AddUrl),
        ] {
            click(&mut rig, target, modifiers);
            assert_eq!(rig.app.dialog(), Some(dialog));
            rig.press(KeyCode::Esc);
        }
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        // A used button shows it for a moment.
        click(&mut rig, Target::Next, KeyModifiers::NONE);
        let next = rig.area(Target::Next);
        let face = |rig: &mut Rig| {
            rig.screen(80, 40);
            let mut buf = Buffer::empty(Rect::new(0, 0, 80, 40));
            let full = buf.area;
            rig.app.draw(&mut buf, full, rig.t);
            buf[(next.x, next.y)].bg
        };
        let theme = theme::by_name("classic");
        assert_eq!(face(&mut rig), theme.button_pressed);
        rig.advance(PRESS_TIME);
        assert_eq!(face(&mut rig), theme.button);
    }

    #[test]
    fn dialogs_take_the_keys_and_their_actions_reach_the_player() {
        let mut rig = rig(12);
        rig.screen(80, 40);
        rig.press(KeyCode::Char('j'));
        assert_eq!(rig.app.dialog(), Some(DialogKind::JumpToFile));
        // While a dialog is open, letters are text and not transport keys.
        rig.type_text("x");
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        rig.press(KeyCode::Backspace);
        rig.type_text("12");
        assert!(rig.text(80, 40).contains("12. 12"));
        rig.press(KeyCode::Enter);
        assert_eq!(rig.app.dialog(), None);
        assert_eq!(rig.app.player.state(), PlayState::Playing);
        assert_eq!(rig.app.player.playlist.current(), Some(11));

        rig.press(KeyCode::Char('j'));
        rig.type_text("3");
        rig.press(KeyCode::Esc);
        assert_eq!(rig.app.dialog(), None);
        assert_eq!(rig.app.player.playlist.current(), Some(11), "Escape changes nothing");

        // Help lists the keys; file info describes the current track.
        rig.press(KeyCode::F(1));
        let help = rig.text(80, 40);
        assert!(help.contains("Previous track") || help.contains("Playback"), "{help}");
        rig.press(KeyCode::Esc);
        rig.run_until_audible();
        rig.press(KeyCode::Char('i'));
        let info = rig.text(100, 40);
        // The location is not looked for by its file name: the temporary folder can have a path
        // too long to show whole (it does on macOS), and the name is the part that gets cut.
        assert!(info.lines().any(|line| line.contains("Entry") && line.contains(": 12")), "{info}");
        assert!(info.contains("Location") && info.contains("Length") && info.contains("Codec"), "{info}");
        rig.press(KeyCode::Esc);

        // Pasted text goes to the dialog's field and not to the playlist.
        rig.press(KeyCode::Char('u'));
        assert_eq!(rig.app.dialog(), Some(DialogKind::AddUrl));
        rig.app.handle_event(Event::Paste("http://radio.example/live\r\nignored".into()), rig.t);
        assert_eq!(rig.app.player.playlist.len(), 12);
        rig.press(KeyCode::Enter);
        assert_eq!(rig.app.dialog(), None);
        assert_eq!(rig.app.player.playlist.len(), 13);
        assert!(rig.app.player.playlist.get(12).unwrap().location.is_url());
        assert_eq!(rig.app.status(), Some("Added 1 entry"));

        // Key releases are ignored everywhere.
        let mut release = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        rig.app.handle_event(Event::Key(release), rig.t);
        assert_eq!(rig.app.player.state(), PlayState::Playing);
        rig.press(KeyCode::Char('v'));
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
    }

    #[test]
    fn play_with_an_empty_playlist_offers_to_open_files() {
        let mut rig = rig(0);
        rig.screen(80, 24);
        assert!(rig.text(80, 24).contains("Playlist is empty"));
        rig.press(KeyCode::Char('x'));
        assert_eq!(rig.app.dialog(), Some(DialogKind::OpenFiles));
        rig.press(KeyCode::Esc);
        rig.press(KeyCode::Char('i'));
        assert_eq!(rig.app.dialog(), None);
        assert_eq!(rig.app.status(), Some("No track to show"));
        for code in [KeyCode::Enter, KeyCode::Delete, KeyCode::Down, KeyCode::End, KeyCode::PageDown, KeyCode::Char(' ')] {
            rig.app.focus = Pane::Playlist;
            rig.press(code);
        }
        rig.screen(80, 24);
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
    }

    fn spotify_track(n: usize) -> spotify::Track {
        spotify::Track {
            uri: format!("spotify:track:{n:022}"),
            title: format!("Artist - Song {n}"),
            duration: Some(Duration::from_secs(200)),
        }
    }

    /// A rig whose player talks to a scripted Spotify.
    fn spotify_rig(files: usize) -> (Rig, spotify::testing::Scripted) {
        let mut rig = rig(files);
        let scripted = spotify::testing::Scripted::default();
        rig.app.player.set_spotify(Box::new(scripted.clone()));
        (rig, scripted)
    }

    #[test]
    fn a_spotify_playlist_is_loaded_from_the_add_menu() {
        use spotify::{PlaylistSummary, Stage, Update};
        let (mut rig, scripted) = spotify_rig(2);
        rig.screen(80, 24);
        rig.app.execute(Action::Play, rig.t);
        rig.run_until_audible();
        rig.advance(Duration::from_secs(1));
        assert_eq!(scripted.requests(), [], "nothing reaches for Spotify until its playlists are asked for");

        rig.click_on(Target::PlaylistButton(0));
        assert_eq!(rig.app.dialog(), Some(DialogKind::Menu(MenuKind::Add)));
        assert!(rig.text(80, 24).contains("y  Spotify playlist"));
        rig.press(KeyCode::Char('y'));
        assert_eq!(rig.app.dialog(), Some(DialogKind::SpotifyPlaylists));
        assert_eq!(scripted.requests(), [Request::Open]);
        assert!(rig.text(80, 24).contains("Loading your playlists"));

        // Not signed in: the client id is asked for, and the browser waited for.
        scripted.report(Update::Stage(Stage::SignedOut { client_id: None, error: None }));
        assert!(rig.text(80, 24).contains("Client ID"));
        rig.type_text("3F9A1C0BE27D4458A6C1F09D73E5B812");
        rig.press(KeyCode::Enter);
        assert_eq!(scripted.requests(), [Request::SignIn { client_id: "3f9a1c0be27d4458a6c1f09d73e5b812".into() }]);
        assert_eq!(rig.app.dialog(), Some(DialogKind::SpotifyPlaylists));
        scripted.report(Update::Stage(Stage::WaitingForBrowser { address: "http://127.0.0.1:8898/".into() }));
        assert!(rig.text(80, 24).contains("http://127.0.0.1:8898/"));
        rig.press(KeyCode::Esc);
        assert_eq!((rig.app.dialog(), scripted.requests()), (None, vec![Request::Cancel]));

        // Signed in: the playlists, and Enter loads the one under the highlight.
        rig.app.execute(Action::OpenDialog(DialogKind::SpotifyPlaylists), rig.t);
        let lists = vec![
            PlaylistSummary { id: "liked".into(), name: "Liked Songs".into(), owner: None, tracks: None },
            PlaylistSummary { id: "p1".into(), name: "Road trip".into(), owner: Some("Sam".into()), tracks: Some(3) },
        ];
        scripted.report(Update::Stage(Stage::Playlists(lists)));
        let text = rig.text(80, 24);
        assert!(text.contains("Liked Songs") && text.contains("Road trip") && text.contains("by Sam"), "{text}");
        rig.press(KeyCode::Down);
        rig.press(KeyCode::Enter);
        assert_eq!(scripted.requests(), [Request::Open, Request::Import { id: "p1".into(), name: "Road trip".into() }]);
        scripted.report(Update::Stage(Stage::LoadingTracks { name: "Road trip".into(), done: 100, total: Some(250) }));
        assert!(rig.text(80, 24).contains("100 of 250 tracks"));
        assert_eq!(rig.app.player.playlist.len(), 2, "the old playlist stays until every track has arrived");
        assert_eq!(rig.app.player.state(), PlayState::Playing);

        scripted.report(Update::Imported { name: "Road trip".into(), tracks: (1..=3).map(spotify_track).collect(), skipped: 1 });
        let screen = rig.screen(80, 24);
        assert_eq!(rig.app.dialog(), None, "the dialog closes when the playlist is there");
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        assert_eq!((rig.app.player.playlist.len(), rig.app.player.playlist.cursor()), (3, 0));
        assert_eq!(rig.app.status(), Some("Loaded 3 Spotify tracks, left out 1"));
        assert!(screen.iter().any(|row| row.starts_with("└─ 3 Spotify tracks ─")), "{screen:#?}");
        assert!(screen.iter().any(|row| row.contains("1. Artist - Song 1")), "{screen:#?}");
        assert_eq!(scripted.requests(), []);
    }

    #[test]
    fn a_spotify_track_shows_what_is_known_of_it() {
        use spotify::Update;
        let (mut rig, scripted) = spotify_rig(0);
        scripted.report(Update::Imported { name: "Mix".into(), tracks: (1..=3).map(spotify_track).collect(), skipped: 0 });
        rig.screen(80, 24);
        rig.app.execute(Action::Play, rig.t);
        scripted.report(Update::Started { id: 1, device: "Desk".into(), volume: Some(55) });
        scripted.at(65);
        let screen = rig.screen(80, 24);
        let facts = screen.iter().find(|row| row.contains("kbps")).unwrap();
        assert!(!facts.chars().any(|c| c.is_ascii_digit()), "no bitrate and no sample rate are known: {facts}");
        assert_eq!(rig.app.player.time_text(), "1:05", "the time is the device's");
        assert_eq!(rig.app.player.volume(), 55);

        // The slider shows the device's volume: what it reported, and what is set here.
        let slider = |rig: &mut Rig| {
            let area = rig.area(Target::Volume);
            let row = rig.screen(80, 24).swap_remove(area.y as usize);
            row.chars().skip(area.x as usize).take(area.width as usize).collect::<String>()
        };
        let at_55 = slider(&mut rig);
        scripted.report(Update::Volume(5));
        let at_5 = slider(&mut rig);
        assert_ne!(at_5, at_55, "a volume set in the Spotify app moves the slider");
        rig.app.execute(Action::SetVolume(0.55), rig.t);
        assert_eq!(slider(&mut rig), at_55, "and so does one set here");
        assert_eq!(rig.app.player.config.volume, 78, "Ampline's own volume is left alone");

        rig.app.execute(Action::OpenDialog(DialogKind::FileInfo), rig.t);
        let text = rig.text(80, 24);
        assert!(text.contains("spotify:track:0000000000000000000001") && text.contains("Plays on") && text.contains("Desk"), "{text}");
        assert!(!text.contains("Codec") && !text.contains("Seekable"), "{text}");
        rig.press(KeyCode::Esc);

        // What needs a file says so, and leaves the playlist alone.
        rig.app.execute(Action::Sort(SortKey::FileName), rig.t);
        assert_eq!(rig.app.status(), Some("Spotify tracks have no file names"));
        rig.app.execute(Action::Sort(SortKey::Path), rig.t);
        rig.app.execute(Action::RemoveMissing, rig.t);
        assert_eq!(rig.app.player.playlist.len(), 3);
        assert_eq!(rig.app.player.playlist.get(0).unwrap().title, "Artist - Song 1");
        rig.app.execute(Action::SaveAutoPreset, rig.t);
        assert_eq!(rig.app.status(), Some("EQ has no effect on Spotify tracks"));

        // Files do not join a Spotify playlist, whichever way they come.
        let file = track(rig.music.path(), "x.wav", 1);
        rig.advance(NOTICE_TIME);
        rig.app.execute(Action::AddLocations { locations: vec![file], replace: false }, rig.t);
        rig.app.handle_event(Event::Paste("http://radio.example/a".into()), rig.t);
        rig.screen(80, 24);
        assert_eq!(rig.app.status(), Some("Clear the Spotify playlist first"));
        assert_eq!(rig.app.player.playlist.len(), 3);
    }

    #[test]
    fn playing_without_a_sign_in_offers_the_sign_in() {
        use spotify::Update;
        let (mut rig, scripted) = spotify_rig(0);
        scripted.report(Update::Imported { name: "Mix".into(), tracks: (1..=2).map(spotify_track).collect(), skipped: 0 });
        rig.screen(80, 24);
        rig.app.execute(Action::Play, rig.t);
        scripted.requests();
        scripted.report(Update::SignInNeeded { id: 1 });
        rig.screen(80, 24);
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        assert_eq!(rig.app.dialog(), Some(DialogKind::SpotifyPlaylists));
        assert_eq!(rig.app.status(), Some("Sign in to Spotify to play this"));
        assert_eq!(scripted.requests(), [Request::Stop, Request::Open]);

        // A dialog the user is in is not replaced.
        rig.press(KeyCode::Esc);
        rig.app.execute(Action::Play, rig.t);
        rig.app.execute(Action::OpenDialog(DialogKind::Help), rig.t);
        scripted.report(Update::SignInNeeded { id: 2 });
        rig.screen(80, 24);
        assert_eq!(rig.app.dialog(), Some(DialogKind::Help));
    }

    #[test]
    fn pasted_paths_are_added_like_dropped_files() {
        let mut rig = rig(2);
        let one = rig.music.path().join("1.wav");
        let text = format!("\"{}\"\n  http://radio.example/a  \n\n{}\n'{}'\nbad\u{1b}[2Jname\n", one.display(), rig.music.path().join("gone.wav").display(), one.display());
        rig.app.handle_event(Event::Paste(text), rig.t);
        assert_eq!(rig.app.player.playlist.len(), 5, "two copies of the file and the address; missing files are left out");
        assert_eq!(rig.app.player.state(), PlayState::Stopped);
        assert_eq!(rig.app.player.playlist.cursor(), 2, "the cursor goes to the first new entry");
        rig.app.handle_event(Event::Paste("nothing here".into()), rig.t);
        assert_eq!(rig.app.player.playlist.len(), 5);
        rig.app.handle_event(Event::FocusGained, rig.t);
        rig.app.handle_event(Event::Resize(10, 10), rig.t);
    }

    #[test]
    fn errors_and_notices_show_in_the_title_line_one_after_another() {
        let mut rig = rig(1);
        rig.app.player.notice("first\u{1b}[31m notice");
        rig.app.player.notice("second notice");
        assert!(rig.screen(80, 24)[1].contains("first[31m notice") || rig.screen(80, 24)[1].contains("first notice"));
        assert!(!rig.text(80, 24).contains('\u{1b}'), "escape characters never reach the screen");
        rig.advance(NOTICE_TIME);
        assert!(rig.screen(80, 24)[1].contains("second notice"));
        rig.advance(NOTICE_TIME);
        let title = rig.screen(80, 24)[1].clone();
        assert!(title.contains("1. 1 (0:03)"), "{title}");

        rig.app.execute(Action::LoadPlaylistFile(rig.music.path().join("missing.m3u")), rig.t);
        let status = rig.app.status().unwrap().to_string();
        assert!(status.contains("missing.m3u"), "{status}");
        assert_eq!(rig.app.player.playlist.len(), 1, "a failed load leaves the playlist alone");
        rig.app.execute(Action::ImportPresets(rig.music.path().join("missing.eqf")), rig.t);
        assert!(rig.app.status().unwrap().contains("missing.eqf"));
        let saved = rig.music.path().join("out.m3u8");
        rig.app.execute(Action::SavePlaylistFile(saved.clone()), rig.t);
        assert!(saved.is_file());
        assert!(rig.app.status().unwrap().starts_with("Saved "));
        assert_eq!(rig.app.player.config.last_dir.as_deref(), Some(rig.music.path()));
    }

    #[test]
    fn quitting_saves_the_session() {
        let mut rig = rig(2);
        rig.screen(80, 24);
        rig.press(KeyCode::F(6));
        rig.key(KeyCode::Char('q'), KeyModifiers::CONTROL);
        assert!(rig.app.should_quit());
        rig.app.save().unwrap();
        let dir = rig._config.path();
        let (config, note) = Config::load(dir);
        assert_eq!(note, LoadNote::Loaded);
        assert_eq!(config.theme, "amber");
        let list = std::fs::read_to_string(dir.join(crate::config::PLAYLIST_FILE)).unwrap();
        assert!(list.contains("1.wav") && list.contains("2.wav"));
    }

    fn args(dir: &Path, rest: &[&std::ffi::OsStr]) -> Args {
        let mut all: Vec<std::ffi::OsString> = vec!["--config-dir".into(), dir.into()];
        all.extend(rest.iter().map(|a| a.to_os_string()));
        match crate::cli::parse(all).unwrap() {
            crate::cli::Parsed::Run(args) => args,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn startup_honors_the_command_line() {
        let music = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        let manual = Some(OutputKind::Manual { sample_rate: RATE });
        let a = track(music.path(), "a.wav", 1);
        let b = track(music.path(), "b.wav", 1);
        let (Location::File(a), Location::File(b)) = (a, b) else { unreachable!() };

        let error = start(&args(config.path(), &["--theme".as_ref(), "neon\u{1b}[2J".as_ref()]), manual).err().unwrap();
        let message = format!("{error:#}");
        assert!(message.contains("unknown theme") && message.contains("classic, amber") && !message.contains('\u{1b}'), "{message}");

        // Files on the command line replace the playlist and play.
        let mut app = start(&args(config.path(), &["--theme".as_ref(), "ICE".as_ref(), a.as_os_str()]), manual).unwrap();
        assert_eq!(app.player.config.theme, "ice");
        assert_eq!(app.player.playlist.len(), 1);
        assert_eq!(app.player.state(), PlayState::Playing);
        app.save().unwrap();
        drop(app);

        // The next start restores the playlist, stopped. The theme from the command
        // line was for that session only, unless the user then picks one in the player.
        let app = start(&args(config.path(), &[]), manual).unwrap();
        assert_eq!((app.player.playlist.len(), app.player.state()), (1, PlayState::Stopped));
        assert_eq!(app.player.config.theme, "classic");
        drop(app);
        let mut app = start(&args(config.path(), &["--theme".as_ref(), "ice".as_ref()]), manual).unwrap();
        app.execute(Action::NextTheme, Instant::now());
        assert_eq!(app.player.config.theme, "mono");
        app.save().unwrap();
        drop(app);
        app = start(&args(config.path(), &[]), manual).unwrap();
        assert_eq!(app.player.config.theme, "mono");
        drop(app);
        // With --enqueue, items are appended.
        let app = start(&args(config.path(), &["-e".as_ref(), b.as_os_str(), "http://radio.example/x".as_ref()]), manual).unwrap();
        assert_eq!((app.player.playlist.len(), app.player.state()), (3, PlayState::Stopped));
        drop(app);

        // Nothing playable and unreadable settings are reported, not fatal.
        std::fs::write(config.path().join(crate::config::CONFIG_FILE), "volume = [not toml").unwrap();
        let missing = music.path().join("empty");
        std::fs::create_dir(&missing).unwrap();
        let mut app = start(&args(config.path(), &[missing.as_os_str()]), manual).unwrap();
        assert_eq!(app.player.config.volume, 78);
        let now = Instant::now();
        app.tick(now);
        assert!(app.status().unwrap().starts_with("Settings could not be read"), "{:?}", app.status());
        app.tick(now + NOTICE_TIME);
        assert_eq!(app.status(), Some("Nothing playable was found on the command line"));
        // The null output works as a stand-in for a sound card.
        let mut app = start(&args(config.path(), &["--null-audio".as_ref(), a.as_os_str()]), None).unwrap();
        let begun = Instant::now();
        while app.player.info().is_none() {
            app.tick(Instant::now());
            assert!(begun.elapsed() < Duration::from_secs(10), "the null output never played");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_last_background_panic_is_kept_for_the_exit_message() {
        note_background_panic("first".to_string());
        note_background_panic("second".to_string());
        assert_eq!(background_panic().as_deref(), Some("second"));
    }

    #[test]
    fn leaving_releases_the_mouse_and_paste_modes() {
        let mut out = Vec::new();
        leave_modes(&mut out);
        let text = String::from_utf8_lossy(&out);
        // On Windows the mouse is released through the console API, and without a
        // console nothing can be written at all.
        if cfg!(not(windows)) {
            assert!(text.contains("\u{1b}[?1000l"), "mouse reporting off: {text:?}");
        }
        if cfg!(not(windows)) || !out.is_empty() {
            assert!(text.contains("\u{1b}[?2004l"), "bracketed paste off: {text:?}");
        }
    }
}
