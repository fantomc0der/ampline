//! Drives the whole program the way a user would: command line in, key presses in,
//! screen and player state out. Audio goes to the silent real-time output.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ampline::cli::{self, Parsed};
use ampline::player::PlayState;
use ampline::ui::action::{DialogKind, MenuKind};
use ampline::ui::app::{self, App};
use ampline::ui::layout::Pane;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

const RATE: u32 = 8_000;

/// Writes a 16-bit stereo WAV file holding a quiet tone.
fn write_tone(path: &Path, seconds: u32) {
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
    for frame in 0..frames {
        let sample = (((frame % 40) as i16) - 20) * 300;
        bytes.extend_from_slice(&sample.to_le_bytes());
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

struct Session {
    app: App,
    terminal: Terminal<TestBackend>,
}

impl Session {
    fn start(config: &Path, items: &[PathBuf]) -> Session {
        let mut args: Vec<OsString> = vec!["--null-audio".into(), "--config-dir".into(), config.into()];
        args.extend(items.iter().map(OsString::from));
        let Ok(Parsed::Run(args)) = cli::parse(args) else { panic!("the command line did not parse") };
        let app = app::start(&args, None).unwrap();
        Session { app, terminal: Terminal::new(TestBackend::new(80, 30)).unwrap() }
    }

    /// Runs one frame and returns the screen as text.
    fn screen(&mut self) -> String {
        let now = Instant::now();
        self.app.tick(now);
        let app = &mut self.app;
        self.terminal
            .draw(|frame| {
                let area = frame.area();
                app.draw(frame.buffer_mut(), area, now);
            })
            .unwrap();
        let buffer = self.terminal.backend().buffer();
        let width = buffer.area.width as usize;
        buffer
            .content()
            .chunks(width)
            .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.app.handle_event(Event::Key(KeyEvent::new(code, modifiers)), Instant::now());
    }

    fn press(&mut self, c: char) {
        self.key(KeyCode::Char(c), KeyModifiers::NONE);
    }

    /// Keeps the program running until the condition holds.
    fn wait(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let begun = Instant::now();
        loop {
            self.screen();
            if done(&self.app) {
                return;
            }
            assert!(begun.elapsed() < Duration::from_secs(15), "timed out waiting for: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Opens a dialog with a key, checks it drew something, and closes it with Escape.
    fn open_and_close(&mut self, code: KeyCode, modifiers: KeyModifiers, kind: DialogKind) {
        let before = self.screen();
        self.key(code, modifiers);
        assert_eq!(self.app.dialog(), Some(kind), "{code:?} opens {kind:?}");
        let with_dialog = self.screen();
        assert_ne!(before, with_dialog, "{kind:?} is drawn over the panes");
        // Transport keys are text while a dialog is open.
        let state = self.app.player.state();
        self.key(KeyCode::Esc, KeyModifiers::NONE);
        if self.app.dialog().is_some() {
            self.key(KeyCode::Esc, KeyModifiers::NONE);
        }
        assert_eq!(self.app.dialog(), None, "Escape closes {kind:?}");
        assert_eq!(self.app.player.state(), state);
    }
}

#[test]
fn a_whole_session_from_the_command_line_to_quit() {
    let music = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["alpha.wav", "bravo.wav", "charlie.wav"].iter().map(|n| music.path().join(n)).collect();
    for file in &files {
        write_tone(file, 20);
    }

    // Files on the command line load and start playing.
    let mut s = Session::start(config.path(), &[music.path().to_path_buf()]);
    assert_eq!(s.app.player.playlist.len(), 3, "the folder was scanned");
    assert_eq!(s.app.player.state(), PlayState::Playing);
    s.wait("the first track to be heard", |app| app.player.info().is_some() && app.player.position() > Duration::from_millis(300));
    let screen = s.screen();
    assert!(screen.contains("1. alpha (0:20)"), "{screen}");
    assert!(screen.contains("8  kHz") && screen.contains("stereo"), "{screen}");
    assert!(screen.contains("─ 3 tracks ─") && screen.contains("2. bravo") && screen.contains("3. charlie"), "{screen}");
    assert!(screen.contains("│O  ▶"), "the play symbol: {screen}");

    // Pause holds the position; pause again resumes.
    s.press('c');
    assert_eq!(s.app.player.state(), PlayState::Paused);
    assert!(s.screen().contains("▮▮"));
    let held = s.app.player.position();
    std::thread::sleep(Duration::from_millis(150));
    s.screen();
    assert!(s.app.player.position() <= held + Duration::from_millis(60), "paused audio does not advance");
    s.press('c');
    assert_eq!(s.app.player.state(), PlayState::Playing);

    // Next goes to the second track.
    s.press('b');
    assert_eq!(s.app.player.playlist.current(), Some(1));
    s.wait("the second track to be heard", |app| app.player.info().is_some());
    assert!(s.screen().contains("2. bravo (0:20)"));

    // Seeking forward moves the position by five seconds per press.
    s.key(KeyCode::Right, KeyModifiers::NONE);
    s.key(KeyCode::Right, KeyModifiers::NONE);
    let position = s.app.player.position();
    assert!(position >= Duration::from_secs(10) && position < Duration::from_secs(12), "{position:?}");
    s.wait("audio after the seek", |app| app.player.position() > Duration::from_millis(10_200));
    assert_eq!(s.app.player.time_text(), "0:10", "the time display follows");
    s.key(KeyCode::Left, KeyModifiers::NONE);
    assert!(s.app.player.position() < Duration::from_secs(6));

    // Shuffle and repeat toggle and say so.
    s.press('s');
    assert!(s.app.player.playlist.shuffle());
    assert!(s.screen().contains("Shuffle: on"));
    s.press('s');
    assert!(!s.app.player.playlist.shuffle());
    s.press('r');
    assert!(s.app.player.playlist.repeat());
    s.press('r');

    // Volume keys change the level and show it.
    s.press('=');
    assert_eq!(s.app.player.volume(), 80);
    assert!(s.screen().contains("Volume: 80%"));

    // Every dialog opens from its key and closes with Escape.
    let none = KeyModifiers::NONE;
    s.open_and_close(KeyCode::Char('l'), none, DialogKind::OpenFiles);
    s.open_and_close(KeyCode::Char('L'), KeyModifiers::SHIFT, DialogKind::AddFolder);
    s.open_and_close(KeyCode::Char('u'), none, DialogKind::AddUrl);
    s.open_and_close(KeyCode::Char('j'), none, DialogKind::JumpToFile);
    s.open_and_close(KeyCode::Char('j'), KeyModifiers::CONTROL, DialogKind::JumpToTime);
    s.open_and_close(KeyCode::F(10), none, DialogKind::FileInfo);
    s.open_and_close(KeyCode::F(9), none, DialogKind::Menu(MenuKind::Main));
    s.open_and_close(KeyCode::F(1), none, DialogKind::Help);
    s.key(KeyCode::Tab, none);
    assert_eq!(s.app.focus(), Pane::Equalizer);
    s.open_and_close(KeyCode::Char('s'), none, DialogKind::Presets);
    s.key(KeyCode::Tab, none);
    assert_eq!(s.app.focus(), Pane::Playlist);
    s.open_and_close(KeyCode::Char('l'), none, DialogKind::AddFiles);
    s.open_and_close(KeyCode::Char('o'), KeyModifiers::CONTROL, DialogKind::LoadPlaylist);
    s.open_and_close(KeyCode::Char('s'), KeyModifiers::CONTROL, DialogKind::SavePlaylist);
    s.key(KeyCode::Tab, none);
    assert_eq!(s.app.focus(), Pane::Main);
    assert_eq!(s.app.player.state(), PlayState::Playing, "the music kept playing through all of it");

    // Jump to file: type part of a title and press Enter.
    s.press('j');
    for c in "char".chars() {
        s.press(c);
    }
    s.key(KeyCode::Enter, none);
    assert_eq!(s.app.player.playlist.current(), Some(2));
    s.wait("the third track to be heard", |app| app.player.info().is_some());

    // Jump to time, then let the track run out: the list ends and playback stops.
    s.key(KeyCode::Char('j'), KeyModifiers::CONTROL);
    for c in "0:19".chars() {
        s.press(c);
    }
    s.key(KeyCode::Enter, none);
    assert_eq!(s.app.dialog(), None);
    assert!(s.app.player.position() >= Duration::from_secs(19));
    s.wait("the end of the playlist", |app| app.player.state() == PlayState::Stopped);
    assert_eq!(s.app.player.playlist.current(), Some(2), "the last track stays current");
    assert!(s.screen().contains("│O  ■"), "the stop symbol");

    // Previous while stopped only selects; Play starts the selected track.
    s.press('z');
    assert_eq!((s.app.player.playlist.current(), s.app.player.state()), (Some(1), PlayState::Stopped));
    s.press('x');
    s.wait("playback again", |app| app.player.info().is_some());
    s.key(KeyCode::Right, none);

    // Quit saves the session.
    s.key(KeyCode::Char('q'), KeyModifiers::CONTROL);
    assert!(s.app.should_quit());
    s.app.save().unwrap();
    drop(s);
    assert!(config.path().join("ampline.toml").is_file());
    assert!(config.path().join("ampline.m3u8").is_file());

    // The next start brings the playlist, the current track and the volume back, stopped.
    let mut s = Session::start(config.path(), &[]);
    assert_eq!(s.app.player.playlist.len(), 3);
    assert_eq!(s.app.player.playlist.current(), Some(1));
    assert_eq!(s.app.player.state(), PlayState::Stopped);
    assert_eq!(s.app.player.volume(), 80);
    let screen = s.screen();
    assert!(screen.contains("2. bravo (0:20)"), "{screen}");
    s.press('v');
    s.key(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(s.app.should_quit());
}

#[test]
fn canary_fails_on_purpose() {
    assert_eq!(1 + 1, 3, "this pull request exists to be refused");
}
