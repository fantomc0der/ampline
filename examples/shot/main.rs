//! Screenshot tool: draws scripted scenes of the program and saves each as a PNG that
//! shows it the way a terminal would, down to the pixel.
//!
//!     cargo run --example shot                  every scene, into target/shots
//!     cargo run --example shot -- seek presets  the scenes with one of these in their name
//!     cargo run --example shot -- --list        the names of the scenes
//!
//! `--help` lists the options. docs/DEVELOPMENT.md says how the pictures are used, and
//! capture.ps1 beside this file takes the same pictures from a real terminal window.

mod raster;
mod scenes;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ampline::cli::{self, Parsed};
use ampline::ui::app::{self, App};
use ampline::ui::theme;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use scenes::{Kind, Scene, Step};

const HELP: &str = "\
Draws scenes of the program and saves each as a PNG.

Usage: cargo run --example shot -- [OPTIONS] [FILTER]...

A scene is drawn when its name contains one of the filters, or when there are none.

Options:
      --out <DIR>    Where the pictures go [default: target/shots]
      --px <N>       Font size in pixels [default: 24]
      --font <FILE>  Font file to use in place of the system's monospace font
      --grid         Draw the edges of the cells over each picture
      --text         Print each scene as text too
      --list         List the scenes and exit
      --live <NAME>  Show one scene in this terminal instead of saving pictures
      --hold <MS>    How long --live keeps the scene on screen [default: 4000]
  -h, --help         Print this help";

struct Options {
    out: PathBuf,
    px: f32,
    font: Option<PathBuf>,
    grid: bool,
    text: bool,
    list: bool,
    live: Option<String>,
    hold: Duration,
    filters: Vec<String>,
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        out: PathBuf::from("target/shots"),
        px: 24.0,
        font: None,
        grid: false,
        text: false,
        list: false,
        live: None,
        hold: Duration::from_millis(4000),
        filters: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            "--out" => options.out = PathBuf::from(value("--out")?),
            "--px" => options.px = value("--px")?.parse().map_err(|_| "--px needs a number")?,
            "--font" => options.font = Some(PathBuf::from(value("--font")?)),
            "--grid" => options.grid = true,
            "--text" => options.text = true,
            "--list" => options.list = true,
            "--live" => options.live = Some(value("--live")?),
            "--hold" => {
                let ms = value("--hold")?.parse().map_err(|_| "--hold needs a number of milliseconds")?;
                options.hold = Duration::from_millis(ms);
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            filter => options.filters.push(filter.to_string()),
        }
    }
    if !(6.0..=200.0).contains(&options.px) {
        return Err("--px must be between 6 and 200".into());
    }
    Ok(options)
}

const RATE: u32 = 44_100;

/// Writes a WAV file of a chord with a little noise, so the visualizer has something
/// to show across its whole width.
fn write_music(path: &Path, seconds: u32, seed: u32) {
    let frames = RATE * seconds;
    let mut bytes = Vec::with_capacity(44 + frames as usize * 4);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + frames * 4).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(frames * 4).to_le_bytes());
    let mut noise = seed.wrapping_mul(2654435761).max(1);
    let partials: [(f32, f32); 9] = [
        (55.0, 0.30),
        (110.0, 0.22),
        (220.0, 0.16),
        (440.0, 0.12),
        (880.0, 0.09),
        (1760.0, 0.06),
        (3520.0, 0.04),
        (7040.0, 0.025),
        (12000.0, 0.012),
    ];
    for frame in 0..frames {
        let t = frame as f32 / RATE as f32;
        let mut s = 0.0f32;
        for (i, (hz, amp)) in partials.iter().enumerate() {
            let wobble = 0.6 + 0.4 * (t * (0.7 + i as f32 * 0.53) + seed as f32).sin();
            s += amp * wobble * (std::f32::consts::TAU * hz * (1.0 + seed as f32 * 0.01) * t).sin();
        }
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        s += (noise as f32 / u32::MAX as f32 - 0.5) * 0.05;
        let sample = (s.clamp(-1.0, 1.0) * 26000.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// The tracks every app scene plays, written once into the work folder.
fn music(work: &Path) -> Vec<PathBuf> {
    let dir = work.join("music");
    std::fs::create_dir_all(&dir).unwrap();
    let names = [
        "Nightdrive - Chrome Horizon",
        "Nightdrive - Low Orbit",
        "Paper Lanterns - Slow Tide",
        "Paper Lanterns - The Long Way Home (Extended Dusk Version)",
        "Vector Bloom - Glass Garden",
        "Vector Bloom - Signal From Nowhere",
        "Ostinato Club - Nine Lives",
        "Ostinato Club - Velvet Static",
        "Hollow Pines - Kindling",
        "Hollow Pines - Northern Line",
        "Mara Voss - Afterimage",
        "Mara Voss - Cold Open",
    ];
    let mut items = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let path = dir.join(format!("{name}.wav"));
        if !path.exists() {
            write_music(&path, 20 + (i as u32 * 7) % 40, i as u32 + 1);
        }
        items.push(path);
    }
    items
}

fn frame(app: &mut App, size: (u16, u16)) -> Buffer {
    let now = Instant::now();
    let mut buf = Buffer::empty(Rect::new(0, 0, size.0, size.1));
    app.tick(now);
    let area = buf.area;
    app.draw(&mut buf, area, now);
    buf
}

fn perform(app: &mut App, step: Step) {
    let event = match step {
        Step::Key(code, modifiers) => Event::Key(KeyEvent::new(code, modifiers)),
        Step::RightClick(x, y) => Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }),
    };
    app.handle_event(event, Instant::now());
}

/// Draws a scene at `size` and returns the screen.
fn draw(scene: &Scene, size: (u16, u16), work: &Path) -> Buffer {
    match &scene.kind {
        Kind::Sheet(draw) => {
            let mut buf = Buffer::empty(Rect::new(0, 0, size.0, size.1));
            draw(&mut buf, &theme::by_name(scene.theme));
            buf
        }
        Kind::App { items, steps, late, settle_ms } => {
            let config = work.join(format!("config-{}", scene.name));
            let _ = std::fs::remove_dir_all(&config);
            std::fs::create_dir_all(&config).unwrap();
            let mut args: Vec<OsString> =
                vec!["--null-audio".into(), "--config-dir".into(), config.clone().into(), "--theme".into(), scene.theme.into()];
            if *items {
                args.extend(music(work).into_iter().map(OsString::from));
            }
            let Ok(Parsed::Run(args)) = cli::parse(args) else { panic!("bad arguments") };
            let mut app = app::start(&args, None).unwrap();
            frame(&mut app, size);
            std::thread::sleep(Duration::from_millis(150));
            frame(&mut app, size);
            for step in steps {
                perform(&mut app, *step);
                frame(&mut app, size);
            }
            let until = Instant::now() + Duration::from_millis(*settle_ms);
            while Instant::now() < until {
                frame(&mut app, size);
                std::thread::sleep(Duration::from_millis(33));
            }
            for step in late {
                perform(&mut app, *step);
            }
            let buf = frame(&mut app, size);
            drop(app);
            let _ = std::fs::remove_dir_all(&config);
            buf
        }
    }
}

/// Shows a scene in the terminal this runs in, at the terminal's own size for a scene
/// of the whole program.
fn live(scene: &Scene, work: &Path, hold: Duration) -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| {
        let size = terminal.size()?;
        let size = match scene.kind {
            Kind::App { .. } => (size.width, size.height),
            Kind::Sheet(_) => scene.size,
        };
        let screen = draw(scene, size, work);
        terminal.draw(|frame| {
            let shared = frame.area().intersection(screen.area);
            let target = frame.buffer_mut();
            for y in shared.top()..shared.bottom() {
                for x in shared.left()..shared.right() {
                    target[(x, y)] = screen[(x, y)].clone();
                }
            }
        })?;
        std::thread::sleep(hold);
        Ok(())
    })();
    ratatui::restore();
    result
}

fn main() {
    let options = options().unwrap_or_else(|problem| {
        eprintln!("{problem}\n\n{HELP}");
        std::process::exit(2);
    });
    let scenes = scenes::all();
    if options.list {
        for scene in &scenes {
            println!("{:<24} {}x{} {}", scene.name, scene.size.0, scene.size.1, scene.theme);
        }
        return;
    }
    let work = options.out.join(".work");
    std::fs::create_dir_all(&work).unwrap();

    if let Some(name) = &options.live {
        let Some(scene) = scenes.iter().find(|scene| scene.name == *name) else {
            eprintln!("no scene is called {name}; --list names them");
            std::process::exit(2);
        };
        if let Err(problem) = live(scene, &work, options.hold) {
            eprintln!("cannot draw in this terminal: {problem}");
            std::process::exit(1);
        }
        return;
    }

    let mut painter = raster::Painter::new(options.font.as_deref(), options.px).unwrap_or_else(|problem| {
        eprintln!("{problem}");
        std::process::exit(1);
    });
    painter.grid = options.grid;
    let wanted = |scene: &&Scene| options.filters.is_empty() || options.filters.iter().any(|f| scene.name.contains(f.as_str()));
    let mut count = 0;
    for scene in scenes.iter().filter(wanted) {
        let screen = draw(scene, scene.size, &work);
        if options.text {
            println!("{} ({}x{}, {})", scene.name, scene.size.0, scene.size.1, scene.theme);
            for y in 0..screen.area.height {
                let line: String = (0..screen.area.width).map(|x| screen[(x, y)].symbol()).collect();
                println!("{line}");
            }
        }
        let path = options.out.join(format!("{}.png", scene.name));
        painter.paint(&screen).save(&path).unwrap_or_else(|problem| {
            eprintln!("cannot write {}: {problem}", path.display());
            std::process::exit(1);
        });
        println!("{}", path.display());
        count += 1;
    }
    if count == 0 {
        eprintln!("no scene matches; --list names them");
        std::process::exit(2);
    }
}
