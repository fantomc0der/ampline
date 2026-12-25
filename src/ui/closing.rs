//! Being asked to end from outside: the terminal's window is closed, the user logs
//! off, or the system sends a signal. The event loop looks at [`asked`] and leaves as
//! it does for the Quit key, so the settings are saved and a Spotify device that
//! plays our track is paused.
//!
//! Windows ends the program as soon as the handler returns from a closed window, and
//! after five seconds whatever the handler does. So the handler waits, and the
//! program ends when the thread that draws the screen has finished.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

static ASKED: LazyLock<Arc<AtomicBool>> = LazyLock::new(|| Arc::new(AtomicBool::new(false)));

/// Whether the program was asked to end.
pub fn asked() -> bool {
    ASKED.load(Ordering::Relaxed)
}

/// Starts to listen. Called once, by the program and never by a test.
#[cfg(windows)]
pub fn watch() {
    use std::time::Duration;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }

    /// The events up to this one are Ctrl+C and Ctrl+Break, after which the program
    /// runs on. The others are a closed window, a log off and a shutdown.
    const CTRL_BREAK: u32 = 1;
    const GRACE: Duration = Duration::from_secs(5);

    unsafe extern "system" fn handler(event: u32) -> i32 {
        ASKED.store(true, Ordering::Relaxed);
        if event > CTRL_BREAK {
            std::thread::sleep(GRACE);
        }
        1
    }

    LazyLock::force(&ASKED);
    // SAFETY: the handler is a function of this program, valid for as long as it
    // runs, and it only stores to an atomic and sleeps.
    unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
}

/// Starts to listen. Called once, by the program and never by a test.
#[cfg(unix)]
pub fn watch() {
    for signal in [signal_hook::consts::SIGHUP, signal_hook::consts::SIGTERM] {
        let _ = signal_hook::flag::register(signal, Arc::clone(&ASKED));
    }
}

#[cfg(not(any(windows, unix)))]
pub fn watch() {}
