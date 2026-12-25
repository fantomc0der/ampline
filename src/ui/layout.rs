//! Screen layout: where the three panes go for a given terminal size.

use ratatui::layout::Rect;

/// The panes of the interface, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pane {
    Main,
    Equalizer,
    Playlist,
}

/// Rows of the main pane at its shortest, borders included.
pub const MAIN_HEIGHT: u16 = 9;
/// Rows of the main pane when there is room for the taller visualizer.
pub const MAIN_TALL: u16 = 10;
/// Rows the equalizer pane needs, borders included.
pub const EQ_HEIGHT: u16 = 10;
/// Fewest rows worth giving the playlist pane, borders included.
pub const PLAYLIST_MIN_HEIGHT: u16 = 5;
/// Narrowest terminal the full main pane is drawn in.
pub const MIN_WIDTH: u16 = 44;
/// Widest the main and equalizer panes grow; the playlist uses the full width.
pub const MAX_PANEL_WIDTH: u16 = 110;

/// Result of laying out the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Layout {
    /// The main pane, or the one-line bar in compact mode.
    pub main: Rect,
    pub equalizer: Option<Rect>,
    pub playlist: Option<Rect>,
    /// The main pane is drawn as a one-line bar, by choice or because the terminal is small.
    pub compact: bool,
}

impl Layout {
    /// Lays out the screen. Panes that do not fit are left out: the equalizer goes first,
    /// then the playlist, and below [`MAIN_HEIGHT`] rows or [`MIN_WIDTH`] columns the main
    /// pane becomes the compact bar. The main pane takes [`MAIN_TALL`] rows when that
    /// costs no other pane its place and leaves the playlist six rows or more.
    pub fn compute(area: Rect, show_equalizer: bool, show_playlist: bool, compact: bool) -> Layout {
        if area.width == 0 || area.height == 0 {
            return Layout { compact: true, ..Layout::default() };
        }
        let compact = compact || area.height < MAIN_HEIGHT || area.width < MIN_WIDTH;
        let stack = |main_height: u16| Layout::stack(area, main_height, show_equalizer, show_playlist, compact);
        if compact {
            return stack(1);
        }
        let short = stack(MAIN_HEIGHT);
        if area.height < MAIN_TALL {
            return short;
        }
        let tall = stack(MAIN_TALL);
        let keeps_panes = tall.visible() == short.visible();
        let roomy = tall.playlist.is_none_or(|playlist| playlist.height > PLAYLIST_MIN_HEIGHT);
        if keeps_panes && roomy { tall } else { short }
    }

    fn stack(area: Rect, main_height: u16, show_equalizer: bool, show_playlist: bool, compact: bool) -> Layout {
        let panel_width = area.width.min(MAX_PANEL_WIDTH);
        let main = Rect::new(area.x, area.y, if compact { area.width } else { panel_width }, main_height);

        let mut top = area.y + main_height;
        let mut rest = area.height - main_height;
        let mut equalizer = None;
        let mut playlist = None;

        let playlist_wanted = show_playlist && area.width >= 12;
        let eq_fits = |rest: u16| !compact && show_equalizer && rest >= EQ_HEIGHT;
        if eq_fits(rest) && (!playlist_wanted || rest - EQ_HEIGHT >= PLAYLIST_MIN_HEIGHT) {
            equalizer = Some(Rect::new(area.x, top, panel_width, EQ_HEIGHT));
            top += EQ_HEIGHT;
            rest -= EQ_HEIGHT;
        }
        let playlist_min = if compact { 3 } else { PLAYLIST_MIN_HEIGHT };
        if playlist_wanted && rest >= playlist_min {
            playlist = Some(Rect::new(area.x, top, area.width, rest));
        }
        Layout { main, equalizer, playlist, compact }
    }

    /// The panes that are on screen, top to bottom.
    pub fn visible(&self) -> Vec<Pane> {
        let mut panes = vec![Pane::Main];
        if self.equalizer.is_some() {
            panes.push(Pane::Equalizer);
        }
        if self.playlist.is_some() {
            panes.push(Pane::Playlist);
        }
        panes
    }

    /// The pane to focus after `current` when cycling forward or backward. A pane that
    /// is not on screen counts as the main pane.
    pub fn cycle_focus(&self, current: Pane, forward: bool) -> Pane {
        let panes = self.visible();
        let index = panes.iter().position(|p| *p == current).unwrap_or(0);
        let next = if forward { index + 1 } else { index + panes.len() - 1 };
        panes[next % panes.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(w: u16, h: u16) -> Rect {
        Rect::new(0, 0, w, h)
    }

    #[test]
    fn roomy_terminal_shows_all_three_panes_stacked() {
        let layout = Layout::compute(area(80, 40), true, true, false);
        assert!(!layout.compact);
        assert_eq!(layout.main, Rect::new(0, 0, 80, MAIN_TALL));
        assert_eq!(layout.equalizer, Some(Rect::new(0, MAIN_TALL, 80, EQ_HEIGHT)));
        assert_eq!(layout.playlist, Some(Rect::new(0, MAIN_TALL + EQ_HEIGHT, 80, 40 - MAIN_TALL - EQ_HEIGHT)));
        assert_eq!(layout.visible(), vec![Pane::Main, Pane::Equalizer, Pane::Playlist]);
    }

    #[test]
    fn the_equalizer_gives_way_to_the_playlist_at_24_rows() {
        let layout = Layout::compute(area(80, 24), true, true, false);
        assert_eq!(layout.equalizer, Some(Rect::new(0, MAIN_HEIGHT, 80, EQ_HEIGHT)));
        assert_eq!(layout.playlist, Some(Rect::new(0, MAIN_HEIGHT + EQ_HEIGHT, 80, PLAYLIST_MIN_HEIGHT)));

        let layout = Layout::compute(area(80, 23), true, true, false);
        assert_eq!(layout.equalizer, None);
        assert_eq!(layout.playlist, Some(Rect::new(0, MAIN_TALL, 80, 23 - MAIN_TALL)));

        let layout = Layout::compute(area(80, 20), true, false, false);
        assert_eq!(layout.equalizer, Some(Rect::new(0, MAIN_TALL, 80, EQ_HEIGHT)));
        assert_eq!(layout.playlist, None);
    }

    #[test]
    fn the_main_pane_is_tall_only_when_that_costs_nothing() {
        let main = |h: u16, eq: bool, pl: bool| Layout::compute(area(80, h), eq, pl, false).main.height;
        // At 24 rows the taller pane would cost the equalizer its place, and at 25 it
        // would squeeze the playlist to its minimum.
        assert_eq!(main(24, true, true), MAIN_HEIGHT);
        assert_eq!(main(25, true, true), MAIN_HEIGHT);
        assert_eq!(main(26, true, true), MAIN_TALL);
        // At 19 rows it would cost the equalizer its place.
        assert_eq!(main(19, true, false), MAIN_HEIGHT);
        assert_eq!(main(20, true, false), MAIN_TALL);
        // At 14 rows it would cost the playlist its place.
        assert_eq!(main(14, false, true), MAIN_HEIGHT);
        assert_eq!(main(15, false, true), MAIN_HEIGHT);
        assert_eq!(main(16, false, true), MAIN_TALL);
        assert_eq!(main(9, false, false), MAIN_HEIGHT);
        assert_eq!(main(10, false, false), MAIN_TALL);
        assert_eq!(main(8, false, false), 1, "too short for the pane: the compact bar");
    }

    #[test]
    fn hidden_panes_stay_hidden() {
        let layout = Layout::compute(area(80, 40), false, false, false);
        assert_eq!(layout.visible(), vec![Pane::Main]);
        let layout = Layout::compute(area(80, 40), false, true, false);
        assert_eq!(layout.playlist, Some(Rect::new(0, MAIN_TALL, 80, 40 - MAIN_TALL)));
    }

    #[test]
    fn wide_terminals_cap_the_upper_panes_but_not_the_playlist() {
        let layout = Layout::compute(area(300, 100), true, true, false);
        assert_eq!(layout.main.width, MAX_PANEL_WIDTH);
        assert_eq!(layout.equalizer.unwrap().width, MAX_PANEL_WIDTH);
        assert_eq!(layout.playlist.unwrap().width, 300);
    }

    #[test]
    fn compact_mode_is_one_line_with_an_optional_playlist() {
        let layout = Layout::compute(area(80, 24), true, true, true);
        assert!(layout.compact);
        assert_eq!(layout.main, Rect::new(0, 0, 80, 1));
        assert_eq!(layout.equalizer, None);
        assert_eq!(layout.playlist, Some(Rect::new(0, 1, 80, 23)));
    }

    #[test]
    fn small_terminals_fall_back_to_compact() {
        let layout = Layout::compute(area(40, 10), true, true, false);
        assert!(layout.compact);
        assert_eq!(layout.main, Rect::new(0, 0, 40, 1));
        assert_eq!(layout.playlist, Some(Rect::new(0, 1, 40, 9)));

        let layout = Layout::compute(area(10, 3), true, true, false);
        assert!(layout.compact);
        assert_eq!(layout.main, Rect::new(0, 0, 10, 1));
        assert_eq!(layout.playlist, None);

        let layout = Layout::compute(area(1, 1), true, true, false);
        assert_eq!(layout.main, Rect::new(0, 0, 1, 1));
        assert_eq!(layout.visible(), vec![Pane::Main]);
    }

    #[test]
    fn empty_area_gives_empty_layout() {
        let layout = Layout::compute(area(0, 0), true, true, false);
        assert_eq!(layout.main, Rect::default());
        assert_eq!(layout.visible(), vec![Pane::Main]);
        let layout = Layout::compute(area(80, 0), true, true, false);
        assert_eq!(layout.main, Rect::default());
    }

    #[test]
    fn every_pane_stays_inside_the_terminal_at_any_size() {
        for w in 0..130 {
            for h in 0..50 {
                for flags in 0..8 {
                    let a = Rect::new(3, 2, w, h);
                    let layout = Layout::compute(a, flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
                    let mut next_top = a.y;
                    for rect in [Some(layout.main), layout.equalizer, layout.playlist].into_iter().flatten() {
                        if rect.area() == 0 {
                            continue;
                        }
                        assert_eq!(a.intersection(rect), rect, "{w}x{h} flags {flags}");
                        assert!(rect.y >= next_top, "{w}x{h} flags {flags}: panes overlap");
                        next_top = rect.bottom();
                    }
                }
            }
        }
    }

    #[test]
    fn focus_cycles_through_visible_panes_only() {
        let all = Layout::compute(area(80, 40), true, true, false);
        assert_eq!(all.cycle_focus(Pane::Main, true), Pane::Equalizer);
        assert_eq!(all.cycle_focus(Pane::Playlist, true), Pane::Main);
        assert_eq!(all.cycle_focus(Pane::Main, false), Pane::Playlist);

        let no_eq = Layout::compute(area(80, 40), false, true, false);
        assert_eq!(no_eq.cycle_focus(Pane::Main, true), Pane::Playlist);
        assert_eq!(no_eq.cycle_focus(Pane::Equalizer, true), Pane::Playlist);

        let only_main = Layout::compute(area(80, 40), false, false, false);
        assert_eq!(only_main.cycle_focus(Pane::Main, true), Pane::Main);
        assert_eq!(only_main.cycle_focus(Pane::Playlist, false), Pane::Main);
    }
}
