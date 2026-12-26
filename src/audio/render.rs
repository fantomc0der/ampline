//! The output side of the audio pipeline: the code that runs inside the device callback.
//!
//! The engine thread pushes [`Block`]s of decoded audio into a lock-free ring. The
//! [`Renderer`] pops them, applies the DSP chain and hands the result to the device. It
//! never allocates, locks or blocks.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};

use super::dsp::Dsp;
use crate::core::{BLOCK_FRAMES, EQ_BANDS, EqSettings, Frame, Shared, TrackId};

/// Blocks the ring between the engine and the renderer holds: about a third of a second.
pub const RING_BLOCKS: usize = 64;

/// Frames the visualizer tap holds before new ones are dropped.
pub const VIS_FRAMES: usize = 8192;

/// Seconds a pause, resume or seek takes to fade, to avoid clicks.
const FADE_SECS: f32 = 0.005;

/// A run of stereo frames from one track.
#[derive(Clone, Copy)]
pub struct Block {
    /// Value of [`Shared::epoch`] when the block was made. Blocks from an older epoch
    /// are dropped unheard.
    pub epoch: u32,
    pub track: TrackId,
    /// Position of the first frame within the track, at the device rate.
    pub start_frame: u64,
    /// Valid frames in `data`. May be zero for a block that only marks the end of a track.
    pub len: u16,
    /// The final block of its track.
    pub last: bool,
    pub data: [Frame; BLOCK_FRAMES],
}

impl Block {
    pub fn empty(epoch: u32, track: TrackId, start_frame: u64) -> Block {
        Block { epoch, track, start_frame, len: 0, last: false, data: [[0.0; 2]; BLOCK_FRAMES] }
    }
}

/// What the renderer tells the engine thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderEvent {
    /// The first audio of this track reached the device.
    Started(TrackId),
    /// The last audio of this track reached the device.
    Ended(TrackId),
}

/// Equalizer settings shared with the callback without locks.
#[derive(Debug)]
pub struct EqShared {
    enabled: AtomicBool,
    preamp: AtomicU32,
    bands: [AtomicU32; EQ_BANDS],
    version: AtomicU32,
}

impl Default for EqShared {
    fn default() -> Self {
        EqShared {
            enabled: AtomicBool::new(false),
            preamp: AtomicU32::new(0f32.to_bits()),
            bands: std::array::from_fn(|_| AtomicU32::new(0f32.to_bits())),
            version: AtomicU32::new(0),
        }
    }
}

impl EqShared {
    /// Publishes new settings. The callback picks them up on its next run.
    pub fn set(&self, eq: &EqSettings) {
        let eq = eq.sanitized();
        self.enabled.store(eq.enabled, Ordering::Relaxed);
        self.preamp.store(eq.preamp_db.to_bits(), Ordering::Relaxed);
        for (slot, band) in self.bands.iter().zip(eq.bands_db) {
            slot.store(band.to_bits(), Ordering::Relaxed);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn get(&self) -> EqSettings {
        EqSettings {
            enabled: self.enabled.load(Ordering::Relaxed),
            auto: false,
            preamp_db: f32::from_bits(self.preamp.load(Ordering::Relaxed)),
            bands_db: std::array::from_fn(|i| f32::from_bits(self.bands[i].load(Ordering::Relaxed))),
        }
    }

    fn version(&self) -> u32 {
        self.version.load(Ordering::Acquire)
    }
}

/// The engine thread's ends of the rings created by [`pipeline`].
pub struct EngineSide {
    pub blocks: Producer<Block>,
    pub events: Consumer<RenderEvent>,
}

/// Creates a renderer together with the ring ends that feed it and read from it.
/// The last value is the visualizer tap: post-DSP frames, dropped when nobody reads them.
pub fn pipeline(shared: Arc<Shared>, eq: Arc<EqShared>, sample_rate: u32) -> (Renderer, EngineSide, Consumer<Frame>) {
    let (block_tx, block_rx) = RingBuffer::new(RING_BLOCKS);
    let (event_tx, event_rx) = RingBuffer::new(256);
    let (vis_tx, vis_rx) = RingBuffer::new(VIS_FRAMES);
    let renderer = Renderer {
        blocks: block_rx,
        events: event_tx,
        vis: vis_tx,
        shared,
        eq,
        eq_version: u32::MAX,
        dsp: Dsp::new(sample_rate),
        sample_rate: sample_rate.max(1),
        current: None,
        offset: 0,
        epoch: 0,
        mid_track: false,
        fade: 0.0,
    };
    (renderer, EngineSide { blocks: block_tx, events: event_rx }, vis_rx)
}

/// Produces the device's audio. One instance lives inside the output callback.
pub struct Renderer {
    blocks: Consumer<Block>,
    events: Producer<RenderEvent>,
    vis: Producer<Frame>,
    shared: Arc<Shared>,
    eq: Arc<EqShared>,
    eq_version: u32,
    dsp: Dsp,
    sample_rate: u32,
    current: Option<Block>,
    offset: usize,
    epoch: u32,
    /// Audio of a track has been played and its final block has not, so an empty ring
    /// means the engine fell behind.
    mid_track: bool,
    /// Gain applied on top of the DSP chain, ramped between 0 and 1 around pauses and seeks.
    fade: f32,
}

impl Renderer {
    /// Tells the DSP chain the device's sample rate.
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(1);
        self.dsp.set_sample_rate(sample_rate);
    }

    /// Fills `out` with the next audio and returns how many leading frames hold audio.
    /// The rest is silence: playback is paused, nothing is loaded, or the engine has not
    /// delivered audio in time.
    pub fn render(&mut self, out: &mut [Frame]) -> usize {
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        if epoch != self.epoch {
            self.epoch = epoch;
            self.current = None;
            self.mid_track = false;
            self.dsp.reset();
            self.fade = 0.0;
        }
        let version = self.eq.version();
        if version != self.eq_version {
            self.eq_version = version;
            self.dsp.set_eq(&self.eq.get());
        }
        self.dsp.set_volume(self.shared.volume());
        self.dsp.set_balance(self.shared.balance());

        let paused = self.shared.paused.load(Ordering::Relaxed);
        let step = 1.0 / (FADE_SECS * self.sample_rate as f32).max(1.0);
        // While pausing, only the frames needed to finish the fade-out are consumed.
        let wanted = if paused { ((self.fade / step).ceil() as usize).min(out.len()) } else { out.len() };
        let filled = if wanted > 0 {
            self.fill(&mut out[..wanted], epoch)
        } else {
            self.discard_stale(epoch);
            0
        };

        let (audio, silence) = out.split_at_mut(filled);
        self.dsp.process(audio);
        let target = if paused { 0.0 } else { 1.0 };
        if self.fade != 1.0 || paused {
            for frame in audio.iter_mut() {
                // Snap to the ends so rounding never leaves the fade a hair short of them.
                let slack = step * 0.01;
                self.fade = if self.fade < target {
                    let up = self.fade + step;
                    if up >= 1.0 - slack { 1.0 } else { up }
                } else {
                    let down = self.fade - step;
                    if down <= target + slack { target } else { down }
                };
                frame[0] *= self.fade;
                frame[1] *= self.fade;
            }
        }
        silence.fill([0.0; 2]);
        for frame in audio.iter() {
            if self.vis.push(*frame).is_err() {
                break;
            }
        }
        filled
    }

    /// Copies queued audio into `out`, moving from block to block and reporting track
    /// starts and ends. Returns the frames written.
    fn fill(&mut self, out: &mut [Frame], epoch: u32) -> usize {
        let mut written = 0;
        while written < out.len() {
            let exhausted = self.current.as_ref().is_none_or(|b| self.offset >= b.len as usize);
            if exhausted {
                if let Some(done) = self.current.take()
                    && done.last
                {
                    let _ = self.events.push(RenderEvent::Ended(done.track));
                    self.mid_track = false;
                }
                match self.next_block(epoch) {
                    Some(block) => {
                        if self.shared.audible_track.load(Ordering::Relaxed) != block.track {
                            self.shared.audible_track.store(block.track, Ordering::Relaxed);
                            let _ = self.events.push(RenderEvent::Started(block.track));
                        }
                        self.mid_track = true;
                        self.shared.position_frames.store(block.start_frame, Ordering::Relaxed);
                        self.current = Some(block);
                        self.offset = 0;
                        continue;
                    }
                    None => {
                        if self.mid_track {
                            self.shared.underruns.fetch_add(1, Ordering::Relaxed);
                        }
                        break;
                    }
                }
            }
            if let Some(block) = &self.current {
                let n = (block.len as usize - self.offset).min(out.len() - written);
                out[written..written + n].copy_from_slice(&block.data[self.offset..self.offset + n]);
                self.offset += n;
                written += n;
                self.shared.position_frames.store(block.start_frame + self.offset as u64, Ordering::Relaxed);
            }
        }
        written
    }

    /// The next block of the current epoch, dropping older ones.
    fn next_block(&mut self, epoch: u32) -> Option<Block> {
        loop {
            match self.blocks.pop() {
                Ok(block) if block.epoch == epoch && block.len as usize <= BLOCK_FRAMES => return Some(block),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    /// Drops blocks from older epochs at the head of the ring, so the engine can keep
    /// pushing while playback is paused.
    fn discard_stale(&mut self, epoch: u32) {
        while self.blocks.peek().is_ok_and(|b| b.epoch != epoch) {
            let _ = self.blocks.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        renderer: Renderer,
        side: EngineSide,
        vis: Consumer<Frame>,
        shared: Arc<Shared>,
        eq: Arc<EqShared>,
    }

    fn rig() -> Rig {
        let shared = Arc::new(Shared::default());
        let eq = Arc::new(EqShared::default());
        let (renderer, side, vis) = pipeline(shared.clone(), eq.clone(), 48_000);
        Rig { renderer, side, vis, shared, eq }
    }

    /// A block whose frame `i` holds the value `(start + i) / 1e6` on both channels.
    fn block(epoch: u32, track: TrackId, start: u64, len: usize, last: bool) -> Block {
        let mut b = Block::empty(epoch, track, start);
        b.len = len as u16;
        b.last = last;
        for (i, frame) in b.data.iter_mut().enumerate().take(len) {
            let v = (start + i as u64) as f32 / 1e6;
            *frame = [v, v];
        }
        b
    }

    fn push(rig: &mut Rig, b: Block) {
        assert!(rig.side.blocks.push(b).is_ok(), "ring full");
    }

    /// Renders until the fade-in is over, so later output is exact.
    fn settle(rig: &mut Rig) -> u64 {
        let mut out = [[0.0f32; 2]; BLOCK_FRAMES];
        assert_eq!(rig.renderer.render(&mut out), BLOCK_FRAMES);
        BLOCK_FRAMES as u64
    }

    fn events(rig: &mut Rig) -> Vec<RenderEvent> {
        std::iter::from_fn(|| rig.side.events.pop().ok()).collect()
    }

    #[test]
    fn empty_ring_gives_silence_and_no_underrun() {
        let mut rig = rig();
        let mut out = [[1.0f32; 2]; 100];
        assert_eq!(rig.renderer.render(&mut out), 0);
        assert!(out.iter().all(|f| *f == [0.0, 0.0]));
        assert_eq!(rig.shared.underruns.load(Ordering::Relaxed), 0);
        assert!(events(&mut rig).is_empty());
        assert_eq!(rig.renderer.render(&mut []), 0);
    }

    #[test]
    fn frames_come_out_in_order_for_any_callback_size() {
        for size in [1usize, 7, 480, 1056] {
            let mut rig = rig();
            for n in 0..8u64 {
                push(&mut rig, block(0, 1, n * 256, 256, false));
            }
            let mut next = settle(&mut rig);
            let mut out = vec![[0.0f32; 2]; size];
            while next < 7 * 256 {
                let got = rig.renderer.render(&mut out);
                assert!(got > 0);
                for frame in &out[..got] {
                    assert_eq!(frame[0], next as f32 / 1e6, "size {size}");
                    assert_eq!(frame[1], frame[0]);
                    next += 1;
                }
                assert!(out[got..].iter().all(|f| *f == [0.0, 0.0]));
                assert_eq!(rig.shared.position_frames.load(Ordering::Relaxed), next);
                if next == 8 * 256 {
                    break;
                }
            }
        }
    }

    #[test]
    fn track_start_and_end_are_reported_once_and_in_order() {
        let mut rig = rig();
        push(&mut rig, block(0, 7, 0, 256, false));
        push(&mut rig, block(0, 7, 256, 100, true));
        push(&mut rig, block(0, 8, 0, 256, false));
        push(&mut rig, block(0, 8, 256, 0, true));
        let mut out = [[0.0f32; 2]; 1000];
        assert_eq!(rig.renderer.render(&mut out), 256 + 100 + 256);
        assert_eq!(
            events(&mut rig),
            vec![RenderEvent::Started(7), RenderEvent::Ended(7), RenderEvent::Started(8), RenderEvent::Ended(8)]
        );
        assert_eq!(rig.shared.audible_track.load(Ordering::Relaxed), 8);
        // The end of the last track is not an underrun.
        assert_eq!(rig.renderer.render(&mut out), 0);
        assert_eq!(rig.shared.underruns.load(Ordering::Relaxed), 0);
        assert!(events(&mut rig).is_empty());
    }

    #[test]
    fn running_dry_mid_track_counts_an_underrun() {
        let mut rig = rig();
        push(&mut rig, block(0, 1, 0, 256, false));
        let mut out = [[0.0f32; 2]; 300];
        assert_eq!(rig.renderer.render(&mut out), 256);
        assert_eq!(rig.shared.underruns.load(Ordering::Relaxed), 1);
        assert_eq!(rig.renderer.render(&mut out), 0);
        assert_eq!(rig.shared.underruns.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn blocks_from_an_old_epoch_are_never_heard() {
        let mut rig = rig();
        push(&mut rig, block(0, 1, 0, 256, false));
        push(&mut rig, block(0, 1, 256, 256, false));
        let mut out = [[0.0f32; 2]; 100];
        rig.renderer.render(&mut out);
        // A seek: the epoch moves on, old blocks are still queued, new ones follow.
        rig.shared.epoch.store(1, Ordering::Release);
        push(&mut rig, block(1, 1, 500_000, 256, false));
        push(&mut rig, block(1, 1, 500_256, 256, false));
        let mut out = [[0.0f32; 2]; 300];
        assert_eq!(rig.renderer.render(&mut out), 300);
        // The first frames are faded in, so compare from the settled part.
        for (i, frame) in out.iter().enumerate().skip(256) {
            assert_eq!(frame[0], (500_000 + i) as f32 / 1e6);
        }
        for (i, frame) in out.iter().enumerate() {
            let exact = (500_000 + i) as f32 / 1e6;
            assert!(frame[0] <= exact && frame[0] >= 0.0, "frame {i} is not from the new position");
        }
        assert_eq!(rig.shared.position_frames.load(Ordering::Relaxed), 500_300);
        // Same track before and after: no second start event.
        assert_eq!(events(&mut rig), vec![RenderEvent::Started(1)]);
    }

    #[test]
    fn pause_fades_to_silence_and_resume_continues_at_the_same_frame() {
        let mut rig = rig();
        for n in 0..16u64 {
            push(&mut rig, block(0, 1, n * 256, 256, false));
        }
        let mut next = settle(&mut rig);
        rig.shared.paused.store(true, Ordering::Relaxed);
        let mut out = [[9.0f32; 2]; 1000];
        let faded = rig.renderer.render(&mut out);
        assert!(faded > 0 && faded <= 241, "fade-out used {faded} frames");
        assert!(out[faded - 1][0].abs() < 1e-6, "fade ends in silence");
        assert!(out[faded..].iter().all(|f| *f == [0.0, 0.0]));
        next += faded as u64;
        let position = rig.shared.position_frames.load(Ordering::Relaxed);
        assert_eq!(position, next);
        for _ in 0..5 {
            assert_eq!(rig.renderer.render(&mut out), 0);
            assert!(out.iter().all(|f| *f == [0.0, 0.0]));
        }
        assert_eq!(rig.shared.position_frames.load(Ordering::Relaxed), position);
        assert_eq!(rig.shared.underruns.load(Ordering::Relaxed), 0);

        rig.shared.paused.store(false, Ordering::Relaxed);
        assert_eq!(rig.renderer.render(&mut out), 1000);
        // After the fade-in the samples are exact again and continue where the pause began.
        for (i, frame) in out.iter().enumerate().skip(300) {
            assert_eq!(frame[0], (next + i as u64) as f32 / 1e6);
        }
    }

    #[test]
    fn stale_blocks_are_discarded_while_paused() {
        let mut rig = rig();
        rig.shared.paused.store(true, Ordering::Relaxed);
        for n in 0..RING_BLOCKS as u64 {
            push(&mut rig, block(0, 1, n * 256, 256, false));
        }
        assert!(rig.side.blocks.is_full());
        rig.shared.epoch.store(1, Ordering::Release);
        let mut out = [[0.0f32; 2]; 64];
        assert_eq!(rig.renderer.render(&mut out), 0);
        assert_eq!(rig.side.blocks.slots(), RING_BLOCKS, "the engine can push again");
        // Blocks of the current epoch stay queued while paused.
        push(&mut rig, block(1, 1, 0, 256, false));
        assert_eq!(rig.renderer.render(&mut out), 0);
        assert_eq!(rig.side.blocks.slots(), RING_BLOCKS - 1);
    }

    #[test]
    fn visualizer_tap_never_blocks_when_nobody_reads_it() {
        let mut rig = rig();
        let mut out = [[0.0f32; 2]; 256];
        for n in 0..200u64 {
            push(&mut rig, block(0, 1, n * 256, 256, false));
            assert_eq!(rig.renderer.render(&mut out), 256);
        }
        assert_eq!(rig.vis.slots(), VIS_FRAMES);
        // Reading frees room and newer frames flow again.
        while rig.vis.pop().is_ok() {}
        push(&mut rig, block(0, 1, 200 * 256, 256, false));
        rig.renderer.render(&mut out);
        assert_eq!(rig.vis.slots(), 256);
    }

    #[test]
    fn volume_balance_and_equalizer_changes_reach_the_output() {
        let mut rig = rig();
        for n in 0..40u64 {
            let mut b = Block::empty(0, 1, n * 256);
            b.len = 256;
            b.data = [[0.5, 0.5]; BLOCK_FRAMES];
            push(&mut rig, b);
        }
        let mut out = [[0.0f32; 2]; 2048];
        rig.renderer.render(&mut out);
        assert_eq!(out[2047], [0.5, 0.5]);

        rig.shared.set_volume(0.0);
        rig.renderer.render(&mut out);
        assert_eq!(out[2047], [0.0, 0.0]);

        rig.shared.set_volume(1.0);
        rig.shared.set_balance(-1.0);
        rig.renderer.render(&mut out);
        assert_eq!(out[2047], [0.5, 0.0]);

        rig.shared.set_balance(0.0);
        let mut eq = EqSettings { enabled: true, preamp_db: -6.0, ..Default::default() };
        eq.bands_db[9] = f32::NAN;
        rig.eq.set(&eq);
        assert_eq!(rig.eq.get().bands_db[9], 0.0, "settings are sanitized on the way in");
        rig.renderer.render(&mut out);
        let expected = 0.5 * 10f32.powf(-6.0 / 20.0);
        assert!((out[2047][0] - expected).abs() < 1e-3, "{} vs {expected}", out[2047][0]);
    }

    #[test]
    fn a_block_with_an_impossible_length_is_dropped() {
        let mut rig = rig();
        let mut bad = block(0, 1, 0, 256, false);
        bad.len = u16::MAX;
        push(&mut rig, bad);
        push(&mut rig, block(0, 1, 256, 256, false));
        let mut out = [[0.0f32; 2]; 256];
        assert_eq!(rig.renderer.render(&mut out), 256);
        assert_eq!(rig.shared.position_frames.load(Ordering::Relaxed), 512);
    }
}
