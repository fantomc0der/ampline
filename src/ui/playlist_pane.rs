//! The playlist pane: one row per entry with its play marker, position, title and length,
//! a scrollbar, and a footer with buttons and the selected and total time.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Widget};

use super::action::{Action, DialogKind, MenuKind};
use super::hit::{HitMap, Target};
use super::layout::Pane;
use super::theme::Theme;
use super::widgets;
use crate::playlist::model::{Entry, Playlist};

/// Everything the playlist pane draws.
#[derive(Clone)]
pub struct PlaylistView<'a> {
    pub playlist: &'a Playlist,
    /// Index of the first visible row.
    pub scroll: usize,
    pub focused: bool,
    /// True while a track is playing or paused, so the current entry gets the play marker.
    pub active: bool,
}

impl std::fmt::Debug for PlaylistView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaylistView")
            .field("entries", &self.playlist.len())
            .field("scroll", &self.scroll)
            .field("focused", &self.focused)
            .field("active", &self.active)
            .finish()
    }
}

const HINT: &str = "Playlist is empty. Press L to add files.";

/// How many playlist rows fit in a pane drawn in `area` (border and footer excluded).
pub fn visible_rows(area: Rect) -> usize {
    area.height.saturating_sub(3) as usize
}

/// The largest offset that does not scroll past the end of the list.
fn last_scroll(rows: usize, len: usize) -> usize {
    len.saturating_sub(rows.max(1))
}

/// The scroll offset that keeps `cursor` on screen with the least movement, clamped so
/// the view never scrolls past the end of the list.
pub fn scroll_to_show(scroll: usize, cursor: usize, rows: usize, len: usize) -> usize {
    let rows = rows.max(1);
    let cursor = cursor.min(len.saturating_sub(1));
    let shown = if cursor < scroll {
        cursor
    } else if cursor >= scroll.saturating_add(rows) {
        cursor + 1 - rows
    } else {
        scroll
    };
    shown.min(last_scroll(rows, len))
}

/// The scroll offset after moving the view by `delta` rows, clamped to the list.
pub fn scroll_by(scroll: usize, delta: isize, rows: usize, len: usize) -> usize {
    let last = last_scroll(rows, len);
    scroll.min(last).saturating_add_signed(delta).min(last)
}

/// The footer buttons, left to right, with the action each one performs.
pub fn buttons() -> Vec<(&'static str, Action)> {
    [
        ("Add", DialogKind::AddFiles),
        ("Dir", DialogKind::AddFolder),
        ("URL", DialogKind::AddUrl),
        ("Load", DialogKind::LoadPlaylist),
        ("Save", DialogKind::SavePlaylist),
        ("Menu", DialogKind::Menu(MenuKind::Playlist)),
    ]
    .into_iter()
    .map(|(label, dialog)| (label, Action::OpenDialog(dialog)))
    .collect()
}

/// Draws the pane and records its mouse regions.
pub fn render(buf: &mut Buffer, area: Rect, view: &PlaylistView, theme: &Theme, hits: &mut HitMap) {
    let area = area.intersection(buf.area);
    if area.width < 2 || area.height < 2 {
        return;
    }
    widgets::fill(buf, area, theme.base());
    Block::bordered()
        .title(format!(" playlist · {} ", view.playlist.len()))
        .border_style(theme.border(view.focused))
        .title_style(theme.border(view.focused))
        .style(theme.base())
        .render(area, buf);
    hits.push(area, Target::Pane(Pane::Playlist));

    let inner = Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    render_list(buf, inner, visible_rows(area), view, theme, hits);
    render_footer(buf, Rect::new(inner.x, inner.bottom() - 1, inner.width, 1), view.playlist, theme, hits);
}

fn render_list(buf: &mut Buffer, inner: Rect, rows: usize, view: &PlaylistView, theme: &Theme, hits: &mut HitMap) {
    let playlist = view.playlist;
    let len = playlist.len();
    if rows == 0 {
        return;
    }
    if len == 0 {
        let hint = widgets::fit_ellipsis(HINT, inner.width as usize);
        widgets::put(buf, inner, inner.x, inner.y, &hint, theme.dim());
        return;
    }
    let scroll = view.scroll.min(last_scroll(rows, len));
    let scrollbar = len > rows;
    let row_width = inner.width - u16::from(scrollbar);
    let index_width = len.to_string().len();

    for (offset, (index, entry)) in playlist.entries().iter().enumerate().skip(scroll).take(rows).enumerate() {
        let row = Rect::new(inner.x, inner.y + offset as u16, row_width, 1);
        render_row(buf, row, index, index_width, entry, view, theme);
        hits.push(row, Target::PlaylistRow(index));
    }

    if scrollbar {
        render_scrollbar(buf, Rect::new(inner.right() - 1, inner.y, 1, rows as u16), scroll, len, theme);
    }
}

fn render_row(
    buf: &mut Buffer,
    row: Rect,
    index: usize,
    index_width: usize,
    entry: &Entry,
    view: &PlaylistView,
    theme: &Theme,
) {
    let playlist = view.playlist;
    let current = playlist.current() == Some(index);
    let mut style = if entry.selected { theme.selection() } else { theme.base() };
    if current {
        style = style.fg(theme.current).add_modifier(Modifier::BOLD);
    }
    widgets::fill(buf, row, style);

    let marker = match (current, view.active) {
        (true, true) => "▶",
        (true, false) => "·",
        (false, _) => " ",
    };
    let cursor = if view.focused && playlist.cursor() == index { "›" } else { " " };
    let head = format!("{marker}{cursor}{:>index_width$}. ", index + 1);
    let queued = playlist.queue_position(entry.id).map(|p| format!("[{}]", p + 1));
    let time = entry.duration.map(|d| widgets::format_time(d.as_secs()));
    let mut tail = [queued, time].into_iter().flatten().collect::<Vec<_>>().join(" ");

    let width = row.width as usize;
    let head_width = widgets::width(&head);
    if head_width + tail.len() + 1 > width {
        tail.clear();
    }
    // The tail is ASCII, so its length is its width; one space separates it from the title.
    let tail_space = if tail.is_empty() { 0 } else { tail.len() + 1 };
    let title_width = width.saturating_sub(head_width + tail_space);

    widgets::put(buf, row, row.x, row.y, &head, style);
    let title = widgets::fit_ellipsis(&entry.title, title_width);
    widgets::put(buf, row, row.x.saturating_add(head_width as u16), row.y, &title, style);
    if !tail.is_empty() {
        widgets::put(buf, row, row.right() - tail.len() as u16, row.y, &tail, style);
    }
}

/// Draws the scrollbar of a list longer than its view; `area` is one column, one cell per row.
fn render_scrollbar(buf: &mut Buffer, area: Rect, scroll: usize, len: usize, theme: &Theme) {
    let rows = area.height as usize;
    let thumb = (rows * rows / len).max(1);
    let last = len - rows;
    let top = (scroll * (rows - thumb) + last / 2) / last;
    for i in 0..rows {
        let (symbol, color) = if i >= top && i < top + thumb { ("█", theme.rail) } else { ("│", theme.track) };
        widgets::put(buf, area, area.x, area.y + i as u16, symbol, Style::new().fg(color).bg(theme.bg));
    }
}

fn readout((length, unknown): (Duration, bool)) -> String {
    let mut text = widgets::format_time(length.as_secs());
    if unknown {
        text.push('+');
    }
    text
}

fn render_footer(buf: &mut Buffer, area: Rect, playlist: &Playlist, theme: &Theme, hits: &mut HitMap) {
    let times = format!("{}/{}", readout(playlist.selected_duration()), readout(playlist.total_duration()));
    let times_x = area.right().saturating_sub(times.len() as u16).max(area.x);
    widgets::put(buf, area, times_x, area.y, &times, theme.base());

    let mut x = area.x;
    for (i, (label, _)) in buttons().into_iter().enumerate() {
        let text = format!("[{label}]");
        let width = text.len() as u16;
        // A blank cell is kept between the last button and the readout.
        if x.saturating_add(width) >= times_x {
            break;
        }
        widgets::put(buf, area, x, area.y, &text, theme.base());
        hits.push(Rect::new(x, area.y, width, 1), Target::PlaylistButton(i));
        x += width + 1;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::core::Location;
    use crate::ui::theme;

    fn lines(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect()
    }

    fn entry(title: &str, secs: Option<u64>) -> Entry {
        let location = Location::File("music/track.mp3".into());
        Entry::new(location, title.to_string(), secs.map(Duration::from_secs))
    }

    fn list(entries: Vec<Entry>) -> Playlist {
        let mut playlist = Playlist::with_seed(5);
        playlist.add(entries);
        playlist
    }

    fn numbered(n: usize) -> Playlist {
        list((0..n).map(|i| entry(&format!("Song {i}"), Some(60))).collect())
    }

    fn sample() -> Playlist {
        let mut playlist = list(vec![entry("Alpha", Some(185)), entry("Beta", Some(60)), entry("Gamma", Some(3725))]);
        playlist.select_only(0);
        playlist.set_current(Some(1));
        let gamma = playlist.get(2).unwrap().id;
        playlist.enqueue(gamma);
        playlist
    }

    fn view(playlist: &Playlist) -> PlaylistView<'_> {
        PlaylistView { playlist, scroll: 0, focused: true, active: true }
    }

    fn draw(w: u16, h: u16, view: &PlaylistView) -> (Buffer, HitMap) {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        let full = buf.area;
        let mut hits = HitMap::default();
        render(&mut buf, full, view, &theme::by_name("classic"), &mut hits);
        (buf, hits)
    }

    fn target(hits: &HitMap, x: u16, y: u16) -> Option<Target> {
        hits.at(x, y).map(|h| h.0)
    }

    #[test]
    fn full_pane_shows_rows_markers_queue_and_readout() {
        let playlist = sample();
        let (buf, _) = draw(60, 10, &view(&playlist));
        let blank = format!("│{:58}│", "");
        assert_eq!(
            lines(&buf),
            vec![
                format!("┌ playlist · 3 {}┐", "─".repeat(44)),
                format!("│{:<54}3:05│", " ›1. Alpha"),
                format!("│{:<54}1:00│", "▶ 2. Beta"),
                format!("│{:<47}[1] 1:02:05│", "  3. Gamma"),
                blank.clone(),
                blank.clone(),
                blank.clone(),
                blank,
                format!("│{:<46}3:05/1:06:10│", "[Add] [Dir] [URL] [Load] [Save] [Menu]"),
                format!("└{}┘", "─".repeat(58)),
            ]
        );
    }

    #[test]
    fn marker_and_cursor_follow_activity_and_focus() {
        let playlist = sample();
        let mut v = view(&playlist);
        v.active = false;
        v.focused = false;
        let (buf, _) = draw(60, 10, &v);
        assert!(lines(&buf)[1].starts_with("│  1. Alpha"));
        assert!(lines(&buf)[2].starts_with("│· 2. Beta"));
    }

    #[test]
    fn selection_and_current_styles_are_independent() {
        let mut playlist = sample();
        let theme = theme::by_name("classic");
        let (buf, _) = draw(60, 10, &view(&playlist));
        for x in 1..59 {
            assert_eq!(buf[(x, 1)].bg, theme.selection_bg, "column {x}");
            assert_eq!(buf[(x, 2)].bg, theme.bg);
            assert_eq!(buf[(x, 2)].fg, theme.current);
            assert!(buf[(x, 2)].modifier.contains(Modifier::BOLD));
        }
        assert_eq!(buf[(5, 1)].fg, theme.selection_fg);
        assert_eq!(buf[(5, 3)].fg, theme.text);
        assert_eq!(buf[(5, 3)].bg, theme.bg);

        playlist.select_only(1);
        let (buf, _) = draw(60, 10, &view(&playlist));
        assert_eq!(buf[(5, 2)].bg, theme.selection_bg);
        assert_eq!(buf[(5, 2)].fg, theme.current);
    }

    #[test]
    fn hit_regions_cover_rows_and_footer_buttons() {
        let playlist = numbered(30);
        let mut v = view(&playlist);
        v.scroll = 10;
        let (buf, hits) = draw(60, 10, &v);
        assert_eq!(target(&hits, 1, 1), Some(Target::PlaylistRow(10)));
        assert_eq!(target(&hits, 57, 7), Some(Target::PlaylistRow(16)));
        assert_eq!(target(&hits, 58, 1), Some(Target::Pane(Pane::Playlist)), "scrollbar is not a row");
        assert_eq!(target(&hits, 0, 0), Some(Target::Pane(Pane::Playlist)));
        assert_eq!(target(&hits, 60, 0), None);

        let footer: Vec<char> = lines(&buf)[8].chars().collect();
        for (i, (label, _)) in buttons().iter().enumerate() {
            let area = hits.area_of(Target::PlaylistButton(i)).unwrap();
            let drawn: String = footer[area.x as usize..area.right() as usize].iter().collect();
            assert_eq!(drawn, format!("[{label}]"));
            assert_eq!(area.y, 8);
        }
        assert_eq!(hits.area_of(Target::PlaylistButton(buttons().len())), None);
        assert_eq!(buttons()[0].1, Action::OpenDialog(DialogKind::AddFiles));
    }

    #[test]
    fn empty_rows_are_not_clickable() {
        let playlist = sample();
        let (_, hits) = draw(60, 10, &view(&playlist));
        assert_eq!(target(&hits, 5, 5), Some(Target::Pane(Pane::Playlist)));
    }

    #[test]
    fn narrow_footer_drops_buttons_before_the_readout() {
        let playlist = sample();
        let (buf, hits) = draw(30, 6, &view(&playlist));
        assert_eq!(lines(&buf)[4], "│[Add] [Dir]     3:05/1:06:10│");
        assert!(hits.area_of(Target::PlaylistButton(1)).is_some());
        assert!(hits.area_of(Target::PlaylistButton(2)).is_none());
    }

    #[test]
    fn empty_playlist_shows_a_hint() {
        let playlist = list(Vec::new());
        let (buf, hits) = draw(60, 10, &view(&playlist));
        assert!(lines(&buf)[1].contains(HINT));
        assert_eq!(buf[(1, 1)].fg, theme::by_name("classic").dim);
        assert!(lines(&buf)[8].ends_with("0:00/0:00│"));
        assert_eq!(target(&hits, 3, 1), Some(Target::Pane(Pane::Playlist)));
    }

    #[test]
    fn scroll_to_show_moves_as_little_as_possible() {
        assert_eq!(scroll_to_show(10, 4, 5, 100), 4, "cursor above");
        assert_eq!(scroll_to_show(10, 12, 5, 100), 10, "cursor inside");
        assert_eq!(scroll_to_show(10, 20, 5, 100), 16, "cursor below");
        assert_eq!(scroll_to_show(99, 99, 5, 100), 95);
        assert_eq!(scroll_to_show(7, 0, 5, 0), 0, "empty list");
        assert_eq!(scroll_to_show(3, 2, 10, 4), 0, "short list");
        assert_eq!(scroll_to_show(0, 8, 0, 20), 8, "no rows");
        assert_eq!(scroll_to_show(usize::MAX, usize::MAX, 0, 0), 0);
    }

    #[test]
    fn scroll_by_stops_at_both_ends() {
        assert_eq!(scroll_by(5, 3, 10, 100), 8);
        assert_eq!(scroll_by(5, -30, 10, 100), 0);
        assert_eq!(scroll_by(85, 30, 10, 100), 90);
        assert_eq!(scroll_by(500, -1, 10, 100), 89);
        assert_eq!(scroll_by(0, isize::MAX, 10, 5), 0);
        assert_eq!(scroll_by(0, isize::MIN, 0, 0), 0);
    }

    #[test]
    fn scrollbar_thumb_tracks_the_scroll_offset() {
        let playlist = numbered(100);
        let theme = theme::by_name("classic");
        let thumb = |scroll: usize| {
            let mut v = view(&playlist);
            v.scroll = scroll;
            let (buf, _) = draw(40, 13, &v);
            let rows: Vec<u16> = (1..11).filter(|&y| buf[(38, y)].symbol() == "█").collect();
            for y in 1..11 {
                let expected = if rows.contains(&y) { theme.rail } else { theme.track };
                assert_eq!(buf[(38, y)].fg, expected);
            }
            rows
        };
        assert_eq!(thumb(0), [1]);
        assert_eq!(thumb(45), [6]);
        assert_eq!(thumb(90), [10]);
        assert_eq!(thumb(usize::MAX), [10]);
        let (buf, _) = draw(40, 13, &view(&numbered(10)));
        assert_eq!(buf[(38, 1)].symbol(), "0", "no scrollbar when everything fits");
    }

    #[test]
    fn unknown_lengths_are_blank_and_marked_in_the_readout() {
        let mut playlist = list(vec![entry("Known", Some(200)), entry("Radio", None)]);
        playlist.select_only(0);
        let (buf, _) = draw(60, 10, &view(&playlist));
        assert_eq!(lines(&buf)[2], format!("│{:<58}│", "  2. Radio"));
        assert!(lines(&buf)[8].ends_with("3:20/3:20+│"));
        playlist.select_all();
        let (buf, _) = draw(60, 10, &view(&playlist));
        assert!(lines(&buf)[8].ends_with("3:20+/3:20+│"));
    }

    #[test]
    fn hostile_titles_stay_inside_their_rows() {
        let long = "x".repeat(10_000);
        let titles = [
            "日本語のとても長いタイトルがここに入りますそしてまだ続きますよまだまだ続く長い長いタイトル",
            "a日本語のとても長いタイトルがここに入りますそしてまだ続きますよまだまだ続く長い長いタイトル",
            "😀👩‍👩‍👧‍👦🇯🇵 emoji title that goes on and on and on past the edge of the pane 😀😀😀😀",
            "e\u{301}\u{301} combining \u{200b}\u{200d} zero width \u{1b}[2J\u{1b}[31m escape \u{7}\u{0}\r\n\t newline",
            "\u{301}\u{202e} leading marks",
            long.as_str(),
        ];
        let playlist = list(titles.iter().map(|t| entry(t, Some(61))).collect());
        for w in [12, 13, 40, 41, 60] {
            let (buf, _) = draw(w, 10, &view(&playlist));
            for (y, line) in lines(&buf).iter().enumerate() {
                assert!(!line.chars().any(char::is_control), "control character on row {y}");
            }
            for y in 1..9 {
                assert_eq!(buf[(0, y)].symbol(), "│");
                assert_eq!(buf[(w - 1, y)].symbol(), "│", "border overwritten on row {y} at width {w}");
            }
            for y in 1..7 {
                let tail: String = (w - 6..w - 1).map(|x| buf[(x, y)].symbol()).collect();
                assert_eq!(tail, " 1:01", "time column disturbed on row {y} at width {w}");
            }
        }
    }

    #[test]
    fn fifty_thousand_entries_render_quickly() {
        let playlist = numbered(50_000);
        let mut v = view(&playlist);
        v.scroll = 25_000;
        let start = Instant::now();
        for _ in 0..20 {
            draw(80, 24, &v);
        }
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    }

    #[test]
    fn renders_at_any_size_without_panicking() {
        let playlists = [list(Vec::new()), sample(), numbered(100)];
        let theme = theme::by_name("mono");
        for (w, h) in [(80, 24), (60, 10), (20, 5), (12, 3), (3, 3), (3, 10), (2, 2), (1, 1), (0, 0), (8, 4)] {
            for playlist in &playlists {
                let mut v = view(playlist);
                v.scroll = usize::MAX;
                let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
                let full = buf.area;
                let mut hits = HitMap::default();
                render(&mut buf, full, &v, &theme, &mut hits);
                render(&mut buf, Rect::new(0, 0, w + 20, h + 20), &v, &theme, &mut hits);
                render(&mut buf, Rect::new(50, 50, 10, 10), &v, &theme, &mut hits);
                if w < 2 || h < 2 {
                    assert!(hits.is_empty());
                }
            }
        }
    }

    #[test]
    fn visible_rows_excludes_border_and_footer() {
        assert_eq!(visible_rows(Rect::new(0, 0, 60, 10)), 7);
        assert_eq!(visible_rows(Rect::new(0, 0, 60, 2)), 0);
        assert_eq!(visible_rows(Rect::default()), 0);
    }
}
