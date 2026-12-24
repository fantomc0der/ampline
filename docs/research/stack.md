# Stack research: terminal Winamp-style player

Researched 2026-12-24. Versions and dates come from the crates.io, Go module proxy, PyPI, npm and NuGet APIs on that date. Items marked **[measured]** were confirmed by compiling and running a throwaway Rust program on this machine. Items marked **[source]** were read in the published crate source, changelog, README or issue tracker. Items marked **[judgement]** are engineering opinion or general knowledge that was not separately verified.

## Recommendation

**Rust, with ratatui + crossterm for the UI, symphonia for decoding, cpal for output, rubato for resampling, lofty for tags, biquad for the EQ and realfft for the spectrum.** Use cpal directly and skip rodio.

It is the only candidate that meets every hard requirement without a significant workaround: one native binary, maintained decoders for every required format, direct access to PCM, and a cell-buffer TUI with a built-in headless backend. All the core crates compiled together here in about 31 seconds (release build) and produced a 7.3 MiB executable **[measured]**.

## Development machine

| Tool | Version |
|---|---|
| Go | 1.27.4 windows/amd64 (`CGO_ENABLED=0`) |
| cargo / rustc | 1.99.1 / 1.99.1 |
| Node.js | 22.23.5 |
| Python | 3.15.2 |
| .NET SDK | 11.0.100 |
| Rust host | `stable-x86_64-pc-windows-msvc` (only installed toolchain and target) |
| MSVC | Visual Studio 18 Community (18.12), VC tools 14.52.37025 |

`link.exe`, `cl.exe`, `gcc`, `clang`, `cmake`, `pkg-config` and `nasm` are **not on PATH**. This does not matter for Rust, because cargo and the `cc` crate locate Visual Studio themselves. Crates that compile C were confirmed to build from a normal shell: `aws-lc-sys` (TLS for `ureq`) and `opusic-sys` (libopus, which uses the CMake bundled with Visual Studio) **[measured]**. By contrast, cgo is effectively unavailable, since it needs gcc or clang on PATH.

## Comparison

| | Rust | Go | Python | .NET | Node |
|---|---|---|---|---|---|
| TUI | ratatui 0.30.2 (2026-06-19), crossterm 0.29.0 (2025-04-05) | bubbletea v2.4.1 (2026-12-16), lipgloss v2.1.1, tview v0.42.0 (2025-08-27) | Textual 8.2.8 (2026-06-30) | Terminal.Gui 2.6.0 stable, Spectre.Console 0.57.2 stable | Ink 8.0.0 (2026-10-03); blessed 0.1.81 (2015) |
| Audio out | cpal 0.18.2 (2026-08-16) | oto v3.5.1 (2026-09-12), beep v2.1.1 (2025-01-05) | miniaudio 1.73 (2026-11-10), sounddevice 0.5.6 | NAudio 3.4.0 (2026-12-17) | node-web-audio-api 2.3.0 (2026-11-23), speaker 0.5.5 (2024) |
| MP3/FLAC/Vorbis/WAV | Yes, one library | Yes, but the MP3 decoder is archived | Yes | Yes, via Media Foundation or libsndfile | Yes |
| AAC/M4A | Yes (AAC-LC) | Not in beep | Not established | Windows only via Media Foundation | Not established |
| Opus | Demux built in, decoder is an add-on crate | Not in beep | Not established | Yes, via libsndfile | Not established |
| Tags | lofty 0.26.0 (2026-12-05) | go.senan.xyz/taglib v0.15.1; dhowden/tag untouched since 2024-04 | mutagen 1.48.1 | z440.atl.core 8.1.0 | music-metadata 13.7.0 |
| Single binary | Yes | Yes | Needs a bundler | Self-contained or AOT, plus native libraries | Needs a bundler and native addon |
| Headless UI tests | `TestBackend` | teatest (`charmbracelet/x/exp`) | Excellent (headless mode, snapshots) | Possible | Possible |

### Why not the others

- **Go is the runner-up.** The TUI libraries are excellent and oto needs no cgo on Windows, macOS or Linux **[source]**. The audio side is the problem. beep decodes MP3 with `hajimehoshi/go-mp3`, whose repository is archived and last pushed in 2023; beep tracks this as open issue [#43](https://github.com/gopxl/beep/issues/43), and [#84](https://github.com/gopxl/beep/issues/84) reports that MPEG version 2 files are rejected. beep itself was last pushed in July 2025. AAC would need another library, probably via cgo. oto allows only one context per program and [device selection is an open request](https://github.com/ebitengine/oto/issues/54). We would end up owning decoder problems.
- **Python** has the best UI test tooling, and miniaudio ships cp315 Windows wheels. It fails the preference for a single binary with no runtime, and doing per-sample DSP in or near an audio callback under a garbage-collected interpreter means pushing everything into NumPy **[judgement]**.
- **.NET** is stronger than its reputation: NAudio 3 has a cross-platform, Native AOT compatible core **[source]**. It is ruled out by output support: the README states there is no macOS (CoreAudio) backend yet. In addition, cross-platform FLAC/Vorbis/Opus/MP3 depends on the native libsndfile library. Terminal.Gui v2 has good mouse and truecolor support. Spectre.Console targets rich output rather than interactive mouse-driven panes **[judgement]**.
- **Node** has no strong case. blessed is abandoned, Ink has no built-in mouse handling (its documentation describes enabling and hit-testing mouse reports yourself), and the best audio option, node-web-audio-api, is itself a binding to a Rust implementation.

### rodio or cpal directly?

rodio 0.23.0 (2026-10-11) is maintained and would give the fastest first sound. Go direct for these reasons:

- rodio 0.23.0 still depends on symphonia `^0.5.5`, so it misses symphonia 0.6 **[source]**.
- We need exact control of the points rodio abstracts away: what is audible now, post-EQ sample taps, seek pre-roll and track boundaries.
- The engine we need is small: one callback, one ring buffer, one decoder thread.

## Crates and features

```toml
[dependencies]
ratatui = "0.30.2"          # defaults: crossterm backend, layout cache, all widgets
cpal = "0.18.2"             # no features needed on Windows
symphonia = { version = "0.6.1", default-features = false, features = [
  "opt-simd", "mp3", "mp2", "flac", "ogg", "vorbis", "wav", "pcm", "adpcm",
  "aac", "isomp4", "alac", "aiff", "id3v1", "id3v2", "ape",
] }
symphonia-adapter-libopus = "0.3.0"   # Opus; put behind a cargo feature, compiles C
rubato = "5.1.1"
audioadapter-buffers = "5.2.0"        # buffer adapters rubato's API requires
realfft = "3.5.1"
biquad = "0.6.0"
lofty = "0.26.0"
rtrb = "0.4.1"                        # lock-free single producer, single consumer ring
walkdir = "3.1.1"
directories = "6.0.0"
ureq = "3.6.0"                        # optional, internet radio
icy-metadata = "0.6.1"                # optional, ICY titles (not tested here)

[dev-dependencies]
insta = "1.49.0"
```

Notes:

- **Highest MSRV in this set is 1.89** (lofty and the libopus adapter). The installed 1.99.1 is fine.
- **crossterm**: use the re-export `ratatui::crossterm` instead of a separate dependency. Two crossterm versions in one tree produce incompatible event types. crossterm's last release is April 2025, but its repository was active on the day of this research.
- **symphonia defaults omit MP3, AAC, MP4, ALAC and AIFF**, so the feature list above matters.
- **Opus**: symphonia's Ogg reader demuxes Opus but has no decoder **[measured]**. `symphonia-adapter-libopus` plugs in through a custom `CodecRegistry` and trimmed the encoder delay correctly (68,546 frames, matching the FLAC version of the same clip) **[measured]**. The pure-Rust `opus-decoder` 0.1.1 also decoded the file, but it takes raw packets so you must apply `trim_start` and `trim_end` yourself, and it has had only two releases, both on one day. Prefer the adapter; keep `opus-decoder` as the fallback if a C-free build becomes important.
- **HE-AAC**: symphonia decodes AAC-LC only. `symphonia-adapter-fdk-aac` 0.2.0 covers HE-AAC, which some radio streams use; check the FDK licence before shipping it.
- **spectrum-analyzer** 2.0.0 is maintained, but we want custom log-spaced bars with Winamp-style falloff, so realfft plus about 40 lines of our own code is simpler **[judgement]**.
- **rtrb**: 0.4.1 is the current stable. crates.io reports 0.3.6 as "newest" only because a backport was published the same day.
- **Playlists**: the `m3u` crate dates from 2017. Write the small M3U and PLS parsers ourselves.
- **Licences**: symphonia is MPL-2.0 (file-level copyleft, fine as a dependency), cpal is Apache-2.0, and the rest are MIT or MIT/Apache-2.0.
- **Linux builds** need the ALSA development headers (`libasound2-dev` or the distribution's equivalent) **[judgement]**.

## Architecture

```text
UI thread  --Command (mpsc)-->  Engine/decoder thread  --Block (rtrb)-->  cpal callback
   ^                                   |                                     |
   |<------- Event (mpsc) -------------+                                     |
   |<------- atomics: audible track, position, epoch, xruns -----------------+
   |<------- visualizer samples (rtrb, dropped when full) -------------------+
UI thread --atomics / EQ coefficients (rtrb)--> cpal callback
Library worker threads --tags and durations (mpsc)--> UI thread
```

### Threads

1. **UI thread** (main): reads input, updates state, draws at about 30 fps. It never decodes or touches files.
2. **Engine thread**: owns the symphonia reader, decoder, resampler and the cpal `Stream`. It decodes, converts to stereo f32, resamples to the device rate and pushes blocks. When the ring is full it waits on the command channel with a timeout of 5 to 10 ms, so commands stay responsive.
3. **cpal callback** (created by cpal): pops blocks, applies preamp, EQ, balance and volume, writes output, copies samples to the visualizer ring. No allocation, locks, file access or logging.
4. **Library workers**: read tags with lofty and stream results back, so a large playlist appears immediately and fills in.

No async runtime is needed.

### The block ring

Send fixed-size blocks instead of bare samples. This one choice solves seek flushing, position and track-end detection together:

```rust
#[derive(Clone, Copy)]
struct Block {
    epoch: u32,        // bumped on every seek, stop or manual track change
    track: u32,        // playlist entry instance
    start_frame: u64,  // position in the track, at the device rate
    len: u16,          // valid frames, may be short at a boundary
    last: bool,        // final block of this track
    data: [[f32; 2]; 256],
}
```

At 48 kHz a ring of 64 blocks holds about 340 ms. Raise it if xruns appear.

### DSP placement

Run the DSP **in the callback**, after the ring. If EQ ran in the decoder thread, slider changes would be heard only after the buffered audio had played. Ten biquads on two channels is a trivial load. Order: preamp, EQ, balance, volume, then a soft clip or clamp.

- Compute coefficients on the UI or engine thread and pass finished sets to the callback through a small ring. Pass scalar volume, balance and preamp values as `AtomicU32` holding `f32::to_bits`.
- Use `biquad::Type::PeakingEQ(db)`. Gain at the centre frequency was exact: 12.00 dB for a 12 dB setting **[measured]**.
- Prefer `DirectForm1`: the crate documentation says it is better for filters retuned while running, while `DirectForm2Transposed` suits static filters. Call `update_coefficients`, which keeps filter state.
- Ramp gain changes over about 5 to 10 ms to avoid clicks. Do the same for pause, stop and seek.
- **Classic Winamp bands** are 60, 170, 310, 600, 1k, 3k, 6k, 12k, 14k and 16k Hz, with a range of plus or minus 12 dB **[judgement]**. Spacing is uneven, so choose Q per band rather than one constant.
- `Coefficients::from_params` returns an error when the frequency reaches Nyquist: 16 kHz at a 32 kHz sample rate failed **[measured]**. Bypass such a band; do not unwrap.

### Visualizer tap

The callback pushes post-DSP frames to a second rtrb ring and silently drops them when it is full. On each redraw the UI drains the ring into a rolling window (2048 frames is a good start), applies a Hann window, runs realfft, and groups bins into log-spaced bars with fast attack and slow falloff. The oscilloscope reads the same window. Samples are tapped slightly before they are audible (device buffering), which is not noticeable at 30 fps **[judgement]**.

### Pause, seek and track end

- **Pause**: keep the stream running and output silence. This avoids start and stop differences between backends. The callback must still discard stale blocks while paused, otherwise a seek during pause can block on a full ring.
- **Seek**: the engine increments the shared epoch, seeks and resets the decoder and resampler, then pushes blocks with the new epoch. The callback drops any block whose epoch is not current. While a slider is dragged, update only the displayed time and seek on release, or coalesce to the latest target.
- **Position**: the callback publishes `start_frame + frames consumed`. Never derive position from the decoder, which runs ahead by the ring length.
- **Track end**: the engine sees `Ok(None)` from `next_packet`, marks the last block and immediately opens the next track into the same ring. The UI changes the current track only when the callback reports the new track id as audible. For the final track, playback ends when the `last` block has been consumed.
- **Gapless**: symphonia trims encoder delay and padding by default (`AudioDecoderOptions::gapless` is true). Its README lists gapless support for MP3, FLAC, Vorbis and WAV, and none for MP4/AAC, where a small gap remains.

## Pitfalls

### Seeking: three findings that will bite

1. **Decoded audio is wrong just after an MP3 or AAC seek unless you pre-roll [measured].** MP3 and AAC frames depend on earlier frames. Comparing post-seek output with a straight decode at 39 positions per file:

   | File | No pre-roll | 1152 frames | 2304 frames |
   |---|---|---|---|
   | MP3 256k CBR | 9 of 39 wrong | 0 | 0 |
   | MP3 62k | 35 of 39 wrong | 7 | 0 |
   | AAC in M4A | 36 of 39 wrong | 0 | 0 |
   | FLAC, Vorbis | 0 | 0 | 0 |

   Seek to `target - 4608` frames (clamped to 0), call `decoder.reset()`, decode, and discard output until the target using `packet.pts`.

2. **Use `SeekMode::Accurate` for MP3, not `Coarse` [measured].** Coarse estimates the byte position from the average bitrate, then labels it with the timestamp it assumed. On the CBR file every one of 39 coarse seeks landed on the wrong audio, and pre-roll did not help. Accurate mode walks frame headers from the start, yet took only 19 ms to reach 90% of a 68 minute, 131 MB file (warm file cache; slow network drives will be worse).

3. **Do not reuse a reader after end of file.** Seeking to 0 after EOF on an M4A reported success and then failed with `isomp4: no atom pending read` **[measured]**. The same class of bug is open for some FLAC files ([#564](https://github.com/pdeljanov/Symphonia/issues/564)). For repeat, or seeking back after the end, reopen the file.

### Other symphonia notes

- 0.6 changed the API substantially, and most examples online target 0.5. In 0.6 `next_packet()` returns `Result<Option<Packet>>`, `probe()` returns the reader directly, and `make_audio_decoder` replaces `make`. Follow the examples shipped in the 0.6.1 crate.
- Use `packet.pts`, never `dts`: Ogg packets always report a `dts` of 0 ([#572](https://github.com/pdeljanov/Symphonia/issues/572)). The first `pts` can be negative because of encoder delay (-1105 for a LAME MP3) **[measured]**.
- Skip packets that return `Error::DecodeError` and continue; treat other errors as end of track. Cap consecutive failures so a corrupt file cannot spin.
- MP3 files without a Xing or VBRI header get an estimated duration, which can be wrong for VBR.
- Maintenance depends heavily on one author, who has a long-standing [call for co-maintainers](https://github.com/pdeljanov/Symphonia/issues/203). The project is active (pushed 2026-12-05), so this is a watch item and not a blocker.

### Sample rates and WASAPI

- Open the stream at the device's default config and resample in the engine thread. cpal 0.18 prefers 48 kHz by default, so 44.1 kHz music will normally need resampling.
- On Windows, cpal always uses shared mode and asks WASAPI to convert automatically, so a 44.1 kHz stream opened successfully on this 48 kHz device **[measured]**. Do not rely on it: other backends do not promise the same, and reopening the stream per track would break gapless playback. There is no exclusive mode in cpal's WASAPI backend, so bit-perfect output is out of scope.
- Use `rubato::Fft` with `FixedSync::Input`. For 44.1 to 48 kHz with 1024-frame chunks it reports a delay of 160 output frames **[measured]**; drop those at the start and flush the tail at the end. Keep one resampler across consecutive tracks of the same rate, and bypass it when rates match.
- Callback sizes vary: 480 to 1056 frames were seen on one stream **[measured]**. Never assume a fixed size.
- Handle non-f32 devices. cpal 0.18 can return I32 or I24 as the default format.
- Call `stream.play()` explicitly, and pass `StreamConfig` by value (both changed in 0.18).
- Handle errors by `ErrorKind`. Count `Xrun`, rebuild the stream on `DeviceNotAvailable` and `StreamInvalidated`, and note that WASAPI default streams reroute when the default device changes.
- Make every cpal call from one long-lived thread. Issue [#1302](https://github.com/RustAudio/cpal/issues/1302) describes an access violation when the thread that first touched cpal exits and others keep using it. This is most likely to appear in parallel tests.

### Terminal and Windows

- ratatui's `init()` does not enable mouse capture. Send `EnableMouseCapture` after init and `DisableMouseCapture` on exit **and in the panic hook**, or a crash leaves the shell receiving mouse input. ratatui installs its own panic hook in `init()`, so add ours afterwards and chain to it.
- Windows reports key press and release events. Act on `Press` and `Repeat` only, otherwise every key fires twice.
- Mouse capture disables the terminal's own text selection. In Windows Terminal, Shift plus drag still selects **[judgement]**. Offer a `--no-mouse` option.
- Shift is reportedly not delivered with mouse events on Windows 11 (crossterm [#986](https://github.com/crossterm-rs/crossterm/issues/986)), and horizontal scrolling is unsupported ([#466](https://github.com/crossterm-rs/crossterm/issues/466)). Do not make Shift-click the only way to do something.
- `poll(Duration::ZERO)` can return false while events are still queued ([#1183](https://github.com/crossterm-rs/crossterm/issues/1183)). Poll with the time left until the next frame, then drain and coalesce drag and resize events before drawing once.
- Wrap each draw in `BeginSynchronizedUpdate` and `EndSynchronizedUpdate` to reduce tearing. ratatui does not do this itself **[source]**, and it already sends only changed cells.
- Do not use `window_size()` for pixel dimensions; it can report 0 by 0 on Windows Terminal ([#1021](https://github.com/crossterm-rs/crossterm/issues/1021)).
- Stick to block elements (`▁` to `█`, `▀`), box drawing and braille. Avoid sextant and octant symbols, which many fonts lack.
- On resize, recompute the layout every frame and handle very small sizes explicitly. Store each widget's `Rect` during draw and use it for mouse hit-testing. A drag must remember which slider it started on, because the pointer will leave the widget.

### Internet radio

Not tested here. The plan is a network thread using `ureq` that removes ICY metadata and feeds a bounded buffer, exposed to symphonia through a non-seekable source (`ReadOnlySource`). Expect no duration and no seeking, handle reconnects, and set a `Hint` from `Content-Type`. Some old SHOUTcast servers answer `ICY 200 OK` instead of an HTTP status line, which standard HTTP clients are likely to reject **[judgement]**. `stream-download` 0.25.2 is an alternative with a higher MSRV of 1.95.

## Testing without a sound device

- **Separate the render function from cpal.** Put all callback logic in `Renderer::render(&mut self, out: &mut [f32])`; the cpal closure only calls it. Tests call it directly with varying buffer lengths.
- **Hide output behind a trait** with a cpal implementation and a null implementation. The null one calls `render` from a timer thread, which also lets the app run on machines without audio (`--null-audio`) and in CI. Tests can pull as fast as they like instead of waiting in real time.
- **DSP**: feed sine waves and assert gain in dB per band, that a flat EQ leaves samples unchanged, that balance and volume behave, and that extreme settings never give NaN or exceed the clamp.
- **Decode and seek**: generate WAV fixtures in code with a frame counter or a sweep, so the right sample at any position is known. Keep a few tiny MP3, FLAC, Ogg and M4A fixtures, and compare post-seek output with a straight decode, as was done for the table above. Allow a tolerance of about 1e-4 for lossy formats.
- **Engine**: assert that no stale-epoch audio is heard after a seek, that seeking while paused works, that track changes are reported in order, and that the total frames across two gapless tracks equal the sum.
- **Visualizer**: a 1 kHz sine must peak in the correct bar.
- **UI**: draw to `Terminal::new(TestBackend::new(w, h))` and check with `assert_buffer_lines` (confirmed working **[measured]**) or an `insta` snapshot. Text snapshots do not capture colour, so assert `buffer[(x, y)].fg` separately where colour matters. Drive input by passing synthetic `KeyEvent` and `MouseEvent` values to the same handler the real loop uses, and inject the clock so animation is deterministic.
- **Hardware tests**: mark any test that opens a real device `#[ignore]`.

## Performance reference

Measured on this machine, release build, warm file cache:

| Operation | Result |
|---|---|
| Decode a 205 s MP3 at 256 kbps | 130 ms (about 1,580 times real time) |
| Read tags and duration with lofty | 0.07 to 0.26 ms per file |
| Accurate MP3 seek, 205 s file | 1.1 ms or less |
| Accurate MP3 seek to 90% of a 68 minute file | 19 ms |

Debug builds of DSP and decoding are much slower. Set `[profile.dev.package."*"] opt-level = 3` so dependencies are optimized during development **[judgement]**.

## Not verified

- Building or running on macOS and Linux.
- Mouse behaviour in a live Windows Terminal session (assessed from source and issues only).
- Internet radio, and HE-AAC through the FDK adapter.
- Audible output. The device test played only silence and confirmed that the stream opened and callbacks ran.

## Sources

- [symphonia](https://github.com/pdeljanov/Symphonia), [cpal changelog](https://github.com/RustAudio/cpal/blob/v0.18.2/CHANGELOG.md) and [upgrade guide](https://github.com/RustAudio/cpal/blob/v0.18.2/UPGRADING.md), [rodio changelog](https://github.com/RustAudio/rodio/blob/master/CHANGELOG.md)
- [ratatui](https://github.com/ratatui/ratatui), [crossterm](https://github.com/crossterm-rs/crossterm), [rubato](https://docs.rs/rubato/5.1.1), [biquad](https://docs.rs/biquad/0.6.0), [lofty](https://docs.rs/lofty/0.26.0), [symphonia-adapter-libopus](https://github.com/aschey/symphonia-adapters)
- [beep](https://github.com/gopxl/beep), [oto](https://github.com/ebitengine/oto), [go-mp3](https://github.com/hajimehoshi/go-mp3), [bubbletea](https://github.com/charmbracelet/bubbletea)
- [Textual testing guide](https://github.com/Textualize/textual/blob/main/docs/guide/testing.md), [NAudio](https://github.com/naudio/NAudio), [Terminal.Gui](https://github.com/tui-cs/Terminal.Gui), [Ink](https://github.com/vadimdemedes/ink), [node-web-audio-api](https://github.com/ircam-ismm/node-web-audio-api)
