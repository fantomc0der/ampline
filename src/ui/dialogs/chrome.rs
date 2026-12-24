//! The box every dialog is drawn in, and small drawing helpers.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::ui::hit::{HitMap, Target};
use crate::ui::theme::Theme;
use crate::ui::widgets;

/// A box size: a percentage of the screen held between a minimum and a maximum, and
/// never larger than the screen.
#[derive(Clone, Copy)]
pub(super) struct Size {
    percent: (u16, u16),
    min: (u16, u16),
    max: (u16, u16),
}

/// For lists of files, tracks and help rows.
pub(super) const LARGE: Size = Size { percent: (80, 80), min: (40, 12), max: (100, 40) };
/// For short lists.
pub(super) const MEDIUM: Size = Size { percent: (60, 80), min: (40, 12), max: (64, 28) };
/// For a single text field.
pub(super) const SMALL: Size = Size { percent: (60, 25), min: (40, 6), max: (72, 7) };

impl Size {
    fn place(self, screen: Rect) -> Rect {
        let fit = |screen: u16, percent: u16, min: u16, max: u16| {
            let wanted = (u32::from(screen) * u32::from(percent) / 100) as u16;
            wanted.clamp(min, max).min(screen)
        };
        let w = fit(screen.width, self.percent.0, self.min.0, self.max.0);
        let h = fit(screen.height, self.percent.1, self.min.1, self.max.1);
        Rect::new(screen.x + (screen.width - w) / 2, screen.y + (screen.height - h) / 2, w, h)
    }
}

/// Clears and borders a centered box, records it for the mouse, and returns the area
/// left for the content. The hint takes the last inner row when there is room.
pub(super) fn open(
    buf: &mut Buffer,
    screen: Rect,
    theme: &Theme,
    hits: &mut HitMap,
    size: Size,
    title: &str,
    hint: &str,
) -> Rect {
    let mut inner = frame(buf, size.place(screen), theme, hits, title);
    if inner.height >= 4 {
        inner.height -= 1;
        text(buf, line(Rect { height: inner.height + 1, ..inner }, inner.height), hint, theme.dim());
    }
    inner
}

/// Clears a box and draws its title bar and border. Returns the area inside, or the
/// whole box when it is too small for a border.
fn frame(buf: &mut Buffer, area: Rect, theme: &Theme, hits: &mut HitMap, title: &str) -> Rect {
    widgets::fill(buf, area, theme.base());
    hits.push(area, Target::Dialog);
    if area.width < 3 || area.height < 3 {
        return area;
    }
    widgets::window(buf, area, &title.to_uppercase(), true, theme)
}

/// Clears and borders a box just large enough for content of this width and height,
/// and returns the area for the content. The box opens under `anchor`, or over it when
/// there is no room below, and is centered without one. It never leaves the screen.
pub(super) fn popup(
    buf: &mut Buffer,
    screen: Rect,
    theme: &Theme,
    hits: &mut HitMap,
    title: &str,
    (width, height): (u16, u16),
    anchor: Option<(u16, u16)>,
) -> Rect {
    let w = width.saturating_add(2).min(screen.width);
    let h = height.saturating_add(2).min(screen.height);
    let (x, y) = match anchor {
        Some((ax, ay)) => {
            let ay = ay.clamp(screen.y, screen.bottom() - 1);
            let below = ay + 1;
            let y = if below + h <= screen.bottom() {
                below
            } else if ay >= screen.y + h {
                ay - h
            } else {
                screen.bottom() - h
            };
            (ax.clamp(screen.x, screen.right() - w), y)
        }
        None => (screen.x + (screen.width - w) / 2, screen.y + (screen.height - h) / 2),
    };
    frame(buf, Rect::new(x, y, w, h), theme, hits, title)
}

/// Row `n` of an area, or an empty rectangle when the area is not that tall.
pub(super) fn line(area: Rect, n: u16) -> Rect {
    if n < area.height { Rect::new(area.x, area.y + n, area.width, 1) } else { Rect::default() }
}

/// The area without its first `n` rows.
pub(super) fn below(area: Rect, n: u16) -> Rect {
    let n = n.min(area.height);
    Rect::new(area.x, area.y + n, area.width, area.height - n)
}

/// Writes one row of text, cut with an ellipsis.
pub(super) fn text(buf: &mut Buffer, area: Rect, content: &str, style: Style) {
    let cut = widgets::fit_ellipsis(content, area.width as usize);
    widgets::put(buf, area, area.x, area.y, &cut, style);
}

pub(super) fn warn(theme: &Theme) -> Style {
    Style::new().fg(theme.warn).bg(theme.bg)
}

/// The end of `content` that fits in `max` cells, marked with an ellipsis when cut.
pub(super) fn fit_tail(content: &str, max: usize) -> String {
    let clean = widgets::fit(content, usize::MAX);
    if widgets::width(&clean) <= max {
        return clean;
    }
    if max == 0 {
        return String::new();
    }
    let mut used = 1;
    let mut start = clean.len();
    for (i, g) in clean.grapheme_indices(true).rev() {
        used += widgets::width(g);
        if used > max {
            break;
        }
        start = i;
    }
    format!("…{}", &clean[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_stay_on_screen_and_within_their_limits() {
        for size in [LARGE, MEDIUM, SMALL] {
            for (w, h) in [(0, 0), (1, 1), (20, 5), (80, 24), (500, 200), (u16::MAX, u16::MAX)] {
                let screen = Rect::new(0, 0, w, h);
                let area = size.place(screen);
                assert_eq!(area.intersection(screen), area);
                assert!(area.width <= size.max.0 && area.height <= size.max.1);
            }
        }
    }

    #[test]
    fn long_paths_keep_their_end() {
        assert_eq!(fit_tail("abc", 3), "abc");
        assert_eq!(fit_tail("abcdef", 4), "…def");
        assert_eq!(fit_tail("x日本語", 4), "…語");
        assert_eq!(fit_tail("abc", 0), "");
    }
}
