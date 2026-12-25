# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

People who used Winamp and now spend their day in a terminal. They expect the layout they remember and the keys they remember (`Z` `X` `C` `V` `B` for previous, play, pause, stop, next) to work without learning anything. Confirmed by the project owner on 2026-12-24.

## Product Purpose

Ampline is a music player for the terminal that is Winamp 2.x redrawn in characters: the main window, the equalizer and the playlist editor, with the same controls in the same places doing the same things. It plays local files, playlists and internet radio.

It succeeds when a Winamp user sits down at it and it looks and behaves the way they remember, as far as a terminal can show it.

## Positioning

Ampline does not design its own interface. Every interface question has a reference answer, which is what Winamp 2.x did, and the project keeps two written records around that answer: what Winamp did (`docs/research/player-behavior.md`) and every place a terminal forced Ampline to do something else (`docs/COMPROMISES.md`).

## Operating Context

- Ampline runs inside a terminal emulator and is drawn in character cells. It is used with the keyboard and the mouse.
- Terminals come in every size. Today all three panes fit in 80 columns by 24 rows; in a smaller terminal the equalizer goes first, then the playlist, and the main pane becomes a one-line bar.
- The interface is developed and checked against Windows Terminal with Cascadia Mono. Other terminals draw box and block characters a little differently.
- `cargo run --example shot` draws the interface as pictures. It is how a change to the interface is looked at before it is called done. `docs/DEVELOPMENT.md` describes it.

## Capabilities and Constraints

**The Platform value above is `web` only because the schema has no value for a terminal program.** Ampline is a Rust terminal program built on ratatui. Guidance written for web pages, iOS or Android (CSS, browsers, breakpoints, touch targets, HTML scanners) does not apply to it.

What the product does, in short (the README has the full list):

- Plays MP3, MP2, FLAC, Ogg Vorbis, WAV, AIFF, AAC and ALAC, and internet radio over http and https.
- Main pane: time display, visualizer (spectrum analyzer or oscilloscope), scrolling title, track facts, volume, balance, seek bar, transport buttons, shuffle and repeat.
- Equalizer: preamp and 10 bands, on and auto switches, presets, `.eqf` import and export.
- Playlist editor: the Add, Rem, Sel, Misc and List menus, selection, drag to reorder, sorting, a play queue, jump to file, `.m3u`, `.m3u8` and `.pls` files.
- A one-line compact mode, four color themes (`classic`, `amber`, `ice`, `mono`), and menus on keys, buttons and the right mouse button.
- Spotify playlists: one row in the Add menu loads a playlist of the user's account into the playlist editor, and its tracks play on a Spotify device that Ampline controls.

Spotify playlists are the one feature here that Winamp 2.x never had. The project owner asked for it on 2026-12-24, with the condition that the interface change as little as possible. It is therefore a row in an existing menu and one dialog in the style of the others; no pane, key or control was added, moved or renamed for it. Anything further for Spotify is held to the same condition.

What a terminal imposes, and no design may assume away:

- The smallest unit is a character cell. A cell has one character and two colors, and a filled cell is filled to its edges. There are no bitmaps and no pixels.
- Movement happens in steps of a cell, or of part of a cell where a block character allows it.
- The terminal owns the window, the font and the font size. Ampline cannot resize, move or stack its own windows.

Words to use. Ampline keeps Winamp's vocabulary: main window (called the main pane here), equalizer, playlist editor, preamp, presets, shuffle, repeat, eject (the button that opens files), the clutterbar (the letters beside the display). A window is a pane, and windowshade mode is compact mode.

Undecided:

- Whether the three themes other than `classic` are bound by anything in Winamp, or are free to look as they like. Winamp had skins, and the themes take their place.

## Brand Commitments

These were confirmed by the project owner on 2026-12-24 and bind all future work.

- **Winamp 2.x is the authority.** Layout, look, behavior and keys follow classic Winamp 2.x with its default skin. This is a rule, not a source of inspiration.
- **A departure needs a terminal reason.** Ampline may differ from Winamp only where a terminal cannot do what Winamp did. Every departure is recorded in `docs/COMPROMISES.md`, with the reason, in the same change that makes it.
- **The name is Ampline**, and it is an original program. It is not affiliated with Winamp or any other player.
- **Public text does not say "Winamp".** The README, the help, the command line and the interface itself speak of the classic desktop players of the late 1990s. The name appears only in internal documents: this file, `CLAUDE.md` and `docs/research/`.
- **Nothing is copied.** No skins, artwork or text from Winamp are used, and Ampline does not read skin or plugin files. Winamp's source code, published briefly in 2024 and since withdrawn, and its mirrors are never opened.

## Evidence on Hand

- `docs/research/player-behavior.md`: what Winamp 2.x did, control by control, with a tag on each fact saying where it comes from. Facts tagged `[unverified]` are suggestions, not facts.
- `docs/COMPROMISES.md`: each difference from the classic player, the terminal equivalent, and why.
- `docs/DEVELOPMENT.md`: the screenshot tool and the spacing rules the panes follow.
- `docs/screenshot.png`: the interface as it is now, in the `classic` theme.
- `README.md`: every feature, key and mouse action.

There is no user research, no usage data and no testimonial. None may be invented. There is no Winamp artwork in the repository and none may be added.

## Product Principles

1. **Ask what Winamp did, first.** Before any choice about layout, look, behavior, a key or a word, find what Winamp 2.x did. Start in `docs/research/player-behavior.md`, and research it if the answer is not there. Then do that.
2. **"Terminal programs usually do it this way" is not a reason.** The only reason to differ from Winamp is that a terminal cannot do it. When that is the case, choose the nearest thing a terminal can do, and write it down in `docs/COMPROMISES.md`.
3. **Muscle memory is the interface.** The keys, the order of the controls and their names stay where a Winamp user expects them. Anything new must not move, rename or shadow them.
4. **Familiar, but made from scratch.** The familiarity comes from layout and behavior, redrawn in characters. It never comes from copied artwork, copied text or the name.
5. **Check a proposal against the reference before showing it.** A design, a review or a plan for this product says what Winamp 2.x did on each point it touches, and names every point where it departs and why.
