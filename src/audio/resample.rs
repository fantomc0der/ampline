//! Streaming sample rate conversion of stereo frames.

use anyhow::{Context, bail};
use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler as _};

use crate::core::Frame;

/// Input frames handed to the FFT resampler at a time.
const CHUNK: usize = 1024;

/// Highest accepted rate. Buffer sizes grow with the rates, so absurd values from a damaged
/// file must not reach the allocator.
const MAX_RATE: u32 = 1_536_000;

/// Converts stereo frames from one sample rate to another. The output is time-aligned with
/// the input, and after `flush` holds `round(input_frames * to / from)` frames.
pub struct Resampler {
    from_rate: u32,
    to_rate: u32,
    /// Absent when the rates are equal.
    fft: Option<Fft<f32>>,
    /// Input waiting for a full chunk.
    input: Vec<Frame>,
    output: Vec<Frame>,
    /// Leading output frames still to drop to cancel the filter delay.
    delay_left: usize,
    frames_in: u64,
    frames_out: u64,
}

impl Resampler {
    /// Creates a converter from `from_rate` to `to_rate` in Hz.
    pub fn new(from_rate: u32, to_rate: u32) -> anyhow::Result<Resampler> {
        for rate in [from_rate, to_rate] {
            if rate == 0 || rate > MAX_RATE {
                bail!("unsupported sample rate: {rate} Hz");
            }
        }
        let fft = if from_rate == to_rate {
            None
        } else {
            let fft = Fft::<f32>::new(from_rate as usize, to_rate as usize, CHUNK, 2, FixedSync::Input)
                .with_context(|| format!("cannot resample {from_rate} Hz to {to_rate} Hz"))?;
            Some(fft)
        };
        let output = vec![[0.0; 2]; fft.as_ref().map_or(0, |fft| fft.output_frames_max())];
        let delay_left = fft.as_ref().map_or(0, |fft| fft.output_delay());
        Ok(Resampler {
            from_rate,
            to_rate,
            fft,
            input: Vec::with_capacity(CHUNK),
            output,
            delay_left,
            frames_in: 0,
            frames_out: 0,
        })
    }

    /// True when the rates are equal and audio is copied unchanged.
    pub fn is_passthrough(&self) -> bool {
        self.fft.is_none()
    }

    /// Consumes all of `input`, appending whatever output is ready to `out`.
    pub fn process(&mut self, mut input: &[Frame], out: &mut Vec<Frame>) {
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        self.frames_in += input.len() as u64;
        while !input.is_empty() {
            let take = (CHUNK - self.input.len()).min(input.len());
            self.input.extend_from_slice(&input[..take]);
            input = &input[take..];
            if self.input.len() == CHUNK {
                self.run_chunk(u64::MAX, out);
            }
        }
    }

    /// Appends the tail still held inside (end of track). The resampler is reset afterwards.
    pub fn flush(&mut self, out: &mut Vec<Frame>) {
        if !self.is_passthrough() {
            let ratio = f64::from(self.to_rate) / f64::from(self.from_rate);
            let expected = (self.frames_in as f64 * ratio).round() as u64;
            // The buffered input goes first, then silence pushes the rest out of the filter.
            while self.frames_out < expected {
                if !self.run_chunk(expected, out) {
                    break;
                }
            }
        }
        self.reset();
    }

    /// Discards all buffered audio, for use after a seek.
    pub fn reset(&mut self) {
        if let Some(fft) = &mut self.fft {
            fft.reset();
            self.delay_left = fft.output_delay();
        }
        self.input.clear();
        self.frames_in = 0;
        self.frames_out = 0;
    }

    /// Resamples the buffered input, padded with silence to a full chunk, and appends output
    /// up to a total of `limit` frames. Returns false if the resampler failed.
    fn run_chunk(&mut self, limit: u64, out: &mut Vec<Frame>) -> bool {
        let Some(fft) = &mut self.fft else {
            return false;
        };
        let valid = self.input.len();
        self.input.resize(CHUNK, [0.0; 2]);
        let indexing = Indexing {
            input_offset: 0,
            output_offset: 0,
            partial_len: Some(valid),
            active_channels_mask: None,
        };
        let capacity = self.output.len();
        let result = InterleavedSlice::new(self.input.as_flattened(), 2, CHUNK)
            .ok()
            .zip(InterleavedSlice::new_mut(self.output.as_flattened_mut(), 2, capacity).ok())
            .and_then(|(source, mut target)| {
                fft.process_into_buffer(&source, &mut target, Some(&indexing)).ok()
            });
        self.input.clear();
        // Buffer sizes are fixed at construction, so this does not fail in practice.
        let Some((_, produced)) = result else {
            return false;
        };
        let skipped = self.delay_left.min(produced);
        self.delay_left -= skipped;
        let ready = &self.output[skipped..produced];
        let room = usize::try_from(limit - self.frames_out).unwrap_or(usize::MAX);
        let ready = &ready[..ready.len().min(room)];
        out.extend_from_slice(ready);
        self.frames_out += ready.len() as u64;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;

    fn sine(rate: u32, frames: usize) -> Vec<Frame> {
        (0..frames)
            .map(|i| {
                let s = (TAU * 1000.0 * i as f64 / f64::from(rate)).sin() as f32 * 0.5;
                [s, -s]
            })
            .collect()
    }

    fn convert(resampler: &mut Resampler, input: &[Frame], piece: usize) -> Vec<Frame> {
        let mut out = Vec::new();
        for part in input.chunks(piece) {
            resampler.process(part, &mut out);
        }
        resampler.flush(&mut out);
        out
    }

    #[test]
    fn keeps_a_sine_in_tune_and_aligned() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (22_050, 48_000)] {
            let input = sine(from, from as usize);
            let mut resampler = Resampler::new(from, to).unwrap();
            assert!(!resampler.is_passthrough());
            let out = convert(&mut resampler, &input, 777);
            assert!(out.len().abs_diff(to as usize) <= 1, "{from}->{to}: {}", out.len());

            let ideal = sine(to, out.len());
            let middle = 2000..out.len() - 2000;
            for i in middle.clone() {
                assert!((out[i][0] - ideal[i][0]).abs() < 0.01, "{from}->{to} at {i}");
                assert!((out[i][1] - ideal[i][1]).abs() < 0.01, "{from}->{to} at {i}");
            }
            let rising = out[middle.clone()].windows(2).filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0);
            let hertz = rising.count() as f64 * f64::from(to) / middle.len() as f64;
            assert!((hertz - 1000.0).abs() < 3.0, "{hertz}");
        }
    }

    #[test]
    fn output_length_matches_the_ratio_for_any_input_length() {
        let mut resampler = Resampler::new(44_100, 48_000).unwrap();
        for len in [0usize, 1, 100, 1023, 1024, 1025, 5000] {
            let out = convert(&mut resampler, &sine(44_100, len), 300);
            assert_eq!(out.len(), (len as f64 * 48_000.0 / 44_100.0).round() as usize, "{len}");
        }
    }

    #[test]
    fn reset_drops_buffered_audio() {
        let mut resampler = Resampler::new(44_100, 48_000).unwrap();
        let mut out = Vec::new();
        resampler.process(&[[1.0; 2]; 3000], &mut out);
        resampler.reset();
        let silent = convert(&mut resampler, &[[0.0; 2]; 2000], 2000);
        assert!(silent.iter().flatten().all(|s| s.abs() < 1e-6));
    }

    #[test]
    fn equal_rates_copy_the_input() {
        let mut resampler = Resampler::new(48_000, 48_000).unwrap();
        assert!(resampler.is_passthrough());
        let input = sine(48_000, 1500);
        let mut out = Vec::new();
        resampler.process(&input, &mut out);
        assert_eq!(out, input);
        resampler.flush(&mut out);
        assert_eq!(out, input);
    }

    #[test]
    fn rejects_unusable_rates() {
        assert!(Resampler::new(0, 48_000).is_err());
        assert!(Resampler::new(44_100, 0).is_err());
        assert!(Resampler::new(u32::MAX, 48_000).is_err());
    }
}
