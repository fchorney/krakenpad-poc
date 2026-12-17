# Tester: a minimal dance game in the config app

**Status: planned 2026-12-16; phase 1 (timing core) built, run on a pad with
presses 2026-12-16. Phases 2 (free loop, calibration) and 3 (play) built
2026-12-16, and phase 4 (runs) the same day. Tried on a pad by the user the
same day: "seems to work well".** A "Tester" page in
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
| `page.rs` | The page: setup, play, report; full-window play |
| `engine.rs` | A run, on its own thread: owns the stream and the pad reader, turns presses into taps |
| `beats.rs` | The beat grid, taps, statistics, calibration |
| `play.rs` | Play mode: chart settings, the run on screen, its counts |
| `autoplay.rs` | The autoplayer |
| `audio/` | Backends, song clock |
| `synth.rs` | Groove, metronome, optional assist tick |
| `input/` | Timestamped joystick events |
| `chart.rs`, `patterns.rs` | Notes, seeded generators that assign the expected foot |
| `judge.rs` | Windows and matching, from `deadsync-rules` (`timing.rs`, `judgment.rs`) |
| `notefield.rs`, `padview.rs` | Drawing |
| `session.rs` | A run's folder: `session.yaml`, `pad-P*.yaml`, `presses.csv`, `judgements.csv`, `telemetry.csv` |
| `report.rs` | Counts, offset histograms per arrow, quick re-presses, merged or late footswitches, ghost presses, dropped holds |
| `suggest.rs` | Rules with their evidence and a config diff |
| `ab.rs` | Same seeded chart in alternating blocks, config switched in a gap with no notes, original restored |

Suggestions and A/B use `apply_config`, which never stalls the master. Saving
happens only after a run.

## The page as built (phase 2, 2026-12-16)

- **Free loop:** BPM 30–300 (a change starts the loop again), drums and bass,
  metronome or both, volume, and which pad's steps count. A step is a panel
  going down, timed against the nearest beat: the last one large, then count,
  mean, spread and the last 32 on a ±100 ms strip. Four lamps show the beat.
- **Offsets:** global per output device (by its UID), visual (positive draws
  later; only the lamps so far). Both are kept on this computer.
- **Calibration:** metronome only, 4 beats of count-in, then the first step on
  each beat until there are 32. The mean is offered as the global offset,
  unless the sd is 30 ms or more (DeadSync's `AUTOSYNC_STDDEV_MAX_SECONDS`;
  its own sample count is 24, ours 32).
- **Faults** shown while running: no hardware time, audio skips, clock jumps,
  audio times lost, pad changes missed. A changed output reopens the stream and
  starts the loop again.
- With `--sim` the music plays but there are no steps until the autoplayer
  (phase 3).
- The SDK gained `Pad::usb_serial()`, which pairs a joystick's reports with P1
  or P2.
- **Checked 2026-12-16** on the MacBook speakers: a silent 3 s run had no
  faults and was on the expected beat (ignored test `a_silent_run_keeps_time`),
  and the page's layout from a screenshot. **Not checked:** the sound by ear,
  steps on a pad, calibration end to end.

## Play as built (phase 3, 2026-12-16)

- **Charts:** nine patterns (stream, jacks, footswitches, jumps, brackets,
  gallops, crossovers, candles, trills; no separate "drills"), on four arrows,
  arrows and centre, or all nine; 4th to 24th, 2–128 measures, optional holds
  and mines, seeded. Four beats of count-in. No rolls.
- **Changed 2026-12-16** (the user, after looking at the charts): in a
  crossover the other foot stays on its arrow until the crossed foot is back
  (moving it made spins); jacks, footswitches and trills take "arrows in a row"
  (4, 2, 8); gallops take a spacing (1–4 beats); with a centre, brackets use it
  with any arrow. Brackets are mixed with a few single steps, because a foot
  never takes a panel the other is on. **No pattern may force a double step or a
  spin** outside jacks (tested).
- **Gallops** (the user, 2026-12-16): as well as the spacing, the gap between
  the two steps is chosen (12th, 16th, 24th, 32nd, 48th, 64th), and whether the
  extra step comes after the beat, leads into it, or alternates. **Swing**
  (16th gaps only): the extra step can also be moved a 64th early or late
  (3/64 or 5/64 in place of 4/64). Spacing goes down to half a beat.
- **Judging** runs on the engine's thread, 100 ms behind the present, so a late
  report never finds its note given up on. After DeadSync: the nearest note on
  the panel, its windows, hold life (321.5 ms), mines (71.5 ms, or a foot left
  on one), a row judged by its worst arrow, combo kept on Great or better and a
  jump adding two.
- **On screen:** the whole window (Esc stops): the xmod notefield, the last
  judgement and offset, combo, and the pad with live sensor bars. Afterwards,
  counts by grade, holds, mines, presses that hit nothing, mean and sd. Nothing
  is saved yet (phase 4).
- **Global offset** moves the judgements and the notefield, as in DeadSync; the
  visual offset only the notefield.
- A changed audio output stops a run.
- **Autoplayer** (`--sim` only): chosen lateness and spread; it shows on the pad
  view but not on the sensor bars.
- **Checked 2026-12-16:** unit tests (generators, judging, the autoplayer's
  10 ± 5 ms coming back from the judge on every pattern), a silent autoplayer
  run on the real output (32 notes, 31 Fantastic+, no faults), and screenshots.
  **Not checked:** a run by ear and eye, or with real steps.

## Runs as built (phase 4, 2026-12-16)

- **Every chart run is saved,** stopped ones too (`complete: false`), in a
  folder of its own named by UTC time under the app's storage (on macOS
  `~/Library/Application Support/KrakenPad-Config/sessions/`). Nothing is
  deleted. The free loop isn't logged.
  - `session.yaml`: chart settings and seed, windows, offsets, output device,
    autoplay, and the timing faults.
  - `pad-P1.yaml`: the pad's config and groups, in a file the app can load.
  - `presses.csv`, `judgements.csv`: on the judge's clock, ms.
  - `telemetry.csv`: each panel's raw values, tares and pressed bits, about
    every 9 ms. **No dip floor:** the USB stream doesn't carry it
    (`RS485_PROTOCOL.md`); it needs a master firmware and protocol change.
- **Report:** counts, then each arrow's mean, sd, misses and histogram, and:
  footswitches **merged** (second foot missed with the panel held all the way)
  or **late** (more than 20 ms behind the run's mean, a first guess), presses
  **within 30 ms of a release**, presses nothing asked for, dropped holds.
  **Changed 2026-12-16:** with re-press on, a gap no longer than the pulse plus
  0.5 ms is the pad's own re-press, listed apart (and again where no note asked
  for it), not as a bounce or a stray press.
- **Checked 2026-12-16:** unit tests (a clean run flags nothing; a merged
  footswitch and a bounce are flagged) and an autoplayer run in the app, its
  folder and screen looked over.

## Suggester and A/B as built (phase 5, 2026-12-16)

Unit tests, and **tried on the pad by the user 2026-12-16** (the suggestion
buttons and an A/B run; no change kept, and the settings were correct
afterwards).

- **Suggestions** show under a finished run when one pad's steps counted.
  Rules (agreed by the user as a start; numbers are first guesses, in
  `suggest.rs`):
  1. **Merged footswitches:** re-press off → turn it on. On → raise the rest
     level by 150 (up to 700), or lower the re-press level by 10 on the panels
     that merged (never under press).
  2. **Chatter:** twice or more on a panel, it let go and pressed again, unasked,
     with the strongest sensor staying over 85% of the release level → lower
     release by 20.
  3. **An average of 10 ms or more over 20 steps** is said to be for the global
     offset. No config change.
- **DECIDED 2026-12-16 (the user): extra steps are not punished or flagged.**
  Stepping to hold the beat ("ghost stepping") is normal, as in most dance
  games. The report gives only their count.
- **Try it (A/B):** the run's chart four times, A B A B, at least 8 beats apart,
  B with the change. Applied in the gaps, never saved; afterwards the original
  is applied again (and saved if nothing was unsaved before, which only clears
  the master's flag). A and B are shown side by side and the session log notes
  the trial. A crash or Ctrl-C mid-trial leaves B applied, unsaved, until the
  pad is power-cycled.
- **Keep it** applies that one change to the pad's current config and saves.
- **Later rules (ideas, 2026-12-16):** an arrow often missed or late → make it
  more sensitive (the user's example); debounce changes.

## Pad clock (built 2026-12-17, to test `TIMESTAMPED_INPUT.md`)

Built and unit-tested; **flashed to master #2 and tried 2026-12-17** (dancebox,
five runs of about 170 steps, 2 judged by the reports, 3 by the pad; results
below). Needs master
firmware with USB protocol 6 (the SDK refuses older masters).

- **Settings** (Play, "Step times"): *Compare with the pad's clock* (on by
  default) and *Judge by it* (off). Not used for A/B trials or the autoplayer.
- **How:** the master stamps each press and release in its INT ISR. A watcher
  thread per pad sends a burst of 4 clock probes every 2 s, keeps the one with
  the shortest round trip, and fits a line through the last 60 (master µs →
  host ns; a slope further than 500 ppm from 1 is thrown out as a bad fit).
  Each edge is mapped to the host clock, then to song time like any report.
- **Results, "Pad clock":** each step is matched (same panel and direction,
  within 100 ms) to the report change for it; shows how long after the step the
  joystick report reached the kernel, and how long after it the program read
  the vendor packet (median, p95, max, sd), the clock match (probes, best round
  trip, scatter around the line, drift in ppm), steps seen only one way, edges
  the master dropped and edges it noticed late.
- **What to read from it:** the sd of "report after the step" is the transport
  jitter that device stamps remove; the clock match's scatter is the error that
  they add. Stamps are better only if the second is well under the first.
- **Files:** `pad-times.csv` per run (the pad's time on the song's clock, panel,
  event, report and packet delay), `step_clock` in `session.yaml`, and a
  `pad_clock` block with the figures.
- **Measured 2026-12-17 (dancebox, Linux evdev, master #2 at High Speed, 8 kHz
  joystick):** report after the step: median 0.10–0.14 ms, p95 0.17–0.21,
  max 0.21–0.24, **sd 41–45 µs**. Vendor packet after the step: median
  0.24–0.31 ms, p95 0.87–1.0, max 1.05–1.17, sd 0.24–0.29 ms. Clock match:
  best round trip 0.31–0.40 ms, **scatter 17–26 µs**, drift +2 to +8 ppm.
  No edges lost or noticed late. 1–5 report changes per run had no pad edge
  (cause not yet looked at). **Reading:** the report's own jitter here is
  already about one 125 µs microframe of polling phase (sd of a uniform 125 µs
  is 36 µs), so pad stamps can remove at most that, and add ~20 µs of
  clock-match scatter: little or no gain on Linux at 8 kHz. The medians are
  not absolute delays: a clock-match offset error of up to half the probe
  round trip is in them. Not yet measured: the Mac (IOKit reports, which
  showed up to 11 ms delivery delay and ±1.1 ms outliers), two feet landing
  together, a game's real load.
- **Measured 2026-12-17 at 1 kHz** (`JOY_1KHZ=1` bench build, protocol 7, same
  dancebox; five runs of 165–185 steps, 2 judged by the reports and 3 by the
  pad): report after the step median 0.55–0.64 ms, p95 1.0–1.5, max 1.65–2.18,
  **sd 0.31–0.38 ms** (a uniform 1 ms of polling phase has an sd of 0.29 ms).
  Clock match: scatter 19–39 µs, drift +5 to +6.6 ppm, best round trip
  0.35–0.38 ms, none lost. Vendor packet delay unchanged (sd 0.26–0.29 ms).
  **So at 1 kHz the pad's stamps remove about 0.3 ms of jitter at a cost of
  about 0.03 ms**, roughly ten to one, where at 8 kHz it was a wash. The
  player's own spread (about 12 ms) still dominates a run's timing; what the
  stamps change is the measurement and the order of near-simultaneous steps.
  Still untested: the Mac, and a game's real load.
- **Bench check:** `tools/pad_cmd.py edges` prints the raw edges with the gap
  to the one before, for the spacing of two feet.

## Linux (built 2026-12-16, for the dancebox)

- **Audio** (`audio/alsa.rs`): the default card's hardware device (`plughw`,
  falling back to `default` if it is held), 48 kHz, 240-frame period, two
  buffered. No sound server: the dancebox has none. Latency is reported as the
  10 ms buffer; what the codec adds isn't known, so **calibrate on each
  computer**.
- **Input** (`input/evdev.rs`): joystick buttons with the kernel's
  `CLOCK_MONOTONIC` times. evdev passes changes only, so the timing test has no
  10 ms repeat figures there, and "pad changes missed" counts the kernel's
  `SYN_DROPPED`, not the pad's sequence numbers.
- The user needs the `pads` group's udev rules (the dancebox has them).
- **Measured on the dancebox 2026-12-16** (HDA Intel PCH analog, 20 s): buffer
  time error sd 10.6 µs, p99 20.4 µs; rate +11.3 ppm; no skips, jumps or lost
  times. **Tried by the user the same day:** what they tried seemed to work
  (which parts, and any calibration figures, aren't recorded).
- **On the dancebox, at its console: `kp-config`** (pulls, builds, runs under
  `cage`; `--no-pull`, `--no-build`, `--build-only` for SSH, `-- --sim` for
  simulated pads). It is `bin/kp-config` in the `dancegame-computer` repo, next
  to `ds` and `ds-dev`, linked into `~/.local/bin`.

## What the first real runs show (measured 2026-12-16)

The user's runs on P2, MacBook speakers, 141–165 BPM; the complete ones with
steps. For tuning the suggester's rules.

- **Re-press gaps are 0.9–1.0 ms** with the pulse at 1 ms. A few gaps of 2–4 ms
  also occur; cause not known.
- **Presses nothing asked for are mostly real lifts:** between the release and
  the next press the panel's strongest sensor fell under 100 (calibrated) in
  most of them, mainly on Left and Right. So a suggestion must not treat one as
  a pad fault unless the sensors stayed high.
- **11 footswitches merged,** mostly on Up and Down. In most the panel's
  strongest sensor stayed at 830 or more from one step to the next.

## Phases, one session each

1. **Timing core:** the GPL licence file, the CoreAudio backend and song clock,
   the IOHID reader, and a test tool that prints clock and input jitter.
2. **Page:** synth, BPM, calibration, offsets, free loop with a metronome.
3. **Play:** generators, notefield, judging, lane layouts, pad view, autoplayer.
4. **Runs:** session log, report, footswitch diagnosis.
5. **Suggester and A/B.**

Later: the dancebox, doubles, device timestamps.

**To revisit: the patterns and "bad" movements** (the user, 2026-12-16; not
now). Go through each pattern and how it is generally applied so it avoids
unwanted movements, and consider breaking up the pattern being practised with
other steps. Brackets are the clear case: on four panels, never taking a panel
the other foot is on leaves only alternating between two opposite pairs (Up+Left
with Down+Right, or Down+Left with Up+Right), and sharing one, such as left
Down+Left then right Down+Right, is a bracket footswitch. An idea: a bracket, a
few single steps, then the next bracket (today about a quarter of the steps are
single, by chance, not as a designed phrase).

**Pattern ideas for later** (the user, 2026-12-16): custom patterns; scoobies,
side switches, box patterns, staircases, and more from a published list of
common patterns (not looked up yet). SMX-style lifts and rolls are probably not
worth it: only footswitches need special handling from the pad.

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
