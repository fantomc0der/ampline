//! Analysis behind the visualizer: spectrum bars with peak caps, and an oscilloscope trace.
//! Nothing here draws; the UI turns these numbers into cells.

use std::sync::Arc;
use std::time::Duration;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use crate::core::Frame;

/// Mono samples kept for analysis, which is also the FFT length.
const WINDOW: usize = 2048;
/// Samples covered by the oscilloscope trace. The rest of the window is room to find a trigger.
const SCOPE_SPAN: usize = WINDOW / 2;
/// Lowest frequency covered by the bars, in Hz.
const MIN_HZ: f32 = 50.0;
/// Highest frequency covered by the bars, in Hz, when Nyquist allows it.
const MAX_HZ: f32 = 16_000.0;
/// Level in dB relative to a full-scale sine that maps to an empty bar.
const FLOOR_DB: f32 = -60.0;
/// Time a peak cap stays put before it starts to fall, in seconds.
const PEAK_HOLD: f32 = 0.5;
/// Longest time step honored, in seconds. Enough to drop any bar or peak at every speed.
const MAX_STEP: f32 = 60.0;
/// Bound on stored samples, which keeps the transform finite for absurd input.
const SAMPLE_LIMIT: f32 = 16.0;

/// How quickly bars or peak caps fall.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Falloff {
    Slower,
    Slow,
    #[default]
    Moderate,
    Fast,
    Faster,
}

impl Falloff {
    /// Fall speed of a bar, in full heights per second.
    fn bar_rate(self) -> f32 {
        match self {
            Falloff::Slower => 1.0 / 1.6,
            Falloff::Slow => 1.0 / 0.8,
            Falloff::Moderate => 1.0 / 0.4,
            Falloff::Fast => 1.0 / 0.25,
            Falloff::Faster => 1.0 / 0.15,
        }
    }

    /// Acceleration of a falling peak cap, in full heights per second squared.
    fn peak_acceleration(self) -> f32 {
        match self {
            Falloff::Slower => 0.8,
            Falloff::Slow => 1.3,
            Falloff::Moderate => 2.0,
            Falloff::Fast => 3.5,
            Falloff::Faster => 6.0,
        }
    }
}

/// One spectrum bar and its peak cap.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Bar {
    /// Height of the bar in `0.0..=1.0`.
    pub level: f32,
    /// Height of the peak cap in `0.0..=1.0`, never below `level`.
    pub peak: f32,
}

#[derive(Clone, Copy, Default)]
struct PeakMotion {
    hold: f32,
    velocity: f32,
}

/// Turns a stream of audio frames into spectrum bars and an oscilloscope trace.
pub struct Analyzer {
    sample_rate: u32,
    bar_falloff: Falloff,
    peak_falloff: Falloff,
    /// Mono samples; `next` is the oldest one and the next to be overwritten.
    ring: Vec<f32>,
    next: usize,
    hann: Vec<f32>,
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// Bin magnitudes, where 1.0 is a full-scale sine centered on a bin.
    magnitudes: Vec<f32>,
    bars: Vec<Bar>,
    motion: Vec<PeakMotion>,
}

impl Analyzer {
    /// Creates an analyzer for audio at `sample_rate` Hz, holding silence.
    pub fn new(sample_rate: u32) -> Analyzer {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(WINDOW);
        let hann = (0..WINDOW)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos())
            .collect();
        Analyzer {
            sample_rate,
            bar_falloff: Falloff::default(),
            peak_falloff: Falloff::default(),
            ring: vec![0.0; WINDOW],
            next: 0,
            hann,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            magnitudes: vec![0.0; fft.complex_len()],
            fft,
            bars: Vec::new(),
            motion: Vec::new(),
        }
    }

    /// Changes the rate that pushed samples are interpreted at.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate;
    }

    /// Sets how quickly bars and peak caps fall.
    pub fn set_falloff(&mut self, bars: Falloff, peaks: Falloff) {
        self.bar_falloff = bars;
        self.peak_falloff = peaks;
    }

    /// Appends samples to the rolling window (mono mix of left and right).
    /// Non-finite samples count as 0.
    pub fn push(&mut self, frames: &[Frame]) {
        let clean = |s: f32| if s.is_finite() { s.clamp(-SAMPLE_LIMIT, SAMPLE_LIMIT) } else { 0.0 };
        for &[left, right] in &frames[frames.len().saturating_sub(WINDOW)..] {
            self.ring[self.next] = 0.5 * (clean(left) + clean(right));
            self.next = (self.next + 1) % WINDOW;
        }
    }

    /// Forgets all samples and bar state (after stop or seek).
    pub fn clear(&mut self) {
        self.ring.fill(0.0);
        self.next = 0;
        self.bars.fill(Bar::default());
        self.motion.fill(PeakMotion::default());
    }

    /// The frequencies covered by bar `index` out of `bars`, as `(low, high)` in Hz.
    /// An index past the end is treated as the last bar.
    pub fn bar_range_hz(&self, bars: usize, index: usize) -> (f32, f32) {
        let bars = bars.max(1);
        let index = index.min(bars - 1);
        let top = (self.sample_rate.max(1) as f32 / 2.0).min(MAX_HZ);
        let bottom = MIN_HZ.min(top / 2.0);
        let edge = |i: usize| bottom * (top / bottom).powf(i as f32 / bars as f32);
        (edge(index), edge(index + 1))
    }

    /// Computes `bars` spectrum bars for the newest window. `dt` is the time since the
    /// previous call and drives falloff. A different `bars` than last time starts afresh.
    pub fn spectrum(&mut self, bars: usize, dt: Duration) -> &[Bar] {
        if bars != self.bars.len() {
            self.bars.clear();
            self.bars.resize(bars, Bar::default());
            self.motion.clear();
            self.motion.resize(bars, PeakMotion::default());
        }
        if bars == 0 {
            return &self.bars;
        }
        self.transform();

        let dt = dt.as_secs_f32().min(MAX_STEP);
        let drop = self.bar_falloff.bar_rate() * dt;
        let acceleration = self.peak_falloff.peak_acceleration();
        for index in 0..bars {
            let target = self.target_level(bars, index);
            let bar = &mut self.bars[index];
            let motion = &mut self.motion[index];
            bar.level = target.max(bar.level - drop);

            if bar.level >= bar.peak {
                bar.peak = bar.level;
                *motion = PeakMotion { hold: PEAK_HOLD, velocity: 0.0 };
                continue;
            }
            let falling = (dt - motion.hold).max(0.0);
            motion.hold = (motion.hold - dt).max(0.0);
            let fall = motion.velocity * falling + 0.5 * acceleration * falling * falling;
            motion.velocity += acceleration * falling;
            bar.peak = (bar.peak - fall).max(bar.level);
        }
        &self.bars
    }

    /// One value per column in `-1.0..=1.0`, evenly spaced over the newest part of the
    /// window, starting at the latest rising zero crossing that leaves a full trace.
    pub fn scope(&self, width: usize) -> Vec<f32> {
        let sample = |i: usize| self.ring[(self.next + i) % WINDOW];
        let newest = WINDOW - SCOPE_SPAN;
        let start = (1..=newest)
            .rev()
            .find(|&i| sample(i - 1) < 0.0 && sample(i) >= 0.0)
            .unwrap_or(newest);
        (0..width)
            .map(|column| sample(start + column * SCOPE_SPAN / width).clamp(-1.0, 1.0))
            .collect()
    }

    fn transform(&mut self) {
        let (newer, older) = self.ring.split_at(self.next);
        let ordered = older.iter().chain(newer);
        for ((out, sample), weight) in self.input.iter_mut().zip(ordered).zip(&self.hann) {
            *out = sample * weight;
        }
        self.fft
            .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
            .expect("FFT buffers are sized by the plan");
        // A Hann window sums to half its length, so a unit sine peaks at a quarter of it.
        let scale = 4.0 / WINDOW as f32;
        for (magnitude, bin) in self.magnitudes.iter_mut().zip(&self.output) {
            *magnitude = bin.norm() * scale;
        }
    }

    fn target_level(&self, bars: usize, index: usize) -> f32 {
        let (low, high) = self.bar_range_hz(bars, index);
        let bin_hz = self.sample_rate.max(1) as f32 / WINDOW as f32;
        let last = self.magnitudes.len() - 1;
        let (low_bin, high_bin) = (low / bin_hz, high / bin_hz);

        let magnitude = if high_bin - low_bin < 1.0 {
            let position = (low * high).sqrt() / bin_hz;
            let below = (position as usize).min(last);
            let above = (below + 1).min(last);
            let fraction = (position - below as f32).clamp(0.0, 1.0);
            self.magnitudes[below] * (1.0 - fraction) + self.magnitudes[above] * fraction
        } else {
            // Each bin stands for half a bin either side of its center.
            let first = (low_bin.round() as usize).min(last);
            let end = (high_bin.round() as usize).clamp(first, last);
            self.magnitudes[first..=end].iter().copied().fold(0.0, f32::max)
        };

        ((20.0 * magnitude.log10() - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(20);

    fn sine(hz: f32, rate: u32, amplitude: f32) -> Vec<Frame> {
        (0..WINDOW)
            .map(|i| {
                let s = amplitude * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin();
                [s, s]
            })
            .collect()
    }

    fn assert_peaks_at(hz: f32, rate: u32, bars: usize) {
        let mut analyzer = Analyzer::new(rate);
        analyzer.push(&sine(hz, rate, 0.5));
        let index = (0..bars)
            .find(|&i| {
                let (low, high) = analyzer.bar_range_hz(bars, i);
                low <= hz && hz < high
            })
            .unwrap();
        let result = analyzer.spectrum(bars, FRAME);
        let max = result.iter().map(|b| b.level).fold(0.0, f32::max);
        assert!(max > 0.8, "{hz} Hz at {rate}, {bars} bars: max {max}");
        assert_eq!(result[index].level, max, "{hz} Hz at {rate}, {bars} bars: bar {index}");
    }

    fn loud() -> Analyzer {
        let mut analyzer = Analyzer::new(44_100);
        analyzer.push(&sine(1_000.0, 44_100, 1.0));
        analyzer
    }

    fn silence(analyzer: &mut Analyzer) {
        analyzer.push(&[[0.0; 2]; WINDOW]);
    }

    fn tallest(bars: &[Bar]) -> usize {
        (0..bars.len()).max_by(|&a, &b| bars[a].level.total_cmp(&bars[b].level)).unwrap()
    }

    fn assert_valid(bars: &[Bar]) {
        for bar in bars {
            assert!((0.0..=1.0).contains(&bar.level), "{bar:?}");
            assert!((bar.level..=1.0).contains(&bar.peak), "{bar:?}");
        }
    }

    #[test]
    fn one_khz_sine_peaks_in_its_bar() {
        for rate in [44_100, 48_000] {
            for bars in [8, 19, 40, 75] {
                assert_peaks_at(1_000.0, rate, bars);
            }
        }
    }

    #[test]
    fn low_and_high_sines_land_in_their_bars() {
        for rate in [44_100, 48_000] {
            for bars in [8, 19] {
                assert_peaks_at(100.0, rate, bars);
                assert_peaks_at(10_000.0, rate, bars);
            }
        }
    }

    #[test]
    fn full_scale_sine_reaches_the_top() {
        assert!(loud().spectrum(19, FRAME).iter().any(|b| b.level > 0.95));
    }

    #[test]
    fn bar_ranges_are_contiguous_and_stop_at_nyquist() {
        let analyzer = Analyzer::new(22_050);
        assert!((analyzer.bar_range_hz(19, 0).0 - MIN_HZ).abs() < 0.01);
        assert!((analyzer.bar_range_hz(19, 18).1 - 11_025.0).abs() < 1.0);
        for i in 1..19 {
            assert_eq!(analyzer.bar_range_hz(19, i - 1).1, analyzer.bar_range_hz(19, i).0);
        }
    }

    #[test]
    fn narrow_bars_are_not_left_empty() {
        let mut analyzer = Analyzer::new(44_100);
        let mut click = [[0.0; 2]; WINDOW];
        click[WINDOW / 2] = [1.0; 2];
        analyzer.push(&click);
        // A click is flat across the spectrum, so every bar gets the same small level.
        assert!(analyzer.spectrum(200, FRAME).iter().all(|b| b.level > 0.0));
    }

    #[test]
    fn silence_gives_zero_bars() {
        let mut analyzer = Analyzer::new(44_100);
        assert!(analyzer.spectrum(19, FRAME).iter().all(|&b| b == Bar::default()));
        silence(&mut analyzer);
        assert!(analyzer.spectrum(19, FRAME).iter().all(|&b| b == Bar::default()));
    }

    #[test]
    fn bars_and_peaks_decay_to_zero() {
        let mut analyzer = loud();
        analyzer.spectrum(19, FRAME);
        silence(&mut analyzer);
        for _ in 0..200 {
            assert_valid(analyzer.spectrum(19, FRAME));
        }
        assert!(analyzer.spectrum(19, FRAME).iter().all(|&b| b == Bar::default()));
    }

    #[test]
    fn falloff_is_time_based_and_follows_the_speed() {
        for (falloff, full) in
            [(Falloff::Slower, 1.6), (Falloff::Moderate, 0.4), (Falloff::Faster, 0.15)]
        {
            for steps in [1, 10] {
                let mut analyzer = loud();
                analyzer.set_falloff(falloff, falloff);
                let bars = analyzer.spectrum(19, FRAME);
                let index = tallest(bars);
                let start = bars[index].level;
                silence(&mut analyzer);
                let step = Duration::from_secs_f32(full * 0.5 / steps as f32);
                for _ in 0..steps {
                    analyzer.spectrum(19, step);
                }
                let level = analyzer.spectrum(19, Duration::ZERO)[index].level;
                assert!((level - (start - 0.5)).abs() < 1e-3, "{falloff:?} {steps}: {level}");
            }
        }
    }

    #[test]
    fn peak_holds_then_falls_with_acceleration() {
        let mut analyzer = loud();
        let bars = analyzer.spectrum(19, FRAME);
        let index = tallest(bars);
        let top = bars[index].peak;
        silence(&mut analyzer);
        let step = Duration::from_millis(100);
        for _ in 0..4 {
            assert_eq!(analyzer.spectrum(19, step)[index].peak, top);
        }
        analyzer.spectrum(19, step);
        let first = analyzer.spectrum(19, step)[index].peak;
        let second = analyzer.spectrum(19, step)[index].peak;
        let third = analyzer.spectrum(19, step)[index].peak;
        assert!(first < top);
        assert!(second - third > first - second);
    }

    #[test]
    fn zero_and_huge_time_steps_behave() {
        let mut analyzer = loud();
        let before = analyzer.spectrum(19, Duration::ZERO).to_vec();
        silence(&mut analyzer);
        assert_eq!(analyzer.spectrum(19, Duration::ZERO), before);
        assert!(analyzer.spectrum(19, Duration::MAX).iter().all(|&b| b == Bar::default()));
        assert!(analyzer.spectrum(19, Duration::ZERO).iter().all(|&b| b == Bar::default()));
    }

    #[test]
    fn non_finite_samples_do_not_poison_later_frames() {
        let mut analyzer = Analyzer::new(44_100);
        analyzer.push(&[[f32::NAN, f32::INFINITY]; 100]);
        analyzer.push(&[[f32::NEG_INFINITY, f32::MAX]; 100]);
        assert_valid(analyzer.spectrum(19, FRAME));
        assert!(analyzer.scope(80).iter().all(|v| (-1.0..=1.0).contains(v)));
        analyzer.push(&sine(1_000.0, 44_100, 0.5));
        let bars = analyzer.spectrum(19, FRAME);
        assert_valid(bars);
        assert!(bars.iter().any(|b| b.level > 0.8));
    }

    #[test]
    fn unusual_and_changing_bar_counts() {
        let mut analyzer = loud();
        for bars in [0, 1, 200, 19, 0, 75] {
            let result = analyzer.spectrum(bars, FRAME);
            assert_eq!(result.len(), bars);
            assert_valid(result);
        }
    }

    #[test]
    fn changing_the_bar_count_resets_state() {
        let mut analyzer = loud();
        analyzer.spectrum(19, FRAME);
        silence(&mut analyzer);
        assert!(analyzer.spectrum(20, FRAME).iter().all(|&b| b == Bar::default()));
    }

    #[test]
    fn clear_forgets_samples_and_bars() {
        let mut analyzer = loud();
        analyzer.spectrum(19, FRAME);
        analyzer.clear();
        assert!(analyzer.spectrum(19, Duration::ZERO).iter().all(|&b| b == Bar::default()));
        assert!(analyzer.scope(80).iter().all(|&v| v == 0.0));
    }

    #[test]
    fn scope_stays_in_range_at_any_width() {
        let mut analyzer = Analyzer::new(44_100);
        analyzer.push(&sine(440.0, 44_100, 3.0));
        for width in [0, 1, 500, 5_000] {
            let trace = analyzer.scope(width);
            assert_eq!(trace.len(), width);
            assert!(trace.iter().all(|v| (-1.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn scope_starts_at_a_rising_zero_crossing() {
        let mut analyzer = Analyzer::new(44_100);
        analyzer.push(&sine(440.0, 44_100, 0.8));
        let trace = analyzer.scope(SCOPE_SPAN);
        assert!((0.0..0.06).contains(&trace[0]), "{}", trace[0]);
        assert!(trace[5] > trace[0]);
    }

    #[test]
    fn zero_sample_rate_is_harmless() {
        let mut analyzer = Analyzer::new(0);
        analyzer.push(&sine(1_000.0, 44_100, 1.0));
        assert_valid(analyzer.spectrum(19, FRAME));
        let (low, high) = analyzer.bar_range_hz(19, 3);
        assert!(low.is_finite() && high.is_finite());
        analyzer.set_sample_rate(48_000);
        analyzer.set_sample_rate(0);
        assert_valid(analyzer.spectrum(200, FRAME));
    }
}
