# Project status

**Last updated 2026-12-17.** This is the one page for "where is the project right
now". Update it alongside any change that moves it (rules in `CLAUDE.md`).
Detail lives in the docs it links.

## The hardware in use is rev 1

Both boards were ordered from JLCPCB on 2026-08-18 (tag `rev1-fab`) and are
frozen. **Rev 1 is the current, working hardware.** Every board change is a rev-2
candidate (`docs/REV2_CANDIDATES.md`). Firmware, docs, harness and tooling are not
frozen.

**Build scope: two pads** = 2 masters + 20 panel assemblies (2 × 9 + 2 spares).
Settled; every quantity in the project is sized to it.

| | fabbed | assembled | brought up |
|---|---|---|---|
| Panel (carrier + brain) | 20 | **9**, plus 11 more soldered (2026-11-13) | 9 through every stage plus SWD; **the all 11 new boards (`092F`, `2D2D`, `5F2D`, `6F2D`, `442D`, `822F`, `192F`, `712D`, `1B2D`, `352D`, `132F`) through stages 0–2 and SWD, 2026-11-14**; stage 3 (bus) and the gameplay firmware **done for all 11 on master #3, 2026-11-14 evening** (nine, then the two spares swapped in for D and DR; `docs/BRINGUP_LOG.md` → "Pad 2 on master #3") |
| Master | 5 | **3** (master #1, #2, #3) | #1 and #2 on the bus. Master #2 runs the pad upstairs. **#3 (2026-11-14): board-local checks pass; then on a bus with nine panels, selftest 9/9, 0 CRC errors** (`docs/BRINGUP_LOG.md`) |
| Harness | — | **both pads** (2026-10-12) | **installed in the bench pad, 2026-10-22**: the stock electronics are out and ours are in |

Also in progress: the master enclosure (`hardware/Master-Case/`, 3D-print
models: `MCU-Top.3mf` and `MCU-Bottom.3mf`, and `MCU-Plates.3mf`, the print
plates with the print tunings, added 2026-10-27).

## What works on the bench (master #2 + nine panels, 2026-10-20)

- **Press path:** FSR → panel threshold → INT wire → master ISR → **USB joystick**
  (9 buttons, 8 kHz offered at High Speed). Checked on a Mac with
  `tools/hid_monitor.py`.
- **RS-485 bus, nine panels:** 0 errors in steady state; `I` slot ↔ ID self-test
  9/9; parser recovers from a broken packet (`b` test, 2026-10-20); `H` status from every panel; termination placement check after each `H`.
- **Bus firmware update** to all nine at once (`tools/panel_update.py`),
  including recovery from a 12 V cut mid-update. **The bootloader updates over
  the bus too** (`tools/panel_boot_update.py`, 2026-10-20): all nine migrated to
  stage 0 + A/B slots, bootloader tag `C5234B1B`.
- **Panel LED modes:** master `'L'` frames, the ID image, and the on-panel sensor
  test, switchable from the master with `m`. LED stutter fixed 2026-10-19.
  Sensor-test colours now match the stock pad's and its dark floor is 200
  (flashed to all nine with master build `D52740E2`, 2026-10-22). The stock
  sensor test *feels* more responsive (the user); ~~not chasing it now, revisit
  with tare as "tare + a small margin"~~ built 2026-10-22 as tare + 20: "looks
  closer", good enough for now (the user). Press feel at the new 930/905
  default: "seems pretty good" (`docs/BRINGUP_LOG.md`).
- **Underglow:** all 44 groups addressable from bench commands (byte order BRG).
  Installed in the pad 2026-10-22; the `g` chase looked right there.
- **Config on the bus, the USB vendor interface and the Rust SDK's `monitor`**
  (first run 2026-10-20, evening, nobody at the bench): every panel matches the
  master's copy, edits/save/reload/reset work, every `pad_cmd.py` command
  answers, telemetry **12.6 Hz per panel**, a save stalls up to **~35 ms**
  (sector compaction). Steps needing a hand or an eye still to do (below).

## Firmware: built vs not built

| | Built | Not built |
|---|---|---|
| **Panel** (`firmware/panel/c/main.c`) | Core 0 FSR loop with hysteresis + persistence driving INT; core 1 bus responder (`F I W H Z M L B`) and LED rendering; LED modes 0/1/2; DIP 10 standalone sensor test; runs behind the bus-update bootloader. **Built 2026-10-20, runs on all nine (2026-10-20):** config from the master's `'W'` (thresholds and `populated`/`enabled` per channel, RAM only by design), the "not configured" bit in `'f'`; `'C'` removed. **Built and flashed to all nine 2026-10-22: tare tracking and calibrated thresholds** (config version 2, 0–1000, default 930/905; tares in `'f'`; test mode from tare + 20; 2026-10-23: an empty socket's tare re-seeds, `A0D39608`; the same night, WS2815 bit timing inside its datasheet after scoping, `B3B9E68B`). **Built 2026-10-22, flashed to all nine 2026-10-23, checked the same day (breath, press white, replug); its breath dithered across the 25 LEDs (`C9EB5F2E`, "looks great"): no-master standby** (no valid bus frame for 1 s: dim white breath, all white on press) | Local animations (normal mode goes **dark** when `'L'` stops, and breathes with no master); ~~calibration / drift tracking~~ (built 2026-10-22; the tracking constants are first guesses to tune from logged play); a noise statistic and bad-sensor flag; DIP diagnostic codes 9, 11, 12 (13 dropped 2026-10-20) |
| **Master** (`firmware/master/master.ino`, build with `build.sh`) | Bus master (LED frames + paced polling), INT capture, USB joystick report, bench console, update passthrough `P`, self-test, status sweep, termination check (the meter-only underglow test `U` removed 2026-10-22). **2026-10-22: config version 2 (calibrated thresholds; a saved version 1 falls back to defaults), the 17-byte `'f'` with tares, USB protocol 3** (FSR stream `0xC2` with tares); flashed to master #2. **Built 2026-10-20, run on master #2 the same evening (hands-on steps still to do):** the panels' config (the only saved copy, two-slot EEPROM record, pushes + ~1 Hz re-push, per-panel state; console `c` `S` `F` `save` `reset config`), and the **USB vendor interface**: the whole command table except underglow and reset animations, telemetry stream, host LED frames, USB bus passthrough | ~~Underglow periodic re-send and host strip command~~ (below); reset animations; poll interleaving (telemetry 12.6 Hz/panel measured with the re-push, 2026-10-20); ~~light settings and underglow~~ (built 2026-12-16, USB protocol 5, on master #2); ~~USB apply config and save config~~ (built 2026-12-16, USB protocol 4, on master #2) |
| **Host tools** (`tools/`) | `panel_update.py`, `panel_boot_update.py`, `fsr_monitor.py`, `hid_monitor.py`, `swd_check.py`, `usb_speed_test.py`, `bom_census.py`, `gen_bom.py`, `gen_review_images.py`, `gen_stencil.py`; **`pad_cmd.py`** (every USB vendor command, 2026-10-20, run against master #2; protocol 3, calibrated values and `stream --csv` logging, 2026-10-22). **Rust SDK skeleton** (`software/sdk`, crate `krakenpad`, 2026-10-20): framing, pad discovery, commands, events, telemetry snapshot; the `monitor` example runs against master #2 (2026-10-20); protocol 3 with tares and calibrated values, `monitor` shows them (2026-10-22) | The SDK's C interface (`krakenpad-c`), (panel and master updates built 2026-12-16), and the apps (**Rust + egui**, decided 2026-10-20, `docs/HOST_SOFTWARE.md`). **The config app was started 2026-10-27** (`software/apps/config`, eframe 0.37.0): sidebar, Overview (every pad side by side) and **Sensors** (live bars with each sensor's thresholds, group sliders, selections saved as named groups, edits written ~1 s after the last through the SDK's new `queue_config`), and **simulated pads** (`-- --sim`, the SDK's new `sim` feature) to build the UI without hardware; not run against the real pad since the first window. Decided 2026-10-27: a sidebar, every pad shown at once, sensor groups as saved selections kept on the PC, config files, edits per pad, no save button: a change applies at once and saves ~1 s after the last one (the master's apply and save commands: built 2026-12-16, `docs/HOST_SOFTWARE.md` → "Config app") |

Specs for the unbuilt parts: `docs/PANEL_CONFIG.md`, `docs/USB_PROTOCOL.md`,
`docs/ANIMATIONS.md`, `docs/UNDERGLOW.md`. Input timestamps with game/pad clock sync, planned with the direct
DeadSync integration (the user, 2026-10-23): `docs/TIMESTAMPED_INPUT.md`.

## Known open items

- **Config and the USB vendor interface: all passed, presses on all nine
  panels included** (2026-10-22). In the pad, presses passed on the five with
  a sensor (U, L, C, R, D), then on UL, UR, DL and DR with a borrowed sensor
  moved through all 16 corner sockets: each lit its own channel and pressed
  the right joystick button, no sequence gaps. The `F` press test, a panel 12 V cut, a bus cable pull
  (USB events and the SDK), the LED commands and `w` passed at the bench on
  2026-10-21 (`docs/BRINGUP_LOG.md`).
- **Small nits found 2026-10-21, fixed the same evening:** the duplicate-ID
  warning no longer fires when a panel drops out (rates capped at 100%); the
  SDK `monitor` shows a missing panel as `gone`; the Python tools open the pad
  shared on macOS. ~~**Still to test: that a real duplicate ID still warns.**~~
  Two programs *driving* the pad at once can mix up responses (one command at
  a time, matched by transaction ID); watching alongside a game is fine.
- **Cabinet play 2026-12-17** (~2 h, mostly the stock pad; on this pad some
  footswitch-heavy songs and a little five-arrow play, with the saved config,
  re-press on, 4 ms pulse): 2,531 presses, 1 of 7.56 M polls unanswered,
  0 CRC, every config still matching. 17 re-presses had a 3.5–4.5 ms gap (13 on
  C), so the re-press appears to fire. The user: it
  felt good, and some footswitches maybe better with the re-press, but hard to
  tell (tired, form off). Nothing significant drawn from this session.
- **SDK master update from Linux can leave the master in its bootloader**
  (seen once, 2026-12-17, dancebox): every block was written, the Teensy stayed
  in HalfKay and the updater reported `NotBack`. Sending the start packet
  (address `0xFFFFFF`) again by hand booted it, config and lights intact.
  Likely cause, not confirmed: `write()` in `software/sdk/src/master_update.rs`
  sends that packet once and ignores the error, so a busy bootloader misses it.
  Not fixed.
- **The duplicate-ID warning cannot see a real duplicate on this bus**
  (tested 2026-10-22, UL set to ID 1). The two boards didn't collide: UL's
  replies got through intact (2 CRC errors in 2+ min) and U's vanished, so
  the duplicate looks like one panel missing, which the warning deliberately
  ignores. **The slot ↔ ID self-test catches it** (`pad_cmd.py selftest`:
  `slot UL: panel 1 <-- MISMATCH`). Until there's more: run the self-test
  after changing any DIP. **Not fixing now** (the user, 2026-10-22; look again
  if it's needed). Options: (2, preferred) a passive check that each slot's
  INT agrees with its ID's bus press mask, raised as a flag a config app
  can show; (1) run the self-test automatically, costing ~0.6 s of held
  input and no bus traffic each time. A config app would likely run the
  self-test at start-up anyway (`docs/BRINGUP_LOG.md`).
- ~~**`pad_cmd.py bus-h` missed a reply twice** in its first ~15 runs, then 0 in
  ~250 since, including 150 after random commands (2026-10-21). Cause
  unknown. The master now logs what each passthrough session heard, so a
  repeat will say which side lost the reply (`docs/BRINGUP_LOG.md`).~~ **Dropped 2026-11-15 (the user): look into it if it
  happens again.**
- **Host LED frames, fixed 2026-10-21 at High Speed:** 12 × 64-byte writes
  took ~9 ms per frame with the bus running; protocol 2's one 1,024-byte
  packet takes 0.70 ms. At Full Speed it is still 15.5 ms (no headroom at
  60 Hz). The master's loop still leaves its RawHID buffers full for ~3 ms at
  a time while the bus runs; it matters only at Full Speed now
  (`docs/BRINGUP_LOG.md`).
- **The master's two EEPROM slots share the emulation's flash sectors**, so a
  power cut during a sector compaction can lose both: the result is defaults
  plus "config was reset", never a wrong config. Found reading the core
  (`docs/PANEL_CONFIG.md` → "As built").
- **Connect USB before 12 V** on any panel. A powered brain back-drives its VBUS,
  so a host won't attach (rev-2 candidate #3).
- **Bootloader-over-bus checks** (V1–V7 in `docs/FIELD_UPDATE.md` → "Validation"):
  V1-V4 passed 2026-11-14 on `092F`, **V5 (power cut during a bootloader update)
  passed 2026-11-15** at four cut points on `1B2D`, V7 (cold 12 V boot) passed
  2026-10-20. V6 (cut during conversion from the old single-bootloader layout)
  is not run and has no use on current boards, which never had that layout. A plain bus bootloader update passed 2026-11-15 on `1B2D`
  (`D613A89E` to `48D67650`); the other ten boards are still on `C5234B1B`.
- **Master turnaround glitch:** probably absent. No stray byte reached the
  master's receive buffer after 161 of its own transmissions (2026-10-21,
  passthrough logging), and the core keeps bytes with framing errors. No
  framing-error count yet (`docs/MASTER_BRINGUP.md`).
- **Fast re-presses in real play** (first ITGmania session, 2026-10-22): ~5%
  of presses re-pressed under 30 ms after releasing, but most fit real fast
  jacks (a press-to-press cycle of 75 ms or more). **About 1.6% still look
  like artefacts** (cycles under 50 ms, or releases under 3 ms). The user
  noticed nothing odd. ~~A panel-level release debounce is the candidate fix if
  it matters; not decided~~ **Built 2026-10-22: a 2 ms panel-level debounce on
  press and release** (the user), flashed to all nine (`docs/PANEL_CONFIG.md`
  → "Press debounce"). **Second session 2026-10-23 (99 min, DeadSync): re-presses
  3.6%, artefacts ~1.1% (from ~1.6%)**; none under 1 ms now (17 before), but
  wobble just over 2 ms still gets through. Not a controlled comparison
  (another game, other songs). ~~Whether to lengthen it: not decided.~~
  **Release raised to 6 ms 2026-11-26** (the user; press stays 2 ms,
  `docs/PANEL_CONFIG.md` → "Press debounce"). **Flashed to the first pad
  2026-11-26** (build `49F67CE5`); tap test done. ~~Now `C4A28242` (current tree, 2026-11-30).~~
  **Release raised to 10 ms 2026-11-30** (the user; the 6 ms re-presses piled
  up at dips of 6–8 ms: `docs/PANEL_CONFIG.md` → "Press debounce"); first pad
  on build `A3B0B182`. ~~First play the same day (~22 min): nothing seemed off (the user); a real session is next.~~ **First long session 2026-12-02 (~2 h): clean**, 0 CRC, every press paired, re-presses under 30 ms 0.7–0.8%; no measurable change from 6 ms in gaps under 10 ms (`docs/BRINGUP_LOG.md`). **Dip-floor telemetry built and flashed 2026-12-02** (master #2, panels `54B84ECE`; press check passed, `docs/BRINGUP_LOG.md`; next: a play session with `tr` on. **Second long session 2026-12-07** (33 min of five-arrow charts on this pad): clean, 0 CRC, every press paired, felt "pretty good"; re-presses under 10 ms 4.4 per 1000, under 30 ms 1.5%, on faster charts than 12-02; `tr` was not on, so the dip-floor session is still to do) (`'f'` 17 → 19 bytes, master `tr`, `tools/dip_report.py`; `docs/PANEL_CONFIG.md` → "Press debounce"): to size the release hysteresis. Flash the master before the panels: an older master ignores the 19-byte reply. Replies 110–111 Hz per panel (was 113.5); core 0 loop rate not instrumented. **2026-12-08:** the pad's USB is on a Linux PC for play (tools unchanged, `docs/DEV_NOTES.md`); master #2 on public `dd801aa`, which fixes the idle HID heartbeat (it came every 11 ms, now 10; `docs/BRINGUP_LOG.md`). **Dip-floor session done 2026-12-09** (DeadSync, ~2 h 20 min, `tr` on): clean (0 CRC, 0 HID gaps). 71% of re-presses within 30 ms bottomed at 850–905, so a release near 850 would hold them. **But footswitches (same arrow, alternating feet) are the open problem:** on D the 10 ms release merged a footswitch pair into one press 5 times in one song (the user felt misses), and on U about a quarter of footswitches pressed 6–17 ms late (the user got Excellents/Greats). A lower release would make the merges worse. **DECIDED 2026-12-09: lower the press threshold on U only** (value not chosen yet), because U is physically the hardest arrow to hit and a more sensitive up is common practice; not on the other arrows, because their release must stay below their press and would come later in the unload. **U press set to 890 for now** (the user, 2026-12-09; a session setting until proven). **Footswitch re-press rule built and flashed to the first pad 2026-12-09** (panels `A6BB2D3F`, 9/9 answering, configs match) (`docs/PANEL_CONFIG.md` → "Press debounce"): a fast arrival on a new channel while a carrying channel has lifted gives a 1 ms release and a new press. A **release-925 variant** (one SMX unit under 930) is to be tried as a session setting. **Footswitch session 2026-12-14 (2 h 44 min): the 1 ms re-press fires** (15 pairs on D in one stretch of the first song, the host saw both taps, the user: judgements "seemed fine"); **release 925 "felt really good" (the user)** but had more re-presses than 905 (under 10 ms 8.7 vs 5.6 per 1000, uncontrolled), **DECIDED 2026-12-14: 925 is the saved default on master #2** (the rest 930/925, **U later set to 870/865 the same day**, saved, not yet played; firmware `KP_DEFAULT` still 930/905) (`docs/BRINGUP_LOG.md`). Earlier plan: a quick footswitch check, then a session.
- **DeadSync shows the joystick report's sequence number as an axis**
  (confirmed by the user 2026-10-22, DeadSync stable on the Mac mini): every
  press and release on any panel shows `Gamepad 0: RawAxis [0xFF000001]
  (n.00) (not mapped)` in the input checker, n = the sequence. Its HID code
  makes any field that isn't a button or hat an axis when it changes; its
  keymap, mapping screen and sandbox ignore raw axes, so it's display-only
  (read from upstream source `bacdc3e37`). ~~The sequence is on vendor page
  0xFF00 so games ignore it~~ an assumption, now wrong for DeadSync.
  **DECIDED 2026-10-22 (the user): leave it.** DeadSync is to use the
  KrakenPad SDK directly later, bypassing its macOS HID input
  (`docs/USB_PROTOCOL.md` → "Input state report" has the other options).
- **Not yet measured:** ~~the joystick in a real game (ITGmania)~~ (first
  session 2026-10-22: no missed reports, 0 bus errors). ~~The host-side
  achieved poll rate~~ **measured 2026-10-23: a steady 8,000/s** on the
  MacBook and on the DeadSync Mac mini (master `usbpoll`; the Mini's gaps
  101–146 µs), and during a DeadSync song: every report taken within
  129 µs of being queued, mean 66 µs.
  ~~The report rate under many simultaneous presses~~
  **passed 2026-10-23** at `poll 0`: up to five panels down at once, 613
  presses, no lost transitions, one report per edge, joystick and telemetry
  agree. ~~The master's INT `glitches` counter read 24 (0 when idle):
  unexplained, no press lost~~ (dropped 2026-11-15, the user: look into it if it
  recurs; `docs/BRINGUP_LOG.md`).
- **Cable pulls and power cuts during play, from outside the pad: passed
  2026-10-23** (`docs/BRINGUP_LOG.md`): presses unaffected with the RS-485
  pulled, clean release/press on an INT pull, clean 12 V cuts at the rocker
  and the XT30, DeadSync back 1–2 s after a USB replug. ~~One 7 ms D press at a
  rocker cut mid-song, not reproduced in ten more cuts (six at rest, four
  standing on L and R); cause unknown.~~ (Dropped 2026-11-15, the user: look into it if it recurs.)
  **Inside the pad (panel D lifted), same day: passed**: D's 12 V (a held
  press registers at boot), D's RS-485 IN pulled mid-chain (the cut-off six
  breathe and still press; the rest 0 CRC errors unterminated), and the FSR
  replug **confirmed the stuck tare predicted below** (110 → 22, stays 22).
  **Fixed and flashed the same day** (`A0D39608`): a tare of 50 or less is an
  empty socket and re-seeds at once; retested, back to 110 within 0.17 s.
  Planned 2026-10-23: from outside the pad, (1) the master's RS-485 `J1` pulled
  mid-song (presses should be unaffected, LEDs to standby), (2) one INT cable
  at the master, once while that panel is held, (3) the master's USB, (4) the
  whole pad's 12 V. Inside the pad (needs panels lifted, so when it is next
  open): (5) one end-of-column panel's 12 V, (6) one FSR unplugged and
  replugged. **Predicted for (6), from the code, confirmed the same day:** the tare drops
  to the empty-socket reading (~15) and stays there after the replug, because
  it only rises while rest is at most `TARE_MAX_RISE` (48) above it. Presses
  still work (the threshold moves ~0.2%), but the tare is wrong until that
  panel reboots.
- **On macOS, a host reader that pauses for more than ~30 ms loses
  telemetry at `poll 0`** (overnight soak, 2026-10-24): hidapi queues 30
  input reports per device and drops the oldest past that, and at ~1,020
  records/s that's ~29 ms. Seen 13 times in 8.5 h, during Time Machine
  snapshots and an hourly Contacts sync burst on the Mini. The master saw no
  backpressure, and the joystick was unaffected. The SDK uses the same hidapi,
  but already reads on its own thread and keeps only the latest sample.
  **Fixed in `pad_cmd.py stream` (2026-10-24):** it reads on a thread too,
  and its summary lists gaps and the reader's backlog. **Soak 2 (5 h): nothing lost**,
  through four stalls of up to ~100 ms, each matching a Time Machine snapshot
  to the second (`docs/BRINGUP_LOG.md`). Not tested: the SDK's reader
  through a snapshot.
- **11 panels soldered (2026-11-13), all 11 through stages 0–2 and SWD** (2026-11-14; `352D` had a bridged West FSR socket, fixed). **Stage 3 and the gameplay firmware done for all 11 (2026-11-14 evening)**, on master #3 as pad 2; **the overnight soak at `poll 0` passed 2026-11-14/15** (12 h 22 min, 45.5 M polls, 0 CRC, 0 panel errors, no reboot, no phantom input; the master's vendor-stream drop counter rose 0 to 15, a host-stall overflow indicator, not pursued (the user, 2026-11-15): `docs/BRINGUP_LOG.md`). In use as D and DR: `352D` and `132F`; the swaps are `712D` and `1B2D`. **Bootloader checks V2, V3, V4 passed on `092F`; V1 passed for all 11** (`'Q'` read tag `C5234B1B` over the bus); V5 and V6 not run (`docs/FIELD_UPDATE.md`).
- **Harness, from the install (2026-10-22):** almost every cable is a little
  long (INT quite long); RS-485 master → `UL` (60 cm) is too short; the INT
  labels under heat-shrink make the panel end too stiff to plug in easily; the
  unjacketed ends should be longer. New lengths and a label method are TODO
  (`hardware/harness/README.md` → "Install findings").
- ~~**Harness install:** column feeds chosen, trunk, master GND tie and
  underglow leads cut to fit~~ done 2026-10-22, 12 V chain as designed.
- ~~**Underglow `u` may not work in the pad:** the user remembers pressing it
  and seeing nothing (2026-10-22); `g` worked. Retest live.~~ **`u` works**
  (retested 2026-10-22 twice, including from the strip's power-on white:
  red, green, blue, white, off). Why the first look showed nothing isn't
  established; most likely a late run that was missed (`docs/BRINGUP_LOG.md`).
- **Blocking bench commands make every panel look dead:** `u` holds the master
  for ~3 s, and the console prints "STOPPED REPLYING" for all nine, then they
  return with config matching (2026-10-22). Nothing resets; `g` (~13 s) likely
  does the same. Harmless, but alarming.
- ~~**Scope the RS-485 bus once the panels are in a pad**~~ **done 2026-10-23
  at DR**: eye ≥ 2.2 V, nothing comes back within 0.73 V of zero after an edge,
  terminated or not. The INT release at DR is slow (67 µs) and crosses mid-rail
  19–41 times: the likely source of the master's `glitches` count, not seen at
  the master's pin yet. Also at DR the same night: the bus under full white
  (no change), LED data (WS2815 timing was out of spec on T1L, fixed in
  `B3B9E68B` and re-scoped), 12 V (12.36 V, 12.01 V at full white, ~25 mV
  ripple) and 3.3 V (3.300 V, 3.5 mV averaged p-p). The edge spikes first seen on
  the rails and INT were mostly a shared probe ground; re-checked with short
  grounds, the bus figures stand (`docs/BRINGUP_LOG.md`).

## Next steps (firmware/software)

- **Left to do on the config app, as of 2026-12-17** (the list to pick up
  from; the entries below have the detail):
  1. **Pad clock, finish the test:** run the same comparison on the **Mac**
     (the master has to be moved there; IOKit reports showed up to 11 ms
     delivery delay); find why **1–5 report changes per run have no pad
     edge**; two feet landing together (`pad_cmd.py edges`). Then decide
     whether the SDK should run the clock sync for other programs.
  2. **DeadSync integration** with the SDK (the next big project): the only way
     to see contention in a real game and to use the stamps there. **Planned
     2026-12-17. Steps 1 and 2 built the same day, unit-tested only, not yet
     run on a pad:** the SDK (pluggable transport, `watch_input_with`, the
     clock sync moved out of the Tester, MIT) and `deadsync-krakenpad` plus the
     shell wiring in `../deadsync` on `fc/krakenpad` (**uncommitted**: a
     `KrakenPadInput` / `KrakenPadTimestamps` ini, default mapping, labels
     "Kraken P1 UL"). DeadSync's architecture tests pass (275). A release build
     of it is in `~/src/kp-test/` on the dancebox (its own copy, the play
     checkout is untouched). **Played in DeadSync on the dancebox 2026-12-17 (report and pad modes both fine; pad mode 2851 changes, 0 without a pad stamp).** **NEXT: the same with the debounce at 0, the Mac, a look at judging offsets;** (older checklist (checklist in
     `docs/HOST_SOFTWARE.md` → "DeadSync integration"; the user has to be at
     the pad). Plan and decisions there; both machines are on `rustc` 1.100.1
     (DeadSync needs 1.100). **SDK licence: MIT** (DECIDED 2026-12-17).
     Includes the C interface only if ITGmania wants it later.
  3. **Second pad:** flash master #3 and its panels (the current app blocks on
     it, the biggest blocker); any other master needs protocol 7.
  4. **Verify the firmware file dialog** on the dancebox with a real `.bin` or
     `.hex`; run the **master-update recovery path** on hardware.
  5. **Firmware-release fetching** (needs a manifest design), **panel bootloader
     updates from the app**, the **sensor-mismatch warning**.
  6. **Record what was tried on the dancebox** and any calibration figures
     (not written down yet).
  7. **More suggestion rules** (an arrow often missed or late → more
     sensitive; debounce), pattern improvements, doubles, the editor app,
     resizing the window.

- **Config app, Tester page: planned 2026-12-16; phase 1, the timing core,
  built 2026-12-16** (`docs/TESTER.md`):
  a small dance game for dialling a pad in. **DECIDED: audio and timing as good
  as DeadSync or better**, using code adapted from it; the app becomes GPL-3.0.
  Measured: audio on the MacBook speakers 3 µs sd; a pad's 10 ms repeats 60 µs
  sd, p99 124 µs, none missed. 56 steps to the click all registered, sd 12 ms
  including the player. **Phase 2, the page, built 2026-12-16:** free loop
  (BPM, drums and bass / metronome), each step's offset with mean and sd,
  global and visual offsets, 32-step calibration. Silent run and layout checked;
  **the user still to try it on a pad** (sound, steps, calibration).
  **Phase 3, play, built 2026-12-16:** nine generated patterns, ITG / FA+
  judging, a full-window notefield and pad view, and an autoplayer with
  `--sim`. Unit tests, a silent autoplayer run and screenshots only. **To try:**
  a run by eye and ear, then with steps on the pad.
  Crossovers, run lengths, gallop spacing and centre brackets changed the same
  day after the user looked at the charts. **To revisit later:** how each
  pattern avoids unwanted movements (`docs/TESTER.md`).
  **Phase 4, runs, built 2026-12-16:** each run saved to a folder (presses,
  judgements, sensor readings, pad config) with a per-arrow report and
  footswitch diagnosis. No dip floor in it: USB doesn't carry it.
  **Tried on the pad by the user 2026-12-16: "seems to work well"** (which
  parts, and calibration's repeatability, aren't recorded). Gallops then got a
  choosable gap (12th to 64th), side of the beat (or alternating) and, for
  16ths, a swing of a 64th either way; the user: "I think that's good for now".
  **Phase 5, suggester and A/B, built 2026-12-16** (first rules agreed by the
  user; `docs/TESTER.md`). The report also lists re-press pulses apart from
  bounces, and no longer flags extra steps. **Tried
  on the pad by the user 2026-12-16:** the suggestion buttons and an A/B run;
  no suggested change kept, and the settings were correct after the A/B. The results panel ran off screen; fixed the same day.
- **Config app, NEXT (the user, 2026-12-16), one session each:**
  1. ~~**Apply now, save later**~~ **Built 2026-12-16** (USB protocol 4:
     apply config 0x13, save config 0x14; `docs/HOST_SOFTWARE.md` → "Config
     app"). **Flashed to master #2 the same day:**
     nine panels matching, and apply then save checked on one channel with
     `pad_cmd.py`. **Not yet tried from the app with someone on the pad.**
     Protocol 4 tools refuse a protocol-3 master, so flash the other pad's
     master before using new tools on it.
  2. ~~**Turning sensors on and off**~~ **Built 2026-12-16** (On / Off / No
     sensor on the selection). Checked in the simulator only, **not on the
     pad**.
  3. ~~**Config files and presets**~~ **Built 2026-12-16** (Low / Medium /
     High and the user's own presets, save and load a config file, export and
     import presets, Undo). Checked in tests and the simulator, **not on the
     pad.** The user checked save and load of config files and single presets
     the same day. DECIDED 2026-12-16:
     the smaller group wins where groups overlap; the built-in values are
     untuned placeholders (`docs/HOST_SOFTWARE.md` → "Config app"). After the
     user's first look, the same day: YAML files, the system's file dialog
     (Linux needs a portal or zenity), a `*` on a changed preset, All no longer
     carries the other threshold, Auto view margin 25. ~~**Open:** the Auto view not following a typed value.~~ Closed the same day:
     the user thinks the change was too small to see near the end of the range.

- **Lights: built and flashed to master #2 2026-12-16** (build `F4E9F89A`;
  9/9 matching, thresholds unchanged, 10 s stream with 0 gaps; **tried on the
  pad the same day: the Lights page "seems to work" (the user)**; which of the
  checks below were run isn't recorded) (USB protocol 5,
  master only; no panel reflash, thresholds kept). Colour correction for panels
  and underglow, underglow colour / byte order / 500 ms re-send (now by DMA),
  test patterns, the Lights page, `pad_cmd.py lights` / `underglow`
  (`docs/HOST_SOFTWARE.md` → "Config app", `docs/UNDERGLOW.md` → "As built").
  Passes the SDK, app and `lights.h` tests. Protocol 5 tools refuse an older
  master, so the dancebox's copy needs updating. **To do, on the pad:**
  underglow colour, byte order and re-send after a 12 V cycle; a scope on its
  data line; the correction and patterns; presses with the underglow running.
  **The user, 2026-12-16: lights can be recorded as correct** (which of these
  were looked at one by one isn't recorded).
- **Timestamped press edges, built 2026-12-17, flashed to master #2 and tried the same day (USB protocol 7, back on the normal 8 kHz build): on Linux at 8 kHz the report is already within ~45 µs sd of the pad stamp, so little to gain; at 1 kHz (`JOY_1KHZ=1` bench build) the stamps remove ~0.3 ms of jitter for ~0.03 ms of clock-match scatter. Mac untested** (numbers in `docs/TESTER.md` → "Pad clock")
  (USB protocol 6; `docs/TIMESTAMPED_INPUT.md`, `docs/TESTER.md` → "Pad clock").
  Master stamps each press and release in the INT ISR and streams them
  (command `0x18`, stream `0xC3`); the SDK has `Pad::watch_edges`; the Tester
  matches the clocks with probes, shows the pad's stamps against the reports'
  and can judge by either. `pad_cmd.py edges` prints them raw. **Next: the same
  comparison on the Mac, and find why 1–5 report changes per run have no
  pad edge.** Any other master must be flashed too, since the SDK now needs
  protocol 6.
- **Tester on Linux, built 2026-12-16** (ALSA output, evdev input;
  `docs/TESTER.md` → "Linux"). On the dancebox it builds, tests pass, the audio
  clock holds (10.6 µs sd, no skips) and the pad is found. **The user tried it
  there the same day: everything tried seemed to work except the file dialog**
  (no portal or `zenity` on the box). The app now says so. **`zenity` installed there
  (needed `pacman -Syu`: the box's package list was stale); the dialog opens
  and searches (the user). Not yet done: choosing a real firmware file with it.**
- **Config app: the Overview marks panels that can't press** (no sensor, or all
  turned off), built 2026-12-16, checked in the simulator only.
- **Config app: sensor On / Off now travels with presets and config files**
  (built 2026-12-16). Presets with On / Off and timing tried on the pad the same
  day: "seem to work great" (the user). Saving and loading config files worked too (the user).
- **Config app, Updates: panel firmware built 2026-12-16** (SDK `update.rs`
  and the Updates page; no firmware change). **Run on the first pad the same
  day: "I think it worked" (the user)**; lights held until the reboot. Read back
  afterwards: 9/9 answering and matching, 0 CRC errors, panels on `E441057B` as
  before, so the tag alone doesn't show an install. Cancel part way and presses
  afterwards aren't recorded. `.bin` files for now; **DECIDED 2026-12-16:
  eventually the public firmware repo by default.** **Master updates built and run
  the same day** (`.hex` over HalfKay): master #2 `F4E9F89A` → `37CD01D1`,
  9/9 matching and lights kept (groups not checked). The recovery path ("Write
  this Teensy") hasn't been run on hardware. Not built: fetching releases (the release manifest isn't
  designed: `docs/HOST_SOFTWARE.md`). Animations much later (the user,
  2026-12-16). The Lights decisions, as recorded before it was built:
  - **Underglow (DECIDED):** its colour is a config value, sent to the strips at
    boot. A program can also change it as a one-off without saving, so "set the
    colour now" and "store it in the config" are separate actions. **The master
    keeps the current colour, one-off or saved, in RAM and re-sends it
    periodically** (~~not thought necessary~~): a strip that gets 12 V after
    the master has booted otherwise stays full white (`docs/UNDERGLOW.md`).
  - **Panel lights (DECIDED):** test patterns for debugging. Also a per-pad
    colour correction for KrakenPad mode (white balance, colour balance, gamma),
    applied to every incoming colour.
  - **DECIDED:** the master applies the correction, so games needn't know about
    it. **The underglow has its own correction
    settings** (its WS2811 strips differ from the panels' WS2815s). The underglow byte order per pad is also needed
    (`docs/USB_PROTOCOL.md`).

- **2026-12-16, the user:** the app has been used on the real pad while being
  built, "good so far". **DECIDED:** running it on the dancebox and the DeadSync
  integration wait until the config app is more fully featured. **Next: the
  footswitch re-press becomes user config** (saved, and in presets): the re-press
  level per sensor, the release pulse length per pad. **Also DECIDED, per pad:**
  an on/off switch for the re-press, and the panel debounce (press and
  release). Suggested, not yet confirmed: rest level, rise time and minimum
  time per pad under "Advanced". **Built the same day:** config version 3
  (channels packed to 4 bytes, the master's record 163 bytes from 191), panel and master firmware, `pad_cmd.py`, SDK and app
  (third value box and slider marker, a Timing page, presets and files). **Flashed
  2026-12-16** to master #2 (build `E3427F13`) and the first pad's nine panels
  (`743030A5`): config converted with every threshold and flag unchanged, 9/9
  matching, 10 s stream 110 Hz per panel with 0 gaps. **NEXT: presses, the new
  app controls and a footswitch check, by the user.** The second pad (master
  #3) is still on version 2, so the new tools refuse it until it is flashed;
  its saved config will be lost then. **DECIDED the same day:** no
  compatibility with older versions until pads exist outside development, and
  re-press is off in the firmware's default. **Both built
  and flashed the same day** to master #2 (build `2679E237`) and the nine
  panels (`E441057B`): config identical, 9/9 matching, 5 s stream 0 gaps.
  Pre-flash values (U 959/940, the other fitted panels 974/955):
  `../backups/kraken-config-before-v3.txt`.
  No inner/outer sensor shortcuts: saved groups cover it. Resizing waits for
  the end, once the layout stops changing.
  Run: `cargo run -p krakenpad-config` from `software/`, `-- --sim` without a
  pad.
- **Config app, 2026-12-16 (done, first session on the real pad):** sensor
  groups stored on the master (USB 0x11/0x12), sliders where only All keeps
  differences, a View zoom with Auto, a connect log, a new layout. Master #2
  runs it. The layout was checked in the simulator only. ⚠ **The first pad's
  thresholds are test values.** Before playing, restore **U 870/865, every
  other panel 930/925** (copy in
  `../backups/kraken-config-2026-12-16.txt`). *Read
  back later the same day, they were neither of these (press 781–921); copy in
  `../backups/kraken-config-before-protocol4.txt`. Not yet confirmed which
  set is wanted.*
- **Config app, plan (the user, 2026-12-15):** develop it on the MacBook with the
  pad's USB plugged into it; later run it on the dancebox for testing, under
  `cage` (the dancebox has a screen, mouse and keyboard; its GPU/Vulkan driver is
  not checked yet, the machine was off). After the standalone app: **integrate
  the SDK into DeadSync**, extending its SMX input path to the Kraken pad. A web
  front end is possible later, not soon. Remaining app work is listed in
  `docs/HOST_SOFTWARE.md` → "Config app".

- ~~**When the user is back (2026-11-15): put the current firmware on the first
  pad (master #2)**~~ **Done 2026-11-30:** master #2 on `98b9fcd` (poll interval
  0), panels on ~~`C4A28242` (unique ID + 6 ms release)~~ `A3B0B182` (10 ms release, 2026-11-30); status, self-test, `'h'`,
  60 s stream (113.5 Hz per panel, 0 gaps, 0 CRC) and presses on U/L/C/R/D
  passed (`docs/BRINGUP_LOG.md`). **Still to do: play a proper session on it**, to see whether the faster
  bus and poll interleaving cause any problem at all (and the unique ID in `'h'`).
  Master first, then the panels: a master built before 2026-11-15 drops the new
  32-byte `'h'` as the wrong length (`docs/RS485_PROTOCOL.md`). Interleaving has
  only had a 2.5 min idle test so far; an overnight soak with it and a look at the
  LEDs are still to do (`docs/BRINGUP_LOG.md`).

- ~~**RP2040 unique ID over the bus**~~ **done 2026-11-15** (the user's 2026-11-14 request): the `'h'` reply carries it, the master's heartbeat shows `sticker XXXX` per panel, and all nine matched their stickers (`docs/RS485_PROTOCOL.md`, `docs/BRINGUP_LOG.md`). The bootloader's `'Q'` and the USB pad-status struct don't carry it yet. All nine panels run app `A55FB907` and the master was re-flashed with it.

> **Poll interleaving built and measured 2026-11-15** (`docs/RS485_PROTOCOL.md`,
> `docs/BRINGUP_LOG.md`): telemetry steps now 8.8 ms median, 11.7 max (were 12.0
> and 13.2), no change in rate. **Not yet run:** a press, a look at the LEDs, play,
> or a long run with it. The plan below is the 2026-10-26 one.
>
> **The user's plan (2026-10-26):** firmware next is **poll interleaving**
> (polls between the nine `'L'` packets instead of after the ~7 ms burst; the
> gain is even telemetry spacing and a loop that never blocks for long, not
> more bus capacity). Soon after: **the config program** (Rust + egui,
> `docs/HOST_SOFTWARE.md`), starting with how it looks and what options it
> gives users. **Started 2026-10-27**: the sidebar and the Overview, run on
> simulated pads (`-- --sim`; the user: "seems to work"), then the **Sensors
> page** with the current config and the group editor (not yet tried by the
> user; the threshold lines crowd the top of the scale, open question in
> `docs/HOST_SOFTWARE.md` → "Config app").

> **Moved into the pad 2026-10-22** (the user: everything worked so far;
> harness findings in `hardware/harness/README.md` → "Install findings").
> **NEXT:** ~~presses on UL, UR, DL, DR~~ (all 16 corner sockets pass,
> 2026-10-22), ~~retest `u`~~ (works, 2026-10-22), ~~the real-duplicate-ID warning check~~ (run: the warning misses it, the self-test catches it), and the
> installed-pad items below (harness lengths, ~~bus scope~~ done 2026-10-23, FSR logging).
> ~~**Flash and check the no-master standby**~~ (all nine, 2026-10-23: works; the breath looked choppy, now dithered, `C9EB5F2E`, "looks great") (built 2026-10-22, `docs/PANEL_CONFIG.md` → "LED modes"): unplug the master's USB and
> every bus panel should breathe dim white about 1 s later, light white on a
> press, and return to the master's frames on replug.
>
> **The 2026-10-20 bench procedure is done** (2026-10-21), and presses on
> all nine panels passed in the pad (2026-10-22).
> The parser resync passed on the current master and failed on the old one, as
> designed. Results: `docs/BRINGUP_LOG.md`.

**The user's plan (2026-10-20): (a) config on the bus, (b) the master's vendor
HID interface, (c) the Rust SDK skeleton in `software/sdk` against (b)**
(`docs/HOST_SOFTWARE.md`). **All three were built 2026-10-20, plus the master's
parser resync.** All ran on the pad (2026-10-20 and 21), and presses on every
panel passed in the installed pad (2026-10-22). (b) covers
the whole command table except underglow and reset animations (the user's
call).
The SDK's C interface (`krakenpad-c`) isn't needed yet (the user, 2026-10-20).
How the SDK and firmware share values after the repos split is open
(`docs/HOST_SOFTWARE.md` → "Not decided").

1. ~~Inter-byte timeout in the panel parser~~ done 2026-10-20: master `b`
   test fails on the old firmware, passes on the new; `I` 10/10 with traffic.
2. Play-test the joystick in ITGmania; measure host-side rate.
3. Robustness: cable pull, panel power cycle, poll/LED interleave under load.
4. Config: **built 2026-10-20, passed on the pad 2026-10-20/21; presses on every panel passed in the installed pad 2026-10-22.** Panels RAM-only; the
   master's two-slot EEPROM record, `'W'`/`'w'` and the "not configured" bit
   (`docs/RS485_PROTOCOL.md`), the version check, reset config, console `S`/`F`
   editing the master's copy with a separate `save` (the user's call,
   2026-10-20). Shared format: `firmware/shared/panel_config.h`.
   ~~Auto-calibration deferred until installed-pad data.~~ Tare tracking and
   calibrated thresholds built 2026-10-22 (`docs/PANEL_CONFIG.md` → "Tare and
   calibrated values"); tuning waits on logged play.
5. USB vendor interface: **built 2026-10-20, passed on the pad 2026-10-20/21; presses on every panel passed in the installed pad 2026-10-22.** Packet
   framing, the command table except underglow (deferred) and reset animations
   (waits on step 6), the telemetry stream, host LED frames (hand back after
   1 s, the user's call), the bus passthrough for updates, reboot to the Teensy
   bootloader (`docs/USB_PROTOCOL.md` → "As built"). Not built: the SDK side of
   updates (porting `panel_update.py`), and writing master firmware over HID.
6. Animations: flash slots, pressed/released playback, conversion in the upload
   program. APNG as the format, whole-frame per-frame delays, flag-row loop markers,
   length+CRC and the gif-maker fork decided 2026-10-20; max LED rate, ms vs
   frame units, loop counts and the panel layout still open
   (`docs/ANIMATIONS.md` → "Decisions and open questions").
7. **Bigger USB reports at High Speed, 64 at Full Speed:** decided and **built
   2026-10-21 (protocol 2)**, run at both speeds on master #2: an LED frame
   0.70 ms at High Speed, 15.5 ms at Full Speed (`docs/USB_PROTOCOL.md`). Device
   info carries the speed and both sizes for the config app's connection
   status. Still open: what Full Speed drops or degrades, from more tests
   (`FULL_SPEED=1 build.sh` forces it); Windows and Linux not tried.
8. ~~Underglow: periodic re-send, then the host command.~~ Built 2026-12-16 with
   Lights (above), not yet run on hardware.
9. **Telemetry rate: find how fast polling can go without losing correctness**
   (added 2026-10-22, the user: "part of another test at some point").
   **Measured 2026-10-23** (`docs/BRINGUP_LOG.md`), 3 min per step, idle pad:
   5 ms 12.7 Hz, 2 ms 33.5 Hz, 1 ms 61.3 Hz, **0 ms (a poll whenever the
   reply window closes) 113.4 Hz per panel, 0 errors of any kind**, LED
   frames held at 62.5 Hz. Master console `poll [ms]` sets it until reboot;
   ~~the default is still 5 ms~~ **DECIDED 2026-11-30 (the user): default 0 ms
   for every mode** (KrakenPad and the private SMX build); "play at the chosen
   rate" below passed 2026-11-30 evening. With the LED frame spread over the period
   (2026-11-15), 5 ms gave 21 Hz per panel and 0 ms ~114 Hz (pad 2, 120 s idle). **Presses at 0 ms passed the same day** (a
   35 s five-panel shuffle: rate and errors as idle). **A long run at 0 ms
   passed 2026-10-23/24** (8.5 h overnight, idle: long-run test 3 below).
   ~~Still to do before changing it: play at the chosen rate.~~ **First play
   at 0 ms passed 2026-11-30 evening** (two songs, 0 CRC, ~113 Hz per panel:
   `docs/BRINGUP_LOG.md`). The
   12.6 Hz per panel is set by the scheduler, not the bus.
   `POLL_INTERVAL_MS = 5` caps polling at 200/s, about 22 Hz per panel even
   with no LED traffic. The 60 Hz `'L'` burst then blocks `write()` for ~7 ms
   per frame. A poll actually costs ~0.6 ms (request, `'f'` reply, silence
   window), and since 2026-10-02 the guaranteed reply window is what protects
   replies, not the interval. **Estimated, not measured:** a 1 ms interval would
   give roughly 60 Hz per panel at 60 Hz LEDs. Interleaving polls into the LED
   burst, or a TX path that doesn't block, would go further.
   `docs/RS485_PROTOCOL.md` deferred interleaving "until all nine panels are on
   the bus", and they have been since the install. Pass criteria to set: 0 CRC,
   0 timeouts, every poll answered, LED frame rate held, over a long run (fits
   long-run test 3).

## Long-run tests

Recorded 2026-10-20 from the user's memory of an earlier chat; the full list
from that chat was lost. Duration, conditions and pass criteria are **TODO**
for each unless given. Results go in `docs/BRINGUP_LOG.md`. The longest run
so far is the 8.5 h overnight soak (2026-10-23/24, test 3).

1. **Full-white soak, all nine panels: first run done 2026-10-20.** Master
   console `w` toggles it. Boards only slightly warm; **~3.4 A measured**
   (two meters), ~12% under the model; `H` steady state at full white 0
   errors on all nine (`docs/BRINGUP_LOG.md`). Bus errors after a 12 V power-up
   are panels booting into live traffic: random panels each time, none with
   traffic paused, and they stop once every panel is up. ~~Still to do: a
   re-run under the trunk fuse, now fitted (the user, 2026-10-24).~~ **Done, the
   user says (2026-11-15): master #2 and the first pad, in its frame, under the
   fuse.** That run isn't in `docs/BRINGUP_LOG.md`; its duration and current are
   TODO, if the user remembers them.
2. **Thermal.** Includes `U303` at real load, which so far has only been checked
   as "barely warm" on 12 V alone, on one board (`docs/DUAL_PANEL.md`).
3. **Overnight bus soak: passed 2026-10-23/24** at `poll 0`, 8 h 28 min,
   idle pad, against the poll-rate test's criteria (`docs/BRINGUP_LOG.md`):
   31.1 M polls, every one answered, 0 CRC, 0 errors on every panel, all 52
   `H` sweeps 9/9, no reboot. 113.4 Hz per panel and 62.4 Hz LED frames all
   night. No presses, no phantom input (every telemetry mask 0, joystick
   unchanged, 0 new INT glitches). The only master-side gaps over two cycles
   were the `H` sweeps. **The host lost ~600 telemetry records** in 13
   stalls of up to 97 ms during macOS background jobs: hidapi keeps 30
   reports and drops the oldest (open item above). **Soak 2, 2026-10-24
   (5 h, daytime, threaded reader): the same bus result, and no records lost.**
4. **Installed-pad FSR logging** (added 2026-10-20): once the panels are in
   the pad (sensors on U, L, C, R, D), log every sensor with
   ~~`tools/fsr_monitor.py`~~ `pad_cmd.py stream --csv` (with tares, as in the
   first session) for the resting value under preload, through an hour
   of play, from a cold start and in a warm room. ~~It decides the
   auto-calibration design~~ Tare tracking is built (2026-10-22); the logs
   tune its constants (`docs/PANEL_CONFIG.md` → "Tracking, as built").
   **The maximum and a divider check: done 2026-10-22** (`docs/BRINGUP_LOG.md`).
   Under full body weight every sensor reaches 4078–4095, full scale (the
   bench "~4000" was finger presses). Resting in the pad 88–114. Known
   resistors read ~20–25 counts above the divider model, with a 13–18 floor
   on an empty input. Channels S/W/N/E match the physical edges on all five
   sensored panels. ~~Still to do: the resting value over time and play.~~
   **First play session 2026-10-22 (16 min, ITGmania): every tare held to ±1
   count. Second, 2026-10-23 (99 min, DeadSync): within ±1–2 counts, 0 CRC
   errors, no poll missed.** **Cold start 2026-10-23 (12 V off ~2 h 20 min):
   tares settled within 1 count of the warm values, and rest stayed flat
   (±0.2 counts) for the 2 h after.** **Overnight, idle, 2026-10-23/24
   (8.5 h):** raw − tare within −2 … +3 on every channel; the sensored panels
   drifted together, +0.2–0.7 counts to ~05:00 and back by 07:00, with the
   empty sockets flat, and the tares followed. Cause not measured (no
   temperature logged). Still to do: an overnight cold soak, a warm room.
5. Some of the open items above may also have been on the list: cable pulls and
   power cycles during play, and polling plus LED frames under load.

## Where things are

| Need | Doc |
|---|---|
| Architecture, conventions, the one-line rev-2 index | `CLAUDE.md` |
| Panel as built: pin maps, interface, parts, mechanical | `docs/DUAL_PANEL.md` |
| Master as built | `docs/MASTER_PCB.md` |
| Bring-up procedure / per-board results | `docs/PANEL_BRINGUP.md`, `docs/MASTER_BRINGUP.md` / `docs/BRINGUP_LOG.md` |
| Building more boards | `docs/BUILD_CHECKLIST.md` |
| Bus protocol / USB protocol / bus updates | `docs/RS485_PROTOCOL.md` / `docs/USB_PROTOCOL.md` / `docs/FIELD_UPDATE.md` |
| Host SDK and apps (languages, decisions) | `docs/HOST_SOFTWARE.md` |
| Harness as built | `hardware/harness/` |
| Rev-2 candidates / how to order a revision | `docs/REV2_CANDIDATES.md` / `docs/FAB_ORDER.md` |
| How rev 1 was verified, ordered and bought | `docs/rev1-order/` |
| Exact files that were fabricated | `hardware/fab-archive/rev1-2026-08-18/` |
| Tool traps (KiCad, pcbnew, picotool, toolchains) | `docs/DEV_NOTES.md` |
| The stock SMX pad, as found | `stock-smx/` |
| Superseded designs and their reasoning | `docs/archive/` |
