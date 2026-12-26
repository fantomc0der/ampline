# Compromises

Ampline follows the behavior of the classic desktop players of the late 1990s (see [research/player-behavior.md](research/player-behavior.md)) but runs in a terminal, and it is an original program with its own name and look. This page lists what changed on the way and what was left out, with the terminal equivalent where there is one.

## Look

| Classic | Ampline | Why |
|---|---|---|
| Bitmap skins (`.wsz`) | Four built-in color themes (`classic`, `amber`, `ice`, `mono`), cycled with `F6` | A terminal draws characters, not bitmaps. Skin files are not read. |
| Three separate, freely placed windows that dock to each other | Three panes stacked top to bottom, each can be hidden (`F2`, `F4`) | A terminal program has one surface and does not own its window. |
| Windowshade mode per window | One compact mode: the main pane becomes a one-line bar (`Ctrl+W`); hiding a pane takes the place of shading it | One line is the smallest useful unit in a terminal. |
| Pixel-exact bitmap digits and marquee font | Segment digits three rows high built from box-drawing lines, the title in the terminal's own font | Text resolution. Wide characters (CJK, emoji) are handled by cell width. |
| Smooth pixel scrolling of the title | The title steps one cell about every 220 ms | Cells are the smallest step. |
| A playlist scrollbar handle of one fixed size, moved by the pixel | A thumb as long as the share of the list that is in view, moved by the row. Dragged to a row, it shows the part of the list nearest to that place; a list that scrolled between two places stays there while the thumb is only held | A column of a few cells has far fewer places than a long list has rows, and the length of the thumb tells what the fixed handle cannot at that size. |
| Controls a few pixels apart | A blank row between displays and buttons; the seek thumb half in each of two rows; equalizer grooves that end in the middle of a row | A filled cell is filled to its edges, so things on neighboring rows touch unless a row or part of a cell is left empty. |
| 19-band, 76-pixel spectrum, 16 pixels high | 19 bars one cell wide and two rows high, with eighth-block heights, so 16 levels; fewer bars in a narrow pane and one row in a short one. The oscilloscope uses braille dots | The same number of bars and levels at text resolution. |
| Skinnable visualizer colors, thin or thick bands | A color ramp per theme; the normal, fire and line colorings; no thin bands | A bar cannot be thinner than a cell. |
| Double size (`Ctrl+D`), always on top (`Ctrl+A`), minimize, EasyMove | Not available | The terminal emulator controls font size and the window. |
| Clutterbar with five letters, system menu | Three letters beside the display: `O` opens the main menu, `I` the file info, `V` the visualizer options | Always on top and double size mean nothing in a terminal. |
| Main menu with skins, plugins, bookmarks and preferences | A main menu (`F9`, `M`, `Alt+F`, or the right mouse button) with opening files, the panes, the playback options, the visualizer options and the playlist commands | The rest has no counterpart here. `F1` still lists every key. |
| Title bar buttons: minimize, windowshade, close | The main pane's title bar has one mark, for compact mode; the equalizer and the playlist have one that hides them. `Ctrl+Q` quits | A close button that ends the program is too easy to hit by accident in a terminal. |
| Buttons that stay down while the mouse button is held | A used button is drawn pressed for a moment | Many terminals report a press and its release together. |

## Sound

| Classic | Ampline | Why |
|---|---|---|
| Input plugins for many formats, including MIDI, tracker modules and CD audio | Built in: MP3, MP2, FLAC, Ogg Vorbis, WAV, AIFF, AAC-LC, ALAC. Opus with the `opus` build feature. No MIDI, modules, WMA or CD audio | Only formats with a maintained decoder library are included; there is no plugin system. |
| HE-AAC streams | Not supported (AAC-LC only) | The decoder library does not implement the HE extensions. |
| Output plugins and their settings | The system's default sound device, resampled to its rate; a silent output when no device opens | One portable output path. No device picker yet. |
| DSP and effect plugins | The built-in chain only: preamp, 10-band equalizer, balance, volume, and a limiter that prevents clipping when bands are boosted | No plugin system. |
| Equalizer built on the MP3 decoder's bands | Ten peaking filters at 60, 170, 310, 600, 1k, 3k, 6k, 12k, 14k and 16k Hz, ±12 dB | Works the same for every format. The curve will not match the original bit for bit. |
| Preset list with the original gain values | The familiar preset names with gain values designed for this program | The original preset data was not copied. `.eqf` files import and export. |
| Crossfade (an output plugin feature) | Not available; track changes are gapless | Left out to keep the engine simple. |
| Volume slider with 64 steps | Percent, changed 2 at a time by default (`volume_step`), with a squared curve so the lower half is usable | A finer and more even feel. |
| The player makes the sound itself | Spotify tracks play in a Spotify app or speaker, and Ampline controls it | Spotify offers other programs control of playback, not the audio. |
| Equalizer, balance and visualizer act on what plays | They do nothing for Spotify tracks; the bitrate and sample rate stay empty | The audio never passes through Ampline. |
| Gapless track changes | About a second between Spotify tracks | Each track is started over the network when the one before has ended. |
| Stop with fade-out | Stops a Spotify track at once | A fade would be a volume request to Spotify for every step. |
| The volume slider is the player's own | For Spotify tracks the slider shows and sets the device's volume | The device makes the sound. |

## Playlist

| Classic | Ampline | Why |
|---|---|---|
| Add, Rem, Sel, Misc and List button menus | The same five buttons, each opening its menu above itself, and all the commands together in the playlist menu (`F9`). The commands are grouped for this program and are not a copy of the original menus | Sorting sits under Misc with the file info; there is no "new list" entry because Clear does the same. |
| Drag files from the file manager | Drop files on the terminal window (they arrive as pasted paths), or use the built-in file browser | A terminal has no drag-and-drop protocol. |
| System file dialogs | A built-in browser: folders first, parent with `Backspace`, mark with `Space`, drive roots on Windows | A terminal program cannot show system dialogs. |
| Edit an entry's path in place (`Ctrl+E`) | Not available; remove and add again | Rarely used. |
| Playlist search and "send to" | Jump to file (`J`) filters by typing; there is no "send to" | |
| HTML playlist export, playlist font and color settings | Not available | |
| File info editor (ID3 tag editing) | File info shows tags and technical facts, read-only | Tag writing is out of scope. |
| Bookmarks, play history | Not available | |
| Media library, video window, minibrowser | Not available | Outside the core of a music player. |
| No online music service | `Spotify playlist` in the Add menu loads a playlist of the user's Spotify account in place of the current one. Changes to it stay in Ampline | Asked for by the project owner. It is one row in an existing menu and one dialog, and no pane changed. |
| A playlist takes anything that plays | Spotify tracks and other entries never share a playlist: adding files to a Spotify playlist is refused, and a playlist file with both kinds loads as the kind of its first entry | The two play in different places, with different controls in effect. |
| Sort by file name and by path work on every entry | On a Spotify playlist they do nothing and say so | A Spotify track has neither. |

## Keys

Terminals cannot deliver every key combination a desktop program sees, and some combinations belong to features that do not exist here. The in-app key reference (`F1`) is generated from the key table, and [the README](../README.md#keys) lists every key. The differences:

| Classic key | Ampline | Why |
|---|---|---|
| Numeric keypad transport keys | The digit keys `0` to `9` and `.` do the same in the main pane and playlist | Most terminals do not tell keypad digits from the digit row. In the equalizer pane the digits move the bands instead. |
| `Ctrl+A` always on top, `Ctrl+D` double size | Select all and select none in the playlist | The window features do not exist. |
| `Alt+W`, `Alt+G`, `Alt+E` show or hide windows | `Alt+G`/`F2` equalizer, `Alt+E`/`F4` playlist; the main pane cannot be hidden | Function keys are offered because some terminals keep `Alt` combinations for their own menus. |
| `Ctrl+V` stop after current | `Ctrl+V` and `Alt+V` | Some terminals use `Ctrl+V` for paste. |
| `Alt+S` skin selector | Next theme (also `F6`) | |
| `Ctrl+P` preferences | Settings live in `ampline.toml` | No preferences window. |
| `Ctrl+K`, `Alt+K` visualization plugin | `F5` cycles the built-in visualizer | No plugins. |
| `Alt+L`, `Alt+T`, `Alt+V`, `Alt+M`, `Alt+F`, `Ctrl+H`, `Ctrl+Alt+N`, `Ctrl+Alt+G` | Not bound | Media library, minibrowser, video, minimize, main menu, history, new instance and HTML playlist do not exist. |
| Global hotkeys and media keys | Not available | A terminal only receives keys while it has the focus. |
| `Shift`+drag and similar mouse gestures | Some terminals keep `Shift`+drag for their own text selection | Use `Shift`+arrow keys, or `--no-mouse` to give the mouse back to the terminal. |

## Behavior kept on purpose

These are easy to get "modern" by accident, so they are stated here:

- Previous always goes to the previous track, even in the middle of one. On the first track with repeat off it restarts the track.
- Play while playing restarts the track.
- Next and Previous while stopped change the track without starting playback.
- Stop keeps the current track and returns to its start.
- With repeat off, playback stops at the end of the list and the last track stays current.
- Manual playlist advance plays one track and stops; with repeat on it plays that track again.
- Shuffle plays every track once before any track repeats.
- The seek bar seeks when the mouse button is released, and shows the target in the title line while it is held.
- The title line doubles as the status line for volume, balance, seek target and equalizer changes.

## Known limits

- A network stream that stalls can hold up the audio thread for up to its read timeout. Stop, play and seek still silence the audio at once, but the next command takes effect only after the timeout.
- Streams must be plain `http` or `https` with MP3, AAC-LC or Ogg Vorbis audio. Servers that answer with chunked transfer encoding are refused. The old `ICY 200 OK` status line is accepted over plain http only.
- Spotify playlists need a network connection, a Spotify Premium account, an open Spotify app and an app registration of the user's own. What the device does is learned by asking Spotify every 15 seconds while it plays and every minute while it is paused, so a pause or resume made in the Spotify app shows late. If Ampline is killed, or the computer loses power, the Spotify app keeps playing.
- The settings and the playlist are saved on quit and when the terminal window is closed. If Ampline is killed, changes made in that session are lost.
- There is no automated test for Opus decoding, because no Opus encoder is available to generate a test file. The feature builds and links.
- Damaged files that the decoder reports as errors are skipped. If a decoder crashes outright on a damaged file, the program saves the session and exits with an error message.
