//! Mouse hit-testing: the screen regions recorded while drawing, and what each one is.

use ratatui::layout::Rect;

use super::layout::Pane;

/// Something on screen the mouse can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// Anywhere in a pane that is not a control; clicking focuses the pane.
    Pane(Pane),
    /// The title bar of a pane. A double click on the main one switches compact mode.
    TitleBar(Pane),
    /// The mark that switches compact mode.
    Shade,
    /// The mark that hides a pane.
    Close(Pane),
    /// A mark on the equalizer's scale; clicking sets every band to this many dB.
    EqScale(i8),
    /// The letter that opens the main menu.
    MainMenu,
    /// The letter that opens the file info.
    FileInfo,
    /// The letter that opens the visualizer options.
    VisMenu,
    Seek,
    Volume,
    Balance,
    Previous,
    Play,
    Pause,
    Stop,
    Next,
    Open,
    Shuffle,
    Repeat,
    ToggleEqualizer,
    TogglePlaylist,
    /// The time display; clicking switches between elapsed and remaining.
    Time,
    /// The visualizer; clicking cycles its mode.
    Visualizer,
    EqEnabled,
    EqAuto,
    EqPresets,
    EqPreamp,
    EqBand(usize),
    /// A playlist row, by playlist index.
    PlaylistRow(usize),
    /// The playlist's scrollbar: the whole column, thumb and track.
    PlaylistScrollbar,
    /// A button in the playlist footer, by position.
    PlaylistButton(usize),
    /// A row of the open dialog's list, by list index.
    DialogRow(usize),
    /// Inside the open dialog but not on a row.
    Dialog,
}

impl Target {
    /// Sliders keep following the pointer after it leaves them while the button is held.
    pub fn is_slider(self) -> bool {
        matches!(self, Target::Seek | Target::Volume | Target::Balance | Target::EqPreamp | Target::EqBand(_))
    }
}

/// Regions recorded during one draw. Later regions lie on top of earlier ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HitMap {
    regions: Vec<(Rect, Target)>,
}

impl HitMap {
    pub fn clear(&mut self) {
        self.regions.clear();
    }

    /// Records a region. Empty regions are ignored.
    pub fn push(&mut self, area: Rect, target: Target) {
        if area.width > 0 && area.height > 0 {
            self.regions.push((area, target));
        }
    }

    /// The topmost region containing the cell.
    pub fn at(&self, x: u16, y: u16) -> Option<(Target, Rect)> {
        self.regions
            .iter()
            .rev()
            .find(|(r, _)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
            .map(|(r, t)| (*t, *r))
    }

    /// The region recorded for a target, if it is on screen. Used to keep a slider
    /// under control while the pointer is dragged outside it.
    pub fn area_of(&self, target: Target) -> Option<Rect> {
        self.regions.iter().rev().find(|(_, t)| *t == target).map(|(r, _)| *r)
    }

    pub fn len(&self) -> usize {
        self.regions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_regions_win_and_edges_are_exclusive() {
        let mut map = HitMap::default();
        map.push(Rect::new(0, 0, 10, 5), Target::Pane(Pane::Main));
        map.push(Rect::new(2, 1, 4, 1), Target::Seek);
        assert_eq!(map.at(0, 0), Some((Target::Pane(Pane::Main), Rect::new(0, 0, 10, 5))));
        assert_eq!(map.at(2, 1).map(|h| h.0), Some(Target::Seek));
        assert_eq!(map.at(5, 1).map(|h| h.0), Some(Target::Seek));
        assert_eq!(map.at(6, 1).map(|h| h.0), Some(Target::Pane(Pane::Main)));
        assert_eq!(map.at(10, 0), None);
        assert_eq!(map.at(0, 5), None);
        assert_eq!(map.at(u16::MAX, u16::MAX), None);
    }

    #[test]
    fn empty_regions_are_not_recorded() {
        let mut map = HitMap::default();
        map.push(Rect::new(3, 3, 0, 4), Target::Play);
        map.push(Rect::new(3, 3, 4, 0), Target::Play);
        assert!(map.is_empty());
        assert_eq!(map.at(3, 3), None);
        assert_eq!(map.area_of(Target::Play), None);
    }

    #[test]
    fn area_of_finds_the_latest_region_and_clear_forgets_all() {
        let mut map = HitMap::default();
        map.push(Rect::new(0, 0, 5, 1), Target::EqBand(3));
        map.push(Rect::new(9, 9, 5, 1), Target::EqBand(3));
        assert_eq!(map.area_of(Target::EqBand(3)), Some(Rect::new(9, 9, 5, 1)));
        assert_eq!(map.area_of(Target::EqBand(4)), None);
        assert_eq!(map.len(), 2);
        map.clear();
        assert!(map.is_empty());
    }

    #[test]
    fn only_sliders_capture_drags() {
        assert!(Target::Seek.is_slider());
        assert!(Target::EqBand(0).is_slider());
        assert!(Target::EqPreamp.is_slider());
        assert!(!Target::Play.is_slider());
        assert!(!Target::PlaylistRow(0).is_slider());
    }
}
