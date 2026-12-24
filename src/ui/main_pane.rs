//! The main pane: status, time, title, track facts, visualizer, seek bar, volume,
//! balance, transport buttons and mode indicators. Also its one-line compact form.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Widget};

use super::hit::{HitMap, Target};
use super::layout::Pane;
use super::theme::Theme;
use super::widgets::{self, SliderStyle};
use crate::vis::Bar;

/// Playback state shown by the status symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Status {
    Playing,
    Paused,
    #[default]
    Stopped,
}

/// What the visualizer area shows this frame.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum VisData<'a> {
    Spectrum {
        bars: &'a [Bar],
        peaks: bool,
    },
    Scope(&'a [f32]),
    #[default]
    Off,
}

/// Everything the main pane draws, as plain data.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MainView<'a> {
    pub status: Status,
    /// Time as text made of digits, `:` and an optional leading `-`, for example `-1:05`.
    pub time: &'a str,
    /// The title line: the track title, or a status message replacing it for a moment.
    pub title: &'a str,
    /// How far the title has scrolled, in cells. Ignored when the title fits.
    pub title_step: usize,
    pub kbps: Option<u32>,
    pub khz: Option<u32>,
    pub channels: Option<u16>,
    pub vis: VisData<'a>,
    /// Position within the track from 0 to 1, or `None` when the track cannot seek.
    pub seek: Option<f32>,
    /// Volume from 0 to 1.
    pub volume: f32,
    /// Balance from -1 (left) to 1 (right).
    pub balance: f32,
    pub shuffle: bool,
    pub repeat: bool,
    pub manual_advance: bool,
    pub stop_after_current: bool,
    pub equalizer_shown: bool,
    pub playlist_shown: bool,
    pub focused: bool,
}

/// Cells per spectrum bar, not counting the one-cell gap.
pub const BAR_WIDTH: u16 = 2;

const LEFT_WIDTH: u16 = 24;
const GAP: u16 = 2;

/// Where each part of the main pane goes inside its border.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Geometry {
    pub inner: Rect,
    pub status: Rect,
    pub time: Rect,
    pub volume: Rect,
    pub balance: Rect,
    pub title: Rect,
    pub info: Rect,
    pub vis: Rect,
    pub seek: Rect,
    pub controls: Rect,
}

impl Geometry {
    /// Computes the layout for a pane drawn in `area` (border included).
    pub fn new(area: Rect) -> Geometry {
        let inner = Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        );
        let row = |n: u16, x: u16, w: u16| {
            if n < inner.height && x < inner.width {
                Rect::new(inner.x + x, inner.y + n, w.min(inner.width - x), 1)
            } else {
                Rect::default()
            }
        };
        let block = |n: u16, x: u16, w: u16, h: u16| {
            let mut r = row(n, x, w);
            if r.width > 0 {
                r.height = h.min(inner.height - n);
            }
            r
        };
        let left = LEFT_WIDTH.min(inner.width);
        let right_x = left + GAP;
        let right_w = inner.width.saturating_sub(right_x);
        Geometry {
            inner,
            status: row(0, 0, 2),
            time: block(0, 3, left.saturating_sub(3), widgets::BIG_ROWS),
            volume: row(3, 4, 8),
            balance: row(3, 17, 7),
            title: row(0, right_x, right_w),
            info: row(1, right_x, right_w),
            vis: block(2, right_x, right_w, 2),
            seek: row(4, 0, inner.width),
            controls: row(5, 0, inner.width),
        }
    }

    /// How many spectrum bars the visualizer area holds.
    pub fn spectrum_bars(&self) -> usize {
        widgets::bar_count(self.vis.width, BAR_WIDTH)
    }

    /// How many oscilloscope points the visualizer area holds.
    pub fn scope_points(&self) -> usize {
        self.vis.width as usize * 2
    }
}

fn slider_style(theme: &Theme) -> SliderStyle {
    SliderStyle {
        track: Style::new().fg(theme.track).bg(theme.bg),
        fill: Style::new().fg(theme.fill).bg(theme.bg),
        knob: Style::new().fg(theme.knob).bg(theme.bg),
    }
}

fn status_symbol(status: Status) -> &'static str {
    match status {
        Status::Playing => "▶",
        Status::Paused => "▮▮",
        Status::Stopped => "■",
    }
}

/// Draws the full main pane and records its mouse regions.
pub fn render(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    let area = area.intersection(buf.area);
    if area.width < 2 || area.height < 2 {
        return;
    }
    widgets::fill(buf, area, theme.base());
    Block::bordered()
        .title(" ampline ")
        .border_style(theme.border(view.focused))
        .title_style(theme.border(view.focused))
        .style(theme.base())
        .render(area, buf);
    hits.push(area, Target::Pane(Pane::Main));

    let g = Geometry::new(area);
    let inner = g.inner;

    widgets::put(buf, inner, g.status.x, g.status.y, status_symbol(view.status), theme.accent());

    // The time is right-aligned in its block so the digits do not jump when a minus sign appears.
    let time_style = if view.status == Status::Stopped { theme.dim() } else { Style::new().fg(theme.digits).bg(theme.bg) };
    let time_width = widgets::big_width(view.time);
    let time_x = g.time.x + g.time.width.saturating_sub(time_width);
    widgets::big_text(buf, g.time, time_x, g.time.y, view.time, time_style);
    hits.push(g.time, Target::Time);

    if g.volume.width > 0 {
        widgets::put(buf, inner, inner.x, g.volume.y, "VOL", theme.dim());
        widgets::hslider(buf, g.volume, view.volume, false, slider_style(theme));
        hits.push(g.volume, Target::Volume);
    }
    if g.balance.width > 0 {
        widgets::put(buf, inner, inner.x + 13, g.balance.y, "BAL", theme.dim());
        widgets::hslider(buf, g.balance, (view.balance + 1.0) / 2.0, true, slider_style(theme));
        hits.push(g.balance, Target::Balance);
    }

    if g.title.width > 0 {
        let title = widgets::marquee(view.title, g.title.width as usize, view.title_step);
        widgets::put(buf, inner, g.title.x, g.title.y, &title, theme.accent().add_modifier(Modifier::BOLD));
    }
    if g.info.width > 0 {
        render_info(buf, g.info, view, theme);
    }
    if g.vis.width > 0 {
        match view.vis {
            VisData::Spectrum { bars, peaks } => {
                let peak_color = peaks.then_some(theme.vis_peak);
                widgets::spectrum(buf, g.vis, bars, BAR_WIDTH, peak_color, theme.bg, |h| theme.vis_color(h));
            }
            VisData::Scope(samples) => widgets::scope(buf, g.vis, samples, theme.vis[1], theme.bg),
            VisData::Off => {}
        }
        hits.push(g.vis, Target::Visualizer);
    }

    if g.seek.width > 0 {
        match view.seek {
            Some(position) => {
                widgets::hslider(buf, g.seek, position, false, slider_style(theme));
                hits.push(g.seek, Target::Seek);
            }
            None => {
                let line = "─".repeat(g.seek.width as usize);
                widgets::put(buf, inner, g.seek.x, g.seek.y, &line, Style::new().fg(theme.track).bg(theme.bg));
            }
        }
    }
    if g.controls.width > 0 {
        render_controls(buf, g.controls, view, theme, hits);
    }
}

fn render_info(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme) {
    let number = |value: Option<u32>| value.map_or_else(|| "---".to_string(), |v| format!("{v:>3}"));
    let mut x = area.x;
    for (value, unit) in [(number(view.kbps), " kbps  "), (number(view.khz.map(|k| k.min(999))), " kHz  ")] {
        x += widgets::put(buf, area, x, area.y, &value, theme.base());
        x += widgets::put(buf, area, x, area.y, unit, theme.dim());
    }
    let mono = view.channels == Some(1);
    let stereo = view.channels.is_some_and(|c| c >= 2);
    x += widgets::put(buf, area, x, area.y, "mono", theme.toggle(mono));
    x += widgets::put(buf, area, x, area.y, " ", theme.base());
    widgets::put(buf, area, x, area.y, "stereo", theme.toggle(stereo));
}

fn render_controls(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    let buttons = [
        ("[◀◀]", Target::Previous),
        ("[▶]", Target::Play),
        ("[▮▮]", Target::Pause),
        ("[■]", Target::Stop),
        ("[▶▶]", Target::Next),
        ("[▲]", Target::Open),
    ];
    let toggles = [
        ("SHUF", view.shuffle, Target::Shuffle),
        ("REP", view.repeat, Target::Repeat),
        ("EQ", view.equalizer_shown, Target::ToggleEqualizer),
        ("PL", view.playlist_shown, Target::TogglePlaylist),
    ];
    let toggles_width: u16 = toggles.iter().map(|(label, ..)| label.len() as u16 + 1).sum::<u16>() - 1;

    let mut x = area.x;
    let buttons_end = area.right().saturating_sub(toggles_width + 1);
    for (label, target) in buttons {
        let w = widgets::width(label) as u16;
        if x + w > buttons_end.max(area.x) && area.width > toggles_width {
            break;
        }
        let used = widgets::put(buf, area, x, area.y, label, theme.base());
        hits.push(Rect::new(x, area.y, used, 1), target);
        x += used + 1;
    }

    // Armed one-shot modes are spelled out between the buttons and the toggles.
    let note = match (view.stop_after_current, view.manual_advance) {
        (true, _) => "stop after track",
        (false, true) => "manual advance",
        (false, false) => "",
    };
    let toggles_x = area.right().saturating_sub(toggles_width).max(area.x);
    if !note.is_empty() && x + note.len() as u16 + 1 < toggles_x {
        widgets::put(buf, area, x + 1, area.y, note, Style::new().fg(theme.warn).bg(theme.bg));
    }

    if area.width >= toggles_width {
        let mut tx = toggles_x;
        for (label, on, target) in toggles {
            let used = widgets::put(buf, area, tx, area.y, label, theme.toggle(on));
            hits.push(Rect::new(tx, area.y, used, 1), target);
            tx += used + 1;
        }
    }
}

/// Draws the one-line compact bar: status, time, title and a small seek bar.
pub fn render_compact(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    let area = Rect { height: area.height.min(1), ..area }.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    widgets::fill(buf, area, theme.base());
    hits.push(area, Target::Pane(Pane::Main));

    let mut x = area.x;
    x += widgets::put(buf, area, x, area.y, status_symbol(view.status), theme.accent());
    x += 1;
    if x < area.right() {
        let used = widgets::put(buf, area, x, area.y, view.time, Style::new().fg(theme.digits).bg(theme.bg));
        hits.push(Rect::new(x, area.y, used, 1), Target::Time);
        x += used + 1;
    }
    let seek_width = if area.width >= 50 && view.seek.is_some() { 12 } else { 0 };
    let title_width = area.right().saturating_sub(x).saturating_sub(if seek_width > 0 { seek_width + 1 } else { 0 });
    if title_width > 0 && x < area.right() {
        let title = widgets::marquee(view.title, title_width as usize, view.title_step);
        widgets::put(buf, area, x, area.y, &title, theme.accent());
    }
    if let (true, Some(position)) = (seek_width > 0, view.seek) {
        let seek = Rect::new(area.right() - seek_width, area.y, seek_width, 1);
        widgets::hslider(buf, seek, position, false, slider_style(theme));
        hits.push(seek, Target::Seek);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme;

    fn lines(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect()
    }

    fn sample_view<'a>(bars: &'a [Bar]) -> MainView<'a> {
        MainView {
            status: Status::Playing,
            time: "1:07",
            title: "3. Example Artist - Example Song (4:05)",
            title_step: 0,
            kbps: Some(192),
            khz: Some(44),
            channels: Some(2),
            vis: VisData::Spectrum { bars, peaks: true },
            seek: Some(0.5),
            volume: 1.0,
            balance: 0.0,
            shuffle: true,
            repeat: false,
            manual_advance: false,
            stop_after_current: false,
            equalizer_shown: true,
            playlist_shown: false,
            focused: true,
        }
    }

    fn draw(w: u16, h: u16, view: &MainView) -> (Buffer, HitMap) {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        let full = buf.area;
        let mut hits = HitMap::default();
        render(&mut buf, full, view, &theme::by_name("classic"), &mut hits);
        (buf, hits)
    }

    #[test]
    fn full_pane_shows_every_element() {
        let bars = [Bar { level: 1.0, peak: 1.0 }, Bar { level: 0.5, peak: 0.5 }, Bar { level: 0.0, peak: 0.0 }];
        let view = sample_view(&bars);
        let (buf, _) = draw(80, 8, &view);
        let text = lines(&buf);
        assert_eq!(
            text,
            vec![
                "┌ ampline ─────────────────────────────────────────────────────────────────────┐",
                "│▶          ▄█  ▄ █▀█ ▀▀█  3. Example Artist - Example Song (4:05)             │",
                "│            █  ▄ █ █   █  192 kbps   44 kHz  mono stereo                      │",
                "│           ▀▀▀   ▀▀▀   ▀  ██                                                  │",
                "│VOL ━━━━━━━● BAL ───●───  ██ ██                                               │",
                "│━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━●──────────────────────────────────────│",
                "│[◀◀] [▶] [▮▮] [■] [▶▶] [▲]                                      SHUF REP EQ PL│",
                "└──────────────────────────────────────────────────────────────────────────────┘",
            ]
        );
    }

    #[test]
    fn lit_indicators_use_the_accent_color_and_unlit_ones_are_dim() {
        let view = sample_view(&[]);
        let (buf, _) = draw(80, 8, &view);
        let theme = theme::by_name("classic");
        let row = &lines(&buf)[6];
        let col = |label: &str| row.chars().take(row.chars().position(|c| c == label.chars().next().unwrap()).unwrap()).count() as u16;
        let shuf = col("S");
        assert_eq!(buf[(shuf, 6)].fg, theme.accent);
        assert_eq!(buf[(shuf + 5, 6)].fg, theme.dim, "REP is off");
        assert_eq!(buf[(shuf + 9, 6)].fg, theme.accent, "EQ is shown");
        assert_eq!(buf[(shuf + 12, 6)].fg, theme.dim, "PL is hidden");
        // "stereo" lit, "mono" dim.
        let info = &lines(&buf)[2];
        let mono = info.chars().take_while(|c| *c != 'm').count() as u16;
        assert_eq!(buf[(mono, 2)].fg, theme.dim);
        assert_eq!(buf[(mono + 5, 2)].fg, theme.accent);
    }

    #[test]
    fn hit_regions_cover_every_control() {
        let view = sample_view(&[]);
        let (buf, hits) = draw(80, 8, &view);
        let row = &lines(&buf)[6];
        let find = |needle: &str| row.char_indices().position(|(i, _)| row[i..].starts_with(needle)).unwrap() as u16;
        assert_eq!(hits.at(find("[◀◀]") + 1, 6).map(|h| h.0), Some(Target::Previous));
        assert_eq!(hits.at(find("[▶]") + 1, 6).map(|h| h.0), Some(Target::Play));
        assert_eq!(hits.at(find("[▮▮]") + 1, 6).map(|h| h.0), Some(Target::Pause));
        assert_eq!(hits.at(find("[■]") + 1, 6).map(|h| h.0), Some(Target::Stop));
        assert_eq!(hits.at(find("[▶▶]") + 1, 6).map(|h| h.0), Some(Target::Next));
        assert_eq!(hits.at(find("[▲]") + 1, 6).map(|h| h.0), Some(Target::Open));
        assert_eq!(hits.at(find("SHUF"), 6).map(|h| h.0), Some(Target::Shuffle));
        assert_eq!(hits.at(find("REP"), 6).map(|h| h.0), Some(Target::Repeat));
        assert_eq!(hits.at(find("EQ"), 6).map(|h| h.0), Some(Target::ToggleEqualizer));
        assert_eq!(hits.at(find("PL"), 6).map(|h| h.0), Some(Target::TogglePlaylist));
        assert_eq!(hits.at(40, 5).map(|h| h.0), Some(Target::Seek));
        assert_eq!(hits.at(6, 4).map(|h| h.0), Some(Target::Volume));
        assert_eq!(hits.at(20, 4).map(|h| h.0), Some(Target::Balance));
        assert_eq!(hits.at(10, 2).map(|h| h.0), Some(Target::Time));
        assert_eq!(hits.at(40, 3).map(|h| h.0), Some(Target::Visualizer));
        assert_eq!(hits.at(40, 1).map(|h| h.0), Some(Target::Pane(Pane::Main)));
        assert_eq!(hits.at(0, 0).map(|h| h.0), Some(Target::Pane(Pane::Main)));
    }

    #[test]
    fn unseekable_track_has_no_seek_knob_or_region() {
        let mut view = sample_view(&[]);
        view.seek = None;
        let (buf, hits) = draw(80, 8, &view);
        assert!(!lines(&buf)[5].contains('●'));
        assert_eq!(hits.at(40, 5).map(|h| h.0), Some(Target::Pane(Pane::Main)));
    }

    #[test]
    fn armed_modes_are_spelled_out() {
        let mut view = sample_view(&[]);
        view.stop_after_current = true;
        let (buf, _) = draw(80, 8, &view);
        assert!(lines(&buf)[6].contains("stop after track"));
        view.stop_after_current = false;
        view.manual_advance = true;
        let (buf, _) = draw(80, 8, &view);
        assert!(lines(&buf)[6].contains("manual advance"));
    }

    #[test]
    fn hostile_titles_stay_inside_the_title_area() {
        let titles = [
            "日本語のとても長いタイトルがここに入りますそしてまだ続きますよまだまだ続く長い長いタイトル",
            "😀👩‍👩‍👧‍👦🇯🇵 emoji title that is also long enough to need scrolling in the title area yes",
            "e\u{301}\u{301}\u{301} combining \u{200b}\u{200d} zero width \u{1b}[2J\u{1b}[31m escape \u{7}\u{0}\r\n newline",
            "",
        ];
        for title in titles {
            for step in [0, 1, 7, 1000] {
                let mut view = sample_view(&[]);
                view.title = title;
                view.title_step = step;
                let (buf, _) = draw(80, 8, &view);
                let text = lines(&buf);
                for (y, line) in text.iter().enumerate() {
                    assert!(!line.chars().any(char::is_control), "control character on row {y}");
                }
                assert_eq!(buf[(79, 1)].symbol(), "│", "border overwritten by {title:?} at step {step}");
                assert_eq!(buf[(0, 1)].symbol(), "│");
                assert_eq!(buf[(27, 2)].symbol(), "1", "info row disturbed");
            }
        }
    }

    #[test]
    fn renders_at_any_size_without_panicking() {
        let bars = vec![Bar { level: 0.7, peak: 0.9 }; 64];
        let scope = vec![0.3f32; 400];
        for (w, h) in [(80, 24), (120, 40), (40, 10), (10, 3), (1, 1), (0, 0), (2, 2), (3, 8), (26, 8), (27, 8), (44, 8), (300, 100)] {
            for vis in [VisData::Spectrum { bars: &bars, peaks: true }, VisData::Scope(&scope), VisData::Off] {
                let mut view = sample_view(&bars);
                view.vis = vis;
                view.time = "-123:45";
                view.balance = f32::NAN;
                view.volume = f32::INFINITY;
                view.seek = Some(f32::NAN);
                let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
                let full = buf.area;
                let mut hits = HitMap::default();
                render(&mut buf, full, &view, &theme::by_name("mono"), &mut hits);
                render_compact(&mut buf, full, &view, &theme::by_name("mono"), &mut hits);
                // An area larger than the buffer must be clipped, not trusted.
                render(&mut buf, Rect::new(0, 0, w + 20, h + 20), &view, &theme::by_name("ice"), &mut hits);
                render_compact(&mut buf, Rect::new(5, 5, w + 20, 1), &view, &theme::by_name("ice"), &mut hits);
            }
        }
    }

    #[test]
    fn narrow_pane_keeps_buttons_and_toggles_apart() {
        let view = sample_view(&[]);
        let (buf, hits) = draw(44, 8, &view);
        let row = &lines(&buf)[6];
        assert!(row.contains("[▲]"), "{row}");
        assert!(row.ends_with("SHUF REP EQ PL│"), "{row}");
        assert_eq!(hits.at(42, 6).map(|h| h.0), Some(Target::TogglePlaylist));
    }

    #[test]
    fn compact_bar_shows_status_time_title_and_seek() {
        let mut view = sample_view(&[]);
        view.status = Status::Paused;
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 2));
        let full = buf.area;
        let mut hits = HitMap::default();
        render_compact(&mut buf, full, &view, &theme::by_name("classic"), &mut hits);
        let text = lines(&buf);
        assert_eq!(text[0], "▮▮ 1:07 3. Example Artist - Example Song (4:05) ━━━━━━●─────");
        assert_eq!(text[1].trim(), "", "compact mode uses one row only");
        assert_eq!(hits.at(4, 0).map(|h| h.0), Some(Target::Time));
        assert_eq!(hits.at(55, 0).map(|h| h.0), Some(Target::Seek));
        assert_eq!(hits.at(20, 0).map(|h| h.0), Some(Target::Pane(Pane::Main)));
        assert_eq!(hits.at(20, 1), None);
    }

    #[test]
    fn geometry_reports_visualizer_capacity() {
        let g = Geometry::new(Rect::new(0, 0, 80, 8));
        assert_eq!(g.vis, Rect::new(27, 3, 52, 2));
        assert_eq!(g.spectrum_bars(), 17);
        assert_eq!(g.scope_points(), 104);
        let tiny = Geometry::new(Rect::new(0, 0, 4, 2));
        assert_eq!(tiny.spectrum_bars(), 0);
        assert_eq!(tiny.scope_points(), 0);
        assert_eq!(Geometry::new(Rect::default()).inner.area(), 0);
    }
}
