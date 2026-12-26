# Classic Winamp behavior reference

Functional reference for building an original terminal player that feels familiar to Winamp users. It covers the 2.x era, plus 5.x where the classic behavior carried on. It records behavior only: no artwork, skin data, or copied text.

## How to read this

Each fact carries a tag where its origin matters:

- **[official]** Nullsoft material: release notes, archived help pages, the 2.78 program's tooltips, or the plugin SDK as quoted by secondary sources.
- **[webamp]** Observed in the source of Webamp, an MIT-licensed browser reimplementation of Winamp 2.9. Strong evidence, but Webamp has known gaps and simplifications.
- **[community]** Third-party shortcut lists, wikis, or forum posts.
- **[unverified]** No adequate source found. Usually from general recollection of the program. Treat as a design suggestion, not a fact.
- **Recommendation** is our advice for the terminal player, not a claim about Winamp.

Clean-room note: Winamp's source was briefly published in 2024 under a restrictive license and then withdrawn. Mirrors turn up in search results. They were deliberately not opened for this research, and implementers should avoid them too.

## 1. Main window

### Controls and readouts

| Element | Behavior |
|---|---|
| Transport buttons | Left to right: Previous, Play, Pause, Stop, Next, then a slightly separate Eject, which opens files. [webamp] |
| Seek bar | Horizontal slider under the readouts. Dragging shows the target in the title area as target time, total time, and percent. The seek happens on release, not during the drag. [webamp] |
| Volume | Horizontal slider, 0 to 100% on screen, 0 to 255 internally [official]. The fresh-install default is 200 of 255, about 78% [webamp]. While dragging, the title area shows the volume percent. |
| Balance | Horizontal slider from 100% left to 100% right that snaps to center. Webamp snaps any value under 25%; the original's exact threshold is unverified. While dragging, the title area shows percent and side, or "Center". |
| Time display | Large MM:SS digits. Clicking toggles elapsed and remaining; remaining has a leading minus sign. [webamp] |
| Song title | Scrolling text in the form `N. Artist - Title (M:SS)`, where N is the playlist position. [webamp] |
| kbps and kHz | Numeric readouts, for example 128 and 44. Mixed-bitrate MP3s show the average bitrate (since 1.91). [official] |
| Mono / stereo | Two labels, with the active one lit. [webamp] |
| Status indicator | Small play, pause, or stop symbol beside the time, plus a separate "working" state while buffering. [webamp] |
| Shuffle, Repeat | Two latching toggles at the lower right. [webamp] |
| EQ, PL | Two latching toggles that show or hide the equalizer and playlist windows. [webamp] |
| Visualizer | Small spectrum or oscilloscope area below the time (section 5). |
| Clutterbar | Five small vertical letters: O options menu, A always on top, I file info, D double size, V visualization menu. It can be hidden. [official for functions and order] |
| Title bar | Menu button on the left; minimize, windowshade, and close on the right. Double-clicking the bar toggles windowshade. [webamp] |

### Title marquee details [webamp]

- The visible area is about 31 characters. Shorter titles do not scroll.
- Longer titles loop with a `***` separator, padded by two spaces on each side.
- It moves one character about every 220 ms.
- The user can drag it by hand. Automatic scrolling resumes about 1 second after release.
- It doubles as the status line: volume, balance, seek target, EQ band changes, and control hints temporarily replace the title. This is a signature behavior and maps very well to a terminal.

### Windowshade mode

Collapses a window to a title-bar-height strip.

- Main: shows a mini time display, a small visualizer, a mini seek slider, and transport buttons. Seeking in this mode dates to 1.666, and the mini visualizer became a spectrum analyzer in 2.7. [official]
- Playlist: shows the current title and its length, or a "no file" placeholder. Up/Down and the mouse wheel work there (since 2.01). [official]
- Equalizer: added in 2.20; carries small volume and balance sliders. The slider detail is [webamp].

## 2. Transport behavior

| Action | Behavior | Source |
|---|---|---|
| Play | Starts when stopped, resumes when paused, restarts the track when already playing. With an empty playlist it opens the file dialog. | [community] for the three states, [webamp] for the empty list |
| Pause | Toggles pause and resume. | [community] |
| Pause while stopped | Starts playback in Webamp. Original behavior unverified. | [webamp] |
| Previous | **Always goes to the previous track, even mid-track.** Release 1.69 explicitly reverted to this. There is no "restart if more than 3 seconds in" rule. To restart, press Play. | [official] |
| Next / Previous while stopped | Changes the selected track without starting playback. | [webamp] |
| Stop | Stops at once and returns the position to the start. The track stays current. | [webamp]; the reset is standard behavior |
| Stop with fadeout | Shift+V. Fades, then stops. Fade duration unverified. | [official] for the key |
| Stop after current | Ctrl+V. Finishes the current track, then stops. Also on the Stop button's right-click menu. | [community] |
| Eject / Open | Replaces the playlist with the chosen files and plays. | [webamp] |

Whether "stop after current" is one-shot, and whether the pointer then moves to the next track, are unverified. **Recommendation:** make it one-shot, show an indicator while armed, and leave the pointer on the finished track.

### End of playlist and repeat

- Repeat off: playback stops after the last track. Next on the last track also stops. [webamp]
- Repeat on: wraps to the first track. Next and Previous wrap in both directions. [webamp]
- Previous on the first track with repeat off: Webamp stops playback. The original's behavior is unverified. **Recommendation:** restart the first track, which is friendlier.
- "Manual playlist advance" (called "no playlist advance" in 2.03) plays one track and stops. Combined with repeat, it loops the current track, which is how classic Winamp does repeat-one. [official]
- 5.x added Shift+R for that option, and the 5.x modern skin has a three-state repeat button: off, all, track. [official]

### Shuffle

- Shuffle uses a **shuffled order table**, not a random pick each time. The table is walked through, and it mutates each time it cycles. [official: 2.71 and 2.77 notes]
- The "shuffle morph rate" slider (2.77 and later) controls how much the order changes per cycle. [official]
- Adding or removing tracks does not rebuild the table; entries are worked in at random positions (2.71). [official]
- So every track should play once before any repeats. That is an inference from the table design. Users of older versions complained about repeats, and 2.76 shipped a shuffle fix.
- Shuffle does not reorder the visible playlist. "Randomize list" is the separate command that does.
- Previous in shuffle: no source found, unverified. Stepping back through the table would return the previously played track.
- End of the table with repeat off: unverified.
- Webamp picks a random track every time and says in a code comment that this is wrong. Do not copy it.

**Recommendation:** build a permutation with the current track first, walk it forward for Next and backward for Previous, stop at the end with repeat off, and reshuffle at the end with repeat on (avoiding an immediate repeat of the last track). Insert new tracks at random positions in the unplayed part.

### Step sizes

| Control | Step | Source |
|---|---|---|
| Left / Right | 5 seconds | [webamp], [community] |
| Up / Down | "A little" per press in the SDK; 1 percentage point in Webamp | Exact original step unverified |
| Mouse wheel | Changes volume; seeks if the wheel button is held (since 1.92) | [official] |
| Numpad 1 / 3 | 10 tracks back / forward | [webamp], [community] |

**Recommendation:** 1% per press is slow in terminals without fast key repeat. Consider 2%, or make it configurable.

## 3. Playlist editor

### Layout

- One row per track: `N. Title` on the left and `M:SS` on the right. There are no other columns; everything else comes from the title format string.
- Track numbers are on by default and can be hidden. [official]
- The playing track uses a distinct text color; selected rows use a distinct background. The two are independent. [webamp]
- The bottom bar holds the menus Add, Rem, Sel, Misc, and List Opts, plus mini transport buttons, a mini time display, and the total time readout.
- Time readout: `selected/total`. Since 1.69 it shows hours when needed and a question mark when some lengths are unknown. [official for the notation, webamp for the order]
- The font size is adjustable (default 10 px) and the window is resizable.

### Scrollbar [webamp]

- A vertical bar at the right of the track list, with a handle of one fixed size (18 px in Webamp) whatever the length of the list. It does nothing while every track is visible.
- A press on the handle holds it at the point pressed. A press on the bar above or below the handle centers the handle on the pointer and holds it from there. It does not page by a screen, as a system scrollbar does.
- While the button is held the handle follows the pointer up and down, also when the pointer leaves the bar sideways, and stops at both ends. The list scrolls as the handle moves, not on release.
- The handle's place is the scroll position as a share of the whole way: the top is the first track, the bottom the last screenful.
- Source: `VerticalSlider.tsx` and `PlaylistWindow/PlaylistScrollBar.tsx` in Webamp's `master` branch, read in December 2026.

### Selection model [webamp unless noted]

- Click selects one row. Ctrl+click toggles a row. Shift+click selects a range from the last clicked row.
- A Ctrl+click that deselects a row still moves the range anchor there, matching Winamp 2.
- Double-click plays that track immediately. Enter plays the first selected track. [official for Enter, 1.40 notes]
- Dragging any selected row moves the whole selection. It keeps its relative spacing and stops at either end of the list. Alt+Up / Alt+Down do the same by keyboard. [community for the keys]

### Menus [official unless noted]

| Menu | Entry | Effect |
|---|---|---|
| Add | File | Append chosen files. |
| | Directory | Append a folder. Recursion is optional since 2.20. |
| | Location (URL) | Append an internet address or stream. `http://` is assumed if left out. |
| Remove | Selected | Remove selected entries. |
| | Crop | Keep only selected entries. |
| | Clear | Remove everything. Webamp also stops playback. |
| | Dead files | Remove entries whose file is missing. |
| | Physically remove selected | Delete the files from disk, with confirmation. |
| | Duplicates | Remove repeated entries. Documented for later 5.x; not found in the 2003 help. |
| Select | All / None / Invert | As named. |
| Misc | File info | Show or edit the tags of the selected track. |
| | Playlist entry | Edit the path of the selected entry. |
| | Sort by title | Alphabetical by displayed title. |
| | Sort by filename | By file name only. |
| | Sort by path and filename | By folder, then name. |
| | Reverse / Randomize | Reorder the visible list permanently. |
| | Generate HTML playlist | Export a printable listing. |
| | Read extended info on selection | Reload tags for selected tracks. |
| List | New | Clear the list. |
| | Load / Save | Open or save M3U or PLS. |

Loading several files can sort them by name first; this is an option. [official]

### Jump to file

- Opened with J, or F3 in later 5.x help. [official]
- Starts by listing the whole playlist and filters live as the user types. [official]
- 5.x matches against artist, title, and containing folder by default, using the displayed title string. [official]
- Enter or double-click plays the highlighted match by default. In 5.x either can be set to enqueue or to move the track after the current one. [official]
- 5.x sorts results alphabetically by default, with an option to keep playlist order. [official]
- Matching several space-separated words in any order: widely remembered, unverified here. **Recommendation:** implement it (every word must match, case-insensitive), and keep playlist order.
- "Jump to time" (Ctrl+J) is a separate small dialog. [community]

### Queue (5.x, via the bundled Jump To File Extra plugin) [official]

Not part of 2.x, but many users expect it.

- Q or Alt+click enqueues the selection to play next. Doing it again on a queued track can remove it (an option).
- Queued rows can show their queue position and a highlight color.
- The queue manager can remove, move up, move down, and clear entries. It opens with Alt+Q where enabled.
- "Move after current" is an alternative that physically reorders the playlist.
- Options: persist the queue across restarts, and after the queue empties, resume from where playback was before it.
- The queue takes priority over both normal and shuffled order (inferred from the "played next" description).

## 4. Equalizer

- **Bands:** 10, at 60, 170, 310, 600, 1k, 3k, 6k, 12k, 14k, and 16k Hz. [webamp]
- **Preamp:** one extra slider, applied before the bands. [official]
- **Gain range:** sources conflict. The 1.x release notes and Webamp (modeled on 2.9) use -12 to +12 dB. SDK documentation from the 2.05 era says -20 to +20 dB. **Recommendation:** use ±12 dB.
- **Resolution:** 64 steps, 0 to 63, where 0 is maximum boost, 63 is maximum cut, and 31 is about flat.
- **Center snap:** sliders snap to 0 dB near the middle. Webamp snaps within about 10% of full range.
- **On toggle:** bypasses the EQ without losing slider positions.
- **Auto toggle:** loads an EQ preset saved for a specific song when that song plays. Such presets are saved and managed separately as "auto-load" presets. [official] Webamp does not implement it. Whether a default preset loads for songs without one is unverified.
- **Curve display:** a small smooth line through the band values. [official]
- **Quick setting:** dragging across the bands sets each one in passing (2.01) [official]. Clicking the +12, 0, or -12 label sets all bands to that level [webamp].
- **Status text:** changing a band shows its frequency and gain in the title area. [webamp]

### Built-in presets

Approximate gains in dB, converted from Webamp's preset data onto a ±12 dB scale and rounded. Preamp is flat in all of them. Presets were first bundled in 2.23 and revised in 2.24, so exact values vary by version.

| Preset | 60 | 170 | 310 | 600 | 1k | 3k | 6k | 12k | 14k | 16k |
|---|---|---|---|---|---|---|---|---|---|---|
| Classical | 0 | 0 | 0 | 0 | 0 | 0 | -4.9 | -4.9 | -4.9 | -6.4 |
| Club | 0 | 0 | 1.9 | 3.4 | 3.4 | 3.4 | 1.9 | 0 | 0 | 0 |
| Dance | 5.6 | 4.1 | 1.1 | -0.4 | -0.4 | -4.1 | -4.9 | -4.9 | -0.4 | -0.4 |
| Laptop speakers/headphones | 2.6 | 6.4 | 3 | -2.6 | -1.9 | 0.8 | 2.6 | 5.6 | 7.5 | 8.6 |
| Large hall | 6 | 6 | 3.4 | 3.4 | 0 | -3.4 | -3.4 | -3.4 | 0 | 0 |
| Party | 4.1 | 4.1 | 0 | 0 | 0 | 0 | 0 | 0 | 4.1 | 4.1 |
| Pop | -1.5 | 2.6 | 4.1 | 4.5 | 3 | -1.1 | -1.9 | -1.9 | -1.5 | -1.5 |
| Reggae | 0 | 0 | -0.7 | -4.1 | 0 | 3.8 | 3.8 | 0 | 0 | 0 |
| Rock | 4.5 | 2.6 | -3.7 | -5.2 | -2.6 | 2.3 | 5.3 | 6.4 | 6.4 | 6.4 |
| Soft | 2.6 | 0.8 | -1.1 | -1.9 | -1.1 | 2.3 | 4.9 | 5.6 | 6.4 | 7.1 |
| Ska | -1.9 | -3.4 | -3 | -0.7 | 2.3 | 3.4 | 5.3 | 5.6 | 6.4 | 5.6 |
| Full Bass | 5.6 | 5.6 | 5.6 | 3.4 | 0.8 | -3 | -5.6 | -6.7 | -7.1 | -7.1 |
| Soft Rock | 2.3 | 2.3 | 1.1 | -0.7 | -3 | -3.7 | -2.6 | -0.7 | 1.5 | 5.3 |
| Full Treble | -6.4 | -6.4 | -6.4 | -3 | 1.5 | 6.4 | 9.4 | 9.4 | 9.4 | 10.1 |
| Full Bass & Treble | 4.1 | 3.4 | 0 | -4.9 | -3.4 | 0.8 | 4.9 | 6.4 | 7.1 | 7.1 |
| Live | -3.4 | 0 | 2.3 | 3 | 3.4 | 3.4 | 2.3 | 1.5 | 1.5 | 1.1 |
| Techno | 4.5 | 3.4 | 0 | -3.7 | -3.4 | 0 | 4.5 | 5.6 | 5.6 | 5.3 |

### Preset files (.eqf)

Per the `winamp-eqf` package in the Webamp repository:

1. A 27-byte ASCII signature, `Winamp EQ library file v1.1`.
2. Four bytes: 0x1A, then `!--`.
3. One or more records, each with a 257-byte null-padded name, 10 band bytes (low to high frequency), and 1 preamp byte.

Bytes run 0 to 63 and are inverted: 0 is maximum boost, 63 is maximum cut. A single-preset file is 299 bytes. The program's own library file, `winamp.q1`, uses the same layout with many records. A second file, `winamp.q2`, appears to hold the per-song auto-load presets (unverified).

### Filter design

Winamp's actual filters are unverified. Webamp uses a low shelf for the lowest band, a high shelf for the highest, and peaking filters between, with the preamp as plain gain (`10^(dB/20)`). That is a sound starting point. Skip bands at or above half the sample rate, and protect against clipping when boosting.

## 5. Visualizer

- **Modes:** spectrum analyzer, oscilloscope, off. Left-click cycles them in that order. [webamp] The V menu and preferences also set it. [official]
- **Grid:** about 76 by 16 pixels, with a dotted background. In windowshade it is about 38 by 5. [webamp]
- **Bars:** thick bands group 4 columns (3 drawn, 1 gap) across 75 columns, giving **19 bars**. Thin bands draw 75 single-column bars. [webamp; 19 is derived]
- **Color styles:** normal (color fixed by height, green low to red high), fire (the gradient moves with the top of the bar), and line (the whole bar takes the color of its height). The names and the first two are [webamp]; the description of line is unverified, since Webamp's own code notes that its version just draws fire.
- **Peaks:** optional markers that hold at the top of a bar, then fall with acceleration. [webamp]
- **Oscilloscope styles:** dots, lines, solid. [webamp]
- **Frequency scale:** 2.x and early 5.x were roughly linear; later versions mostly logarithmic. [webamp code comment] **Recommendation:** use logarithmic, which looks better with few bars.

### Falloff speeds [webamp, credited there to study of the 2.63 and 5.666 programs]

| Speed | Bar falloff | Peak acceleration |
|---|---|---|
| Slower | 3 | 1.05 |
| Slow | 6 | 1.1 (default) |
| Moderate | 12 (default) | 1.2 |
| Fast | 16 | 1.4 |
| Faster | 32 | 1.6 |

Bars drop by (value / 16) rows per frame on a 15-row scale. Peaks start slowly and multiply their speed by the acceleration factor each frame. These are per-frame values, and the original's frame rate is unverified (it was configurable), so convert to time-based decay and tune by eye.

## 6. Keyboard shortcuts

Main sources: two community lists (DefKey and TutorialTactic), Webamp's key handler, and official notes. Conflicts are noted.

### Main window

| Key | Action |
|---|---|
| Z / X / C / V / B | Previous / Play / Pause / Stop / Next |
| Shift+V | Stop with fadeout |
| Ctrl+V | Stop after current track |
| Left / Right | Back / forward 5 seconds |
| Up / Down | Volume up / down |
| R / S | Toggle repeat / shuffle |
| Shift+R | Toggle manual playlist advance (5.x) |
| L | Open file |
| Ctrl+L | Open location (the 2.78 program text says Ctrl+O) |
| Shift+L or Insert | Open folder |
| J | Jump to file |
| Ctrl+J | Jump to time |
| Ctrl+Z / Ctrl+B | Start / end of playlist |
| Ctrl+T | Toggle elapsed / remaining time |
| Alt+3 | File info / tag editor |
| Ctrl+H | Recently played (5.x) |
| Ctrl+P | Preferences |
| Ctrl+A | Always on top |
| Ctrl+D | Double size |
| Ctrl+E | EasyMove (drag the window from anywhere) |
| Ctrl+W | Windowshade |
| Alt+W / Alt+E / Alt+G | Show or hide main / playlist / equalizer |
| Alt+L / Alt+V / Alt+T | Media library (5.x) / video / minibrowser (2.x) |
| Alt+S | Skin selection |
| Alt+F | Main menu |
| Alt+M | Minimize |
| Ctrl+Tab | Cycle windows |
| Ctrl+K / Alt+K / Ctrl+Shift+K | Visualization plugin: preferences / configure / start or stop |
| Ctrl+Alt+N | New instance |
| F1 | Help or About (lists disagree) |

One list swaps Shift+V and Ctrl+V. Official release notes confirm Shift+V is the fadeout.

### Numeric keypad

| Key | Action | Key | Action |
|---|---|---|---|
| 0 | Open file | 5 | Play |
| Ctrl+0 | Open location | 6 | Next |
| 1 | 10 tracks back | 7 | Back 5 seconds |
| 2 | Volume down | 8 | Volume up |
| 3 | 10 tracks forward | 9 | Forward 5 seconds |
| 4 | Previous | . | Jump to file |

### Playlist editor

| Key | Action |
|---|---|
| Up / Down, Home / End | Move the cursor; first / last track |
| Page Up / Page Down | Scroll. 5.x defaults to 4 lines, and the wheel to twice that. [official] |
| Enter | Play selected |
| Delete | Remove selected |
| Ctrl+Delete | Crop |
| Ctrl+Shift+Delete | Clear (one list says Ctrl+Shift+D) |
| Alt+Delete | Remove dead files |
| Alt+Up / Alt+Down | Move selected |
| Ctrl+A / Ctrl+I | Select all / invert |
| L / Shift+L / Ctrl+L | Add file / folder / location |
| Ctrl+N / Ctrl+O / Ctrl+S | New / load / save list |
| Ctrl+Shift+1 / 2 / 3 | Sort by title / filename / path and filename |
| Ctrl+R / Ctrl+Shift+R | Reverse / randomize |
| Ctrl+E | Edit the entry's path |
| Alt+3 | File info |
| Ctrl+Alt+G | Generate HTML playlist |
| J or F3 | Jump to file |
| Q | Enqueue selection (5.x) |
| Space | Scroll to the current track (5.0) |

Up and Down change meaning with focus: volume in the main window, cursor in the playlist. Whether the Z to B transport keys also work with the playlist focused was not confirmed; **recommendation:** make them work everywhere except in text fields.

### Equalizer window

| Key | Action |
|---|---|
| 1 to 0 | Raise bands 1 to 10 |
| Q to P | Lower bands 1 to 10 |
| ` / Tab | Raise / lower preamp |
| N / A / S | Toggle EQ / toggle Auto / presets menu |

### Global hotkeys (5.0 and later, off by default)

| Key | Action |
|---|---|
| Ctrl+Alt+Insert / Home / End | Play / Pause / Stop |
| Ctrl+Alt+Page Up / Page Down | Previous / Next |
| Ctrl+Alt+Up / Down | Volume up / down |
| Ctrl+Alt+Left / Right | Rewind / fast-forward |
| Ctrl+Alt+J / Ctrl+Alt+L | Jump to file / open file |
| Media keys | Play/pause, stop, previous, next (5.03) |

### Terminal conflicts to plan for

- Ctrl+J is Enter (line feed) in most terminals.
- Ctrl+Z suspends, Ctrl+S and Ctrl+Q are flow control, and Ctrl+C interrupts unless raw mode is on.
- Ctrl+V is often intercepted by the terminal as paste, especially Windows Terminal.
- Ctrl+Shift+letter usually cannot be told apart from Ctrl+letter without an extended keyboard protocol. Ctrl+Shift+digit and Ctrl+Delete are also unreliable.
- Numpad keys usually arrive as plain digits, and Num Lock state is not visible. Digits also clash with the EQ keys, so scope them by focused pane.
- Tab is better used for changing panes than for lowering the preamp.
- Every action behind one of these keys needs an alternative: a menu, a command palette, or a plain key.

## 7. Formats, playlists, titles, and streams

### Audio formats in the 2.x era [official release notes]

- MP3, with MP1 and MP2.
- Tracker modules: MOD, XM, S3M, IT, 669.
- WAV and VOC; MIDI; audio CD.
- WMA (from about 2.20).
- Ogg Vorbis became a default later in 2.x [community]. AAC/M4A and FLAC belong to 5.x.
- Unknown extensions were treated as MP3 by default.
- Experimental gapless output from 2.06; full MP3 gapless and ReplayGain in 5.x.

### M3U

- Plain text, one path or URL per line. Relative paths resolve from the playlist's folder.
- `#EXTM3U` as the first line marks the extended form. `#EXTINF:<seconds>,<title>` describes the next entry. -1 (sometimes 0) means unknown length or a stream.
- Other `#` lines are comments and should be ignored.
- Encoding: `.m3u` traditionally uses the system code page, `.m3u8` is UTF-8. **Recommendation:** try UTF-8 first (tolerate a BOM), fall back to Windows-1252, and write UTF-8.
- Winamp wrote extended M3U and PLS from 2.50; M3U8 came later in 5.x. [official]

### PLS

INI-style text. The specification is case-sensitive, but a tolerant reader is wise.

```ini
[playlist]
File1=<path or URL>
Title1=<display title>
Length1=<seconds, or -1 for a stream>
NumberOfEntries=1
Version=2
```

Title and Length are optional. Entries may be out of order or have gaps.

### Title formatting

- The usual display is `Artist - Title` from tags, or the file name when tags are missing.
- The 5.x default string is `[%artist% - ]$if2(%title%,$filepart(%filename%))`. Square brackets drop their contents when a field inside is empty; `$if2(a,b)` returns `a` if it is non-empty, otherwise `b`.
- Common fields: `%artist%`, `%title%`, `%album%`, `%year%`, `%genre%`, `%comment%`, `%tracknumber%`, `%albumartist%`, `%disc%`, `%composer%`, `%bitrate%`, `%length%`, `%filename%`.
- 2.x used a simpler system of numbered placeholders such as `%6` for genre. Its full list and default are unverified.
- Options convert `_` and `%20` in names to spaces. [official]
- Tags can be read on load, on display, or on play. Reading on display was added to keep huge playlists fast. [official] **Recommendation:** load tags in the background, visible rows first.

### Internet radio (SHOUTcast / ICY)

The protocol was never formally published; this is the commonly implemented form.

1. The client sends the header `Icy-MetaData: 1`.
2. The server may reply with `icy-name`, `icy-genre`, `icy-br` (kbps), and `icy-metaint`. Old servers answer with a status line of `ICY 200 OK` instead of an HTTP version.
3. After every `icy-metaint` audio bytes comes one length byte. Multiply it by 16 for the size of the metadata block. Zero means no change.
4. The block is null-padded text such as `StreamTitle='Artist - Song';StreamUrl='';`. Apostrophes may appear inside titles, so split on `';` rather than `'`.

Streams have no length, so seeking and remaining time do not apply. Station links are often small PLS or M3U files that must be fetched and followed. Winamp displayed stream titles from 2.06 on.

## 8. Options and persistence

| Option | Behavior |
|---|---|
| Time mode | Elapsed or remaining. Toggled by click or Ctrl+T. |
| Double size | Draws the main window at 2x. The EQ follows as an option. |
| Always on top | Separate toggles for the main and playlist windows. |
| Repeat, shuffle | Latching toggles, off by default. |
| Manual playlist advance | See section 2. |
| Window snapping | Windows dock to each other and to screen edges. The distance is adjustable. |
| Title scrolling | Optional, also in the taskbar. |
| Play or enqueue | Whether opening a file from the system plays it or adds it. |

Persistence:

- Settings live in an INI file, `winamp.ini`. A `/config=` switch selects another file and `/new` forces a new instance. [official]
- The current playlist is kept between runs in `winamp.m3u`, shipped in the program folder. [official for the file; its role is well known]
- The last playlist position is remembered on startup, since 1.81. [official] This means the track; whether the time offset within it is restored is unverified. **Recommendation:** restore the track, stay stopped, and make offset resume optional.
- Volume is stored in the INI file [webamp]. Balance, shuffle, repeat, EQ state, visualizer mode, time mode, window positions, and skin are also expected to persist. This is the program's well-known behavior but was not itemized in any source found.
- Visualizer keys seen in a user's INI file include `sa`, `safire`, `saref`, `safalloff`, `sa_peaks`, and `sa_peak_falloff`. [community]

## 9. What does not translate to a terminal

| Feature | Problem | Suggested equivalent |
|---|---|---|
| Skins | Bitmap art, and other people's artwork | Original color themes in a config file, with a few built in. Avoid shipping or copying skins. |
| Freely dragged, docking windows | No pixel positioning | One stacked layout: player, EQ, playlist. Show and hide panes, cycle focus, let the playlist fill spare height. |
| Windowshade | Partial fit | A one-line compact mode with status, time, title, and a mini bar. It also suits small terminals. |
| Double size | The font belongs to the terminal | Responsive layout: larger block digits and a taller visualizer when there is room. |
| Always on top, EasyMove, tray icon | Controlled by the window manager | Drop. Optionally set the terminal title to the current track. |
| Pixel sliders | Coarse cells | Partial block characters for finer steps, plus exact values in the title line. Support mouse click and drag where available. |
| 76 x 16 visualizer | Few rows | Eighth-block characters give 8 levels per row, so 2 rows match the original's 16 levels. Braille cells (2 x 4 dots) suit the oscilloscope. |
| Smooth marquee | Moves by whole cells | One cell every 220 ms or so, which matches the original's character stepping. Handle wide characters. |
| Native file dialogs | None | A built-in file browser, path entry with completion, and command-line arguments. |
| Right-click menus | Unreliable mouse support | Popup menus on a key, plus a searchable help overlay. |
| Input, output, DSP plugins | Windows DLLs | Built-in decoders and EQ. Leave plugins out of scope. |
| AVS and MilkDrop | GPU or pixel rendering | A full-screen terminal visualizer mode with a few original styles. |
| Media library | A large separate application | Folder browser plus saved playlists first. A tag index with search could come later. |
| Video | Not practical | Out of scope; play only the audio, or skip the file. |
| Minibrowser | Obsolete | Drop. |
| CD playback, ripping, burning | Hardware-specific | Out of scope. |
| Global hotkeys | Terminals only see keys when focused | Operating system media controls, or a remote-control subcommand that talks to the running instance. |
| Physically deleting files | Risky with single-key input | Leave out, or require explicit confirmation and use the recycle bin. |

## 10. Open questions

- The original's exact volume step, balance snap threshold, fadeout duration, and visualizer frame rate.
- Previous in shuffle mode, and shuffle at the end of the list with repeat off.
- Previous on the first track with repeat off.
- Whether stop after current is one-shot and where it leaves the playlist pointer.
- Which releases displayed ±12 dB and which ±20 dB.
- Whether Auto falls back to a default preset for songs without a saved one.
- The 2.x title format placeholders and default.

A short session with a real 2.9x or 5.x install would settle most of these.

## Sources

Official:

- Winamp 2.78 release notes, covering 1.2 through 2.78: https://discmaster.textfiles.com/view/17872/Shirase%20CD%2013.iso/Extra/winamp278_full.exe/whatsnew.txt
- Winamp 2.78 interface strings: https://discmaster.textfiles.com/view/17872/Shirase%20CD%2013.iso/Extra/winamp278_full.exe/winamp.exe/string.txt
- Version history for 5.x, archived 2007: https://web.archive.org/web/20070520044409/http://www.winamp.com:80/player/version-history
- 2.x overview (1998) and new features (1999): https://web.archive.org/web/19981203055250/http://www.winamp.com:80/winamp/overview.html and https://web.archive.org/web/19991002052444/http://winamp.com:80/winamp/newfeatures.phtml
- 5.x help, playlist editing and playlist searching: https://web.archive.org/web/20040204143613/http://winamp.com:80/support/help/50/Playlist_Editing.htm and https://web.archive.org/web/20070526174911/http://www.winamp.com:80/support/help/50/Searching_Your_Playlist.htm
- 5.x help, general preferences: https://web.archive.org/web/20031221104741/http://winamp.com:80/support/help/50/General_Preferences.htm
- Mirror of the later 5.x help, hosted by a fan; its preferences page, including the Jump To File options, is in Polish: https://pawelporwisz.pl/winamp/help.php
- SDK header `wa_ipc.h`, seen only through search excerpts because the host refused connections: https://stuff.mit.edu/afs/sipb.mit.edu/project/vlcplayer/src/faac/plugins/winamp/wa_ipc.h

Reimplementation:

- Webamp, commit 934e9c3: https://github.com/captbaritone/webamp
- Webamp equalizer documentation: https://docs.webamp.org/docs/features/equalizer

Community:

- Shortcut lists: https://defkey.com/winamp-shortcuts and https://tutorialtactic.com/blog/winamp-shortcut-keys/
- Title formatting: https://pawelporwisz.pl/winamp/Help/winamp_atf.php and https://getwacup.com/atf_help.html (the second seen through search excerpts)
- Wikipedia: https://en.wikipedia.org/wiki/Winamp, https://en.wikipedia.org/wiki/M3U, https://en.wikipedia.org/wiki/PLS_(file_format)
- ICY metadata: https://cast.readme.io/docs/icy (seen through search excerpts)
- Shuffle discussion: https://boards.straightdope.com/t/winamps-shuffle/241272
- INI visualizer keys: https://forums.anandtech.com/threads/question-on-winamp-3-visualisation-setting.865106/post-5088997
