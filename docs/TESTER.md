# Tester: a minimal dance game in the config app

**Status: planned 2026-12-16; phase 1 (timing core) built, run on a pad with
presses 2026-12-16.** A "Tester" page in
`software/apps/config` for dialling a pad in: generated music at any BPM,
generated patterns, judgements, timing statistics, footswitch and re-press
diagnosis, suggested config values and A/B comparisons.

## Requirement

**DECIDED 2026-12-16: the audio and timing path must be as clean and accurate as
possible, as good as DeadSync or better,** because users set their pads from what
it reports. Anything on the timing path that falls short of DeadSync is a bug.

## Decisions (2026-12-16)

| Topic | DECIDED |
|---|---|
| Outputs | Judgements and combo, per-step timing stats, footswitch and re-press diagnosis, automatic suggestions (rules tuned as data comes in), A/B testing |
| Input | The joystick report now (what a game sees); device timestamps (`TIMESTAMPED_INPUT.md`) can replace it later |
| Audio | A synthesised drum groove and bass, sample-exact at any BPM. No audio files, no resampling |
| Visuals | Scrolling notefield (xmod only) and a 3×3 pad view with live FSR bars; vector arrows coloured by quantization |
| Offsets | Tap-along calibration with a manual value, and a separate visual offset |
| Windows | Configurable: ITG, FA+ 15 ms, FA+ 10 ms, custom |
| Patterns | Streams, jacks, footswitch drills, jumps, brackets, gallops, crossovers, candles, trills and drills |
| Notes | Taps, holds, mines |
| Lanes | L D U R by default; options for +C and all nine |
| Pads | One chosen pad now; doubles on two pads later (not versus) |
| Runs | Fixed length with a full session log, and a free loop |
| Platform | Mac first, kept portable for the dancebox |
| Code and licence | DeadSync code may be copied as needed; the config app becomes GPL-3.0 |

The SDK (`software/sdk`) takes no DeadSync code, so it can still get a
permissive licence.

## Timing path

Song time comes from the audio device alone. A press is judged from two
hardware-side timestamps on the same host clock; neither the window nor its
redraw rate is involved.

`judged = song_time_heard_at(press) − note_time − global_offset`

- **Audio:** DeadSync's own output backends, adapted
  (`deadsync/crates/deadlib-audio-backend-coreaudio`, later the PipeWire or ALSA
  one), with our synth as the renderer. ~~`cpal`~~. The CoreAudio backend takes
  each callback's hardware host time and adds the device latency, safety offset
  and stream latency. A change of default output, rate or latency is noticed and
  the stream reopened, rather than followed while running.
- **Song clock:** frame count against those anchors, as in
  `deadlib-audio-core/src/position.rs`.
- **The render callback** allocates nothing, takes no lock and does no I/O.
- **Input:** an input reader of the app's own, adapted from
  `deadlib-input-native`. On macOS it takes whole input reports, each with the
  kernel's time for it (`IOHIDManagerRegisterInputReportWithTimeStampCallback`),
  ~~`IOHIDValueGetTimeStamp` on changed values~~ (which hides the sequence number
  and the pad's 10 ms repeats), ~~`Instant::now()` after an SDK `hidapi` read~~;
  on Linux, evdev event times. It matches only the pad's joystick interface and
  tells pads apart by USB serial.
- **One host clock** for both, `mach_absolute_time` in ns (`tester/clock.rs`):
  nothing is converted or calibrated between clocks.
- **Global offset:** stored per output device. Calibration is 32 stomped quarter
  notes, mean and standard deviation (`deadsync-gameplay/src/autosync.rs`).
- **Visual offset:** moves the notefield only, never a judgement.
- **Diagnostics, always recorded:** the output device and its reported latency,
  timing quality (any fallback from hardware time), callback gaps and underruns,
  and input sequence gaps. A run with any of these faults says so in its report.
  Wireless output gets a warning.

Where we can later do better than DeadSync: timestamps taken by the master on
the INT edge.

## Parts

In `software/apps/config/src/tester/`:

| File | Job |
|---|---|
| `mod.rs` | The page: setup, play, report; full-window play |
| `audio/` | Backends, song clock |
| `synth.rs` | Groove, metronome, optional assist tick |
| `input/` | Timestamped joystick events; the autoplayer for simulated pads |
| `chart.rs`, `patterns.rs` | Notes, seeded generators that assign the expected foot |
| `judge.rs` | Windows and matching, from `deadsync-rules` (`timing.rs`, `judgment.rs`) |
| `notefield.rs`, `padview.rs` | Drawing |
| `session.rs` | `session.yaml` (settings, seed, config, offsets, device), `presses.csv`, `judgements.csv`, `telemetry.csv` (dip floor on) |
| `report.rs` | Counts, offset histograms per arrow, quick re-presses, merged or late footswitches, ghost presses, dropped holds |
| `suggest.rs` | Rules with their evidence and a config diff |
| `ab.rs` | Same seeded chart in alternating blocks, config switched in a gap with no notes, original restored |

Suggestions and A/B use `apply_config`, which never stalls the master. Saving
happens only after a run.

## Phases, one session each

1. **Timing core:** the GPL licence file, the CoreAudio backend and song clock,
   the IOHID reader, and a test tool that prints clock and input jitter.
2. **Page:** synth, BPM, calibration, offsets, free loop with a metronome.
3. **Play:** generators, notefield, judging, lane layouts, pad view, autoplayer.
4. **Runs:** session log, report, footswitch diagnosis.
5. **Suggester and A/B.**

Later: the dancebox, doubles, device timestamps.

## Timing test

`cargo run --release -p krakenpad-config -- --timing-test [seconds]` (from
`software/`). Clicks twice a second and prints the audio clock's error and, with
a pad plugged in, the error of its 10 ms repeats, the delivery delay, sequence
gaps and each step's offset from the nearest click.

**Measured 2026-12-16** (MacBook Pro speakers, 48 kHz, 512-frame buffer, 17.4 ms
reported latency, 20 s): buffer time error sd 3.1 µs, p99 4.3 µs, worst 46 µs;
callback 12.0–12.2 ms ahead of the hardware; rate +0.3 ppm; no skips or jumps.
**Pad input, measured 2026-12-16** (pad `19755070` on the same Mac, 30 s,
nobody's steps registered: 0 panel changes):

| us | sd | median | p99 | min / max |
|---|---|---|---|---|
| 10 ms repeat error | 60 | -0.3 | 124 | -1142 / +1100 |
| Delivery delay (kernel to app) | 569 | 289 | 3160 | 71 / 11156 |

3012 reports, none missed. Delivery delay doesn't affect a judged time, which is
the kernel's. The p99 repeat error is about one 125 us microframe (inferred:
the host's polling). The rare ±1.1 ms repeats are unexplained; they bound how
late one press's timestamp might be.

**Steps, measured 2026-12-16** (same setup, stomping L and R alternately to the
click by ear, no visual): 56 presses, all reported, 0 changes missed. Offset
from the click: mean +6.3 ms, median +6.6, sd 11.9 (−16 to +38), including a
slow drift in the player's timing; step to step it is about 6 ms sd. The offset
is uncalibrated, and this measures the player far more than the chain.

That run's repeat error (mean −17 us, sd 112) counted the repeat after each
press or release, which the pad sends 9 to 10 ms later because it counts 1 ms
ticks (`hidTick` in `master.ino`). The test now leaves those out.

## Verification

- Unit tests: song clock on synthetic callback timelines with jitter; the synth
  is deterministic; generator rules (feet alternate, streams don't cross over,
  a seed reproduces its chart); judging cases from DeadSync's tests.
- Simulator: an autoplayer at +10 ms ± 5 ms must give that mean and spread in the
  report; merged footswitches must be flagged and re-press suggested; A/B must
  restore the config.
- **Against DeadSync,** same Mac and output device: calibrate both; repeated
  calibrations agree within a few ms and our standard deviation is no larger.
- **Against the scope:** audio output on one channel, a panel's INT line on the
  other. The spread of (app's offset − scope's offset) is the jitter of the whole
  chain; the mean is what calibration removes.
