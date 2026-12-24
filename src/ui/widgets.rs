//! Drawing helpers shared by the panes: text fitting, the title marquee, large digits,
//! sliders and the visualizer.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::vis::Bar;

/// Display width of text in terminal cells.
pub fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Splits text into grapheme clusters with their cell widths, dropping control
/// characters and zero-width clusters that stand alone.
fn cells(text: &str) -> impl Iterator<Item = (&str, usize)> {
    text.graphemes(true).filter_map(|g| {
        if g.chars().any(char::is_control) {
            return None;
        }
        let w = UnicodeWidthStr::width(g);
        (w > 0).then_some((g, w))
    })
}

/// The longest prefix of `text` that fits in `max` cells. A wide character that would
/// straddle the edge is left out.
pub fn fit(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for (g, w) in cells(text) {
        if used + w > max {
            break;
        }
        out.push_str(g);
        used += w;
    }
    out
}

/// Like [`fit`] but ends with an ellipsis when text was cut.
pub fn fit_ellipsis(text: &str, max: usize) -> String {
    let total: usize = cells(text).map(|(_, w)| w).sum();
    if total <= max {
        return fit(text, max);
    }
    if max == 0 {
        return String::new();
    }
    let mut out = fit(text, max - 1);
    out.push('…');
    out
}

/// Text padded with spaces on the right, or cut, to exactly `width` cells.
pub fn pad(text: &str, width: usize) -> String {
    let mut out = fit(text, width);
    let used = self::width(&out);
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(used)));
    out
}

/// Separator between the end of a scrolling title and its start.
pub const MARQUEE_GAP: &str = "  ***  ";

/// The visible part of a scrolling title. Text that fits is shown still. Longer text
/// loops with [`MARQUEE_GAP`], shifted left by `step` cells. The result is always
/// exactly `width` cells wide.
pub fn marquee(text: &str, width: usize, step: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let clean: Vec<(&str, usize)> = cells(text).collect();
    let total: usize = clean.iter().map(|(_, w)| w).sum();
    if total <= width {
        return pad(text, width);
    }
    let gap: Vec<(&str, usize)> = cells(MARQUEE_GAP).collect();
    let cycle: Vec<(&str, usize)> = clean.into_iter().chain(gap).collect();
    let cycle_width: usize = cycle.iter().map(|(_, w)| w).sum();
    let mut skip = step % cycle_width;

    let mut out = String::new();
    let mut used = 0;
    // A wide character cut by the left edge is replaced by a space so columns stay aligned.
    for (g, w) in cycle.iter().cycle() {
        if skip >= *w {
            skip -= *w;
            continue;
        }
        if skip > 0 {
            let rest = *w - skip;
            skip = 0;
            for _ in 0..rest.min(width - used) {
                out.push(' ');
                used += 1;
            }
        } else if used + *w > width {
            out.extend(std::iter::repeat_n(' ', width - used));
            used = width;
        } else {
            out.push_str(g);
            used += *w;
        }
        if used >= width {
            break;
        }
    }
    out
}

/// Writes text at a position, clipped to `area`. Returns the cells used.
pub fn put(buf: &mut Buffer, area: Rect, x: u16, y: u16, text: &str, style: Style) -> u16 {
    if y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
        return 0;
    }
    let room = (area.right() - x) as usize;
    let fitted = fit(text, room);
    let used = width(&fitted) as u16;
    buf.set_string(x, y, fitted, style);
    used
}

/// Fills an area with spaces in a style.
pub fn fill(buf: &mut Buffer, area: Rect, style: Style) {
    let area = area.intersection(buf.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buf[(x, y)].set_symbol(" ").set_style(style);
        }
    }
}

/// Rows of a large glyph, 5 pixel rows of up to 3 pixels, top to bottom.
/// Bit 2 is the left pixel.
fn glyph(c: char) -> Option<(u8, [u8; 5])> {
    Some(match c {
        '0' => (3, [0b111, 0b101, 0b101, 0b101, 0b111]),
        '1' => (3, [0b010, 0b110, 0b010, 0b010, 0b111]),
        '2' => (3, [0b111, 0b001, 0b111, 0b100, 0b111]),
        '3' => (3, [0b111, 0b001, 0b111, 0b001, 0b111]),
        '4' => (3, [0b101, 0b101, 0b111, 0b001, 0b001]),
        '5' => (3, [0b111, 0b100, 0b111, 0b001, 0b111]),
        '6' => (3, [0b111, 0b100, 0b111, 0b101, 0b111]),
        '7' => (3, [0b111, 0b001, 0b001, 0b001, 0b001]),
        '8' => (3, [0b111, 0b101, 0b111, 0b101, 0b111]),
        '9' => (3, [0b111, 0b101, 0b111, 0b001, 0b111]),
        '-' => (3, [0b000, 0b000, 0b111, 0b000, 0b000]),
        ':' => (1, [0b0, 0b1, 0b0, 0b1, 0b0]),
        ' ' => (3, [0; 5]),
        _ => return None,
    })
}

/// Height in rows of text drawn by [`big_text`].
pub const BIG_ROWS: u16 = 3;

/// Cells [`big_text`] needs for this text.
pub fn big_width(text: &str) -> u16 {
    let mut total = 0u16;
    for c in text.chars() {
        if let Some((w, _)) = glyph(c) {
            total = total.saturating_add(w as u16 + 1);
        }
    }
    total.saturating_sub(1)
}

/// Draws digits, `:` and `-` three rows high using half-block characters.
/// Characters without a glyph are skipped. Returns the cells used.
pub fn big_text(buf: &mut Buffer, area: Rect, x: u16, y: u16, text: &str, style: Style) -> u16 {
    let mut cx = x;
    for c in text.chars() {
        let Some((w, rows)) = glyph(c) else { continue };
        for row in 0..BIG_ROWS {
            let top = rows[row as usize * 2];
            let bottom = rows.get(row as usize * 2 + 1).copied().unwrap_or(0);
            for col in 0..w {
                let mask = 1 << (w - 1 - col);
                let symbol = match (top & mask != 0, bottom & mask != 0) {
                    (true, true) => "█",
                    (true, false) => "▀",
                    (false, true) => "▄",
                    (false, false) => " ",
                };
                put(buf, area, cx.saturating_add(col as u16), y.saturating_add(row), symbol, style);
            }
        }
        cx = cx.saturating_add(w as u16 + 1);
    }
    cx.saturating_sub(x).saturating_sub(1)
}

/// Colors of a slider.
#[derive(Clone, Copy, Debug)]
pub struct SliderStyle {
    pub track: Style,
    pub fill: Style,
    pub knob: Style,
}

/// Draws a one-row horizontal slider. `value` runs from 0 (left) to 1 (right).
/// With `from_center` the filled part grows from the middle, for balance.
pub fn hslider(buf: &mut Buffer, area: Rect, value: f32, from_center: bool, style: SliderStyle) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    let v = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    let last = area.width - 1;
    let knob = (v * last as f32).round() as u16;
    let center = last / 2;
    for i in 0..area.width {
        let filled = if from_center { (i >= center && i <= knob) || (i <= center && i >= knob) } else { i <= knob };
        let (symbol, st) = if i == knob {
            ("●", style.knob)
        } else if filled {
            ("━", style.fill)
        } else {
            ("─", style.track)
        };
        buf[(area.x + i, area.y)].set_symbol(symbol).set_style(st);
    }
}

/// The slider value for a pointer at column `x`, for a slider drawn in `area`.
/// Columns outside the slider give 0 or 1.
pub fn hslider_value(area: Rect, x: u16) -> f32 {
    if area.width <= 1 {
        return 0.0;
    }
    let offset = x.saturating_sub(area.x).min(area.width - 1);
    offset as f32 / (area.width - 1) as f32
}

/// Draws a one-column vertical slider. `value` runs from -1 (bottom) to 1 (top);
/// the part between the middle and the knob is filled.
pub fn vslider(buf: &mut Buffer, area: Rect, value: f32, style: SliderStyle) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    let v = if value.is_finite() { value.clamp(-1.0, 1.0) } else { 0.0 };
    let last = area.height - 1;
    let knob = ((1.0 - v) / 2.0 * last as f32).round() as u16;
    let center = last / 2;
    for i in 0..area.height {
        let filled = (i >= center && i <= knob) || (i <= center && i >= knob);
        let (symbol, st) = if i == knob {
            ("■", style.knob)
        } else if filled {
            ("┃", style.fill)
        } else {
            ("│", style.track)
        };
        buf[(area.x, area.y + i)].set_symbol(symbol).set_style(st);
    }
}

/// The slider value in -1..=1 for a pointer at row `y`, for a slider drawn in `area`.
pub fn vslider_value(area: Rect, y: u16) -> f32 {
    if area.height <= 1 {
        return 0.0;
    }
    let offset = y.saturating_sub(area.y).min(area.height - 1);
    1.0 - 2.0 * offset as f32 / (area.height - 1) as f32
}

const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// How many bars of `bar_width` cells with a one-cell gap fit in `width` cells.
pub fn bar_count(width: u16, bar_width: u16) -> usize {
    if bar_width == 0 {
        return 0;
    }
    ((width as usize + 1) / (bar_width as usize + 1)).max(usize::from(width > 0))
}

/// Draws spectrum bars with eighth-block resolution. Each bar is `bar_width` cells wide
/// with a one-cell gap. `color` maps a height between 0 and 1 to a color.
pub fn spectrum(
    buf: &mut Buffer,
    area: Rect,
    bars: &[Bar],
    bar_width: u16,
    peaks: Option<Color>,
    bg: Color,
    color: impl Fn(f32) -> Color,
) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 || bar_width == 0 {
        return;
    }
    let levels = area.height as usize * 8;
    for (i, bar) in bars.iter().enumerate() {
        let x0 = area.x as usize + i * (bar_width as usize + 1);
        if x0 >= area.right() as usize {
            break;
        }
        let level = unit(bar.level);
        let lit = (level * levels as f32).round() as usize;
        let peak_row = peaks.and_then(|_| {
            let peak = (unit(bar.peak) * levels as f32).round() as usize;
            (peak > lit && peak > 0).then(|| (peak - 1) / 8)
        });
        for row in 0..area.height as usize {
            let y = area.bottom() - 1 - row as u16;
            let in_row = lit.saturating_sub(row * 8).min(8);
            let (symbol, fg) = if in_row > 0 {
                (EIGHTHS[in_row], color((row as f32 + 0.5) / area.height as f32))
            } else if peak_row == Some(row) {
                ("▔", peaks.unwrap_or(bg))
            } else {
                (" ", bg)
            };
            for dx in 0..bar_width as usize {
                let x = x0 + dx;
                if x < area.right() as usize {
                    buf[(x as u16, y)].set_symbol(symbol).set_fg(fg).set_bg(bg);
                }
            }
        }
    }
}

/// Draws an oscilloscope trace with braille dots: two samples per cell across,
/// four dot rows per cell. `samples` are in -1..=1, and there should be `area.width * 2`.
pub fn scope(buf: &mut Buffer, area: Rect, samples: &[f32], fg: Color, bg: Color) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    let dot_rows = area.height as usize * 4;
    let mut grid = vec![0u8; area.width as usize * area.height as usize];
    let mut previous: Option<usize> = None;
    for (i, sample) in samples.iter().take(area.width as usize * 2).enumerate() {
        let v = if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 };
        let row = (((1.0 - v) / 2.0) * (dot_rows - 1) as f32).round() as usize;
        // Join to the previous point so steep parts of the wave stay connected.
        let (from, to) = match previous {
            Some(p) if p < row => (p + 1, row),
            Some(p) if p > row => (row, p - 1),
            _ => (row, row),
        };
        for r in from..=to {
            let cell = (r / 4) * area.width as usize + i / 2;
            let bit = match (i % 2, r % 4) {
                (0, 0) => 0x01,
                (0, 1) => 0x02,
                (0, 2) => 0x04,
                (0, _) => 0x40,
                (_, 0) => 0x08,
                (_, 1) => 0x10,
                (_, 2) => 0x20,
                (_, _) => 0x80,
            };
            grid[cell] |= bit;
        }
        previous = Some(row);
    }
    for (index, bits) in grid.iter().enumerate() {
        let x = area.x + (index % area.width as usize) as u16;
        let y = area.y + (index / area.width as usize) as u16;
        let symbol = char::from_u32(0x2800 + *bits as u32).unwrap_or(' ');
        buf[(x, y)].set_char(symbol).set_fg(fg).set_bg(bg);
    }
}

fn unit(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

/// Formats seconds as `M:SS`, or `H:MM:SS` from one hour up.
pub fn format_time(total_secs: u64) -> String {
    let (h, m, s) = (total_secs / 3600, total_secs / 60 % 60, total_secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect()
    }

    #[test]
    fn fit_respects_wide_characters_and_drops_control_codes() {
        assert_eq!(fit("hello", 3), "hel");
        assert_eq!(fit("日本語", 5), "日本");
        assert_eq!(fit("日本語", 1), "");
        assert_eq!(fit("a\u{1b}[31mb\u{7}c", 10), "a[31mbc");
        assert_eq!(fit("e\u{301}x", 1), "e\u{301}");
        assert_eq!(fit("", 4), "");
        assert_eq!(fit("abc", 0), "");
    }

    #[test]
    fn fit_ellipsis_marks_cut_text() {
        assert_eq!(fit_ellipsis("hello world", 6), "hello…");
        assert_eq!(fit_ellipsis("hello", 5), "hello");
        assert_eq!(fit_ellipsis("hello", 0), "");
        assert_eq!(fit_ellipsis("日本語", 4), "日…");
    }

    #[test]
    fn pad_always_gives_the_exact_width() {
        for text in ["", "abc", "日本語テキスト", "👩‍👩‍👧 family", "e\u{301}e\u{301}"] {
            for w in 0..12 {
                assert_eq!(width(&pad(text, w)), w, "{text:?} at {w}");
            }
        }
    }

    #[test]
    fn marquee_keeps_short_text_still() {
        assert_eq!(marquee("abc", 6, 0), "abc   ");
        assert_eq!(marquee("abc", 6, 17), "abc   ");
        assert_eq!(marquee("abc", 0, 1), "");
    }

    #[test]
    fn marquee_scrolls_and_loops_long_text() {
        let text = "abcdefgh";
        assert_eq!(marquee(text, 5, 0), "abcde");
        assert_eq!(marquee(text, 5, 1), "bcdef");
        assert_eq!(marquee(text, 5, 6), "gh  *");
        let cycle = text.len() + MARQUEE_GAP.len();
        assert_eq!(marquee(text, 5, cycle), "abcde");
        assert_eq!(marquee(text, 5, cycle * 3 + 2), "cdefg");
    }

    #[test]
    fn marquee_is_exactly_as_wide_as_asked_for_any_text_and_step() {
        let texts = ["日本語のとても長いタイトルです", "mixed 日本 text with 絵文字 😀😀 inside it", "a\u{1b}b\u{0}c long enough to scroll around", "🇯🇵🇯🇵🇯🇵🇯🇵🇯🇵🇯🇵 flags"];
        for text in texts {
            for w in 1..20 {
                for step in 0..60 {
                    let shown = marquee(text, w, step);
                    assert_eq!(width(&shown), w, "{text:?} width {w} step {step}: {shown:?}");
                    assert!(!shown.chars().any(char::is_control));
                }
            }
        }
    }

    #[test]
    fn put_clips_to_the_area() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
        let area = Rect::new(2, 0, 4, 1);
        assert_eq!(put(&mut buf, area, 2, 0, "abcdefgh", Style::new()), 4);
        assert_eq!(row(&buf, 0), "  abcd    ");
        assert_eq!(put(&mut buf, area, 9, 0, "x", Style::new()), 0);
        assert_eq!(put(&mut buf, area, 2, 1, "x", Style::new()), 0);
        assert_eq!(put(&mut buf, area, 5, 0, "日", Style::new()), 0);
    }

    #[test]
    fn big_text_draws_three_rows_and_reports_its_width() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 13, 3));
        let full = buf.area;
        let used = big_text(&mut buf, full, 0, 0, "1:07", Style::new());
        assert_eq!(used, big_width("1:07"));
        assert_eq!(used, 13);
        assert_eq!(row(&buf, 0), "▄█  ▄ █▀█ ▀▀█");
        assert_eq!(row(&buf, 1), " █  ▄ █ █   █");
        assert_eq!(row(&buf, 2), "▀▀▀   ▀▀▀   ▀");
    }

    #[test]
    fn big_text_skips_unknown_characters_and_clips() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        let full = buf.area;
        big_text(&mut buf, full, 2, 1, "8x8:8", Style::new());
        assert_eq!(big_width("x"), 0);
        assert_eq!(big_width(""), 0);
        assert_eq!(row(&buf, 1), "  █▀");
    }

    fn slider_style() -> SliderStyle {
        SliderStyle { track: Style::new(), fill: Style::new(), knob: Style::new() }
    }

    #[test]
    fn hslider_places_the_knob_and_inverts_through_value_at() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 11, 1));
        let full = buf.area;
        hslider(&mut buf, full, 0.5, false, slider_style());
        assert_eq!(row(&buf, 0), "━━━━━●─────");
        hslider(&mut buf, full, 0.0, false, slider_style());
        assert_eq!(row(&buf, 0), "●──────────");
        hslider(&mut buf, full, f32::NAN, false, slider_style());
        assert_eq!(row(&buf, 0), "●──────────");
        hslider(&mut buf, full, 7.0, false, slider_style());
        assert_eq!(row(&buf, 0), "━━━━━━━━━━●");
        hslider(&mut buf, full, 0.8, true, slider_style());
        assert_eq!(row(&buf, 0), "─────━━━●──");
        hslider(&mut buf, full, 0.2, true, slider_style());
        assert_eq!(row(&buf, 0), "──●━━━─────");

        let area = Rect::new(4, 0, 11, 1);
        assert_eq!(hslider_value(area, 4), 0.0);
        assert_eq!(hslider_value(area, 9), 0.5);
        assert_eq!(hslider_value(area, 14), 1.0);
        assert_eq!(hslider_value(area, 0), 0.0);
        assert_eq!(hslider_value(area, 200), 1.0);
        assert_eq!(hslider_value(Rect::new(0, 0, 1, 1), 0), 0.0);
        assert_eq!(hslider_value(Rect::new(0, 0, 0, 0), 5), 0.0);
    }

    #[test]
    fn sliders_ignore_empty_and_off_screen_areas() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 3));
        hslider(&mut buf, Rect::new(0, 0, 0, 1), 0.5, false, slider_style());
        hslider(&mut buf, Rect::new(10, 10, 5, 1), 0.5, false, slider_style());
        vslider(&mut buf, Rect::new(0, 0, 1, 0), 0.5, slider_style());
        vslider(&mut buf, Rect::new(2, 1, 9, 9), 0.5, slider_style());
        fill(&mut buf, Rect::new(1, 1, 50, 50), Style::new());
    }

    #[test]
    fn vslider_places_the_knob_and_inverts_through_value_at() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 1, 5));
        let full = buf.area;
        let column = |buf: &Buffer| (0..5).map(|y| buf[(0, y)].symbol().to_string()).collect::<String>();
        vslider(&mut buf, full, 1.0, slider_style());
        assert_eq!(column(&buf), "■┃┃││");
        vslider(&mut buf, full, 0.0, slider_style());
        assert_eq!(column(&buf), "││■││");
        vslider(&mut buf, full, -1.0, slider_style());
        assert_eq!(column(&buf), "││┃┃■");
        let area = Rect::new(0, 2, 1, 5);
        assert_eq!(vslider_value(area, 2), 1.0);
        assert_eq!(vslider_value(area, 4), 0.0);
        assert_eq!(vslider_value(area, 6), -1.0);
        assert_eq!(vslider_value(area, 0), 1.0);
        assert_eq!(vslider_value(area, 99), -1.0);
        assert_eq!(vslider_value(Rect::new(0, 0, 1, 1), 0), 0.0);
    }

    #[test]
    fn bar_count_fits_bars_with_gaps() {
        assert_eq!(bar_count(0, 2), 0);
        assert_eq!(bar_count(1, 2), 1);
        assert_eq!(bar_count(2, 2), 1);
        assert_eq!(bar_count(5, 2), 2);
        assert_eq!(bar_count(8, 2), 3);
        assert_eq!(bar_count(10, 1), 5);
        assert_eq!(bar_count(10, 0), 0);
    }

    #[test]
    fn spectrum_draws_levels_and_peaks() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 7, 2));
        let full = buf.area;
        let bars = [
            Bar { level: 1.0, peak: 1.0 },
            Bar { level: 0.25, peak: 0.75 },
            Bar { level: 0.0, peak: 0.0 },
            Bar { level: f32::NAN, peak: f32::INFINITY },
            Bar { level: 0.5, peak: 0.5 },
        ];
        spectrum(&mut buf, full, &bars, 1, Some(Color::White), Color::Black, |_| Color::Green);
        assert_eq!(row(&buf, 0), "█ ▔    ");
        assert_eq!(row(&buf, 1), "█ ▄    ");
        assert_eq!(buf[(0, 0)].fg, Color::Green);
        assert_eq!(buf[(2, 0)].fg, Color::White);
    }

    #[test]
    fn spectrum_survives_degenerate_input() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        let full = buf.area;
        let bars = vec![Bar { level: 0.5, peak: 0.9 }; 300];
        spectrum(&mut buf, full, &bars, 3, None, Color::Black, |_| Color::Green);
        spectrum(&mut buf, full, &bars, 0, None, Color::Black, |_| Color::Green);
        spectrum(&mut buf, Rect::new(0, 0, 0, 0), &bars, 1, None, Color::Black, |_| Color::Green);
        spectrum(&mut buf, Rect::new(3, 1, 40, 40), &[], 1, None, Color::Black, |_| Color::Green);
    }

    #[test]
    fn scope_draws_a_flat_line_for_silence_and_survives_bad_samples() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        let full = buf.area;
        scope(&mut buf, full, &[0.0; 8], Color::Green, Color::Black);
        assert!(row(&buf, 0).chars().all(|c| ('\u{2801}'..='\u{28ff}').contains(&c)));
        scope(&mut buf, full, &[f32::NAN, 9.0, -9.0, f32::INFINITY], Color::Green, Color::Black);
        scope(&mut buf, full, &[], Color::Green, Color::Black);
        assert_eq!(row(&buf, 0), "\u{2800}".repeat(4));
        scope(&mut buf, Rect::new(0, 0, 0, 0), &[0.0], Color::Green, Color::Black);
        scope(&mut buf, full, &[1.0; 500], Color::Green, Color::Black);
    }

    #[test]
    fn format_time_switches_to_hours() {
        assert_eq!(format_time(0), "0:00");
        assert_eq!(format_time(59), "0:59");
        assert_eq!(format_time(605), "10:05");
        assert_eq!(format_time(3600), "1:00:00");
        assert_eq!(format_time(360_000), "100:00:00");
    }
}
