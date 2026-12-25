//! Placeholder.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use super::chrome;
use super::{DialogContext, Outcome, View};
use crate::ui::hit::HitMap;
use crate::ui::theme::Theme;

pub(super) struct SpotifyPlaylists;

impl SpotifyPlaylists {
    pub fn new() -> SpotifyPlaylists {
        SpotifyPlaylists
    }
}

impl View for SpotifyPlaylists {
    fn key(&mut self, key: KeyEvent, _ctx: &DialogContext) -> Outcome {
        if key.code == KeyCode::Esc { Outcome::Close } else { Outcome::Stay }
    }

    fn scroll(&mut self, _delta: isize, _ctx: &DialogContext) {}

    fn render(&mut self, buf: &mut Buffer, screen: Rect, theme: &Theme, hits: &mut HitMap, _ctx: &DialogContext) {
        chrome::open(buf, screen, theme, hits, chrome::LARGE, "Spotify playlists", "Esc close");
    }
}
