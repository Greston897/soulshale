#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Summary of interleaved live-server MSPT A/B rounds (scripts/mspt-ab.sh).

usage: mspt-summary.py <out-dir> <rounds>

Reads <out-dir>/base-r<k>-report.txt and <out-dir>/candidate-r<k>-report.txt for k = 1..rounds
(the profile reports of `soulshale profile`). Every row present in both sides of a round gets
its paired difference (candidate against base, in percent of base). A single live run is noisy
(the machine drifts, the bots move at random, each run builds a fresh world), so a row is only
called a change when the sign of its difference agrees in every round, its median is at least
10 % and 0.01 ms, and the median difference is larger than the spread of the base itself across
the rounds (the base or the candidate run to run is the noise of that row) and be present in
every round; anything else is printed as noise. The totals of the top-level phases
are summarised the same way.
"""

import re
import statistics
import sys
from pathlib import Path

ROW = re.compile(r"^\s*([0-9.]+) ms/tick\s+[0-9.]+ %\s+\S+\s+(.*\S)\s*$")
TOP_LEVEL = re.compile(r"^(overworld|the_nether|the_end|server): ")
ISOLATION = re.compile(
    r"^Mob ticks by neighbours .*?: (\d+) ticks, (\d+) alone \([0-9.]+ %\), "
    r"(\d+) with a player within 16 blocks \([0-9.]+ %\), (\d+) with another entity .*$"
)
MIN_PERCENT = 10.0
MIN_MS = 0.01


def load(path):
    """Rows of one report: name -> ms per tick, in report order (first appearance)."""
    rows, order = {}, []
    for line in Path(path).read_text(encoding="utf-8", errors="replace").splitlines():
        m = ROW.match(line)
        if not m:
            continue
        name = m.group(2)
        if name not in rows:
            order.append(name)
        rows[name] = float(m.group(1))
    return rows, order


def isolation(path):
    """The mob-tick neighbour counts of one report (ticks, alone, near player, near entity), or
    None when the report has no such line (a build from before step 1 of the parallel tick)."""
    for line in Path(path).read_text(encoding="utf-8", errors="replace").splitlines():
        m = ISOLATION.match(line.strip())
        if m:
            return tuple(int(g) for g in m.groups())
    return None


def isolation_text(out, rounds):
    """One line per side: the mob ticks summed over the rounds, and the share of each group."""
    lines = []
    for side in ("base", "candidate"):
        counts = [isolation(out / f"{side}-r{k}-report.txt") for k in range(1, rounds + 1)]
        counts = [c for c in counts if c is not None]
        if not counts:
            continue
        ticks, alone, near_player, near_entity = (sum(c[i] for c in counts) for i in range(4))
        if ticks == 0:
            continue

        def share(n):
            return f"{n * 100.0 / ticks:.1f} %"

        lines.append(f"{side}: {ticks} mob ticks in {len(counts)} rounds: alone {share(alone)}, "
                     f"player within 16 blocks {share(near_player)}, "
                     f"another entity {share(near_entity)}")
    if not lines:
        return ""
    return "Mob ticks by neighbours (all rounds; the three groups are disjoint and add up to the ticks):\n" + "\n".join(lines)


def spread_percent(values):
    """The spread of one side across the rounds, in percent of its median."""
    med = statistics.median(values)
    return (max(values) - min(values)) / med * 100.0 if med > 0 else 0.0


def verdict(base_values, cand_values, deltas, rounds):
    """'change' only when the row is in every round, the sign agrees in every round, and the
    size clears the spread of either side across the rounds; otherwise 'noise'."""
    if not deltas or len(deltas) < rounds:
        return "noise"
    med_pct = statistics.median(deltas)
    med_ms = statistics.median(c - b for b, c in zip(base_values, cand_values))
    spread = max(spread_percent(base_values), spread_percent(cand_values))
    same_sign = all(d > 0 for d in deltas) or all(d < 0 for d in deltas)
    threshold = max(MIN_PERCENT, spread)
    if not same_sign or abs(med_pct) < threshold or abs(med_ms) < MIN_MS:
        return "noise"
    return "slower" if med_pct > 0 else "faster"


def main():
    out, rounds = Path(sys.argv[1]), int(sys.argv[2])
    pairs = []
    for k in range(1, rounds + 1):
        base_path = out / f"base-r{k}-report.txt"
        cand_path = out / f"candidate-r{k}-report.txt"
        if base_path.exists() and cand_path.exists():
            pairs.append((load(base_path), load(cand_path)))
    if not pairs:
        print("no paired rounds found")
        return 1

    # Rows of either side: a row only the candidate has (a new phase) is shown too, with its
    # value and no base.
    order = []
    seen = set()
    for (base_rows, base_order), (cand_rows, cand_order) in pairs:
        for name in list(base_order) + list(cand_order):
            if name not in seen:
                seen.add(name)
                order.append(name)

    print(f"Paired rounds: {len(pairs)}. Change = same sign in every round, median >= "
          f"{MIN_PERCENT:.0f} % and >= {MIN_MS} ms; otherwise noise.\n")
    print("| Row | base median ms | candidate median ms | median delta | per-round delta % | verdict |")
    print("|---|---:|---:|---:|---|---|")
    totals_base, totals_cand = [], []
    for name in order:
        base_values, cand_values, deltas = [], [], []
        for (base_rows, _), (cand_rows, _) in pairs:
            if name in base_rows and name in cand_rows:
                b, c = base_rows[name], cand_rows[name]
                base_values.append(b)
                cand_values.append(c)
                if b > 0:
                    deltas.append((c - b) / b * 100.0)
            elif name in cand_rows:
                cand_values.append(cand_rows[name])
            elif name in base_rows:
                base_values.append(base_rows[name])
        if not base_values and not cand_values:
            continue
        med_b = f"{statistics.median(base_values):.3f}" if base_values else "–"
        med_c = f"{statistics.median(cand_values):.3f}" if cand_values else "–"
        med_pct = statistics.median(deltas) if deltas else float("nan")
        per_round = ", ".join(f"{d:+.0f}" for d in deltas) or "–"
        pct_text = f"{med_pct:+.1f} %" if deltas else "–"
        result = (verdict(base_values, cand_values, deltas, len(pairs))
                  if base_values and cand_values else "new (candidate only)"
                  if cand_values else "gone (base only)")
        print(f"| {name} | {med_b} | {med_c} | {pct_text} | {per_round} | {result} |")

    # Totals: the sum of the top-level phase rows per round (the MSPT the phases make up).
    for (base_rows, base_order), (cand_rows, _) in pairs:
        totals_base.append(sum(v for n, v in base_rows.items() if TOP_LEVEL.match(n)
                               and "not in tick time" not in n and "(of which)" not in n))
        totals_cand.append(sum(v for n, v in cand_rows.items() if TOP_LEVEL.match(n)
                               and "not in tick time" not in n and "(of which)" not in n))
    if totals_base:
        deltas = [(c - b) / b * 100.0 for b, c in zip(totals_base, totals_cand) if b > 0]
        print(f"\nTotal of the top-level phases per round (ms): base "
              f"{', '.join(f'{v:.3f}' for v in totals_base)}; candidate "
              f"{', '.join(f'{v:.3f}' for v in totals_cand)}.")
        if deltas:
            print(f"Median total delta: {statistics.median(deltas):+.1f} % "
                  f"(per round: {', '.join(f'{d:+.1f}' for d in deltas)}).")
    text = isolation_text(out, rounds)
    if text:
        print(f"\n{text}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
