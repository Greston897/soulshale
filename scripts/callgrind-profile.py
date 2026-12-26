#!/usr/bin/env python3
"""Per-function instruction counts of the tick scenes (callgrind self cost).

Reads pairs of `callgrind_annotate --inclusive=no --threshold=100` outputs of one scene, run
with `MICROBENCH_SMOKE_ITERS=N` and `MICROBENCH_SMOKE_ITERS=2N` ticks, and prints the cost of
N iterations per function: the difference of the two runs, so the world setup drops out.

usage: callgrind-profile.py [--top N] [--iters K] [--title TEXT] <scene>=<annotate-n.txt>,<annotate-2n.txt>...

Each row is self instructions per tick (delta / (N)) and the share of the scene's total.
Function names are taken as printed by callgrind_annotate, without the source file, so the
tables of two checkouts compare line by line.
"""

import argparse
import re
import sys

COUNT = re.compile(r"^([\d,]+)\s+\(\s*[\d.]+%\)\s+(.*)$")
FILE_SUFFIX = re.compile(r"\s+\[[^]]*\]\s*$")


def clean(name):
    """The function of a callgrind_annotate row: without `[0x...]` and the file prefix."""
    name = FILE_SUFFIX.sub("", name.strip())
    if name.startswith("(") and ")" in name:
        # The inclusive share comes first when it is shown.
        name = name.split(")", 1)[1].strip()
    # `file.rs: function`: the function is after the first colon (the xtask does the same).
    if ": " in name:
        name = name.split(": ", 1)[1].strip()
    return name.strip()


def parse(path):
    """Self instructions per function from one callgrind_annotate output."""
    costs = {}
    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            match = COUNT.match(line.strip())
            if not match:
                continue
            name = clean(match.group(2))
            if name.startswith("PROGRAM TOTALS") or not name:
                continue
            costs[name] = costs.get(name, 0) + int(match.group(1).replace(",", ""))
    return costs


def group(n):
    digits = str(abs(int(n)))
    out = []
    for i, c in enumerate(digits):
        if i and (len(digits) - i) % 3 == 0:
            out.append(",")
        out.append(c)
    return ("-" if n < 0 else "") + "".join(out)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--top", type=int, default=30)
    ap.add_argument(
        "--iters",
        type=int,
        default=20,
        help="ticks the difference of the two runs covers (2N - N)",
    )
    ap.add_argument("--title", default="Tick profile (callgrind self cost per tick)")
    ap.add_argument("pairs", nargs="+", metavar="scene=n1.txt,n2.txt")
    args = ap.parse_args()

    print(f"## {args.title}")
    print()
    for pair in args.pairs:
        try:
            scene, files = pair.split("=", 1)
            first, second = files.split(",", 1)
        except ValueError:
            print(f"bad pair: {pair}", file=sys.stderr)
            continue
        low, high = parse(first), parse(second)
        names = set(low) | set(high)
        delta = {n: high.get(n, 0) - low.get(n, 0) for n in names}
        total = sum(v for v in delta.values() if v > 0)
        print(f"### {scene}")
        print()
        print(f"positive self instructions per tick: {group(total / args.iters)}")
        print()
        print("| instructions/tick | share | function |")
        print("|---:|---:|---|")
        ranked = sorted(delta.items(), key=lambda kv: kv[1], reverse=True)
        for name, value in ranked[: args.top]:
            if value <= 0:
                break
            share = (100.0 * value / total) if total else 0.0
            print(f"| {group(value / args.iters)} | {share:.1f} % | `{name}` |")
        print()


if __name__ == "__main__":
    main()
