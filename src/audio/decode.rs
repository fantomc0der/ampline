//! Decodes files and streams into stereo `f32` frames with sample-accurate seeking.

use std::f32::consts::FRAC_1_SQRT_2;
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use symphonia::core::audio::{Channels, GenericAudioBufferRef, Position};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Timestamp;

use crate::core::{Frame, TrackInfo};

/// Frames decoded and discarded ahead of a seek target. MP3 and AAC frames depend on the
/// ones before them, so audio right after a container seek is not yet correct.
const PREROLL: u64 = 4608;

/// Consecutive packets allowed to fail before the track is given up.
const MAX_FAILURES: u32 = 100;

/// A demuxer and codec positioned somewhere in one track.
struct Stream {
    reader: Box<dyn FormatReader>,
    codec: Box<dyn AudioDecoder>,
    track_id: u32,
    /// Seconds per timestamp tick as a fraction, when the container declares one.
    time_base: Option<(u32, u32)>,
}

/// What opening a source reveals before any audio is decoded.
struct Header {
    sample_rate: Option<u32>,
    num_frames: Option<u64>,
    bits_per_sample: Option<u32>,
}

/// Reads one audio track as stereo frames at its own sample rate.
pub struct Decoder {
    /// Set for local files, which can be reopened.
    path: Option<PathBuf>,
    stream: Stream,
    info: TrackInfo,
    total_frames: Option<u64>,
    /// Timestamp, in frames, of the first frame of the track.
    origin: i64,
    position: u64,
    /// Offset into `chunk` of frames decoded but not yet returned.
    pending: Option<usize>,
    chunk: Vec<Frame>,
    samples: Vec<f32>,
    /// The reader has nothing more to give and must not be used again.
    finished: bool,
    failures: u32,
}

impl Decoder {
    /// Opens a local file. The extension is used as a probe hint.
    pub fn open(path: &Path) -> anyhow::Result<Decoder> {
        let file = open_file(path)?;
        let extension = extension_of(path);
        let mut decoder = Decoder::from_source(Box::new(file), extension.as_deref(), None)
            .with_context(|| format!("cannot play {}", path.display()))?;
        decoder.path = Some(path.to_path_buf());
        Ok(decoder)
    }

    /// Opens any symphonia media source, for example a network stream. Hints are optional.
    pub fn from_source(
        source: Box<dyn MediaSource>,
        extension: Option<&str>,
        mime: Option<&str>,
    ) -> anyhow::Result<Decoder> {
        let seekable = source.is_seekable();
        let byte_len = source.byte_len();
        let (stream, header) = open_stream(source, extension, mime)?;
        let mut decoder = Decoder {
            path: None,
            stream,
            info: TrackInfo { seekable, ..TrackInfo::default() },
            total_frames: header.num_frames,
            origin: 0,
            position: 0,
            pending: None,
            chunk: Vec::new(),
            samples: Vec::new(),
            finished: false,
            failures: 0,
        };

        // The first decoded buffer is authoritative about the rate and channel layout, which
        // some containers leave out or understate.
        let Some(first) = decoder.read_packet()? else {
            bail!("the track contains no audio");
        };
        let (rate, channels) = (first.sample_rate, first.channels);
        if rate == 0 || header.sample_rate == Some(0) {
            bail!("the track has a sample rate of zero");
        }
        if channels == 0 {
            bail!("the track has no audio channels");
        }
        decoder.origin = decoder.frames_from_ticks(first.ticks, rate);
        decoder.pending = Some(0);

        let duration = header
            .num_frames
            .filter(|&frames| frames > 0)
            .map(|frames| Duration::from_secs_f64(frames as f64 / f64::from(rate)));
        let codec = codec_name(decoder.stream.codec.codec_info().short_name);
        let pcm_bitrate = header
            .bits_per_sample
            .filter(|_| codec == "PCM")
            .map(|bits| u64::from(rate) * u64::from(channels) * u64::from(bits) / 1000);
        let average_bitrate = byte_len.zip(duration).map(|(bytes, length)| {
            (bytes as f64 * 8.0 / length.as_secs_f64() / 1000.0).round() as u64
        });
        decoder.info = TrackInfo {
            sample_rate: rate,
            channels,
            bitrate_kbps: pcm_bitrate
                .or(average_bitrate)
                .and_then(|kbps| u32::try_from(kbps).ok())
                .filter(|&kbps| kbps > 0),
            duration,
            codec,
            seekable,
        };
        Ok(decoder)
    }

    /// Facts about the opened track.
    pub fn info(&self) -> &TrackInfo {
        &self.info
    }

    /// Decodes the next run of frames as stereo f32 at the source sample rate. `Ok(None)` at
    /// end of track.
    pub fn next_chunk(&mut self) -> anyhow::Result<Option<&[Frame]>> {
        let offset = match self.pending.take() {
            Some(offset) => offset,
            None if self.read_packet()?.is_some() => 0,
            None => return Ok(None),
        };
        let chunk = &self.chunk[offset..];
        self.position += chunk.len() as u64;
        Ok(Some(chunk))
    }

    /// Seeks so that the next frame returned is exactly `frame` (frames at the source rate).
    /// Returns the frame landed on. Seeking at or past the end succeeds and the next
    /// `next_chunk` returns `Ok(None)`.
    pub fn seek(&mut self, frame: u64) -> anyhow::Result<u64> {
        if !self.info.seekable {
            bail!("this source cannot seek");
        }
        // Decoding from the very start reproduces a straight decode exactly, and a reader that
        // has reached its end cannot be trusted to seek.
        let restart = self.path.is_some() && (self.finished || frame <= PREROLL);
        if restart {
            self.reopen()?;
        } else if self.finished {
            bail!("cannot seek after the end of this source");
        } else {
            self.seek_reader(frame)?;
        }
        self.pending = None;
        self.failures = 0;
        self.discard_until(frame)?;
        Ok(self.position)
    }

    /// Index of the next frame `next_chunk` will return.
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Moves the reader to a little before `frame`.
    fn seek_reader(&mut self, frame: u64) -> anyhow::Result<()> {
        // Staying a pre-roll short of the known end lets a low length estimate be decoded
        // through, and keeps the request inside what the container accepts.
        let limit = self.total_frames.map_or(u64::MAX, |total| total.saturating_sub(PREROLL));
        let from = frame.saturating_sub(PREROLL).min(limit);
        let ticks = self.ticks_from_frames(i64::try_from(from).unwrap_or(i64::MAX));
        let to = SeekTo::Timestamp { ts: Timestamp::new(ticks), track_id: self.stream.track_id };
        match self.stream.reader.seek(SeekMode::Accurate, to) {
            Ok(_) => {
                self.stream.codec.reset();
                Ok(())
            }
            // Reading forward from the start still reaches the target.
            Err(_) if self.path.is_some() => self.reopen(),
            Err(err) => Err(anyhow!(err).context("seek failed")),
        }
    }

    fn reopen(&mut self) -> anyhow::Result<()> {
        let path = self.path.as_deref().context("this source cannot be reopened")?;
        let file = open_file(path)?;
        let extension = extension_of(path);
        let (stream, _) = open_stream(Box::new(file), extension.as_deref(), None)
            .with_context(|| format!("cannot reopen {}", path.display()))?;
        self.stream = stream;
        self.finished = false;
        Ok(())
    }

    /// Decodes and drops audio up to `target`, keeping what follows it for `next_chunk`.
    fn discard_until(&mut self, target: u64) -> anyhow::Result<()> {
        let mut reached = None;
        while let Some(packet) = self.read_packet()? {
            let frame = self.frames_from_ticks(packet.ticks, self.info.sample_rate);
            let start = u64::try_from(frame.saturating_sub(self.origin)).unwrap_or(0);
            let end = start + self.chunk.len() as u64;
            if end > target {
                let offset = target.saturating_sub(start);
                self.pending = Some(offset as usize);
                self.position = start + offset;
                return Ok(());
            }
            reached = Some(end);
        }
        self.position = reached.unwrap_or_else(|| target.min(self.total_frames.unwrap_or(target)));
        Ok(())
    }

    /// Decodes the next packet that yields audio into `chunk`. `None` at end of track.
    fn read_packet(&mut self) -> anyhow::Result<Option<Decoded>> {
        while !self.finished {
            let packet = match self.stream.reader.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) | Err(Error::ResetRequired) => break,
                Err(Error::IoError(err)) if err.kind() == ErrorKind::UnexpectedEof => break,
                Err(err) => {
                    self.finished = true;
                    return Err(anyhow!(err).context("reading the track failed"));
                }
            };
            if packet.track_id != self.stream.track_id {
                continue;
            }
            let ticks = packet.pts.get().saturating_add_unsigned(packet.trim_start.get());
            match self.stream.codec.decode(&packet) {
                Ok(buffer) => {
                    self.failures = 0;
                    if buffer.frames() == 0 {
                        continue;
                    }
                    let sample_rate = buffer.spec().rate();
                    let channels = to_stereo(&buffer, &mut self.samples, &mut self.chunk);
                    if self.chunk.is_empty() {
                        continue;
                    }
                    return Ok(Some(Decoded { ticks, sample_rate, channels }));
                }
                Err(err @ (Error::DecodeError(_) | Error::IoError(_))) => {
                    self.failures += 1;
                    if self.failures > MAX_FAILURES {
                        self.finished = true;
                        return Err(anyhow!(err).context("too many corrupt packets"));
                    }
                }
                Err(Error::ResetRequired) => break,
                Err(err) => {
                    self.finished = true;
                    return Err(anyhow!(err).context("decoding the track failed"));
                }
            }
        }
        self.finished = true;
        Ok(None)
    }

    fn frames_from_ticks(&self, ticks: i64, rate: u32) -> i64 {
        match self.stream.time_base {
            Some((numer, denom)) => scale(ticks, u64::from(numer) * u64::from(rate), denom.into()),
            None => ticks,
        }
    }

    /// Converts a frame index counted from the start of the track into a reader timestamp.
    fn ticks_from_frames(&self, frame: i64) -> i64 {
        let frame = frame.saturating_add(self.origin);
        match self.stream.time_base {
            Some((numer, denom)) => {
                let per_tick = u64::from(numer) * u64::from(self.info.sample_rate);
                scale(frame, denom.into(), per_tick)
            }
            None => frame,
        }
    }
}

/// A packet that was decoded into `Decoder::chunk`.
struct Decoded {
    /// Timestamp of the first frame kept.
    ticks: i64,
    sample_rate: u32,
    channels: u16,
}

/// `value * numer / denom`, saturating. A zero denominator leaves the value unchanged.
fn scale(value: i64, numer: u64, denom: u64) -> i64 {
    if denom == 0 {
        return value;
    }
    let scaled = i128::from(value) * i128::from(numer) / i128::from(denom);
    scaled.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

fn open_file(path: &Path) -> anyhow::Result<File> {
    let context = || format!("cannot open {}", path.display());
    // Opening a directory succeeds on some platforms and only fails on the first read.
    if std::fs::metadata(path).with_context(context)?.is_dir() {
        bail!("cannot open {}: it is a directory", path.display());
    }
    File::open(path).with_context(context)
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase)
}

fn open_stream(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    mime: Option<&str>,
) -> anyhow::Result<(Stream, Header)> {
    let mut hint = Hint::new();
    if let Some(extension) = extension {
        hint.with_extension(extension);
    }
    if let Some(mime) = mime {
        hint.mime_type(mime);
    }
    let source = MediaSourceStream::new(source, Default::default());
    let reader = symphonia::default::get_probe()
        .probe(&hint, source, FormatOptions::default(), MetadataOptions::default())
        .context("unrecognized audio format")?;

    let track = reader.default_track(TrackType::Audio).context("no audio track")?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .context("the audio track has no codec parameters")?;
    let codec = codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .context("unsupported codec")?;
    let header = Header {
        sample_rate: params.sample_rate,
        num_frames: track.num_frames,
        bits_per_sample: params.bits_per_sample,
    };
    let track_id = track.id;
    let time_base = track.time_base.map(|tb| (tb.numer.get(), tb.denom.get()));
    Ok((Stream { reader, codec, track_id, time_base }, header))
}

fn codec_name(short_name: &str) -> String {
    for family in ["pcm", "adpcm"] {
        if short_name.split('_').next() == Some(family) {
            return family.to_ascii_uppercase();
        }
    }
    short_name.to_ascii_uppercase()
}

/// Fills `out` with the stereo rendering of `buffer` and returns the source channel count.
fn to_stereo(
    buffer: &GenericAudioBufferRef<'_>,
    samples: &mut Vec<f32>,
    out: &mut Vec<Frame>,
) -> u16 {
    out.clear();
    let channels = buffer.spec().channels().count();
    if channels == 0 {
        return 0;
    }
    buffer.copy_to_vec_interleaved(samples);
    let frames = samples.chunks_exact(channels);
    let clean = |sample: f32| if sample.is_finite() { sample } else { 0.0 };
    match channels {
        1 => out.extend(frames.map(|f| [clean(f[0]); 2])),
        2 => out.extend(frames.map(|f| [clean(f[0]), clean(f[1])])),
        _ => {
            let gains = downmix_gains(buffer.spec().channels(), channels);
            out.extend(frames.map(|f| {
                f.iter().zip(&gains).fold([0.0; 2], |[left, right], (&sample, gain)| {
                    let sample = clean(sample);
                    [left + sample * gain[0], right + sample * gain[1]]
                })
            }));
        }
    }
    u16::try_from(channels).unwrap_or(u16::MAX)
}

/// Left and right gain of every source channel, scaled so that full-scale input on all
/// channels cannot exceed full scale.
fn downmix_gains(layout: &Channels, count: usize) -> Vec<[f32; 2]> {
    let left = Position::FRONT_LEFT;
    let right = Position::FRONT_RIGHT;
    let mut gains: Vec<[f32; 2]> = match layout {
        // Interleaved channels follow the bit order of their positions.
        Channels::Positioned(positions) => positions
            .iter()
            .map(|position| {
                if position == left {
                    [1.0, 0.0]
                } else if position == right {
                    [0.0, 1.0]
                } else if position == Position::FRONT_CENTER {
                    [FRAC_1_SQRT_2; 2]
                } else if position == Position::LFE1 || position == Position::LFE2 {
                    [0.0; 2]
                } else {
                    let name = format!("{position:?}");
                    if name.contains("LEFT") {
                        [FRAC_1_SQRT_2, 0.0]
                    } else if name.contains("RIGHT") {
                        [0.0, FRAC_1_SQRT_2]
                    } else {
                        [0.5; 2]
                    }
                }
            })
            .collect(),
        _ => (0..count)
            .map(|index| match index {
                0 => [1.0, 0.0],
                1 => [0.0, 1.0],
                _ => [0.5; 2],
            })
            .collect(),
    };
    gains.resize(count, [0.0; 2]);
    let loudest = gains
        .iter()
        .fold([0.0f32; 2], |sum, gain| [sum[0] + gain[0], sum[1] + gain[1]])
        .into_iter()
        .fold(1.0, f32::max);
    for gain in &mut gains {
        *gain = [gain[0] / loudest, gain[1] / loudest];
    }
    gains
}

/// The codecs to decode with: symphonia's own, plus Opus when the `opus` feature is on.
#[cfg(feature = "opus")]
fn codecs() -> &'static symphonia::core::codecs::registry::CodecRegistry {
    use std::sync::OnceLock;
    use symphonia::core::codecs::registry::CodecRegistry;

    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder::<symphonia_adapter_libopus::OpusDecoder>();
        registry
    })
}

#[cfg(not(feature = "opus"))]
fn codecs() -> &'static symphonia::core::codecs::registry::CodecRegistry {
    symphonia::default::get_codecs()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use symphonia::core::io::ReadOnlySource;
    use tempfile::TempDir;

    use super::*;

    const RATE: u32 = 44_100;

    #[derive(Clone, Copy)]
    enum Format {
        U8,
        S16,
        S24,
        F32,
    }

    /// A WAV file whose sample for frame `i`, channel `c` comes from `value(i, c)`.
    fn wav(format: Format, channels: u16, frames: usize, value: impl Fn(usize, u16) -> i32) -> Vec<u8> {
        let (tag, bits): (u16, u16) = match format {
            Format::U8 => (1, 8),
            Format::S16 => (1, 16),
            Format::S24 => (1, 24),
            Format::F32 => (3, 32),
        };
        let align = channels * bits / 8;
        let mut fmt = Vec::new();
        let extensible = channels > 2;
        fmt.extend((if extensible { 0xFFFEu16 } else { tag }).to_le_bytes());
        fmt.extend(channels.to_le_bytes());
        fmt.extend(RATE.to_le_bytes());
        fmt.extend((RATE * u32::from(align)).to_le_bytes());
        fmt.extend(align.to_le_bytes());
        fmt.extend(bits.to_le_bytes());
        if extensible {
            fmt.extend(22u16.to_le_bytes());
            fmt.extend(bits.to_le_bytes());
            fmt.extend(((1u32 << channels) - 1).to_le_bytes());
            fmt.extend(tag.to_le_bytes());
            fmt.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
        }
        let mut data = Vec::new();
        for i in 0..frames {
            for c in 0..channels {
                let v = value(i, c);
                match format {
                    Format::U8 => data.push((v + 128) as u8),
                    Format::S16 => data.extend((v as i16).to_le_bytes()),
                    Format::S24 => data.extend(&v.to_le_bytes()[..3]),
                    Format::F32 => data.extend((v as f32 / 32768.0).to_le_bytes()),
                }
            }
        }
        let mut file = b"RIFF".to_vec();
        file.extend((4 + 8 + fmt.len() as u32 + 8 + data.len() as u32).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend((fmt.len() as u32).to_le_bytes());
        file.extend(fmt);
        file.extend(b"data");
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(data);
        file
    }

    /// Left counts frames as a wrapping 16-bit ramp, right is its complement.
    fn ramp_value(i: usize, c: u16) -> i32 {
        let v = i32::from(i as u16 as i16);
        if c == 0 { v } else { !v }
    }

    fn ramp_frame(i: usize) -> Frame {
        [ramp_value(i, 0) as f32 / 32768.0, ramp_value(i, 1) as f32 / 32768.0]
    }

    fn ramp(frames: usize) -> Vec<u8> {
        wav(Format::S16, 2, frames, ramp_value)
    }

    fn write(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn open_bytes(name: &str, bytes: &[u8]) -> (TempDir, Decoder) {
        let dir = TempDir::new().unwrap();
        let decoder = Decoder::open(&write(&dir, name, bytes)).unwrap();
        (dir, decoder)
    }

    fn drain(decoder: &mut Decoder) -> Vec<Frame> {
        let mut all = Vec::new();
        while let Some(chunk) = decoder.next_chunk().unwrap() {
            all.extend_from_slice(chunk);
        }
        all
    }

    fn assert_ramp(frames: &[Frame], first: usize) {
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(*frame, ramp_frame(first + i), "frame {}", first + i);
        }
    }

    #[test]
    fn decodes_sample_exact_and_reports_info() {
        let (_dir, mut decoder) = open_bytes("a.wav", &ramp(100_000));
        let info = decoder.info().clone();
        assert_eq!((info.sample_rate, info.channels, info.codec.as_str()), (RATE, 2, "PCM"));
        assert_eq!(info.bitrate_kbps, Some(1411));
        assert!(info.seekable);
        assert!((info.duration.unwrap().as_secs_f64() - 100_000.0 / 44_100.0).abs() < 1e-6);
        assert_eq!(decoder.position(), 0);
        let all = drain(&mut decoder);
        assert_eq!(all.len(), 100_000);
        assert_ramp(&all, 0);
        assert_eq!(decoder.position(), 100_000);
        assert!(decoder.next_chunk().unwrap().is_none());
    }

    #[test]
    fn converts_formats_and_mono_to_stereo() {
        let cases = [
            (Format::U8, 1, 128.0),
            (Format::U8, 2, 128.0),
            (Format::S16, 1, 32768.0),
            (Format::S24, 2, 8_388_608.0),
            (Format::F32, 2, 32768.0),
        ];
        for (format, channels, full) in cases {
            let value = |i: usize, c: u16| (i % 100) as i32 - 50 + i32::from(c);
            let (_dir, mut decoder) = open_bytes("a.wav", &wav(format, channels, 3000, value));
            assert_eq!(decoder.info().channels, channels);
            let all = drain(&mut decoder);
            assert_eq!(all.len(), 3000);
            for (i, frame) in all.iter().enumerate() {
                let right = if channels == 1 { 0 } else { 1 };
                assert_eq!(*frame, [value(i, 0) as f32 / full, value(i, right) as f32 / full]);
            }
        }
    }

    #[test]
    fn downmixes_six_channels_without_clipping() {
        // Only front left, center and LFE carry signal.
        let value = |_: usize, c: u16| match c {
            0 | 2 | 3 => 16384,
            _ => 0,
        };
        let (_dir, mut decoder) = open_bytes("a.wav", &wav(Format::S16, 6, 2000, value));
        assert_eq!(decoder.info().channels, 6);
        let all = drain(&mut decoder);
        assert_eq!(all.len(), 2000);
        let norm = 1.0 + 2.0 * FRAC_1_SQRT_2;
        let left = 0.5 * (1.0 + FRAC_1_SQRT_2) / norm;
        let right = 0.5 * FRAC_1_SQRT_2 / norm;
        assert!((all[10][0] - left).abs() < 1e-6 && (all[10][1] - right).abs() < 1e-6, "{:?}", all[10]);

        let (_dir, mut decoder) = open_bytes("b.wav", &wav(Format::S16, 6, 100, |_, _| 32767));
        assert!(drain(&mut decoder).iter().flatten().all(|s| s.abs() <= 1.0));
    }

    #[test]
    fn seeks_to_the_exact_frame() {
        let (_dir, mut decoder) = open_bytes("a.wav", &ramp(100_000));
        for target in [50_000usize, 10, 4608, 4609, 99_999, 0, 70_001, 1152] {
            assert_eq!(decoder.seek(target as u64).unwrap(), target as u64);
            assert_eq!(decoder.position(), target as u64);
            let chunk = decoder.next_chunk().unwrap().unwrap().to_vec();
            assert_ramp(&chunk, target);
            assert_eq!(decoder.position(), (target + chunk.len()) as u64);
        }
    }

    #[test]
    fn seeking_past_the_end_ends_the_track() {
        let (_dir, mut decoder) = open_bytes("a.wav", &ramp(20_000));
        for target in [20_000, 20_001, u64::MAX] {
            assert_eq!(decoder.seek(target).unwrap(), 20_000);
            assert!(decoder.next_chunk().unwrap().is_none());
        }
    }

    #[test]
    fn seeks_again_after_end_of_file() {
        let (_dir, mut decoder) = open_bytes("a.wav", &ramp(30_000));
        drain(&mut decoder);
        for target in [0usize, 25_000] {
            assert_eq!(decoder.seek(target as u64).unwrap(), target as u64);
            let rest = drain(&mut decoder);
            assert_eq!(rest.len(), 30_000 - target);
            assert_ramp(&rest, target);
        }
    }

    #[test]
    fn sources_without_a_path_cannot_seek_back_after_the_end() {
        let source = Box::new(Cursor::new(ramp(20_000)));
        let mut decoder = Decoder::from_source(source, None, Some("audio/wav")).unwrap();
        assert_eq!(decoder.seek(12_000).unwrap(), 12_000);
        assert_ramp(&drain(&mut decoder), 12_000);
        assert!(decoder.seek(0).is_err());
    }

    #[test]
    fn unseekable_sources_play_but_do_not_seek() {
        let source = Box::new(ReadOnlySource::new(Cursor::new(ramp(5000))));
        let mut decoder = Decoder::from_source(source, Some("wav"), None).unwrap();
        assert!(!decoder.info().seekable);
        assert!(decoder.seek(10).is_err());
        assert_ramp(&drain(&mut decoder), 0);
    }

    #[test]
    fn bad_inputs_are_errors() {
        let dir = TempDir::new().unwrap();
        let text = "This is not audio at all. ".repeat(200);
        let cases = [
            write(&dir, "empty.wav", b""),
            write(&dir, "empty.mp3", b""),
            write(&dir, "cut.wav", &ramp(1000)[..30]),
            write(&dir, "silent.wav", &ramp(0)),
            write(&dir, "text.mp3", text.as_bytes()),
            dir.path().to_path_buf(),
            dir.path().join("missing.flac"),
        ];
        for path in cases {
            let error = Decoder::open(&path).err().expect("must fail");
            let message = format!("{error:#}");
            assert!(message.contains(&path.display().to_string()), "{message}");
        }
    }

    #[test]
    fn a_file_cut_short_in_its_audio_data_ends_cleanly() {
        let bytes = ramp(20_000);
        let (_dir, mut decoder) = open_bytes("a.wav", &bytes[..bytes.len() / 2]);
        let all = drain(&mut decoder);
        assert!(!all.is_empty() && all.len() < 10_000);
        assert_ramp(&all, 0);
        decoder.seek(15_000).unwrap();
        assert!(decoder.next_chunk().unwrap().is_none());
    }

    fn crc(data: &[u8], poly: u16, width: u32) -> u16 {
        let top = 1u32 << (width - 1);
        let mut value = 0u32;
        for &byte in data {
            value ^= u32::from(byte) << (width - 8);
            for _ in 0..8 {
                value = if value & top != 0 { (value << 1) ^ u32::from(poly) } else { value << 1 };
            }
            value &= (top << 1) - 1;
        }
        value as u16
    }

    /// The ramp as a 16-bit stereo FLAC file made of verbatim subframes.
    fn flac(frames: usize) -> Vec<u8> {
        const BLOCK: usize = 4096;
        let mut file = b"fLaC".to_vec();
        file.extend([0x80, 0, 0, 34]);
        file.extend((BLOCK as u16).to_be_bytes());
        file.extend((BLOCK as u16).to_be_bytes());
        file.extend([0; 6]);
        let packed = (u64::from(RATE) << 44) | (1 << 41) | (15 << 36) | frames as u64;
        file.extend(packed.to_be_bytes());
        file.extend([0; 16]);
        for (number, start) in (0..frames).step_by(BLOCK).enumerate() {
            let len = BLOCK.min(frames - start);
            assert!(number < 128);
            let mut frame = vec![0xFF, 0xF8, 0x70, 0x18, number as u8];
            frame.extend((len as u16 - 1).to_be_bytes());
            frame.push(crc(&frame, 0x07, 8) as u8);
            for c in 0..2 {
                frame.push(0x02);
                for i in start..start + len {
                    frame.extend((ramp_value(i, c) as i16).to_be_bytes());
                }
            }
            frame.extend(crc(&frame, 0x8005, 16).to_be_bytes());
            file.extend(frame);
        }
        file
    }

    #[test]
    fn flac_decodes_and_seeks_sample_exact() {
        let (_dir, mut decoder) = open_bytes("a.flac", &flac(100_000));
        assert_eq!(decoder.info().codec, "FLAC");
        let all = drain(&mut decoder);
        assert_eq!(all.len(), 100_000);
        assert_ramp(&all, 0);
        for target in [60_000usize, 8192, 3, 99_000, 40_961] {
            assert_eq!(decoder.seek(target as u64).unwrap(), target as u64);
            assert_ramp(decoder.next_chunk().unwrap().unwrap(), target);
        }
        assert_eq!(decoder.seek(200_000).unwrap(), 100_000);
        assert!(decoder.next_chunk().unwrap().is_none());
    }

    /// Silent MPEG-1 layer III frames: 128 kbit/s, 44.1 kHz, stereo, empty side information.
    #[test]
    fn mp3_seeks_keep_the_frame_count() {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
        frame.resize(417, 0);
        let (_dir, mut decoder) = open_bytes("a.mp3", &frame.repeat(200));
        assert_eq!(decoder.info().codec, "MP3");
        let total = drain(&mut decoder).len();
        assert_eq!(total, 200 * 1152);
        for target in [100_000usize, 1000, 5000, total - 1] {
            assert_eq!(decoder.seek(target as u64).unwrap(), target as u64);
            assert_eq!(drain(&mut decoder).len(), total - target);
        }
        assert_eq!(decoder.seek(total as u64 + 5000).unwrap(), total as u64);
        assert!(decoder.next_chunk().unwrap().is_none());
    }
}
