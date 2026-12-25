# Ampline

A music player for the terminal, written in Rust on ratatui. Read `PRODUCT.md` before any work on the interface, its wording or its behavior.

## The rule

Winamp 2.x with its default skin is the authority for layout, look, behavior and keys. Before a design choice, find what Winamp did (start in `docs/research/player-behavior.md`) and do that. Differ only where a terminal cannot do it, and record the difference in `docs/COMPROMISES.md` in the same change. "Terminal programs usually do it this way" is not a reason to differ.

Public text (the README, the help, the command line, the interface itself) never says "Winamp", and nothing is copied from it. `PRODUCT.md` has the full set of commitments.

## Working on it

- `cargo build`, `cargo clippy --all-targets -- -D warnings` and `cargo test` must pass.
- Look at a change to the interface before calling it done: `cargo run --example shot` draws scenes of it as pictures in `target/shots`. `docs/DEVELOPMENT.md` describes the tool and the spacing rules the panes follow.
