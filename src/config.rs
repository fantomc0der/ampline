//! Settings and session state, persisted as `ampline.toml` in the config folder.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use toml::{Table, Value};

use crate::core::{EQ_BANDS, EQ_MAX_DB, EqSettings, Preset};

/// File name of the configuration inside the config folder.
pub const CONFIG_FILE: &str = "ampline.toml";
/// File name of the session playlist inside the config folder.
pub const PLAYLIST_FILE: &str = "ampline.m3u8";

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PRESETS: usize = 256;
const MAX_AUTO_PRESETS: usize = 4096;
const MAX_PRESET_NAME_CHARS: usize = 64;
const MAX_THEME_CHARS: usize = 32;
/// Upper bound of `position_secs`, which keeps it convertible to a `Duration`.
const MAX_POSITION_SECS: f64 = 1e9;

/// What the visualizer shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisMode {
    /// Spectrum analyzer bars.
    #[default]
    Spectrum,
    /// Oscilloscope trace.
    Scope,
    /// No visualizer.
    Off,
}

/// How the bars of the spectrum analyzer are colored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisStyle {
    /// Each height has its color, so a tall bar runs through all of them.
    #[default]
    Normal,
    /// The colors follow the tip of each bar.
    Fire,
    /// Each bar has the one color of its height.
    Line,
}

/// How the oscilloscope trace is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScopeStyle {
    Dots,
    #[default]
    Lines,
    /// Filled between the trace and the center line.
    Solid,
}

/// How quickly visualizer bars and peak markers fall.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FalloffSpeed {
    Slower,
    Slow,
    #[default]
    Moderate,
    Fast,
    Faster,
}

/// Everything that is remembered between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Volume in percent, `0..=100`.
    #[serde(deserialize_with = "lenient_int")]
    pub volume: u8,
    /// Balance, `-100` (left) to `100` (right).
    #[serde(deserialize_with = "lenient_int")]
    pub balance: i8,
    pub shuffle: bool,
    pub repeat: bool,
    /// Stay on a finished track instead of advancing.
    pub manual_advance: bool,
    /// Show remaining instead of elapsed time.
    pub time_remaining: bool,
    /// Volume change per key press in percent, `1..=20`.
    #[serde(deserialize_with = "lenient_int")]
    pub volume_step: u8,
    /// Seek distance per key press in seconds, `1..=120`.
    #[serde(deserialize_with = "lenient_int")]
    pub seek_step_secs: u8,
    /// Length of stop-with-fade in milliseconds, `100..=10000`.
    #[serde(deserialize_with = "lenient_int")]
    pub fade_out_ms: u16,
    /// Playlist row to restore.
    #[serde(deserialize_with = "lenient_index", skip_serializing_if = "Option::is_none")]
    pub current_index: Option<usize>,
    /// Offset in the current track in seconds.
    pub position_secs: f64,
    /// Restore the offset as well as the track.
    pub resume_position: bool,
    /// Folder the file browser showed last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_dir: Option<PathBuf>,
    pub theme: String,
    pub show_equalizer: bool,
    pub show_playlist: bool,
    /// One-line "shade" mode.
    pub compact: bool,
    pub vis_mode: VisMode,
    pub vis_peaks: bool,
    pub vis_style: VisStyle,
    pub scope_style: ScopeStyle,
    pub vis_falloff: FalloffSpeed,
    pub peak_falloff: FalloffSpeed,
    pub mouse: bool,
    pub eq: EqConfig,
    /// Presets saved by the user.
    pub presets: Vec<Preset>,
    /// Per-track presets keyed by track file name, used by EQ "auto".
    pub auto_presets: BTreeMap<String, Preset>,
}

/// Equalizer state as stored in the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqConfig {
    pub enabled: bool,
    pub auto: bool,
    pub preamp_db: f32,
    /// One gain per band, low to high.
    #[serde(deserialize_with = "lenient_bands")]
    pub bands_db: Vec<f32>,
}

impl Default for EqConfig {
    fn default() -> Self {
        EqConfig::from_settings(&EqSettings::default())
    }
}

impl EqConfig {
    /// Converts to engine settings. Missing bands are 0 dB and all gains are in range.
    pub fn to_settings(&self) -> EqSettings {
        let mut bands_db = [0.0; EQ_BANDS];
        for (band, db) in bands_db.iter_mut().zip(&self.bands_db) {
            *band = *db;
        }
        EqSettings { enabled: self.enabled, auto: self.auto, preamp_db: self.preamp_db, bands_db }.sanitized()
    }

    /// Captures engine settings for saving.
    pub fn from_settings(eq: &EqSettings) -> EqConfig {
        EqConfig { enabled: eq.enabled, auto: eq.auto, preamp_db: eq.preamp_db, bands_db: eq.bands_db.to_vec() }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            volume: 78,
            balance: 0,
            shuffle: false,
            repeat: false,
            manual_advance: false,
            time_remaining: false,
            volume_step: 2,
            seek_step_secs: 5,
            fade_out_ms: 2000,
            current_index: None,
            position_secs: 0.0,
            resume_position: false,
            last_dir: None,
            theme: "classic".to_string(),
            show_equalizer: true,
            show_playlist: true,
            compact: false,
            vis_mode: VisMode::default(),
            vis_peaks: true,
            vis_style: VisStyle::default(),
            scope_style: ScopeStyle::default(),
            vis_falloff: FalloffSpeed::default(),
            peak_falloff: FalloffSpeed::Slow,
            mouse: true,
            eq: EqConfig::default(),
            presets: Vec::new(),
            auto_presets: BTreeMap::new(),
        }
    }
}

/// What happened while loading, for the UI to show once.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadNote {
    /// There was no config file.
    Defaults,
    /// The file was read.
    Loaded,
    /// The file was unusable. It was moved to `backup`, unless `error` says that failed.
    Corrupt { backup: PathBuf, error: String },
}

impl Config {
    /// The folder to use: the override when given, else the per-user config folder
    /// for "ampline", else the current folder.
    pub fn dir(override_dir: Option<&Path>) -> PathBuf {
        if let Some(dir) = override_dir {
            return dir.to_path_buf();
        }
        directories::ProjectDirs::from("", "", "ampline")
            .map(|dirs| dirs.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Loads `dir/ampline.toml`. Never fails: a missing file gives defaults, a file that
    /// does not parse is renamed to `ampline.toml.bak` (replacing an older backup) and
    /// defaults are returned. The result is always sanitized.
    pub fn load(dir: &Path) -> (Config, LoadNote) {
        let path = dir.join(CONFIG_FILE);
        let error = match read_config(&path) {
            Ok(config) => return (config, LoadNote::Loaded),
            Err(ReadError::Missing) => return (Config::default(), LoadNote::Defaults),
            Err(ReadError::Unusable(error)) => error,
        };
        let backup = dir.join(format!("{CONFIG_FILE}.bak"));
        // A folder in the file's place is left alone: it holds no settings to back up.
        let failed = if path.is_dir() { None } else { fs::rename(&path, &backup).err() };
        let error = match failed {
            Some(e) => format!("{error} (could not back up the file: {e})"),
            None => error,
        };
        (Config::default(), LoadNote::Corrupt { backup, error })
    }

    /// Creates the folder if needed and writes atomically: `ampline.toml.tmp` in the same
    /// folder, flushed, then renamed over the file.
    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        let mut config = self.clone();
        config.sanitize();
        // TOML strings are UTF-8, so a folder that is not cannot be stored.
        config.last_dir = config.last_dir.filter(|d| d.to_str().is_some());
        let text = toml::to_string_pretty(&config).context("could not encode the configuration")?;

        fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
        let path = dir.join(CONFIG_FILE);
        let tmp = dir.join(format!("{CONFIG_FILE}.tmp"));
        let written = write_synced(&tmp, text.as_bytes()).and_then(|()| fs::rename(&tmp, &path));
        if written.is_err() {
            // Best effort: the write error is the one worth reporting.
            let _ = fs::remove_file(&tmp);
        }
        written.with_context(|| format!("could not save {}", path.display()))
    }

    /// Forces every field into its valid range.
    pub fn sanitize(&mut self) {
        self.volume = self.volume.min(100);
        self.balance = self.balance.clamp(-100, 100);
        self.volume_step = self.volume_step.clamp(1, 20);
        self.seek_step_secs = self.seek_step_secs.clamp(1, 120);
        self.fade_out_ms = self.fade_out_ms.clamp(100, 10_000);
        // TOML integers are signed 64-bit.
        self.current_index = self.current_index.map(|i| i.min(isize::MAX as usize));
        self.position_secs = if self.position_secs.is_finite() && self.position_secs > 0.0 {
            self.position_secs.min(MAX_POSITION_SECS)
        } else {
            0.0
        };

        self.theme = self.theme.chars().filter(|c| !c.is_control()).take(MAX_THEME_CHARS).collect();
        if self.theme.is_empty() {
            self.theme = Config::default().theme;
        }

        self.eq.preamp_db = sanitize_db(self.eq.preamp_db);
        self.eq.bands_db.resize(EQ_BANDS, 0.0);
        for band in &mut self.eq.bands_db {
            *band = sanitize_db(*band);
        }

        self.presets.retain_mut(sanitize_preset);
        self.presets.truncate(MAX_PRESETS);
        self.auto_presets.retain(|_, preset| sanitize_preset(preset));
        if let Some(first_excess) = self.auto_presets.keys().nth(MAX_AUTO_PRESETS).cloned() {
            self.auto_presets.split_off(&first_excess);
        }
    }
}

fn sanitize_db(db: f32) -> f32 {
    if db.is_finite() { db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 }
}

/// Cleans a preset in place. Returns false when it has no usable name.
fn sanitize_preset(preset: &mut Preset) -> bool {
    let printable: String = preset.name.chars().filter(|c| !c.is_control()).collect();
    let capped: String = printable.trim().chars().take(MAX_PRESET_NAME_CHARS).collect();
    preset.name = capped.trim_end().to_string();
    preset.preamp_db = sanitize_db(preset.preamp_db);
    for band in &mut preset.bands_db {
        *band = sanitize_db(*band);
    }
    !preset.name.is_empty()
}

enum ReadError {
    Missing,
    Unusable(String),
}

fn read_config(path: &Path) -> Result<Config, ReadError> {
    let unusable = |e: &dyn std::fmt::Display| ReadError::Unusable(e.to_string());
    let file = File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => ReadError::Missing,
        _ => unusable(&e),
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| unusable(&e))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(unusable(&"the file is larger than 4 MiB"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| unusable(&e))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let table: Table = toml::from_str(text).map_err(|e| unusable(&e))?;
    let mut config: Config = Value::Table(usable_entries(table)).try_into().map_err(|e| unusable(&e))?;
    config.sanitize();
    Ok(config)
}

/// Drops every value of the wrong type, so that it falls back to its default without
/// taking the rest of the file with it.
fn usable_entries(mut table: Table) -> Table {
    // An `eq` that is not a table is dropped.
    if let Some(Value::Table(eq)) = table.remove("eq") {
        table.insert("eq".into(), Value::Table(keys_that_load::<EqConfig>(eq)));
    }
    if let Some(Value::Array(presets)) = table.get_mut("presets") {
        *presets = std::mem::take(presets).into_iter().filter_map(usable_preset).collect();
    }
    if let Some(Value::Table(presets)) = table.get_mut("auto_presets") {
        *presets = std::mem::take(presets)
            .into_iter()
            .filter_map(|(track, preset)| Some((track, usable_preset(preset)?)))
            .collect();
    }
    keys_that_load::<Config>(table)
}

/// Keeps the keys whose value `T` accepts. `T` must default every missing field.
fn keys_that_load<T: DeserializeOwned>(table: Table) -> Table {
    table
        .into_iter()
        .filter(|(key, value)| {
            let single = Table::from_iter([(key.clone(), value.clone())]);
            Value::Table(single).try_into::<T>().is_ok()
        })
        .collect()
}

/// Fills in missing gains and fixes the band count. `None` when it is still not a preset.
fn usable_preset(value: Value) -> Option<Value> {
    let Value::Table(mut preset) = value else { return None };
    preset.entry("preamp_db").or_insert(Value::Float(0.0));
    let bands = preset.entry("bands_db").or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(bands) = bands {
        bands.resize(EQ_BANDS, Value::Float(0.0));
    }
    let value = Value::Table(preset);
    value.clone().try_into::<Preset>().is_ok().then_some(value)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Number {
    Int(i64),
    Float(f64),
}

impl Number {
    /// The nearest integer, saturating. `None` when not finite.
    fn to_i64(&self) -> Option<i64> {
        match *self {
            Number::Int(n) => Some(n),
            Number::Float(x) => x.is_finite().then(|| x.round() as i64),
        }
    }
}

/// An integer type that out-of-range input saturates to.
trait Saturate: Sized {
    fn saturate(n: i64) -> Self;
}

macro_rules! saturate {
    ($($t:ty),*) => {$(
        impl Saturate for $t {
            fn saturate(n: i64) -> Self {
                n.clamp(<$t>::MIN.into(), <$t>::MAX.into()) as $t
            }
        }
    )*};
}
saturate!(u8, i8, u16);

fn lenient_int<'de, D: Deserializer<'de>, T: Saturate>(de: D) -> Result<T, D::Error> {
    let n = Number::deserialize(de)?.to_i64().ok_or_else(|| D::Error::custom("not a finite number"))?;
    Ok(T::saturate(n))
}

fn lenient_index<'de, D: Deserializer<'de>>(de: D) -> Result<Option<usize>, D::Error> {
    let n = Number::deserialize(de)?.to_i64();
    Ok(n.and_then(|n| usize::try_from(n).ok()))
}

/// Keeps band positions: an entry that is not a number becomes 0 dB.
fn lenient_bands<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<f32>, D::Error> {
    let values = Vec::<Value>::deserialize(de)?;
    Ok(values
        .iter()
        .map(|v| match v {
            Value::Integer(n) => *n as f32,
            Value::Float(x) => *x as f32,
            _ => 0.0,
        })
        .collect())
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn dir_with(contents: impl AsRef<[u8]>) -> TempDir {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join(CONFIG_FILE), contents).unwrap();
        dir
    }

    fn load_str(contents: &str) -> Config {
        let dir = dir_with(contents);
        let (config, note) = Config::load(dir.path());
        assert_eq!(note, LoadNote::Loaded);
        config
    }

    fn assert_corrupt(contents: &[u8]) {
        let dir = dir_with(contents);
        let (config, note) = Config::load(dir.path());
        assert_eq!(config, Config::default());
        let LoadNote::Corrupt { backup, error } = note else { panic!("expected Corrupt, got {note:?}") };
        assert_eq!(backup, dir.path().join("ampline.toml.bak"));
        assert!(!error.is_empty());
        assert_eq!(fs::read(backup).unwrap(), contents);
        assert!(!dir.path().join(CONFIG_FILE).exists());
    }

    fn preset(name: &str, db: f32) -> Preset {
        Preset { name: name.to_string(), preamp_db: db, bands_db: [-db; EQ_BANDS] }
    }

    fn non_default() -> Config {
        Config {
            volume: 33,
            balance: -41,
            shuffle: true,
            repeat: true,
            manual_advance: true,
            time_remaining: true,
            volume_step: 7,
            seek_step_secs: 30,
            fade_out_ms: 750,
            current_index: Some(12),
            position_secs: 93.625,
            resume_position: true,
            last_dir: Some(PathBuf::from("C:\\Müsik\\日本")),
            theme: "amber".to_string(),
            show_equalizer: false,
            show_playlist: false,
            compact: true,
            vis_mode: VisMode::Scope,
            vis_peaks: false,
            vis_style: VisStyle::Fire,
            scope_style: ScopeStyle::Solid,
            vis_falloff: FalloffSpeed::Faster,
            peak_falloff: FalloffSpeed::Slower,
            mouse: false,
            eq: EqConfig {
                enabled: true,
                auto: true,
                preamp_db: -3.3,
                bands_db: vec![1.1, -2.2, 3.3, -4.4, 5.5, -6.6, 7.7, -8.8, 9.9, -12.0],
            },
            presets: vec![preset("Rock «ö»", 2.5), preset("ジャズ", -1.5)],
            auto_presets: BTreeMap::from([("Sigur Rós - a.b.flac".to_string(), preset("né", 0.1))]),
        }
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new().unwrap();
        assert_eq!(Config::load(dir.path()), (Config::default(), LoadNote::Defaults));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(load_str(""), Config::default());
    }

    #[test]
    fn corrupt_files_are_backed_up() {
        assert_corrupt(b"volume = [");
        assert_corrupt(&[0x00, 0xff, 0xfe, 0x80, 0x13, 0x37, 0xc3, 0x28]);
        assert_corrupt(&vec![b'#'; MAX_FILE_BYTES as usize + 1]);
    }

    #[test]
    fn second_corrupt_load_replaces_the_backup() {
        let dir = dir_with("first [");
        Config::load(dir.path());
        fs::write(dir.path().join(CONFIG_FILE), "second [").unwrap();
        assert!(matches!(Config::load(dir.path()).1, LoadNote::Corrupt { .. }));
        assert_eq!(fs::read_to_string(dir.path().join("ampline.toml.bak")).unwrap(), "second [");
    }

    #[test]
    fn folder_in_place_of_the_file_is_reported_and_kept() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join(CONFIG_FILE)).unwrap();
        let (config, note) = Config::load(dir.path());
        assert_eq!(config, Config::default());
        assert!(matches!(note, LoadNote::Corrupt { .. }));
        assert!(dir.path().join(CONFIG_FILE).is_dir());
    }

    #[test]
    fn bom_is_accepted() {
        assert_eq!(load_str("\u{feff}volume = 5\n").volume, 5);
    }

    #[test]
    fn out_of_range_and_non_finite_values_are_clamped_or_reset() {
        let c = load_str(
            "volume = 900\nbalance = nan\nvolume_step = 0\nseek_step_secs = 9999\nfade_out_ms = -5\n\
             current_index = -1\nposition_secs = -inf\ntheme = \"\"\n\
             [eq]\npreamp_db = nan\nbands_db = [99, -99.0, inf]\n",
        );
        assert_eq!(c.volume, 100);
        assert_eq!(c.balance, 0);
        assert_eq!(c.volume_step, 1);
        assert_eq!(c.seek_step_secs, 120);
        assert_eq!(c.fade_out_ms, 100);
        assert_eq!(c.current_index, None);
        assert_eq!(c.position_secs, 0.0);
        assert_eq!(c.theme, "classic");
        assert_eq!(c.eq.preamp_db, 0.0);
        assert_eq!(c.eq.bands_db, [12.0, -12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);

        assert_eq!(load_str("balance = -900").balance, -100);
        assert_eq!(load_str("volume = -3").volume, 0);
        assert_eq!(load_str("volume = inf").volume, 78);
        assert_eq!(load_str("position_secs = nan").position_secs, 0.0);
        assert_eq!(load_str("position_secs = 1e300").position_secs, MAX_POSITION_SECS);
        assert_eq!(load_str("[eq]\nbands_db = [1, 2, 3]").eq.bands_db.len(), EQ_BANDS);
        assert_eq!(load_str(&format!("[eq]\nbands_db = [{}]", "1,".repeat(30))).eq.bands_db.len(), EQ_BANDS);
    }

    #[test]
    fn wrong_types_only_reset_their_own_key() {
        let c = load_str(
            "volume = \"loud\"\nshuffle = 3\nrepeat = true\nvis_mode = \"fireworks\"\n\
             current_index = \"two\"\ncompact = true\n\
             [eq]\nenabled = \"yes\"\nauto = true\nbands_db = [1, \"x\", 3]\n",
        );
        assert_eq!(c.volume, 78);
        assert!(!c.shuffle);
        assert!(c.repeat && c.compact && c.eq.auto && !c.eq.enabled);
        assert_eq!(c.vis_mode, VisMode::Spectrum);
        assert_eq!(c.current_index, None);
        assert_eq!(c.eq.bands_db[..3], [1.0, 0.0, 3.0]);
        assert_eq!(load_str("eq = 4\npresets = 2\nvolume = 9").volume, 9);
    }

    #[test]
    fn presets_are_cleaned() {
        let long = "n".repeat(100);
        let c = load_str(&format!(
            "[[presets]]\nname = \"  a\\u0007b  \"\nbands_db = [99, nan, 3]\n\
             [[presets]]\nname = \" \\n \"\n\
             [[presets]]\npreamp_db = 1\n\
             [[presets]]\nname = \"{long}\"\npreamp_db = -50\n\
             [auto_presets.\"x.mp3\"]\nname = \"x\"\n\
             [auto_presets.\"y.mp3\"]\nname = \"\"\n"
        ));
        assert_eq!(c.presets.len(), 2);
        assert_eq!(c.presets[0].name, "ab");
        assert_eq!(c.presets[0].bands_db[..4], [12.0, 0.0, 3.0, 0.0]);
        assert_eq!(c.presets[1].name.len(), MAX_PRESET_NAME_CHARS);
        assert_eq!(c.presets[1].preamp_db, -12.0);
        assert_eq!(c.auto_presets.keys().collect::<Vec<_>>(), ["x.mp3"]);
    }

    #[test]
    fn sanitize_caps_counts_and_theme() {
        let mut c = Config {
            presets: vec![preset("p", 0.0); MAX_PRESETS + 5],
            auto_presets: (0..MAX_AUTO_PRESETS + 5).map(|i| (format!("{i:05}"), preset("p", 0.0))).collect(),
            theme: format!("\u{1b}{}", "t".repeat(50)),
            ..Config::default()
        };
        c.sanitize();
        assert_eq!(c.presets.len(), MAX_PRESETS);
        assert_eq!(c.auto_presets.len(), MAX_AUTO_PRESETS);
        assert_eq!(c.theme, "t".repeat(MAX_THEME_CHARS));
    }

    #[test]
    fn unknown_keys_and_sections_are_ignored() {
        let c = load_str("volume = 10\nfuture = 1\n[eq]\nenabled = true\nq = 2\n[skin]\nname = \"x\"\n");
        assert_eq!(c.volume, 10);
        assert!(c.eq.enabled);
    }

    #[test]
    fn save_then_load_round_trips_every_field() {
        let dir = TempDir::new().unwrap();
        let config = non_default();

        let default = Value::try_from(Config::default()).unwrap();
        let changed = Value::try_from(&config).unwrap();
        for (key, value) in changed.as_table().unwrap() {
            assert_ne!(default.get(key), Some(value), "{key} is still the default");
        }

        config.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()), (config, LoadNote::Loaded));
    }

    #[test]
    fn defaults_round_trip_and_omit_none() {
        let dir = TempDir::new().unwrap();
        Config::default().save(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("current_index") && !text.contains("last_dir"));
        assert!(text.contains("vis_mode = \"spectrum\""));
        assert_eq!(Config::load(dir.path()).0, Config::default());
    }

    #[test]
    fn save_creates_folders_and_replaces_the_file_through_a_temp_file() {
        let root = TempDir::new().unwrap();
        let dir = root.path().join("a").join("b");
        non_default().save(&dir).unwrap();
        // A stale temp file from an interrupted save is overwritten and consumed.
        fs::write(dir.join("ampline.toml.tmp"), "junk").unwrap();
        Config::default().save(&dir).unwrap();
        assert!(!dir.join("ampline.toml.tmp").exists());
        assert_eq!(Config::load(&dir), (Config::default(), LoadNote::Loaded));
    }

    #[test]
    fn failed_save_is_an_error_and_keeps_the_old_file() {
        let root = TempDir::new().unwrap();
        let not_a_dir = root.path().join("file");
        fs::write(&not_a_dir, "x").unwrap();
        assert!(Config::default().save(&not_a_dir).is_err());

        let blocked = root.path().join("blocked");
        fs::create_dir_all(blocked.join(CONFIG_FILE)).unwrap();
        assert!(Config::default().save(&blocked).is_err());
        assert!(!blocked.join("ampline.toml.tmp").exists());

        // The temp file cannot be created, so the existing config must stay as it was.
        let kept = root.path().join("kept");
        non_default().save(&kept).unwrap();
        fs::create_dir(kept.join("ampline.toml.tmp")).unwrap();
        assert!(Config::default().save(&kept).is_err());
        assert_eq!(Config::load(&kept).0, non_default());
    }

    #[test]
    fn config_dir_can_be_overridden() {
        let dir = TempDir::new().unwrap();
        assert_eq!(Config::dir(Some(dir.path())), dir.path());
        assert!(!Config::dir(None).as_os_str().is_empty());
    }

    #[test]
    fn eq_config_converts_both_ways() {
        let settings = non_default().eq.to_settings();
        assert_eq!(EqConfig::from_settings(&settings), non_default().eq);
        let short = EqConfig { bands_db: vec![50.0], preamp_db: f32::NAN, ..EqConfig::default() };
        assert_eq!(short.to_settings().bands_db[..2], [12.0, 0.0]);
        assert_eq!(short.to_settings().preamp_db, 0.0);
    }
}
