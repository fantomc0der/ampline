//! Tag reading and display titles.
//!
//! All text returned from here is safe to draw in a terminal.

use std::iter::Peekable;
use std::path::Path;
use std::str::Chars;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};

use crate::core::Location;

/// Most characters kept of any one piece of text.
const MAX_TEXT_CHARS: usize = 1_024;

/// Tags and audio properties of one file. Missing values are `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagInfo {
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub genre: Option<String>,
    pub track: Option<u32>,
    pub comment: Option<String>,
    pub duration: Option<Duration>,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
}

/// Reads tags and audio properties. Errors when the file cannot be read or is not a known format.
pub fn read_tags(path: &Path) -> anyhow::Result<TagInfo> {
    let metadata = std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
    // Opening a pipe or device could block forever.
    if !metadata.is_file() {
        bail!("not a regular file: {}", path.display());
    }
    // A parser bug triggered by a malformed file must not take the player down.
    let file = std::panic::catch_unwind(|| parse_file(path))
        .map_err(|_| anyhow!("tag parser failed on {}", path.display()))??;
    Ok(tag_info(&file))
}

fn parse_file(path: &Path) -> anyhow::Result<TaggedFile> {
    let file = Probe::open(path)?
        .options(ParseOptions::new().read_cover_art(false))
        .guess_file_type()?
        .read()?;
    Ok(file)
}

fn tag_info(file: &TaggedFile) -> TagInfo {
    // The format's primary tag wins; other tags fill in what it lacks.
    let tags: Vec<&Tag> = file.primary_tag().into_iter().chain(file.tags()).collect();
    let text = |get: &dyn Fn(&Tag) -> Option<String>| {
        tags.iter().find_map(|tag| get(tag).and_then(|value| tag_text(&value)))
    };
    let properties = file.properties();

    TagInfo {
        artist: text(&|tag| tag.artist().map(Into::into)),
        title: text(&|tag| tag.title().map(Into::into)),
        album: text(&|tag| tag.album().map(Into::into)),
        year: text(&|tag| {
            tag.date()
                .filter(|date| date.year > 0)
                .map(|date| date.year.to_string())
                .or_else(|| tag.get_string(ItemKey::Year).map(str::to_string))
        }),
        genre: text(&|tag| tag.genre().map(Into::into)),
        track: tags.iter().find_map(|tag| tag.track()).filter(|&track| track > 0),
        comment: text(&|tag| tag.comment().map(Into::into)),
        duration: Some(properties.duration()).filter(|duration| !duration.is_zero()),
        bitrate_kbps: properties.audio_bitrate().or(properties.overall_bitrate()).filter(|&rate| rate > 0),
        sample_rate: properties.sample_rate().filter(|&rate| rate > 0),
        channels: properties.channels().filter(|&channels| channels > 0),
    }
}

fn tag_text(value: &str) -> Option<String> {
    Some(cap_text(clean_text(value))).filter(|text| !text.is_empty())
}

/// Truncates to the longest text length kept, without leaving a trailing space.
pub(super) fn cap_text(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
        text.truncate(end);
        text.truncate(text.trim_end().len());
    }
    text
}

/// "Artist - Title" when both exist, the title alone when only it exists, otherwise the fallback.
pub fn display_title(tags: &TagInfo, fallback: &str) -> String {
    match (&tags.artist, &tags.title) {
        (Some(artist), Some(title)) => format!("{artist} - {title}"),
        (None, Some(title)) => title.clone(),
        _ => fallback.to_string(),
    }
}

/// The file name without its extension, with underscores and "%20" turned into spaces.
/// For URLs, the last path segment or the host.
pub fn fallback_title(location: &Location) -> String {
    let name = match location {
        Location::File(path) => path
            .file_stem()
            .map_or_else(|| path.to_string_lossy().into_owned(), |stem| stem.to_string_lossy().into_owned()),
        Location::Url(url) => url_name(url).to_string(),
        Location::Spotify(uri) => uri.clone(),
    };
    let title = cap_text(clean_text(&name.replace("%20", " ").replace('_', " ")));
    if title.is_empty() { cap_text(clean_text(&location.to_string())) } else { title }
}

fn url_name(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    path.rsplit('/').find(|segment| !segment.is_empty()).unwrap_or(host)
}

/// Removes control characters (including ESC and other C0/C1 codes), collapses whitespace runs,
/// trims. Terminal escape sequences are removed whole, so no parameter bytes are left behind.
pub fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape(&mut chars),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => skip_control_string(&mut chars),
            c if c.is_whitespace() => space = true,
            c if c.is_control() => {}
            c => {
                if space && !out.is_empty() {
                    out.push(' ');
                }
                space = false;
                out.push(c);
            }
        }
    }
    out
}

/// Consumes what follows an ESC.
fn skip_escape(chars: &mut Peekable<Chars>) {
    match chars.peek() {
        Some('[') => {
            chars.next();
            skip_csi(chars);
        }
        Some(']' | 'P' | 'X' | '^' | '_') => {
            chars.next();
            skip_control_string(chars);
        }
        _ => {
            while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
            chars.next_if(|c| ('0'..='~').contains(c));
        }
    }
}

/// Consumes the parameters, intermediates and final byte of a control sequence.
fn skip_csi(chars: &mut Peekable<Chars>) {
    while chars.next_if(|c| (' '..='?').contains(c)).is_some() {}
    chars.next_if(|c| ('@'..='~').contains(c));
}

/// Consumes the payload of an OSC, DCS or similar string and its terminator. A string without a
/// terminator is left in place as plain text. Stopping at any control character keeps this linear.
fn skip_control_string(chars: &mut Peekable<Chars>) {
    let mut ahead = chars.clone();
    while ahead.next_if(|c| !c.is_control()).is_some() {}
    match ahead.next() {
        Some('\u{7}' | '\u{9c}') => *chars = ahead,
        Some('\u{1b}') if ahead.next_if_eq(&'\\').is_some() => *chars = ahead,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use lofty::config::WriteOptions;
    use lofty::tag::{TagExt, TagType};

    use super::*;

    /// One second of 8 kHz mono 16-bit silence.
    fn write_wav(path: &Path) {
        let data_len: u32 = 16_000;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8_000u32.to_le_bytes());
        bytes.extend_from_slice(&16_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.resize(bytes.len() + data_len as usize, 0);
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn reads_written_tags_and_strips_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tagged.wav");
        write_wav(&path);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_artist("\u{1b}[31mThe Artist\u{1b}[0m".into());
        tag.set_title("A\u{7} Title\u{1b}]0;owned\u{7}\r\n".into());
        tag.set_album("Album".into());
        tag.set_genre("Rock".into());
        tag.set_comment("x".repeat(5_000));
        tag.set_track(7);
        tag.insert_text(ItemKey::RecordingDate, "1999-05-01".into());
        tag.save_to_path(&path, WriteOptions::default()).unwrap();

        let tags = read_tags(&path).unwrap();
        assert_eq!(tags.artist.as_deref(), Some("The Artist"));
        assert_eq!(tags.title.as_deref(), Some("A Title"));
        assert_eq!(tags.album.as_deref(), Some("Album"));
        assert_eq!(tags.genre.as_deref(), Some("Rock"));
        assert_eq!(tags.year.as_deref(), Some("1999"));
        assert_eq!(tags.track, Some(7));
        assert_eq!(tags.comment.map(|c| c.len()), Some(MAX_TEXT_CHARS));
        assert_eq!(tags.sample_rate, Some(8_000));
        assert_eq!(tags.channels, Some(1));
        let title = display_title(&read_tags(&path).unwrap(), "fallback");
        assert_eq!(title, "The Artist - A Title");
    }

    #[test]
    fn untagged_file_has_properties_and_falls_back_to_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my_song%20two.wav");
        write_wav(&path);
        let tags = read_tags(&path).unwrap();
        assert_eq!((&tags.artist, &tags.title), (&None, &None));
        assert_eq!(tags.duration, Some(Duration::from_secs(1)));
        assert_eq!(tags.bitrate_kbps, Some(128));
        let fallback = fallback_title(&Location::File(path));
        assert_eq!(display_title(&tags, &fallback), "my song two");
    }

    #[test]
    fn bad_files_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.mp3");
        fs::write(&empty, b"").unwrap();
        let text = dir.path().join("text.mp3");
        fs::write(&text, "this is not audio\n".repeat(100)).unwrap();
        let truncated = dir.path().join("cut.flac");
        fs::write(&truncated, b"fLaC\0\xff\xff\xff").unwrap();
        for path in [empty, text, truncated, dir.path().to_path_buf(), dir.path().join("gone.mp3")] {
            assert!(read_tags(&path).is_err(), "{}", path.display());
        }
    }

    #[test]
    fn display_title_uses_what_exists() {
        let mut tags = TagInfo { title: Some("T".into()), ..Default::default() };
        assert_eq!(display_title(&tags, "f"), "T");
        tags = TagInfo { artist: Some("A".into()), ..Default::default() };
        assert_eq!(display_title(&tags, "f"), "f");
    }

    #[test]
    fn fallback_titles() {
        let file = |p: &str| fallback_title(&Location::File(PathBuf::from(p)));
        assert_eq!(file("dir/01_Intro.v2.mp3"), "01 Intro.v2");
        assert_eq!(file("dir/a\u{1b}[2Jb.mp3"), "ab");
        let url = |u: &str| fallback_title(&Location::Url(u.into()));
        assert_eq!(url("http://host/path/My%20Song.mp3?x=/y#z"), "My Song.mp3");
        assert_eq!(url("https://user:pw@radio.example:8000/"), "radio.example:8000");
        assert_eq!(url("http://radio.example"), "radio.example");
    }

    #[test]
    fn clean_text_removes_controls_and_sequences() {
        assert_eq!(clean_text("  a \t\r\n  b  "), "a b");
        assert_eq!(clean_text("\u{1b}[1;31mred\u{1b}[0m"), "red");
        assert_eq!(clean_text("\u{9b}31mred\u{0}\u{7f}\u{8f}"), "red");
        assert_eq!(clean_text("a\u{1b}]8;;http://x\u{1b}\\b\u{1b}(Bc\u{1b}"), "abc");
        assert_eq!(clean_text("\u{1b}]never ends"), "never ends");
        let hostile = "\u{1b}]".repeat(200_000);
        assert_eq!(clean_text(&hostile), "");
    }
}
