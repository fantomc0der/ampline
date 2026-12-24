//! Finding audio and playlist files on disk.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use crate::core::{AUDIO_EXTENSIONS, PLAYLIST_EXTENSIONS};

/// Deepest folder level below the scanned one that is still read.
const MAX_DEPTH: usize = 64;

/// Most files one scan returns.
const MAX_FILES: usize = 200_000;

/// True when the extension, in any case, is one the decoder can play.
pub fn is_audio_file(path: &Path) -> bool {
    has_extension(path, AUDIO_EXTENSIONS)
}

/// True when the extension, in any case, is a playlist format.
pub fn is_playlist_file(path: &Path) -> bool {
    has_extension(path, PLAYLIST_EXTENSIONS)
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.iter().any(|known| ext.eq_ignore_ascii_case(known)))
}

/// Audio files under `dir`, natural-sorted by path, folders walked depth first.
/// Never fails: unreadable folders are skipped. Links to folders are not followed.
pub fn scan_dir(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(dir, recursive, 0, &mut found);
    found
}

fn walk(dir: &Path, recursive: bool, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read
        .filter_map(Result::ok)
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry))
        .collect();
    entries.sort_by(|a, b| natural_cmp(&a.0, &b.0));

    for (_, entry) in entries {
        if found.len() >= MAX_FILES {
            return;
        }
        // Does not traverse links: symlinks and junctions report neither file nor folder.
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            if recursive && depth < MAX_DEPTH {
                walk(&path, recursive, depth + 1, found);
            }
        } else if is_audio_file(&path)
            && (kind.is_file() || kind.is_symlink() && fs::metadata(&path).is_ok_and(|m| m.is_file()))
        {
            found.push(path);
        }
    }
}

/// Case-insensitive ordering that compares digit runs by value ("track 2" before "track 10").
/// Strings that differ only in case or leading zeros are ordered by their bytes.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a, b);
    loop {
        let (Some(l), Some(r)) = (left.chars().next(), right.chars().next()) else {
            return left.len().cmp(&right.len()).then_with(|| a.cmp(b));
        };
        let order = if l.is_ascii_digit() && r.is_ascii_digit() {
            let (x, left_rest) = split_digits(left);
            let (y, right_rest) = split_digits(right);
            (left, right) = (left_rest, right_rest);
            let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            left = &left[l.len_utf8()..];
            right = &right[r.len_utf8()..];
            l.to_lowercase().cmp(r.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

fn split_digits(text: &str) -> (&str, &str) {
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    text.split_at(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, name: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }

    fn names(root: &Path, recursive: bool) -> Vec<String> {
        scan_dir(root, recursive)
            .iter()
            .map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn extensions_are_case_insensitive() {
        assert!(is_audio_file(Path::new("a.MP3")));
        assert!(is_audio_file(Path::new("a.Flac")));
        assert!(!is_audio_file(Path::new("a.txt")));
        assert!(!is_audio_file(Path::new("mp3")));
        assert!(is_playlist_file(Path::new("a.M3U8")));
        assert!(!is_playlist_file(Path::new("a.mp3")));
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("track 2", "Track 10"), Ordering::Less);
        assert_eq!(natural_cmp("a007", "a8"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ABD"), Ordering::Less);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("x99999999999999999999999", "x100000000000000000000000"), Ordering::Less);
        assert_eq!(natural_cmp("same", "same"), Ordering::Equal);
        assert_ne!(natural_cmp("a01", "a1"), Ordering::Equal);
    }

    #[test]
    fn scan_filters_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["10.mp3", "2.MP3", "cover.jpg", "list.m3u", "b/1.ogg", "B side/x.flac", "a/deep/er/z.wav"] {
            touch(dir.path(), name);
        }
        fs::create_dir(dir.path().join("folder.mp3")).unwrap();
        assert_eq!(names(dir.path(), false), ["2.MP3", "10.mp3"]);
        assert_eq!(
            names(dir.path(), true),
            ["2.MP3", "10.mp3", "a/deep/er/z.wav", "b/1.ogg", "B side/x.flac"]
        );
    }

    #[test]
    fn missing_folder_and_file_give_nothing() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.mp3");
        assert!(scan_dir(&dir.path().join("gone"), true).is_empty());
        assert!(scan_dir(&dir.path().join("a.mp3"), true).is_empty());
    }

    fn link_dir(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        {
            // Junctions need no privilege, unlike symlinks.
            std::os::windows::fs::symlink_dir(target, link).is_ok()
                || std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .args([link, target])
                    .output()
                    .is_ok_and(|out| out.status.success())
        }
    }

    #[test]
    fn directory_loop_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "sub/a.mp3");
        if !link_dir(dir.path(), &dir.path().join("sub").join("loop")) {
            return;
        }
        assert_eq!(names(dir.path(), true), ["sub/a.mp3"]);
    }
}
