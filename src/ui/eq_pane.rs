//! The equalizer pane: the on, auto and presets controls, the preamp slider and one
//! vertical slider per band.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, Widget};

use super::hit::{HitMap, Target};
use super::layout::Pane;
use super::theme::Theme;
use super::widgets;
use crate::core::{EqSettings, EQ_BANDS, EQ_MAX_DB};

/// Everything the equalizer pane draws.
#[derive(Clone, Debug, PartialEq)]
pub struct EqView<'a> {
    pub eq: &'a EqSettings,
    pub focused: bool,
    /// Slider under the keyboard cursor: 0 is the preamp, 1..=10 the bands.
    pub selected: usize,
    /// Name of the preset the curve came from, if it still matches one.
    pub preset: Option<&'a str>,
}

const SLIDER_ROWS: u16 = 5;
const SCALE_WIDTH: u16 = 4;
const SLIDERS: usize = EQ_BANDS + 1;
/// Gains closer to flat than this snap to 0 when set with the pointer.
const SNAP_DB: f32 = 0.75;

const BAND_LABELS: [&str; EQ_BANDS] = ["60", "170", "310", "600", "1k", "3k", "6k", "12k", "14k", "16k"];
const KNOBS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// Where each part of the equalizer pane goes inside its border. Parts that do not fit
/// are empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Geometry {
    pub inner: Rect,
    /// The row with the on, auto and presets controls.
    pub toggles: Rect,
    /// The dB scale left of the sliders.
    pub scale: Rect,
    /// The column slot of the preamp slider, as tall as the slider.
    pub preamp: Rect,
    /// The column slot of each band slider.
    pub bands: [Rect; EQ_BANDS],
    /// The row of gain numbers under the sliders.
    pub values: Rect,
    /// The row of slider names.
    pub labels: Rect,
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
        if inner.width == 0 || inner.height == 0 {
            return Geometry { inner, ..Geometry::default() };
        }
        let row = |n: u16| {
            if n < inner.height { Rect::new(inner.x, inner.y + n, inner.width, 1) } else { Rect::default() }
        };
        let rows = SLIDER_ROWS.min(inner.height - 1);
        let top = inner.y.saturating_add(1);

        // The scale is kept only while every slot can still be four cells wide.
        let scale_width = if inner.width > SCALE_WIDTH + 4 * SLIDERS as u16 { SCALE_WIDTH } else { 0 };
        let available = inner.width - scale_width;
        let gap: u16 = match available {
            46.. => 2,
            12.. => 1,
            _ => 0,
        };
        let preamp_width = ((available - gap) / SLIDERS as u16).max(1);
        let preamp_x = inner.x + scale_width;
        let bands_x = preamp_x.saturating_add(preamp_width + gap);
        let bands_width = available.saturating_sub(preamp_width + gap);

        let slot = |x: u16, width: u16| {
            if rows > 0 && width > 0 { Rect::new(x, top, width, rows) } else { Rect::default() }
        };
        let mut bands = [Rect::default(); EQ_BANDS];
        for (i, band) in bands.iter_mut().enumerate() {
            let (start, end) = if bands_width >= EQ_BANDS as u16 {
                let edge = |n: usize| (n as u32 * u32::from(bands_width) / EQ_BANDS as u32) as u16;
                (edge(i), edge(i + 1))
            } else {
                ((i as u16).min(bands_width), (i as u16 + 1).min(bands_width))
            };
            *band = slot(bands_x.saturating_add(start), end - start);
        }

        Geometry {
            inner,
            toggles: row(0),
            scale: if scale_width > 0 && rows > 0 {
                Rect::new(inner.x, top, scale_width - 1, rows)
            } else {
                Rect::default()
            },
            preamp: slot(preamp_x, preamp_width),
            bands,
            values: row(SLIDER_ROWS + 1),
            labels: row(SLIDER_ROWS + 2),
        }
    }
}

/// The gain in dB for a pointer at row `y` on a slider recorded with area `slider`:
/// the top row is +[`EQ_MAX_DB`], the bottom row -[`EQ_MAX_DB`], rows outside clamp, and
/// values within 0.75 dB of 0 snap to 0.
pub fn db_at(slider: Rect, y: u16) -> f32 {
    let db = widgets::vslider_value(slider, y) * EQ_MAX_DB;
    if db.abs() < SNAP_DB { 0.0 } else { db }
}

fn gain(db: f32) -> f32 {
    if db.is_finite() { db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 }
}

/// The gain as text, with one decimal when there is one and it fits in `room` cells.
fn gain_text(db: f32, room: u16) -> String {
    let signed = |value: f32, decimals: usize| {
        // Adding zero turns a negative zero into a positive one.
        let value = value + 0.0;
        let sign = if value > 0.0 { "+" } else { "" };
        format!("{sign}{value:.decimals$}")
    };
    let tenths = (db * 10.0).round() / 10.0;
    if tenths.fract() != 0.0 {
        let text = signed(tenths, 1);
        if text.len() < usize::from(room) {
            return text;
        }
    }
    signed(db.round(), 0)
}

/// Draws the pane and records its mouse regions.
pub fn render(buf: &mut Buffer, area: Rect, view: &EqView, theme: &Theme, hits: &mut HitMap) {
    let area = area.intersection(buf.area);
    if area.width < 2 || area.height < 2 {
        return;
    }
    widgets::fill(buf, area, theme.base());
    Block::bordered()
        .title(" equalizer ")
        .border_style(theme.border(view.focused))
        .title_style(theme.border(view.focused))
        .style(theme.base())
        .render(area, buf);
    hits.push(area, Target::Pane(Pane::Equalizer));

    let g = Geometry::new(area);
    render_toggles(buf, g.toggles, view, theme, hits);
    render_scale(buf, g.scale, theme);

    let slots = || std::iter::once(g.preamp).chain(g.bands);
    let gains: [f32; SLIDERS] =
        std::array::from_fn(|i| gain(if i == 0 { view.eq.preamp_db } else { view.eq.bands_db[i - 1] }));
    for (i, slot) in slots().enumerate() {
        if slot.width == 0 {
            continue;
        }
        render_slider(buf, slot, gains[i], view.eq.enabled, theme);
        let target = if i == 0 { Target::EqPreamp } else { Target::EqBand(i - 1) };
        hits.push(slot, target);
    }

    let selected = (view.focused && view.selected < SLIDERS).then_some(view.selected);
    let values: [String; SLIDERS] = std::array::from_fn(|i| {
        let width = slots().nth(i).map_or(0, |slot| slot.width);
        gain_text(gains[i], width)
    });
    let names: [&str; SLIDERS] = std::array::from_fn(|i| if i == 0 { "PRE" } else { BAND_LABELS[i - 1] });
    let slots: [Rect; SLIDERS] = std::array::from_fn(|i| slots().nth(i).unwrap_or_default());
    render_captions(buf, g.values, &slots, &values.each_ref().map(String::as_str), selected, theme.base(), theme);
    render_captions(buf, g.labels, &slots, &names, selected, theme.dim(), theme);
}

fn render_toggles(buf: &mut Buffer, area: Rect, view: &EqView, theme: &Theme, hits: &mut HitMap) {
    let controls = [
        ("ON", theme.toggle(view.eq.enabled), Target::EqEnabled),
        ("AUTO", theme.toggle(view.eq.auto), Target::EqAuto),
        ("PRESETS", theme.base(), Target::EqPresets),
    ];
    let mut x = area.x;
    for (label, style, target) in controls {
        let used = widgets::put(buf, area, x, area.y, label, style);
        hits.push(Rect::new(x, area.y, used, 1), target);
        x = x.saturating_add(used + 1);
    }
    if let Some(name) = view.preset {
        x = x.saturating_add(1);
        let room = area.right().saturating_sub(x);
        if room >= 4 {
            let name = widgets::fit_ellipsis(name, usize::from(room));
            widgets::put(buf, area, x, area.y, &name, theme.dim());
        }
    }
}

fn render_scale(buf: &mut Buffer, area: Rect, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let last = area.height - 1;
    let mut marks = vec![(0, "+12")];
    if last > 0 {
        marks.push((last, "-12"));
    }
    if last >= 2 && last.is_multiple_of(2) {
        marks.push((last / 2, "  0"));
    }
    for (row, mark) in marks {
        widgets::put(buf, area, area.x, area.y + row, mark, theme.dim());
    }
}

/// Draws one slider in the middle column of its slot. The knob is a block whose top edge
/// marks the gain in eighths of a row.
fn render_slider(buf: &mut Buffer, slot: Rect, db: f32, enabled: bool, theme: &Theme) {
    let x = column(slot);
    let steps = slot.height * 8 - 1;
    let level = ((db + EQ_MAX_DB) / (2.0 * EQ_MAX_DB) * f32::from(steps)).round() as u16;
    let knob = slot.height - 1 - level / 8;
    let center = (slot.height - 1) / 2;
    let style = |color| Style::new().fg(if enabled { color } else { theme.dim }).bg(theme.bg);
    for row in 0..slot.height {
        let (symbol, st) = if row == knob {
            (KNOBS[usize::from(level % 8)], style(theme.knob))
        } else if (row >= center && row < knob) || (row <= center && row > knob) {
            ("┃", style(theme.fill))
        } else {
            ("│", Style::new().fg(theme.track).bg(theme.bg))
        };
        widgets::put(buf, slot, x, slot.y + row, symbol, st);
    }
}

fn column(slot: Rect) -> u16 {
    slot.x + slot.width.saturating_sub(1) / 2
}

/// Writes one caption under each slider. A caption is left out when it is wider than its
/// slot or cannot be kept from touching a neighbor within it; the selected slider's caption takes precedence.
fn render_captions(
    buf: &mut Buffer,
    row: Rect,
    slots: &[Rect; SLIDERS],
    captions: &[&str; SLIDERS],
    selected: Option<usize>,
    style: Style,
    theme: &Theme,
) {
    let place = |i: usize| {
        let slot = slots[i];
        let len = widgets::width(captions[i]) as u16;
        (len <= slot.width).then(|| {
            let x = column(slot).saturating_sub((len - 1) / 2).clamp(slot.x, slot.right() - len);
            (x, x + len)
        })
    };
    let reserved = selected.and_then(|i| place(i).map(|span| (i, span)));
    let mut previous_end: Option<u16> = None;
    for (i, caption) in captions.iter().enumerate() {
        let Some((mut start, mut end)) = place(i) else { continue };
        let is_selected = selected == Some(i);
        if !is_selected {
            // Shift right within the slot to leave a space after the previous caption.
            if let Some(p) = previous_end.filter(|&p| start <= p && end - start + p < slots[i].right()) {
                (start, end) = (p + 1, p + 1 + end - start);
            }
            let after_previous = previous_end.is_none_or(|p| start > p);
            let clear_of_selected = reserved.is_none_or(|(s, (from, to))| if i < s { end < from } else { start > to });
            if !after_previous || !clear_of_selected {
                continue;
            }
        }
        let style = if is_selected { theme.selection() } else { style };
        widgets::put(buf, row, start, row.y, caption, style);
        previous_end = Some(end);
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

    fn settings() -> EqSettings {
        let mut bands_db = [0.0; EQ_BANDS];
        bands_db[0] = 12.0;
        bands_db[2] = -12.0;
        bands_db[3] = 3.5;
        EqSettings { enabled: true, auto: false, preamp_db: -6.0, bands_db }
    }

    fn view(eq: &EqSettings) -> EqView<'_> {
        EqView { eq, focused: true, selected: 0, preset: Some("Rock") }
    }

    fn draw(w: u16, h: u16, view: &EqView) -> (Buffer, HitMap) {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        let full = buf.area;
        let mut hits = HitMap::default();
        render(&mut buf, full, view, &theme::by_name("classic"), &mut hits);
        (buf, hits)
    }

    fn slider_column(buf: &Buffer, slot: Rect) -> Vec<&str> {
        (slot.top()..slot.bottom()).map(|y| buf[(column(slot), y)].symbol()).collect()
    }

    #[test]
    fn full_pane_shows_every_element() {
        let eq = settings();
        let (buf, _) = draw(80, 10, &view(&eq));
        let text = lines(&buf);
        assert!(text[0].starts_with("┌ equalizer ─"), "{}", text[0]);
        assert!(text[1].starts_with("│ON AUTO PRESETS  Rock "), "{}", text[1]);
        assert!(text[2].starts_with("│+12 "), "{}", text[2]);
        assert!(text[4].starts_with("│  0 "), "{}", text[4]);
        assert!(text[6].starts_with("│-12 "), "{}", text[6]);
        let words = |row: &str| row.trim_matches('│').split_whitespace().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(words(&text[7]), ["-6", "+12", "0", "-12", "+3.5", "0", "0", "0", "0", "0", "0"]);
        assert_eq!(words(&text[8]), ["PRE", "60", "170", "310", "600", "1k", "3k", "6k", "12k", "14k", "16k"]);

        let g = Geometry::new(buf.area);
        assert_eq!(slider_column(&buf, g.bands[0]), ["█", "┃", "┃", "│", "│"]);
        assert_eq!(slider_column(&buf, g.bands[1]), ["│", "│", "▅", "│", "│"]);
        assert_eq!(slider_column(&buf, g.bands[2]), ["│", "│", "┃", "┃", "▁"]);
    }

    #[test]
    fn one_decibel_moves_the_knob() {
        let mut previous: Option<Vec<String>> = None;
        for db in -12..=12 {
            let mut eq = settings();
            eq.bands_db[5] = db as f32;
            let (buf, _) = draw(80, 10, &view(&eq));
            let shown: Vec<String> =
                slider_column(&buf, Geometry::new(buf.area).bands[5]).iter().map(|s| s.to_string()).collect();
            assert_ne!(previous.as_ref(), Some(&shown), "{db} dB");
            previous = Some(shown);
        }
    }

    #[test]
    fn hit_regions_cover_every_control() {
        let eq = settings();
        let (buf, hits) = draw(80, 10, &view(&eq));
        let at = |x, y| hits.at(x, y).map(|h| h.0);
        assert_eq!(at(1, 1), Some(Target::EqEnabled));
        assert_eq!(at(4, 1), Some(Target::EqAuto));
        assert_eq!(at(9, 1), Some(Target::EqPresets));
        let g = Geometry::new(buf.area);
        let sliders = std::iter::once((Target::EqPreamp, g.preamp))
            .chain(g.bands.iter().enumerate().map(|(i, r)| (Target::EqBand(i), *r)));
        for (target, slot) in sliders {
            assert_eq!(hits.area_of(target), Some(slot));
            assert_eq!((slot.y, slot.height), (2, 5));
            assert!(slot.width >= 4);
            assert_eq!(at(slot.x, slot.y), Some(target));
            assert_eq!(at(slot.right() - 1, slot.bottom() - 1), Some(target));
            assert_eq!(db_at(slot, slot.y), 12.0);
            assert_eq!(db_at(slot, slot.y + 2), 0.0);
            assert_eq!(db_at(slot, slot.bottom() - 1), -12.0);
            assert_eq!(db_at(slot, 0), 12.0);
            assert_eq!(db_at(slot, u16::MAX), -12.0);
        }
    }

    #[test]
    fn a_recorded_slider_keeps_answering_for_a_pointer_that_left_it() {
        let eq = settings();
        let (_, hits) = draw(80, 10, &view(&eq));
        let slot = hits.area_of(Target::EqBand(4)).unwrap();
        assert!(Target::EqBand(4).is_slider());
        // The pointer is over the labels, then over the border above.
        assert_eq!(db_at(slot, 8), -12.0);
        assert_eq!(db_at(slot, 0), 12.0);
    }

    #[test]
    fn near_flat_snaps_and_a_degenerate_slider_is_flat() {
        let tall = Rect::new(0, 0, 1, 42);
        assert_eq!(db_at(tall, 20), 0.0);
        assert_eq!(db_at(tall, 21), 0.0);
        assert!(db_at(tall, 18) > 0.75);
        assert_eq!(db_at(Rect::new(0, 3, 1, 1), 3), 0.0);
        assert_eq!(db_at(Rect::default(), 7), 0.0);
    }

    #[test]
    fn clicks_off_the_controls_reach_only_the_pane() {
        let eq = settings();
        let (_, hits) = draw(80, 10, &view(&eq));
        for (x, y) in [(0, 0), (40, 1), (2, 4), (20, 8), (79, 9)] {
            assert_eq!(hits.at(x, y).map(|h| h.0), Some(Target::Pane(Pane::Equalizer)), "{x},{y}");
        }
        assert_eq!(hits.at(80, 0), None);
        let (_, tiny) = draw(1, 1, &view(&eq));
        assert!(tiny.is_empty());
    }

    #[test]
    fn on_and_auto_are_lit_or_dim_and_bypass_dims_the_sliders() {
        let theme = theme::by_name("classic");
        let mut eq = settings();
        let (buf, _) = draw(80, 10, &view(&eq));
        assert_eq!(buf[(1, 1)].fg, theme.accent);
        assert_eq!(buf[(4, 1)].fg, theme.dim);
        let slot = Geometry::new(buf.area).bands[0];
        assert_eq!(buf[(column(slot), slot.y)].fg, theme.knob);
        assert_eq!(buf[(column(slot), slot.y + 1)].fg, theme.fill);
        assert_eq!(buf[(column(slot), slot.y + 4)].fg, theme.track);

        eq.enabled = false;
        eq.auto = true;
        let (buf, _) = draw(80, 10, &view(&eq));
        assert_eq!(buf[(1, 1)].fg, theme.dim);
        assert_eq!(buf[(4, 1)].fg, theme.accent);
        assert_eq!(buf[(column(slot), slot.y)].fg, theme.dim);
        assert_eq!(buf[(column(slot), slot.y + 1)].fg, theme.dim);
    }

    #[test]
    fn selected_slider_is_highlighted_only_when_focused() {
        let theme = theme::by_name("classic");
        let eq = settings();
        for (w, selected) in [(80, 2), (44, 7), (20, 3)] {
            let mut v = view(&eq);
            v.selected = selected;
            let (buf, _) = draw(w, 10, &v);
            let slot = Geometry::new(buf.area).bands[selected - 1];
            let marked = |buf: &Buffer, y| (slot.left()..slot.right()).any(|x| buf[(x, y)].bg == theme.selection_bg);
            // The narrowest width has no room for three-letter captions.
            if w > 20 {
                assert!(marked(&buf, 7) && marked(&buf, 8), "width {w}");
            }
            v.focused = false;
            let (buf, _) = draw(w, 10, &v);
            assert!(!marked(&buf, 7) && !marked(&buf, 8), "width {w}");
        }
    }

    #[test]
    fn narrow_pane_drops_the_scale_and_keeps_labels_apart() {
        let eq = settings();
        let (buf, hits) = draw(44, 10, &view(&eq));
        let text = lines(&buf);
        assert!(!text[2].contains("+12"), "{}", text[2]);
        assert_eq!(
            text[8].trim_matches('│').split_whitespace().collect::<Vec<_>>(),
            ["PRE", "60", "170", "310", "600", "1k", "3k", "6k", "12k", "14k", "16k"]
        );
        assert!(hits.area_of(Target::EqBand(9)).is_some());
    }

    #[test]
    fn short_pane_keeps_the_toggles_and_the_sliders_that_fit() {
        let eq = settings();
        let (buf, hits) = draw(80, 6, &view(&eq));
        assert!(lines(&buf)[1].contains("PRESETS"));
        assert_eq!(hits.area_of(Target::EqBand(0)).map(|r| r.height), Some(3));
        assert!(!lines(&buf).join("").contains("PRE "));
    }

    #[test]
    fn renders_at_any_size_with_hostile_values() {
        let mut eq = settings();
        eq.preamp_db = f32::NAN;
        eq.bands_db = [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 1e30, -1e30, 99.0, -99.0, -0.01, 0.04, -0.6];
        let name = "日本語のとても長いプリセット名\u{1b}[2J".repeat(8);
        for (w, h) in [(80, 10), (120, 10), (44, 10), (20, 10), (13, 10), (10, 3), (3, 3), (2, 2), (1, 1), (0, 0), (300, 100)] {
            for selected in [0, 10, 99] {
                let v = EqView { eq: &eq, focused: true, selected, preset: Some(&name) };
                let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
                let full = buf.area;
                let mut hits = HitMap::default();
                render(&mut buf, full, &v, &theme::by_name("mono"), &mut hits);
                render(&mut buf, Rect::new(0, 0, w + 20, h + 20), &v, &theme::by_name("ice"), &mut hits);
                render(&mut buf, Rect::new(5, 5, u16::MAX, u16::MAX), &v, &theme::by_name("ice"), &mut hits);
                for line in lines(&buf) {
                    assert!(!line.chars().any(char::is_control));
                }
            }
        }
        Geometry::new(Rect::new(u16::MAX, u16::MAX, u16::MAX, u16::MAX));
        assert_eq!(gain_text(gain(f32::NAN), 6), "0");
        assert_eq!(gain_text(-0.01, 6), "0");
        assert_eq!(gain_text(-0.4, 3), "0");
    }
}
