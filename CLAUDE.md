# Ampline

A music player for the terminal, written in Rust on ratatui. Read `PRODUCT.md` before any work on the interface, its wording or its behavior.

This file holds what the code does not tell you. For how the code is built, read the comment at the top of each file in `src/`.

## The rule

Winamp 2.x with its default skin is the authority for layout, look, behavior and keys. Before a design choice, find what Winamp did and do that. Differ only where a terminal cannot do it, and record the difference in `docs/COMPROMISES.md` in the same change. "Terminal programs usually do it this way" is not a reason to differ.

Three things follow from the rule that the code does not show:

- **Public text never says "Winamp".** The README, the help, the command line, the text in the interface, commit messages and pull requests say "the classic player" or "classic desktop players". Only this file, `PRODUCT.md` and `docs/research/` use the name.
- **Nothing is copied.** No skin, no artwork, no text. Winamp's source code was published in 2024 and withdrawn. Never open it or a mirror of it, even when a search turns one up. The research notes draw on the old help pages and release notes, and on Webamp, which is MIT licensed.
- **Some behavior looks like a bug and is right.** Previous in the middle of a track goes to the previous track. Play while playing restarts the track. The seek bar seeks when the button is released. `docs/COMPROMISES.md`, "Behavior kept on purpose", has the list. Read it before you "fix" the transport.

## Where to look

| To do this | Read this |
|---|---|
| Find what the classic player did with a control, a key or a menu | `docs/research/player-behavior.md`: section 1 main window, 2 transport, 3 playlist editor, 4 equalizer, 5 visualizer, 6 keys, 7 formats and streams, 8 options. A fact tagged `[unverified]` is a suggestion. A fact you research yourself goes in there with its tag and its source. |
| Decide whether a terminal can do something at all | The same file: section 9, "What does not translate to a terminal", and for keys "Terminal conflicts to plan for" in section 6 |
| See whether a difference from the classic player is already settled | `docs/COMPROMISES.md`: the tables "Look", "Sound", "Playlist" and "Keys" |
| Lay out or draw anything | `docs/DEVELOPMENT.md`, "Spacing rules" |
| Look at the interface | `docs/DEVELOPMENT.md`, "Seeing the interface" |
| Add or change a key | "Keys" below |
| Change decoding, seeking, resampling or the sound output | `docs/research/stack.md`, "Architecture" and "Pitfalls". It was written as advice before the code, so it tells you why; the code tells you what was built. |
| Write a test for the audio or the interface | `docs/research/stack.md`, "Testing without a sound device" |
| Choose a word the user will read | `PRODUCT.md`, "Capabilities and Constraints", has the words to use. The README sets the tone. |
| Change anything about Spotify playlists | `src/spotify/mod.rs` for how the parts talk, the README under "Spotify playlists" for what the user is promised, and `PRODUCT.md` for why the feature exists and the condition it is held to |
| Publish a release, or change how the downloads are built | `docs/DEVELOPMENT.md`, "Releasing". A merge that changes `version` in `Cargo.toml` publishes, and a published release cannot be changed or its number used again. |
| See why a dependency update merged by itself or did not, or change that | `docs/DEVELOPMENT.md`, "Dependency updates". Dependabot's updates that Cargo calls compatible merge when everything that ran on them is green; every other one, and the pull request `Dependency Maintenance` opens, waits for a person. The workflow that merges names `CI`, `Release` and `CI gate`: rename one and it stops merging. |

## Traps

- **Do not run `cargo fmt`.** The code is not in rustfmt's style (lines run to about 120 columns) and there is no `rustfmt.toml`, so it rewrites every file. Match the code around your change.
- **The three panes fill an 80x24 terminal exactly.** The main pane takes 9 rows, the equalizer 10 and the playlist 5 (`src/ui/layout.rs`). One more row in any pane and the equalizer no longer fits at that size.
- **A filled cell touches its neighbors.** There are no pixels to leave free, so a gap is a blank row or a character that fills part of its cell. A test cannot see two things touch. A picture can.
- **Draw over other things only with `widgets::put` and `widgets::fill`.** A style adds to the attributes of a cell and never removes one, so `buf.set_string` over a bold or reversed cell keeps the bold or the reverse.
- **The `mono` theme has no background colors.** Its body and its displays are both the terminal's own background, and its buttons are reverse video. Anything that shows by a darker background needs a second form there, as the grooves in `src/ui/eq_pane.rs` have. Look at the scenes `theme-mono` and `sheet-seek-mono`.
- **Stay with the kinds of characters already in use**: block elements, box drawing, braille and a few plain shapes. Sextants and octants are missing from many fonts.
- **The mouse is never the only way to do something**, and Shift with the mouse still less. Some terminals keep Shift+drag for themselves, and Windows is reported to drop Shift from mouse events. Whatever can be clicked records its area in the `HitMap` (`src/ui/hit.rs`) while it is drawn.
- **Interface tests compare rows of text at fixed positions.** Moving anything by a row breaks tests in the pane's own file, in `layout.rs` and in `app.rs`. That is expected. Correct each one by hand against a picture, and do not loosen it.
- **Tests never open the sound device or the user's settings.** They use the silent output and temporary folders. A test that needs a real device is marked `#[ignore]`.
- **Tests never reach Spotify, and nothing reaches it before the user asks.** The player and the interface are tested with the scripted backend in `spotify::testing`, the remote control with a scripted `Api`, and the Web API client against a server on the loopback address. The worker thread starts with the first request that needs Spotify (`src/spotify/remote.rs`, `Client::send`); keep it that way.
- **Spotify tracks are not decoded here.** A Spotify device plays them and Ampline controls it, so the engine, the equalizer and the visualizer never see them. The player routes by the kind of the current entry (`Player::remote`), and one playlist never holds both kinds (`Player::one_kind`). The comment at the top of `src/spotify/remote.rs` has the rules for trusting what Spotify reports.
- **The required check on `main` is the job named `CI gate`** in `.github/workflows/ci.yml`. A job added to that file gates nothing until it is in the `needs` list of `CI gate`. Renaming that job, or giving the workflow a path filter, leaves every pull request waiting for a check that never reports.
- **`examples/shot/capture.ps1` opens a window on the user's desktop** for a few seconds. Say so before you run it. `cargo run --example shot` needs no window and is the normal way to look.

## Keys

Every key is a row in one table in `src/ui/keymap.rs`. The comment at the top of that file lists the classic keys a terminal cannot deliver and what stands in for each. The key reference in the program (`F1`) is generated from the table. A new or changed key also needs:

1. its case in `expected()` in that file's tests, which must name every binding;
2. its row in the README under "Keys", which is written by hand and checked by nothing;
3. a row in `docs/COMPROMISES.md` under "Keys", if it is not the classic player's key for that action.

## Before an interface change is done

1. `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
2. You have looked at it. Run `cargo run --example shot -- <part of a scene name>` and read the pictures in `target/shots`: the usual size, a small one (`playing-80x24`, `small-44x12`) and `theme-mono`. A state that no scene shows gets a scene, which is one line in `examples/shot/scenes.rs`.
3. `docs/screenshot.png` is drawn again if the three panes now look different, so that the README never shows a fault that is already fixed. `docs/DEVELOPMENT.md`, "The picture in the README", has the two commands.
4. The README says what the program now does: "The screen", "Menus", "Keys", "Mouse", "Settings".
5. `docs/COMPROMISES.md` has a row for anything that now differs from the classic player.
