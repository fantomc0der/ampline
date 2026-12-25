//! Reading and writing M3U and PLS playlists.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use anyhow::{Context, bail};

use super::tags::{cap_text, clean_text};
use crate::core::Location;

/// Largest playlist file that is read.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// Longest line that is looked at.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Most entries one playlist yields.
const MAX_ENTRIES: usize = 200_000;

/// One entry of a playlist file.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaylistItem {
    pub location: Location,
    pub title: Option<String>,
    pub duration: Option<Duration>,
}

/// A playlist file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistFormat {
    M3u,
    Pls,
}

impl PlaylistFormat {
    /// The format named by the extension, in any case.
    pub fn from_path(path: &Path) -> Option<PlaylistFormat> {
        let ext = path.extension()?.to_str()?;
        match ext.to_ascii_lowercase().as_str() {
            "m3u" | "m3u8" => Some(PlaylistFormat::M3u),
            "pls" => Some(PlaylistFormat::Pls),
            _ => None,
        }
    }
}

/// Parses playlist bytes. `base_dir` is the playlist's folder, used to resolve relative paths.
pub fn parse(bytes: &[u8], format: PlaylistFormat, base_dir: &Path) -> Vec<PlaylistItem> {
    let text = decode(bytes);
    // CRLF yields an empty line between the two, which both formats skip.
    let lines = text.split(['\r', '\n']);
    match format {
        PlaylistFormat::M3u => parse_m3u(lines, base_dir),
        PlaylistFormat::Pls => parse_pls(lines, base_dir),
    }
}

/// Reads and parses a playlist file. Files larger than 32 MiB are refused.
/// A file with an unknown extension is read as M3U.
pub fn load(path: &Path) -> anyhow::Result<Vec<PlaylistItem>> {
    let context = || format!("cannot read playlist {}", path.display());
    // Checked before opening: opening a pipe could block forever.
    if !fs::metadata(path).with_context(context)?.is_file() {
        bail!("playlist is not a regular file: {}", path.display());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
        .with_context(context)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        bail!("playlist is larger than 32 MiB: {}", path.display());
    }
    let format = PlaylistFormat::from_path(path).unwrap_or(PlaylistFormat::M3u);
    Ok(parse(&bytes, format, path.parent().unwrap_or(Path::new(""))))
}

/// Serializes a playlist as UTF-8 text (extended M3U or PLS version 2).
pub fn serialize(items: &[PlaylistItem], format: PlaylistFormat) -> String {
    let mut out = String::new();
    // Writing to a String cannot fail.
    match format {
        PlaylistFormat::M3u => {
            out.push_str("#EXTM3U\n");
            for item in items {
                if item.title.is_some() || item.duration.is_some() {
                    let title = item.title.as_deref().map(one_line).unwrap_or_default();
                    let _ = writeln!(out, "#EXTINF:{},{title}", seconds(item.duration));
                }
                let location = location_text(&item.location);
                // A leading '#' would read back as a comment.
                let prefix = if location.starts_with('#') { "./" } else { "" };
                let _ = writeln!(out, "{prefix}{location}");
            }
        }
        PlaylistFormat::Pls => {
            out.push_str("[playlist]\n");
            for (number, item) in (1..).zip(items) {
                let _ = writeln!(out, "File{number}={}", location_text(&item.location));
                if let Some(title) = &item.title {
                    let _ = writeln!(out, "Title{number}={}", one_line(title));
                }
                let _ = writeln!(out, "Length{number}={}", seconds(item.duration));
            }
            let _ = writeln!(out, "NumberOfEntries={}\nVersion=2", items.len());
        }
    }
    out
}

/// Writes atomically (temp file in the same folder, then rename).
/// The format follows the extension, M3U when unknown.
pub fn save(path: &Path, items: &[PlaylistItem]) -> anyhow::Result<()> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);

    let format = PlaylistFormat::from_path(path).unwrap_or(PlaylistFormat::M3u);
    let text = serialize(items, format);
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let temp = folder.join(format!(
        ".playlist-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let context = || format!("cannot write playlist {}", path.display());
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp).with_context(context)?;
    let written = file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.with_context(context)
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn location_text(location: &Location) -> String {
    one_line(&location.to_string())
}

/// Whole seconds as written to a playlist, -1 when unknown.
fn seconds(duration: Option<Duration>) -> i64 {
    match duration {
        Some(d) if !d.is_zero() => (d.as_secs_f64().round() as i64).max(1),
        _ => -1,
    }
}

fn parse_seconds(text: &str) -> Option<Duration> {
    let seconds: f64 = text.trim().parse().ok()?;
    // Rejects negative, non-finite and oversized values.
    Duration::try_from_secs_f64(seconds).ok().filter(|d| !d.is_zero())
}

fn parse_title(text: &str) -> Option<String> {
    Some(cap_text(clean_text(text))).filter(|title| !title.is_empty())
}

fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(bytes.iter().map(|&b| windows_1252(b)).collect()),
    }
}

/// Windows-1252 matches Latin-1 except for `0x80..=0x9F`. The five unassigned bytes there
/// map to the control code of the same value.
fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', //
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9f => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn parse_m3u<'a>(lines: impl Iterator<Item = &'a str>, base_dir: &Path) -> Vec<PlaylistItem> {
    let mut items = Vec::new();
    let mut info: Option<(Option<String>, Option<Duration>)> = None;
    for line in lines {
        if items.len() >= MAX_ENTRIES {
            break;
        }
        if line.len() > MAX_LINE_BYTES {
            // An oversized entry takes its #EXTINF with it.
            if !line.trim_start().starts_with('#') {
                info = None;
            }
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if let Some(rest) = strip_prefix_ignore_case(line, "#EXTINF:") {
                let (head, title) = rest.split_once(',').unwrap_or((rest, ""));
                // Some lists put attributes after the seconds.
                let secs = head.split_whitespace().next().unwrap_or("");
                info = Some((parse_title(title), parse_seconds(secs)));
            }
            continue;
        }
        let (title, duration) = info.take().unwrap_or_default();
        if let Some(location) = classify(line, base_dir) {
            items.push(PlaylistItem { location, title, duration });
        }
    }
    items
}

fn parse_pls<'a>(lines: impl Iterator<Item = &'a str>, base_dir: &Path) -> Vec<PlaylistItem> {
    let mut files = BTreeMap::new();
    let mut titles = BTreeMap::new();
    let mut lengths = BTreeMap::new();
    for line in lines {
        if line.len() > MAX_LINE_BYTES {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        let (map, number) = if let Some(n) = strip_prefix_ignore_case(key, "file") {
            (&mut files, n)
        } else if let Some(n) = strip_prefix_ignore_case(key, "title") {
            (&mut titles, n)
        } else if let Some(n) = strip_prefix_ignore_case(key, "length") {
            (&mut lengths, n)
        } else {
            continue;
        };
        if number.len() > 9 || !number.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(number) = number.parse::<u32>() else { continue };
        map.insert(number, value);
        // Keeps the lowest numbers, and memory bounded.
        if map.len() > MAX_ENTRIES {
            map.pop_last();
        }
    }
    files
        .into_iter()
        .filter_map(|(number, value)| {
            Some(PlaylistItem {
                location: classify(value, base_dir)?,
                title: titles.get(&number).and_then(|t| parse_title(t)),
                duration: lengths.get(&number).and_then(|l| parse_seconds(l)),
            })
        })
        .collect()
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// Turns the text of an entry into a location. Touches nothing on disk.
fn classify(entry: &str, base_dir: &Path) -> Option<Location> {
    // No path or URL holds a NUL; such lines come from binary data.
    if entry.is_empty() || entry.contains('\0') {
        return None;
    }
    if strip_prefix_ignore_case(entry, "http://").is_some() || strip_prefix_ignore_case(entry, "https://").is_some() {
        return Some(Location::Url(entry.to_string()));
    }
    if let Some(rest) = strip_prefix_ignore_case(entry, "file://") {
        return file_url_path(rest).map(Location::File);
    }
    if let Some(track) = Location::spotify(entry) {
        return Some(track);
    }
    let rooted = entry.starts_with(['/', '\\']);
    let drive = matches!(entry.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    if rooted || drive || Path::new(entry).is_absolute() {
        return Some(Location::File(PathBuf::from(entry)));
    }
    let mut path = base_dir.to_path_buf();
    path.extend(entry.split(['/', '\\']).filter(|part| !part.is_empty()));
    Some(Location::File(path))
}

/// The path named by what follows `file://`.
fn file_url_path(rest: &str) -> Option<PathBuf> {
    let decoded = percent_decode(rest);
    let (host, path) = decoded.split_at(decoded.find('/').unwrap_or(decoded.len()));
    let is_drive = |s: &str| matches!(s.as_bytes(), [letter, b':' | b'|', ..] if letter.is_ascii_alphabetic());
    let full = if is_drive(host) {
        decoded.clone()
    } else if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        match path.strip_prefix('/') {
            Some(tail) if is_drive(tail) => tail.to_string(),
            _ => path.to_string(),
        }
    } else {
        format!("//{decoded}")
    };
    (!full.is_empty() && !full.contains('\0')).then(|| PathBuf::from(full))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|&b| char::from(b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m3u(bytes: &[u8]) -> Vec<PlaylistItem> {
        parse(bytes, PlaylistFormat::M3u, Path::new("base"))
    }

    fn pls(bytes: &[u8]) -> Vec<PlaylistItem> {
        parse(bytes, PlaylistFormat::Pls, Path::new("base"))
    }

    fn file(path: impl Into<PathBuf>) -> Location {
        Location::File(path.into())
    }

    fn base(name: &str) -> Location {
        file(Path::new("base").join(name))
    }

    fn item(location: Location, title: Option<&str>, secs: Option<u64>) -> PlaylistItem {
        PlaylistItem { location, title: title.map(Into::into), duration: secs.map(Duration::from_secs) }
    }

    #[test]
    fn format_from_extension() {
        let format = |p: &str| PlaylistFormat::from_path(Path::new(p));
        assert_eq!(format("a.M3U"), Some(PlaylistFormat::M3u));
        assert_eq!(format("a.m3u8"), Some(PlaylistFormat::M3u));
        assert_eq!(format("a.Pls"), Some(PlaylistFormat::Pls));
        assert_eq!(format("a.txt"), None);
        assert_eq!(format("pls"), None);
    }

    #[test]
    fn spotify_tracks_round_trip_through_both_formats() {
        let uri = "spotify:track:4iV5W9uYEdYUVa79Axb7Rh";
        let items = [
            item(Location::Spotify(uri.into()), Some("Artist - Song"), Some(215)),
            item(Location::Spotify("spotify:track:1301WleyT98MSxVHPZCA6M".into()), None, None),
        ];
        for format in [PlaylistFormat::M3u, PlaylistFormat::Pls] {
            let text = serialize(&items, format);
            assert!(text.contains(&format!("{uri}\n")), "{text}");
            assert_eq!(parse(text.as_bytes(), format, Path::new("base")), items, "{format:?}");
        }
        // Anything that is not exactly a track address stays a path, as before.
        assert_eq!(m3u(b"spotify:album:4iV5W9uYEdYUVa79Axb7Rh"), [item(base("spotify:album:4iV5W9uYEdYUVa79Axb7Rh"), None, None)]);
        assert_eq!(m3u(b"spotify:track:short"), [item(base("spotify:track:short"), None, None)]);
    }

    #[test]
    fn plain_m3u() {
        assert_eq!(m3u(b"a.mp3\nb.mp3"), [item(base("a.mp3"), None, None), item(base("b.mp3"), None, None)]);
    }

    #[test]
    fn extended_m3u_with_crlf_bom_blanks_and_comments() {
        let text = b"\xef\xbb\xbf#EXTM3U\r\n\r\n#EXTINF:123,Artist - Song\r\n# comment\r\n\r\na.mp3\r\n\
                     b.mp3\r#extinf:-1 tvg=1,Radio\r\nHTTP://Host/x?y=1\r\n#EXTINF:5,dropped\r\n";
        assert_eq!(
            m3u(text),
            [
                item(base("a.mp3"), Some("Artist - Song"), Some(123)),
                item(base("b.mp3"), None, None),
                item(Location::Url("HTTP://Host/x?y=1".into()), Some("Radio"), None),
            ]
        );
    }

    #[test]
    fn odd_extinf_durations() {
        for secs in ["-1", "0", "-30", "abc", "", "NaN", "inf", "1e300"] {
            let got = m3u(format!("#EXTINF:{secs},t\na.mp3").as_bytes());
            assert_eq!(got[0].duration, None, "{secs}");
            assert_eq!(got[0].title.as_deref(), Some("t"));
        }
        assert_eq!(m3u(b"#EXTINF:1.5,t\na.mp3")[0].duration, Some(Duration::from_millis(1500)));
    }

    #[test]
    fn relative_and_absolute_paths() {
        let got = m3u(b"sub\\dir/a.mp3\n..\\b.mp3\n/abs/c.mp3\nC:\\music\\d.mp3\n\\\\server\\share\\e.mp3\n");
        let expected = [
            file(Path::new("base").join("sub").join("dir").join("a.mp3")),
            file(Path::new("base").join("..").join("b.mp3")),
            file("/abs/c.mp3"),
            file("C:\\music\\d.mp3"),
            file("\\\\server\\share\\e.mp3"),
        ];
        assert_eq!(got.into_iter().map(|i| i.location).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn file_urls_become_paths() {
        let got = m3u(b"file:///home/a%20b.mp3\nFILE://localhost/C:/m/c.mp3\nfile://C:/d.mp3\nfile://server/share/e.mp3\nfile://\n");
        let expected = [file("/home/a b.mp3"), file("C:/m/c.mp3"), file("C:/d.mp3"), file("//server/share/e.mp3")];
        assert_eq!(got.into_iter().map(|i| i.location).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn invalid_utf8_is_read_as_windows_1252() {
        let got = m3u(b"#EXTINF:1,Caf\xe9 \x96 \x80\ncaf\xe9.mp3\n");
        assert_eq!(got, [item(base("café.mp3"), Some("Café – €"), Some(1))]);
    }

    #[test]
    fn titles_are_cleaned_and_capped() {
        let text = format!("#EXTINF:1,\u{1b}[2J{}\na.mp3", "é".repeat(3_000));
        assert_eq!(m3u(text.as_bytes())[0].title, Some("é".repeat(1_024)));
    }

    #[test]
    fn pls_keys_in_any_case_out_of_order_with_gaps() {
        let text = b"[PlayList]\r\nnumberofentries=99\r\nTITLE7 = Seven \r\nfile7 = b.mp3\r\nLength2=10\r\n\
                     junk line\r\nFILE2=http://h/s\r\nlength7=-1\r\nFile1234567890=x.mp3\r\nFile=x.mp3\r\nFile+3=x.mp3\r\nTitle9=no file\r\n";
        assert_eq!(
            pls(text),
            [item(Location::Url("http://h/s".into()), None, Some(10)), item(base("b.mp3"), Some("Seven"), None)]
        );
    }

    #[test]
    fn pls_without_header_or_count() {
        assert_eq!(pls(b"\xef\xbb\xbfFile1=a.mp3\n"), [item(base("a.mp3"), None, None)]);
    }

    #[test]
    fn hostile_input_is_bounded() {
        let long = "a".repeat(10 * 1024 * 1024);
        let text = format!("#EXTINF:1,t\n{long}\nb.mp3\nFile1={long}\nFile2=c.mp3\n");
        assert_eq!(m3u(format!("#EXTINF:1,t\n{long}\nb.mp3").as_bytes()), [item(base("b.mp3"), None, None)]);
        assert_eq!(pls(text.as_bytes()), [item(base("c.mp3"), None, None)]);

        // A fixed-seed generator stands in for random binary data.
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let noise: Vec<u8> = (0..1_000_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        m3u(&noise);
        pls(&noise);
    }

    #[test]
    fn entry_count_is_capped() {
        let text = "a\n".repeat(MAX_ENTRIES + 5);
        assert_eq!(m3u(text.as_bytes()).len(), MAX_ENTRIES);
        let text: String = (0..MAX_ENTRIES + 5).rev().map(|n| format!("File{n}=a{n}\n")).collect();
        let got = pls(text.as_bytes());
        assert_eq!(got.len(), MAX_ENTRIES);
        assert_eq!(got[0].location, base("a0"));
    }

    fn sample(root: &Path) -> Vec<PlaylistItem> {
        vec![
            item(file(root.join("a b.mp3")), Some("Artist - Title, with = signs"), Some(61)),
            item(file(root.join("sub").join("café.ogg")), None, None),
            item(Location::Url("https://example.com/stream?a=b".into()), Some("Radio"), None),
            item(file(root.join("d.flac")), None, Some(5)),
        ]
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let items = sample(dir.path());
        for name in ["list.m3u", "list.m3u8", "list.pls", "list.unknown"] {
            let path = dir.path().join(name);
            save(&path, &[]).unwrap();
            save(&path, &items).unwrap();
            assert_eq!(load(&path).unwrap(), items, "{name}");
        }
        // No temp files are left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    }

    #[test]
    fn serialized_layout() {
        let items = [item(file("#1.mp3"), Some("T"), None), item(file("b.mp3"), None, None)];
        assert_eq!(serialize(&items, PlaylistFormat::M3u), "#EXTM3U\n#EXTINF:-1,T\n./#1.mp3\nb.mp3\n");
        assert_eq!(
            serialize(&items, PlaylistFormat::Pls),
            "[playlist]\nFile1=#1.mp3\nTitle1=T\nLength1=-1\nFile2=b.mp3\nLength2=-1\nNumberOfEntries=2\nVersion=2\n"
        );
    }

    #[test]
    fn line_breaks_cannot_inject_entries() {
        let items = [item(file("a\nevil.mp3"), Some("t\r\nFile2=evil\nevil"), Some(1))];
        for format in [PlaylistFormat::M3u, PlaylistFormat::Pls] {
            assert_eq!(parse(serialize(&items, format).as_bytes(), format, Path::new("base")).len(), 1);
        }
    }

    #[test]
    fn load_and_save_errors() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&dir.path().join("gone.m3u")).is_err());
        assert!(load(dir.path()).is_err());
        let big = dir.path().join("big.m3u");
        File::create(&big).unwrap().set_len(MAX_FILE_BYTES + 1).unwrap();
        assert!(load(&big).is_err());
        assert!(save(&dir.path().join("gone").join("a.m3u"), &[]).is_err());
        let folder = dir.path().join("folder.m3u");
        fs::create_dir(&folder).unwrap();
        assert!(save(&folder, &[]).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
