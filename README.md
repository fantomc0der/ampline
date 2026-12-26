# Ampline

A classic-style music player for the terminal, written in Rust. It brings the feel of the late-90s desktop players to a TUI: single-key transport controls, a playlist editor, a 10-band equalizer with presets, a spectrum analyzer and oscilloscope, shuffle and repeat, M3U and PLS playlists, and internet radio.

Ampline is an original program with its own name, look and themes. It is not affiliated with any other player, and it does not read other players' skins or plugins. [docs/COMPROMISES.md](docs/COMPROMISES.md) lists what changed in the move from a desktop window to a terminal.

<img src="docs/screenshot.png" width="855" alt="Ampline playing a track in the classic theme: the main pane with the time, spectrum analyzer and transport buttons, the equalizer with the Rock preset, and the playlist editor with twelve tracks">

## Features

- Plays MP3, MP2, FLAC, Ogg Vorbis, WAV, AIFF, AAC (LC) and ALAC, in `.m4a`/`.mp4` too. The downloads also play Opus; a build from source adds it with a feature.
- Gapless track changes, seeking, pause, stop with fade-out, stop after the current track.
- Playlist editor: add files, folders and addresses, multi-selection, move, sort, reverse, randomize, remove duplicates and missing files, a play queue, jump to file by typing.
- Reads and writes `.m3u`, `.m3u8` and `.pls` playlists.
- Shuffle (every track once before any repeats), repeat, and manual playlist advance.
- 10-band equalizer with preamp, built-in and user presets, per-track presets, `.eqf` import and export.
- A 19-bar spectrum analyzer with peak caps, in three colorings (normal, fire, line), and an oscilloscope drawn as dots, lines or a solid shape.
- A main menu, a visualizer options menu and playlist menus, on keys, on buttons and on the right mouse button.
- Internet radio over http and https (MP3, AAC-LC and Ogg Vorbis streams) with live stream titles.
- Loads playlists from your Spotify account and controls their playback in the Spotify app. Needs Spotify Premium and a one-time setup.
- Full mouse support: buttons, sliders, menus, playlist selection, drag to reorder, the playlist scrollbar, wheel.
- Four color themes, a compact one-line mode, and layouts that adapt down to very small terminals.
- Remembers the playlist, the current track, volume, equalizer and view settings between sessions.

## Install

Download the file for your computer, unpack it, and run `ampline`. There is nothing else to install.

| Computer | File |
|---|---|
| Windows 10 or 11 | [ampline-x86_64-pc-windows-msvc.zip](https://github.com/fantomc0der/ampline/releases/latest/download/ampline-x86_64-pc-windows-msvc.zip) |
| Mac with Apple silicon (M1 or later) | [ampline-aarch64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/latest/download/ampline-aarch64-apple-darwin.tar.gz) |
| Mac with an Intel processor | [ampline-x86_64-apple-darwin.tar.gz](https://github.com/fantomc0der/ampline/releases/latest/download/ampline-x86_64-apple-darwin.tar.gz) |
| Linux, 64-bit Intel or AMD | [ampline-x86_64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/latest/download/ampline-x86_64-unknown-linux-gnu.tar.gz) |
| Linux, 64-bit ARM | [ampline-aarch64-unknown-linux-gnu.tar.gz](https://github.com/fantomc0der/ampline/releases/latest/download/ampline-aarch64-unknown-linux-gnu.tar.gz) |

Every release, with its notes and checksums, is on the [Releases page](https://github.com/fantomc0der/ampline/releases). [SECURITY.md](SECURITY.md#checking-a-download) shows how to check a download.

Or from a terminal. On macOS and Linux (change the file name to the one for your computer):

```sh
curl -LO https://github.com/fantomc0der/ampline/releases/latest/download/ampline-aarch64-apple-darwin.tar.gz
tar xzf ampline-aarch64-apple-darwin.tar.gz
./ampline-aarch64-apple-darwin/ampline
```

On Windows:

```powershell
curl.exe -LO https://github.com/fantomc0der/ampline/releases/latest/download/ampline-x86_64-pc-windows-msvc.zip
tar -xf ampline-x86_64-pc-windows-msvc.zip
.\ampline-x86_64-pc-windows-msvc\ampline.exe
```

Move `ampline` to a folder on your `PATH` to start it from anywhere.

What each system needs:

- **Windows** needs nothing installed. The download is not signed, so a copy fetched with a web browser may be met by "Windows protected your PC": choose "More info", then "Run anyway".
- **macOS** needs version 11 or newer. The download is not signed, and macOS may refuse to open an unsigned program that a web browser downloaded. Download with the `curl` command above instead, or allow it once under System Settings, Privacy & Security, "Open Anyway".
- **Linux** needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and newer) and the ALSA library, which desktop systems already have. If you see `error while loading shared libraries: libasound.so.2`, install `libasound2t64` (Debian 13, Ubuntu 24.04 and newer), `libasound2` (older Debian and Ubuntu) or `alsa-lib` (Fedora, Arch).

Ampline was written and used on Windows. The macOS and Linux downloads pass the whole test suite on those systems, but nobody has yet reported hearing them play. If you do, [an issue](https://github.com/fantomc0der/ampline/issues) that says "it plays" is as welcome as one that reports a fault.

A terminal with truecolor and Unicode block characters gives the best picture (Windows Terminal, iTerm2, kitty, WezTerm, GNOME Terminal and most others).

### Build from source

Requires Rust 1.89 or newer.

```sh
cargo install --locked --git https://github.com/fantomc0der/ampline
```

or, in a clone, build without installing:

```sh
cargo build --release
./target/release/ampline
```

In a clone, if you have rustup, `cargo` uses the version that `rust-toolchain.toml` names and downloads it the first time.

On Linux, install the ALSA development headers first (`libasound2-dev` on Debian and Ubuntu). Windows and macOS need nothing extra.

The downloads include Opus decoding. A source build leaves it out unless you add `--features opus`, which compiles the bundled libopus C code and so needs a C compiler and CMake.

## Usage

```sh
ampline [OPTIONS] [ITEM]...
```

Items are audio files, folders (searched for audio files), playlists (`.m3u`, `.m3u8`, `.pls`) or http(s) stream addresses.

| Command | What it does |
|---|---|
| `ampline` | Restores the playlist of the last session, stopped |
| `ampline ~/Music/album` | Replaces the playlist with the folder's tracks and starts playing |
| `ampline -e song.flac` | Appends to the saved playlist without starting playback |
| `ampline http://example.com/stream` | Plays an internet radio stream |

| Option | Meaning |
|---|---|
| `-e`, `--enqueue` | Append the items to the saved playlist instead of replacing it |
| `--theme <NAME>` | Color theme for this session: `classic`, `amber`, `ice` or `mono` |
| `--config-dir <DIR>` | Read and write settings in DIR instead of the user configuration folder |
| `--null-audio` | Run without a sound device (silent playback clock) |
| `--no-mouse` | Do not capture the mouse, leaving the terminal's own text selection alone |
| `-h`, `--help` | Print the help |
| `-V`, `--version` | Print the version |

If no sound device can be opened, Ampline says so in the title line and keeps running silently.

You can also drop files onto the terminal window, or paste paths and addresses (one per line), to add them to the playlist.

## Spotify playlists

Before you start you need three things: a Spotify Premium account, the Spotify app open on this computer or another device, and an app registration of your own on Spotify's developer site. The registration is free and done once; Ampline shows the steps. The music plays in the Spotify app, and Ampline is the remote control. The equalizer, balance and visualizer therefore do nothing for Spotify tracks.

To load a playlist:

1. In the playlist pane, press `ADD` (or `M` for the playlist menu) and choose `Spotify playlist` (`Y`). Nothing contacts Spotify before this.
2. The first time, Ampline asks for the Client ID of your app. Create the app at `developer.spotify.com/dashboard` with any name and description, give it the redirect URI `http://127.0.0.1:8898/callback` exactly, agree to Spotify's terms, save, and paste the Client ID the app's page shows. `Enter` opens your web browser on Spotify's sign-in page. Ampline asks for permission to read your playlists and saved tracks and to control playback, and for nothing else.
3. Choose a playlist and press `Enter`. Type to filter the list. `Liked Songs` is the first row.

The playlist replaces the one in the editor and waits for Play, as a playlist file does. From there it is an ordinary playlist: the order, shuffle, repeat, the queue and stop after the current track are Ampline's own. Removing, moving and sorting entries changes only Ampline's copy. Nothing is ever written to your Spotify account.

Spotify tracks and other entries never share a playlist. Files, folders and addresses added to a Spotify playlist are refused with a message; opening files replaces it. A playlist file that holds both kinds loads as the kind of its first entry. Podcast episodes, local files and tracks Spotify no longer offers are left out when a playlist is loaded, and the message says how many. At most 10,000 tracks are loaded from one playlist.

Play starts the track on a Spotify device: the one that is active, otherwise the only computer, otherwise the only device. With several devices and none of them active, start anything in the Spotify app once and Ampline will use that device. While a Spotify track plays:

- The volume slider shows and sets the volume of the device. Ampline's own volume comes back with local playback.
- A pause made in the Spotify app shows in Ampline within a quarter of a minute, a resume within a minute. If something else is started on the device, Ampline stops and leaves the device alone.
- Tracks follow each other with a gap of about a second.
- The bitrate and sample rate stay empty, and the visualizer rests.

Quitting Ampline, or closing its terminal window, pauses the device if it is playing Ampline's track. Spotify has no stop of its own, so a pause is what Stop and quitting send. A Spotify playlist is kept between sessions like any other, and saved playlists hold its tracks as `spotify:track:` addresses. Starting Ampline with one neither signs in nor contacts Spotify until you press Play or open the playlists again.

The last row of the list signs out. The Client ID and the sign-in are kept in `spotify.json` in the configuration folder. Signing out removes the sign-in and keeps the Client ID; to withdraw the permission as well, remove the app under "Apps" on your Spotify account page.

## The screen

Three panes are stacked top to bottom: the main pane, the equalizer and the playlist editor. `Tab` moves the focus between them; the focused pane has the bright title bar and border, and receives the keys marked with its name below.

The main pane has a display on the left with the status symbol, the time and the visualizer under it. To its right are the title, the bitrate and sample rate, the volume and balance sliders, and the buttons that show or hide the other two panes. The seek bar runs across the pane, and under it are the transport buttons and the shuffle and repeat buttons. A button with a lamp is lit while its setting is on. The letters left of the display open the main menu (`O`), the file info (`I`) and the visualizer options (`V`).

The time is dark while playback is stopped and blinks while it is paused. The grooves of the volume, balance and equalizer sliders change color with their value, from green through yellow to red.

The title line scrolls when the title is longer than the pane. It also doubles as the status line: volume, balance, seek target, equalizer changes and error messages appear there for a moment.

When the terminal is too small for all panes, the equalizer is hidden first, then the playlist, and finally the main pane shrinks to a one-line bar. `Ctrl+W` switches to that compact bar by choice. A narrow main pane shortens its labels and moves or drops what does not fit; everything stays reachable by key and from the main menu.

## Menus

The main menu (`F9`, `M` or `Alt+F`) opens files, shows and hides the panes, switches the playback options and leads to the other menus. The visualizer options (`Alt+K`) choose between the spectrum analyzer, the oscilloscope and nothing, how each is drawn, whether peaks are shown and how fast bars and peaks fall. In the playlist pane `F9` and `M` open the playlist menu instead, with every playlist command.

In a menu, press the letter in front of a command, or move with the arrow keys and press `Enter`. A command with a mark in front shows a setting: it changes in place and the menu stays open. `Esc` closes the menu.

## Keys

Press `F1` or `?` inside the player for the complete, searchable key reference. It is generated from the same table the program uses, so it is always right. Letters are shown in upper case; press them without Shift unless Shift is listed.

### Playback (everywhere)

| Key | Action |
|---|---|
| `Z` | Previous track |
| `X` | Play (restarts the track when already playing) |
| `C` | Pause or resume |
| `V` | Stop |
| `B` | Next track |
| `Shift+V` | Stop with fade-out |
| `Ctrl+V`, `Alt+V` | Stop after the current track |
| `Left`, `Right` | Back or forward 5 seconds |
| `Ctrl+Left`, `Ctrl+Right` | Back or forward 1 minute |
| `S` | Toggle shuffle |
| `R` | Toggle repeat |
| `Shift+R` | Toggle manual playlist advance |
| `T`, `Ctrl+T` | Elapsed or remaining time |
| `Ctrl+Z`, `Ctrl+B` | First or last track of the playlist |

### Volume and balance (everywhere)

| Key | Action |
|---|---|
| `=`, `+` | Volume up |
| `-`, `_` | Volume down |
| `[`, `]` | Balance left or right |

### Files (everywhere)

| Key | Action |
|---|---|
| `L` | Open files (replaces the playlist). In the playlist pane: add files |
| `Shift+L`, `Insert` | Add a folder |
| `Ctrl+L`, `Ctrl+O`, `U` | Add an address (a stream or a file path) |
| `J`, `F3` | Jump to file: type to filter, `Enter` plays, `Alt+Q` queues |
| `Ctrl+J`, `G` | Jump to time (`90`, `1:30` or `1:02:03`) |
| `Alt+3`, `F10` | File info |

### View (everywhere)

| Key | Action |
|---|---|
| `Tab`, `Shift+Tab` | Next or previous pane |
| `Alt+G`, `F2` | Show or hide the equalizer |
| `Alt+E`, `F4` | Show or hide the playlist |
| `Ctrl+W`, `F8` | Compact mode |
| `F5` | Visualizer: spectrum, oscilloscope or off |
| `F7` | Toggle visualizer peaks |
| `Alt+K` | Visualizer options |
| `Alt+S`, `F6` | Next theme |
| `F9`, `M`, `Alt+F` | Main menu (`F9` and `M` open the playlist menu in the playlist pane) |
| `F1`, `?` | Key reference |
| `Ctrl+Q`, `Ctrl+C` | Quit |

### Main pane

| Key | Action |
|---|---|
| `Up`, `Down` | Volume up or down |
| `Space` | Pause or resume |
| `Home`, `End` | First or last track of the playlist |
| `I` | File info |
| `Q` | Quit |

### Number keys (main pane and playlist)

These follow the classic numeric keypad layout.

| Key | Action |
|---|---|
| `1`, `3` | 10 tracks back or forward |
| `4`, `5`, `6` | Previous track, play, next track |
| `7`, `9` | Back or forward 5 seconds |
| `2`, `8` | Volume down or up |
| `0` | Open files |
| `.` | Jump to file |

### Playlist pane

| Key | Action |
|---|---|
| `Up`, `Down` | Move the cursor |
| `Shift+Up`, `Shift+Down` | Extend the selection |
| `Home`, `End`, `PageUp`, `PageDown` | Move by more |
| `Enter` | Play the entry under the cursor |
| `Space` | Scroll to the current track |
| `Delete` | Remove the selection |
| `Ctrl+Delete`, `K` | Keep only the selection |
| `Alt+Delete` | Remove missing files |
| `Alt+Up`, `Alt+Down` | Move the selection up or down |
| `Ctrl+A`, `Ctrl+D` | Select all or none |
| `Ctrl+I`, `*` | Invert the selection |
| `Q` | Queue or unqueue the selection to play next |
| `Ctrl+N` | Clear the playlist |
| `Ctrl+O`, `Ctrl+S` | Load or save a playlist |
| `Ctrl+R`, `Alt+R` | Reverse or randomize the order |
| `Alt+1`, `Alt+2`, `Alt+3` | Sort by title, file name or path |
| `I` | File info for the entry under the cursor |
| `F9`, `M` | Playlist menu |

### Equalizer pane

| Key | Action |
|---|---|
| `Left`, `Right` | Select a slider (the preamp, then the ten bands) |
| `Up`, `Down` | Raise or lower the selected slider by 1 dB |
| `1` to `9`, `0` | Raise band 1 to 10 |
| `Q` `W` `E` `R` `T` `Y` `U` `I` `O` `P` | Lower band 1 to 10 |
| `` ` ``, `~` | Raise or lower the preamp |
| `N` | Equalizer on or off |
| `A` | Auto-load per-track presets on or off |
| `S` | Presets: load, save, delete, save for this track, import and export `.eqf` |
| `F` | Flatten the curve |
| `Space` | Pause or resume |

### Dialogs

`Esc` closes any dialog or menu. Lists move with the arrow keys, `PageUp`, `PageDown`, `Home` and `End`. In the file browser, `Enter` opens a folder or takes a file, `Backspace` or `Left` goes to the parent folder, `Space` marks entries, and `A` or `Ctrl+Enter` takes the marked entries (or the whole folder when nothing is marked). Text fields accept pasted text.

## Mouse

| Where | Action |
|---|---|
| Transport buttons, `▲` | Click to run them (`▲` opens files) |
| `Shift`+click, `Ctrl`+click on a transport button | Previous and next: 5 seconds back or forward, or the first or last track. Play: open files, or add an address. Stop: stop with fade-out, or stop after the current track. `▲`: add a folder, or add an address |
| `SHUFFLE`, `REPEAT`, `EQ`, `PL` | Click to toggle shuffle, repeat, the equalizer pane, the playlist pane |
| `O`, `I`, `V` beside the display | Main menu, file info, visualizer options |
| Right button | The main menu; on the visualizer its options; in the playlist the playlist menu. A right click also closes a menu |
| Title bar of the main pane | Double click, or click `▴`, for compact mode; in the compact bar double click or click `▾` to come back |
| `×` on the equalizer or playlist title bar | Hide that pane |
| Time display | Click to switch between elapsed and remaining time |
| Visualizer | Click to cycle spectrum, oscilloscope, off |
| Seek bar | Click or drag; the title line shows the target and the seek happens on release |
| Volume and balance sliders | Click or drag. The balance snaps to the center |
| Equalizer sliders | Click or drag; near the middle they snap to 0 dB |
| `ON`, `AUTO`, `PRESETS` | Click to toggle or open the presets |
| `+12`, `0`, `-12` on the equalizer scale | Set every band to that gain |
| Playlist row | Click selects, `Ctrl`+click toggles, `Shift`+click selects a range, double click plays |
| Selected playlist rows | Drag up or down to reorder |
| Playlist scrollbar | Drag the thumb to scroll. A click on the line above or below it brings the thumb there |
| Playlist footer buttons | `ADD`, `REM`, `SEL`, `MISC` and `LIST` each open their part of the playlist menu |
| Any pane | Click gives it the focus |
| Wheel over the main pane | Volume |
| Wheel over the seek bar or balance | Seek 5 seconds, or change the balance |
| Wheel over the playlist | Scroll by three rows |
| Wheel over an equalizer slider | Change it by 1 dB |
| Dialog rows | Click selects (menu entries run at once), double click activates, the wheel scrolls |
| Beside an open menu | Click to close it |

A slider stays held until the button is released, even when the pointer leaves it, and so does the playlist's scrollbar. Some terminals reserve `Shift`+drag for their own text selection; use `--no-mouse` if you would rather keep the terminal's selection everywhere.

## Settings

Settings and the last playlist are saved on quit, and when the terminal window is closed, in the per-user configuration folder (`%APPDATA%\ampline\config` on Windows, `~/.config/ampline` on Linux, `~/Library/Application Support/ampline` on macOS), or in the folder given with `--config-dir`.

- `ampline.toml` holds the settings. Besides everything the keys and menus change, it has a few values that are only set there: `volume_step` (percent per volume key press, default 2), `seek_step_secs` (seconds per seek key press, default 5), `fade_out_ms` (length of the fade for `Shift+V`, default 2000), `resume_position` (start the restored track where it stopped) and `mouse`.
- `ampline.m3u8` holds the playlist.
- `spotify.json` holds the Client ID of your Spotify app and the sign-in. It exists only after you have signed in to Spotify, and should not be shared.

A settings file that cannot be read is kept as `ampline.toml.bak` and defaults are used.

## Development

```sh
cargo build
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests need no sound device: they pull audio by hand or use the silent output. `cargo test -- --ignored` also opens the real sound device and plays silence through it.

`cargo run --example shot` draws scenes of the interface and saves each as a PNG in `target/shots`, the way a terminal would show it. Use it to look at a change, and at the states that are hard to reach by hand. [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) describes it and the spacing rules the panes follow.

## Documentation

- [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): the screenshot tool, and the rules that keep things on screen from touching
- [docs/COMPROMISES.md](docs/COMPROMISES.md): what changed or was left out compared with a classic desktop player
- [docs/research/player-behavior.md](docs/research/player-behavior.md): the classic player behavior this project follows
- [docs/research/stack.md](docs/research/stack.md): why Rust, and which crates
- [CHANGELOG.md](CHANGELOG.md): what changed in each release, and what a version number promises
- [SECURITY.md](SECURITY.md): how to report a security problem, and what the program reaches on the network

## License

MIT. See [LICENSE](LICENSE).
