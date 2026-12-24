//! Real-time signal chain: preamp, ten-band equalizer, balance, volume and limiter.

use biquad::{Biquad, Coefficients, DirectForm1, ToHertz, Type};

use crate::core::{EQ_BANDS, EQ_FREQS, EqSettings, Frame};

/// Peaking filter Q of each band, chosen from the spacing to its neighbours.
const BAND_Q: [f64; EQ_BANDS] = [1.0, 1.4, 1.4, 1.5, 1.0, 1.1, 1.3, 2.5, 4.0, 3.5];

const FALLBACK_RATE: u32 = 44_100;
const RAMP_SECONDS: f32 = 0.010;
const RELEASE_SECONDS: f32 = 0.200;
/// Input is bounded to this magnitude so that no later stage can overflow.
const INPUT_LIMIT: f32 = 64.0;
/// Limiter reduction below this is treated as none.
const REDUCTION_FLOOR: f32 = 1e-5;

const UNITY: Coefficients<f64> = Coefficients { a1: 0.0, a2: 0.0, b0: 1.0, b1: 0.0, b2: 0.0 };

/// A value that moves linearly to its target over a fixed number of frames.
#[derive(Clone, Copy)]
struct Ramp {
    current: f32,
    target: f32,
    step: f32,
    remaining: u32,
}

impl Ramp {
    fn new(value: f32) -> Ramp {
        Ramp { current: value, target: value, step: 0.0, remaining: 0 }
    }

    fn set(&mut self, target: f32, frames: u32) {
        if target != self.target {
            self.target = target;
            self.step = (target - self.current) / frames as f32;
            self.remaining = frames;
        }
    }

    fn advance(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            // Measured back from the target so rounding errors do not accumulate.
            self.current = self.target - self.step * self.remaining as f32;
        }
        self.current
    }

    fn jump(&mut self) {
        self.current = self.target;
        self.remaining = 0;
    }
}

/// The processing chain applied to every block before it reaches the output device.
pub struct Dsp {
    sample_rate: u32,
    eq: EqSettings,
    /// One filter per band and channel.
    filters: [[DirectForm1<f64>; 2]; EQ_BANDS],
    /// Bands that alter the signal. The others are skipped.
    active: [bool; EQ_BANDS],
    preamp: Ramp,
    volume: Ramp,
    balance: Ramp,
    ramp_frames: u32,
    /// How far the limiter currently pulls the gain below unity.
    reduction: f32,
    release: f32,
    /// Consecutive frames of silent input.
    silent_frames: u32,
}

impl Dsp {
    /// Creates a chain with a disabled equalizer, full volume and centered balance.
    /// A sample rate outside 4 kHz to 768 kHz is treated as 44.1 kHz.
    pub fn new(sample_rate: u32) -> Dsp {
        let mut dsp = Dsp {
            sample_rate: FALLBACK_RATE,
            eq: EqSettings::default(),
            filters: [[DirectForm1::<f64>::new(UNITY); 2]; EQ_BANDS],
            active: [false; EQ_BANDS],
            preamp: Ramp::new(1.0),
            volume: Ramp::new(1.0),
            balance: Ramp::new(0.0),
            ramp_frames: 1,
            reduction: 0.0,
            release: 0.0,
            silent_frames: 0,
        };
        dsp.set_sample_rate(sample_rate);
        dsp
    }

    /// Recomputes the filters for a new rate and clears all signal state.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = match sample_rate {
            4_000..=768_000 => sample_rate,
            _ => FALLBACK_RATE,
        };
        let rate = self.sample_rate as f32;
        self.ramp_frames = ((rate * RAMP_SECONDS) as u32).max(1);
        self.release = (-1.0 / (rate * RELEASE_SECONDS)).exp();
        self.update_filters();
        self.reset();
    }

    /// Applies new equalizer settings without clearing the state of bands in use.
    pub fn set_eq(&mut self, eq: &EqSettings) {
        self.eq = eq.sanitized();
        let gain = if self.eq.enabled { 10f32.powf(self.eq.preamp_db / 20.0) } else { 1.0 };
        self.preamp.set(gain, self.ramp_frames);
        self.update_filters();
    }

    /// Sets the linear volume target, `0.0..=1.0`.
    pub fn set_volume(&mut self, volume: f32) {
        let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        self.volume.set(volume, self.ramp_frames);
    }

    /// Sets the balance target: -1.0 is full left, 0.0 center, 1.0 full right.
    pub fn set_balance(&mut self, balance: f32) {
        let balance = if balance.is_finite() { balance.clamp(-1.0, 1.0) } else { 0.0 };
        self.balance.set(balance, self.ramp_frames);
    }

    /// Processes a block in place. Never allocates, locks or performs I/O.
    pub fn process(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            let input = frame.map(sanitize_sample);
            self.track_silence(input);

            // Disabled settings have a preamp target of unity and no active bands.
            let preamp = f64::from(self.preamp.advance());
            let mut signal = input.map(|s| f64::from(s) * preamp);
            for (pair, _) in self.filters.iter_mut().zip(self.active).filter(|(_, on)| *on) {
                for (filter, sample) in pair.iter_mut().zip(&mut signal) {
                    *sample = filter.run(*sample);
                }
            }

            let balance = self.balance.advance();
            let volume = self.volume.advance();
            let left = signal[0] as f32 * (1.0 - balance.max(0.0)) * volume;
            let right = signal[1] as f32 * (1.0 + balance.min(0.0)) * volume;
            *frame = self.limit([left, right]);
        }
    }

    /// Clears filter and limiter state and jumps every ramp to its target.
    pub fn reset(&mut self) {
        self.reset_filters();
        self.reduction = 0.0;
        self.silent_frames = 0;
        self.preamp.jump();
        self.volume.jump();
        self.balance.jump();
    }

    fn reset_filters(&mut self) {
        self.filters.iter_mut().flatten().for_each(|filter| filter.reset_state());
    }

    fn update_filters(&mut self) {
        let fs = (self.sample_rate as f64).hz();
        for (band, pair) in self.filters.iter_mut().enumerate() {
            let gain = f64::from(self.eq.bands_db[band]);
            // `from_params` fails for a center at or above Nyquist, which bypasses the band.
            let coefficients = (self.eq.enabled && gain != 0.0)
                .then(|| {
                    let f0 = f64::from(EQ_FREQS[band]).hz();
                    Coefficients::<f64>::from_params(Type::PeakingEQ(gain), fs, f0, BAND_Q[band]).ok()
                })
                .flatten();
            if let Some(coefficients) = coefficients {
                for filter in pair {
                    // History left from before the band was last skipped is stale.
                    if !self.active[band] {
                        filter.reset_state();
                    }
                    filter.update_coefficients(coefficients);
                }
            }
            self.active[band] = coefficients.is_some();
        }
    }

    /// Clears the filters after a second of silence, before their decaying tails
    /// reach the denormal range where arithmetic is very slow.
    fn track_silence(&mut self, input: Frame) {
        if input == [0.0, 0.0] {
            self.silent_frames = self.silent_frames.saturating_add(1);
            if self.silent_frames == self.sample_rate {
                self.reset_filters();
            }
        } else {
            self.silent_frames = 0;
        }
    }

    /// Stereo-linked peak limiter with instant attack and exponential release.
    fn limit(&mut self, frame: Frame) -> Frame {
        let peak = frame[0].abs().max(frame[1].abs());
        let needed = if peak > 1.0 { 1.0 - 1.0 / peak } else { 0.0 };
        self.reduction = (self.reduction * self.release).max(needed);
        if self.reduction < REDUCTION_FLOOR && needed == 0.0 {
            self.reduction = 0.0;
        }
        let gain = 1.0 - self.reduction;
        frame.map(|s| (s * gain).clamp(-1.0, 1.0))
    }
}

fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() { sample.clamp(-INPUT_LIMIT, INPUT_LIMIT) } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::EQ_MAX_DB;
    use std::f64::consts::TAU;

    fn eq(bands_db: [f32; EQ_BANDS], preamp_db: f32) -> EqSettings {
        EqSettings { enabled: true, auto: false, preamp_db, bands_db }
    }

    fn sine(freq: f32, rate: u32, amplitude: f32, len: usize) -> Vec<Frame> {
        (0..len)
            .map(|n| {
                let s = (TAU * f64::from(freq) * n as f64 / f64::from(rate)).sin() as f32 * amplitude;
                [s, s]
            })
            .collect()
    }

    fn rms(frames: &[Frame], channel: usize) -> f64 {
        let sum: f64 = frames.iter().map(|f| f64::from(f[channel]).powi(2)).sum();
        (sum / frames.len() as f64).sqrt()
    }

    fn gain_db(dsp: &mut Dsp, freq: f32, rate: u32) -> f64 {
        let input = sine(freq, rate, 0.1, rate as usize);
        let mut output = input.clone();
        dsp.process(&mut output);
        let tail = rate as usize / 2;
        20.0 * (rms(&output[tail..], 0) / rms(&input[tail..], 0)).log10()
    }

    /// A signal covering the whole [-1, 1] range, including both limits.
    fn full_range() -> Vec<Frame> {
        (0..=2000).map(|n| {
            let s = (n as f32 - 1000.0) / 1000.0;
            [s, -s]
        })
        .collect()
    }

    #[test]
    fn each_band_gives_its_gain_at_its_center() {
        for rate in [44_100, 48_000] {
            for (band, &freq) in EQ_FREQS.iter().enumerate() {
                for db in [EQ_MAX_DB, 5.0, -EQ_MAX_DB] {
                    let mut bands = [0.0; EQ_BANDS];
                    bands[band] = db;
                    let mut dsp = Dsp::new(rate);
                    dsp.set_eq(&eq(bands, 0.0));
                    let measured = gain_db(&mut dsp, freq, rate);
                    assert!((measured - f64::from(db)).abs() < 0.5, "{freq} Hz {db} dB: {measured}");
                }
            }
        }
    }

    #[test]
    fn flat_or_disabled_settings_leave_samples_unchanged() {
        let disabled = EqSettings { enabled: false, ..eq([12.0; EQ_BANDS], 12.0) };
        for settings in [eq([0.0; EQ_BANDS], 0.0), disabled] {
            let mut dsp = Dsp::new(44_100);
            dsp.set_eq(&settings);
            dsp.set_volume(1.0);
            dsp.set_balance(0.0);
            dsp.reset();
            let mut output = full_range();
            dsp.process(&mut output);
            assert_eq!(output, full_range());
        }
    }

    #[test]
    fn output_is_exact_again_once_ramps_settle() {
        let mut dsp = Dsp::new(48_000);
        dsp.set_eq(&eq([3.0; EQ_BANDS], 12.0));
        dsp.set_volume(0.2);
        dsp.set_balance(0.7);
        dsp.process(&mut sine(1000.0, 48_000, 1.0, 4800));
        dsp.set_eq(&EqSettings::default());
        dsp.set_volume(1.0);
        dsp.set_balance(0.0);
        dsp.process(&mut vec![[0.0; 2]; 4 * 48_000]);
        let mut output = full_range();
        dsp.process(&mut output);
        assert_eq!(output, full_range());
    }

    #[test]
    fn bands_at_or_above_nyquist_are_bypassed() {
        let mut bands = [0.0; EQ_BANDS];
        bands[9] = 12.0;
        let mut dsp = Dsp::new(32_000);
        dsp.set_eq(&eq(bands, 0.0));
        let mut output = full_range();
        dsp.process(&mut output);
        assert_eq!(output, full_range());

        for rate in [0, 1, 4_000, 8_000, u32::MAX] {
            let mut dsp = Dsp::new(rate);
            dsp.set_eq(&eq([12.0; EQ_BANDS], 12.0));
            let mut output = full_range();
            dsp.process(&mut output);
            assert!(output.iter().flatten().all(|s| s.abs() <= 1.0));
        }
    }

    #[test]
    fn balance_attenuates_the_opposite_channel() {
        for (balance, left, right) in
            [(-1.0, 0.5, 0.0), (1.0, 0.0, 0.5), (0.5, 0.25, 0.5), (-0.5, 0.5, 0.25)]
        {
            let mut dsp = Dsp::new(44_100);
            dsp.set_balance(balance);
            dsp.reset();
            let mut output = [[0.5, 0.5]; 8];
            dsp.process(&mut output);
            assert_eq!(output, [[left, right]; 8]);
        }
    }

    #[test]
    fn zero_volume_is_silent() {
        for volume in [0.0, -3.0, f32::NAN] {
            let mut dsp = Dsp::new(44_100);
            dsp.set_eq(&eq([12.0; EQ_BANDS], 12.0));
            dsp.set_volume(volume);
            dsp.reset();
            let mut output = full_range();
            output.push([f32::MAX, f32::MIN]);
            dsp.process(&mut output);
            assert!(output.iter().flatten().all(|&s| s == 0.0));
        }
    }

    #[test]
    fn maximum_boost_stays_in_range() {
        let mut dsp = Dsp::new(44_100);
        dsp.set_eq(&eq([12.0; EQ_BANDS], 12.0));
        for freq in EQ_FREQS {
            let mut square = sine(freq, 44_100, 1.0, 8192);
            square.iter_mut().flatten().for_each(|s| *s = s.signum());
            for mut block in [sine(freq, 44_100, 1.0, 8192), square] {
                dsp.process(&mut block);
                assert!(block.iter().flatten().all(|s| (-1.0..=1.0).contains(s)));
            }
        }
    }

    #[test]
    fn limiter_releases_back_to_identity() {
        let mut dsp = Dsp::new(44_100);
        let mut loud = [[4.0, 0.5]];
        dsp.process(&mut loud);
        assert_eq!(loud[0], [1.0, 0.125]);
        let mut after = [[0.5, 0.5]];
        dsp.process(&mut after);
        assert!(after[0][0] < 0.2);
        dsp.process(&mut vec![[0.0; 2]; 4 * 44_100]);
        let mut output = full_range();
        dsp.process(&mut output);
        assert_eq!(output, full_range());
    }

    #[test]
    fn non_finite_input_never_reaches_the_output() {
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN];
        for settings in [EqSettings::default(), eq([12.0; EQ_BANDS], 12.0), eq([-12.0; EQ_BANDS], -12.0)] {
            let mut dsp = Dsp::new(44_100);
            dsp.set_eq(&settings);
            let mut output: Vec<Frame> =
                (0..1000).map(|n| [bad[n % bad.len()], bad[(n + 1) % bad.len()]]).collect();
            dsp.process(&mut output);
            assert!(output.iter().flatten().all(|s| s.is_finite() && s.abs() <= 1.0));
            let mut after = sine(440.0, 44_100, 0.5, 44_100);
            dsp.process(&mut after);
            assert!(after.iter().flatten().all(|s| s.is_finite()));
            assert!(rms(&after[22_050..], 0) > 0.0);
        }
        let mut dsp = Dsp::new(44_100);
        let mut output = [[f32::NAN, f32::INFINITY]];
        dsp.process(&mut output);
        assert_eq!(output, [[0.0, 0.0]]);
    }

    #[test]
    fn non_finite_settings_are_harmless() {
        let mut dsp = Dsp::new(44_100);
        dsp.set_eq(&eq([f32::NAN; EQ_BANDS], f32::INFINITY));
        dsp.set_balance(f32::NAN);
        let mut output = full_range();
        dsp.process(&mut output);
        assert_eq!(output, full_range());
    }

    #[test]
    fn gain_changes_ramp_over_ten_milliseconds() {
        let rate = 48_000;
        let frames = 480;
        type Change = fn(&mut Dsp);
        // Each change with the distance its gain travels.
        let changes: [(Change, f32); 3] = [
            (|d| d.set_volume(0.0), 1.0),
            (|d| d.set_balance(1.0), 1.0),
            (|d| d.set_eq(&eq([0.0; EQ_BANDS], 6.0)), 10f32.powf(0.3) - 1.0),
        ];
        for (change, distance) in changes {
            let mut dsp = Dsp::new(rate);
            dsp.set_eq(&eq([0.0; EQ_BANDS], 0.0));
            change(&mut dsp);
            let mut output = vec![[0.4, 0.4]; 2 * frames];
            dsp.process(&mut output);
            let allowed = 0.4 * distance / frames as f32 + 1e-6;
            let mut previous = [0.4, 0.4];
            for frame in &output {
                assert!((frame[0] - previous[0]).abs() <= allowed);
                assert!((frame[1] - previous[1]).abs() <= allowed);
                previous = *frame;
            }
            assert!((output[frames / 2][0] - 0.4).abs() > 0.1 * distance);
            assert_eq!(output[frames], output[2 * frames - 1]);
        }
    }

    #[test]
    fn retuning_keeps_filter_state() {
        let mut bands = [0.0; EQ_BANDS];
        bands[4] = 6.0;
        let mut dsp = Dsp::new(44_100);
        dsp.set_eq(&eq(bands, 0.0));
        let input = sine(1000.0, 44_100, 0.1, 4410);
        let mut first = input[..2205].to_vec();
        dsp.process(&mut first);
        dsp.set_eq(&eq(bands, 0.0));
        let mut second = input[2205..].to_vec();
        dsp.process(&mut second);

        let mut whole = input.clone();
        let mut reference = Dsp::new(44_100);
        reference.set_eq(&eq(bands, 0.0));
        reference.process(&mut whole);
        assert_eq!(second, whole[2205..]);
    }
}
