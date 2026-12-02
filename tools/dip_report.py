#!/usr/bin/env python3
"""How far held steps sag, from a master console log with `tr` on.

Reads a log of the master's console (a capture of the debug UART or of the
USB console; a leading host timestamp on each line is fine) holding:
  PRESS   panel N @ <us> us / RELEASE panel N @ <us> us   (INT edges)
  f <panel> <us> <raw x4> <mask> <floor|->                 (`tr`, every reply)
  heartbeat rows with tare=a,b,c,d                         (optional)

The floor in each `f` line is the lowest panel peak (the highest active
channel, raw counts above tare) the panel saw while INT showed it pressed,
over the ~9 ms since its previous reply (docs/RS485_PROTOCOL.md -> 'f').
Converted here to calibrated units (0-1000) with the panel's mean tare, so it
reads against the press/release thresholds.

Two questions for a release threshold:
  1. Held steps: how often a hold sags below a given level and comes back
     without releasing. Those dips are what a lower release would still ride
     through; the levels show how much room there is.
  2. Re-presses: for every release followed by a press on the same panel
     within --gap ms, the lowest floor in the --before ms up to the release.
     A bottom just under the release threshold means a little more hysteresis
     would have held the step; a deep bottom means the foot really lifted.

Usage: python3 tools/dip_report.py LOG [--panels 1,3,4,5,7] [--gap 30]
       [--before 15] [--from T0 --to T1]   (host timestamps, if the log has them)
"""

import argparse
import bisect
import collections
import re
import sys

NAMES = {0: "UL", 1: "U", 2: "UR", 3: "L", 4: "C", 5: "R", 6: "DL", 7: "D", 8: "DR"}
LEVELS = (950, 905, 850, 800, 700, 500, 200)   # calibrated

RE_EDGE = re.compile(r"(?:^|\s)(PRESS|RELEASE) +panel (\d) @ (\d+) us")
RE_F = re.compile(r"(?:^|\s)f (\d) (\d+) (\d+) (\d+) (\d+) (\d+) (\d+) (\d+|-)\s*$")
RE_TARE = re.compile(r"\sid (\d)\s.*tare=(\d+),(\d+),(\d+),(\d+)")
RE_HOST_T = re.compile(r"^(\d+\.\d+)\s")


class Unwrap:
    """The master's micros() wraps every 71.6 min; one clock for the whole log."""

    def __init__(self):
        self.off = 0
        self.last = None

    def __call__(self, us):
        if self.last is not None and us + self.off < self.last - 2**31:
            self.off += 2**32
        self.last = us + self.off
        return self.last


def cal(floor, tare):
    return max(0, floor) * 1000 / (4095 - tare)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("log")
    ap.add_argument("--panels", default="1,3,4,5,7")
    ap.add_argument("--gap", type=float, default=30.0, help="re-press within this many ms (default 30)")
    ap.add_argument("--before", type=float, default=15.0, help="look this many ms before the release (default 15)")
    ap.add_argument("--release-ms", type=float, default=10.0, help="the panels' release debounce (default 10)")
    ap.add_argument("--from", dest="t0", type=float)
    ap.add_argument("--to", dest="t1", type=float)
    a = ap.parse_args()
    panels = {int(p) for p in a.panels.split(",")}

    clock = Unwrap()
    tare = collections.defaultdict(lambda: 100.0)
    edges = collections.defaultdict(list)    # panel -> [(us, pressed)]
    replies = collections.defaultdict(list)  # panel -> [(us, floor_cal or None)]
    n_f = 0
    with open(a.log, "rb") as fh:
        for raw in fh:
            if len(raw) > 200:   # the SMX build's command log; nothing here is that long
                continue
            line = raw.decode("latin1").rstrip("\r\n")
            m = RE_HOST_T.match(line)
            if m and ((a.t0 and float(m[1]) < a.t0) or (a.t1 and float(m[1]) >= a.t1)):
                continue
            m = RE_TARE.search(line)
            if m:
                tare[int(m[1])] = sum(int(m[i]) for i in range(2, 6)) / 4
                continue
            m = RE_EDGE.search(line)
            if m:
                p = int(m[2])
                if p in panels:
                    edges[p].append((clock(int(m[3])), m[1] == "PRESS"))
                else:
                    clock(int(m[3]))
                continue
            m = RE_F.search(line)
            if m:
                p, us = int(m[1]), clock(int(m[2]))
                n_f += 1
                if p in panels:
                    fl = None if m[8] == "-" else cal(int(m[8]), tare[p])
                    replies[p].append((us, fl))
    if not n_f:
        sys.exit("no `f` lines: was `tr` on? (send `tr` to the master console)")

    print(f"{n_f} replies; levels in calibrated units, thresholds today 930 press / 905 release\n")
    for p in sorted(panels):
        rs, es = replies[p], edges[p]
        if not rs:
            continue
        # A reply near a release saw the step on its way out (INT stays on for
        # the release debounce after the drop), not a dip the step held
        # through: split those off.
        rel_t = [t for t, d in es if not d]
        def near_release(t):
            i = bisect.bisect_left(rel_t, t - a.release_ms * 1000)
            return i < len(rel_t) and rel_t[i] <= t + 2 * a.release_ms * 1000
        held = [fl for t, fl in rs if fl is not None and not near_release(t)]
        outgoing = [fl for t, fl in rs if fl is not None and near_release(t)]
        print(f"{NAMES[p]} (panel {p}): {len(rs)} replies, {len(held) + len(outgoing)} while pressed, "
              f"{sum(1 for _, d in es if d)} presses")
        for label, vals in (("held through (no release near)", held), ("around a release", outgoing)):
            if vals:
                line = "  ".join(f"<{lv} {sum(f < lv for f in vals)}" for lv in LEVELS)
                print(f"  {label:31} {len(vals):5}  {line}  lowest {min(vals):.0f}")

        # Re-presses: release then press within --gap ms.
        bottoms = []
        times = [t for t, _ in rs]
        for (t_r, d_r), (t_p, d_p) in zip(es, es[1:]):
            if d_r or not d_p or (t_p - t_r) / 1000 >= a.gap:
                continue
            lo = bisect.bisect_left(times, t_r - a.before * 1000)
            hi = bisect.bisect_right(times, t_r + 10_000)   # the reply after the release covers its last ms
            fl = [rs[i][1] for i in range(lo, hi) if rs[i][1] is not None]
            bottoms.append(((t_p - t_r) / 1000, min(fl) if fl else None))
        if bottoms:
            seen = [b for _, b in bottoms if b is not None]
            print(f"  re-presses within {a.gap:g} ms: {len(bottoms)}; lowest floor in the "
                  f"{a.before:g} ms before release: " +
                  ("  ".join(f"<{lv} {sum(b < lv for b in seen)}" for lv in LEVELS) if seen else "none seen") +
                  f"  (no floor in range: {len(bottoms) - len(seen)})")
            for g, b in sorted(bottoms):
                print(f"    gap {g:5.1f} ms  bottom {'-' if b is None else f'{b:4.0f}'}")
        print()


if __name__ == "__main__":
    main()
