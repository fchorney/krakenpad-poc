//! A run, free loop or a chart, on a thread of its own: it owns the audio stream and
//! the pad reader and turns each press into a [`Tap`], so nothing about timing
//! waits on the window being drawn.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui;
use krakenpad::Pad;

use super::audio::SongClock;
use super::audio::backend::{Device, Output};
use super::autoplay::Edge;
use super::beats::{Grid, Tap};
use super::chart::{Kind, Note, ROWS_PER_BEAT};
use super::clock;
use super::devtime::{self, Comparison, DeviceEdge, ReportEdge, Watcher};
use super::input::Event;
use super::input::backend::Reader;
use super::judge::{Judge, Windows};
use super::session::Reading;
use super::synth::{Mix, Synth};

/// Taps kept, far more than a sitting's worth.
const TAPS_KEPT: usize = 4096;

/// The output in use.
#[derive(Clone, Debug)]
pub struct DeviceDesc {
    pub name: String,
    pub uid: String,
    pub sample_rate: u32,
    pub latency_ms: f64,
    pub wireless: bool,
}

impl From<&Device> for DeviceDesc {
    fn from(d: &Device) -> Self {
        Self {
            name: d.name.clone(),
            uid: d.uid.clone(),
            sample_rate: d.sample_rate,
            latency_ms: d.latency_ns() as f64 / 1e6,
            wireless: d.wireless,
        }
    }
}

/// The default output, as it is now.
pub fn default_device() -> Result<DeviceDesc, String> {
    Device::default_output().map(|d| DeviceDesc::from(&d))
}

/// How far behind the present a chart is judged: reports arrive a little after
/// their time (71 ms at worst, measured), and one must not come after its note
/// was given up on.
const JUDGE_BEHIND_MS: f64 = 100.0;

/// A chart to play.
pub struct PlaySetup {
    pub notes: Arc<[Note]>,
    pub windows: Windows,
    /// The global offset, ms.
    pub offset_ms: f64,
    /// The only pad that counts, or every pad.
    pub pad: Option<String>,
    pub assist_tick: bool,
    /// Steps of the autoplayer's, which then plays instead of the pads.
    pub autoplay: Option<Vec<Edge>>,
    /// The pads whose sensor readings are kept.
    pub sensors: Vec<Pad>,
    /// An A/B trial's changes of side, (ms, the changed config), and where
    /// they are sent.
    pub switches: Vec<(f64, bool)>,
    pub switch: Option<Sender<bool>>,
    /// The pads' own step times, kept beside the reports'.
    pub device: Option<Watcher>,
    /// Judge by those, not by when the reports arrived.
    pub by_device: bool,
}

/// A chart being played.
pub struct Play {
    pub judge: Judge,
    /// Every press and release the judge was given.
    pub edges: Vec<Edge>,
    pub readings: Vec<Reading>,
    /// Each panel's last reading kept, by the master's clock.
    seen: HashMap<(u8, u8), u32>,
    setup: PlaySetup,
    /// The next of the autoplayer's edges.
    next: usize,
    /// The next of the trial's changes.
    switched: usize,
    /// Each pad's panels, of those that count.
    pads: HashMap<Arc<str>, u16>,
    /// Every change the reports made, and every edge the pads stamped.
    pub reported: Vec<ReportEdge>,
    pub stamped: Vec<DeviceEdge>,
}

impl Play {
    fn new(setup: PlaySetup, bpm: f64) -> Self {
        Self {
            judge: Judge::new(&setup.notes, bpm, setup.windows),
            edges: Vec::new(),
            readings: Vec::new(),
            seen: HashMap::new(),
            setup,
            next: 0,
            switched: 0,
            pads: HashMap::new(),
            reported: Vec::new(),
            stamped: Vec::new(),
        }
    }

    /// The pads' step times against the reports', if the pads were asked for
    /// them.
    pub fn comparison(&self) -> Option<Comparison> {
        let w = self.setup.device.as_ref()?;
        Some(devtime::compare(
            &self.reported,
            &self.stamped,
            w.lost(),
            w.quality(),
        ))
    }

    /// The pad stamped a step, `at` ms into the song.
    fn stamped_step(&mut self, e: DeviceEdge, at: f64) {
        if self.setup.autoplay.is_some()
            || self.setup.pad.as_deref().is_some_and(|p| p != &*e.serial)
        {
            return;
        }
        if self.setup.by_device {
            self.edge(Edge {
                at,
                panel: e.panel,
                down: e.down,
            });
        }
        self.stamped.push(e);
    }

    /// A pad's panels as of `at` ms: what changed goes to the judge.
    fn pad(&mut self, serial: &Arc<str>, mask: u16, at: f64, ns: u64) {
        if self.setup.autoplay.is_some()
            || self.setup.pad.as_deref().is_some_and(|p| p != &**serial)
        {
            return;
        }
        let held = |pads: &HashMap<Arc<str>, u16>| pads.values().fold(0, |a, m| a | m);
        let was = held(&self.pads);
        let was_here = self.pads.insert(Arc::clone(serial), mask).unwrap_or(0);
        let now = held(&self.pads);
        for panel in 0..9 {
            let down = now >> panel & 1 != 0;
            if down != (was >> panel & 1 != 0) && !self.setup.by_device {
                self.edge(Edge { at, panel, down });
            }
            if (mask ^ was_here) >> panel & 1 != 0 {
                self.reported.push(ReportEdge {
                    serial: Arc::clone(serial),
                    at: ns,
                    panel,
                    down: mask >> panel & 1 != 0,
                });
            }
        }
    }

    fn edge(&mut self, e: Edge) {
        if e.down {
            self.judge.press(e.panel, e.at);
        } else {
            self.judge.release(e.panel, e.at);
        }
        self.edges.push(e);
    }

    /// Keeps the sensor readings that are new, the present being `now` ms. The
    /// telemetry comes about every 9 ms for each panel, and this is called more
    /// often than that.
    fn read(&mut self, now: f64) {
        for pad in &self.setup.sensors {
            let snapshot = pad.snapshot();
            for panel in &snapshot.panels {
                let (Some(sample), Some(received)) = (panel.sample, panel.received) else {
                    continue;
                };
                let key = (snapshot.player, sample.panel);
                if self.seen.insert(key, sample.master_us) != Some(sample.master_us) {
                    self.readings.push(Reading {
                        at: now - received.elapsed().as_secs_f64() * 1e3,
                        player: snapshot.player,
                        sample,
                    });
                }
            }
        }
    }

    /// The present is `now` ms.
    fn tick(&mut self, now: f64) {
        self.read(now);
        while let Some(&e) = self
            .setup
            .autoplay
            .as_ref()
            .and_then(|a| a.get(self.next))
            .filter(|e| e.at <= now)
        {
            self.edge(e);
            self.next += 1;
        }
        while let Some(&(at, side)) = self.setup.switches.get(self.switched)
            && at <= now
        {
            if let Some(tx) = &self.setup.switch {
                // Its thread outlasts the run.
                let _ = tx.send(side);
            }
            self.switched += 1;
        }
        self.judge.advance(now - JUDGE_BEHIND_MS);
    }
}

/// Anything that makes a run's times less than what they should be.
#[derive(Clone, Copy, Debug, Default)]
pub struct Faults {
    /// Buffers the hardware gave no time for.
    pub no_host_time: u64,
    /// Times the device skipped samples.
    pub skips: u64,
    /// Times the clock jumped.
    pub jumps: u64,
    /// Buffer times thrown away unread.
    pub anchors_lost: u64,
    /// Pad changes that never arrived.
    pub missed_reports: u64,
}

pub struct State {
    pub device: DeviceDesc,
    pub buffer_frames: u32,
    pub grid: Grid,
    pub clock: SongClock,
    /// Since the stream was last opened, oldest first.
    pub taps: Vec<Tap>,
    pub faults: Faults,
    /// Times the stream was reopened because the output changed.
    pub reopened: u32,
    /// The chart being played; none in the free loop.
    pub play: Option<Play>,
    pub error: Option<String>,
}

impl State {
    /// The beat being heard at host time `at`, fractional.
    pub fn beat_at(&self, at: u64) -> Option<f64> {
        self.clock.frame_at(at).map(|f| self.grid.beat_at(f))
    }

    /// The time in a chart heard at host time `at`: ms from the start of the
    /// music, less the global offset.
    pub fn song_ms(&self, at: u64) -> Option<f64> {
        let offset = self.play.as_ref()?.setup.offset_ms;
        self.beat_at(at)
            .map(|b| b * 60_000.0 / self.grid.bpm - offset)
    }
}

/// A running loop. Dropping it stops the sound.
pub struct Engine {
    state: Arc<Mutex<State>>,
    pub mix: Arc<Mix>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(
        bpm: f64,
        mix: Arc<Mix>,
        play: Option<PlaySetup>,
        repaint: egui::Context,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let thread = {
            let (mix, stop) = (Arc::clone(&mix), Arc::clone(&stop));
            std::thread::Builder::new()
                .name("tester".into())
                .spawn(move || {
                    // The stream is made, and stays, on this thread.
                    let opened = Reader::start().and_then(|input| {
                        let (output, mut state) = open(bpm, &mix, play.as_ref())?;
                        state.play = play.map(|p| Play::new(p, bpm));
                        Ok((input, output, Arc::new(Mutex::new(state))))
                    });
                    match opened {
                        Ok((input, output, state)) => {
                            let _ = ready_tx.send(Ok(Arc::clone(&state)));
                            run(&input, output, &state, &mix, &stop, &repaint);
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                        }
                    }
                })
                .map_err(|e| format!("can't start the tester's thread: {e}"))?
        };
        let state = ready
            .recv()
            .map_err(|_| "the tester's thread stopped".to_string())??;
        Ok(Self {
            state,
            mix,
            stop,
            thread: Some(thread),
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open(bpm: f64, mix: &Arc<Mix>, play: Option<&PlaySetup>) -> Result<(Output, State), String> {
    let device = Device::default_output()?;
    let grid = Grid::new(device.sample_rate, bpm);
    let mut ticks: Vec<u64> = play
        .filter(|p| p.assist_tick)
        .into_iter()
        .flat_map(|p| p.notes.iter())
        .filter(|n| n.kind != Kind::Mine)
        .map(|n| grid.start + f64::from(n.row) / f64::from(ROWS_PER_BEAT) * grid.period())
        .map(|frame| frame.round() as u64)
        .collect();
    ticks.dedup();
    let output = Output::start(Synth {
        grid,
        mix: Arc::clone(mix),
        ticks: ticks.into(),
    })?;
    if output.device != device {
        return Err("the audio output changed while opening; try again".into());
    }
    let state = State {
        device: DeviceDesc::from(&output.device),
        buffer_frames: output.buffer_frames,
        grid,
        clock: SongClock::new(device.sample_rate),
        taps: Vec::new(),
        faults: Faults::default(),
        reopened: 0,
        play: None,
        error: None,
    };
    Ok((output, state))
}

fn run(
    input: &Reader,
    mut output: Output,
    state: &Mutex<State>,
    mix: &Arc<Mix>,
    stop: &AtomicBool,
    repaint: &egui::Context,
) {
    let mut next_sample_time = None;
    // Each pad's last panels and sequence number.
    let mut pads: HashMap<Arc<str>, (u16, u8)> = HashMap::new();
    let mut lost = 0;
    let mut check = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let event = input.events().recv_timeout(Duration::from_millis(5)).ok();
        let mut st = state.lock().unwrap();
        // Anchors first, so a press is placed with the latest ones.
        while let Some(anchor) = output.next_anchor() {
            st.faults.no_host_time += u64::from(anchor.fallback);
            if next_sample_time.is_some_and(|t: f64| (anchor.sample_time - t).abs() > 0.5) {
                st.faults.skips += 1;
            }
            next_sample_time = Some(anchor.sample_time + f64::from(anchor.frames));
            let before = st.clock.discontinuities;
            st.clock.push(anchor);
            st.faults.jumps += st.clock.discontinuities - before;
        }
        st.faults.anchors_lost += output.anchors_lost() - lost;
        lost = output.anchors_lost();
        match event {
            Some(Event::Report(r)) => {
                if let Some(at) = st.song_ms(r.at)
                    && let Some(play) = &mut st.play
                {
                    play.pad(&r.serial, r.mask, at, r.at);
                }
                if let Some((was, seq)) = pads.insert(Arc::clone(&r.serial), (r.mask, r.seq)) {
                    let step = r.seq.wrapping_sub(seq);
                    st.faults.missed_reports += u64::from(step.saturating_sub(1));
                    if r.mask & !was != 0
                        && let Some(frame) = st.clock.frame_at(r.at)
                        // A step before the music started is nothing to time.
                        && st.grid.beat_at(frame) > -0.5
                    {
                        let (beat, off_ms) = st.grid.nearest(frame);
                        if st.taps.len() == TAPS_KEPT {
                            st.taps.remove(0);
                        }
                        st.taps.push(Tap {
                            serial: r.serial,
                            beat,
                            off_ms,
                        });
                        repaint.request_repaint();
                    }
                }
            }
            Some(Event::Disconnected(serial)) => {
                // Its panels are no longer held.
                if let Some(at) = st.song_ms(clock::now())
                    && let Some(play) = &mut st.play
                {
                    play.pad(&serial, 0, at, clock::now());
                }
                pads.remove(&serial);
            }
            Some(Event::Connected(_)) | None => {}
        }
        // The pads' own stamps, if asked for. Each is placed by the clock at
        // its time, not now.
        let stamped: Vec<DeviceEdge> = st
            .play
            .as_ref()
            .and_then(|p| p.setup.device.as_ref())
            .map(|w| w.edges.try_iter().collect())
            .unwrap_or_default();
        for e in stamped {
            if let Some(at) = st.song_ms(e.at)
                && let Some(play) = &mut st.play
            {
                play.stamped_step(e, at);
            }
        }
        if let Some(now) = st.song_ms(clock::now())
            && let Some(play) = &mut st.play
        {
            play.tick(now);
        }
        if check.elapsed() < Duration::from_secs(1) {
            continue;
        }
        check = Instant::now();
        if !output.changed() {
            continue;
        }
        if st.play.is_some() {
            // A chart can't carry on across a change of output.
            st.error = Some("The audio output changed, so the run stopped.".into());
            drop(st);
            repaint.request_repaint();
            break;
        }
        // A different output, rate or latency: every time so far is of the old
        // one, so start over.
        let bpm = st.grid.bpm;
        drop(st);
        let opened = open(bpm, mix, None);
        let mut st = state.lock().unwrap();
        match opened {
            Ok((new, fresh)) => {
                output = new;
                let reopened = st.reopened + 1;
                *st = State { reopened, ..fresh };
                (next_sample_time, lost) = (None, 0);
            }
            Err(e) => st.error = Some(e),
        }
        repaint.request_repaint();
    }
}

/// Now on the host clock, for drawing.
pub fn now() -> u64 {
    clock::now()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tester::autoplay;
    use crate::tester::chart::Lanes;
    use crate::tester::patterns::{Pattern, Spec, generate};
    use crate::tester::synth::Sound;

    /// Opens the real default output, silently.
    #[test]
    #[ignore = "needs an audio device"]
    fn a_silent_run_keeps_time() {
        let mix = Mix::new(Sound::Both, 0.0);
        let engine = Engine::start(120.0, mix, None, egui::Context::default());
        let engine = engine.unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let st = engine.state();
        let beat = st.beat_at(now()).unwrap();
        println!("{:?} {:?} beat {beat}", st.device, st.faults);
        // 3 s less the lead-in and the output's latency, at 2 beats a second.
        assert!((4.0..5.5).contains(&beat), "{beat}");
        assert_eq!(st.faults.jumps + st.faults.skips, 0);
    }

    /// The autoplayer through a short chart, silently, on the real output.
    #[test]
    #[ignore = "needs an audio device"]
    fn the_autoplayer_plays_a_chart() {
        let notes: Arc<[Note]> = generate(&Spec {
            pattern: Pattern::Stream,
            lanes: Lanes::Four,
            per_beat: 4,
            measures: 2,
            run: 2,
            gallop_every: 48,
            gallop_gap: 12,
            gallop_side: Default::default(),
            gallop_shift: 0,
            holds: false,
            mines: false,
            seed: 1,
        })
        .into();
        let setup = PlaySetup {
            autoplay: Some(autoplay::play(&notes, 180.0, 10.0, 5.0, 2)),
            notes,
            windows: Windows::default(),
            offset_ms: 25.0,
            pad: None,
            assist_tick: true,
            sensors: Vec::new(),
            switches: Vec::new(),
            switch: None,
            device: None,
            by_device: false,
        };
        let mix = Mix::new(Sound::Both, 0.0);
        let engine = Engine::start(180.0, mix, Some(setup), egui::Context::default()).unwrap();
        std::thread::sleep(Duration::from_secs(6));
        let st = engine.state();
        let judge = &st.play.as_ref().unwrap().judge;
        println!("{:?} {:?}", judge.counts, st.faults);
        assert!(judge.finished());
        assert_eq!(judge.max_combo, 32);
    }
}
