//! Paints a screen buffer the way a terminal does. Text comes from a font file. Box
//! drawing and block characters are drawn to the exact edges of their cells, as
//! Windows Terminal, kitty, WezTerm and others draw them, so a picture from here shows
//! which parts touch and which do not. The characters alone cannot show that.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use fontdue::{Font, FontSettings, Metrics};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

type Rgb = [u8; 3];

/// The colors a terminal gives text that names none: the Windows Terminal defaults.
const DEFAULT_FG: Rgb = [0xcc, 0xcc, 0xcc];
const DEFAULT_BG: Rgb = [0x0c, 0x0c, 0x0c];

/// The sixteen named colors, in the order of their numbers.
const NAMED: [Rgb; 16] = [
    [0x0c, 0x0c, 0x0c],
    [0xc5, 0x0f, 0x1f],
    [0x13, 0xa1, 0x0e],
    [0xc1, 0x9c, 0x00],
    [0x00, 0x37, 0xda],
    [0x88, 0x17, 0x98],
    [0x3a, 0x96, 0xdd],
    [0xcc, 0xcc, 0xcc],
    [0x76, 0x76, 0x76],
    [0xe7, 0x48, 0x56],
    [0x16, 0xc6, 0x0c],
    [0xf9, 0xf1, 0xa5],
    [0x3b, 0x78, 0xff],
    [0xb4, 0x00, 0x9e],
    [0x61, 0xd6, 0xd6],
    [0xf2, 0xf2, 0xf2],
];

fn rgb(color: Color, default: Rgb) -> Rgb {
    let indexed = |n: u8| match n {
        0..16 => NAMED[n as usize],
        16..232 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            let n = n - 16;
            [level(n / 36), level(n / 6 % 6), level(n % 6)]
        }
        _ => [8 + 10 * (n - 232); 3],
    };
    match color {
        Color::Reset => default,
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Indexed(n) => indexed(n),
        Color::Black => NAMED[0],
        Color::Red => NAMED[1],
        Color::Green => NAMED[2],
        Color::Yellow => NAMED[3],
        Color::Blue => NAMED[4],
        Color::Magenta => NAMED[5],
        Color::Cyan => NAMED[6],
        Color::Gray => NAMED[7],
        Color::DarkGray => NAMED[8],
        Color::LightRed => NAMED[9],
        Color::LightGreen => NAMED[10],
        Color::LightYellow => NAMED[11],
        Color::LightBlue => NAMED[12],
        Color::LightMagenta => NAMED[13],
        Color::LightCyan => NAMED[14],
        Color::White => NAMED[15],
    }
}

fn mix(under: Rgb, over: Rgb, alpha: u32) -> Rgb {
    std::array::from_fn(|i| ((u32::from(under[i]) * (255 - alpha) + u32::from(over[i]) * alpha + 127) / 255) as u8)
}

/// A picture in 8-bit RGB.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    rgb: Vec<u8>,
}

impl Picture {
    fn new(width: usize, height: usize) -> Picture {
        Picture { width, height, rgb: vec![0; width * height * 3] }
    }

    fn blend(&mut self, x: i32, y: i32, color: Rgb, alpha: u32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height || alpha == 0 {
            return;
        }
        let at = (y as usize * self.width + x as usize) * 3;
        let under = [self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]];
        self.rgb[at..at + 3].copy_from_slice(&mix(under, color, alpha.min(255)));
    }

    /// Fills the pixels from `(x0, y0)` up to but not including `(x1, y1)`.
    fn fill(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), color: Rgb, alpha: u32) {
        for y in y0.max(0)..y1.min(self.height as i32) {
            for x in x0.max(0)..x1.min(self.width as i32) {
                self.blend(x, y, color, alpha);
            }
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut encoder = png::Encoder::new(BufWriter::new(File::create(path)?), self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(&self.rgb).map_err(std::io::Error::other)?;
        writer.finish().map_err(std::io::Error::other)
    }
}

/// Font files to look for, most wanted first. The first one found sets the size of a
/// cell; the others lend the characters it lacks, as a terminal's font fallback does.
fn font_candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if let Some(windows) = std::env::var_os("WINDIR") {
        let fonts = PathBuf::from(windows).join("Fonts");
        found.extend(["CascadiaMono.ttf", "consola.ttf", "seguisym.ttf", "msgothic.ttc"].map(|name| fonts.join(name)));
    }
    found.extend(
        [
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/Apple Symbols.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
        ]
        .map(PathBuf::from),
    );
    found
}

struct Glyph {
    metrics: Metrics,
    coverage: Vec<u8>,
    /// Shift to the right that centers a glyph narrower or wider than its cells.
    dx: i32,
}

/// Turns screen buffers into pictures.
pub struct Painter {
    fonts: Vec<Font>,
    px: f32,
    /// Width and height of a cell in pixels.
    pub cell: (usize, usize),
    baseline: i32,
    /// Thickness of a light box-drawing line. A heavy line is twice as thick.
    line: i32,
    glyphs: HashMap<(char, usize), Option<Glyph>>,
    /// Draws the edges of the cells over the picture.
    pub grid: bool,
}

impl Painter {
    /// Loads the fonts. `font` goes before the ones looked for on the system, and `px`
    /// is the font size in pixels.
    pub fn new(font: Option<&Path>, px: f32) -> Result<Painter, String> {
        let mut fonts = Vec::new();
        let mut names = Vec::new();
        for path in font.map(Path::to_path_buf).into_iter().chain(font_candidates()) {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            match Font::from_bytes(bytes, FontSettings::default()) {
                Ok(font) => {
                    fonts.push(font);
                    names.push(path.display().to_string());
                }
                Err(problem) => eprintln!("skipping {}: {problem}", path.display()),
            }
        }
        let Some(main) = fonts.first() else {
            return Err("no font file found; name one with --font".into());
        };
        let lines = main.horizontal_line_metrics(px).ok_or("the font has no line metrics")?;
        let height = (lines.ascent - lines.descent + lines.line_gap).round().max(2.0);
        let width = main.metrics('M', px).advance_width.round().max(1.0);
        let baseline = ((height - (lines.ascent - lines.descent)) / 2.0 + lines.ascent).round() as i32;
        eprintln!("font {} at {px}px: cells of {width}x{height}", names[0]);
        Ok(Painter {
            fonts,
            px,
            cell: (width as usize, height as usize),
            baseline,
            line: ((height / 14.0).round() as i32).max(1),
            glyphs: HashMap::new(),
            grid: false,
        })
    }

    /// Paints the whole buffer.
    pub fn paint(&mut self, buf: &Buffer) -> Picture {
        let (cw, ch) = (self.cell.0 as i32, self.cell.1 as i32);
        let area = buf.area;
        let mut picture = Picture::new(area.width as usize * self.cell.0, area.height as usize * self.cell.1);
        // Every background first, so that a glyph reaching past its cell stays whole.
        let mut marks = Vec::new();
        for row in 0..area.height {
            let mut column = 0;
            while column < area.width {
                let cell = &buf[(area.x + column, area.y + row)];
                let (mut fg, mut bg) = (rgb(cell.fg, DEFAULT_FG), rgb(cell.bg, DEFAULT_BG));
                if cell.modifier.contains(Modifier::REVERSED) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.modifier.contains(Modifier::DIM) {
                    fg = mix(bg, fg, 128);
                }
                let columns = cell.symbol().width().clamp(1, usize::from(area.width - column));
                let (x, y) = (i32::from(column) * cw, i32::from(row) * ch);
                picture.fill((x, y), (x + columns as i32 * cw, y + ch), bg, 255);
                marks.push((x, y, columns, cell.symbol().to_string(), fg, cell.modifier));
                column += columns as u16;
            }
        }
        for (x, y, columns, symbol, fg, modifier) in marks {
            let mut chars = symbol.chars();
            let single = match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            };
            if !single.is_some_and(|c| self.drawn(&mut picture, c, (x, y), fg)) {
                for c in symbol.chars().filter(|c| !matches!(c, ' ' | '\u{200d}' | '\u{fe0f}')) {
                    self.glyph(&mut picture, c, (x, y), columns, fg, modifier.contains(Modifier::BOLD));
                }
            }
            if modifier.contains(Modifier::UNDERLINED) {
                let top = y + self.baseline + self.line;
                picture.fill((x, top), (x + columns as i32 * cw, top + self.line), fg, 255);
            }
        }
        if self.grid {
            for column in 1..i32::from(area.width) {
                picture.fill((column * cw, 0), (column * cw + 1, picture.height as i32), [255, 255, 255], 40);
            }
            for row in 1..i32::from(area.height) {
                picture.fill((0, row * ch), (picture.width as i32, row * ch + 1), [255, 255, 255], 40);
            }
        }
        picture
    }

    /// Draws a character from a font. One that no font has becomes a hollow box.
    fn glyph(&mut self, picture: &mut Picture, c: char, (x, y): (i32, i32), columns: usize, fg: Rgb, bold: bool) {
        let room = (columns * self.cell.0) as f32;
        let (fonts, px) = (&self.fonts, self.px);
        let glyph = self.glyphs.entry((c, columns)).or_insert_with(|| {
            let font = fonts.iter().find(|font| font.lookup_glyph_index(c) != 0)?;
            // A glyph too wide for its cells, as fallback fonts often have, is shrunk to fit.
            let advance = font.metrics(c, px).advance_width;
            let size = if advance > room + 0.5 { px * room / advance } else { px };
            let (metrics, coverage) = font.rasterize(c, size);
            let dx = if metrics.advance_width > 0.0 { ((room - metrics.advance_width) / 2.0).round() as i32 } else { 0 };
            Some(Glyph { metrics, coverage, dx })
        });
        let Some(glyph) = glyph else {
            let (w, h) = (room as i32, self.cell.1 as i32);
            let t = self.line;
            for (from, to) in [((2, 4), (w - 2, 4 + t)), ((2, h - 4 - t), (w - 2, h - 4)), ((2, 4), (2 + t, h - 4)), ((w - 2 - t, 4), (w - 2, h - 4))] {
                picture.fill((x + from.0, y + from.1), (x + to.0, y + to.1), fg, 255);
            }
            return;
        };
        let left = x + glyph.dx + glyph.metrics.xmin;
        let top = y + self.baseline - glyph.metrics.height as i32 - glyph.metrics.ymin;
        for (i, &alpha) in glyph.coverage.iter().enumerate() {
            let (gx, gy) = ((i % glyph.metrics.width) as i32, (i / glyph.metrics.width) as i32);
            picture.blend(left + gx, top + gy, fg, u32::from(alpha));
            if bold {
                // A second strike one pixel over stands in for the bold face.
                picture.blend(left + gx + 1, top + gy, fg, u32::from(alpha));
            }
        }
    }

    /// Draws a box-drawing or block character to the edges of its cell. Returns false
    /// for any other character.
    fn drawn(&self, picture: &mut Picture, c: char, (x, y): (i32, i32), fg: Rgb) -> bool {
        let (w, h) = (self.cell.0 as i32, self.cell.1 as i32);
        let mut rect = |from: (i32, i32), to: (i32, i32), alpha: u32| {
            picture.fill((x + from.0, y + from.1), (x + to.0, y + to.1), fg, alpha);
        };
        let eighths = |size: i32, n: i32| (size * n * 2 + 8) / 16;
        match c {
            ' ' => {}
            '\u{2500}'..='\u{257f}' => {
                let Some(arms) = arms(c) else { return false };
                for (from, to) in box_lines(arms, (w, h), self.line) {
                    rect(from, to, 255);
                }
            }
            '▀' => rect((0, 0), (w, h / 2), 255),
            '▁'..='█' => rect((0, h - eighths(h, c as i32 - 0x2580)), (w, h), 255),
            '▉'..='▏' => rect((0, 0), (eighths(w, 0x2590 - c as i32), h), 255),
            '▐' => rect((w / 2, 0), (w, h), 255),
            '░' => rect((0, 0), (w, h), 64),
            '▒' => rect((0, 0), (w, h), 128),
            '▓' => rect((0, 0), (w, h), 191),
            '▔' => rect((0, 0), (w, eighths(h, 1)), 255),
            '▕' => rect((w - eighths(w, 1), 0), (w, h), 255),
            '▖'..='▟' => {
                // Upper left, upper right, lower left and lower right, as bits.
                let quadrants = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][c as usize - 0x2596];
                for (bit, from, to) in [
                    (1, (0, 0), (w / 2, h / 2)),
                    (2, (w / 2, 0), (w, h / 2)),
                    (4, (0, h / 2), (w / 2, h)),
                    (8, (w / 2, h / 2), (w, h)),
                ] {
                    if quadrants & bit != 0 {
                        rect(from, to, 255);
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

/// The arms of the box-drawing characters from U+2500, four digits each for up, right,
/// down and left: 0 none, 1 light, 2 heavy, 3 double. Dashed lines count as solid and
/// rounded corners as square. Diagonals are left to the font.
const BOX: &str = "\
0101 0202 1010 2020 0101 0202 1010 2020 0101 0202 1010 2020 0110 0210 0120 0220 \
0011 0012 0021 0022 1100 1200 2100 2200 1001 1002 2001 2002 1110 1210 2110 1120 \
2120 2210 1220 2220 1011 1012 2011 1021 2021 2012 1022 2022 0111 0112 0211 0212 \
0121 0122 0221 0222 1101 1102 1201 1202 2101 2102 2201 2202 1111 1112 1211 1212 \
2111 1121 2121 2112 2211 1122 1221 2212 1222 2122 2221 2222 0101 0202 1010 2020 \
0303 3030 0310 0130 0330 0013 0031 0033 1300 3100 3300 1003 3001 3003 1310 3130 \
3330 1013 3031 3033 0313 0131 0333 1303 3101 3303 1313 3131 3333 0110 0011 1001 \
1100 ---- ---- ---- 0001 1000 0100 0010 0002 2000 0200 0020 0201 1020 0102 2010";

fn arms(c: char) -> Option<[u8; 4]> {
    let code = BOX.split(' ').nth(c as usize - 0x2500)?;
    let mut arms = [0; 4];
    for (arm, digit) in arms.iter_mut().zip(code.chars()) {
        *arm = digit.to_digit(4)? as u8;
    }
    Some(arms)
}

/// The filled rectangles of a box-drawing character in a cell of `(w, h)` pixels, with
/// light lines `t` pixels thick. Each arm runs from its edge of the cell to the center,
/// and on through the lines it meets there, so that corners come out square. An arm
/// that meets nothing ends at the center.
fn box_lines(arms: [u8; 4], (w, h): (i32, i32), t: i32) -> Vec<((i32, i32), (i32, i32))> {
    let (cx, cy) = (w / 2, h / 2);
    let low = t / 2;
    // Where the lines of an arm lie across it, as offsets from the center.
    let lines = |weight: u8| -> Vec<(i32, i32)> {
        match weight {
            1 => vec![(-low, t - low)],
            2 => vec![(-t, t)],
            3 => vec![(-low - t, -low), (t - low, 2 * t - low)],
            _ => vec![],
        }
    };
    // How far the lines of the arms crossing this one reach to either side of the center.
    let reach = |a: u8, b: u8| {
        let all: Vec<(i32, i32)> = lines(a).into_iter().chain(lines(b)).collect();
        (all.iter().map(|l| l.0).min().unwrap_or(0), all.iter().map(|l| l.1).max().unwrap_or(0))
    };
    let [up, right, down, left] = arms;
    let (across_from, across_to) = reach(left, right);
    let (along_from, along_to) = reach(up, down);
    let mut out = Vec::new();
    for (from, to) in lines(up) {
        out.push(((cx + from, 0), (cx + to, cy + across_to)));
    }
    for (from, to) in lines(down) {
        out.push(((cx + from, cy + across_from), (cx + to, h)));
    }
    for (from, to) in lines(left) {
        out.push(((0, cy + from), (cx + along_to, cy + to)));
    }
    for (from, to) in lines(right) {
        out.push(((cx + along_from, cy + from), (w, cy + to)));
    }
    out
}
