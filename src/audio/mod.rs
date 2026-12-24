//! Audio pipeline: decoding, resampling, DSP, the output callback and the engine thread.

pub mod decode;
pub mod dsp;
pub mod engine;
pub mod output;
pub mod render;
pub mod resample;
pub mod stream;

/// WAV fixtures for tests.
#[cfg(test)]
pub(crate) mod testutil {
    use std::path::Path;

    /// A 16-bit stereo WAV file whose left and right samples at each frame are `sample(frame)`.
    pub(crate) fn wav_bytes(rate: u32, frames: u64, sample: impl Fn(u64) -> i16) -> Vec<u8> {
        let data_len = frames as u32 * 4;
        let mut bytes = Vec::with_capacity(44 + data_len as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for frame in 0..frames {
            let value = sample(frame).to_le_bytes();
            bytes.extend_from_slice(&value);
            bytes.extend_from_slice(&value);
        }
        bytes
    }

    pub(crate) fn write_wav(path: &Path, rate: u32, frames: u64, sample: impl Fn(u64) -> i16) {
        std::fs::write(path, wav_bytes(rate, frames, sample)).expect("write fixture");
    }
}
