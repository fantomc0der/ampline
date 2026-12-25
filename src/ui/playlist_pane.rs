//! The playlist pane: one row per entry with its position, title and length, a
//! scrollbar, and a footer with the menu buttons and the selected and total time.
//!
//! The list is a display, and a display touches whatever is filled in the row under it.
//! A pane with rows to spare therefore leaves one blank between the list and the footer.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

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
}

impl std::fmt::Debug for PlaylistView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaylistView")
            .field("entries", &self.playlist.len())
            .field("scroll", &self.scroll)
            .field("focused", &self.focused)
            .finish()
    }
}

const HINT: &str = "Playlist is empty. Press L to add files.";

/// Rows of the pane, borders included, from which the list and the footer are kept a
/// row apart. A shorter pane gives that row to the list.
const ROOMY_HEIGHT: u16 = 8;

/// Whether a blank row separates the list from the footer in a pane drawn in `area`.
fn roomy(area: Rect) -> bool {
    area.height >= ROOMY_HEIGHT
}

/// How many playlist rows fit in a pane drawn in `area`: all but the border, the footer
/// and the blank row above it.
pub fn visible_rows(area: Rect) -> usize {
    area.height.saturating_sub(3 + u16::from(roomy(area))) as usize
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

/// The footer buttons with the menu each one opens. The last one sits on the right.
pub fn buttons() -> Vec<(&'static str, Action)> {
    [
        ("ADD", MenuKind::Add),
        ("REM", MenuKind::Remove),
        ("SEL", MenuKind::Select),
        ("MISC", MenuKind::Misc),
        ("LIST", MenuKind::List),
    ]
    .into_iter()
    .map(|(label, menu)| (label, Action::OpenDialog(DialogKind::Menu(menu))))
    .collect()
}

/// Draws the pane and records its mouse regions.
pub fn render(buf: &mut Buffer, area: Rect, view: &PlaylistView, theme: &Theme, hits: &mut HitMap) {
    let area = area.intersection(buf.area);
    if area.width < 2 || area.height < 2 {
        return;
    }
    widgets::window(buf, area, "PLAYLIST EDITOR", view.focused, theme);
    hits.push(area, Target::Pane(Pane::Playlist));
    hits.push(Rect { height: 1, ..area }, Target::TitleBar(Pane::Playlist));
    if let Some(mark) = widgets::title_mark(buf, area, "×", view.focused, theme) {
        hits.push(mark, Target::Close(Pane::Playlist));
    }
    let len = view.playlist.len();
    // A playlist from Spotify says so: its tracks play on a Spotify device.
    let spotify = view.playlist.entries().first().is_some_and(|entry| entry.location.is_spotify());
    let kind = if spotify { "Spotify " } else { "" };
    let count = format!(" {len} {kind}{} ", if len == 1 { "track" } else { "tracks" });
    if area.width as usize >= count.len() + 6 {
        widgets::put(buf, area, area.x + 2, area.bottom() - 1, &count, theme.border(view.focused));
    }

    let inner = Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let rows = visible_rows(area);
    widgets::fill(buf, Rect { height: rows as u16, ..inner }, theme.on_well(theme.list));
    render_list(buf, inner, rows, view, theme, hits);
    let footer = Rect::new(inner.x, inner.bottom() - 1, inner.width, 1);
    render_footer(buf, footer, view.playlist, roomy(area), theme, hits);
}

fn render_list(buf: &mut Buffer, inner: Rect, rows: usize, view: &PlaylistView, theme: &Theme, hits: &mut HitMap) {
    let playlist = view.playlist;
    let len = playlist.len();
    if rows == 0 {
        return;
    }
    if len == 0 {
        let hint = widgets::fit_ellipsis(HINT, inner.width.saturating_sub(1) as usize);
        widgets::put(buf, inner, inner.x + 1, inner.y, &hint, theme.on_well(theme.dim));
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
    // The current entry is told by its color and weight alone, as the selection is by
    // its background.
    let style = theme.row(entry.selected, playlist.current() == Some(index));
    widgets::fill(buf, row, style);

    let cursor = if view.focused && playlist.cursor() == index { "›" } else { " " };
    let head = format!("{cursor}{:>index_width$}. ", index + 1);
    let queued = playlist.queue_position(entry.id).map(|p| format!("[{}]", p + 1));
    let time = entry.duration.map(|d| widgets::format_time(d.as_secs()));
    let mut tail = [queued, time].into_iter().flatten().collect::<Vec<_>>().join(" ");

    // The row ends in a blank cell, as it starts with the cell of the cursor mark, so
    // that a length does not touch the scrollbar or the edge of the list.
    let width = row.width.saturating_sub(1) as usize;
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
        widgets::put(buf, row, row.right() - 1 - tail.len() as u16, row.y, &tail, style);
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
        widgets::put(buf, area, area.x, area.y + i as u16, symbol, theme.on_well(color));
    }
}

fn readout((length, unknown): (Duration, bool)) -> String {
    let mut text = widgets::format_time(length.as_secs());
    if unknown {
        text.push('+');
    }
    text
}

/// Draws the footer: the menu buttons on the left, then the selected and total time,
/// and the list button on the right. The time is set into a small display when
/// `display` says that a blank row keeps it off the list. A narrow footer keeps the
/// time and drops buttons, the left ones first from their right end.
fn render_footer(buf: &mut Buffer, area: Rect, playlist: &Playlist, display: bool, theme: &Theme, hits: &mut HitMap) {
    let mut buttons = buttons();
    let last = buttons.len() - 1;
    let (list_label, _) = buttons.remove(last);
    let list_width = widgets::tile_width(list_label);

    let times = format!(" {}/{} ", readout(playlist.selected_duration()), readout(playlist.total_duration()));
    let times_width = times.len() as u16;
    let list_fits = area.width >= times_width + 1 + list_width;
    let times_end = if list_fits { area.right() - list_width - 1 } else { area.right() };
    let times_x = times_end.saturating_sub(times_width).max(area.x);
    let lit = if display { theme.on_well(theme.accent) } else { theme.accent() };
    widgets::put(buf, area, times_x, area.y, &times, lit);
    if list_fits {
        let x = area.right() - list_width;
        widgets::tile(buf, area, x, area.y, list_label, theme.tile(false));
        hits.push(Rect::new(x, area.y, list_width, 1), Target::PlaylistButton(last));
    }

    let mut x = area.x;
    for (i, (label, _)) in buttons.into_iter().enumerate() {
        let width = widgets::tile_width(label);
        // A blank cell is kept between the last button and the readout.
        if x.saturating_add(width) >= times_x {
            break;
        }
        widgets::tile(buf, area, x, area.y, label, theme.tile(false));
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
        PlaylistView { playlist, scroll: 0, focused: true }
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

    /// The column where `needle` starts in a row of the screen.
    fn find(row: &str, needle: &str) -> u16 {
        let at = row.find(needle).unwrap_or_else(|| panic!("{needle:?} is not in {row:?}"));
        row[..at].chars().count() as u16
    }

    #[test]
    fn full_pane_shows_rows_queue_count_and_readout() {
        let playlist = sample();
        let (buf, _) = draw(60, 10, &view(&playlist));
        let blank = format!("│{:58}│", "");
        assert_eq!(
            lines(&buf),
            vec![
                format!("╒{} PLAYLIST EDITOR {} × ═╕", "═".repeat(20), "═".repeat(17)),
                format!("│{:<53}3:05 │", "›1. Alpha"),
                format!("│{:<53}1:00 │", " 2. Beta"),
                format!("│{:<46}[1] 1:02:05 │", " 3. Gamma"),
                blank.clone(),
                blank.clone(),
                blank.clone(),
                blank,
                format!("│{:<37} 3:05/1:06:10   LIST │", " ADD   REM   SEL   MISC "),
                format!("└─ 3 tracks {}┘", "─".repeat(47)),
            ]
        );
        let (buf, _) = draw(60, 10, &view(&numbered(1)));
        assert!(lines(&buf)[9].starts_with("└─ 1 track ─"));
    }

    #[test]
    fn a_blank_row_keeps_the_list_off_the_footer_where_there_is_room() {
        let theme = theme::by_name("classic");
        let playlist = numbered(30);
        // Eight rows and up: the list, a row of the body, then the footer with the
        // times in a display of their own.
        for h in [8, 10, 24] {
            let (buf, hits) = draw(60, h, &view(&playlist));
            let footer = h - 2;
            let times = find(&lines(&buf)[footer as usize], "0:00/");
            assert_eq!(buf[(1, footer - 2)].bg, theme.well, "height {h}: the last row of the list");
            assert!((1..59).all(|x| buf[(x, footer - 1)].bg == theme.bg && buf[(x, footer - 1)].symbol() == " "));
            assert_eq!(buf[(times, footer)].bg, theme.well);
            assert_eq!(target(&hits, 5, footer - 1), Some(Target::Pane(Pane::Playlist)));
            assert_eq!(visible_rows(buf.area), usize::from(h - 4));
        }
        // A shorter pane gives the row to the list, and the times lose their display
        // so that it does not run into the list.
        for h in [5, 7] {
            let (buf, _) = draw(60, h, &view(&playlist));
            let footer = h - 2;
            let times = find(&lines(&buf)[footer as usize], "0:00/");
            assert_eq!(buf[(1, footer - 1)].bg, theme.well, "height {h}: the last row of the list");
            assert_eq!((buf[(times, footer)].bg, buf[(times, footer)].fg), (theme.bg, theme.accent));
            assert_eq!(visible_rows(buf.area), usize::from(h - 3));
        }
    }

    #[test]
    fn a_length_keeps_a_cell_from_the_scrollbar_and_from_the_edge() {
        for (len, bar) in [(3, " "), (30, "█")] {
            let (buf, _) = draw(40, 10, &view(&numbered(len)));
            let row: String = lines(&buf)[1].chars().collect();
            let end = if len > 6 { "1:00 █│" } else { "1:00 │" };
            assert!(row.ends_with(end), "{row}");
            assert_eq!(buf[(38, 1)].symbol(), bar);
        }
    }

    #[test]
    fn the_cursor_mark_shows_only_with_focus() {
        let playlist = sample();
        let mut v = view(&playlist);
        v.focused = false;
        let (buf, _) = draw(60, 10, &v);
        assert!(lines(&buf)[1].starts_with("│ 1. Alpha"));
        assert!(lines(&buf)[2].starts_with("│ 2. Beta"));
    }

    #[test]
    fn selection_and_current_styles_are_independent() {
        let mut playlist = sample();
        let theme = theme::by_name("classic");
        let (buf, _) = draw(60, 10, &view(&playlist));
        for x in 1..59 {
            assert_eq!(buf[(x, 1)].bg, theme.selection_bg, "column {x}");
            assert_eq!(buf[(x, 2)].bg, theme.well);
            assert_eq!(buf[(x, 2)].fg, theme.current);
            assert!(buf[(x, 2)].modifier.contains(ratatui::style::Modifier::BOLD));
            assert_eq!(buf[(x, 5)].bg, theme.well, "the list is a display down to the footer");
        }
        assert_eq!(buf[(5, 1)].fg, theme.list_selected);
        assert_eq!(buf[(5, 3)].fg, theme.list);
        assert_eq!(buf[(5, 3)].bg, theme.well);
        assert_eq!(buf[(30, 8)].bg, theme.bg, "the footer is on the body");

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
        assert_eq!(target(&hits, 57, 6), Some(Target::PlaylistRow(15)));
        assert_eq!(target(&hits, 57, 7), Some(Target::Pane(Pane::Playlist)), "the row above the footer is blank");
        assert_eq!(target(&hits, 58, 1), Some(Target::Pane(Pane::Playlist)), "scrollbar is not a row");
        assert_eq!(target(&hits, 0, 1), Some(Target::Pane(Pane::Playlist)));
        assert_eq!(target(&hits, 10, 0), Some(Target::TitleBar(Pane::Playlist)));
        assert_eq!(target(&hits, 56, 0), Some(Target::Close(Pane::Playlist)));
        assert_eq!(target(&hits, 60, 0), None);

        let footer: Vec<char> = lines(&buf)[8].chars().collect();
        for (i, (label, _)) in buttons().iter().enumerate() {
            let area = hits.area_of(Target::PlaylistButton(i)).unwrap();
            let drawn: String = footer[area.x as usize..area.right() as usize].iter().collect();
            assert_eq!(drawn, format!(" {label} "));
            assert_eq!(area.y, 8);
        }
        assert_eq!(hits.area_of(Target::PlaylistButton(buttons().len())), None);
        assert_eq!(hits.area_of(Target::PlaylistButton(4)).unwrap().right(), 59, "the list button is on the right");
        assert_eq!(buttons()[0].1, Action::OpenDialog(DialogKind::Menu(MenuKind::Add)));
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
        assert_eq!(lines(&buf)[4], "│ ADD    3:05/1:06:10   LIST │");
        assert!(hits.area_of(Target::PlaylistButton(0)).is_some());
        assert!(hits.area_of(Target::PlaylistButton(1)).is_none());
        assert!(hits.area_of(Target::PlaylistButton(4)).is_some());
        let (buf, hits) = draw(20, 6, &view(&playlist));
        assert_eq!(lines(&buf)[4], "│     3:05/1:06:10 │");
        assert!(hits.area_of(Target::PlaylistButton(4)).is_none());
    }

    #[test]
    fn empty_playlist_shows_a_hint() {
        let playlist = list(Vec::new());
        let (buf, hits) = draw(60, 10, &view(&playlist));
        assert!(lines(&buf)[1].contains(HINT));
        assert_eq!(buf[(2, 1)].fg, theme::by_name("classic").dim);
        assert!(lines(&buf)[8].ends_with("0:00/0:00   LIST │"));
        assert!(lines(&buf)[9].starts_with("└─ 0 tracks ─"));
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
            let rows: Vec<u16> = (1..10).filter(|&y| buf[(38, y)].symbol() == "█").collect();
            for y in 1..10 {
                let expected = if rows.contains(&y) { theme.rail } else { theme.track };
                assert_eq!(buf[(38, y)].fg, expected);
            }
            rows
        };
        assert_eq!(thumb(0), [1]);
        assert_eq!(thumb(45), [5]);
        assert_eq!(thumb(90), [9]);
        assert_eq!(thumb(usize::MAX), [9]);
        let (buf, _) = draw(40, 13, &view(&numbered(9)));
        assert_eq!(buf[(37, 1)].symbol(), "0", "no scrollbar when everything fits");
    }

    #[test]
    fn unknown_lengths_are_blank_and_marked_in_the_readout() {
        let mut playlist = list(vec![entry("Known", Some(200)), entry("Radio", None)]);
        playlist.select_only(0);
        let (buf, _) = draw(60, 10, &view(&playlist));
        assert_eq!(lines(&buf)[2], format!("│{:<58}│", " 2. Radio"));
        assert!(lines(&buf)[8].ends_with("3:20/3:20+   LIST │"));
        playlist.select_all();
        let (buf, _) = draw(60, 10, &view(&playlist));
        assert!(lines(&buf)[8].ends_with("3:20+/3:20+   LIST │"));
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
                let tail: String = (w - 7..w - 1).map(|x| buf[(x, y)].symbol()).collect();
                assert_eq!(tail, " 1:01 ", "time column disturbed on row {y} at width {w}");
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
        assert_eq!(visible_rows(Rect::new(0, 0, 60, 10)), 6);
        assert_eq!(visible_rows(Rect::new(0, 0, 60, 8)), 4);
        assert_eq!(visible_rows(Rect::new(0, 0, 60, 7)), 4);
        assert_eq!(visible_rows(Rect::new(0, 0, 60, 2)), 0);
        assert_eq!(visible_rows(Rect::default()), 0);
    }
}
