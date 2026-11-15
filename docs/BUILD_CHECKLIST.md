# Repeat-build checklist

`PANEL_BRINGUP.md` and `MASTER_BRINGUP.md` are written to **prove a design** —
the right shape for board 1, the wrong shape for boards 3 through 20. This is the
condensed version: what to do per board, and what not to do again.

**As of 2026-11-14:** all 20 panels soldered; 9 brought up in 2026-10, the
10th to 20th (all 11 of the second batch) on 2026-11-14: stages 0–2 and SWD done on all of them, stage 3 and the gameplay firmware done on all of them the same evening (nine on master #3, then the two spares). Masters #1, #2 and #3 built (five boards fabbed).

---

## Solder, flux and cleaning — every board

**Materials on hand (2026-10-01).** All are no-clean or rosin; none is water-soluble.

| | part | notes |
|---|---|---|
| Flux | MG Chemicals **8341** No Clean Flux Paste | used up |
| Flux | Chip Quik **SMD291NL** No Clean Tacky Flux | current — a gel, hard to shift with IPA |
| Paste | MG Chemicals **Sn42Bi57Ag1** low-temp, T3, no-clean | current |
| Paste | Chip Quik **Sn63/Pb37** thermally stable, T4, no-clean | in use since master #2 (2026-10-01): worked well through the printed stencil, needed more heat than SnBi, and needed no added flux |
| Wire | MG Chemicals **4884-227G** Sn63/Pb37, RA (rosin activated) core, 2.2% flux, 0.025" (0.64 mm, 23 AWG) | used for the masters and all 20 brains — **not no-clean; its residue must be cleaned off** (below) |
| Wire | MG Chemicals **4865-227G** Sn63/Pb37, **no-clean** core, 0.032" (0.81 mm), ½ lb | **chosen 2026-10-16 for the carriers onward, and the recommended wire for this build** |

**Recommended wire: no-clean Sn63/Pb37, about 0.8 mm.** 63/37 keeps every
board on one alloy family (see the bismuth rule below), and it's eutectic, so
there's no pasty stage while a joint cools. Choose no-clean over RA because the
carriers carry `SW201`/`SW202`, which can't be washed. RA residue has to come off,
and no-clean residue can stay once it has been fully heated. 0.8 mm suits the
Micro-Fit pins and the screw terminal's 1.30 mm holes. Lead-free SAC adds heat and
gains nothing here. **Never use SnBi wire for through-hole** (mixing rule below).
Mixing RA and no-clean wire on one board is fine, since the alloy is the same;
just clean the RA joints.

- ⛔ **Never mix the bismuth paste and leaded solder on one joint.** Sn–Pb–Bi
  forms a ~96 °C eutectic, and the joint ends up brittle. Keep each board on one
  alloy family. To rework a SnBi joint, add SnBi or wick it clean first; never
  touch it up with the leaded wire. Switch pastes between boards, never partway
  through one. This matters most on the master, which is reflowed with paste
  *and* has its through-hole hand-soldered.
- **The wire's flux is the one residue that must come off.** MG classes the
  4880–4888 core as **J-STD-004B ROM1**: rosin, *moderate* activity, **0.5–2.0 %
  halides**, and silver-chromate result "Detection" (halides present). MG's own
  no-clean Sn63/Pb37 wire (4860–4865) is REL0 with <0.05 %. The datasheet still
  calls the residue "non-corrosive and non-conductive" (corrosion test pass, SIR
  >1×10⁹ Ω), but MG's own solder-wire catalogue lists **Cleaning: Required** for
  this series and "No-clean" for the others. So "leave it" in the bullet below
  applies only to no-clean flux. Every joint made with this wire gets cleaned.
  MG doesn't name a solvent for it in either document. IPA dissolves rosin.
  Sources, read 2026-10-01: `mgchemicals.com/downloads/tds/tds-4880-4888.pdf`
  (Ver. 4.0, 2025-09-30) and `…/category-data-sheets/CDS-Solder Wires.pdf`
  (Ver. 1.1, 2023-02-14).
- **Distilled water does nothing here.** It removes water-soluble (OA) flux only.
  On no-clean residue a partial wetting can leave white residue.
- **Use less flux.** No-clean flux is only benign where heat activated it. Flux
  that spread past the joint and never got hot stays tacky and partly active, and
  that's most of the sticky film.
- **Through-hole: rosin-core wire only, no added flux.** An iron heats the joint
  alone. SMD291NL spread around the pad, wicked down the barrel or tucked under a
  connector body never reaches activation temperature, so it stays raw gel. IPA
  can't reach it there, and it keeps seeping back out however much is used.
  Found on the first panels (2026-10-01): hot-air rework residue came off easily,
  but the through-hole joints stayed sticky. **SMD291NL is for hot air and
  reflow only.**
- **No-clean flux: either clean it completely or leave it.** Fully heated
  no-clean residue is made to stay on the board. (This doesn't apply to the RA
  wire. See above.) A half-dissolved smear is worse than either.
- **Cleaning method:** scrub, then flush with *fresh* solvent while it's still
  wet and wick it off into a lint-free wipe. Repeat 2–3×. Dirty solvent that
  evaporates on the board is what leaves the film. IPA handles the rosin wire;
  SMD291NL needs a real flux remover. Test any remover on a spare board's LED
  first.
- **Clean locally around your own joints only.** JLC already washed the panels.
  Keep liquid away from `SW201`, `SW202`, `SW301` (Omron: "Washing: Not
  possible"), `J305` and the `J301`–`J304` sockets. On the master, the same goes
  for `SW1`.
- **Melamine foam is fine on joints and mask, but never on the WS2815 lenses.**
  It's an abrasive and will scuff the encapsulant. It also crumbles, so finish
  with a flush.

---

## ⛔ First-board-only — do NOT repeat

These were one-time questions about the *design*, and they are closed. Repeating
them costs bench time and risks "re-opening" settled decisions.

- **`TP306` (35 mV)**: answered whether the RP2040's internal pull-down parks
  the THVD1450 in receive. It does. Closed, and it dropped a rev-2 candidate.
  ⚠ **`TP302` (+5VDC, expect ~5.25 V), `TP301` (+3.3VDC) and `TP303` (`RUN`,
  3.3 V) are per-board checks**, not first-board-only
  (`docs/PANEL_BRINGUP.md` → "Stage 0"): meter them on every brain, USB
  powered. (Corrected 2026-11-14: this line used to list them as closed.)
- **The `p` pull-strength probe.** Answered; the rule stands.
- **`ADC_DUMMY_READ = 0`.** Confirmed on hardware; keeps the full sample rate.
- **Master `r`** (nine INT pins on one GPIO port, register `0x42000008`).
  A property of the chip, not of your soldering.

---

## Per panel

### 1. Hand-solder — 20 connectors, all through-hole

JLC placed every SMD part including the 25 WS2815s. Nothing here needs hot air.

**Carrier (15):** `J201` `J202` `J203` `J206` JST-PH ×4 · `J204` `J207`
Micro-Fit 3 ×2 · `J205` `J208` Micro-Fit 2 ×2 · `J209` SWD 1×3 · `J210`–`J213`
1×8 pin headers ×4 · `J214` screw terminal · `SW201` ID DIP · `SW202` termination

**Brain (5):** `J301`–`J304` 1×8 sockets ×4 · `J305` USB-C

⚠ The 30 test points are bare probe holes — nothing to fit.
⚠ `J305`'s contact holes sit at 0.45 mm edge-to-edge, zero margin. Don't bridge.

### 2. Flash

```
picotool reboot -f -u && sleep 3     # skip on a blank board
picotool load firmware/panel/c/bootloader/build/panel_boot_usb.uf2   # stage 0 + bootloader slot A
picotool load firmware/panel/c/bringup/build/panel_bringup.uf2
picotool reboot
```

⚠ `panel_boot_usb.uf2` replaced `panel_bootloader.uf2` on 2026-10-20 and has
not been loaded over USB yet (the nine built panels were migrated over the
bus). **First new board: do the bootloader checks V1–V4 while it is on USB**
(`docs/FIELD_UPDATE.md` → "Validation" → "Still to do"). V1 is this step;
check that `'Q'` reports the bootloader tag printed by the bootloader build.

**Bootloader first, as of 2026-10-18.** The bring-up image now links at
`0x10008000` behind the panel bootloader, so it can be updated over the bus
afterwards (`docs/FIELD_UPDATE.md`). On its own it does not boot.

Blank boards enter BOOTSEL on their own. Already-flashed boards get there with
`reboot -f -u`, or `B` from the firmware. **The button is never needed**, and
once the bootloader is on, further updates go over the bus. ⚠ **No `-f` on the
loads and no `-x` on the app.** `load -f` on the bootloader can leave a board
reachable only by button or SWD; `docs/FIELD_UPDATE.md` → "Getting a panel onto
it" explains why.

⚠ Panel builds need the toolchain override until the Homebrew formula is removed:
`-DPICO_TOOLCHAIN_PATH=/Applications/ArmGNUToolchain/15.2.rel1/arm-none-eabi`

### 3. Bench — brain alone on USB

| | pass condition |
|---|---|
| `v` | banner prints; **record the RP2040 unique ID — this is the board's name** |
| `w` | JEDEC `EF 40 16`, write/verify PASS **and** the 4 MB alias check PASS |
| `s` | sysclk 125 MHz, all five internal pull-ups good, 4 ADC channels uniform |

### 4. Bench — carrier mated, 12 V on, USB kept

⚠ **Connect USB *before* 12 V.** The brain back-drives its own VBUS to 2.78 V, so
a USB-C host refuses to attach to an already-powered panel. Rev 1 needs no rework
— just the ordering.

| | pass condition |
|---|---|
| `s` | 12 V present; `TERM_SENSE` tracks `SW202` |
| `d` | DIP reads the ID you set — **closed = 0, so ID 0 is all four switches ON** |
| `f` | four channels, resting ~94–98, each FSR moves its own edge only |
| `i` | INT toggles: bare meter on the 8 s dwell phase (never the 1 Hz train) reads some mV released and 0 V asserted. **Connectivity only, no pull-up** (DECIDED 2026-11-14, below) |
| `l` | all 25 LEDs light |
| | pull USB: rail holds via `U304` |

> **DECIDED 2026-11-14 (the user): the `i` check at bring-up uses a bare meter
> and nothing else, no 3.3 V pull-up tacked on**, because it costs more than it
> gives. A bare meter can't tell released (hi-Z) from asserted by level, only
> floating mV from a driven 0 V, so it proves the GPIO22-to-connector path and
> that the pin toggles. The released level against a real pull-up (the master's
> 10 k) is proven at stage 3, on the bus. Precedent: board 2 skipped `i` and
> proved INT with master #2. The full test (and why a bare reading proves
> little) is `docs/PANEL_BRINGUP.md` → "INT".

⚠ **Run once on 12 V only**, or `U303` ships untested — VBUS at 5.25 V outranks
the AMS1117 so the mux otherwise never selects it.

### 5. Bench — on the bus

Bus mode starts by itself once 12 V is present and the DIP reads 0–8 (`R` toggles it by hand). Then from the master: heartbeat shows replies, `I`
passes for this panel's ID, `S <id> 500 400` acks. `T` on the panel should read
**0 CRC errors, 0 overruns, 0 uart errors**.

⚠ Give every panel a **unique** ID 0–8. Two on one address collide, and the
master's health check calls it out by name.

### 6. SWD

Run `tools/swd_check.py` with the debugprobe Pico on `J209` (wiring in
`docs/PANEL_BRINGUP.md` → "SWD — `J209`"). Pass: DPIDR `0x0bc12477`, both
cores examine, CHIP_ID `0x20002927`. The SWD-only erase-and-recover test was
run once, on `462D`, and is not repeated.

### 7. Gameplay firmware

On the bus with the rest of the pad, from the master:

```
python3 tools/panel_update.py firmware/panel/c/build/panel_firmware.bin
```

A board whose app was loaded over USB has no app CRC on record, so the tool
re-installs it even without `--force`. That is expected.

### 8. Record

Append to `docs/BRINGUP_LOG.md`, keyed by the RP2040 unique ID: JEDEC, `w`, DIP,
FSR mapping and resting values, LED count, bus counters. One summary row + a
detail section. With 20 boards, "which one had the odd channel" gets asked later.

Tag the board physically with the **last 4 hex characters** of the RP2040 ID
(the IDs in this batch share their first 10 characters): a sticker on the brain's B side,
which stays visible when mated, and the same tag on its carrier.

---

## Per master

1. **Solder headers onto a fresh Teensy** — the reason board 1 uses the
   ex-prototype module. Two 1×14 rows only.
2. **Paste and reflow both sides.** The board is double-sided: 46 parts on the
   front, and `D1`–`D9` + `C3`–`C11` (the whole INT protection block) on the
   back. Stencils and a support jig: `hardware/master-pcb/stencil/`.
3. **Hand-solder the through-hole**: `J1` Micro-Fit 3, `J2` screw terminal,
   `J3`–`J11` JST XH ×9, two 1×14 Teensy sockets, `RN1`, `SW1`.
4. ⚠ **Leave `R1`/`R2` empty** — DNP, never ordered. The stencil already omits
   their apertures.
5. ⚠ **Do not cut the Teensy's VUSB↔VIN bridge.** The board taps VIN; cutting it
   kills `U3`'s 5 V rail with no other symptom.
6. **Bench:** `N` (all nine external pull-ups — the test `n` cannot do), `n`
   (all HIGH), `D`, `U` (`R4` present; `TP10` follows `TP9` — this is what caught
   bridged pins on `U3`), `u` with a scope. ⚠ **`U` was removed from the master
   firmware 2026-10-22**: restore it from commit `eab0e15` for the bring-up
   (`docs/MASTER_BRINGUP.md` → "`U`").

---

## Per pad — harness

Both pads' harnesses were built by 2026-10-12. For a rebuild or a repair: ~29
cables per pad, 9 RS-485 (1 × 60 cm + 8 × 45 cm), 9 power, 9 INT home-runs, 1
underglow pigtail, 1 master GND tie.

- ⚠ **Pull-test every crimp.** The RVSP reel is 24 AWG despite its marking and
  sits at the bottom edge of Molex `430300001`'s 20–24 AWG window — it passes,
  but barely. Sourcing genuine 22 AWG before a full harness build is the cheap
  insurance.
- ⚠ **Slide heat-shrink on before crimping.** Labels are the only marking scheme;
  after termination the only retrofit is tape, which is rejected.
- ⚠ **Shield goes to Micro-Fit pin 3 on RS-485 only** — braid gathered to a
  pigtail, a 22 AWG lead soldered on, joint heat-shrunk, *that* lead crimped.
  Never tin the part inside the crimp barrel. INT shields are trimmed and
  heat-shrunk at both ends, never bonded to the INT ground.
- Ferrules: 0.34 mm² for the `J214` INT conductors, 0.5 mm² for master `J2`
  (`hardware/harness/PARTS.md`). Enough on hand (recounted 2026-10-07).
