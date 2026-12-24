//! Built-in equalizer presets and the `.eqf` preset interchange format.

use anyhow::{Result, bail};

use crate::core::{EQ_BANDS, EQ_MAX_DB, Preset};

/// Signature text followed by its four marker bytes.
const HEADER: &[u8; 31] = b"Winamp EQ library file v1.1\x1A!--";
const NAME_BYTES: usize = 257;
/// Name, one byte per band and one for the preamp.
const RECORD_BYTES: usize = NAME_BYTES + EQ_BANDS + 1;
const MAX_RECORDS: usize = 4096;
/// Largest stored gain value. Stored values are inverted: 0 is full boost.
const MAX_BYTE: u8 = 63;

/// Band gains in dB, low to high.
#[rustfmt::skip]
const BUILTIN: [(&str, [f32; EQ_BANDS]); 18] = [
    ("Flat",               [ 0.0,  0.0,  0.0,  0.0,  0.0,  0.0,  0.0,  0.0,  0.0,  0.0]),
    ("Classical",          [ 3.0,  2.0,  1.0,  0.0,  0.0,  0.0, -1.0, -2.5, -3.0, -3.5]),
    ("Club",               [ 0.0,  0.5,  2.5,  4.0,  4.0,  3.0,  1.5,  0.0,  0.0,  0.0]),
    ("Dance",              [ 7.5,  5.5,  2.0,  0.0, -1.0, -2.5,  0.5,  3.5,  4.0,  4.0]),
    ("Full Bass",          [ 8.0,  7.5,  6.0,  3.5,  1.0, -2.0, -3.5, -4.5, -5.0, -5.0]),
    ("Full Bass & Treble", [ 6.0,  4.5,  1.5, -2.5, -3.0,  0.0,  3.5,  6.5,  7.0,  7.5]),
    ("Full Treble",        [-6.0, -5.5, -4.5, -2.5,  0.0,  4.0,  7.0,  9.0,  9.5, 10.0]),
    ("Headphones",         [ 4.0,  6.0,  3.0, -1.5, -1.0,  1.0,  3.0,  5.5,  6.5,  7.0]),
    ("Large Hall",         [ 6.0,  5.0,  3.5,  1.5,  0.0, -2.0, -2.5, -1.5,  0.0,  0.0]),
    ("Live",               [-3.0,  0.0,  2.0,  3.0,  3.5,  3.0,  2.0,  1.5,  1.5,  1.0]),
    ("Party",              [ 5.0,  4.0,  1.0,  0.0,  0.0,  0.0,  1.0,  4.0,  5.0,  5.0]),
    ("Pop",                [-1.5,  1.5,  3.5,  4.5,  3.0, -0.5, -1.5, -1.5, -1.0, -1.0]),
    ("Reggae",             [ 1.0,  0.5, -0.5, -3.5,  0.0,  3.0,  3.5,  1.0,  0.0,  0.0]),
    ("Rock",               [ 5.5,  3.5, -2.5, -4.0, -1.5,  2.5,  5.0,  6.5,  6.5,  7.0]),
    ("Ska",                [-1.5, -3.0, -2.5,  0.0,  2.0,  3.5,  5.0,  5.5,  6.0,  5.5]),
    ("Soft",               [ 3.0,  1.5,  0.0, -1.0, -0.5,  1.5,  3.5,  4.5,  5.0,  5.5]),
    ("Soft Rock",          [ 2.5,  2.5,  1.0,  0.0, -2.0, -3.0, -1.5,  0.0,  1.5,  4.5]),
    ("Techno",             [ 5.5,  4.0,  0.0, -3.0, -2.5,  0.0,  4.5,  6.0,  6.0,  5.0]),
];

/// The presets shipped with the player.
pub fn builtin() -> Vec<Preset> {
    BUILTIN
        .iter()
        .map(|&(name, bands_db)| Preset { name: name.to_string(), preamp_db: 0.0, bands_db })
        .collect()
}

/// Parses an `.eqf` file holding one or more presets. At most 4096 are returned.
pub fn read_eqf(bytes: &[u8]) -> Result<Vec<Preset>> {
    let Some(body) = bytes.strip_prefix(HEADER.as_slice()) else {
        bail!("not an equalizer preset file: missing or wrong signature");
    };
    if body.is_empty() {
        bail!("equalizer preset file holds no presets");
    }
    let (records, rest) = body.as_chunks::<RECORD_BYTES>();
    if !rest.is_empty() {
        bail!("equalizer preset file is truncated");
    }
    Ok(records.iter().take(MAX_RECORDS).map(read_record).collect())
}

/// Encodes presets as an `.eqf` file. Names are cut to 256 bytes and gains are
/// rounded to the format's 64 steps.
pub fn write_eqf(presets: &[Preset]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER.len() + presets.len() * RECORD_BYTES);
    out.extend_from_slice(HEADER);
    for preset in presets {
        let mut end = preset.name.len().min(NAME_BYTES - 1);
        while !preset.name.is_char_boundary(end) {
            end -= 1;
        }
        let start = out.len();
        out.extend_from_slice(&preset.name.as_bytes()[..end]);
        out.resize(start + NAME_BYTES, 0);
        out.extend(preset.bands_db.iter().chain([&preset.preamp_db]).map(|&db| db_to_byte(db)));
    }
    out
}

fn read_record(record: &[u8; RECORD_BYTES]) -> Preset {
    let (name, gains) = record.split_at(NAME_BYTES);
    let name = name.split(|&b| b == 0).next().unwrap_or_default();
    let name = String::from_utf8_lossy(name).chars().filter(|c| !c.is_control()).collect();
    let mut bands_db = [0.0; EQ_BANDS];
    for (db, &byte) in bands_db.iter_mut().zip(gains) {
        *db = byte_to_db(byte);
    }
    Preset { name, preamp_db: byte_to_db(gains[EQ_BANDS]), bands_db }
}

fn byte_to_db(byte: u8) -> f32 {
    EQ_MAX_DB - f32::from(byte.min(MAX_BYTE)) * 2.0 * EQ_MAX_DB / f32::from(MAX_BYTE)
}

fn db_to_byte(db: f32) -> u8 {
    let db = if db.is_finite() { db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 };
    let byte = ((EQ_MAX_DB - db) * f32::from(MAX_BYTE) / (2.0 * EQ_MAX_DB)).round();
    byte.clamp(0.0, f32::from(MAX_BYTE)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(name: &str) -> Preset {
        let mut bands_db = [0.0; EQ_BANDS];
        for (i, db) in bands_db.iter_mut().enumerate() {
            *db = byte_to_db(i as u8 * 7);
        }
        Preset { name: name.to_string(), preamp_db: byte_to_db(40), bands_db }
    }

    #[test]
    fn builtins_have_the_expected_names_and_ranges() {
        let presets = builtin();
        let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Flat", "Classical", "Club", "Dance", "Full Bass", "Full Bass & Treble",
                "Full Treble", "Headphones", "Large Hall", "Live", "Party", "Pop", "Reggae",
                "Rock", "Ska", "Soft", "Soft Rock", "Techno",
            ]
        );
        for p in &presets {
            assert_eq!(p.preamp_db, 0.0);
            assert_eq!(p.bands_db.len(), 10);
            for db in p.bands_db {
                assert!(db.abs() <= EQ_MAX_DB && (db * 2.0).fract() == 0.0, "{}: {db}", p.name);
            }
        }
        assert_eq!(presets[0].bands_db, [0.0; EQ_BANDS]);
    }

    #[test]
    fn export_then_import_round_trips() {
        let presets = vec![preset("One"), preset("Zw\u{f6}lf & more"), preset("")];
        let bytes = write_eqf(&presets);
        assert_eq!(bytes.len(), 31 + 3 * 268);
        assert_eq!(write_eqf(&presets[..1]).len(), 299);
        assert_eq!(read_eqf(&bytes).unwrap(), presets);
    }

    #[test]
    fn imported_values_survive_another_round_trip_and_stay_close() {
        let first = read_eqf(&write_eqf(&builtin())).unwrap();
        for (a, b) in builtin().iter().zip(&first) {
            for (x, y) in a.bands_db.iter().zip(b.bands_db) {
                assert!((x - y).abs() <= 12.0 / 63.0 + 1e-4);
            }
        }
        assert_eq!(read_eqf(&write_eqf(&first)).unwrap(), first);
    }

    #[test]
    fn gain_bytes_are_inverted_and_clamped() {
        assert_eq!(byte_to_db(0), 12.0);
        assert_eq!(byte_to_db(63), -12.0);
        assert_eq!(byte_to_db(255), -12.0);
        assert!(byte_to_db(31).abs() < 0.2);
        assert_eq!(db_to_byte(99.0), 0);
        assert_eq!(db_to_byte(-99.0), 63);
        assert_eq!(db_to_byte(f32::NAN), db_to_byte(0.0));
        for byte in 0..=MAX_BYTE {
            assert_eq!(db_to_byte(byte_to_db(byte)), byte);
        }
    }

    #[test]
    fn long_names_are_cut_on_a_character_boundary() {
        let name = format!("a{}", "\u{e9}".repeat(200));
        let read = read_eqf(&write_eqf(&[preset(&name)])).unwrap();
        assert_eq!(read[0].name, format!("a{}", "\u{e9}".repeat(127)));
    }

    #[test]
    fn hostile_names_are_cleaned() {
        let mut bytes = write_eqf(&[preset("x")]);
        bytes[31..31 + NAME_BYTES].fill(0xFF);
        assert_eq!(read_eqf(&bytes).unwrap()[0].name.chars().count(), NAME_BYTES);
        bytes[31..31 + 8].copy_from_slice(b"a\x1b[2J\r\n\0");
        assert_eq!(read_eqf(&bytes).unwrap()[0].name, "a[2J");
    }

    #[test]
    fn record_count_is_capped() {
        let bytes = write_eqf(&vec![preset("p"); MAX_RECORDS + 3]);
        assert_eq!(read_eqf(&bytes).unwrap().len(), MAX_RECORDS);
    }

    #[test]
    fn truncated_files_are_rejected() {
        let bytes = write_eqf(&[preset("a"), preset("b")]);
        for len in 0..bytes.len() {
            assert_eq!(read_eqf(&bytes[..len]).is_ok(), len == 299, "length {len}");
        }
    }

    #[test]
    fn wrong_headers_are_rejected() {
        let good = write_eqf(&[preset("a")]);
        for index in 0..HEADER.len() {
            let mut bad = good.clone();
            bad[index] ^= 0x20;
            assert!(read_eqf(&bad).is_err(), "byte {index}");
        }
        assert!(read_eqf(&good[HEADER.len()..]).is_err());
    }

    #[test]
    fn random_bytes_are_rejected_without_panic() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        };
        for len in [0, 1, 26, 31, 32, 299, 4096, 100_000] {
            let noise: Vec<u8> = (0..len).map(|_| next()).collect();
            assert!(read_eqf(&noise).is_err());
        }
        // Random records behind a valid header parse into in-range values.
        let mut bytes = HEADER.to_vec();
        bytes.extend((0..20 * RECORD_BYTES).map(|_| next()));
        for p in read_eqf(&bytes).unwrap() {
            assert!(p.bands_db.iter().chain([&p.preamp_db]).all(|db| db.abs() <= EQ_MAX_DB));
        }
    }
}
