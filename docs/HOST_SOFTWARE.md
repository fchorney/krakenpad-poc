# Host software — SDK and apps

**Status: the SDK's Rust skeleton is built (2026-10-20) and runs against the
pad** (its `monitor` example, since the evening of 2026-10-20). **The config
app was started 2026-10-27**: a window that lists the pads and the SDK's
events ("Config app" below). The C interface and the other apps are not built.
What runs on the PC: the SDK that games link, and the apps
built on it. What exists: "Built (2026-10-20)" below. The USB interface they talk to is
`docs/USB_PROTOCOL.md`: the joystick report works on the bench, and the vendor
interface the SDK uses was built in the master 2026-10-20 and first ran on
master #2 the same evening. Until the SDK exists, **`tools/pad_cmd.py` speaks every vendor
command**, as a bench tool and as a working reference for the framing.

## Decisions

**DECIDED 2026-10-20: one SDK, written in Rust, with a C interface.**
- The main first user is deadsync, which is written in Rust, so it gets a native
  crate.
- C and C++ programs (ITGmania, the C++ editor in the meantime) link the same
  library through a C header generated from the Rust code (`cbindgen`), as a
  static or shared library.
- **Why not two ports** (Rust and C++, as with the stock-SMX SDK fork): one
  implementation means deadsync and ITGmania can never disagree about the
  protocol. Why not a C/C++ core with Rust bindings: Rust bindings over C code
  were the less pleasant direction when looked at before, and they would put a
  C++ toolchain into deadsync's build.
- **Cost:** a C/C++ program that builds the SDK from source needs a Rust
  toolchain. ITGmania vendors its libraries when needed, so a vendored build or
  a prebuilt library per platform is the expected route there.
- **Fallback, if a C++ project won't take a Rust dependency:** a hand-written
  C++ port. Then `docs/USB_PROTOCOL.md` is the contract both implementations are
  tested against, with shared test data (recorded reports and their decoded
  values) so they can't drift apart quietly.

**DECIDED 2026-10-20: USB HID through hidapi**, which deadsync and ITGmania
already use.

**DECIDED 2026-10-20: the apps are Rust + egui** (via eframe): the config app,
the animation editor and the updater.
- Every app runs on Windows, macOS and Linux, as one codebase.
- egui is immediate-mode like Dear ImGui, which `stepmaniax-gif-maker` uses, so
  that editor's layout and interaction patterns carry over.
- Considered: Slint (licence split to check), Iced (maturing), Tauri (a web UI
  in three different system webviews; poor fit for a pixel editor).
- Until the Rust editor exists, the C++ `stepmaniax-gif-maker` fork remains the
  starting template (`docs/ANIMATIONS.md`) and can use the SDK through its C
  interface.

**DECIDED 2026-10-20: the bench tools in `tools/` stay Python.** Changing their
language buys nothing. `panel_update.py` and `panel_boot_update.py` keep their
own protocol code until the SDK can do the same job.

**DECIDED 2026-10-20: everything lives in this repo for now**: SDK, apps,
firmware, tools. This repo is the prototype, where the decisions get made.
Once the user calls rev 1's software and firmware finished, each element moves
to its own repo. Until then the SDK is **not published to crates.io**; deadsync
uses it as a local path dependency when it gets there.

**DECIDED 2026-10-20: names and layout.** KrakenPad stays the name for now.

```
software/             Cargo workspace (separate from firmware/ and hardware/)
  sdk/                crate krakenpad: the SDK's Rust API (deadsync, our apps)
  sdk-c/              crate krakenpad-c: the C interface; builds libkrakenpad
                      (static + shared) and a generated krakenpad.h
  apps/config/        krakenpad-config
  apps/editor/        krakenpad-editor
```

- Two SDK crates so the Rust API never bends to C's limits and every `unsafe`
  line sits in the small `krakenpad-c`.
- C names are prefixed `krakenpad_` (types `Krakenpad…`): C has no namespaces,
  and a short prefix risks clashing inside a codebase the size of ITGmania's.
- **Updates live in the config app** (a tab or a "check for updates" dialog),
  not a separate app. Command-line tools for power users may follow if people
  want them.
- **The config app shows the USB connection** (the user, 2026-10-21): the
  negotiated speed, the report sizes, and what that allows in practice, such
  as the LED frame rate and telemetry rate the pad can hold on this computer.
  At Full Speed it says what is reduced (e.g. "LED frames limited to ~N fps").
  The numbers come from tests at both speeds, not yet run; whether Full Speed
  drops or degrades any feature is decided from those tests
  (`docs/USB_PROTOCOL.md` → packet size).

**DECIDED 2026-10-20: how the SDK delivers data.** The stock SDK is a template,
not a spec; this was chosen against the alternatives below.

- The SDK runs its own background thread reading HID. **It never runs game code
  on that thread.**
- **Current state** (connection, latest FSR values, config) is a snapshot the
  game copies out whenever it wants, from any thread.
- **Events that must not be missed** (connect/disconnect, config write done or
  failed, update progress, and later timestamped presses) go into one queue,
  which the game reads in any of three ways:
  - **B, poll:** drain it once per frame. Costs about one atomic read when empty.
  - **C, blocking wait:** `wait_event(timeout)` on a thread the game owns, which
    sleeps until something arrives. This is how a game keeps SDK work entirely
    off its main loop, e.g. its input thread.
  - **D, wake-up signal:** the SDK calls one tiny game-supplied function that
    only says "something is ready" (to post into an engine's own event loop);
    the game then pulls as in B.
- **Not offered, for now:** A, full callbacks with data on the SDK's thread (the
  stock SDK's model). They move the hand-off into every game and need rules like
  "return fast, don't call stop from inside"; they can be added if someone asks.
  E, Rust async streams: deadsync doesn't need them (below).
- **One context manages every pad**, as the stock SDK does, but **up to four**,
  keyed by the master's player-ID DIP (P1–P4; 4–7 reserved). Every snapshot and
  event names its pad.
- Gameplay presses keep arriving through the standard joystick HID that games
  already read. The SDK adds telemetry, config, updates, and later the
  timestamped input stream (`docs/TIMESTAMPED_INPUT.md`).

Defaults that came with it: opaque handles with open/close and a pad list;
every C function returns a status code (`krakenpad_error_string()` for text);
structs are filled into caller-provided memory, so the SDK never hands back
memory to free; `krakenpad_version()` and a size field leading each struct, so
a newer library works with an older game.

### How deadsync is built (read 2026-10-20, upstream `bacdc3e37`)

What the SDK has to fit, from deadsync's source:

- **Main loop: winit.** Input backends run on threads deadsync spawns, and post
  events into the main loop through winit's `EventLoopProxy`
  (`crates/deadsync-shell/src/input_backend.rs`). The stock-SMX support
  (`deadsync-smx`, on the `rustmaniax-sdk` crate) takes the SDK's callbacks and
  forwards them through that same proxy.
- **FSR telemetry is polled.** The FSR screens call `poll_pads_into()` and read
  a `PadView` snapshot per frame (`crates/deadsync-input-fsr/`), with one backend
  per pad family (`BackendKind::{Fsrio, Smx}`).
- **No async in the input path.** tokio appears only in the heart-rate crate, on
  its own runtime thread.

So deadsync would use the SDK as: a thread of its own blocking on the event
queue (C) that forwards into `EventLoopProxy`, like its native input backends;
and the state snapshot (B) behind a new `BackendKind::KrakenPad` for the FSR
screens. Rust async (E) isn't needed.

Constraints it puts on the SDK:
- deadsync supports **Windows 7** and patches the `hidapi` crate for it
  (`[patch.crates-io]` → `vendor/hidapi-win7`). The SDK must depend on the
  `hidapi` crate (not its own HID code), so that patch covers it too.
- deadsync builds with **edition 2024, `rust-version = 1.97`**, and pins
  `hidapi = 2.6.7` per OS (`windows-native`, `linux-static-hidraw`).

**DECIDED 2026-10-20: versions match deadsync where they overlap**, so the SDK
drops into deadsync without conflicts.

| | Pinned | Why |
|---|---|---|
| `hidapi` crate | **2.6.7**, `windows-native` on Windows, `linux-static-hidraw` on Linux | deadsync's version and backends; its Windows 7 patch then covers the SDK |
| Rust edition | **2024** | deadsync's |
| `rust-version` | **1.97**, fixed; raised only on purpose | deadsync's minimum today; the SDK must never be what raises deadsync's |
| `egui` / `eframe` | latest release when the apps are started, then pinned exactly: **`eframe` 0.37.0** (2026-10-27, the config app; needs Rust 1.95, inside the 1.97 pin) | apps only; not in the SDK or deadsync |
| `cbindgen` | latest when `krakenpad-c` is started | build-time tool only |

**DECIDED 2026-10-20: saving config and uploading animations are not for use
during gameplay.** Saving stalls the master (`docs/PANEL_CONFIG.md` → "Config
persistence"). The SDK can't tell when a song is playing, so it doesn't enforce
this: it is the caller's responsibility, and the SDK's documentation for those
calls says so. The firmware relies on the rule instead of protecting play.

**Direction (2026-10-20): firmware reaches users as published binaries.** Master
and panel firmware are built and attached to the repo's releases; the config
app checks for newer versions and offers to install them (master first). Users
never build firmware; power users who change the code can. To settle when it
is built: the release's contents and a manifest (versions, which master goes
with which panel firmware, config format version, checksums), and how the app
finds the latest release.

## Built (2026-10-20; the `monitor` example ran against master #2 the same evening)

The skeleton of the Rust SDK: crate **`krakenpad`** in `software/sdk`, in the
`software/` Cargo workspace. Its only dependency is `hidapi` 2.6.7 (the pinned
version), and it has no `unsafe` (`#![forbid(unsafe_code)]`).

**Build and test** from `software/`: `cargo test`, `cargo clippy --all-targets`,
`cargo fmt`. **It needs Rust 1.97 or later** (the pinned `rust-version`). First
built on 1.96 with `--ignore-rust-version`, then on **1.99.1** (the user updated
the same day): tests, clippy and fmt clean without the flag.

**The pieces** (`software/sdk/src/`):

| File | What |
|---|---|
| `protocol.rs` | Packet framing and reassembly, command and event codes. The firmware's and `tools/pad_cmd.py`'s framing, a third time |
| `config.rs` | `PadConfig` / `PanelConfig` / `ChannelConfig`, the validity rule, the `'W'` CRC |
| `messages.rs` | The master's answers, decoded: device info, pad status, telemetry samples, self-test, clock probe, LED frame |
| `transport.rs` | hidapi behind a small trait: finds the vendor interface by VID/PID, usage page `0xFF00`, usage 1 and the product string, and reads the OUT packet size from its report descriptor (1,024 at High Speed, 64 at Full Speed; 2026-10-21) |
| `pad.rs` | One pad: its reader thread, commands, state, the public `Pad` |
| `context.rs` | `Context`: the manager thread, the pads by player ID, the event queue |
| `events.rs` | `Event` and the queue |
| `fake.rs` | A fake master for the tests |

**How it behaves:**
- **Two HID handles per pad**, as `rustmaniax-sdk` does: the reader thread owns
  one and callers write through the other, so a write never waits on a read.
  On macOS that needs hidapi's `macos-shared-device` feature, which
  `rustmaniax-sdk` already turns on in deadsync's build.
- **Finding pads:** the manager thread scans every second. A new pad gets a
  handshake (device info, then the config and pad status, so its first
  snapshot is complete) and is registered under its player ID, and then
  `PadConnected` goes out. **Refused, with `PadRejected`**: a master whose
  protocol version differs from the SDK's (its player is then `None`: the
  rest of its device info isn't read), a duplicate player
  ID, or a **reserved player ID (4–7). A master straight from assembly reads 7**
  (all switches off). A refused master stays refused until it is replugged.
- **USB speed:** `DeviceInfo` carries the negotiated speed and both packet
  sizes, for the config app's connection status (protocol 2, 2026-10-21).
- **Stale input:** at open the reader discards whatever the master queued
  earlier (up to 200 ms), and transaction IDs start at an unpredictable value.
  A test confirms the discard matters: without it, a stale response made the
  pad register under the wrong player.
- **Commands:** one in flight per pad, matched by transaction ID; a late
  response is counted and dropped. Timeouts: 1 s; 3 s for set and reset config
  (they save first); 5 s for the self-test.
- **Events** that arrive during the handshake are held until the pad is
  registered, so every event names its pad and none comes before
  `PadConnected`. "Config was reset" comes from device info's flag at connect,
  not from the master's own event, which only the first program to open the
  pad would see.
- **Telemetry** is off at connect; `set_telemetry(true)` streams into the
  snapshot, which keeps the latest sample per panel.

**The API**: `Context::new`, `pads`, `pad(player)`, `poll_event`, `wait_event`,
`set_wake`; `Pad::snapshot`, `info`, `config`, `stats`, `device_info`,
`get_config`, `set_config`, `reset_config`, `pad_status`, `set_telemetry`,
`set_led_mode`, `self_test`, `zero_counters`, `send_led_frame`, `clock_probe`.
The doc comments carry the "not during gameplay" rule for saving.

**Queued config writes (2026-10-27), for edits made continuously:**
`Pad::queue_config` returns at once and the SDK writes the latest config once
edits stop for 1 s, on a thread of its own, so a slider drag costs one save;
`Pad::config` returns the queued one meanwhile. Results arrive as
`Event::ConfigSaved` / `ConfigSaveFailed` (`Pad::last_config_error` says why;
`config` then reverts to the last saved). `flush_config` writes a queued one at
once (a program closing), `config_pending` says one is waiting. Writes reach
the master in the order queued. Today each write is a set config, a save; the
"apply now, save later" split waits on the master ("Config app" → saving).

**Simulated pads (feature `sim`, 2026-10-27):** `krakenpad::sim::Simulator`
puts the test fake master behind a real `Context` (`Simulator::context()`), so
an app runs the SDK's own code with no hardware. Its panels stream 50 Hz
samples: a fitted sensor rests at 88–114 raw with a little noise, an empty
socket at 13–18 (the measured ranges), and presses follow the master's config
with hysteresis. It can plug and unplug pads, silence panels and put weight on
sensors. Off by default, so games don't build it; the config app turns it on.
The fake master's termination check now follows DR's presence (the switch is
on DR, last in chain order).

**Tests:** 25 plus the doc example, 20 runs clean in a row. Queued writes,
three more (edits coalesce into one write after the delay; a flush writes once,
at once; a failed write is reported and the config reverts): 32. With `sim`,
two more (a held panel presses and releases by the config; a silenced panel and
an unplug reach the SDK as events): 34. The fake master
shares the SDK's reading of the protocol, so it can't catch a misreading of the
firmware; the bench does that. **First run on the pad:** `cargo run --example
monitor` from `software/` prints events and live FSR values
(`docs/MASTER_BRINGUP.md` → "Config and the USB vendor interface").

**Choices made while building it, for review:**
- **How the SDK gets the firmware's shared values** (`docs/PANEL_CONFIG.md`
  left this open): for now it repeats them, and a test reads
  `firmware/shared/panel_config.h` and fails if any differ. That only works
  while both live in this repo; the longer-term answer is open ("Not decided"
  below).
- **Player IDs 4–7 are refused**, following "4–7 reserved". The alternative was
  accepting them as extra pads.
- **No logging dependency**: problems surface as `Pad::stats()` counters and
  `Error` values.

**Not built yet:** `krakenpad-c` (the C interface and its `cbindgen` header;
**not needed yet**, the user, 2026-10-20: it waits for a C or C++ program that
uses the SDK);
the row-by-row image helper for LED
frames; sample history for graphs (the snapshot keeps only the latest);
~~passthrough and panel updates~~ (built 2026-12-16, below); ~~writing master firmware over HID~~ (built 2026-12-16, below); clock sync
(only the probe exists); underglow; reset animations; timestamped input.

## Config app (started 2026-10-27)

Crate **`krakenpad-config`** in `software/apps/config`, on `eframe` 0.37.0 (its
default wgpu renderer). Run it from `software/` with
`cargo run -p krakenpad-config`, or **`cargo run -p krakenpad-config -- --sim`
for simulated pads** (below).

**As built (2026-10-27):** a sidebar (Overview, Sensors, Lights, Updates;
Lights and Updates are empty) and the **Overview**: every connected pad as a card, side
by side. Each card has the master's firmware and build, its USB speed (at Full
Speed, the measured LED-frame cost) and packet sizes, a 3×3 grid of the panels
(lit while pressed, dimmed while not answering, outlined when a panel's config
doesn't match the master's, `T` on the terminated one; hovering one shows its
pad-status details), the termination check, and warnings for "config was
reset", unsaved console edits and bus passthrough. An event log sits below.
- **A thread of the app's own** (`worker.rs`) reads the SDK's event queue (C
  above) and runs every command that blocks: telemetry on at connect, device
  info and pad status every 2 s and soon after a presence or config event. The
  window only reads what it leaves, so it never waits on a master. While a pad
  is connected the window redraws at ~30 Hz for live telemetry, which has no
  event to wake it.
- **Sensors:** every pad side by side, each panel with its four sensors as
  live bars (W, N, S, E; calibrated 0–1000, lit while pressed) and each
  sensor's press and release lines; hovering a bar shows its raw value, tare
  and thresholds. Below, the editor for one pad (P1/P2 buttons; "apply edits
  to every pad" is a checkbox): a row per group with a release/press double
  slider (a band shows the spread where sensors differ; dragging sets them
  all), the two values, and ±10 nudges that keep differences. The built-in
  groups are All, Up, Center, Cardinals (L, R, D) and Corners. Click a sensor
  to select it, shift- or cmd-click to add or remove one, click a panel's name
  for all four, or "select every W/N/S/E sensor"; the selection gets its own
  row and can be saved as a named group. **Named groups are kept on this PC**
  (eframe's storage), not on the pad. Edits go through `queue_config`: the
  card says "Saving…" until the write lands, about a second after the last
  change, and the app flushes a pending one when it closes. Unpopulated
  sensors are drawn empty and skipped by every edit. Not built: ~~editing
  `populated`/`enabled`~~ (built 2026-12-16, below), ~~config files~~ (built
  2026-12-16, below). ~~Inner/outer sensor shortcuts~~ (not
  needed, saved groups cover it: 2026-12-16).
  - **Open question:** at the default 905/930 on a 0–1000 scale, both lines
    and both slider handles sit within the top 10%, almost on top of each
    other.
- **Simulated pads, `--sim`:** two pads from the SDK's simulator (feature
  `sim`, "Built" above): P1 as it should be, and P2 at Full Speed, with DR not
  answering, sensors only on U, L, C, R and D, and a master that lost its
  config; P1 has a light weight resting on C, so its bars show something. A
  **Simulator** window plugs and unplugs each pad's USB, presses a
  panel while the mouse holds it (at a chosen weight), and makes a panel stop
  or start answering (right-click).
- **Dev aid:** `KRAKENPAD_SCREENSHOT=out.bmp` saves the window ~2 s after
  start, then quits; `KRAKENPAD_PAGE=sensors` (or `lights`, `updates`) opens
  on that page. eframe's own screenshot hook works only with its glow
  renderer.

**Tester page (planned 2026-12-16; free loop, calibration and play built the
same day):** a small dance game for setting thresholds, re-press and timing. Design and decisions: `docs/TESTER.md`.
**DECIDED 2026-12-16: the config app becomes GPL-3.0**, so it can use DeadSync
code; the SDK takes none of it.

**Changed 2026-12-16** (the user), replacing the matching points above and
below:
- **DECIDED 2026-12-16: custom groups are stored on the master**, because they
  should follow the pad between computers (~~kept on this PC~~). Up to 10, each
  a name (20 bytes) and a sensor mask; still no thresholds, so nothing can
  disagree with the config. USB commands 0x11/0x12, EEPROM slots of their own
  (200 and 712, between the config's). "Reset config" leaves them. Groups saved
  on a PC by the earlier build are not carried over.
- **DECIDED 2026-12-16: only the All slider moves its sensors together**,
  keeping their differences; a move stops for the whole set when one sensor
  reaches a limit. ~~On All, a threshold moved into its partner carries it along
  at the gap that sensor had.~~ **Changed the same day** (the user): no slider,
  All included, moves the other threshold, because carrying it along made the
  gap impossible to narrow. So All's release stops when the **narrowest** gap
  among its sensors reaches 1, and likewise press. Every other slider sets its sensors to the
  dragged value and **never moves the other threshold**: each sensor stops one
  short of it (~~carried along at the gap~~, felt unintuitive). Typing a value
  sets them all, pushing the partner just past it if it is in the way.
  Rejected the same day: every group moving relatively, because sliders that
  don't go where they're dragged felt confusing.
- **A View slider**, with a number box at each end, sets the part of 0–1000
  that every bar and slider shows, live. Fitted when a pad connects: lowest
  release − 25 to highest press + 25 (~~150~~, ~~50~~, too wide). Its ends stop at the outermost
  thresholds, and it widens if an edit takes one past an end. **An "Auto"
  checkbox** (on by default, remembered on the PC) keeps the view at that fit,
  narrowing as well as widening, after each drag ends; the view's own controls
  are greyed while it is on.
- **The event log** lists what was read at connect: master, each sensor's
  thresholds and rest value, panel states and the saved groups.
- **Layout, built 2026-12-16:** selectors and group creator above the
  sliders; the Selection row is always there, so nothing jumps; only the group
  rows scroll; panels shrink with the window's height. Window 1200 × 860,
  minimum 1150 × 700 (~~1000~~, ~~1050~~, widened for the value boxes).
  The user is happy with it (2026-12-16). **Resizing, horizontal especially,
  is left for the end**, once the layout has stopped changing.

**Apply now, save later, built 2026-12-16** (master protocol 4, USB commands
Apply config 0x13 and Save config 0x14). `queue_config` applies the latest
edit at most every 50 ms, so the panels follow a slider as it moves, and saves
once, 1 s after the last edit. `Pad::apply_config` and `Pad::save_config` do
the two halves directly. The card says "Saving…" until the save lands. If the
program dies in between, the master runs the edits unsaved and the Overview
says so. Run in tests and in the simulator; not yet on the pad.

**Quitting saves first (2026-12-16):** closing the window and Cmd-Q flush
pending edits from the app's exit hook; Ctrl-C, SIGTERM and SIGHUP flush from
a signal handler (the `ctrlc` crate). A crash, SIGKILL or the master losing
power inside the second before a save still loses it.

**Turning sensors on and off, built 2026-12-16.** "Selected sensors: On / Off
/ No sensor", beside the pad buttons, acts on the selection (every pad, if that
is checked) and saves like a threshold edit. On = `populated` and `enabled`;
Off = fitted but not `enabled`; No sensor = not `populated`. An Off sensor
keeps its live bar, struck through; a panel with nothing that can press says so
beside its name. Thresholds are kept through both. Checked in the simulator
only. Not built: the "reads like an empty socket" mismatch warning
(`docs/PANEL_CONFIG.md`).

**Presets and config files, built 2026-12-16** (checked in tests and the
simulator only, **not on the pad**). A row on the Sensors page: **Low / Medium /
High**, **Mine** (the user's own: apply, export, delete), Save as preset, Save
file, Load file, Undo.
- **DECIDED 2026-12-16: a preset holds a press/release pair per group**, not
  per sensor.
- ~~**DECIDED 2026-12-16: sensor On / Off is not part of a preset.**~~
  **DECIDED 2026-12-16, later the same day: On / Off travels with presets and
  config files** (the user: a DeadSync preset with the center off shouldn't
  need the sensors switched by hand). "No sensor" never does: it describes the
  pad. A preset holds the list of sensors turned off, not values per group;
  applying it turns those off and every other fitted sensor on. It is optional
  when saving a preset (ticked by default, as timing), the built-in levels
  never set it, and config files always carry it.
- **DECIDED 2026-12-16: presets are stored only on the computer**, not on the
  master (whose EEPROM has about 170 bytes free anyway). The whole config can
  be exported, and single presets can be exported and imported, to share them.
- **DECIDED 2026-12-16: where groups overlap, the smaller group wins.** A preset
  is applied from the group with the most sensors to the one with the fewest.
  Groups of equal size apply in list order.
- **DECIDED 2026-12-16: the built-in levels are placeholders** until they have
  been played: Low 950/925, Medium 930/905 (the firmware default), High
  890/865 (press/release, every sensor).
- **Save as preset** takes the values from the pad being edited, for the groups
  ticked, and says how many sensors the result would differ by. A preset keeps
  each group's sensors, not just its name, so it applies to a pad that doesn't
  have that group. Applying one skips unpopulated sensors.

**DECIDED 2026-12-16: config files are YAML** (~~TOML~~), because they are
mostly nested maps. A saved config holds every sensor's thresholds, the
pad's groups and this computer's presets; an exported preset holds only itself.
Loading asks first, then: thresholds replace those of the pad being edited (or
every pad, if that is checked); groups and presets are added, replacing any of
the same name; presets are not applied. The whole file is checked before
anything changes. ~~Sensor On / Off is not saved in a file.~~ A saved config
carries which sensors are off (above). The computer's presets are the same format, in
`presets.yaml` in the app's data folder.

**Undo** puts back the config from before the last preset or file. It does
not restore groups or presets, and goes away at the next edit by hand.

**The applied preset is marked** (the user, 2026-12-16): its button is
highlighted (a user preset is named on **Mine**), with a `*` once the pad's
thresholds differ from it. Changing them back removes the star. Sensor On / Off
counts only for a preset that includes it. Kept on this PC, per pad; a loaded file or an Undo resets it.

**DECIDED 2026-12-16: the system's own file dialog** (`rfd`; ~~`egui-file-dialog`,
drawn by egui~~), so it looks and behaves like every other program's. On Linux it
uses the desktop portal and falls back to **zenity**. Under `cage` on the dancebox
there is likely no portal, so zenity will need installing; not tried.

**Footswitch and timing settings, built 2026-12-16** (config version 3; tests
and the simulator; flashed to the first pad the same day, not yet tried there).
- **DECIDED 2026-12-16: the re-press level is per sensor**, like press and
  release; **the release pulse, the on/off switch and the press and release
  debounce are per pad.** The rest level, rise time and minimum time are per pad
  too, under "Advanced".
- **DECIDED 2026-12-16: re-press is never below press.** Raising press past it
  takes it along.
- **Sensors page:** a third value box, and an orange marker above each slider,
  dragged from just above the track. All moves it keeping differences; other
  groups set it.
- **Timing page:** one column per pad, saving like every other edit.
- **Presets** carry a re-press level per group and, if ticked, the timing
  settings. **Config files** carry both (file version 2; ~~version 1 files
  still load~~ only 2 is read, 2026-12-16). **DECIDED 2026-12-16: a built-in preset's
  re-press level is its own press value** (Low 950, Medium 930, High 890;
  ~~960~~). They set no timing. The firmware's default stays 960.
- **Update** in a saved preset's menu (the user, 2026-12-16) takes this pad's
  values for the preset's own groups, and its timing if the preset had it.

**Lights page, built 2026-12-16** (master protocol 5; tests and the simulator,
**not on the pad**). One column per pad:
- **DECIDED 2026-12-16: a correction is three channel gains (white balance), one
  saturation (colour balance) and one gamma**, a set each for the panels and the
  underglow. The master applies it to everything it sends the panels (host
  frames and its own patterns; not the `w` current test) and to the underglow.
  The panels' own ID image and sensor test are drawn on the panel, uncorrected.
- **Underglow:** a colour picker with "Show now" (not saved) and "Save as the
  pad's colour"; byte order.
- **Test patterns** (solid colours, grey, ramp, chase, a colour per panel),
  sent by the app as ordinary LED frames; they stop on leaving the page. Buttons
  for the panels' LED modes.
- Edits apply at once and save like thresholds (`Pad::queue_lights`). Config
  files carry the light settings.

**Panel updates, built 2026-12-16** (tests and the simulator; a first run on the
first pad the same day seemed to work, the user). No firmware change: it uses the passthrough the master already had.
- **SDK** (`update.rs`): `tools/panel_update.py`'s sequence, timeouts and abort
  rules, on a thread of its own. `Pad::start_panel_update(image, options)`
  returns at once; `update_status`, `cancel_update` (ignored once installing has
  begun) and the events `UpdateProgress` / `UpdateFinished`. `PanelImage`
  refuses anything but an app linked behind the bootloader. A queued config is
  saved first. Tested against simulated bootloaders, lost blocks included; they
  share the SDK's reading of the protocol, so they can't catch a misreading.
- **Updates page:** choose a `.bin`, then per pad: which panels (all by
  default), reinstall or not, a confirmation, progress and cancel.
- **Closing the app during an update** is refused. Cmd-Q, Ctrl-C and `kill`
  cancel an update that hasn't begun installing, and wait for one that has.
  A crash or SIGKILL leaves the panels held in their bootloaders until a power
  cycle or another update.
- The panels' LEDs hold their last frame during an update (the bootloader
  never drives them) and go dark only as the new app starts (seen 2026-12-16).
- **DECIDED 2026-12-16: `.bin` files for now; eventually the app points at the
  public firmware repo by default** and updates from there.
- **Not built:** fetching releases, panel bootloader updates
  (`tools/panel_boot_update.py` still does those).

**Master updates, built 2026-12-16** (tests and the simulator; run on master #2
the same day, from macOS). No firmware change: the master already had the reboot command.
- **SDK** (`master_update.rs`): reboot into HalfKay, write the image in
  1024-byte blocks behind a 64-byte header (as `teensy_loader_cli` does for the
  Teensy 4.0, read from its source), jump, and wait for the pad to return,
  reporting its new build. `Context::start_master_update(player, image)`; with
  no player it writes the Teensy already in its bootloader, which is how a
  failed write is recovered. No cancel.
- **Checked before anything reboots:** a sound `.hex`, inside a Teensy 4.0's
  program flash, with its boot headers and the `KrakenPad` USB product name.
- **Which board is in the bootloader can't be told** (PJRC's loader doesn't
  check either), so only one may be there, and the app says so.
- The saved config should stay, as it does through `arduino-cli upload`.
- On Linux, writing HalfKay needs access to its hidraw device (PJRC's udev
  rules). Not tried on Linux or Windows.

**UI decisions** (the user, 2026-10-27):
- **DECIDED: a sidebar of sections** (e.g. Overview, Sensors, Lights,
  Updates), "for now".
- **DECIDED: every connected pad shown at once**, side by side, not a P1/P2
  switcher ("ideally, if possible").
- **The aim for thresholds:** a simple view and a power-user view without
  over-complicating either, and **arbitrary groups of sensors**, so adjusting
  the same set doesn't mean changing many values over and over. For
  comparison, the stock config app (open source) has four double sliders
  (up, center, cardinal, corner), one per panel in its advanced mode, plus
  inner-sensor, outer-sensor and one "custom" set on top, with fixed
  priorities between overlapping sliders; the custom set lives in the app's
  settings, not on the pad.
- **DECIDED: groups are saved selections, not owners of values.** Values stay
  per sensor, as the master stores them. A group is a named set of sensors;
  choosing it selects them, and one press/release double slider edits them
  all. Where they differ the slider shows the spread: dragging sets them all
  to one value, and nudge buttons move them all while keeping their
  differences. No priorities, nothing on the PC that can disagree with the
  pad, and groups may overlap. Rejected: groups that own values with a
  priority order (stock's model), because arbitrary groups would need a
  user-ordered priority, the UI would have to explain why a slider didn't
  move a sensor, and group values held on the PC could disagree with the
  pad's (after a console edit, or on another computer).
  - **Simple view:** a short list of built-in groups (All, Up, Center,
    Cardinals, Corners), each with its own slider. **Power view:** the 3×3
    grids, sensors selected by click and shift-click or by shortcut ("every
    S sensor", inner, outer), and any selection saved as a named group.
    Unpopulated sensors are skipped.
- **DECIDED: named groups live on the PC** (the app's settings), not on the
  pad. Tempting to keep them on the pad, but pads rarely move between
  computers; at worst a user sets them up again after changing PCs. **Config
  files** cover the rest: save a pad's config with its metadata (the named
  groups included) to a file and load it back, for backup, a computer change
  or sharing with friends (`docs/PANEL_CONFIG.md` → export and import).
- **DECIDED: an edit goes to one pad**, unless the user chooses to have both
  pads share the same config.
- **DECIDED: no manual save button.** A forgotten save button means settings
  lost at the next reboot.
- **DECIDED (the user, the same night): a change applies at once without
  saving, and the save follows about a second after the last change.** The
  pad responds while a slider is dragged, and a drag costs one save instead
  of one per second. **Needs the master:** two USB commands it doesn't have,
  "apply config" (update its copy and push it to the panels, no EEPROM
  write) and "save config", the same split as its console's `S`/`F` and
  `save`. ~~Today every USB set config saves first~~ (built 2026-12-16, above). A new protocol version,
  since the SDK refuses a master on another. The pacing lives in the SDK
  (applies coalesced, then the delayed save), so deadsync gets it too; the
  results arrive as events. Unsaved changes are lost if the master loses
  power within that second. **The delayed write is built**
  (`Pad::queue_config`, 2026-10-27), and the master's apply and save commands
  (2026-12-16, above).
- ~~**DECIDED: saves work the way stock's do.**~~ Superseded by the item
  above the same night, because the pad would only catch up once a second
  while a slider moves. Kept for the reasoning: every config
  write over USB is a save (as built), and the writes are rate-limited: a
  change goes out at once, then at most one write per second, and the latest
  change always goes out in the end, so nothing is dropped. That is the stock
  SDK's behaviour (`SetConfig` keeps the wanted config; its I/O thread sends
  it no more than once a second). No firmware change. The cost: while a
  slider is dragged, the pad catches up at most once a second (the lines on
  screen move at once); each write stalls the master ~1 ms, about 1 in 440
  up to ~35 ms (the no-saves-during-gameplay rule still holds: the app writes
  only when the user edits). It needs no firmware change, which is still the
  fallback.

**macOS trap, found starting it:** hidapi's device enumeration runs the calling
thread's run loop. eframe builds the app from inside winit's event handling on
the main thread, so `Context::new()` there re-entered winit, which panicked
("tried to handle event while another event is currently being handled"). The
app creates the `Context` in `main()` before the event loop starts. The SDK's
own enumeration after that runs on its manager thread, which is safe. Anything
else built on winit needs the same care, deadsync included ("Not decided"
below).

## DeadSync integration (planned 2026-12-17, nothing built)

**The section "How deadsync is built" above is out of date** (read at
`bacdc3e37`, 2026-10-20). Upstream rewrote its history since; current
`pnn64/deadsync` main is `12e2f50`. What changed that matters here:
- **No `hidapi` crate.** DeadSync has its own `deadlib-hid` (its Windows 7
  patch of hidapi is gone), a ~99-package lockfile, and `rust-version = 1.100`.
  `rustmaniax-sdk` is absorbed into `deadsync-smx`. So the "versions match
  deadsync" table above no longer holds for `hidapi` and `rust-version`.
- **`deadsync-reflex` is the template** for a third-party pad: `start(data_dir,
  on_pad, on_sys)` emits `PadEvent::RawButton` plus `GpSystemEvent`, has
  `trigger_label`, and its own ID and button-code bases in
  `deadsync-input/src/devices.rs`.
- **`PadEvent` carries `timestamp: Instant` and `host_nanos: u64`**, and judging
  maps `captured_host_nanos` to song time
  (`deadsync-gameplay/src/judgment_input.rs`), so a pad's own stamps can feed
  judging directly. Host clock: `deadlib_platform::host_time::now_nanos()`.
- Native HID skips devices another backend owns (`native_input_host()` in
  `deadsync-shell/src/input_backend.rs`); the Kraken needs a VID/PID entry.
- The FSR editor is `deadsync-input-fsr` (`BackendKind`, `PadView`,
  `ValueCurve`); pad profiles are `padconfig.ini`.

**DECIDED 2026-12-17 (the user):**
1. **Fork first, upstream later:** branch `fc/krakenpad` in `fchorney/deadsync`
   off upstream main (created, no commits; not tracking upstream); an upstream
   PR once the USB protocol stops changing (it went 4 → 7 in two days, and the
   SDK refuses any mismatch).
2. **The SDK gets a pluggable transport:** `hidapi` becomes an optional default
   feature, `Opener` / `Link` become public, `Context::with_opener`. DeadSync
   supplies a `deadlib-hid` transport. One protocol implementation, as decided
   2026-10-20. Rejected: porting the protocol into DeadSync (a second
   implementation to keep in step) and putting `hidapi` back in DeadSync's build.
3. **v1 is native input plus pad-clock timestamps.** Configure Pads, profiles
   and lights come later.

**Order of work** (one session each; the plan file this came from was
`~/.claude/plans/ok-before-we-run-starry-zebra-*.md`):
1. **SDK:** the `hidapi` feature and public transport; a joystick interface
   (`Opener::open_joystick`, 9-button report plus sequence, `Pad::watch_input`);
   **move the Tester's clock sync into the SDK** (probe burst of 4 every 2 s,
   shortest round trip, fit over the last 60, ±500 ppm rejection) and add
   `Pad::watch_stamped_input`, which matches each report change to its edge
   (same panel and direction) and returns the edge's host time, or the report's
   with a fallback flag. The Tester switches to it. The joystick report stays
   the authoritative press state; edges only refine the time (1–5 report
   changes per run have no edge, cause unknown). The fake master gets both
   streams. **DECIDED 2026-12-17 (the user): the SDK is MIT**, which GPL-3.0
   DeadSync can use. (The config app stays GPL-3.0-only.)
   **Built 2026-12-17, checked against the fake master only (no pad, no
   hidapi joystick run yet):** `license = "MIT"` and `software/sdk/LICENSE`;
   default feature `hidapi` (off: `--no-default-features` builds with no hidapi
   at all); `krakenpad::transport` public (`Opener`, `Link`, `Bootloader`,
   `InputLink`, `ids`) and `Context::with_opener`; `Opener::open_joystick`
   (hidapi's finds the Generic Desktop / Joystick interface with the same USB
   serial); `krakenpad::ClockMap` / `EdgeWatch` / `Pad::watch_host_edges` (the
   Tester's clock sync, moved; the Tester's `Watcher` now sits on it);
   `Pad::watch_input_with(clock, Timestamps::{Report, Pad}, sink)` (and
   `watch_input`, the same on a channel) handing `InputChange { panel, down,
   at, pad_stamped }` to the sink. **In Report mode the thread that read the
   joystick report calls the sink itself**, with no matcher thread and no
   channel in between; Pad mode adds one hop to the matcher. Matching
   rules (`input.rs`, tested): an edge matches a report change of the same
   panel and direction if it is up to 100 ms before it or 2 ms after; the
   edge's time is clamped to the report's; a change waits **4 ms** for its edge
   and goes out with the report's time if none came; one panel's changes keep
   their order; the first report only sets the starting state. An optional
   `serde` feature serializes `SyncQuality`. **Not yet:** a run with a real
   pad through `watch_input`, the Tester switching to `watch_input` (it
   compares the two clocks itself, so it stays on `watch_host_edges`).
2. **`deadsync-krakenpad` crate**, modelled on `deadsync-reflex`: a
   `deadlib-hid` transport (feature `macos-shared-device`); `krakenpad` as a git
   dependency pinned by rev; `start(config, on_pad, on_sys)` makes the SDK
   `Context` on a thread of its own (the macOS winit trap above); one watcher per
   pad emits `RawButton` (id = base + player from the master's DIP, code = base
   + panel); `trigger_label` "Kraken P1 UL" … "Kraken P1 DR". Ini
   `KrakenPadInput` (next launch, like SMX) and `KrakenPadTimestamps = Report |
   Pad`, **default Report** until the Mac is measured and the unmatched changes
   are understood. Shell wiring: a `GamepadBackend` variant, the ID and code
   bases, `launch_input_backends`, the VID/PID in `native_input_host()`, the
   button labeler.
   **Built 2026-12-17 in `../deadsync` on `fc/krakenpad` (uncommitted; checks
   below were cargo tests and `cargo check` only, no run against a pad yet):**
   - `crates/deadsync-krakenpad`: `start(Config, on_pad, on_sys)` runs the SDK
     `Context` on a thread of its own, and a pad connecting starts a
     `Pad::watch_input_with(now_nanos, timestamps, sink)` whose sink builds the
     event and calls `on_pad` (so no per-pad threads); the SDK's
     `PadDisconnected` stops it; `hid.rs` is the SDK transport
     over `deadlib-hid` (the SDK is a **path** dependency with
     `default-features = false`, so hidapi isn't built; to become a git rev
     before any upstream PR). An `InputChange` becomes `PadEvent::RawButton`:
     `host_nanos` = the change's time as it is (a pad stamp in Pad mode),
     `timestamp` = that moment as an `Instant`, code = `0x4B50_0000` + panel,
     `uuid` from the USB serial, `PadId` = `KRAKENPAD_PAD_ID_BASE` (67) + the
     master's player DIP. `owns_device` makes the platform backends skip VID
     `16C0` / PID `0487` when `KrakenPadInput` is on, so there is no duplicate
     generic gamepad and no `RawAxis`. Labels "Kraken P1 UL" … "Kraken P2 DR".
   - `deadsync-input`: `KRAKENPAD_PAD_ID_BASE`, `PAD_ID_COUNT_CAP` now
     base + 4, `KRAKENPAD_BUTTON_CODE_BASE`, `GamepadBackend::KrakenPad`, and
     `install_krakenpad_default_bindings` (**L = panel 3, D = 7, U = 1,
     R = 5**; players 0 and 1 only; never overrides an existing KrakenPad
     binding; run when a pad connects, outside gameplay, so a mapping cleared
     on purpose comes back at the next connect: **a caveat, no "set up
     before" record yet**).
   - `deadsync-config`: ini keys `KrakenPadInput` (0/1, default 0) and
     `KrakenPadTimestamps` (`Report` default, or `Pad`), next launch, as
     `SmxInput` is. No options-screen entry yet.
   - Shell: `input_backend.rs` starts it, the labeler and `native_input_host`
     know it; `app/krakenpad_runtime.rs` maps on connect.
     `tests/architecture_boundaries.rs` and `layer_dependencies.rs` pass
     (275 tests), with the labeler's expected source text and the "no OS input
     backend" check extended to the new crate.
   - **Built on the dancebox** (not run) in `~/src/kp-test/` (its own copy of
     both trees, so the play checkout in `~/src/deadsync` and its config are
     untouched).
   - **Run on the real pad (master #2, dancebox, 2026-12-17):** the
     `watch` example (`cargo run --release -p deadsync-krakenpad --example
     watch -- report|pad [seconds]`) found the pad through `deadlib-hid`, handshook,
     opened the joystick interface and reported "connected: KrakenPad P2"
     (the master's DIP value is 1, which is P2). **Presses seen, 2026-12-17,
     the user stepping on it:** `report` 67 changes, all labelled right, the
     callback 0-4 us after the SDK's read; `pad` 76 changes, **0 without a pad
     stamp**, 0 edges lost, clock match 8 bursts, best round trip 354 us,
     17.8 us sd residual, +6.4 ppm; the changes were 200-1200 us old at the
     callback (mostly 250-500: USB delivery plus matching; a constant offset
     can't be told from that). A 76-change sample says nothing yet on whether
     the 1-5 edge-less changes per Tester run are gone.
   - **In DeadSync itself, 2026-12-17, the user playing P2 on the dancebox
     (isolated copy of the config in `~/src/kp-test/xdg/`, `run.sh report|pad`,
     `InputDebounceTime=0.020` as in their config):** both modes played fine
     in a song ("worked fine", the user; wrong shoes, so errors were theirs; menus
     unmapped by their choice). **`pad` mode, ~5.5 min, two songs: 2851 changes,
     0 without a pad stamp, 0 edges lost; clock match 60 bursts, residual
     24-30 us sd, drift up to +1.7 ppm, best round trip 323-346 us** (the 20 s
     log lines). No difference felt between the modes. Not shown: how the stamps
     change judging (no offsets compared), and the last ~13 s (the shell never calls
     `shutdown()`). The copy had online submission on, so scores from the
     first sessions may have gone to GrooveStats / ArrowCloud (fine, the user).
   - **DeadSync's "debounce" is not a hardware debounce** (the user's point;
     `deadsync-input/src/debounce.rs`, ITGmania parity): one window per input
     gives the minimum gap between reported edges, press or release. The first
     edge after a quiet window passes at once; an edge inside the window waits
     for it, keeping its raw timestamp, and a flip back before then removes both.
     The user's `InputDebounceTime=0.020` can therefore swallow the pad's own
     1 ms footswitch release pulse when it follows another reported edge within
     20 ms. **Not yet compared with 0.**
   - **How DeadSync takes an event (read 2026-12-17, not measured):** the
     backend thread posts it to the event loop (`UserEvent::Pad`), `map_pad`
     carries `host_nanos` through to `captured_host_nanos`, gameplay queues it
     and drains the queue in its update (`process_input_edges`), judging by the
     captured time mapped to song time. So the polling rate sets how soon the
     host sees a press; event-loop and frame timing only delay when it is
     handled, not what time it is judged at. Linux evdev blocks in `poll`, no
     fixed interval.
   - **Still to do:** run it on the pad (Test Input shows "Kraken P1 …" for all
     nine, no `RawAxis`, no second gamepad; P1 holds across a USB replug and a
     12 V cut); a song in Report mode and one in Pad mode; the Mac.
3. **Later:** Configure Pads (`BackendKind::KrakenPad`; calibrated 0–1000 on
   `ValueCurve::linear(1000)`, `baseline` = tare, press and release per sensor,
   sensor on/off, debounce; re-press and timing stay in the config app; edits
   through `queue_config`), `padconfig.ini` profiles, then lights (SMX 9×25 RGB
   frames remapped to our serpentine order as `0x08` frames; check our 100 ms
   panel timeout against SMX's 400 ms unchanged-frame cadence).

**Verify:** SDK tests with and without default features; the config app and its
Tester still work; `cargo test -p deadsync-krakenpad` (matching, a missing edge
falling back, disconnects) and DeadSync's `tests/layer_dependencies.rs`. On the
dancebox with master #2: Test Input shows "Kraken P1 …" for all nine panels,
no `RawAxis`, no duplicate generic gamepad; P1 holds across a USB replug and a
12 V cut; one song in Report mode and one in Pad mode, compared by offset sd
and fallback count. Then the same on the Mac (also the open "Pad clock" item in
`docs/STATUS.md`). Both machines are on `rustc` 1.100.1, which DeadSync needs.
(The SDK's own `rust-version` is still 1.97.)

## Not decided

- **Whether `Context::new()` should start hidapi on the SDK's manager thread**
  (raised 2026-10-27, from the macOS trap above). Then it would be safe to call
  from any thread, including inside a winit handler, and no program would need
  to know about the trap. Today it starts hidapi on the caller's thread, so that
  a failure comes back from `new()` directly; the manager thread could hand the
  result back instead. deadsync creates its input backends on threads of its
  own, which would avoid the trap anyway.

- **How the SDK and the firmware share values once they live in separate
  repos** (raised 2026-10-20; the user is unsure). Today the SDK repeats the
  config format's values and a test reads the firmware's header. Options:
  1. **Keep that**, with the header copied into the SDK's repo and the test
     run against each new firmware release.
  2. **One source file** (say, a small TOML) that generates both the C header
     and the Rust constants, in a repo both use.
  3. **Share less.** The SDK can learn most of it from the master: the config
     version is in device info, the master applies defaults (Reset config) and
     validates (Set config names the first bad channel). What is left is the
     byte layout of each config version, which never changes once released.
     That needs shared **test vectors** (bytes and their CRCs) that every
     implementation checks, the same "shared test data" planned for a C++ port
     (above). Defaults, if the SDK ever needs them, could come from a new
     command.

- ~~How the SDK takes over bus updates.~~ Built 2026-12-16 for panel apps
  ("Config app" → panel updates).
