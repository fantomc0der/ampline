//! Output backends that drive a [`Renderer`]: the sound device, and a silent clock for
//! machines without one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, OutputCallbackInfo, Sample, SampleFormat, SizedSample, StreamConfig};

use super::render::Renderer;
use crate::core::{Frame, Shared};

/// A renderer shared between an output and its owner. The callback uses `try_lock`,
/// which only fails while the owner is swapping outputs.
pub type SharedRenderer = Arc<Mutex<Renderer>>;

/// Frames rendered per chunk inside a callback.
const CHUNK: usize = 2048;

/// Sample rate of the silent output.
pub const NULL_RATE: u32 = 48_000;

/// A problem reported by the device after the stream was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputProblem {
    /// The device is gone or the stream stopped working; a new stream is needed.
    Lost(String),
    /// Something went wrong but the stream keeps running.
    Warning(String),
}

/// An open stream on a sound device. Dropping it stops the stream.
///
/// Create it, use it and drop it on one long-lived thread: device handles are not
/// meant to move between threads.
pub struct DeviceOutput {
    _stream: cpal::Stream,
    sample_rate: u32,
}

impl DeviceOutput {
    /// Opens the default output device at its preferred configuration and starts playing
    /// whatever the renderer produces. Problems after this point arrive on `problems`.
    pub fn open(renderer: SharedRenderer, shared: Arc<Shared>, problems: Sender<OutputProblem>) -> anyhow::Result<DeviceOutput> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| anyhow!("no sound output device found"))?;
        let supported = device.default_output_config().context("the sound device has no usable output format")?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let sample_rate = config.sample_rate;
        if sample_rate == 0 || config.channels == 0 {
            return Err(anyhow!("the sound device reported an unusable format"));
        }
        if let Ok(mut renderer) = renderer.lock() {
            renderer.set_sample_rate(sample_rate);
        }

        macro_rules! build {
            ($sample:ty) => {
                build_stream::<$sample>(&device, config, renderer, shared, problems)
            };
        }
        let stream = match format {
            SampleFormat::F32 => build!(f32),
            SampleFormat::I16 => build!(i16),
            SampleFormat::I32 => build!(i32),
            SampleFormat::I24 => build!(cpal::I24),
            SampleFormat::U16 => build!(u16),
            SampleFormat::I8 => build!(i8),
            SampleFormat::U8 => build!(u8),
            SampleFormat::U32 => build!(u32),
            SampleFormat::I64 => build!(i64),
            SampleFormat::U64 => build!(u64),
            SampleFormat::F64 => build!(f64),
            other => Err(anyhow!("the sound device uses an unsupported sample format ({other})")),
        }?;
        stream.play().context("could not start the sound device")?;
        Ok(DeviceOutput { _stream: stream, sample_rate })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    renderer: SharedRenderer,
    shared: Arc<Shared>,
    problems: Sender<OutputProblem>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut scratch = vec![[0.0f32; 2]; CHUNK];
    let data = move |out: &mut [T], _: &OutputCallbackInfo| {
        for part in out.chunks_mut(CHUNK * channels) {
            let frames = part.len() / channels;
            let scratch = &mut scratch[..frames];
            match renderer.try_lock() {
                Ok(mut renderer) => {
                    renderer.render(scratch);
                }
                Err(_) => scratch.fill([0.0; 2]),
            }
            write_frames(part, channels, scratch);
        }
    };
    let error = move |err: cpal::Error| match err.kind() {
        ErrorKind::Xrun => {
            shared.underruns.fetch_add(1, Ordering::Relaxed);
        }
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
            let _ = problems.send(OutputProblem::Lost(err.to_string()));
        }
        ErrorKind::DeviceChanged => {}
        _ => {
            let _ = problems.send(OutputProblem::Warning(err.to_string()));
        }
    };
    device.build_output_stream(config, data, error, None).context("could not open the sound device")
}

/// Writes stereo frames to an interleaved device buffer of any channel count: mono gets
/// the average, extra channels stay silent.
fn write_frames<T>(out: &mut [T], channels: usize, frames: &[Frame])
where
    T: Sample + FromSample<f32>,
{
    for (slot, frame) in out.chunks_mut(channels).zip(frames) {
        match slot {
            [mono] => *mono = T::from_sample((frame[0] + frame[1]) * 0.5),
            [left, right, rest @ ..] => {
                *left = T::from_sample(frame[0]);
                *right = T::from_sample(frame[1]);
                rest.fill(T::EQUILIBRIUM);
            }
            [] => {}
        }
    }
}

/// A silent output: a thread that pulls audio from the renderer in real time and throws
/// it away, so playback, position and track changes work without a sound device.
pub struct NullOutput {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NullOutput {
    pub fn start(renderer: SharedRenderer) -> NullOutput {
        if let Ok(mut renderer) = renderer.lock() {
            renderer.set_sample_rate(NULL_RATE);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = thread::Builder::new()
            .name("ampline-null-output".into())
            .spawn(move || {
                let mut scratch = vec![[0.0f32; 2]; CHUNK];
                let started = Instant::now();
                let mut rendered: u64 = 0;
                while !flag.load(Ordering::Relaxed) {
                    // Render whatever real time has moved ahead of us, in callback-sized pieces.
                    let due = (started.elapsed().as_secs_f64() * NULL_RATE as f64) as u64;
                    let mut behind = due.saturating_sub(rendered).min(NULL_RATE as u64);
                    rendered = due - behind;
                    while behind > 0 {
                        let n = (behind as usize).min(480);
                        if let Ok(mut renderer) = renderer.try_lock() {
                            renderer.render(&mut scratch[..n]);
                        }
                        behind -= n as u64;
                        rendered += n as u64;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            })
            .ok();
        NullOutput { stop, thread }
    }

    pub fn sample_rate(&self) -> u32 {
        NULL_RATE
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::render::{Block, EqShared, pipeline};

    #[test]
    fn frames_map_onto_any_channel_count() {
        let frames = [[0.5f32, -0.5], [1.0, 0.0]];
        let mut mono = [9.0f32; 2];
        write_frames(&mut mono, 1, &frames);
        assert_eq!(mono, [0.0, 0.5]);

        let mut stereo = [9.0f32; 4];
        write_frames(&mut stereo, 2, &frames);
        assert_eq!(stereo, [0.5, -0.5, 1.0, 0.0]);

        let mut surround = [9.0f32; 12];
        write_frames(&mut surround, 6, &frames);
        assert_eq!(surround, [0.5, -0.5, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn frames_convert_to_integer_formats_without_wrapping() {
        let frames = [[1.0f32, -1.0], [0.0, 2.0]];
        let mut out = [0i16; 4];
        write_frames(&mut out, 2, &frames);
        assert_eq!(out[0], i16::MAX);
        assert!(out[1] <= -i16::MAX);
        assert_eq!(out[2], 0);
        assert_eq!(out[3], i16::MAX, "out-of-range input saturates");

        let mut unsigned = [0u8; 4];
        write_frames(&mut unsigned, 2, &frames);
        assert_eq!(unsigned[2], 128, "silence is the midpoint for unsigned formats");
    }

    #[test]
    fn short_or_ragged_device_buffers_do_not_panic() {
        let frames = [[0.25f32, 0.25]; 4];
        let mut odd = [0.0f32; 7];
        write_frames(&mut odd, 2, &frames);
        let mut empty: [f32; 0] = [];
        write_frames(&mut empty, 2, &frames);
        let mut more = [1.0f32; 20];
        write_frames(&mut more, 2, &frames);
        assert_eq!(more[8], 1.0, "slots beyond the rendered frames are left alone");
    }

    #[test]
    fn null_output_consumes_audio_in_real_time_and_stops_on_drop() {
        let shared = Arc::new(Shared::default());
        let (renderer, mut side, _vis) = pipeline(shared.clone(), Arc::new(EqShared::default()), NULL_RATE);
        let renderer = Arc::new(Mutex::new(renderer));
        for n in 0..32u64 {
            let mut block = Block::empty(0, 1, n * 256);
            block.len = 256;
            assert!(side.blocks.push(block).is_ok());
        }
        let output = NullOutput::start(renderer.clone());
        assert_eq!(output.sample_rate(), NULL_RATE);
        let deadline = Instant::now() + Duration::from_secs(5);
        while shared.position_frames.load(Ordering::Relaxed) < 32 * 256 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(shared.position_frames.load(Ordering::Relaxed), 32 * 256);
        drop(output);
        assert_eq!(Arc::strong_count(&renderer), 1, "the output thread has ended");
    }

    /// Opens the real sound device. Run by hand with `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a sound device"]
    fn device_output_opens_and_reports_a_rate() {
        let shared = Arc::new(Shared::default());
        let (renderer, _side, _vis) = pipeline(shared.clone(), Arc::new(EqShared::default()), 48_000);
        let (tx, _rx) = std::sync::mpsc::channel();
        let output = DeviceOutput::open(Arc::new(Mutex::new(renderer)), shared, tx).expect("device");
        assert!(output.sample_rate() >= 8_000);
        thread::sleep(Duration::from_millis(200));
    }
}
