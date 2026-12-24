# Progress

The task list with acceptance checks lives in `.cruise/plan.md` (local, not committed). This file is the committed record, updated at each commit, so the work can be picked up from a fresh checkout.

## How to resume

1. Check out the branch `feature/tui-player`.
2. Run `cargo test` to confirm the tree is green.
3. Continue with the first task below that is not marked done. In a Claude Code session with the cruise plugin, `/cruise:cruise resume` continues the run.

## Tasks

| Task | What | State |
|---|---|---|
| T1 | Crate scaffold, shared core types (`src/core.rs`), CLI arguments (`src/cli.rs`) | done |
| T2 | DSP chain and EQ presets (`src/audio/dsp.rs`, `src/eq_presets.rs`) | todo |
| T3 | Decoder and resampler (`src/audio/decode.rs`, `src/audio/resample.rs`) | todo |
| T4 | Renderer, output backends, engine thread (`src/audio/render.rs`, `output.rs`, `engine.rs`) | todo |
| T5 | Playlist model (`src/playlist/model.rs`) | todo |
| T6 | Playlist files, folder scanning, tags (`src/playlist/files.rs`, `scan.rs`, `tags.rs`) | todo |
| T7 | Visualizer analysis (`src/vis.rs`) | todo |
| T8 | Configuration and state persistence (`src/config.rs`) | todo |
| T9 | Player controller (`src/player.rs`) | todo |
| T10 | UI foundation and main pane (`src/ui/`) | todo |
| T11 | Equalizer and playlist panes, keyboard and mouse | todo |
| T12 | Dialogs (`src/ui/dialogs/`) | todo |
| T13 | Key map and action dispatch | todo |
| T14 | Internet radio (`src/audio/stream.rs`) | todo |
| T15 | End-to-end test, README, `docs/COMPROMISES.md` | todo |

## Decisions so far

- Name and look are original: the program is `ampline`, with its own layout and color themes.
- Stack: Rust, ratatui + crossterm, symphonia, cpal, rubato, lofty, biquad, realfft, rtrb. Reasons are in `docs/research/stack.md`.
- Behavior reference: `docs/research/player-behavior.md`. Where that document marks a behavior as unverified, its recommendation is followed.

## Verified by hand

Nothing yet.
