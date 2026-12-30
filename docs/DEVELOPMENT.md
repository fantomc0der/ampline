# Development

## Build, lint, test

```sh
cargo build
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests need no sound device: they pull audio by hand or use the silent output. `cargo test -- --ignored` also opens the real sound device and plays silence through it.

`rust-toolchain.toml` names the Rust version, and rustup installs it the first time `cargo` runs in the folder. Every pull request runs the three commands on Linux, macOS and Windows with Opus decoding on, once more on Linux as written above, and checks that the oldest supported Rust (`rust-version` in `Cargo.toml`) still compiles the project. `.github/workflows/ci.yml` has the details.

## Seeing the interface

A test can say which character is in which cell, but not whether two things touch, whether a digit is taller than its neighbor, or whether a pane looks right. For that there is a screenshot tool. It runs the program without a terminal, presses keys, and saves what the screen would show as a PNG.

```sh
cargo run --example shot                     # every scene, into target/shots
cargo run --example shot -- seek presets     # the scenes with one of these in their name
cargo run --example shot -- --list           # the names of the scenes
cargo run --example shot -- --help           # the options
```

A full run takes about half a minute, most of it waiting for the visualizer to settle. A filter makes it quick.

### Scenes and sheets

`examples/shot/scenes.rs` holds the scenes. There are two kinds.

- An app scene starts the whole program with a playlist of generated tracks and the silent output, presses the keys it lists, lets it run for a moment and takes the picture. `playing-80x24`, `presets-over-eq` and `menu-main` are app scenes. Use one to check a state that keys can reach: a dialog over the panes, a focused pane, a terminal size.
- A sheet draws panes straight into a buffer, several states to a picture. `sheet-seek` shows the main pane with the seek thumb in six places and every digit in the time, `sheet-digits` every digit at both widths, `sheet-eq` the equalizer thumbs at every height, `sheet-main-short` and `sheet-main-tall` the main pane at six widths. Use one for states that take long to reach in the running program, and to see every case of something at once. The `spotify-` sheets draw the playlists dialog at each stage and a Spotify track playing, from made-up data: no scene signs in to Spotify or sends it anything.

Adding a scene is one line in `all()`: a name, a size and the keys. Add one whenever you fix something that only shows in a state no scene covers.

### How true the pictures are

The tool paints the pictures itself (`examples/shot/raster.rs`), so it is a model of a terminal. It models Windows Terminal with Cascadia Mono: at the default `--px 24` a cell is 14 by 28 pixels, which is that terminal at 12 points on a display scaled to 150%. Text comes from the font. Box-drawing characters and block elements are painted to the edges of the cell with the line weights that terminal uses, so lines meet and blocks tile the way they do there. `--grid` draws the cell edges over the picture, which helps when counting cells.

Other terminals differ: some take those characters from the font, and some leave a gap between rows. A picture that looks right here says the layout is right, not that every terminal draws it the same.

To check the model against the real thing, show a scene in a real terminal:

```sh
cargo run --example shot -- --live sheet-digits            # in this terminal, for four seconds
pwsh examples/shot/capture.ps1 presets-over-eq             # in a new Windows Terminal window, saved as a PNG
```

`capture.ps1` opens a window, takes its picture by asking the window to draw itself (so nothing else on the screen is in it), and writes `target/shots/real-<scene>.png`. The window closes by itself.

### The picture in the README

```sh
cargo run --example shot -- --px 32 --out target/readme readme
cp target/readme/readme.png docs/screenshot.png
```

The README shows it at half its width in pixels.

Draw it again in the same change whenever the three panes look different, so that the README never shows a fault that is already fixed. The scene plays in real time, so two runs differ in the height of a few visualizer bars. That alone is no reason to replace the picture.

## Spacing rules

A terminal cell that is filled is filled to its edges, so two filled cells on neighboring rows touch with nothing between them. A cell also has only two colors, so a gap of a few pixels can only be made with a block character that fills part of the cell. The panes follow these rules, and the tests named here hold them.

- A display (the dark areas), a button and a slider thumb keep a blank row between them, or one of them is drawn in part blocks. `main_pane::tests::nothing_filled_touches_the_row_above_or_below_it` walks every cell of the main pane.
- The seek bar takes two rows. Its groove is a thin line where the rows meet and its thumb is half in each row (`▄` over `▀`), which keeps it clear of the display and sliders above and of the buttons below.
- An equalizer groove starts and ends in the middle of a row, and a thumb stops two eighths of a row short of both ends. A thumb is three cells wide only where every slider has four cells, so that neighbors never touch.
- A readout gets a dark display of its own only where a blank row keeps it off the display above it: the track facts in the tall main pane, the times in a playlist pane of eight rows or more. Elsewhere it is colored text on the body.
- A playlist row ends in a blank cell, as it starts with one, so that a length does not touch the scrollbar.
- A stroke of a time digit that ends without a corner ends in a half line (`╻`, `╹`, `╺`, `╸`). A corner sits in the middle of its cell; a whole line would reach the edge and make that digit taller or wider than the others.
- Anything drawn over something else goes through `widgets::fill` or `widgets::put`. A style only adds to the attributes of a cell, and these two clear what was there first. Without that the bold or reverse video underneath shows through, which is how equalizer thumbs once showed through dialogs. `app::tests::a_dialog_shows_nothing_of_the_panes_under_it` holds this.

## Releasing

A release is a pull request that changes `version` in `Cargo.toml`. Merging it publishes: `.github/workflows/release.yml` builds the downloads, makes the tag `v` plus the version, and creates the release on GitHub. Nobody pushes a tag, and nothing else publishes.

1. On a branch, set the new `version` in `Cargo.toml` and run `cargo build`, which writes it into `Cargo.lock`.
2. In `CHANGELOG.md`, turn "Unreleased" into the section for the release, `## 1.2.3 - 2027-01-31`, and put a new, empty `## Unreleased` above it. That section becomes the release notes, word for word, so write it for the person who downloads.
3. Open the pull request, named "Release 1.2.3". Two things happen on it. `Release plan` in CI fails if the version is not a version, if `Cargo.lock` is out of step, if the changelog has no section for it, or if the tag exists already. And the release workflow runs as a dry run: it builds and checks all five downloads and publishes nothing. The archives can be downloaded from that run for a week.
4. Merge it when the dry run is green. Nothing else holds a red one back: the dry run is not a required check, because it only runs on pull requests that touch the build. The run named "Release" on `main` then publishes when every download is built and checked.

A version with a hyphen, such as `1.3.0-rc.1`, is published as a pre-release and does not become the latest release. Any other version becomes the latest when it is published, so release in order: a fix for an older line, published after a newer release, would take "latest" from it.

### When a release goes wrong

A published release cannot be changed, and its tag and version number cannot be used again, even after the release is deleted. The repository is set up that way so that a download never changes after someone has checked it. So:

- If the run failed before publishing for a passing reason (a runner that died, a network error), use "Re-run failed jobs" on it. Nothing was tagged, so nothing is in the way. After a week the files the earlier jobs built are gone, and it has to be "Re-run all jobs".
- If something has to be fixed first, in the workflow or in the program, merge the fix and then release the next number (`1.2.4`, or `rc.2`), with the changelog section renamed to match. There is no way to publish by hand, on purpose: one way to publish is one thing to keep safe.
- GitHub's "Revert" button on a release pull request does not undo the release, and its pull request fails `Release plan`, as it should: the version it goes back to is published already. Revert the change in the program and release the next number.
- Do not write `[skip ci]` or `[skip actions]` in a pull request's description. The description becomes the commit message on `main`, and those words stop the workflows there, the release among them.

### What the downloads are made of

- Five targets, each built on its own kind of machine: Linux on x86-64 and ARM, macOS on Intel and Apple silicon, Windows on x86-64. The list is the `matrix` of the `build` job, and the `publish` job refuses to publish if one is missing. Removing or adding a target changes both, and the table in the README.
- Opus decoding is on (`--features opus`), because someone who downloads cannot add a feature. CI tests that configuration on all three systems.
- The Linux programs are built inside Debian 12, so they start on any system with glibc 2.35 or newer, which takes in Debian 12 and Ubuntu 22.04. The workflow reads the highest glibc version the program asks for and fails above 2.35, then starts each download in a clean Debian 12 and Ubuntu 22.04. The image is pinned by its digest in the workflow; nothing updates that by itself. Changing it is safe at any time, because rustup inside the image takes the Rust version from `rust-toolchain.toml` whatever the image came with.
- The macOS programs are built for macOS 11 and newer (`MACOSX_DEPLOYMENT_TARGET` in the workflow), and the workflow reads that back from each program.
- The Windows program has the C runtime linked in (`.cargo/config.toml`), so it needs nothing installed.
- Each archive holds the program, `LICENSE` and `THIRD-PARTY-NOTICES.txt`. The notices are written by `.github/scripts/third-party-notices.sh` from the license files of the crates that were compiled in. A few crates publish no license file; the script names them, and stops the build when a new one appears, so that a dependency update which brings one in shows up red.
- Each build runs the whole test suite, optimized as the download is, on the kind of machine the download is for. CI tests an unoptimized build, on three of the five. The tests are the last step, after the archive is made and handed on, because testing builds the program a second time with the test-only crates mixed in, and that one must not be the one that ships.
- `SHA256SUMS` lists the archives, and the release carries an attestation that says which workflow run built each file.

The build job gets a token that can only read, and compiles everything. `Assemble` gets no token and puts together what the release will hold; it runs in a dry run too. The publish job gets the token that can write a release and sign for it, and runs no code from the project or its crates: it only attests and uploads what `Assemble` made, after checking a digest of it that `Assemble` passes along. Keep that split when changing the workflow.

## Dependency updates

Dependabot proposes them (`.github/dependabot.yml`). Two workflows deal with what it proposes, and with what it cannot.

### What merges by itself

`Dependabot Auto-Merge` (`.github/workflows/dependabot-auto-merge.yml`) looks at every open Dependabot pull request when CI or the release dry run finishes on one, after each push to `main`, once a day, and when it is started by hand. It merges one when all of this is true:

- Every commit on it is Dependabot's own, signed by GitHub, or a merge of `main` that GitHub made.
- Every update in it is one Cargo calls compatible: the leftmost part of the version that is not zero stays the same. `1.2.3` to `1.3.0` is compatible. `0.3.4` to `0.4.0` is not, though Dependabot calls it a minor update, and below `0.1` no update is. An update of an indirect crate, for which Dependabot records no kind, is not taken for one either. Actions and the Rust version are held to the same rule.
- The branch holds all of `main`. When it does not, the workflow merges `main` into it and looks again when the checks have run.
- Everything that ran on its last commit has finished and passed. That is more than `main` requires: `CI gate`, and also the release dry run, which builds, packages and tests all five downloads and cannot be a required check.

Every other Dependabot pull request waits for a person, and the log of the run says why. The workflow never turns on GitHub's own auto-merge: that waits for `CI gate` alone, and would merge a crate update before the dry run had finished.

Nobody reads what merges this way. Reading an update before it merged was one of the things that keep a harmful crate out of the downloads, with the lock file and the cooldown: a crate's build script runs while a download is built, and could change it before it is signed. For compatible updates the reading is gone. Three things follow:

- A security update does not wait for the cooldown, and neither does a new Rust version, so either can merge on the day it was published.
- An update can bring indirect crates with it in `Cargo.lock`, new ones or newer versions of old ones. The pull request does not name them, the rule does not look at them, and the cooldown does not hold them.
- To read one first, turn it into a draft, which the workflow leaves alone. `gh workflow disable dependabot-auto-merge.yml` stops all of it.

### Alerts that Dependabot does not fix

`Dependency Maintenance` (`.github/workflows/dependabot-fix.yml`) runs every Thursday. When a Dependabot alert is open, and no Dependabot pull request from the last day may still be on its way in, Claude makes the smallest change to `Cargo.toml` and `Cargo.lock` that resolves it and runs the checks CI runs. The workflow then opens one pull request, "Resolve open Dependabot alerts", from a branch that starts with `dependency-maintenance/scheduled-`. Nothing merges that pull request. It waits for you, and the other workflow keeps it up to date with `main` in the meantime. Outdated crates with no alert are not its business.

A red run means something is waiting for a person, and its log says what: a maintenance pull request nobody has merged or closed for six days, alerts for which nothing was changed (most often because an open Dependabot pull request already fixes them and waits to be merged), or a change that touched more than the two files, or the `version`, which is then not pushed at all.

### Before changing either workflow

- `Dependency Maintenance` has three jobs for the reason the release has: the job that builds every crate must not hold a token that can push. `Fix` builds, with a token that can only read. `Open the pull request` holds `PR_AUTOMATION_PAT`, runs nothing from the project, and checks the change before it pushes. It refuses a change to a workflow in particular, because a workflow changed on a branch of this repository runs with the repository's secrets as soon as the pull request opens.
- Claude runs as the command line program, installed at the version `CLAUDE_CODE_VERSION` names in that workflow. Nothing updates that number by itself. It logs in with the secret `CLAUDE_CODE_OAUTH_TOKEN`, a token for a Claude subscription made by `claude setup-token`, so a run counts against the usage limits of that plan, and it runs in safe mode because bare mode does not read that token. The step leans on that version in three ways: what its safe mode leaves out of a session, the permission rules, and the last line it prints, which the step reads to see whether the run ended in an error. Check all three when you change the number. The log of a run has every event, and its last line lists what Claude was denied.
- Three things are written in two places and change together: the branch prefix (`MAINTENANCE_PREFIX` in both workflows), the `paths` of `release.yml` (`RELEASE_PATHS` in the sweep, which is how it knows to wait for a dry run that has not started), and the names `CI`, `Release` and `CI gate`.
- The sweep runs on `workflow_run`, `push` and `schedule`, which only ever use the copy of the workflow on `main`. Do not move it to a pull request trigger: a run that Dependabot starts gets no secrets, and GitHub blocks `pull_request_target` in public repositories unless a setting allows it.
- A change to the sweep can be tried from its branch without changing anything: `gh workflow run dependabot-auto-merge.yml --ref <branch> -f dry_run=true`. A workflow that is not on `main` yet cannot be started at all, so its steps are tested by running their scripts against a stand-in for `gh`.
- GitHub switches off the scheduled workflows of a public repository after 60 days without activity. `gh workflow enable <file>` switches one back on.
