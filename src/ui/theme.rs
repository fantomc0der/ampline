//! Color themes.

use ratatui::style::{Color, Modifier, Style};

/// Colors for every part of the interface.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    /// Background of the panes: the body of the player. `Color::Reset` keeps the
    /// terminal's own background.
    pub bg: Color,
    /// Background of the displays set into the body: time, title, visualizer, playlist.
    pub well: Color,
    pub border: Color,
    /// Title bar rails of the focused pane, its border, the seek thumb and the scrollbar.
    pub rail: Color,
    /// Title bar rails of the other panes.
    pub rail_dim: Color,
    /// Caption in the title bar of the focused pane.
    pub caption: Color,
    pub text: Color,
    pub dim: Color,
    /// Text in the displays: the scrolling title, readouts, lit indicators.
    pub accent: Color,
    /// The large time digits.
    pub digits: Color,
    /// Playlist entries.
    pub list: Color,
    /// A selected playlist entry that is not the current one.
    pub list_selected: Color,
    /// The current entry in the playlist.
    pub current: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    /// Face of a button.
    pub button: Color,
    pub button_text: Color,
    pub button_pressed: Color,
    pub led_on: Color,
    pub led_off: Color,
    /// Slider thumbs.
    pub knob: Color,
    /// The empty groove of the seek bar.
    pub track: Color,
    pub warn: Color,
    /// Color stops from low to high: visualizer bars from bottom to top, and the grooves
    /// of the volume, balance and equalizer sliders by value.
    pub vis: [Color; 4],
    pub vis_peak: Color,
    /// The oscilloscope trace at the center line and away from it.
    pub scope: [Color; 2],
    /// Buttons and selections are drawn in reverse video instead of with their own
    /// background. For themes that leave the background to the terminal.
    pub reverse: bool,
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

    /// A color drawn inside a display.
    pub fn on_well(&self, color: Color) -> Style {
        Style::new().fg(color).bg(self.well)
    }

    pub fn border(&self, focused: bool) -> Style {
        let color = if focused { self.rail } else { self.border };
        Style::new().fg(color).bg(self.bg)
    }

    /// The rails either side of a title bar caption.
    pub fn rails(&self, focused: bool) -> Style {
        let color = if focused { self.rail } else { self.rail_dim };
        Style::new().fg(color).bg(self.bg)
    }

    pub fn caption(&self, focused: bool) -> Style {
        let color = if focused { self.caption } else { self.dim };
        Style::new().fg(color).bg(self.bg).add_modifier(Modifier::BOLD)
    }

    /// Style of a lit or unlit word, such as mono and stereo.
    pub fn toggle(&self, on: bool) -> Style {
        if on {
            Style::new().fg(self.accent).bg(self.bg).add_modifier(Modifier::BOLD)
        } else {
            self.dim()
        }
    }

    /// The face of a button, or of one that was just pressed.
    pub fn tile(&self, pressed: bool) -> Style {
        if self.reverse {
            let color = if pressed { self.button_pressed } else { self.button };
            Style::new().fg(color).bg(self.bg).add_modifier(Modifier::REVERSED)
        } else {
            let face = if pressed { self.button_pressed } else { self.button };
            Style::new().fg(self.button_text).bg(face)
        }
    }

    /// The lamp of a latching button.
    pub fn led(&self, on: bool) -> Style {
        self.on_well(if on { self.led_on } else { self.led_off })
    }

    /// The highlighted row of a list in a dialog.
    pub fn selection(&self) -> Style {
        if self.reverse {
            Style::new().fg(self.text).bg(self.bg).add_modifier(Modifier::REVERSED)
        } else {
            Style::new().fg(self.selection_fg).bg(self.selection_bg)
        }
    }

    /// A playlist row. The current entry is told by its text, a selected one by its
    /// background, and the two combine.
    pub fn row(&self, selected: bool, current: bool) -> Style {
        let fg = match (current, selected) {
            (true, _) => self.current,
            (false, true) => self.list_selected,
            (false, false) => self.list,
        };
        let mut style = Style::new().fg(fg).bg(self.well);
        if current {
            style = style.add_modifier(Modifier::BOLD);
        }
        match (selected, self.reverse) {
            (true, true) => style.add_modifier(Modifier::REVERSED),
            (true, false) => style.bg(self.selection_bg),
            (false, _) => style,
        }
    }

    /// The color for a value between 0 (low) and 1 (high), blended between the stops
    /// of [`Theme::vis`]. Stops that are not RGB colors are not blended.
    pub fn ramp(&self, value: f32) -> Color {
        let v = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let last = self.vis.len() - 1;
        let position = v * last as f32;
        let below = (position as usize).min(last);
        let above = (below + 1).min(last);
        let fraction = position - below as f32;
        match (self.vis[below], self.vis[above]) {
            (Color::Rgb(r0, g0, b0), Color::Rgb(r1, g1, b1)) => {
                let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * fraction).round() as u8;
                Color::Rgb(mix(r0, r1), mix(g0, g1), mix(b0, b1))
            }
            (low, high) => {
                if fraction < 0.5 { low } else { high }
            }
        }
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
            bg: rgb(0x2a2b44),
            well: rgb(0x07080c),
            border: rgb(0x5d6083),
            rail: rgb(0xe2c26c),
            rail_dim: rgb(0x7d7350),
            caption: rgb(0xf5f5f5),
            text: rgb(0xcfd3e6),
            dim: rgb(0x9498b8),
            accent: rgb(0x22e03e),
            digits: rgb(0x2bf24a),
            list: rgb(0x24e040),
            list_selected: rgb(0x24e040),
            current: rgb(0xffffff),
            selection_bg: rgb(0x1c25c0),
            selection_fg: rgb(0xffffff),
            button: rgb(0xb7c4d0),
            button_text: rgb(0x10121c),
            button_pressed: rgb(0x7f8ea3),
            led_on: rgb(0x2be048),
            led_off: rgb(0x1d5a22),
            knob: rgb(0xdde4ec),
            track: rgb(0x3d4060),
            warn: rgb(0xf0705a),
            vis: [rgb(0x1f9a18), rgb(0xb4dc2c), rgb(0xde9418), rgb(0xe6341c)],
            vis_peak: rgb(0xa2a2aa),
            scope: [rgb(0xffffff), rgb(0x99a0ad)],
            reverse: false,
        },
        Theme {
            name: "amber",
            bg: rgb(0x2a1d0c),
            well: rgb(0x0c0803),
            border: rgb(0x7a5a2a),
            rail: rgb(0xffc04d),
            rail_dim: rgb(0x80602a),
            caption: rgb(0xfff0c8),
            text: rgb(0xe8b565),
            dim: rgb(0xa88448),
            accent: rgb(0xffb030),
            digits: rgb(0xffc24a),
            list: rgb(0xf0a83a),
            list_selected: rgb(0xffd890),
            current: rgb(0xfff4d6),
            selection_bg: rgb(0x6a3c08),
            selection_fg: rgb(0xfff4d6),
            button: rgb(0xd9b578),
            button_text: rgb(0x1c1206),
            button_pressed: rgb(0x9a7a44),
            led_on: rgb(0xffd34a),
            led_off: rgb(0x5a3c10),
            knob: rgb(0xfff0c8),
            track: rgb(0x4a3418),
            warn: rgb(0xff6a3a),
            vis: [rgb(0x9a5a14), rgb(0xd89028), rgb(0xffb030), rgb(0xffe08a)],
            vis_peak: rgb(0xfff0c8),
            scope: [rgb(0xfff0c8), rgb(0xb08a48)],
            reverse: false,
        },
        Theme {
            name: "ice",
            bg: rgb(0x14253d),
            well: rgb(0x050b15),
            border: rgb(0x3f5f8c),
            rail: rgb(0x9fe4ff),
            rail_dim: rgb(0x4a7396),
            caption: rgb(0xffffff),
            text: rgb(0xc2d8ee),
            dim: rgb(0x7f9ab8),
            accent: rgb(0x7fd4ff),
            digits: rgb(0x9fe4ff),
            list: rgb(0x8fd0f5),
            list_selected: rgb(0xd8f4ff),
            current: rgb(0xffffff),
            selection_bg: rgb(0x1c4f8a),
            selection_fg: rgb(0xffffff),
            button: rgb(0xb8cfe2),
            button_text: rgb(0x0a1420),
            button_pressed: rgb(0x7895b0),
            led_on: rgb(0x7fe8ff),
            led_off: rgb(0x1f4660),
            knob: rgb(0xffffff),
            track: rgb(0x22344e),
            warn: rgb(0xff8a9a),
            vis: [rgb(0x2a6ad0), rgb(0x3aa0e8), rgb(0x6fd0f8), rgb(0xd8f4ff)],
            vis_peak: rgb(0xffffff),
            scope: [rgb(0xffffff), rgb(0x7fa6c8)],
            reverse: false,
        },
        Theme {
            name: "mono",
            bg: Color::Reset,
            well: Color::Reset,
            border: Color::DarkGray,
            rail: Color::White,
            rail_dim: Color::DarkGray,
            caption: Color::White,
            text: Color::Gray,
            dim: Color::DarkGray,
            accent: Color::White,
            digits: Color::White,
            list: Color::Gray,
            list_selected: Color::Gray,
            current: Color::White,
            selection_bg: Color::Reset,
            selection_fg: Color::Gray,
            button: Color::Gray,
            button_text: Color::Black,
            button_pressed: Color::White,
            led_on: Color::White,
            led_off: Color::DarkGray,
            knob: Color::White,
            track: Color::DarkGray,
            warn: Color::White,
            vis: [Color::DarkGray, Color::Gray, Color::Gray, Color::White],
            vis_peak: Color::White,
            scope: [Color::White, Color::Gray],
            reverse: true,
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
    fn ramp_blends_between_the_stops_and_handles_out_of_range_values() {
        let theme = by_name("classic");
        assert_eq!(theme.ramp(-1.0), theme.vis[0]);
        assert_eq!(theme.ramp(f32::NAN), theme.vis[0]);
        assert_eq!(theme.ramp(1.0), theme.vis[3]);
        assert_eq!(theme.ramp(99.0), theme.vis[3]);
        assert_eq!(theme.ramp(1.0 / 3.0), theme.vis[1]);
        let (Color::Rgb(r, ..), Color::Rgb(low, ..), Color::Rgb(high, ..)) = (theme.ramp(0.5), theme.vis[1], theme.vis[2])
        else {
            panic!("the classic stops are RGB colors");
        };
        assert!(low < r && r < high, "{low} < {r} < {high}");
        // Named colors cannot be blended, so the nearer stop is used.
        let mono = by_name("mono");
        assert_eq!(mono.ramp(0.0), Color::DarkGray);
        assert_eq!(mono.ramp(1.0), Color::White);
    }

    #[test]
    fn playlist_rows_combine_current_and_selected() {
        let theme = by_name("classic");
        assert_eq!(theme.row(false, false).fg, Some(theme.list));
        assert_eq!(theme.row(false, true).fg, Some(theme.current));
        assert_eq!(theme.row(true, false).bg, Some(theme.selection_bg));
        assert_eq!(theme.row(true, false).fg, Some(theme.list_selected));
        assert_eq!(theme.row(true, true).fg, Some(theme.current));
        assert_eq!(theme.row(true, true).bg, Some(theme.selection_bg));
        assert_ne!(theme.row(true, true), theme.row(true, false));
        // Without background colors a selection is reverse video.
        let mono = by_name("mono");
        assert!(mono.row(true, false).add_modifier.contains(Modifier::REVERSED));
        assert!(!mono.row(false, true).add_modifier.contains(Modifier::REVERSED));
        assert!(mono.selection().add_modifier.contains(Modifier::REVERSED));
        assert!(mono.tile(false).add_modifier.contains(Modifier::REVERSED));
    }
}
