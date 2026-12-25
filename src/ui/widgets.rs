//! Drawing helpers shared by the panes: text fitting, the title marquee, large digits,
//! sliders and the visualizer.

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::theme::Theme;
use crate::config::{ScopeStyle, VisStyle};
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

/// Gives a cell a style in place of the one it had. A style only adds to the modifiers
/// of a cell, so without this the bold or reverse video of what was drawn underneath
/// shows through whatever is drawn over it: a dialog over a pane, for one.
fn restyle(cell: &mut Cell, style: Style) {
    cell.modifier = Modifier::empty();
    cell.set_style(style);
}

/// Writes text at a position, clipped to `area`. Returns the cells used.
pub fn put(buf: &mut Buffer, area: Rect, x: u16, y: u16, text: &str, style: Style) -> u16 {
    if y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
        return 0;
    }
    let room = (area.right() - x) as usize;
    let fitted = fit(text, room);
    let used = width(&fitted) as u16;
    for cx in x..x.saturating_add(used) {
        if let Some(cell) = buf.cell_mut((cx, y)) {
            cell.modifier = Modifier::empty();
        }
    }
    buf.set_string(x, y, fitted, style);
    used
}

/// Fills an area with spaces in a style.
pub fn fill(buf: &mut Buffer, area: Rect, style: Style) {
    let area = area.intersection(buf.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            restyle(buf[(x, y)].set_symbol(" "), style);
        }
    }
}

/// Height in rows of text drawn by [`big_text`].
pub const BIG_ROWS: u16 = 3;

/// The left, middle and right parts of each row of a segment digit. The middle part
/// is repeated to make the digit wider.
type Segments = [(&'static str, &'static str, &'static str); 3];

/// A corner sits in the middle of its cell, so every digit is two rows high and half
/// a cell narrower than its cells at either side. A stroke that ends without a corner
/// ends on a half line (`╻`, `╹`, `╺`, `╸`), which stops in the middle of the cell too.
/// A whole line there would reach the edge of the cell and make the digit taller or
/// wider than the others.
fn segments(c: char) -> Option<Segments> {
    Some(match c {
        '0' => [("┏", "━", "┓"), ("┃", " ", "┃"), ("┗", "━", "┛")],
        '1' => [(" ", " ", "╻"), (" ", " ", "┃"), (" ", " ", "╹")],
        '2' => [("╺", "━", "┓"), ("┏", "━", "┛"), ("┗", "━", "╸")],
        '3' => [("╺", "━", "┓"), ("╺", "━", "┫"), ("╺", "━", "┛")],
        '4' => [("╻", " ", "╻"), ("┗", "━", "┫"), (" ", " ", "╹")],
        '5' => [("┏", "━", "╸"), ("┗", "━", "┓"), ("╺", "━", "┛")],
        '6' => [("┏", "━", "╸"), ("┣", "━", "┓"), ("┗", "━", "┛")],
        '7' => [("╺", "━", "┓"), (" ", " ", "┃"), (" ", " ", "╹")],
        '8' => [("┏", "━", "┓"), ("┣", "━", "┫"), ("┗", "━", "┛")],
        '9' => [("┏", "━", "┓"), ("┗", "━", "┫"), ("╺", "━", "┛")],
        ' ' => [(" ", " ", " "); 3],
        _ => return None,
    })
}

/// Cells one character of [`big_text`] takes, or `None` for a character it skips.
fn big_char_width(c: char, digit_width: u16) -> Option<u16> {
    match c {
        ':' => Some(1),
        '-' => Some(2),
        _ => segments(c).map(|_| digit_width.max(2)),
    }
}

/// Cells [`big_text`] needs for this text with digits of `digit_width` cells.
pub fn big_width(text: &str, digit_width: u16) -> u16 {
    let mut total = 0u16;
    for c in text.chars() {
        if let Some(w) = big_char_width(c, digit_width) {
            total = total.saturating_add(w + 1);
        }
    }
    total.saturating_sub(1)
}

/// Draws digits, `:`, `-` and blanks three rows high as segment digits made of
/// box-drawing lines. Characters without a glyph are skipped. Returns the cells used.
pub fn big_text(buf: &mut Buffer, area: Rect, x: u16, y: u16, text: &str, digit_width: u16, style: Style) -> u16 {
    let mut cx = x;
    for c in text.chars() {
        let Some(w) = big_char_width(c, digit_width) else { continue };
        match c {
            ':' => {
                put(buf, area, cx, y, "▪", style);
                put(buf, area, cx, y.saturating_add(2), "▪", style);
            }
            '-' => {
                put(buf, area, cx, y.saturating_add(1), "━━", style);
            }
            _ => {
                let rows = segments(c).unwrap_or([(" ", " ", " "); 3]);
                for (row, (left, middle, right)) in rows.into_iter().enumerate() {
                    let ry = y.saturating_add(row as u16);
                    put(buf, area, cx, ry, left, style);
                    for col in 1..w - 1 {
                        put(buf, area, cx.saturating_add(col), ry, middle, style);
                    }
                    put(buf, area, cx.saturating_add(w - 1), ry, right, style);
                }
            }
        }
        cx = cx.saturating_add(w + 1);
    }
    cx.saturating_sub(x).saturating_sub(1)
}

/// How a horizontal slider is drawn.
#[derive(Clone, Copy, Debug)]
pub struct SliderStyle {
    /// The groove, drawn with `glyph` in every cell the thumb does not cover.
    pub groove: Style,
    pub glyph: &'static str,
    pub thumb: Style,
    /// Width of the thumb in cells.
    pub thumb_cells: u16,
}

/// Draws the groove of a slider without a thumb.
pub fn groove(buf: &mut Buffer, area: Rect, style: SliderStyle) {
    let area = area.intersection(buf.area);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buf[(x, y)].set_symbol(style.glyph).set_style(style.groove);
        }
    }
}

/// Draws a one-row horizontal slider. `value` runs from 0 (left) to 1 (right). The
/// thumb moves in steps of half a cell.
pub fn hslider(buf: &mut Buffer, area: Rect, value: f32, style: SliderStyle) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    groove(buf, Rect { height: 1, ..area }, style);
    let v = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    let thumb = style.thumb_cells.clamp(1, area.width);
    // Position of the thumb's left edge in half cells.
    let half = (v * f32::from(2 * (area.width - thumb))).round() as u16;
    let first = area.x + half / 2;
    let mut cell = |x: u16, symbol: &str| {
        if x < area.right() {
            buf[(x, area.y)].set_symbol(symbol).set_style(style.thumb);
        }
    };
    if half.is_multiple_of(2) {
        for i in 0..thumb {
            cell(first + i, "█");
        }
    } else {
        cell(first, "▐");
        for i in 1..thumb {
            cell(first + i, "█");
        }
        cell(first + thumb, "▌");
    }
}

/// The slider value for a pointer at column `x`, for a slider drawn in `area` with a
/// thumb of `thumb_cells`: the value that centers the thumb under the pointer.
/// Columns outside the slider give 0 or 1.
pub fn hslider_value(area: Rect, x: u16, thumb_cells: u16) -> f32 {
    let thumb = thumb_cells.clamp(1, area.width.max(1));
    if area.width <= thumb {
        return 0.0;
    }
    let travel = f32::from(area.width - thumb);
    let pointer = f32::from(x.saturating_sub(area.x).min(area.width - 1)) + 0.5;
    ((pointer - f32::from(thumb) / 2.0) / travel).clamp(0.0, 1.0)
}

/// Draws the seek bar. Given two rows, it draws a thin groove along the line where the
/// rows meet and a thumb half in each row: half blocks are the only way to keep a thumb
/// clear of what is above it and of what is below it at once. Given one row, it draws
/// [`hslider`]. `value` runs from 0 to 1; `None` leaves the groove without a thumb.
pub fn seek_bar(buf: &mut Buffer, area: Rect, value: Option<f32>, style: SliderStyle) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    if area.height == 1 {
        match value {
            Some(value) => hslider(buf, area, value, style),
            None => groove(buf, area, style),
        }
        return;
    }
    let (upper, lower) = (area.y, area.y + 1);
    for x in area.left()..area.right() {
        restyle(buf[(x, upper)].set_symbol("▁"), style.groove);
        restyle(buf[(x, lower)].set_symbol("▔"), style.groove);
    }
    let Some(value) = value else { return };
    let thumb = style.thumb_cells.clamp(1, area.width);
    let first = area.x + (unit(value) * f32::from(area.width - thumb)).round() as u16;
    for x in first..first + thumb {
        restyle(buf[(x, upper)].set_symbol("▄"), style.thumb);
        restyle(buf[(x, lower)].set_symbol("▀"), style.thumb);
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

/// The lit and unlit glyphs of a lamp. They differ in shape as well as in color.
pub fn led_glyph(on: bool) -> &'static str {
    if on { "■" } else { "□" }
}

/// Draws a button: the label with a space either side on the button face. Returns
/// the cells used.
pub fn tile(buf: &mut Buffer, clip: Rect, x: u16, y: u16, label: &str, style: Style) -> u16 {
    put(buf, clip, x, y, &format!(" {label} "), style)
}

/// Cells a [`tile`] with this label takes.
pub fn tile_width(label: &str) -> u16 {
    width(label) as u16 + 2
}

/// Draws a latching button: a lamp followed by the button. Returns the cells used.
pub fn led_tile(buf: &mut Buffer, clip: Rect, (x, y): (u16, u16), label: &str, on: bool, pressed: bool, theme: &Theme) -> u16 {
    let lamp = put(buf, clip, x, y, led_glyph(on), theme.led(on));
    lamp + tile(buf, clip, x.saturating_add(lamp), y, label, theme.tile(pressed))
}

/// Cells a [`led_tile`] with this label takes.
pub fn led_tile_width(label: &str) -> u16 {
    tile_width(label) + 1
}

/// Draws the frame of a pane or dialog: a title bar with the caption between two
/// rails, and a thin border on the other sides. Returns the area inside.
pub fn window(buf: &mut Buffer, area: Rect, caption: &str, focused: bool, theme: &Theme) -> Rect {
    let area = area.intersection(buf.area);
    fill(buf, area, theme.base());
    if area.width < 2 || area.height < 2 {
        return Rect::default();
    }
    let border = theme.border(focused);
    let rails = theme.rails(focused);
    let (left, right, top, bottom) = (area.x, area.right() - 1, area.y, area.bottom() - 1);
    for x in left + 1..right {
        buf[(x, top)].set_symbol("═").set_style(rails);
        buf[(x, bottom)].set_symbol("─").set_style(border);
    }
    for y in top + 1..bottom {
        buf[(left, y)].set_symbol("│").set_style(border);
        buf[(right, y)].set_symbol("│").set_style(border);
    }
    for (x, y, symbol, style) in
        [(left, top, "╒", rails), (right, top, "╕", rails), (left, bottom, "└", border), (right, bottom, "┘", border)]
    {
        buf[(x, y)].set_symbol(symbol).set_style(style);
    }
    let room = area.width.saturating_sub(6) as usize;
    let label = format!(" {} ", fit(caption, room));
    let used = width(&label) as u16;
    if used >= 3 {
        let x = area.x + (area.width - used) / 2;
        put(buf, area, x, top, &label, theme.caption(focused));
    }
    Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2)
}

/// Draws a mark on the right of a title bar drawn by [`window`], and returns its area
/// for the mouse. Narrow windows have no marks.
pub fn title_mark(buf: &mut Buffer, area: Rect, symbol: &str, focused: bool, theme: &Theme) -> Option<Rect> {
    let area = area.intersection(buf.area);
    if area.width < 24 || area.height == 0 {
        return None;
    }
    let mark = Rect::new(area.right() - 5, area.y, 3, 1);
    put(buf, area, mark.x, mark.y, &format!(" {symbol} "), theme.rails(focused));
    Some(mark)
}

const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// How many bars of `bar_width` cells, `gap` cells apart, fit in `width` cells.
pub fn bar_count(width: u16, bar_width: u16, gap: u16) -> usize {
    if bar_width == 0 {
        return 0;
    }
    ((width as usize + gap as usize) / (bar_width as usize + gap as usize)).max(usize::from(width > 0))
}

/// Shape and colors of the spectrum analyzer.
#[derive(Clone, Copy, Debug)]
pub struct SpectrumStyle {
    pub bar_width: u16,
    pub gap: u16,
    pub coloring: VisStyle,
    /// Color of the peak caps, or `None` to leave them out.
    pub peaks: Option<Color>,
    pub bg: Color,
}

/// Draws spectrum bars with eighth-block resolution. `ramp` maps a height between 0
/// and 1 to a color. Each half row is one color band; a cell the bar only partly fills
/// takes the color of its lower band.
pub fn spectrum(buf: &mut Buffer, area: Rect, bars: &[Bar], style: SpectrumStyle, ramp: impl Fn(f32) -> Color) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 || style.bar_width == 0 {
        return;
    }
    let levels = area.height as usize * 8;
    let bands = area.height as usize * 2;
    for (i, bar) in bars.iter().enumerate() {
        let x0 = area.x as usize + i * (style.bar_width as usize + style.gap as usize);
        if x0 >= area.right() as usize {
            break;
        }
        let lit = (unit(bar.level) * levels as f32).round() as usize;
        // The color of a band: by its own height, by its distance from the tip of the
        // bar, or one color for the whole bar.
        let band_color = |band: usize| {
            let height = (band as f32 + 0.5) / bands as f32;
            match style.coloring {
                VisStyle::Normal => ramp(height),
                VisStyle::Fire => ramp(1.0 - (lit as f32 / levels as f32 - height).max(0.0)),
                VisStyle::Line => ramp(lit as f32 / levels as f32),
            }
        };
        let peak = style.peaks.and_then(|color| {
            let peak = (unit(bar.peak) * levels as f32).round() as usize;
            (peak > lit && peak > 0).then(|| ((peak - 1) / 8, (peak - 1) % 8, color))
        });
        for row in 0..area.height as usize {
            let y = area.bottom() - 1 - row as u16;
            let in_row = lit.saturating_sub(row * 8).min(8);
            let (symbol, fg, bg) = match (in_row, peak) {
                (8, _) => ("▄", band_color(row * 2), band_color(row * 2 + 1)),
                (1..8, _) => (EIGHTHS[in_row], band_color(row * 2), style.bg),
                (_, Some((peak_row, step, color))) if peak_row == row => {
                    (["▁", "▁", "▁", "━", "━", "▔", "▔", "▔"][step], color, style.bg)
                }
                _ => (" ", style.bg, style.bg),
            };
            for dx in 0..style.bar_width as usize {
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
/// `colors` are for the rows at the center line and for the rows away from it.
pub fn scope(buf: &mut Buffer, area: Rect, samples: &[f32], style: ScopeStyle, colors: [Color; 2], bg: Color) {
    let area = area.intersection(buf.area);
    if area.width == 0 || area.height == 0 {
        return;
    }
    let dot_rows = area.height as usize * 4;
    let center = (dot_rows - 1) / 2;
    let mut grid = vec![0u8; area.width as usize * area.height as usize];
    let mut previous: Option<usize> = None;
    for (i, sample) in samples.iter().take(area.width as usize * 2).enumerate() {
        let v = if sample.is_finite() { sample.clamp(-1.0, 1.0) } else { 0.0 };
        let row = (((1.0 - v) / 2.0) * (dot_rows - 1) as f32).round() as usize;
        let (from, to) = match (style, previous) {
            (ScopeStyle::Dots, _) => (row, row),
            (ScopeStyle::Solid, _) => (row.min(center), row.max(center)),
            // Join to the previous point so steep parts of the wave stay connected.
            (ScopeStyle::Lines, Some(p)) if p < row => (p + 1, row),
            (ScopeStyle::Lines, Some(p)) if p > row => (row, p - 1),
            (ScopeStyle::Lines, _) => (row, row),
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
    let middle = (area.height as usize - 1) as f32 / 2.0;
    for (index, bits) in grid.iter().enumerate() {
        let column = index % area.width as usize;
        let row = index / area.width as usize;
        let near = (row as f32 - middle).abs() < 1.0;
        let symbol = char::from_u32(0x2800 + *bits as u32).unwrap_or(' ');
        buf[(area.x + column as u16, area.y + row as u16)]
            .set_char(symbol)
            .set_fg(if near { colors[0] } else { colors[1] })
            .set_bg(bg);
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
    fn big_text_draws_segment_digits_and_reports_its_width() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 13, 3));
        let full = buf.area;
        let used = big_text(&mut buf, full, 0, 0, "1:07", 3, Style::new());
        assert_eq!(used, big_width("1:07", 3));
        assert_eq!(used, 13);
        assert_eq!(row(&buf, 0), "  ╻ ▪ ┏━┓ ╺━┓");
        assert_eq!(row(&buf, 1), "  ┃   ┃ ┃   ┃");
        assert_eq!(row(&buf, 2), "  ╹ ▪ ┗━┛   ╹");
    }

    #[test]
    fn every_digit_is_as_tall_and_as_wide_as_the_others() {
        // A whole line in the first or last row reaches the edge of its cell, and so
        // does one at the left or right end of any row. A corner or a half line stops
        // in the middle.
        for c in "0123456789".chars() {
            let rows = segments(c).unwrap();
            for (left, middle, right) in [rows[0], rows[2]] {
                assert!(![left, middle, right].contains(&"┃"), "{c} reaches the top or the bottom of its cells");
            }
            for (left, _, right) in rows {
                assert!(left != "━" && right != "━", "{c} reaches the side of its cells");
            }
        }
    }

    #[test]
    fn drawing_over_a_cell_drops_the_bold_and_reverse_video_it_had() {
        let loud = Modifier::REVERSED | Modifier::BOLD;
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 2));
        let full = buf.area;
        fill(&mut buf, full, Style::new().add_modifier(loud));
        put(&mut buf, full, 0, 0, "ab", Style::new());
        fill(&mut buf, Rect::new(0, 1, 6, 1), Style::new());
        assert!(buf[(0, 0)].modifier.is_empty() && buf[(1, 0)].modifier.is_empty());
        assert_eq!(buf[(2, 0)].modifier, loud, "a cell that was not drawn over keeps its own");
        assert!((0..6).all(|x| buf[(x, 1)].modifier.is_empty()));
        put(&mut buf, full, 0, 1, "c", Style::new().add_modifier(Modifier::BOLD));
        assert_eq!(buf[(0, 1)].modifier, Modifier::BOLD, "a style still brings its own");
    }

    #[test]
    fn big_text_widens_digits_and_draws_the_minus_sign() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 3));
        let full = buf.area;
        assert_eq!(big_text(&mut buf, full, 0, 0, "-25", 4, Style::new()), 12);
        assert_eq!(row(&buf, 0), "   ╺━━┓ ┏━━╸");
        assert_eq!(row(&buf, 1), "━━ ┏━━┛ ┗━━┓");
        assert_eq!(row(&buf, 2), "   ┗━━╸ ╺━━┛");
    }

    #[test]
    fn big_text_keeps_the_place_of_unlit_digits() {
        assert_eq!(big_width("  :  ", 3), big_width("12:34", 3));
        let mut buf = Buffer::empty(Rect::new(0, 0, 17, 3));
        let full = buf.area;
        big_text(&mut buf, full, 0, 0, "  :  ", 3, Style::new());
        assert_eq!(row(&buf, 0), "        ▪        ");
        assert_eq!(row(&buf, 1).trim(), "");
    }

    #[test]
    fn big_text_skips_unknown_characters_and_clips() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        let full = buf.area;
        big_text(&mut buf, full, 2, 1, "8x8:8", 3, Style::new());
        assert_eq!(big_width("x", 3), 0);
        assert_eq!(big_width("", 3), 0);
        assert_eq!(row(&buf, 1), "  ┏━");
    }

    fn slider_style() -> SliderStyle {
        SliderStyle { groove: Style::new(), glyph: "─", thumb: Style::new(), thumb_cells: 2 }
    }

    #[test]
    fn hslider_moves_its_thumb_by_half_cells() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 11, 1));
        let full = buf.area;
        hslider(&mut buf, full, 0.5, slider_style());
        assert_eq!(row(&buf, 0), "────▐█▌────");
        hslider(&mut buf, full, 0.0, slider_style());
        assert_eq!(row(&buf, 0), "██─────────");
        hslider(&mut buf, full, f32::NAN, slider_style());
        assert_eq!(row(&buf, 0), "██─────────");
        hslider(&mut buf, full, 7.0, slider_style());
        assert_eq!(row(&buf, 0), "─────────██");
        hslider(&mut buf, full, 1.0 / 3.0, slider_style());
        assert_eq!(row(&buf, 0), "───██──────");
        groove(&mut buf, full, slider_style());
        assert_eq!(row(&buf, 0), "───────────");
        // A thumb wider than the slider fills it.
        let mut small = Buffer::empty(Rect::new(0, 0, 1, 1));
        let area = small.area;
        hslider(&mut small, area, 0.5, slider_style());
        assert_eq!(row(&small, 0), "█");
    }

    #[test]
    fn the_seek_bar_draws_its_thumb_half_in_each_of_two_rows() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 2));
        let full = buf.area;
        seek_bar(&mut buf, full, Some(0.5), slider_style());
        assert_eq!([row(&buf, 0), row(&buf, 1)], ["▁▁▁▁▄▄▁▁▁▁", "▔▔▔▔▀▀▔▔▔▔"]);
        seek_bar(&mut buf, full, Some(0.0), slider_style());
        assert_eq!([row(&buf, 0), row(&buf, 1)], ["▄▄▁▁▁▁▁▁▁▁", "▀▀▔▔▔▔▔▔▔▔"]);
        seek_bar(&mut buf, full, Some(7.0), slider_style());
        assert_eq!([row(&buf, 0), row(&buf, 1)], ["▁▁▁▁▁▁▁▁▄▄", "▔▔▔▔▔▔▔▔▀▀"]);
        seek_bar(&mut buf, full, None, slider_style());
        assert_eq!([row(&buf, 0), row(&buf, 1)], ["▁".repeat(10), "▔".repeat(10)]);
        // A click puts the thumb under the pointer.
        for thumb in [1, 2, 4] {
            let style = SliderStyle { thumb_cells: thumb, ..slider_style() };
            for x in 0..10 {
                seek_bar(&mut buf, full, Some(hslider_value(full, x, thumb)), style);
                assert_eq!(buf[(x, 0)].symbol(), "▄", "thumb of {thumb} after a click at {x}: {}", row(&buf, 0));
            }
        }
    }

    #[test]
    fn the_seek_bar_in_one_row_is_a_plain_slider() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 1));
        let full = buf.area;
        seek_bar(&mut buf, full, Some(1.0), slider_style());
        assert_eq!(row(&buf, 0), "────────██");
        seek_bar(&mut buf, full, None, slider_style());
        assert_eq!(row(&buf, 0), "──────────");
        seek_bar(&mut buf, Rect::new(4, 4, 9, 9), Some(0.5), slider_style());
        seek_bar(&mut buf, Rect::default(), Some(0.5), slider_style());
    }

    #[test]
    fn a_click_puts_the_thumb_under_the_pointer() {
        let area = Rect::new(4, 0, 11, 1);
        assert_eq!(hslider_value(area, 4, 2), 0.0);
        assert_eq!(hslider_value(area, 9, 2), 0.5);
        assert_eq!(hslider_value(area, 14, 2), 1.0);
        assert_eq!(hslider_value(area, 0, 2), 0.0);
        assert_eq!(hslider_value(area, 200, 2), 1.0);
        assert_eq!(hslider_value(Rect::new(0, 0, 1, 1), 0, 2), 0.0);
        assert_eq!(hslider_value(Rect::new(0, 0, 0, 0), 5, 2), 0.0);
        for thumb in [1, 2, 4] {
            let style = SliderStyle { thumb_cells: thumb, ..slider_style() };
            for x in 0..11 {
                let mut buf = Buffer::empty(Rect::new(0, 0, 11, 1));
                let full = buf.area;
                hslider(&mut buf, full, hslider_value(full, x, thumb), style);
                assert_ne!(buf[(x, 0)].symbol(), "─", "thumb of {thumb} after a click at {x}: {}", row(&buf, 0));
            }
        }
    }

    #[test]
    fn sliders_ignore_empty_and_off_screen_areas() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 3));
        hslider(&mut buf, Rect::new(0, 0, 0, 1), 0.5, slider_style());
        hslider(&mut buf, Rect::new(10, 10, 5, 1), 0.5, slider_style());
        groove(&mut buf, Rect::new(2, 1, 9, 9), slider_style());
        fill(&mut buf, Rect::new(1, 1, 50, 50), Style::new());
    }

    #[test]
    fn vslider_value_runs_from_the_top_row_to_the_bottom_row() {
        let area = Rect::new(0, 2, 1, 5);
        assert_eq!(vslider_value(area, 2), 1.0);
        assert_eq!(vslider_value(area, 4), 0.0);
        assert_eq!(vslider_value(area, 6), -1.0);
        assert_eq!(vslider_value(area, 0), 1.0);
        assert_eq!(vslider_value(area, 99), -1.0);
        assert_eq!(vslider_value(Rect::new(0, 0, 1, 1), 0), 0.0);
    }

    #[test]
    fn tiles_are_padded_labels_and_lamps_differ_in_shape() {
        let theme = crate::ui::theme::by_name("classic");
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 1));
        let full = buf.area;
        assert_eq!(tile(&mut buf, full, 0, 0, "▶", theme.tile(false)), tile_width("▶"));
        assert_eq!(led_tile(&mut buf, full, (3, 0), "EQ", true, false, &theme), led_tile_width("EQ"));
        assert_eq!(led_tile(&mut buf, full, (8, 0), "PL", false, false, &theme), 4, "clipped at the edge");
        assert_eq!(row(&buf, 0), " ▶ ■ EQ □ PL");
        assert_eq!(buf[(1, 0)].bg, theme.button);
        assert_eq!(buf[(3, 0)].fg, theme.led_on);
        assert_eq!(buf[(8, 0)].fg, theme.led_off);
        assert_eq!(buf[(3, 0)].bg, theme.well);
    }

    #[test]
    fn window_draws_a_title_bar_with_rails_and_a_thin_border() {
        let theme = crate::ui::theme::by_name("classic");
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 4));
        let full = buf.area;
        assert_eq!(window(&mut buf, full, "TITLE", true, &theme), Rect::new(1, 1, 18, 2));
        assert_eq!(row(&buf, 0), "╒═════ TITLE ══════╕");
        assert_eq!(row(&buf, 1), "│                  │");
        assert_eq!(row(&buf, 3), "└──────────────────┘");
        assert_eq!(buf[(1, 0)].fg, theme.rail);
        assert_eq!(buf[(0, 1)].fg, theme.rail);
        assert_eq!(buf[(8, 0)].fg, theme.caption);
        window(&mut buf, full, "TITLE", false, &theme);
        assert_eq!(buf[(1, 0)].fg, theme.rail_dim);
        assert_eq!(buf[(0, 1)].fg, theme.border);
        // A caption that does not fit is cut, and tiny areas draw nothing.
        let mut small = Buffer::empty(Rect::new(0, 0, 9, 2));
        let area = small.area;
        window(&mut small, area, "A LONG CAPTION", true, &theme);
        assert_eq!(row(&small, 0), "╒═ A L ═╕");
        assert_eq!(window(&mut small, Rect::new(0, 0, 1, 1), "X", true, &theme), Rect::default());
        assert_eq!(window(&mut small, Rect::new(30, 30, 5, 5), "X", true, &theme), Rect::default());
    }

    #[test]
    fn bar_count_fits_bars_with_gaps() {
        assert_eq!(bar_count(0, 2, 1), 0);
        assert_eq!(bar_count(1, 2, 1), 1);
        assert_eq!(bar_count(2, 2, 1), 1);
        assert_eq!(bar_count(5, 2, 1), 2);
        assert_eq!(bar_count(8, 2, 1), 3);
        assert_eq!(bar_count(10, 1, 1), 5);
        assert_eq!(bar_count(37, 1, 1), 19);
        assert_eq!(bar_count(10, 1, 0), 10);
        assert_eq!(bar_count(10, 0, 1), 0);
    }

    fn spectrum_style(coloring: VisStyle) -> SpectrumStyle {
        SpectrumStyle { bar_width: 1, gap: 1, coloring, peaks: Some(Color::White), bg: Color::Black }
    }

    fn two_tone(height: f32) -> Color {
        if height < 0.5 { Color::Green } else { Color::Red }
    }

    #[test]
    fn spectrum_draws_levels_in_color_bands_with_peak_caps() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 9, 2));
        let full = buf.area;
        let bars = [
            Bar { level: 1.0, peak: 1.0 },
            Bar { level: 0.25, peak: 0.75 },
            Bar { level: 0.0, peak: 0.0 },
            Bar { level: f32::NAN, peak: f32::INFINITY },
            Bar { level: 0.5, peak: 0.5 },
        ];
        spectrum(&mut buf, full, &bars, spectrum_style(VisStyle::Normal), two_tone);
        assert_eq!(row(&buf, 0), "▄ ━      ");
        assert_eq!(row(&buf, 1), "▄ ▄     ▄");
        // A full cell shows two bands: the lower in the glyph, the upper behind it.
        assert_eq!((buf[(0, 0)].fg, buf[(0, 0)].bg), (Color::Red, Color::Red));
        assert_eq!((buf[(0, 1)].fg, buf[(0, 1)].bg), (Color::Green, Color::Green));
        assert_eq!((buf[(2, 1)].fg, buf[(2, 1)].bg), (Color::Green, Color::Black));
        assert_eq!(buf[(2, 0)].fg, Color::White);
        assert_eq!(buf[(1, 1)].symbol(), " ", "the gap between bars stays empty");
    }

    #[test]
    fn spectrum_colorings_follow_the_tip_or_the_height_of_a_bar() {
        let bars = [Bar { level: 0.5, peak: 0.5 }];
        let bottom = |coloring| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 1, 2));
            let full = buf.area;
            spectrum(&mut buf, full, &bars, spectrum_style(coloring), two_tone);
            buf[(0, 1)].fg
        };
        assert_eq!(bottom(VisStyle::Normal), Color::Green);
        assert_eq!(bottom(VisStyle::Fire), Color::Red);
        assert_eq!(bottom(VisStyle::Line), Color::Red);
    }

    #[test]
    fn peak_caps_take_three_heights_within_a_cell() {
        let cap = |peak: f32| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
            let full = buf.area;
            spectrum(&mut buf, full, &[Bar { level: 0.0, peak }], spectrum_style(VisStyle::Normal), two_tone);
            buf[(0, 0)].symbol().to_string()
        };
        assert_eq!(cap(0.125), "▁");
        assert_eq!(cap(0.5), "━");
        assert_eq!(cap(1.0), "▔");
        assert_eq!(cap(0.0), " ");
    }

    #[test]
    fn spectrum_survives_degenerate_input() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        let full = buf.area;
        let bars = vec![Bar { level: 0.5, peak: 0.9 }; 300];
        let wide = SpectrumStyle { bar_width: 3, ..spectrum_style(VisStyle::Fire) };
        let none = SpectrumStyle { bar_width: 0, peaks: None, ..spectrum_style(VisStyle::Line) };
        spectrum(&mut buf, full, &bars, wide, two_tone);
        spectrum(&mut buf, full, &bars, none, two_tone);
        spectrum(&mut buf, Rect::new(0, 0, 0, 0), &bars, wide, two_tone);
        spectrum(&mut buf, Rect::new(3, 1, 40, 40), &[], wide, two_tone);
    }

    #[test]
    fn scope_draws_a_flat_line_for_silence_and_survives_bad_samples() {
        let colors = [Color::White, Color::Gray];
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        let full = buf.area;
        scope(&mut buf, full, &[0.0; 8], ScopeStyle::Lines, colors, Color::Black);
        assert!(row(&buf, 0).chars().all(|c| ('\u{2801}'..='\u{28ff}').contains(&c)));
        scope(&mut buf, full, &[f32::NAN, 9.0, -9.0, f32::INFINITY], ScopeStyle::Lines, colors, Color::Black);
        scope(&mut buf, full, &[], ScopeStyle::Solid, colors, Color::Black);
        assert_eq!(row(&buf, 0), "\u{2800}".repeat(4));
        scope(&mut buf, Rect::new(0, 0, 0, 0), &[0.0], ScopeStyle::Dots, colors, Color::Black);
        scope(&mut buf, full, &[1.0; 500], ScopeStyle::Dots, colors, Color::Black);
    }

    #[test]
    fn scope_styles_draw_dots_or_fill_to_the_center_line() {
        let colors = [Color::White, Color::Gray];
        let column = |style| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 1, 4));
            let full = buf.area;
            scope(&mut buf, full, &[1.0, 1.0], style, colors, Color::Black);
            (0..4).map(|y| buf[(0, y)].symbol().to_string()).collect::<String>()
        };
        assert_eq!(column(ScopeStyle::Dots), "\u{2809}\u{2800}\u{2800}\u{2800}");
        assert_eq!(column(ScopeStyle::Solid), "\u{28ff}\u{28ff}\u{2800}\u{2800}");
        // The trace is brightest at the center line.
        let mut buf = Buffer::empty(Rect::new(0, 0, 1, 4));
        let full = buf.area;
        scope(&mut buf, full, &[0.0, 0.0], ScopeStyle::Lines, colors, Color::Black);
        assert_eq!(buf[(0, 1)].fg, Color::White);
        assert_eq!(buf[(0, 0)].fg, Color::Gray);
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
