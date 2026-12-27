# Changelog

What changed in each release of Ampline, newest first. The layout follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Ampline follows semantic versioning, read from the seat of the person using it. A patch release (1.0.x) only fixes things. A minor release (1.x.0) adds things, and your keys, command-line options, settings file and saved playlists keep working. Only a major release may remove or change one of those. A newer version always reads an older version's settings; going back to an older version is not promised.

The minimum Rust version, the Cargo features and the exact look of the screen are not part of that promise. The oldest systems the downloads run on are named in the README, and a release that raises them says so in its notes.

## Unreleased

## 1.0.2 - 2026-12-27

Changed:

- Four of the libraries Ampline is built from are updated to their current versions. Three of them work for the Spotify sign-in: `getrandom` (0.3.4 to 0.4.4) supplies its random numbers, and `sha2` (0.10.9 to 0.11.3) and `base64` (0.22.1 to 0.23.1) compute the code that goes with them. The fourth, `signal-hook` (0.3.18 to 0.4.6), is how Ampline on Linux and macOS learns that its terminal was closed, so that it can save your session and leave in the normal way.

Nothing you can see or hear changes, and nothing is added or taken away. Your settings and saved playlists carry over as they are. The downloads run on the same systems as before.

Downloads:

| Computer | File |
|---|---|
| Windows 10 or 11 | [ampline-x86_64-pc-windows-msvc.zip](https://github.com/fantomc0der/ampline/releases/download/v1.0.2/ampline-x86_64-pc-windows-msvc.zip) |
| Mac with Apple silicon (M1 or later) | [ampline-aarch64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.2/ampline-aarch64-apple-darwin.tar.gz) |
| Mac with an Intel processor | [ampline-x86_64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.2/ampline-x86_64-apple-darwin.tar.gz) |
| Linux, 64-bit Intel or AMD | [ampline-x86_64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.2/ampline-x86_64-unknown-linux-gnu.tar.gz) |
| Linux, 64-bit ARM | [ampline-aarch64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.2/ampline-aarch64-unknown-linux-gnu.tar.gz) |

Unpack the file and run `ampline`. What each system needs, and what to do when Windows or macOS holds back an unsigned download, is as for 1.0.0 and is in the [README](https://github.com/fantomc0der/ampline/blob/v1.0.2/README.md#install).

## 1.0.1 - 2026-12-26

Fixed:

- The playlist's scrollbar now answers the mouse. Drag its thumb to scroll the list, or click above or below the thumb to bring it to the pointer. Until now it only showed how far the list was scrolled. The mouse wheel over the scrollbar scrolls the list as well; before, it changed the volume there.

Nothing else changes, and nothing looks different. Your settings and saved playlists carry over as they are.

Downloads:

| Computer | File |
|---|---|
| Windows 10 or 11 | [ampline-x86_64-pc-windows-msvc.zip](https://github.com/fantomc0der/ampline/releases/download/v1.0.1/ampline-x86_64-pc-windows-msvc.zip) |
| Mac with Apple silicon (M1 or later) | [ampline-aarch64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.1/ampline-aarch64-apple-darwin.tar.gz) |
| Mac with an Intel processor | [ampline-x86_64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.1/ampline-x86_64-apple-darwin.tar.gz) |
| Linux, 64-bit Intel or AMD | [ampline-x86_64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.1/ampline-x86_64-unknown-linux-gnu.tar.gz) |
| Linux, 64-bit ARM | [ampline-aarch64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.1/ampline-aarch64-unknown-linux-gnu.tar.gz) |

Unpack the file and run `ampline`. What each system needs, and what to do when Windows or macOS holds back an unsigned download, is as for 1.0.0 and is in the [README](https://github.com/fantomc0der/ampline/blob/v1.0.1/README.md#install).

## 1.0.0 - 2026-12-26

The first release. Ampline is a classic-style music player for the terminal, in the manner of the late-90s desktop players: single-key transport controls, a playlist editor, a 10-band equalizer, a spectrum analyzer and an oscilloscope.

What it does:

- Plays MP3, MP2, FLAC, Ogg Vorbis, Opus, WAV, AIFF, AAC (LC) and ALAC, with gapless track changes and seeking.
- A playlist editor with multi-selection, sorting, a play queue and jump to file. It reads and writes `.m3u`, `.m3u8` and `.pls`.
- Shuffle that plays every track once before any repeats, repeat, and stop after the current track.
- A 10-band equalizer with preamp, presets, per-track presets and `.eqf` import and export.
- A spectrum analyzer and an oscilloscope, each in several styles.
- Internet radio over http and https, with live stream titles.
- Spotify playlists, played by the Spotify app and controlled from Ampline. This needs Spotify Premium and a one-time setup.
- Full mouse support, four color themes, a compact one-line mode, and layouts for very small terminals.
- The playlist, the current track, the volume, the equalizer and the view are kept between sessions.

Downloads:

| Computer | File |
|---|---|
| Windows 10 or 11 | [ampline-x86_64-pc-windows-msvc.zip](https://github.com/fantomc0der/ampline/releases/download/v1.0.0/ampline-x86_64-pc-windows-msvc.zip) |
| Mac with Apple silicon (M1 or later) | [ampline-aarch64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.0/ampline-aarch64-apple-darwin.tar.gz) |
| Mac with an Intel processor | [ampline-x86_64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.0/ampline-x86_64-apple-darwin.tar.gz) |
| Linux, 64-bit Intel or AMD | [ampline-x86_64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.0/ampline-x86_64-unknown-linux-gnu.tar.gz) |
| Linux, 64-bit ARM | [ampline-aarch64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/download/v1.0.0/ampline-aarch64-unknown-linux-gnu.tar.gz) |

Unpack the file and run `ampline`. There is nothing else to install. Each archive holds the program, its license and the licenses of the libraries inside it.

Before you run it:

- The downloads are not signed. Windows may show "Windows protected your PC" for a copy fetched with a web browser: choose "More info", then "Run anyway". macOS may refuse an unsigned program that a web browser downloaded: fetch it with `curl` as the README shows, or allow it once under System Settings, Privacy & Security.
- macOS needs version 11 or newer.
- Linux needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and newer) and the ALSA library, which desktop systems already have.
- Ampline was written and used on Windows. The macOS and Linux downloads pass the whole test suite on those systems, but nobody has yet reported hearing them play. If you do, [an issue](https://github.com/fantomc0der/ampline/issues) that says "it plays" is as welcome as one that reports a fault.

What changed in the move from a desktop window to a terminal, and the known limits, are in [docs/COMPROMISES.md](https://github.com/fantomc0der/ampline/blob/v1.0.0/docs/COMPROMISES.md).

From this release on the version number makes a promise about your keys, command-line options, settings and saved playlists. It is at the top of the [changelog](https://github.com/fantomc0der/ampline/blob/v1.0.0/CHANGELOG.md).
