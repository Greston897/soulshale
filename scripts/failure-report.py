#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Usage: scripts/failure-report.py <clippy-exit> <parity-exit> <cilint-exit> [<workdir>] [<game-exit>] [<others-exit>] [<codegen-exit>]
#
# Builds comment.md for the Failure diagnostics workflow: the clippy findings of
# `cargo xtask lints` and the failing parity scenarios of the soulshale-test suite from the
# logs and the nextest junit report the workflow captured into <workdir> (default .).
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path


def tail_findings(path: Path, limit: int = 120) -> list[str]:
    if not path.is_file():
        return [f"{path}: missing"]
    lines = path.read_text(errors="replace").splitlines()
    out = []
    for i, line in enumerate(lines):
        if re.match(r"^(error|warning)(\[|:)", line):
            out.extend(lines[i : i + 60])
            break
    return out[:limit] or [f"{path}: no error/warning lines"]


def parity_failures(path: Path) -> list[str]:
    if not path.is_file():
        return []
    text = re.sub(r"\x1b\[[0-9;]*m", "", path.read_text(errors="replace"))
    lines = text.splitlines()
    out = []
    for i, line in enumerate(lines):
        if "panicked at" in line:
            out.append(line)
            # The assert body below the panic line lists the failing scenarios.
            out.extend(lines[i + 1 : i + 250])
            break
    return out[:250]


def junit_failures(path: Path) -> list[str]:
    if not path.is_file():
        return []
    out = []
    try:
        tree = ET.parse(path)
    except ET.ParseError as err:
        return [f"{path}: {err}"]
    for case in tree.iter("testcase"):
        bad = [c for c in case if c.tag in ("failure", "error")]
        if bad:
            msg = (bad[0].get("message") or "").splitlines()[:4]
            out.append(f"{case.get('name')}: {' | '.join(msg)}")
    return out


def block(title: str, rows: list[str]) -> list[str]:
    return [f"### {title}", "```", *rows, "```", ""]


def main() -> int:
    clippy_exit, parity_exit = sys.argv[1], sys.argv[2]
    cilint_exit = sys.argv[3] if len(sys.argv) > 3 else "?"
    work = Path(sys.argv[4] if len(sys.argv) > 4 else ".")
    game_exit = sys.argv[5] if len(sys.argv) > 5 else None
    others_exit = sys.argv[6] if len(sys.argv) > 6 else None
    codegen_exit = sys.argv[7] if len(sys.argv) > 7 else None
    rows = ["## Failure diagnostics", ""]
    rows += block(f"Clippy (cargo xtask lints), exit {clippy_exit}", tail_findings(work / "clippy.log"))
    if (work / "cilint.log").is_file():
        rows += block(
            f"CI lint (actionlint), exit {cilint_exit}",
            (work / "cilint.log").read_text(errors="replace").splitlines()[-60:],
        )
    fails = parity_failures(work / "parity.log")
    fails += [f"junit: {r}" for r in junit_failures(work / "target/nextest/ci/junit.xml")]
    rows += block(f"Parity scenarios, exit {parity_exit}", fails or ["(none found)"])
    if (work / "game.log").is_file() or game_exit is not None:
        game_fails = [
            f"junit: {r}" for r in junit_failures(work / "target/nextest/ci/junit-game.xml")
        ]
        if not game_fails:
            game_fails = [
                l
                for l in (work / "game.log").read_text(errors="replace").splitlines()
                if "FAIL" in l or "panicked" in l or "Summary" in l
            ][-80:]
        rows += block(f"Game and world tests, exit {game_exit}", game_fails or ["(none found)"])
    if (work / "others.log").is_file() or others_exit is not None:
        others_fails = [
            f"junit: {r}" for r in junit_failures(work / "target/nextest/ci/junit-others.xml")
        ]
        if not others_fails:
            others_fails = [
                l
                for l in (work / "others.log").read_text(errors="replace").splitlines()
                if "FAIL" in l or "panicked" in l or "Summary" in l or "error" in l
            ][-120:]
        rows += block(f"All other crates tests, exit {others_exit}", others_fails or ["(none found)"])
    if (work / "codegen.log").is_file() or codegen_exit is not None:
        codegen_rows = [
            l
            for l in (work / "codegen.log").read_text(errors="replace").splitlines()
            if l.strip()
        ][-200:]
        rows += block(f"Codegen and docs checks, exit {codegen_exit}", codegen_rows or ["(none found)"])
    if (work / "microbench.log").is_file():
        rows += block(
            "Microbench A/B",
            (work / "microbench.log").read_text(errors="replace").splitlines()[-80:],
        )
    if (work / "bisect.log").is_file():
        rows += block(
            "Redstone bisect",
            (work / "bisect.log").read_text(errors="replace").splitlines()[-200:],
        )
    (work / "comment.md").write_text("\n".join(rows))
    print("\n".join(rows))
    return 0


if __name__ == "__main__":
    sys.exit(main())
