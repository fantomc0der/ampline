# Progress

This is the committed record of the build, so the work can be picked up from a fresh checkout. The task list with its acceptance checks lives in `.cruise/plan.md` (local, not committed).

## How to resume

1. Check out the branch `feature/tui-player`.
2. Run `cargo test` to confirm the tree is green.
3. Pick up from "What remains" below. In a Claude Code session with the cruise plugin, `/cruise:cruise resume` continues an unfinished run.

## Tasks

| Task | What | State |
|---|---|---|
| T1 | Crate scaffold, shared core types (`src/core.rs`), command line (`src/cli.rs`) | done |
| T2 | DSP chain and equalizer presets (`src/audio/dsp.rs`, `src/eq_presets.rs`) | done |
| T3 | Decoder and resampler (`src/audio/decode.rs`, `src/audio/resample.rs`) | done |
| T4 | Renderer, output backends, engine thread (`src/audio/render.rs`, `output.rs`, `engine.rs`) | done |
| T5 | Playlist model (`src/playlist/model.rs`) | done |
| T6 | Playlist files, folder scanning, tags (`src/playlist/files.rs`, `scan.rs`, `tags.rs`) | done |
| T7 | Visualizer analysis (`src/vis.rs`) | done |
| T8 | Settings and their storage (`src/config.rs`) | done |
| T9 | Player controller (`src/player.rs`) | done |
| T10 | UI foundation and main pane (`src/ui/theme.rs`, `layout.rs`, `widgets.rs`, `hit.rs`, `main_pane.rs`) | done |
| T11 | Equalizer and playlist panes, keyboard and mouse (`src/ui/eq_pane.rs`, `playlist_pane.rs`, `app.rs`) | done |
| T12 | Dialogs (`src/ui/dialogs/`) | done |
| T13 | Key map and key reference (`src/ui/keymap.rs`) | done |
| T14 | Internet radio (`src/audio/stream.rs`) | done |
| T15 | End-to-end test (`tests/end_to_end.rs`), README, `docs/COMPROMISES.md`, this file | done |

## How the pieces fit

- `src/ui/app.rs` is the program: it owns the `Player`, turns terminal events into `Action`s (`src/ui/action.rs`), carries them out and draws the panes. `run` holds the terminal setup and the event loop; `start` builds the app from the command line and is what the tests call.
- `src/player.rs` is the controller: transport rules, what plays next, skipping files that fail, presets, saving and restoring the session.
- `src/audio/engine.rs` runs the decode thread. It feeds a lock-free ring that `src/audio/render.rs` drains inside the sound device callback, where the DSP chain runs. Commands go in over a channel, events come back over another, and position, volume and balance are shared atomics.
- Every pane and dialog draws into a ratatui `Buffer` from plain view data and records its mouse regions in a `HitMap`, so all of the UI is tested against in-memory buffers.

## Decisions

- The name and the artwork are original: the program is `ampline`, drawn from characters in its own color themes. The arrangement follows the classic player: a display with the time and the visualizer, the title, the sliders, the seek bar and the transport buttons; then the equalizer; then the playlist editor. Skin files, skin color tables and the original preset values are not used.
- Stack: Rust, ratatui + crossterm, symphonia, cpal, rubato, lofty, biquad, realfft, rtrb. Reasons are in `docs/research/stack.md`.
- Behavior reference: `docs/research/player-behavior.md`. Where that document marks a behavior as unverified, its recommendation is followed.
- Everything that differs from a classic desktop player is listed in `docs/COMPROMISES.md`.
- Opus decoding is the cargo feature `opus`, off by default because it compiles C code.

## Verified

Automated, on Windows 11 with Rust 1.99.1:

- `cargo build`, `cargo build --features opus`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`: unit tests for every module, plus `tests/end_to_end.rs`, which starts the program from a command line, plays generated files on the silent real-time output, and drives it with key presses through play, pause, next, seek, shuffle, every dialog, jump to file, jump to time, the end of the playlist, quit and a restart that restores the session.
- `cargo test -- --ignored`: opens the real default sound device and plays silence through it.

By hand:

- The release build was started in a real (hidden) Windows console with `--null-audio` and a generated WAV file. It ran until stopped, wrote nothing to stderr, and the captured output showed all three panes drawn correctly at the console's 120 columns.

## What remains

Nothing from the plan. Not yet verified, because it needs a person at the keyboard:

- Listening to real music through the sound device (volume, balance, equalizer by ear, gapless joins, seeking).
- Interactive use in a real terminal: mouse clicks and drags, the right mouse button and `Shift` or `Ctrl` clicks (which some terminals keep for themselves), key combinations that terminals treat differently (`Alt` combinations, `Ctrl+V`, function keys), and how the themes, the box-drawing digits and the reversed cells of the equalizer thumbs look in different terminals and fonts.
- Linux and macOS. The code has no platform-specific parts beyond what the crates provide, but it has only been built and tested on Windows.
- A real internet radio station. Streams are tested against local test servers, including ICY titles and misbehaving servers.

Ideas that were left out on purpose are in `docs/COMPROMISES.md`.
