//! The main pane: a display with the status, the time and the visualizer under it; the
//! title, track facts, volume and balance beside it; the seek bar; and the transport
//! buttons with the shuffle and repeat buttons. Also its one-line compact form.
//!
//! A cell that is filled, such as a display, a button or a thumb, is filled to its
//! edges, so two of them on neighboring rows touch. Displays and buttons therefore keep
//! a blank row between them, and the seek thumb is drawn in half blocks across two rows.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::hit::{HitMap, Target};
use super::layout::Pane;
use super::theme::Theme;
use super::widgets::{self, SliderStyle, SpectrumStyle};
use crate::config::{ScopeStyle, VisStyle};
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
        style: VisStyle,
    },
    Scope(&'a [f32], ScopeStyle),
    #[default]
    Off,
}

/// Everything the main pane draws, as plain data.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MainView<'a> {
    pub status: Status,
    /// Time as text made of digits, `:` and an optional leading `-`, for example
    /// `-01:05`. A space stands for a digit that is not lit.
    pub time: &'a str,
    /// The title line: the track title, or a status message replacing it for a moment.
    pub title: &'a str,
    /// How far the title has scrolled, in cells. Ignored when the title fits.
    pub title_step: usize,
    pub kbps: Option<u32>,
    pub khz: Option<u32>,
    pub channels: Option<u16>,
    pub vis: VisData<'a>,
    /// Position within the track from 0 to 1, or `None` when there is nothing to seek in.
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
    /// The button that was just used, drawn pressed.
    pub pressed: Option<Target>,
}

/// Bars of the spectrum analyzer when the pane is wide enough for all of them.
pub const SPECTRUM_BARS: usize = 19;
/// Cells per spectrum bar, not counting the one-cell gap.
pub const BAR_WIDTH: u16 = 1;
/// Cells of the volume and balance thumbs.
pub const THUMB: u16 = 2;
/// Cells of the seek thumb.
pub const SEEK_THUMB: u16 = 4;

/// Width of the display when the pane has room for every spectrum bar.
const WELL_WIDE: u16 = SPECTRUM_BARS as u16 * 2 + 1;
/// Width of the display in a narrow pane.
const WELL_NARROW: u16 = 25;
/// Narrowest pane interior that gets the wide display.
const WIDE_FROM: u16 = 72;
const TOGGLES_WIDTH: u16 = 11;

/// Where each part of the main pane goes inside its border.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Geometry {
    pub inner: Rect,
    /// The column of letters that open the menu, the file info and the visualizer options.
    pub clutter: Rect,
    /// The display holding the status symbol, the time and the visualizer.
    pub well: Rect,
    pub time: Rect,
    pub vis: Rect,
    /// The title display.
    pub title: Rect,
    pub info: Rect,
    pub volume: Rect,
    pub balance: Rect,
    /// The equalizer and playlist buttons, when they fit beside the sliders.
    pub toggles: Rect,
    /// The two rows of the seek bar. Its groove runs where they meet.
    pub seek: Rect,
    pub controls: Rect,
    /// Cells per digit of the time.
    pub digit_width: u16,
    /// Whether the sliders have room for their names.
    pub labels: bool,
}

impl Geometry {
    /// Computes the layout for a pane drawn in `area` (border included). A pane of ten
    /// rows or more gets a visualizer two rows high.
    pub fn new(area: Rect) -> Geometry {
        let inner = Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        );
        let rect = |x: u16, y: u16, w: u16, h: u16| {
            if y < inner.height && x < inner.width && w > 0 {
                Rect::new(inner.x + x, inner.y + y, w.min(inner.width - x), h.min(inner.height - y))
            } else {
                Rect::default()
            }
        };
        let vis_rows = if inner.height >= 8 { 2 } else { 1 };
        let well_rows = widgets::BIG_ROWS + vis_rows;
        let clutter = if inner.width >= 30 { 2 } else { 0 };
        let well_width = if inner.width >= WIDE_FROM { WELL_WIDE } else { WELL_NARROW.min(inner.width - clutter) };
        let right_x = clutter + well_width + 1;
        let right_width = inner.width.saturating_sub(right_x);
        let (info_row, slider_row) = if vis_rows == 2 { (2, 4) } else { (1, 3) };

        // The equalizer and playlist buttons sit beside the sliders while the sliders
        // can keep their names; in a narrower pane they move down to the other buttons.
        let toggles = right_width > 20 + TOGGLES_WIDTH;
        let room = if toggles { right_width - TOGGLES_WIDTH - 1 } else { right_width };
        let labels = if room >= 20 { 4 } else { 0 };
        let cells = room.saturating_sub(2 * labels + 1);
        let balance = if cells >= 10 { (cells * 3 / 8) | 1 } else { 0 };
        let volume = if balance > 0 { cells - balance } else { room };
        let volume_x = right_x + labels;
        let balance_x = volume_x + volume + 1 + labels;

        Geometry {
            inner,
            clutter: rect(0, 0, clutter.min(1), widgets::BIG_ROWS),
            well: rect(clutter, 0, well_width, well_rows),
            time: rect(clutter + 1, 0, well_width.saturating_sub(2), widgets::BIG_ROWS),
            vis: rect(clutter + 1, widgets::BIG_ROWS, well_width.saturating_sub(2), vis_rows),
            title: rect(right_x, 0, right_width, 1),
            info: rect(right_x, info_row, right_width, 1),
            volume: rect(volume_x, slider_row, volume, 1),
            balance: if balance > 0 { rect(balance_x, slider_row, balance, 1) } else { Rect::default() },
            toggles: if toggles {
                rect(right_x + right_width - TOGGLES_WIDTH, slider_row, TOGGLES_WIDTH, 1)
            } else {
                Rect::default()
            },
            seek: rect(0, well_rows, inner.width, 2),
            controls: rect(0, well_rows + 2, inner.width, 1),
            digit_width: if well_width >= WELL_WIDE { 4 } else { 3 },
            labels: labels > 0,
        }
    }

    /// How many spectrum bars the visualizer area holds: all of them in a wide pane.
    pub fn spectrum_bars(&self) -> usize {
        widgets::bar_count(self.vis.width, BAR_WIDTH, 1).min(SPECTRUM_BARS)
    }

    /// How many oscilloscope points the visualizer area holds.
    pub fn scope_points(&self) -> usize {
        self.vis.width as usize * 2
    }
}

/// A slider whose whole groove takes the color of its value.
fn value_slider(theme: &Theme, value: f32) -> SliderStyle {
    SliderStyle { groove: theme.on_well(theme.ramp(value)), glyph: "━", thumb: theme.on_well(theme.knob), thumb_cells: THUMB }
}

fn seek_slider(theme: &Theme, width: u16) -> SliderStyle {
    // The seek bar is a line on the body, so it stays apart from the display above it.
    SliderStyle {
        groove: Style::new().fg(theme.border).bg(theme.bg),
        glyph: "━",
        thumb: Style::new().fg(theme.rail).bg(theme.bg),
        thumb_cells: seek_thumb(width),
    }
}

/// Cells of the seek thumb in a seek bar of this width.
pub fn seek_thumb(width: u16) -> u16 {
    if width >= 24 { SEEK_THUMB } else { 2 }
}

fn status_symbol(status: Status) -> &'static str {
    match status {
        Status::Playing => "▶",
        Status::Paused => "▮▮",
        Status::Stopped => "■",
    }
}

/// Draws the time right-aligned in `area` with the widest digits that fit.
fn render_time(buf: &mut Buffer, area: Rect, time: &str, digit_width: u16, style: Style) {
    let digit_width = (2..=digit_width).rev().find(|w| widgets::big_width(time, *w) <= area.width).unwrap_or(2);
    let width = widgets::big_width(time, digit_width);
    // Text too long for the display loses its left end, which is the minus sign.
    let x = (area.right() as i32 - width as i32).max(area.x as i32 - width as i32);
    if x >= area.x as i32 {
        widgets::big_text(buf, area, x as u16, area.y, time, digit_width, style);
    } else {
        let cut: String = time.chars().skip_while(|c| *c == '-').collect();
        let width = widgets::big_width(&cut, digit_width);
        let x = area.right().saturating_sub(width).max(area.x);
        widgets::big_text(buf, area, x, area.y, &cut, digit_width, style);
    }
}

/// Draws the full main pane and records its mouse regions.
pub fn render(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    let area = area.intersection(buf.area);
    if area.width < 2 || area.height < 2 {
        return;
    }
    widgets::window(buf, area, "AMPLINE", view.focused, theme);
    hits.push(area, Target::Pane(Pane::Main));
    hits.push(Rect { height: 1, ..area }, Target::TitleBar(Pane::Main));
    if let Some(mark) = widgets::title_mark(buf, area, "▴", view.focused, theme) {
        hits.push(mark, Target::Shade);
    }

    let g = Geometry::new(area);
    let inner = g.inner;

    for (row, (letter, target)) in [("O", Target::MainMenu), ("I", Target::FileInfo), ("V", Target::VisMenu)].into_iter().enumerate() {
        let cell = Rect { y: g.clutter.y + row as u16, height: 1, ..g.clutter };
        if g.clutter.width > 0 && cell.y < g.clutter.bottom() {
            widgets::put(buf, inner, cell.x, cell.y, letter, theme.dim());
            hits.push(cell, target);
        }
    }

    widgets::fill(buf, g.well, theme.on_well(theme.accent));
    let lit = if view.status == Status::Stopped { theme.dim } else { theme.digits };
    widgets::put(buf, g.well, g.well.x.saturating_add(1), g.well.y, status_symbol(view.status), theme.on_well(theme.accent));
    render_time(buf, g.time, view.time, g.digit_width, theme.on_well(lit));
    hits.push(Rect { height: g.time.height, ..g.well }, Target::Time);

    if g.vis.width > 0 {
        match view.vis {
            VisData::Spectrum { bars, peaks, style } => {
                let style = SpectrumStyle {
                    bar_width: BAR_WIDTH,
                    gap: 1,
                    coloring: style,
                    peaks: peaks.then_some(theme.vis_peak),
                    bg: theme.well,
                };
                widgets::spectrum(buf, g.vis, bars, style, |h| theme.ramp(h));
            }
            VisData::Scope(samples, style) => widgets::scope(buf, g.vis, samples, style, theme.scope, theme.well),
            VisData::Off => {}
        }
        hits.push(Rect { x: g.well.x, width: g.well.width, ..g.vis }, Target::Visualizer);
    }

    if g.title.width > 0 {
        widgets::fill(buf, g.title, theme.on_well(theme.accent));
        let text = Rect { x: g.title.x + 1, width: g.title.width.saturating_sub(2), ..g.title };
        let title = widgets::marquee(view.title, text.width as usize, view.title_step);
        widgets::put(buf, text, text.x, text.y, &title, theme.on_well(theme.accent).add_modifier(Modifier::BOLD));
    }
    if g.info.width > 0 {
        // The readouts are set into displays of their own only when a blank row keeps
        // them off the title display.
        render_info(buf, g.info, view, theme, g.info.y > g.title.y + 1);
    }
    render_sliders(buf, &g, view, theme, hits);

    if g.seek.width > 0 {
        widgets::seek_bar(buf, g.seek, view.seek, seek_slider(theme, g.seek.width));
        if view.seek.is_some() {
            hits.push(g.seek, Target::Seek);
        }
    }
    if g.controls.width > 0 {
        render_controls(buf, g.controls, &g, view, theme, hits);
    }
}

fn render_info(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme, displays: bool) {
    let khz = view.khz.map(|k| k.min(999));
    if area.width < 27 {
        // No room for the displays: the bare numbers.
        let facts = [view.kbps.map(|v| format!("{v}kbps")), khz.map(|v| format!("{v}kHz"))];
        let text = facts.into_iter().flatten().collect::<Vec<_>>().join(" ");
        widgets::put(buf, area, area.x, area.y, &widgets::fit(&text, area.width as usize), theme.accent());
        return;
    }
    let readout = |value: Option<u32>, width: usize| match value {
        Some(v) => format!(" {v:>width$} "),
        None => " ".repeat(width + 2),
    };
    let lit = if displays { theme.on_well(theme.accent) } else { theme.accent() };
    let mut x = area.x;
    for (value, unit) in [(readout(view.kbps, 4), " kbps "), (readout(khz, 2), " kHz")] {
        x += widgets::put(buf, area, x, area.y, &value, lit);
        x += widgets::put(buf, area, x, area.y, unit, theme.base());
    }
    let mono = view.channels == Some(1);
    let stereo = view.channels.is_some_and(|c| c >= 2);
    // Both words when there is room, as on the classic display; otherwise the lit one.
    let words: &[(&str, bool)] = match (area.right().saturating_sub(x) >= 12, mono, stereo) {
        (true, ..) => &[("mono", mono), ("stereo", stereo)],
        (false, true, _) => &[("mono", true)],
        (false, _, true) => &[("stereo", true)],
        (false, false, false) => &[],
    };
    let width: u16 = words.iter().map(|(word, _)| word.len() as u16 + 1).sum::<u16>().saturating_sub(1);
    let mut x = area.right().saturating_sub(width).max(x);
    for (word, lit) in words {
        x += widgets::put(buf, area, x, area.y, word, theme.toggle(*lit)) + 1;
    }
}

fn render_sliders(buf: &mut Buffer, g: &Geometry, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    let inner = g.inner;
    let balance = if view.balance.is_finite() { view.balance.clamp(-1.0, 1.0) } else { 0.0 };
    let sliders = [
        (g.volume, "VOL", view.volume, view.volume, Target::Volume),
        (g.balance, "BAL", (balance + 1.0) / 2.0, balance.abs(), Target::Balance),
    ];
    for (area, label, value, color, target) in sliders {
        if area.width == 0 {
            continue;
        }
        if g.labels {
            widgets::put(buf, inner, area.x.saturating_sub(4), area.y, label, theme.dim());
        }
        widgets::hslider(buf, area, value, value_slider(theme, color));
        hits.push(area, target);
    }
    if g.toggles.width > 0 {
        let mut x = g.toggles.x;
        for (label, on, target) in
            [("EQ", view.equalizer_shown, Target::ToggleEqualizer), ("PL", view.playlist_shown, Target::TogglePlaylist)]
        {
            let used = widgets::led_tile(buf, inner, (x, g.toggles.y), label, on, false, theme);
            hits.push(Rect::new(x, g.toggles.y, used, 1), target);
            x += used + 1;
        }
    }
}

fn render_controls(buf: &mut Buffer, area: Rect, g: &Geometry, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    // The eject button stands a little apart from the transport.
    let buttons = [
        ("◀◀", Target::Previous, 1),
        ("▶", Target::Play, 1),
        ("▮▮", Target::Pause, 1),
        ("■", Target::Stop, 1),
        ("▶▶", Target::Next, 2),
        ("▲", Target::Open, 1),
    ];
    let buttons_width: u16 = buttons.iter().map(|(label, _, gap)| widgets::tile_width(label) + gap).sum::<u16>() - 1;
    let long = [("SHUFFLE", view.shuffle, Target::Shuffle), ("REPEAT", view.repeat, Target::Repeat)];
    let short = [("SHUF", view.shuffle, Target::Shuffle), ("REP", view.repeat, Target::Repeat)];
    let extra = [("EQ", view.equalizer_shown, Target::ToggleEqualizer), ("PL", view.playlist_shown, Target::TogglePlaylist)];
    let width_of = |set: &[(&str, bool, Target)]| -> u16 {
        set.iter().map(|(label, ..)| widgets::led_tile_width(label) + 1).sum::<u16>().saturating_sub(1)
    };
    // The equalizer and playlist buttons come down here when there was no room above.
    // The widest set that leaves the transport buttons whole is drawn; when none does,
    // the short one is, and buttons give way.
    let mut sets = vec![long.to_vec(), short.to_vec()];
    if g.toggles.width == 0 {
        sets.insert(0, [long, extra].concat());
        sets.insert(1, [short, extra].concat());
    }
    let room = area.width.saturating_sub(buttons_width + 2);
    let toggles = sets.into_iter().find(|set| width_of(set) <= room).unwrap_or_else(|| short.to_vec());
    let width = width_of(&toggles);
    let toggles_fit = area.width >= width;
    let toggles_x = area.right().saturating_sub(width).max(area.x);

    let mut x = area.x;
    let buttons_end = if toggles_fit { toggles_x.saturating_sub(1) } else { area.right() };
    for (label, target, gap) in buttons {
        let w = widgets::tile_width(label);
        if x + w > buttons_end {
            break;
        }
        let used = widgets::tile(buf, area, x, area.y, label, theme.tile(view.pressed == Some(target)));
        hits.push(Rect::new(x, area.y, used, 1), target);
        x += used + gap;
    }

    // Armed one-shot modes are spelled out between the buttons and the toggles.
    let note = match (view.stop_after_current, view.manual_advance) {
        (true, _) => "stop after track",
        (false, true) => "manual advance",
        (false, false) => "",
    };
    if !note.is_empty() && x + note.len() as u16 + 1 < toggles_x {
        widgets::put(buf, area, x + 1, area.y, note, Style::new().fg(theme.warn).bg(theme.bg));
    }

    if toggles_fit {
        let mut tx = toggles_x;
        for (label, on, target) in toggles {
            let used = widgets::led_tile(buf, area, (tx, area.y), label, on, view.pressed == Some(target), theme);
            hits.push(Rect::new(tx, area.y, used, 1), target);
            tx += used + 1;
        }
    }
}

/// Draws the one-line compact bar: status, time and title in a display, then small
/// transport buttons, a seek bar and the mark that brings the full pane back.
pub fn render_compact(buf: &mut Buffer, area: Rect, view: &MainView, theme: &Theme, hits: &mut HitMap) {
    let area = Rect { height: area.height.min(1), ..area }.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    widgets::fill(buf, area, theme.base());
    hits.push(area, Target::Pane(Pane::Main));
    hits.push(area, Target::TitleBar(Pane::Main));

    let buttons = [
        ("◀◀", Target::Previous),
        ("▶", Target::Play),
        ("▮▮", Target::Pause),
        ("■", Target::Stop),
        ("▶▶", Target::Next),
    ];
    let buttons_width: u16 = buttons.iter().map(|(label, _)| widgets::width(label) as u16 + 1).sum();
    let seek_width = if area.width >= 50 && view.seek.is_some() { 12 } else { 0 };
    let mark_width = if area.width >= 30 { 2 } else { 0 };
    let buttons_width = if area.width >= 70 { buttons_width } else { 0 };
    let tail = buttons_width + seek_width + mark_width + u16::from(seek_width > 0) + u16::from(buttons_width > 0);
    let display = Rect { width: area.width.saturating_sub(tail), ..area };

    widgets::fill(buf, display, theme.on_well(theme.accent));
    let mut x = display.x;
    x += widgets::put(buf, display, x, area.y, status_symbol(view.status), theme.on_well(theme.accent));
    x += 1;
    if x < display.right() {
        let used = widgets::put(buf, display, x, area.y, view.time, theme.on_well(theme.digits));
        hits.push(Rect::new(x, area.y, used, 1), Target::Time);
        x += used + 1;
    }
    let title_width = display.right().saturating_sub(x).saturating_sub(1);
    if title_width > 0 {
        let title = widgets::marquee(view.title, title_width as usize, view.title_step);
        widgets::put(buf, display, x, area.y, &title, theme.on_well(theme.accent));
    }

    let mut x = display.right() + 1;
    if buttons_width > 0 {
        for (label, target) in buttons {
            let style = if view.pressed == Some(target) { theme.accent() } else { theme.base() };
            let used = widgets::put(buf, area, x, area.y, label, style);
            hits.push(Rect::new(x, area.y, used, 1), target);
            x += used + 1;
        }
    }
    if let (true, Some(position)) = (seek_width > 0, view.seek) {
        let seek = Rect::new(area.right() - seek_width - mark_width, area.y, seek_width, 1);
        widgets::hslider(buf, seek, position, seek_slider(theme, seek.width));
        hits.push(seek, Target::Seek);
    }
    if mark_width > 0 {
        let mark = Rect::new(area.right() - 1, area.y, 1, 1);
        widgets::put(buf, area, mark.x, mark.y, "▾", theme.rails(view.focused));
        hits.push(Rect::new(mark.x - 1, area.y, 2, 1), Target::Shade);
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
            time: "01:07",
            title: "3. Example Artist - Example Song (4:05)",
            title_step: 0,
            kbps: Some(192),
            khz: Some(44),
            channels: Some(2),
            vis: VisData::Spectrum { bars, peaks: true, style: VisStyle::Normal },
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
            pressed: None,
        }
    }

    fn draw(w: u16, h: u16, view: &MainView) -> (Buffer, HitMap) {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        let full = buf.area;
        let mut hits = HitMap::default();
        render(&mut buf, full, view, &theme::by_name("classic"), &mut hits);
        (buf, hits)
    }

    /// The column where `needle` starts in a row of the screen.
    fn find(row: &str, needle: &str) -> u16 {
        let at = row.find(needle).unwrap_or_else(|| panic!("{needle:?} is not in {row:?}"));
        row[..at].chars().count() as u16
    }

    #[test]
    fn full_pane_shows_every_element() {
        let bars = [Bar { level: 1.0, peak: 1.0 }, Bar { level: 0.5, peak: 0.5 }, Bar { level: 0.0, peak: 0.0 }];
        let view = sample_view(&bars);
        let (buf, _) = draw(80, 10, &view);
        assert_eq!(
            lines(&buf),
            vec![
                "╒══════════════════════════════════ AMPLINE ═══════════════════════════════ ▴ ═╕",
                "│O  ▶               ┏━━┓    ╻ ▪ ┏━━┓ ╺━━┓   3. Example Artist - Example Song ( │",
                "│I                  ┃  ┃    ┃   ┃  ┃    ┃                                      │",
                "│V                  ┗━━┛    ╹ ▪ ┗━━┛    ╹    192  kbps  44  kHz     mono stereo│",
                "│   ▄                                                                          │",
                "│   ▄ ▄                                    VOL ━━━━━━━━██ BAL ━▐█▌━ ■ EQ  □ PL │",
                "│▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▄▄▄▄▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁│",
                "│▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▀▀▀▀▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔│",
                "│ ◀◀   ▶   ▮▮   ■   ▶▶    ▲                                ■ SHUFFLE  □ REPEAT │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
            ]
        );
    }

    #[test]
    fn a_short_pane_keeps_everything_with_a_one_row_visualizer() {
        let bars = [Bar { level: 1.0, peak: 1.0 }, Bar { level: 0.5, peak: 0.5 }];
        let view = sample_view(&bars);
        let (buf, _) = draw(80, 9, &view);
        assert_eq!(
            lines(&buf),
            vec![
                "╒══════════════════════════════════ AMPLINE ═══════════════════════════════ ▴ ═╕",
                "│O  ▶               ┏━━┓    ╻ ▪ ┏━━┓ ╺━━┓   3. Example Artist - Example Song ( │",
                "│I                  ┃  ┃    ┃   ┃  ┃    ┃    192  kbps  44  kHz     mono stereo│",
                "│V                  ┗━━┛    ╹ ▪ ┗━━┛    ╹                                      │",
                "│   ▄ ▄                                    VOL ━━━━━━━━██ BAL ━▐█▌━ ■ EQ  □ PL │",
                "│▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▄▄▄▄▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁│",
                "│▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▀▀▀▀▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔│",
                "│ ◀◀   ▶   ▮▮   ■   ▶▶    ▲                                ■ SHUFFLE  □ REPEAT │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
            ]
        );
    }

    #[test]
    fn displays_are_set_into_the_body() {
        let view = sample_view(&[]);
        let (buf, _) = draw(80, 10, &view);
        let theme = theme::by_name("classic");
        let g = Geometry::new(buf.area);
        assert_eq!(buf[(g.well.x, g.well.y)].bg, theme.well);
        assert_eq!(buf[(g.well.right() - 1, g.well.bottom() - 1)].bg, theme.well);
        assert_eq!(buf[(g.well.right(), g.well.y)].bg, theme.bg, "the gap beside the display");
        assert_eq!(buf[(g.title.x, g.title.y)].bg, theme.well);
        assert_eq!(buf[(g.title.x, g.title.y + 1)].bg, theme.bg);
        assert_eq!(buf[(g.seek.x, g.seek.y)].bg, theme.bg);
        assert_eq!(buf[(g.time.right() - 1, g.time.y)].fg, theme.digits);
    }

    #[test]
    fn nothing_filled_touches_the_row_above_or_below_it() {
        let theme = theme::by_name("classic");
        // A cell is filled when its background is not the body's, or when it holds a
        // whole block. The thumb of the seek bar is drawn in half blocks for that reason.
        let filled = |buf: &Buffer, x: u16, y: u16| buf[(x, y)].bg != theme.bg || buf[(x, y)].symbol() == "█";
        for (w, h) in [(80, 10), (80, 9), (110, 10), (60, 9), (44, 9)] {
            for seek in [0.0, 0.2, 0.5, 0.8, 1.0] {
                let bars = [Bar { level: 1.0, peak: 1.0 }; 19];
                let mut view = sample_view(&bars);
                view.seek = Some(seek);
                let (buf, _) = draw(w, h, &view);
                let g = Geometry::new(buf.area);
                for x in g.inner.left()..g.inner.right() {
                    for y in g.inner.top()..g.inner.bottom() - 1 {
                        // The display is one thing from its top to its bottom.
                        let display = g.well.contains((x, y).into()) && g.well.contains((x, y + 1).into());
                        assert!(
                            display || !(filled(&buf, x, y) && filled(&buf, x, y + 1)),
                            "{w}x{h}, seek {seek}: the cells at {x},{y} and under it touch"
                        );
                    }
                }
                // The thumb takes the lower half of one row and the upper half of the next.
                let thumb: Vec<u16> = g.seek.columns().map(|c| c.x).filter(|&x| buf[(x, g.seek.y)].symbol() == "▄").collect();
                assert_eq!(thumb.len(), usize::from(seek_thumb(g.seek.width)), "{w}x{h}, seek {seek}");
                assert!(thumb.iter().all(|&x| buf[(x, g.seek.y + 1)].symbol() == "▀"));
            }
        }
    }

    #[test]
    fn the_track_facts_get_their_displays_only_under_a_blank_row() {
        let theme = theme::by_name("classic");
        let view = sample_view(&[]);
        let fact = |h: u16| {
            let (buf, _) = draw(80, h, &view);
            let g = Geometry::new(buf.area);
            (buf[(g.info.x + 1, g.info.y)].bg, buf[(g.info.x + 1, g.info.y)].fg, g.info.y - g.title.y)
        };
        assert_eq!(fact(10), (theme.well, theme.accent, 2));
        assert_eq!(fact(9), (theme.bg, theme.accent, 1), "a display here would run into the title's");
    }

    #[test]
    fn lamps_show_what_is_on_and_words_light_up() {
        let view = sample_view(&[]);
        let (buf, _) = draw(80, 10, &view);
        let theme = theme::by_name("classic");
        let rows = lines(&buf);
        let lamp = |y: usize, label: &str| {
            let cell = &buf[(find(&rows[y], label) - 2, y as u16)];
            (cell.symbol().to_string(), cell.fg)
        };
        assert_eq!(lamp(8, "SHUFFLE"), ("■".to_string(), theme.led_on));
        assert_eq!(lamp(8, "REPEAT"), ("□".to_string(), theme.led_off));
        assert_eq!(lamp(5, "EQ"), ("■".to_string(), theme.led_on), "the equalizer is shown");
        assert_eq!(lamp(5, "PL"), ("□".to_string(), theme.led_off), "the playlist is hidden");
        // "stereo" lit, "mono" dim.
        assert_eq!(buf[(find(&rows[3], "mono"), 3)].fg, theme.dim);
        assert_eq!(buf[(find(&rows[3], "stereo"), 3)].fg, theme.accent);
    }

    #[test]
    fn slider_grooves_take_the_color_of_their_value() {
        let theme = theme::by_name("classic");
        let groove = |volume: f32, balance: f32| {
            let mut view = sample_view(&[]);
            view.volume = volume;
            view.balance = balance;
            let (buf, _) = draw(80, 10, &view);
            let g = Geometry::new(buf.area);
            // The far end from the thumb is always groove.
            let volume_x = if volume > 0.5 { g.volume.x } else { g.volume.right() - 1 };
            let balance_x = if balance > 0.0 { g.balance.x } else { g.balance.right() - 1 };
            (buf[(volume_x, g.volume.y)].fg, buf[(balance_x, g.balance.y)].fg)
        };
        assert_eq!(groove(0.0, 0.0), (theme.ramp(0.0), theme.ramp(0.0)));
        assert_eq!(groove(1.0, 1.0), (theme.ramp(1.0), theme.ramp(1.0)));
        assert_eq!(groove(0.5, -1.0), (theme.ramp(0.5), theme.ramp(1.0)), "the balance is red at both ends");
    }

    #[test]
    fn a_used_button_is_drawn_pressed() {
        let theme = theme::by_name("classic");
        let mut view = sample_view(&[]);
        let (buf, hits) = draw(80, 10, &view);
        let stop = hits.area_of(Target::Stop).unwrap();
        assert_eq!(buf[(stop.x, stop.y)].bg, theme.button);
        view.pressed = Some(Target::Stop);
        let (buf, _) = draw(80, 10, &view);
        assert_eq!(buf[(stop.x, stop.y)].bg, theme.button_pressed);
        let play = hits.area_of(Target::Play).unwrap();
        assert_eq!(buf[(play.x, play.y)].bg, theme.button);
    }

    #[test]
    fn hit_regions_cover_every_control() {
        let view = sample_view(&[]);
        let (buf, hits) = draw(80, 10, &view);
        let rows = lines(&buf);
        let at = |x: u16, y: u16| hits.at(x, y).map(|h| h.0);
        let on = |y: usize, needle: &str| at(find(&rows[y], needle), y as u16);
        assert_eq!(on(8, "◀◀"), Some(Target::Previous));
        assert_eq!(on(8, " ▶ "), Some(Target::Play));
        assert_eq!(on(8, "▮▮"), Some(Target::Pause));
        assert_eq!(on(8, " ■ "), Some(Target::Stop));
        assert_eq!(on(8, "▶▶"), Some(Target::Next));
        assert_eq!(on(8, "▲"), Some(Target::Open));
        assert_eq!(on(8, "SHUFFLE"), Some(Target::Shuffle));
        assert_eq!(on(8, "REPEAT"), Some(Target::Repeat));
        assert_eq!(on(5, "EQ"), Some(Target::ToggleEqualizer));
        assert_eq!(on(5, "PL"), Some(Target::TogglePlaylist));
        assert_eq!(on(1, "O"), Some(Target::MainMenu));
        assert_eq!(on(2, "I"), Some(Target::FileInfo));
        assert_eq!(on(3, "V"), Some(Target::VisMenu));
        assert_eq!(on(0, "▴"), Some(Target::Shade));
        assert_eq!(at(10, 0), Some(Target::TitleBar(Pane::Main)));
        let g = Geometry::new(buf.area);
        assert_eq!(g.seek.height, 2);
        assert_eq!(at(40, g.seek.y), Some(Target::Seek));
        assert_eq!(at(40, g.seek.y + 1), Some(Target::Seek));
        assert_eq!(at(g.volume.x + 1, g.volume.y), Some(Target::Volume));
        assert_eq!(at(g.balance.x + 1, g.balance.y), Some(Target::Balance));
        assert_eq!(at(g.time.x + 5, 2), Some(Target::Time));
        assert_eq!(at(g.vis.x + 5, g.vis.y), Some(Target::Visualizer));
        assert_eq!(at(g.title.x + 5, g.title.y), Some(Target::Pane(Pane::Main)));
        assert_eq!(at(0, 4), Some(Target::Pane(Pane::Main)));
    }

    #[test]
    fn nothing_to_seek_in_leaves_an_empty_groove() {
        let mut view = sample_view(&[]);
        view.seek = None;
        let (buf, hits) = draw(80, 10, &view);
        let g = Geometry::new(buf.area);
        assert_eq!(lines(&buf)[g.seek.y as usize], format!("│{}│", "▁".repeat(78)));
        assert_eq!(lines(&buf)[g.seek.y as usize + 1], format!("│{}│", "▔".repeat(78)));
        for y in [g.seek.y, g.seek.y + 1] {
            assert_eq!(hits.at(40, y).map(|h| h.0), Some(Target::Pane(Pane::Main)));
        }
    }

    #[test]
    fn armed_modes_are_spelled_out() {
        let mut view = sample_view(&[]);
        view.stop_after_current = true;
        let (buf, _) = draw(80, 10, &view);
        assert!(lines(&buf)[8].contains("stop after track"));
        view.stop_after_current = false;
        view.manual_advance = true;
        let (buf, _) = draw(80, 10, &view);
        assert!(lines(&buf)[8].contains("manual advance"));
    }

    #[test]
    fn the_time_keeps_its_place_and_long_times_stay_in_the_display() {
        let colon = |time: &str| {
            let mut view = sample_view(&[]);
            view.time = time;
            let (buf, _) = draw(80, 10, &view);
            find(&lines(&buf)[1], "▪")
        };
        assert_eq!(colon("01:07"), colon("-01:07"));
        assert_eq!(colon("01:07"), colon("  :  "));
        assert_eq!(colon("01:07"), colon("123:45"));
        for time in ["-123:45", "-99999:59", "999999999:00", "", "-", ":"] {
            let mut view = sample_view(&[]);
            view.time = time;
            for width in [80, 60, 44] {
                let (buf, _) = draw(width, 10, &view);
                let g = Geometry::new(buf.area);
                let rows = lines(&buf);
                for row in &rows[1..4] {
                    let outside: String = row.chars().skip(g.well.right() as usize).take(1).collect();
                    assert_eq!(outside, " ", "{time:?} at {width}: {row}");
                    assert!(row.starts_with('│') && row.ends_with('│'));
                }
            }
        }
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
                let (buf, _) = draw(80, 10, &view);
                let text = lines(&buf);
                for (y, line) in text.iter().enumerate() {
                    assert!(!line.chars().any(char::is_control), "control character on row {y}");
                }
                assert_eq!(buf[(79, 1)].symbol(), "│", "border overwritten by {title:?} at step {step}");
                assert_eq!(buf[(0, 1)].symbol(), "│");
                assert!(text[3].contains("192  kbps"), "info row disturbed: {}", text[3]);
            }
        }
    }

    #[test]
    fn renders_at_any_size_without_panicking() {
        let bars = vec![Bar { level: 0.7, peak: 0.9 }; 64];
        let scope = vec![0.3f32; 400];
        for (w, h) in [(80, 24), (120, 40), (40, 10), (10, 3), (1, 1), (0, 0), (2, 2), (3, 8), (26, 8), (27, 8), (44, 8), (300, 100)] {
            for vis in [
                VisData::Spectrum { bars: &bars, peaks: true, style: VisStyle::Fire },
                VisData::Scope(&scope, ScopeStyle::Solid),
                VisData::Off,
            ] {
                let mut view = sample_view(&bars);
                view.vis = vis;
                view.time = "-123:45";
                view.balance = f32::NAN;
                view.volume = f32::INFINITY;
                view.seek = Some(f32::NAN);
                view.pressed = Some(Target::Play);
                let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
                let full = buf.area;
                let mut hits = HitMap::default();
                for width in 0..=w.min(90) {
                    render(&mut buf, Rect::new(0, 0, width, h), &view, &theme::by_name("mono"), &mut hits);
                    render_compact(&mut buf, Rect::new(0, 0, width, h), &view, &theme::by_name("mono"), &mut hits);
                }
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
        let (buf, hits) = draw(44, 9, &view);
        let row = &lines(&buf)[7];
        assert!(row.contains(" ▲ "), "{row}");
        assert!(row.ends_with("■ SHUF  □ REP │"), "{row}");
        assert_eq!(hits.at(41, 7).map(|h| h.0), Some(Target::Repeat));
        let g = Geometry::new(buf.area);
        assert_eq!(g.digit_width, 3);
        assert_eq!(g.spectrum_bars(), 12);
        assert!(g.volume.width > 0 && g.toggles.width == 0 && !g.labels, "{g:?}");
        // There is no room for the displays of the track facts, only for the numbers.
        assert!(lines(&buf)[2].ends_with(" 192kbps 44kHz │"), "{}", lines(&buf)[2]);
        let display: String = lines(&buf)[4].chars().take(1 + g.well.right() as usize).collect();
        assert!(!display.contains("VOL"), "nothing is written over the display: {display}");
    }

    #[test]
    fn a_middling_pane_moves_the_window_buttons_down_and_keeps_the_slider_names() {
        let view = sample_view(&[]);
        let (buf, hits) = draw(60, 9, &view);
        let rows = lines(&buf);
        let g = Geometry::new(buf.area);
        assert!(g.labels && g.toggles.width == 0, "{g:?}");
        assert!(rows[4].contains(" VOL ━") && rows[4].contains(" BAL ━"), "{}", rows[4]);
        assert!(rows[7].ends_with("■ SHUF  □ REP  ■ EQ  □ PL │"), "{}", rows[7]);
        assert!(hits.area_of(Target::TogglePlaylist).is_some());
        // The lit word alone when both do not fit.
        assert!(rows[2].ends_with("kHz    stereo│") && !rows[2].contains("mono"), "{}", rows[2]);
    }

    #[test]
    fn compact_bar_shows_status_time_title_buttons_and_seek() {
        let mut view = sample_view(&[]);
        view.status = Status::Paused;
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 2));
        let full = buf.area;
        let mut hits = HitMap::default();
        render_compact(&mut buf, full, &view, &theme::by_name("classic"), &mut hits);
        let text = lines(&buf);
        assert_eq!(text[0], "▮▮ 01:07 3. Example Artist - Example Song (4:05)    ◀◀ ▶ ▮▮ ■ ▶▶  ━━━━━██━━━━━ ▾");
        assert_eq!(text[1].trim(), "", "compact mode uses one row only");
        let at = |x: u16| hits.at(x, 0).map(|h| h.0);
        assert_eq!(at(4), Some(Target::Time));
        assert_eq!(at(find(&text[0], "■")), Some(Target::Stop));
        assert_eq!(at(70), Some(Target::Seek));
        assert_eq!(at(79), Some(Target::Shade));
        assert_eq!(at(20), Some(Target::TitleBar(Pane::Main)));
        assert_eq!(hits.at(20, 1), None);
        // A narrow bar drops the buttons, then the seek bar.
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        let full = buf.area;
        render_compact(&mut buf, full, &view, &theme::by_name("classic"), &mut hits);
        assert_eq!(lines(&buf)[0], "▮▮ 01:07 3. Example Artist - Example   ▾");
    }

    #[test]
    fn geometry_reports_visualizer_capacity() {
        let g = Geometry::new(Rect::new(0, 0, 80, 10));
        assert_eq!(g.well, Rect::new(3, 1, 39, 5));
        assert_eq!(g.vis, Rect::new(4, 4, 37, 2));
        assert_eq!(g.spectrum_bars(), SPECTRUM_BARS);
        assert_eq!(g.scope_points(), 74);
        assert_eq!(g.digit_width, 4);
        assert_eq!(Geometry::new(Rect::new(0, 0, 80, 9)).vis, Rect::new(4, 4, 37, 1));
        assert_eq!(Geometry::new(Rect::new(0, 0, 110, 10)).spectrum_bars(), SPECTRUM_BARS, "wider panes add no bars");
        let tiny = Geometry::new(Rect::new(0, 0, 4, 2));
        assert_eq!(tiny.spectrum_bars(), 0);
        assert_eq!(tiny.scope_points(), 0);
        assert_eq!(Geometry::new(Rect::default()).inner.area(), 0);
    }
}
