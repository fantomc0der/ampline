//! The engine: a thread that decodes tracks into the output ring and reports what the
//! listener hears.
//!
//! The player controller talks to it with [`Command`]s and hears back through
//! [`Event`]s. Volume, balance, pause state and position live in [`Shared`] and take
//! effect without waiting for the thread.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, anyhow};
use rtrb::Consumer;

use super::decode::Decoder;
use super::output::{DeviceOutput, NullOutput, OutputProblem, SharedRenderer};
use super::render::{Block, EngineSide, EqShared, RenderEvent, pipeline};
use super::resample::Resampler;
use super::stream::{self, StreamOptions};
use crate::core::{BLOCK_FRAMES, Command, EqSettings, Event, Frame, Location, Shared, TrackId, TrackInfo};

/// Where the audio goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    /// The default sound device.
    Device,
    /// A silent clock, for machines without a sound device.
    Null,
    /// Nothing pulls audio except [`Engine::pull`]. For tests.
    Manual { sample_rate: u32 },
}

/// Handle to the engine thread. Dropping it stops the thread.
pub struct Engine {
    commands: Sender<Message>,
    shared: Arc<Shared>,
    eq: Arc<EqShared>,
    vis: Consumer<Frame>,
    renderer: SharedRenderer,
    sample_rate: u32,
    thread: Option<JoinHandle<()>>,
}

/// A command with the epoch it was given when sent.
struct Message {
    command: Command,
    epoch: u32,
}

impl Engine {
    /// Opens the output and starts the engine thread. Fails when the sound device
    /// cannot be opened; the caller may then try [`OutputKind::Null`].
    pub fn start(kind: OutputKind) -> anyhow::Result<(Engine, Receiver<Event>)> {
        let shared = Arc::new(Shared::default());
        let eq = Arc::new(EqShared::default());
        let (renderer, side, vis) = pipeline(shared.clone(), eq.clone(), 48_000);
        let renderer: SharedRenderer = Arc::new(Mutex::new(renderer));
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();

        let thread = {
            let (shared, renderer) = (shared.clone(), renderer.clone());
            thread::Builder::new()
                .name("ampline-engine".into())
                .spawn(move || {
                    let (problem_tx, problem_rx) = mpsc::channel();
                    let output = match kind {
                        OutputKind::Device => {
                            DeviceOutput::open(renderer.clone(), shared.clone(), problem_tx.clone()).map(Output::Device)
                        }
                        OutputKind::Null => Ok(Output::Null(NullOutput::start(renderer.clone()))),
                        OutputKind::Manual { sample_rate } => {
                            if let Ok(mut renderer) = renderer.lock() {
                                renderer.set_sample_rate(sample_rate);
                            }
                            Ok(Output::Manual(sample_rate.max(1)))
                        }
                    };
                    let output = match output {
                        Ok(output) => output,
                        Err(error) => {
                            let _ = ready_tx.send(Err(error));
                            return;
                        }
                    };
                    let rate = output.sample_rate();
                    shared.device_rate.store(rate, Ordering::Relaxed);
                    let _ = ready_tx.send(Ok(rate));
                    Worker {
                        commands: command_rx,
                        events: event_tx,
                        side,
                        shared,
                        renderer,
                        output,
                        problems: problem_rx,
                        problem_tx,
                        rate,
                        epoch: 0,
                        current: None,
                        opening: None,
                        next: None,
                        draining: None,
                        pending_end: None,
            head: None,
                        locations: HashMap::new(),
                        infos: HashMap::new(),
                    }
                    .run();
                })
                .context("could not start the audio thread")?
        };

        let sample_rate = ready_rx.recv().map_err(|_| anyhow!("the audio thread ended unexpectedly"))??;
        let engine = Engine { commands: command_tx, shared, eq, vis, renderer, sample_rate, thread: Some(thread) };
        Ok((engine, event_rx))
    }

    /// Sends a command. Commands that change what is heard (load, stop, seek) silence
    /// the audio queued so far at once, before the engine thread gets to them.
    /// Returns the epoch the command runs under, for [`Shared::acked`].
    pub fn send(&self, command: Command) -> u32 {
        let epoch = match command {
            Command::Load { .. } | Command::Stop | Command::Seek(_) => {
                self.shared.epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
            }
            _ => self.shared.epoch.load(Ordering::Acquire),
        };
        match command {
            Command::Pause => self.shared.paused.store(true, Ordering::Relaxed),
            Command::Resume => self.shared.paused.store(false, Ordering::Relaxed),
            _ => {}
        }
        let _ = self.commands.send(Message { command, epoch });
        epoch
    }

    /// Volume, balance, pause state and position.
    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// Publishes equalizer settings to the output.
    pub fn set_eq(&self, eq: &EqSettings) {
        self.eq.set(eq);
    }

    /// Sample rate of the output when the engine started.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Appends the frames tapped for the visualizer since the last call.
    pub fn read_vis(&mut self, out: &mut Vec<Frame>) {
        while let Ok(frame) = self.vis.pop() {
            out.push(frame);
        }
    }

    /// Renders audio by hand, as a device callback would. Only meaningful with
    /// [`OutputKind::Manual`]. Returns the leading frames that hold audio.
    pub fn pull(&self, out: &mut [Frame]) -> usize {
        match self.renderer.lock() {
            Ok(mut renderer) => renderer.render(out),
            Err(_) => 0,
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.commands.send(Message { command: Command::Shutdown, epoch: 0 });
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

enum Output {
    Device(DeviceOutput),
    Null(NullOutput),
    Manual(u32),
}

impl Output {
    fn sample_rate(&self) -> u32 {
        match self {
            Output::Device(device) => device.sample_rate(),
            Output::Null(null) => null.sample_rate(),
            Output::Manual(rate) => *rate,
        }
    }
}

/// A track being decoded.
struct Track {
    id: TrackId,
    decoder: Decoder,
    resampler: Resampler,
    /// Resampled frames not yet cut into blocks; `pending_pos` is the first unused one.
    pending: Vec<Frame>,
    pending_pos: usize,
    /// Position in the track of the next frame to push, at the device rate.
    next_frame: u64,
    /// At least one block of this track has been pushed since it was opened, or it
    /// was opened past its start. A track that ends without this has no audio at all.
    produced: bool,
    eof: bool,
    /// Why decoding stopped, when it stopped because of an error.
    error: Option<String>,
    titles: Option<Receiver<String>>,
}

/// A decoder that is ready to use.
struct Opened {
    decoder: Decoder,
    titles: Option<Receiver<String>>,
    name: Option<String>,
    bitrate_kbps: Option<u32>,
}

/// A stream being connected on a helper thread.
struct Opening {
    id: TrackId,
    start: Duration,
    result: Receiver<anyhow::Result<Opened>>,
}

struct Worker {
    commands: Receiver<Message>,
    events: Sender<Event>,
    side: EngineSide,
    shared: Arc<Shared>,
    renderer: SharedRenderer,
    output: Output,
    problems: Receiver<OutputProblem>,
    problem_tx: Sender<OutputProblem>,
    rate: u32,
    /// Epoch stamped on the blocks being produced.
    epoch: u32,
    current: Option<Track>,
    opening: Option<Opening>,
    /// The track to continue with when the current one is fully decoded.
    next: Option<(TrackId, Location)>,
    /// A track whose last block is queued but has not been heard to the end yet.
    draining: Option<TrackId>,
    /// A track whose end marker must be queued again because a seek discarded it.
    pending_end: Option<TrackId>,
    /// The track the controller takes as the current one: the one it loaded, or the
    /// one last reported as started. A failure of any other track is the failure of a
    /// track that was meant to follow.
    head: Option<TrackId>,
    locations: HashMap<TrackId, Location>,
    infos: HashMap<TrackId, TrackInfo>,
}

/// Blocks pushed or chunks decoded per loop turn before commands are checked again.
const WORK_PER_TURN: usize = 32;

impl Worker {
    fn run(mut self) {
        loop {
            let mut worked = false;
            loop {
                match self.commands.try_recv() {
                    Ok(message) => {
                        if message.command == Command::Shutdown {
                            return;
                        }
                        self.handle(message);
                        worked = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            self.poll_problems();
            self.poll_opening();
            self.poll_render_events();
            self.poll_titles();
            worked |= self.decode_some();
            if !worked {
                match self.commands.recv_timeout(Duration::from_millis(5)) {
                    Ok(message) => {
                        if message.command == Command::Shutdown {
                            return;
                        }
                        self.handle(message);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn frames_at(&self, time: Duration) -> u64 {
        (time.as_secs_f64() * self.rate as f64).round() as u64
    }

    fn handle(&mut self, message: Message) {
        let epoch = message.epoch;
        self.dispatch(message);
        self.shared.acked_epoch.store(epoch, Ordering::Release);
    }

    fn dispatch(&mut self, message: Message) {
        match message.command {
            Command::Load { id, location, start, paused } => {
                self.adopt_epoch(message.epoch);
                self.clear();
                self.head = Some(id);
                self.shared.paused.store(paused, Ordering::Relaxed);
                self.shared.position_frames.store(self.frames_at(start), Ordering::Relaxed);
                self.begin_open(id, location, start);
            }
            Command::SetNext(next) => {
                self.next = next;
                // The current track is already fully queued: continue with the new one now.
                let idle = self.current.is_none() && self.opening.is_none() && self.pending_end.is_none();
                if idle && self.draining.is_some() {
                    self.open_next();
                }
            }
            Command::Pause => self.shared.paused.store(true, Ordering::Relaxed),
            Command::Resume => self.shared.paused.store(false, Ordering::Relaxed),
            Command::Stop => {
                self.adopt_epoch(message.epoch);
                self.clear();
                self.shared.paused.store(false, Ordering::Relaxed);
                self.shared.position_frames.store(0, Ordering::Relaxed);
            }
            Command::Seek(to) => {
                self.adopt_epoch(message.epoch);
                self.seek(to);
            }
            Command::Shutdown => {}
        }
    }

    /// Takes over the epoch a command was sent under. After the output was reopened the
    /// engine may already be past it; going back would stamp audio the renderer drops.
    fn adopt_epoch(&mut self, epoch: u32) {
        if newer_epoch(self.epoch, epoch) != self.epoch {
            self.epoch = epoch;
        } else {
            // Audio queued under the engine's own epoch since the reopen must not
            // outlive this command, so it gets a fresh one.
            self.epoch = self.shared.epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        }
    }

    /// Forgets everything that is playing, queued or being opened.
    fn clear(&mut self) {
        self.head = None;
        self.current = None;
        self.opening = None;
        self.next = None;
        self.draining = None;
        self.pending_end = None;
        self.locations.clear();
        self.infos.clear();
        self.shared.audible_track.store(0, Ordering::Relaxed);
    }

    fn fail(&mut self, id: TrackId, message: String) {
        self.emit(Event::TrackFailed { id, message });
        // A following track that fails after the one before it was heard to its end
        // leaves nothing playing, and nothing else would say so.
        let idle = self.current.is_none() && self.opening.is_none();
        if self.head.is_some() && self.head != Some(id) && idle && self.draining.is_none() && self.pending_end.is_none() {
            self.emit(Event::PlaybackFinished);
        }
    }

    /// Starts opening a track. Files open at once; streams connect on a helper thread
    /// so a slow server cannot hold up commands.
    fn begin_open(&mut self, id: TrackId, location: Location, start: Duration) {
        self.locations.insert(id, location.clone());
        match location {
            Location::File(path) => match Decoder::open(&path) {
                Ok(decoder) => self.install(id, Opened { decoder, titles: None, name: None, bitrate_kbps: None }, start),
                Err(error) => self.fail(id, format!("{error:#}")),
            },
            Location::Url(url) => {
                let (tx, rx) = mpsc::channel();
                let spawned = thread::Builder::new().name("ampline-stream-open".into()).spawn(move || {
                    let _ = tx.send(open_stream(&url));
                });
                match spawned {
                    Ok(_) => self.opening = Some(Opening { id, start, result: rx }),
                    Err(error) => self.fail(id, format!("could not start a thread for the stream: {error}")),
                }
            }
            // The player sends these to a Spotify device and never here.
            Location::Spotify(_) => self.fail(id, "Spotify tracks play on a Spotify device".to_string()),
        }
    }

    fn poll_opening(&mut self) {
        let Some(opening) = &self.opening else { return };
        let result = match opening.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow!("the stream could not be opened")),
        };
        let Some(Opening { id, start, .. }) = self.opening.take() else { return };
        match result {
            Ok(opened) => self.install(id, opened, start),
            Err(error) => self.fail(id, format!("{error:#}")),
        }
    }

    /// Makes an opened decoder the track being decoded.
    fn install(&mut self, id: TrackId, opened: Opened, start: Duration) {
        let Opened { mut decoder, titles, name, bitrate_kbps } = opened;
        let mut info = decoder.info().clone();
        if info.bitrate_kbps.is_none() {
            info.bitrate_kbps = bitrate_kbps;
        }
        let resampler = match Resampler::new(info.sample_rate, self.rate) {
            Ok(resampler) => resampler,
            Err(error) => return self.fail(id, format!("{error:#}")),
        };
        let mut next_frame = 0;
        if start > Duration::ZERO && info.seekable {
            let source_frame = (start.as_secs_f64() * info.sample_rate as f64).round() as u64;
            if let Err(error) = decoder.seek(source_frame) {
                return self.fail(id, format!("{error:#}"));
            }
            next_frame = self.frames_at(start);
        }
        self.infos.insert(id, info);
        self.current = Some(Track {
            id,
            decoder,
            resampler,
            pending: Vec::with_capacity(8192),
            pending_pos: 0,
            next_frame,
            // A track opened at an offset may have nothing left to play. That is its
            // end, not a failure.
            produced: next_frame > 0,
            eof: false,
            error: None,
            titles,
        });
        if let Some(name) = name {
            self.emit(Event::StreamTitle { id, title: name });
        }
    }

    fn open_next(&mut self) {
        if let Some((id, location)) = self.next.take() {
            self.begin_open(id, location, Duration::ZERO);
        }
    }

    fn seek(&mut self, to: Duration) {
        let audible = self.shared.audible_track.load(Ordering::Relaxed);
        let target = match (audible, &self.current) {
            (0, Some(track)) => track.id,
            (0, None) => return,
            (id, _) => id,
        };
        let seekable = self.infos.get(&target).is_some_and(|info| info.seekable);
        let target_frame = self.frames_at(to);

        if let Some(track) = self.current.as_mut().filter(|t| t.id == target) {
            if !seekable {
                // Only the queued audio is lost; decoding carries on from where it is.
                return;
            }
            let source_rate = self.infos.get(&target).map_or(self.rate, |info| info.sample_rate);
            let source_frame = (to.as_secs_f64() * source_rate as f64).round() as u64;
            if track.decoder.seek(source_frame).is_ok() {
                track.resampler.reset();
                track.pending.clear();
                track.pending_pos = 0;
                track.next_frame = target_frame;
                track.eof = false;
                track.error = None;
                self.shared.position_frames.store(target_frame, Ordering::Relaxed);
                return;
            }
            self.current = None;
        }

        // The audible track's decoder is gone: it was decoded to its end, and the track
        // after it may be queued or decoding already. Everything queued was discarded
        // with the old epoch, so the track after it has to start over as well.
        self.demote_successor(target);
        let location = self.locations.get(&target).cloned();
        match location {
            Some(location) if seekable => {
                self.shared.position_frames.store(target_frame, Ordering::Relaxed);
                self.begin_open(target, location, to);
            }
            // A track that cannot seek cannot be decoded again either: end it.
            _ => self.pending_end = Some(target),
        }
    }

    /// Makes the track that follows `target` the next track again, forgetting whatever
    /// of it was decoded or queued.
    fn demote_successor(&mut self, target: TrackId) {
        let successor = [
            self.draining,
            self.current.as_ref().map(|t| t.id),
            self.opening.as_ref().map(|o| o.id),
        ]
        .into_iter()
        .flatten()
        .find(|id| *id != target);
        if let Some(id) = successor
            && let Some(location) = self.locations.get(&id)
        {
            self.next = Some((id, location.clone()));
        }
        self.current = None;
        self.opening = None;
        self.draining = None;
        self.pending_end = None;
    }

    fn poll_render_events(&mut self) {
        while let Ok(event) = self.side.events.pop() {
            match event {
                RenderEvent::Started(id) => {
                    if let Some(info) = self.infos.get(&id) {
                        self.head = Some(id);
                        self.emit(Event::TrackStarted { id, info: info.clone() });
                    }
                    // Tracks before the audible one cannot be asked for again.
                    let keep: Vec<TrackId> = [
                        Some(id),
                        self.current.as_ref().map(|t| t.id),
                        self.next.as_ref().map(|n| n.0),
                        self.opening.as_ref().map(|o| o.id),
                        self.draining,
                        self.pending_end,
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    self.locations.retain(|k, _| keep.contains(k));
                    self.infos.retain(|k, _| keep.contains(k));
                }
                RenderEvent::Ended(id) => {
                    if !self.infos.contains_key(&id) {
                        continue;
                    }
                    self.emit(Event::TrackEnded { id });
                    if self.draining == Some(id) {
                        self.draining = None;
                    }
                    let idle = self.current.is_none() && self.opening.is_none();
                    if idle && self.draining.is_none() && self.pending_end.is_none() {
                        self.emit(Event::PlaybackFinished);
                    }
                }
            }
        }
    }

    fn poll_titles(&mut self) {
        let Some(track) = &self.current else { return };
        let Some(titles) = &track.titles else { return };
        while let Ok(title) = titles.try_recv() {
            self.emit(Event::StreamTitle { id: track.id, title });
        }
    }

    fn poll_problems(&mut self) {
        while let Ok(problem) = self.problems.try_recv() {
            let OutputProblem::Lost(reason) = problem else { continue };
            // Later reports about the stream that is being replaced are stale.
            while self.problems.try_recv().is_ok() {}
            self.reopen_output(reason);
        }
    }

    /// Replaces a lost device stream, falling back to the silent output.
    fn reopen_output(&mut self, reason: String) {
        let position = self.shared.position();
        // The old stream must be gone before a new one is opened on the same device.
        self.output = Output::Manual(self.rate);
        let mut reopened = None;
        for attempt in 0..3 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(500));
            }
            if let Ok(device) = DeviceOutput::open(self.renderer.clone(), self.shared.clone(), self.problem_tx.clone()) {
                reopened = Some(device);
                break;
            }
        }
        match reopened {
            Some(device) => self.output = Output::Device(device),
            None => {
                self.output = Output::Null(NullOutput::start(self.renderer.clone()));
                self.emit(Event::OutputError(format!("sound device lost ({reason}); continuing without sound")));
            }
        }
        let rate = self.output.sample_rate();
        if rate != self.rate {
            // Queued audio is at the old rate: decode again from where the listener was.
            let old = self.rate;
            self.rate = rate;
            self.shared.device_rate.store(rate, Ordering::Relaxed);
            self.epoch = self.shared.epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
            if let Some(track) = self.current.as_mut() {
                match Resampler::new(track.decoder.info().sample_rate, rate) {
                    Ok(resampler) => {
                        track.resampler = resampler;
                        track.pending.clear();
                        track.pending_pos = 0;
                        track.next_frame = rescale_frames(track.next_frame, old, rate);
                    }
                    Err(_) => self.current = None,
                }
            }
            let frames = self.shared.position_frames.load(Ordering::Relaxed);
            self.shared.position_frames.store(rescale_frames(frames, old, rate), Ordering::Relaxed);
            self.seek(position);
        }
    }

    /// Decodes and queues audio until the ring is full or a turn's worth of work is
    /// done. Returns whether anything was done.
    fn decode_some(&mut self) -> bool {
        let mut progressed = false;
        if let Some(id) = self.pending_end {
            let mut block = Block::empty(self.epoch, id, self.shared.position_frames.load(Ordering::Relaxed));
            block.last = true;
            if self.side.blocks.push(block).is_err() {
                return false;
            }
            self.pending_end = None;
            self.draining = Some(id);
            self.open_next();
            progressed = true;
        }
        for _ in 0..WORK_PER_TURN {
            let Some(track) = self.current.as_mut() else { break };
            let available = track.pending.len() - track.pending_pos;

            if available >= BLOCK_FRAMES || (track.eof && available > 0) {
                if self.side.blocks.is_full() {
                    break;
                }
                let n = available.min(BLOCK_FRAMES);
                let mut block = Block::empty(self.epoch, track.id, track.next_frame);
                block.data[..n].copy_from_slice(&track.pending[track.pending_pos..track.pending_pos + n]);
                block.len = n as u16;
                track.pending_pos += n;
                track.next_frame += n as u64;
                block.last = track.eof && track.pending_pos == track.pending.len();
                let last = block.last;
                if self.side.blocks.push(block).is_err() {
                    break;
                }
                track.produced = true;
                progressed = true;
                if last {
                    self.finish_track();
                }
                continue;
            }

            if track.eof {
                if track.produced {
                    // All audio is queued already; an empty block marks the end.
                    let mut block = Block::empty(self.epoch, track.id, track.next_frame);
                    block.last = true;
                    if self.side.blocks.push(block).is_err() {
                        break;
                    }
                    self.finish_track();
                } else {
                    let id = track.id;
                    let message = track.error.take().unwrap_or_else(|| "the track contains no audio".to_string());
                    self.current = None;
                    self.next = None;
                    self.fail(id, message);
                }
                progressed = true;
                continue;
            }

            if track.pending_pos > 0 {
                track.pending.drain(..track.pending_pos);
                track.pending_pos = 0;
            }
            match track.decoder.next_chunk() {
                Ok(Some(frames)) => track.resampler.process(frames, &mut track.pending),
                Ok(None) => {
                    track.resampler.flush(&mut track.pending);
                    track.eof = true;
                }
                Err(error) => {
                    track.resampler.flush(&mut track.pending);
                    track.eof = true;
                    track.error = Some(format!("{error:#}"));
                }
            }
            progressed = true;
        }
        progressed
    }

    /// The current track is fully queued: remember that it is still being heard and
    /// move on to the next one, if any.
    fn finish_track(&mut self) {
        if let Some(track) = self.current.take() {
            self.draining = Some(track.id);
        }
        self.open_next();
    }
}

/// The later of two epochs, which count up and may wrap around.
fn newer_epoch(current: u32, candidate: u32) -> u32 {
    if (candidate.wrapping_sub(current) as i32) > 0 { candidate } else { current }
}

/// A frame count at one sample rate expressed at another.
fn rescale_frames(frames: u64, from: u32, to: u32) -> u64 {
    if from == 0 {
        return frames;
    }
    (frames as u128 * to as u128 / from as u128) as u64
}

/// Connects to a stream and probes its format.
fn open_stream(url: &str) -> anyhow::Result<Opened> {
    let stream = stream::open(url, &StreamOptions::default())?;
    let decoder = Decoder::from_source(stream.source, stream.extension.as_deref(), stream.mime.as_deref())
        .with_context(|| format!("cannot play {url}"))?;
    Ok(Opened { decoder, titles: Some(stream.titles), name: stream.name, bitrate_kbps: stream.bitrate_kbps })
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use super::*;
    use crate::audio::testutil::{wav_bytes, write_wav};

    const RATE: u32 = 44_100;

    /// The sample value a fixture holds at a frame, as the decoder returns it.
    fn value(frame: u64) -> f32 {
        ramp(frame) as f32 / 32768.0
    }

    fn ramp(frame: u64) -> i16 {
        ((frame % 20_000) as i32 - 10_000) as i16
    }

    fn fixture(dir: &Path, name: &str, frames: u64) -> Location {
        let path = dir.join(name);
        write_wav(&path, RATE, frames, ramp);
        Location::File(path)
    }

    fn engine() -> (Engine, Receiver<Event>) {
        Engine::start(OutputKind::Manual { sample_rate: RATE }).expect("engine")
    }

    fn load(engine: &Engine, id: TrackId, location: &Location) {
        engine.send(Command::Load { id, location: location.clone(), start: Duration::ZERO, paused: false });
    }

    /// Pulls exactly `count` frames of audio, waiting for the engine to deliver them.
    fn pull(engine: &Engine, count: usize) -> Vec<Frame> {
        let mut out = Vec::with_capacity(count);
        let mut buffer = [[0.0f32; 2]; 480];
        let deadline = Instant::now() + Duration::from_secs(10);
        while out.len() < count {
            let want = (count - out.len()).min(buffer.len());
            let got = engine.pull(&mut buffer[..want]);
            out.extend_from_slice(&buffer[..got]);
            if got == 0 {
                assert!(Instant::now() < deadline, "timed out after {} of {count} frames", out.len());
                thread::sleep(Duration::from_millis(1));
            }
        }
        out
    }

    /// Pulls until the given event arrives, returning the audio and all events seen.
    fn pull_until(engine: &Engine, events: &Receiver<Event>, stop: impl Fn(&Event) -> bool) -> (Vec<Frame>, Vec<Event>) {
        let mut audio = Vec::new();
        let mut seen = Vec::new();
        let mut buffer = [[0.0f32; 2]; 333];
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let got = engine.pull(&mut buffer);
            audio.extend_from_slice(&buffer[..got]);
            while let Ok(event) = events.try_recv() {
                let done = stop(&event);
                seen.push(event);
                if done {
                    return (audio, seen);
                }
            }
            assert!(Instant::now() < deadline, "timed out; events so far: {seen:?}");
            if got == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn wait_for(events: &Receiver<Event>, stop: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match events.recv_timeout(Duration::from_millis(50)) {
                Ok(event) if stop(&event) => return event,
                Ok(_) => {}
                Err(_) => assert!(Instant::now() < deadline, "timed out waiting for an event"),
            }
        }
    }

    fn kinds(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .map(|e| match e {
                Event::TrackStarted { id, .. } => format!("started {id}"),
                Event::TrackEnded { id } => format!("ended {id}"),
                Event::PlaybackFinished => "finished".to_string(),
                Event::TrackFailed { id, .. } => format!("failed {id}"),
                Event::StreamTitle { id, .. } => format!("title {id}"),
                Event::OutputError(_) => "output error".to_string(),
            })
            .collect()
    }

    #[test]
    fn two_tracks_play_back_to_back_without_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (fixture(dir.path(), "a.wav", 30_000), fixture(dir.path(), "b.wav", 20_000));
        let (engine, events) = engine();
        load(&engine, 1, &a);
        engine.send(Command::SetNext(Some((2, b))));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 50_000, "every frame of both tracks, and nothing else");
        assert_eq!(kinds(&seen), ["started 1", "ended 1", "started 2", "ended 2", "finished"]);
        // After the fade-in the samples are exact, across the track boundary too.
        for (i, frame) in audio.iter().enumerate().skip(400) {
            let expected = if i < 30_000 { value(i as u64) } else { value(i as u64 - 30_000) };
            assert_eq!(frame[0], expected, "frame {i}");
            assert_eq!(frame[1], expected);
        }
        match &seen[0] {
            Event::TrackStarted { info, .. } => {
                assert_eq!(info.sample_rate, RATE);
                assert_eq!(info.channels, 2);
                assert!(info.seekable);
                assert_eq!(info.duration, Some(Duration::from_secs_f64(30_000.0 / RATE as f64)));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn next_track_set_late_still_continues() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (fixture(dir.path(), "a.wav", 6_000), fixture(dir.path(), "b.wav", 5_000));
        let (engine, events) = engine();
        load(&engine, 1, &a);
        // The whole of track 1 fits in the ring, so it is fully queued before this arrives.
        pull(&engine, 1_000);
        thread::sleep(Duration::from_millis(50));
        engine.send(Command::SetNext(Some((2, b))));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 5_000 + 5_000);
        assert_eq!(kinds(&seen), ["started 1", "ended 1", "started 2", "ended 2", "finished"]);
    }

    #[test]
    fn seek_lands_on_the_exact_frame_and_old_audio_is_never_heard() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 200_000);
        let (engine, _events) = engine();
        load(&engine, 1, &a);
        pull(&engine, 2_000);
        engine.send(Command::Seek(Duration::from_secs(2)));
        let audio = pull(&engine, 3_000);
        let base = 2 * RATE as u64;
        for (i, frame) in audio.iter().enumerate() {
            let exact = value(base + i as u64);
            if i >= 400 {
                assert_eq!(frame[0], exact, "frame {i} after the seek");
            } else {
                // Fading in: scaled down, never audio from the old position.
                assert!(frame[0].abs() <= exact.abs() + 1e-6, "frame {i}: {} vs {exact}", frame[0]);
            }
        }
        assert_eq!(engine.shared().position_frames.load(Ordering::Relaxed), base + 3_000);
        assert_eq!(engine.shared().position(), Duration::from_secs_f64((base + 3_000) as f64 / RATE as f64));
    }

    #[test]
    fn seek_while_paused_with_a_full_ring_does_not_deadlock() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 300_000);
        let (engine, events) = engine();
        engine.send(Command::Load { id: 1, location: a, start: Duration::ZERO, paused: true });
        thread::sleep(Duration::from_millis(100));
        let mut buffer = [[0.0f32; 2]; 256];
        assert_eq!(engine.pull(&mut buffer), 0, "paused: silence");
        for seconds in [5, 1, 3] {
            engine.send(Command::Seek(Duration::from_secs(seconds)));
            engine.pull(&mut buffer);
        }
        // The engine thread sets the position, in its own time.
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.shared().position() != Duration::from_secs(3) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(engine.shared().position(), Duration::from_secs(3), "position shows the target while paused");
        engine.send(Command::Resume);
        let audio = pull(&engine, 1_000);
        let base = 3 * RATE as u64;
        for (i, frame) in audio.iter().enumerate().skip(400) {
            assert_eq!(frame[0], value(base + i as u64));
        }
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackStarted { .. })), Event::TrackStarted { id: 1, .. }));
    }

    #[test]
    fn load_can_start_in_the_middle_of_a_track() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 100_000);
        let (engine, _events) = engine();
        engine.send(Command::Load { id: 1, location: a, start: Duration::from_secs(1), paused: false });
        let audio = pull(&engine, 1_000);
        for (i, frame) in audio.iter().enumerate().skip(400) {
            assert_eq!(frame[0], value(RATE as u64 + i as u64));
        }
    }

    #[test]
    fn pause_gives_silence_and_resume_continues() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 100_000);
        let (engine, _events) = engine();
        load(&engine, 1, &a);
        pull(&engine, 5_000);
        engine.send(Command::Pause);
        let mut buffer = [[0.0f32; 2]; 480];
        let faded = engine.pull(&mut buffer);
        assert!(faded <= 241);
        for _ in 0..10 {
            assert_eq!(engine.pull(&mut buffer), 0);
            assert!(buffer.iter().all(|f| *f == [0.0, 0.0]));
        }
        let position = engine.shared().position_frames.load(Ordering::Relaxed);
        assert_eq!(position, 5_000 + faded as u64);
        engine.send(Command::Resume);
        let audio = pull(&engine, 1_000);
        for (i, frame) in audio.iter().enumerate().skip(400) {
            assert_eq!(frame[0], value(position + i as u64));
        }
    }

    #[test]
    fn stop_silences_at_once_and_clears_the_position() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 100_000);
        let (engine, events) = engine();
        load(&engine, 1, &a);
        pull(&engine, 5_000);
        engine.send(Command::Stop);
        let mut buffer = [[0.0f32; 2]; 480];
        assert_eq!(engine.pull(&mut buffer), 0, "silent on the very next callback");
        thread::sleep(Duration::from_millis(50));
        assert_eq!(engine.shared().position(), Duration::ZERO);
        assert_eq!(engine.shared().audible_track.load(Ordering::Relaxed), 0);
        assert_eq!(engine.pull(&mut buffer), 0);
        // Stopping does not report the track as ended or playback as finished.
        let seen: Vec<Event> = events.try_iter().collect();
        assert!(kinds(&seen).iter().all(|k| k == "started 1"), "{seen:?}");
        // The engine is still usable.
        load(&engine, 2, &fixture(dir.path(), "b.wav", 2_000));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 2_000);
        assert_eq!(kinds(&seen), ["started 2", "ended 2", "finished"]);
    }

    #[test]
    fn unplayable_tracks_fail_and_the_engine_keeps_working() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = engine();

        load(&engine, 1, &Location::File(dir.path().join("missing.wav")));
        match wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })) {
            Event::TrackFailed { id, message } => {
                assert_eq!(id, 1);
                assert!(message.contains("missing.wav"), "{message}");
            }
            other => panic!("unexpected {other:?}"),
        }

        let text = dir.path().join("notes.mp3");
        std::fs::write(&text, "this is not audio\n".repeat(200)).unwrap();
        load(&engine, 2, &Location::File(text));
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })), Event::TrackFailed { id: 2, .. }));

        load(&engine, 3, &Location::File(dir.path().to_path_buf()));
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })), Event::TrackFailed { id: 3, .. }));

        std::fs::write(dir.path().join("empty.wav"), b"").unwrap();
        load(&engine, 4, &Location::File(dir.path().join("empty.wav")));
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })), Event::TrackFailed { id: 4, .. }));

        let mut buffer = [[0.0f32; 2]; 64];
        assert_eq!(engine.pull(&mut buffer), 0);
        load(&engine, 5, &fixture(dir.path(), "ok.wav", 3_000));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 3_000);
        assert_eq!(kinds(&seen), ["started 5", "ended 5", "finished"]);
    }

    #[test]
    fn an_unplayable_next_track_is_reported_and_playback_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 8_000);
        let (engine, events) = engine();
        load(&engine, 1, &a);
        engine.send(Command::SetNext(Some((2, Location::File(dir.path().join("gone.wav"))))));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 8_000);
        let kinds = kinds(&seen);
        assert!(kinds.contains(&"failed 2".to_string()), "{kinds:?}");
        assert_eq!(kinds.iter().filter(|k| *k != "failed 2").collect::<Vec<_>>(), ["started 1", "ended 1", "finished"]);
    }

    #[test]
    fn seeking_back_into_a_track_that_is_already_fully_decoded() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (fixture(dir.path(), "a.wav", 10_000), fixture(dir.path(), "b.wav", 4_000));
        let (engine, events) = engine();
        load(&engine, 1, &a);
        engine.send(Command::SetNext(Some((2, b))));
        pull(&engine, 1_000);
        // By now track 1 is fully queued and track 2 is being decoded behind it.
        thread::sleep(Duration::from_millis(50));
        engine.send(Command::Seek(Duration::from_secs_f64(4_410.0 / RATE as f64)));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), (10_000 - 4_410) + 4_000, "rest of track 1, then all of track 2");
        for (i, frame) in audio.iter().enumerate().skip(400) {
            let expected = if i < 5_590 { value(4_410 + i as u64) } else { value(i as u64 - 5_590) };
            assert_eq!(frame[0], expected, "frame {i}");
        }
        assert_eq!(kinds(&seen), ["started 1", "ended 1", "started 2", "ended 2", "finished"]);
    }

    #[test]
    fn seeking_past_the_end_moves_on_to_the_next_track() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (fixture(dir.path(), "a.wav", 50_000), fixture(dir.path(), "b.wav", 3_000));
        let (engine, events) = engine();
        load(&engine, 1, &a);
        engine.send(Command::SetNext(Some((2, b))));
        pull(&engine, 500);
        engine.send(Command::Seek(Duration::from_secs(3_600)));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 3_000);
        assert_eq!(kinds(&seen), ["started 1", "ended 1", "started 2", "ended 2", "finished"]);
    }

    #[test]
    fn audio_is_resampled_to_the_device_rate() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 44_100);
        let (engine, events) = Engine::start(OutputKind::Manual { sample_rate: 48_000 }).unwrap();
        assert_eq!(engine.sample_rate(), 48_000);
        load(&engine, 1, &a);
        let (audio, _) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert!((audio.len() as i64 - 48_000).abs() <= 16, "one second in, one second out: {}", audio.len());
        let position = engine.shared().position().as_secs_f64();
        assert!((position - 1.0).abs() < 0.001, "{position}");
    }

    #[test]
    fn equalizer_and_volume_reach_the_audio_and_the_visualizer_tap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dc.wav");
        write_wav(&path, RATE, 60_000, |_| 16_384);
        let (mut engine, _events) = engine();
        load(&engine, 1, &Location::File(path));
        let audio = pull(&engine, 4_000);
        assert_eq!(audio[3_999], [0.5, 0.5]);

        engine.shared().set_volume(0.5);
        let audio = pull(&engine, 4_000);
        assert!((audio[3_999][0] - 0.25).abs() < 1e-4);

        engine.shared().set_volume(1.0);
        engine.set_eq(&EqSettings { enabled: true, preamp_db: -12.0, ..Default::default() });
        // The tap drops frames once it is full, so empty it before the part compared below.
        engine.read_vis(&mut Vec::new());
        let audio = pull(&engine, 4_000);
        assert!((audio[3_999][0] - 0.5 * 10f32.powf(-12.0 / 20.0)).abs() < 1e-3);

        let mut tapped = Vec::new();
        engine.read_vis(&mut tapped);
        assert_eq!(tapped.len(), 4_000);
        assert_eq!(tapped[tapped.len() - 1], audio[3_999], "the tap carries the processed signal");
    }

    #[test]
    fn dropping_the_engine_ends_its_thread() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 100_000);
        let (engine, events) = engine();
        load(&engine, 1, &a);
        pull(&engine, 1_000);
        drop(engine);
        // The event channel closes once the thread is gone.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match events.recv_timeout(Duration::from_millis(20)) {
                Err(RecvTimeoutError::Disconnected) => break,
                _ => assert!(Instant::now() < deadline, "engine thread still alive"),
            }
        }
    }

    #[test]
    fn the_silent_output_plays_in_real_time() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a.wav", 4_410);
        let (engine, events) = Engine::start(OutputKind::Null).unwrap();
        let begun = Instant::now();
        load(&engine, 1, &a);
        wait_for(&events, |e| *e == Event::PlaybackFinished);
        let took = begun.elapsed();
        assert!(took >= Duration::from_millis(80) && took < Duration::from_secs(3), "0.1 s of audio took {took:?}");
    }

    /// Serves one HTTP response on a local port and returns its URL.
    fn serve(response: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            if let Ok((mut socket, _)) = listener.accept() {
                let mut request = [0u8; 2048];
                let _ = std::io::Read::read(&mut socket, &mut request);
                let _ = socket.write_all(&response);
            }
        });
        format!("http://{address}/stream.wav")
    }

    #[test]
    fn a_stream_plays_reports_its_name_and_cannot_seek() {
        let body = wav_bytes(RATE, 20_000, ramp);
        let mut response = b"HTTP/1.0 200 OK\r\nContent-Type: audio/wav\r\nicy-name: Test Station\r\nicy-br: 128\r\n\r\n".to_vec();
        response.extend_from_slice(&body);
        let url = serve(response);

        let (engine, events) = engine();
        load(&engine, 1, &Location::Url(url));
        let (audio, seen) = pull_until(&engine, &events, |e| matches!(e, Event::TrackStarted { .. }));
        let info = match seen.last() {
            Some(Event::TrackStarted { id: 1, info }) => info.clone(),
            other => panic!("unexpected {other:?}"),
        };
        assert!(!info.seekable);
        assert!(seen.contains(&Event::StreamTitle { id: 1, title: "Test Station".to_string() }), "{seen:?}");

        // A stream cannot seek: asking only loses the audio that was queued, and the
        // track still comes to its end.
        engine.send(Command::Seek(Duration::from_secs(1)));
        let (rest, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert!(audio.len() + rest.len() <= 20_000);
        assert!(kinds(&seen).ends_with(&["ended 1".to_string(), "finished".to_string()]));
    }

    #[test]
    fn a_stream_that_cannot_be_opened_fails_without_blocking_commands() {
        // A server that accepts and never answers.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let keep = thread::spawn(move || {
            let socket = listener.accept();
            thread::sleep(Duration::from_secs(2));
            drop(socket);
        });
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = engine();
        load(&engine, 1, &Location::Url(format!("http://{address}/")));
        thread::sleep(Duration::from_millis(50));
        // While the stream is still connecting, another track can be loaded and played.
        load(&engine, 2, &fixture(dir.path(), "a.wav", 2_000));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 2_000);
        assert_eq!(kinds(&seen), ["started 2", "ended 2", "finished"], "the abandoned stream reports nothing");

        load(&engine, 3, &Location::Url("http://127.0.0.1:1/".to_string()));
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })), Event::TrackFailed { id: 3, .. }));
        load(&engine, 4, &Location::Url("ftp://example.invalid/a.mp3".to_string()));
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })), Event::TrackFailed { id: 4, .. }));
        let _ = keep.join();
    }

    #[test]
    fn a_following_stream_that_fails_late_still_finishes_playback() {
        // The server takes the connection and hangs up without an answer, after the
        // track before the stream has been heard to its end. It waits long enough for
        // that to be so on a slow machine too.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let keep = thread::spawn(move || {
            let socket = listener.accept();
            thread::sleep(Duration::from_millis(2000));
            drop(socket);
        });
        let dir = tempfile::tempdir().unwrap();
        let (engine, events) = engine();
        load(&engine, 1, &fixture(dir.path(), "a.wav", 2_000));
        engine.send(Command::SetNext(Some((2, Location::Url(format!("http://{address}/"))))));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(audio.len(), 2_000);
        assert_eq!(kinds(&seen), ["started 1", "ended 1", "failed 2", "finished"]);
        let _ = keep.join();

        // The first track of a load failing is reported once, without a finish.
        load(&engine, 3, &Location::Url("http://127.0.0.1:1/".to_string()));
        assert!(matches!(wait_for(&events, |e| matches!(e, Event::TrackFailed { .. })), Event::TrackFailed { id: 3, .. }));
        thread::sleep(Duration::from_millis(50));
        assert!(events.try_recv().is_err(), "nothing follows the failure of a loaded track");
    }

    #[test]
    fn seeking_to_the_end_of_a_fully_queued_track_ends_it_normally() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (fixture(dir.path(), "a.wav", 8_000), fixture(dir.path(), "b.wav", 3_000));
        let length = Duration::from_secs_f64(8_000.0 / RATE as f64);

        // Alone: the track ends and playback finishes, with no failure.
        let (engine, events) = engine();
        load(&engine, 1, &a);
        pull(&engine, 1_000);
        thread::sleep(Duration::from_millis(30));
        engine.send(Command::Seek(length));
        let (_, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(kinds(&seen), ["started 1", "ended 1", "finished"]);

        // With a track after it: that one plays, from its first frame.
        load(&engine, 2, &a);
        engine.send(Command::SetNext(Some((3, b))));
        pull(&engine, 1_000);
        thread::sleep(Duration::from_millis(30));
        engine.send(Command::Seek(length + Duration::from_secs(5)));
        let (audio, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(kinds(&seen), ["started 2", "ended 2", "started 3", "ended 3", "finished"]);
        assert_eq!(audio.len(), 3_000);
        // The first few milliseconds after a seek fade in.
        assert_eq!(audio[1_000][0], value(1_000));

        // Paused: nothing moves on until playback resumes.
        load(&engine, 4, &a);
        pull(&engine, 1_000);
        thread::sleep(Duration::from_millis(30));
        while events.try_recv().is_ok() {}
        engine.send(Command::Pause);
        engine.send(Command::Seek(length));
        thread::sleep(Duration::from_millis(60));
        let mut buffer = [[0.0f32; 2]; 512];
        engine.pull(&mut buffer);
        thread::sleep(Duration::from_millis(30));
        assert!(engine.shared().paused.load(Ordering::Relaxed));
        assert!(events.try_recv().is_err(), "a paused seek to the end reports nothing yet");
        engine.send(Command::Resume);
        let (_, seen) = pull_until(&engine, &events, |e| *e == Event::PlaybackFinished);
        assert_eq!(kinds(&seen), ["ended 4", "finished"]);
    }

    #[test]
    fn epochs_only_move_forward_and_frame_counts_rescale() {
        assert_eq!(newer_epoch(5, 6), 6);
        assert_eq!(newer_epoch(6, 5), 6, "a command sent before the output was reopened");
        assert_eq!(newer_epoch(6, 6), 6);
        assert_eq!(newer_epoch(u32::MAX, 1), 1, "wrapping around");
        assert_eq!(newer_epoch(1, u32::MAX), 1);
        assert_eq!(rescale_frames(44_100, 44_100, 48_000), 48_000);
        assert_eq!(rescale_frames(96_000, 48_000, 44_100), 88_200);
        assert_eq!(rescale_frames(7, 0, 48_000), 7);
        assert_eq!(rescale_frames(u64::MAX / 2, 1, 2), u64::MAX - 1);
    }

    #[test]
    fn commands_for_nothing_are_harmless() {
        let (engine, events) = engine();
        engine.send(Command::Seek(Duration::from_secs(5)));
        engine.send(Command::Pause);
        engine.send(Command::Resume);
        engine.send(Command::SetNext(Some((9, Location::File(PathBuf::from("nowhere.wav"))))));
        engine.send(Command::SetNext(None));
        engine.send(Command::Stop);
        engine.send(Command::Stop);
        thread::sleep(Duration::from_millis(50));
        let mut buffer = [[0.0f32; 2]; 64];
        assert_eq!(engine.pull(&mut buffer), 0);
        assert!(events.try_iter().next().is_none());
    }
}
