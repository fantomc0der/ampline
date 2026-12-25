//! The scenes the screenshot tool can draw. An app scene runs the whole program and
//! presses keys. A sheet draws panes directly, several states to a picture, for states
//! the program takes long to reach: the seek bar near the end of a track, every digit
//! of the time, an equalizer knob at every height.

use std::path::Path;
use std::time::Duration;

use ampline::config::{Config, VisStyle};
use ampline::core::{EQ_BANDS, EqSettings, Location};
use ampline::playlist::model::{Entry, Playlist};
use ampline::spotify::{PlaylistSummary, Stage};
use ampline::ui::action::DialogKind;
use ampline::ui::dialogs::{Dialog, DialogContext};
use ampline::ui::eq_pane::{self, EqView};
use ampline::ui::hit::HitMap;
use ampline::ui::layout::{EQ_HEIGHT, MAIN_HEIGHT, MAIN_TALL};
use ampline::ui::main_pane::{self, MainView, Status, VisData};
use ampline::ui::playlist_pane::{self, PlaylistView};
use ampline::ui::theme::Theme;
use ampline::ui::widgets;
use ampline::vis::Bar;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;

/// One thing done to the program before its picture is taken.
#[derive(Clone, Copy)]
pub enum Step {
    Key(KeyCode, KeyModifiers),
    /// A press of the right mouse button on a cell.
    RightClick(u16, u16),
}

pub enum Kind {
    /// The whole program. `items` gives it a playlist, which starts playing. The steps
    /// run at once, the program then runs for `settle_ms`, and `late` runs right before
    /// the picture.
    App { items: bool, steps: Vec<Step>, late: Vec<Step>, settle_ms: u64 },
    /// Panes drawn directly into a buffer of the scene's size.
    Sheet(fn(&mut Buffer, &Theme)),
}

pub struct Scene {
    pub name: String,
    /// Columns and rows of the terminal.
    pub size: (u16, u16),
    pub theme: &'static str,
    pub kind: Kind,
}

fn k(c: char) -> Step {
    Step::Key(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> Step {
    Step::Key(c, KeyModifiers::NONE)
}

fn app(name: &str, size: (u16, u16), steps: Vec<Step>) -> Scene {
    Scene {
        name: name.to_string(),
        size,
        theme: "classic",
        kind: Kind::App { items: true, steps, late: Vec::new(), settle_ms: 900 },
    }
}

fn sheet(name: &str, size: (u16, u16), draw: fn(&mut Buffer, &Theme)) -> Scene {
    Scene { name: name.to_string(), size, theme: "classic", kind: Kind::Sheet(draw) }
}

/// Keys that turn the equalizer on and leave its knobs between rows.
fn uneven_equalizer() -> Vec<Step> {
    let mut steps = vec![code(KeyCode::Tab), k('n')];
    steps.extend("1112233ee000099`".chars().map(k));
    steps
}

pub fn all() -> Vec<Scene> {
    let tab = code(KeyCode::Tab);
    let down = code(KeyCode::Down);
    let alt = |c| Step::Key(KeyCode::Char(c), KeyModifiers::ALT);
    let with_settle = |mut scene: Scene, ms: u64| {
        if let Kind::App { settle_ms, .. } = &mut scene.kind {
            *settle_ms = ms;
        }
        scene
    };

    let mut all = vec![
        app("playing-80x30", (80, 30), vec![]),
        app("playing-80x24", (80, 24), vec![]),
        app("playing-120x30", (120, 30), vec![]),
        with_settle(app("stopped-80x30", (80, 30), vec![k('v')]), 300),
        Scene {
            kind: Kind::App { items: false, steps: vec![], late: vec![], settle_ms: 200 },
            ..app("empty-80x30", (80, 30), vec![])
        },
        app(
            "playlist-focus-100x36",
            (100, 36),
            vec![tab, tab, down, down, Step::Key(KeyCode::Down, KeyModifiers::SHIFT), k('q'), k('s'), k('r')],
        ),
        app("eq-focus-100x36", (100, 36), uneven_equalizer()),
        app("scope-80x30", (80, 30), vec![code(KeyCode::F(5))]),
        app("compact-80x12", (80, 12), vec![Step::Key(KeyCode::Char('w'), KeyModifiers::CONTROL)]),
        app("small-60x20", (60, 20), vec![]),
        app("small-44x12", (44, 12), vec![]),
        app("wide-140x40", (140, 40), vec![]),
        app("menu-main", (80, 30), vec![k('m')]),
        app("menu-vis", (80, 30), vec![alt('k'), k('f')]),
        app("menu-playlist", (80, 30), vec![tab, tab, k('m')]),
        app("menu-context", (100, 36), vec![Step::RightClick(60, 12)]),
        app("presets", (80, 30), vec![tab, k('s')]),
        app("presets-over-eq", (100, 36), [uneven_equalizer(), vec![k('s')]].concat()),
        app("help-over-eq", (100, 36), [uneven_equalizer(), vec![code(KeyCode::F(1))]].concat()),
        app("jump", (80, 30), vec![k('j'), k('n'), k('i')]),
        app("file-info", (80, 30), vec![Step::Key(KeyCode::Char('3'), KeyModifiers::ALT)]),
        app("open-files", (100, 36), vec![k('l')]),
        app("add-folder", (80, 24), vec![Step::Key(KeyCode::Char('L'), KeyModifiers::SHIFT), down, k(' ')]),
        sheet("sheet-seek", (80, 6 * MAIN_TALL), seek_sheet),
        sheet("sheet-digits", (64, 16), digits_sheet),
        sheet("sheet-main-tall", (110, 6 * MAIN_TALL), |buf, theme| main_sizes(buf, theme, MAIN_TALL)),
        sheet("sheet-main-short", (110, 6 * MAIN_HEIGHT), |buf, theme| main_sizes(buf, theme, MAIN_HEIGHT)),
        sheet("sheet-eq", (110, 4 * EQ_HEIGHT), eq_sheet),
        sheet("spotify-setup", (80, 24), |buf, theme| spotify(buf, theme, signed_out(None, None))),
        sheet("spotify-setup-44x12", (44, 12), |buf, theme| spotify(buf, theme, signed_out(None, None))),
        sheet("spotify-signin", (80, 24), |buf, theme| {
            let id = Some("3f9a1c0be27d4458a6c1f09d73e5b812");
            spotify(buf, theme, signed_out(id, Some("Spotify did not accept the sign-in")));
        }),
        sheet("spotify-waiting", (80, 24), |buf, theme| {
            spotify(buf, theme, Stage::WaitingForBrowser { address: "http://127.0.0.1:8898/".into() });
        }),
        sheet("spotify-list", (80, 24), |buf, theme| spotify(buf, theme, playlists())),
        sheet("spotify-list-44x12", (44, 12), |buf, theme| spotify(buf, theme, playlists())),
        sheet("spotify-loading", (80, 24), |buf, theme| {
            spotify(buf, theme, Stage::LoadingTracks { name: "Night Drive".into(), done: 200, total: Some(431) });
        }),
        sheet("spotify-error", (80, 24), |buf, theme| {
            let message = "Spotify: the account may not use this app. Add it under User Management on the dashboard, \
                           then try again.";
            spotify(buf, theme, Stage::Failed(message.into()));
        }),
        Scene { theme: "mono", ..sheet("spotify-list-mono", (80, 24), |buf, theme| spotify(buf, theme, playlists())) },
        sheet("spotify-playing", (80, MAIN_HEIGHT + 9), spotify_playing),
        Scene { theme: "mono", ..sheet("spotify-playing-mono", (80, MAIN_HEIGHT + 9), spotify_playing) },
    ];

    // The picture in the README: the Rock preset, repeat on, a few seconds into a track.
    let mut readme = vec![tab, k('n'), k('s')];
    readme.extend(std::iter::repeat_n(down, 13));
    readme.extend([code(KeyCode::Enter), tab, tab, k('r')]);
    all.push(with_settle(app("readme", (90, 36), readme), 6200));

    for theme in ["amber", "ice", "mono"] {
        all.push(Scene { theme, ..app(&format!("theme-{theme}"), (80, 30), vec![]) });
        all.push(Scene { theme, ..sheet(&format!("sheet-seek-{theme}"), (80, 6 * MAIN_TALL), seek_sheet) });
    }
    all
}

fn signed_out(client_id: Option<&str>, error: Option<&str>) -> Stage {
    Stage::SignedOut { client_id: client_id.map(str::to_string), error: error.map(str::to_string) }
}

fn playlists() -> Stage {
    let lists = [
        ("Liked Songs", None, 1284),
        ("Night Drive", None, 62),
        ("Morning Coffee", Some("Harbor Radio"), 48),
        ("Deep Focus for Long Afternoons at the Desk, Rain and Quiet Piano Edition, Volume Two", None, 310),
        ("Road Trip", None, 97),
        ("Basement Tapes", Some("Ostinato Club"), 23),
        ("Sunday Records", None, 150),
        ("Workout", Some("Paper Lanterns"), 41),
    ];
    let summary = |(i, (name, owner, tracks)): (usize, (&str, Option<&str>, usize))| PlaylistSummary {
        id: i.to_string(),
        name: name.to_string(),
        owner: owner.map(str::to_string),
        tracks: Some(tracks),
    };
    Stage::Playlists(lists.into_iter().enumerate().map(summary).collect())
}

/// The Spotify playlists dialog at one stage of the way to a playlist.
fn spotify(buf: &mut Buffer, theme: &Theme, stage: Stage) {
    let playlist = Playlist::with_seed(1);
    let config = Config::default();
    let ctx = DialogContext {
        playlist: &playlist,
        config: &config,
        user_presets: &[],
        anchor: None,
        start_dir: Path::new("."),
        help: &[],
        info: &[],
        duration: None,
        spotify: &stage,
    };
    let full = buf.area;
    Dialog::open(DialogKind::SpotifyPlaylists, &ctx).render(buf, full, theme, &mut HitMap::default(), &ctx);
}

/// A Spotify track playing: the main pane knows its time and its title and nothing of
/// its sound, and the playlist says where its tracks come from.
fn spotify_playing(buf: &mut Buffer, theme: &Theme) {
    let quiet = vec![Bar { level: 0.0, peak: 0.0 }; main_pane::SPECTRUM_BARS];
    let view = MainView {
        title: "2. Paper Lanterns - Low Tide (3:36)",
        kbps: None,
        khz: None,
        channels: Some(0),
        vis: VisData::Spectrum { bars: &quiet, peaks: true, style: VisStyle::Normal },
        repeat: false,
        equalizer_shown: false,
        ..main_view("1:12", Some(0.33), &quiet)
    };
    let full = buf.area;
    let mut hits = HitMap::default();
    main_pane::render(buf, Rect { height: MAIN_HEIGHT, ..full }, &view, theme, &mut hits);

    let titles = [
        ("Harbor Radio - Night Ferry", 251),
        ("Paper Lanterns - Low Tide", 216),
        ("Ostinato Club - Second Floor", 187),
        ("Vector Bloom - Signal From Nowhere", 164),
        ("Harbor Radio - Slow Lights", 302),
        ("Glasshouse Choir - Morning After Rain", 229),
        ("Ostinato Club - Stairwell", 198),
    ];
    let mut playlist = Playlist::with_seed(1);
    let entries = titles.iter().enumerate().map(|(i, (title, secs))| {
        let uri = format!("spotify:track:{:022}", i + 1);
        Entry::new(Location::Spotify(uri), title.to_string(), Some(Duration::from_secs(*secs)))
    });
    playlist.add(entries.collect());
    playlist.set_current(Some(1));
    playlist.set_cursor(1);
    let list = PlaylistView { playlist: &playlist, scroll: 0, focused: false };
    let below = Rect { y: full.y + MAIN_HEIGHT, height: full.height - MAIN_HEIGHT, ..full };
    playlist_pane::render(buf, below, &list, theme, &mut hits);
}

/// A spectrum that looks like music: strong lows falling away to the highs.
fn bars() -> Vec<Bar> {
    (0..main_pane::SPECTRUM_BARS)
        .map(|i| {
            let x = i as f32 / (main_pane::SPECTRUM_BARS - 1) as f32;
            let level = (1.0 - x).powf(1.4) * (0.75 + 0.25 * (i as f32 * 1.9).sin());
            Bar { level, peak: (level + 0.12).min(1.0) }
        })
        .collect()
}

fn main_view<'a>(time: &'a str, seek: Option<f32>, bars: &'a [Bar]) -> MainView<'a> {
    MainView {
        status: Status::Playing,
        time,
        title: "7. Vector Bloom - Signal From Nowhere (2:44)",
        title_step: 0,
        kbps: Some(128),
        khz: Some(44),
        channels: Some(2),
        vis: VisData::Spectrum { bars, peaks: true, style: VisStyle::Normal },
        seek,
        volume: 0.8,
        balance: 0.0,
        shuffle: false,
        repeat: true,
        manual_advance: false,
        stop_after_current: false,
        equalizer_shown: true,
        playlist_shown: true,
        focused: true,
        pressed: None,
    }
}

/// The main pane with the seek thumb in six places: under the display, under the
/// volume knob, between cells, over each group of buttons, and at both ends. The times
/// between them show every digit.
fn seek_sheet(buf: &mut Buffer, theme: &Theme) {
    let bars = bars();
    let states = [
        ("00:34", Some(0.0), 0.8, Status::Paused),
        ("01:46", Some(0.137), 0.4, Status::Playing),
        ("14:17", Some(0.5068), 0.0, Status::Playing),
        ("-02:24", Some(0.62), 1.0, Status::Playing),
        ("58:09", Some(0.87), 0.8, Status::Playing),
        ("  :  ", Some(1.0), 0.8, Status::Stopped),
    ];
    let mut hits = HitMap::default();
    for (i, (time, seek, volume, status)) in states.into_iter().enumerate() {
        let mut view = main_view(time, seek, &bars);
        view.volume = volume;
        view.status = status;
        view.focused = i % 2 == 0;
        let area = Rect::new(0, i as u16 * MAIN_TALL, buf.area.width, MAIN_TALL);
        main_pane::render(buf, area, &view, theme, &mut hits);
    }
}

/// Every digit and sign of the large time display, at both digit widths.
fn digits_sheet(buf: &mut Buffer, theme: &Theme) {
    let full = buf.area;
    widgets::fill(buf, full, theme.on_well(theme.digits));
    let style = theme.on_well(theme.digits);
    for (row, (text, width)) in [("01234", 4), ("56789", 4), ("-1:47", 4), ("0123456789", 3), ("-11:41 7:14", 3)].into_iter().enumerate() {
        widgets::big_text(buf, full, 2, 1 + row as u16 * 3, text, width, style);
    }
}

/// The main pane at six widths, from the narrowest it is drawn at to the widest.
fn main_sizes(buf: &mut Buffer, theme: &Theme, height: u16) {
    let full = buf.area;
    widgets::fill(buf, full, theme.base());
    let bars = bars();
    let mut hits = HitMap::default();
    for (i, width) in [44, 52, 60, 74, 90, 110].into_iter().enumerate() {
        let mut view = main_view("03:21", Some(0.1 + 0.15 * i as f32), &bars);
        view.shuffle = i % 2 == 1;
        let area = Rect::new(0, i as u16 * height, width, height);
        main_pane::render(buf, area, &view, theme, &mut hits);
    }
}

/// The equalizer with its thumbs at every height between two rows, with the thumbs at
/// both ends of their travel, bypassed, and in a narrow pane.
fn eq_sheet(buf: &mut Buffer, theme: &Theme) {
    let full = buf.area;
    widgets::fill(buf, full, theme.base());
    let mut hits = HitMap::default();
    // A thumb travels 28 eighths of a row for the 24 dB of its slider, so each of these
    // is an eighth of a row under the one before it.
    let eighths: [f32; EQ_BANDS] = std::array::from_fn(|i| 6.0 - 24.0 / 28.0 * i as f32);
    let mut ends = [12.0; EQ_BANDS];
    ends[1] = 11.25;
    ends[2] = 10.5;
    ends[5..].fill(-12.0);
    ends[5] = -11.25;
    let states = [
        (EqSettings { enabled: true, auto: false, preamp_db: 3.0, bands_db: eighths }, 110, Some("Rock")),
        (EqSettings { enabled: true, auto: true, preamp_db: 12.0, bands_db: ends }, 110, None),
        (EqSettings { enabled: false, auto: false, preamp_db: -12.0, bands_db: eighths }, 80, Some("Full Bass & Treble")),
        (EqSettings { enabled: true, auto: false, preamp_db: 0.0, bands_db: ends }, 44, Some("Dance")),
    ];
    for (i, (eq, width, preset)) in states.iter().enumerate() {
        let view = EqView { eq, focused: i == 0, selected: 3, preset: *preset };
        eq_pane::render(buf, Rect::new(0, i as u16 * EQ_HEIGHT, *width, EQ_HEIGHT), &view, theme, &mut hits);
    }
}
