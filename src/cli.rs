//! Command-line argument parsing.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

pub const USAGE: &str = "\
Usage: ampline [OPTIONS] [ITEM]...

Items are audio files, folders, playlists (.m3u, .m3u8, .pls) or http(s) stream URLs.
With items, they replace the saved playlist and playback starts. Without items,
the playlist from the last session is restored.

Options:
  -e, --enqueue          Append the items to the saved playlist instead of replacing it
      --theme <NAME>     Color theme to use for this session
      --config-dir <DIR> Read and write settings in DIR instead of the user config folder
      --null-audio       Run without a sound device (silent playback clock)
      --no-mouse         Do not capture the mouse
  -h, --help             Print this help
  -V, --version          Print the version

Press F1 inside the player for the key reference.";

/// Parsed command line.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Args {
    pub items: Vec<OsString>,
    pub enqueue: bool,
    pub theme: Option<String>,
    pub config_dir: Option<PathBuf>,
    pub null_audio: bool,
    pub no_mouse: bool,
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Args),
    Help,
    Version,
}

/// A command line that cannot be accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgError {
    UnknownOption(String),
    MissingValue(&'static str),
    UnexpectedValue(String),
}

impl fmt::Display for ArgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgError::UnknownOption(option) => write!(f, "unknown option '{option}'"),
            ArgError::MissingValue(option) => write!(f, "option '{option}' needs a value"),
            ArgError::UnexpectedValue(option) => write!(f, "option '{option}' takes no value"),
        }
    }
}

impl std::error::Error for ArgError {}

/// Parses the arguments after the program name.
pub fn parse<I>(args: I) -> Result<Parsed, ArgError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut out = Args::default();
    let mut iter = args.into_iter();
    let mut options_ended = false;

    while let Some(arg) = iter.next() {
        if options_ended {
            out.items.push(arg);
            continue;
        }
        // Anything that is not valid Unicode cannot be an option; treat it as an item.
        let Some(text) = arg.to_str() else {
            out.items.push(arg);
            continue;
        };
        if text == "--" {
            options_ended = true;
            continue;
        }
        if !text.starts_with('-') || text == "-" {
            out.items.push(arg);
            continue;
        }

        let (name, inline) = match text.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (text, None),
        };
        match name {
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            "-e" | "--enqueue" => flag(name, &inline, &mut out.enqueue)?,
            "--null-audio" => flag(name, &inline, &mut out.null_audio)?,
            "--no-mouse" => flag(name, &inline, &mut out.no_mouse)?,
            "--theme" => {
                let value = value(inline, &mut iter, "--theme")?;
                out.theme = Some(value.to_string_lossy().into_owned());
            }
            "--config-dir" => {
                let value = value(inline, &mut iter, "--config-dir")?;
                out.config_dir = Some(PathBuf::from(value));
            }
            _ => return Err(ArgError::UnknownOption(name.to_string())),
        }
    }
    Ok(Parsed::Run(out))
}

fn flag(name: &str, inline: &Option<String>, target: &mut bool) -> Result<(), ArgError> {
    if inline.is_some() {
        return Err(ArgError::UnexpectedValue(name.to_string()));
    }
    *target = true;
    Ok(())
}

fn value<I>(inline: Option<String>, iter: &mut I, name: &'static str) -> Result<OsString, ArgError>
where
    I: Iterator<Item = OsString>,
{
    let value = match inline {
        Some(value) => OsString::from(value),
        None => iter.next().ok_or(ArgError::MissingValue(name))?,
    };
    if value.is_empty() {
        return Err(ArgError::MissingValue(name));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Parsed, ArgError> {
        parse(args.iter().map(OsString::from))
    }

    fn args(args: &[&str]) -> Args {
        match run(args) {
            Ok(Parsed::Run(args)) => args,
            other => panic!("expected a run, got {other:?}"),
        }
    }

    #[test]
    fn no_arguments_gives_defaults() {
        assert_eq!(args(&[]), Args::default());
    }

    #[test]
    fn help_and_version_win_over_everything_before_them() {
        assert_eq!(run(&["a.mp3", "--help"]), Ok(Parsed::Help));
        assert_eq!(run(&["-V"]), Ok(Parsed::Version));
        assert_eq!(run(&["--version"]), Ok(Parsed::Version));
        assert_eq!(run(&["-h"]), Ok(Parsed::Help));
    }

    #[test]
    fn unknown_option_is_rejected() {
        assert_eq!(run(&["--bogus"]), Err(ArgError::UnknownOption("--bogus".into())));
        assert_eq!(run(&["-x"]), Err(ArgError::UnknownOption("-x".into())));
        assert_eq!(run(&["--bogus=1"]), Err(ArgError::UnknownOption("--bogus".into())));
    }

    #[test]
    fn items_keep_spaces_and_non_ascii_text() {
        let parsed = args(&["My Music/Sigur Rós - Hoppípolla.mp3", "日本語 フォルダ", "https://radio.example/stream"]);
        assert_eq!(
            parsed.items,
            vec![
                OsString::from("My Music/Sigur Rós - Hoppípolla.mp3"),
                OsString::from("日本語 フォルダ"),
                OsString::from("https://radio.example/stream"),
            ]
        );
    }

    #[test]
    fn double_dash_ends_option_parsing() {
        let parsed = args(&["--enqueue", "--", "--help", "-weird name.mp3", "--"]);
        assert!(parsed.enqueue);
        assert_eq!(
            parsed.items,
            vec![OsString::from("--help"), OsString::from("-weird name.mp3"), OsString::from("--")]
        );
    }

    #[test]
    fn single_dash_is_an_item() {
        assert_eq!(args(&["-"]).items, vec![OsString::from("-")]);
    }

    #[test]
    fn theme_takes_a_separate_or_inline_value() {
        assert_eq!(args(&["--theme", "amber"]).theme.as_deref(), Some("amber"));
        assert_eq!(args(&["--theme=ice"]).theme.as_deref(), Some("ice"));
    }

    #[test]
    fn missing_values_are_reported() {
        assert_eq!(run(&["--theme"]), Err(ArgError::MissingValue("--theme")));
        assert_eq!(run(&["--theme="]), Err(ArgError::MissingValue("--theme")));
        assert_eq!(run(&["a.mp3", "--config-dir"]), Err(ArgError::MissingValue("--config-dir")));
    }

    #[test]
    fn flags_reject_inline_values() {
        assert_eq!(run(&["--enqueue=yes"]), Err(ArgError::UnexpectedValue("--enqueue".into())));
        assert_eq!(run(&["--no-mouse=1"]), Err(ArgError::UnexpectedValue("--no-mouse".into())));
    }

    #[test]
    fn all_flags_and_config_dir() {
        let parsed = args(&["-e", "--null-audio", "--no-mouse", "--config-dir", "C:\\cfg dir", "x.flac"]);
        assert!(parsed.enqueue && parsed.null_audio && parsed.no_mouse);
        assert_eq!(parsed.config_dir, Some(PathBuf::from("C:\\cfg dir")));
        assert_eq!(parsed.items, vec![OsString::from("x.flac")]);
    }

    #[cfg(windows)]
    #[test]
    fn invalid_unicode_argument_is_kept_as_an_item() {
        use std::os::windows::ffi::OsStringExt;
        let bad = OsString::from_wide(&[0x0041, 0xD800, 0x0042]);
        let parsed = parse(vec![bad.clone()]).unwrap();
        assert_eq!(parsed, Parsed::Run(Args { items: vec![bad], ..Default::default() }));
    }

    #[test]
    fn usage_mentions_every_option() {
        for option in ["--enqueue", "--theme", "--config-dir", "--null-audio", "--no-mouse", "--help", "--version"] {
            assert!(USAGE.contains(option), "usage is missing {option}");
        }
    }
}
