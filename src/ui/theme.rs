//! Color themes.

use ratatui::style::{Color, Modifier, Style};

/// Colors for every part of the interface.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    /// Background of panes. `Color::Reset` keeps the terminal's own background.
    pub bg: Color,
    pub border: Color,
    pub border_focus: Color,
    pub text: Color,
    pub dim: Color,
    /// Headings, the scrolling title, lit indicators.
    pub accent: Color,
    /// The large time digits.
    pub digits: Color,
    pub track: Color,
    pub fill: Color,
    pub knob: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    /// The playing entry in the playlist.
    pub current: Color,
    pub warn: Color,
    /// Visualizer colors from the bottom of a bar to the top.
    pub vis: [Color; 4],
    pub vis_peak: Color,
}

impl Theme {
    pub fn base(&self) -> Style {
        Style::new().fg(self.text).bg(self.bg)
    }

    pub fn dim(&self) -> Style {
        Style::new().fg(self.dim).bg(self.bg)
    }

    pub fn accent(&self) -> Style {
        Style::new().fg(self.accent).bg(self.bg)
    }

    pub fn border(&self, focused: bool) -> Style {
        let color = if focused { self.border_focus } else { self.border };
        Style::new().fg(color).bg(self.bg)
    }

    /// Style of a latching indicator such as shuffle or repeat.
    pub fn toggle(&self, on: bool) -> Style {
        if on {
            Style::new().fg(self.accent).bg(self.bg).add_modifier(Modifier::BOLD)
        } else {
            self.dim()
        }
    }

    pub fn selection(&self) -> Style {
        Style::new().fg(self.selection_fg).bg(self.selection_bg)
    }

    /// Visualizer color for a height between 0 (bottom) and 1 (top).
    pub fn vis_color(&self, height: f32) -> Color {
        let h = if height.is_finite() { height.clamp(0.0, 1.0) } else { 0.0 };
        let index = ((h * self.vis.len() as f32) as usize).min(self.vis.len() - 1);
        self.vis[index]
    }
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The built-in themes. The first one is the default.
pub fn builtin() -> Vec<Theme> {
    vec![
        Theme {
            name: "classic",
            bg: rgb(0x14161c),
            border: rgb(0x4a5068),
            border_focus: rgb(0xd8b45a),
            text: rgb(0xc8ccd8),
            dim: rgb(0x626880),
            accent: rgb(0x6ee07a),
            digits: rgb(0x6ee07a),
            track: rgb(0x3a4054),
            fill: rgb(0xd8b45a),
            knob: rgb(0xf2f2f2),
            selection_bg: rgb(0x2b3a6b),
            selection_fg: rgb(0xf2f2f2),
            current: rgb(0xf2f2f2),
            warn: rgb(0xe0705a),
            vis: [rgb(0x3fbf5a), rgb(0xa8d64a), rgb(0xe8c040), rgb(0xe06a48)],
            vis_peak: rgb(0xd0d4e0),
        },
        Theme {
            name: "amber",
            bg: rgb(0x120d06),
            border: rgb(0x6b4a1e),
            border_focus: rgb(0xffc04d),
            text: rgb(0xe0a040),
            dim: rgb(0x7a5a2a),
            accent: rgb(0xffc04d),
            digits: rgb(0xffb030),
            track: rgb(0x4a3418),
            fill: rgb(0xffb030),
            knob: rgb(0xfff0c8),
            selection_bg: rgb(0x5a3c10),
            selection_fg: rgb(0xfff0c8),
            current: rgb(0xfff0c8),
            warn: rgb(0xff6a3a),
            vis: [rgb(0x9a6a1c), rgb(0xd89028), rgb(0xffb030), rgb(0xffe08a)],
            vis_peak: rgb(0xfff0c8),
        },
        Theme {
            name: "ice",
            bg: rgb(0x0b1220),
            border: rgb(0x36507a),
            border_focus: rgb(0x7fd4ff),
            text: rgb(0xb8d0ea),
            dim: rgb(0x567090),
            accent: rgb(0x7fd4ff),
            digits: rgb(0x9fe4ff),
            track: rgb(0x22344e),
            fill: rgb(0x4aa8e8),
            knob: rgb(0xffffff),
            selection_bg: rgb(0x1f4a7a),
            selection_fg: rgb(0xffffff),
            current: rgb(0xffffff),
            warn: rgb(0xff8a9a),
            vis: [rgb(0x2a6ad0), rgb(0x3aa0e8), rgb(0x6fd0f8), rgb(0xd8f4ff)],
            vis_peak: rgb(0xffffff),
        },
        Theme {
            name: "mono",
            bg: Color::Reset,
            border: Color::DarkGray,
            border_focus: Color::White,
            text: Color::Gray,
            dim: Color::DarkGray,
            accent: Color::White,
            digits: Color::White,
            track: Color::DarkGray,
            fill: Color::Gray,
            knob: Color::White,
            selection_bg: Color::Gray,
            selection_fg: Color::Black,
            current: Color::White,
            warn: Color::White,
            vis: [Color::DarkGray, Color::Gray, Color::Gray, Color::White],
            vis_peak: Color::White,
        },
    ]
}

/// The theme with this name (case-insensitive), or the default theme.
pub fn by_name(name: &str) -> Theme {
    let mut themes = builtin();
    let index = themes.iter().position(|t| t.name.eq_ignore_ascii_case(name.trim())).unwrap_or(0);
    themes.swap_remove(index)
}

/// The name of the theme after this one, wrapping around.
pub fn next_name(name: &str) -> &'static str {
    let themes = builtin();
    let index = themes.iter().position(|t| t.name.eq_ignore_ascii_case(name.trim())).map_or(0, |i| i + 1);
    themes[index % themes.len()].name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_name_gives_the_default_theme() {
        assert_eq!(by_name("no such theme").name, "classic");
        assert_eq!(by_name("").name, "classic");
        assert_eq!(by_name(" ICE ").name, "ice");
    }

    #[test]
    fn next_name_cycles_through_every_theme_once() {
        let count = builtin().len();
        let mut name = "classic";
        let mut seen = vec![name];
        for _ in 1..count {
            name = next_name(name);
            assert!(!seen.contains(&name));
            seen.push(name);
        }
        assert_eq!(next_name(name), "classic");
        assert_eq!(next_name("bogus"), "classic");
    }

    #[test]
    fn vis_color_handles_out_of_range_heights() {
        let theme = by_name("classic");
        assert_eq!(theme.vis_color(-1.0), theme.vis[0]);
        assert_eq!(theme.vis_color(f32::NAN), theme.vis[0]);
        assert_eq!(theme.vis_color(1.0), theme.vis[3]);
        assert_eq!(theme.vis_color(99.0), theme.vis[3]);
    }
}
