# Ampline

A classic-style music player for the terminal, written in Rust. It brings the feel of the late-90s desktop players to a TUI: single-key transport controls, a playlist editor, a 10-band equalizer with presets, a spectrum analyzer and oscilloscope, shuffle and repeat, M3U and PLS playlists, and internet radio.

Ampline is an original program with its own look and themes. It is not affiliated with any other player.

## Status

Under construction. See [docs/PROGRESS.md](docs/PROGRESS.md) for what works today.

## Build

```sh
cargo build --release
```

Requires Rust 1.89 or newer. On Linux, install the ALSA development headers first (`libasound2-dev` on Debian and Ubuntu).

## Usage

```sh
ampline [OPTIONS] [ITEM]...
```

Items are audio files, folders, playlists (`.m3u`, `.m3u8`, `.pls`) or http(s) stream URLs. Run `ampline --help` for the options.

## Documentation

- [docs/research/player-behavior.md](docs/research/player-behavior.md): the classic player behavior this project follows
- [docs/research/stack.md](docs/research/stack.md): why Rust, and which crates
- [docs/PROGRESS.md](docs/PROGRESS.md): build progress and how to resume
