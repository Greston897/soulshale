//! scripts/nightly-status.sh: heavy nightly step signals and replay failures.

use std::io::Write;
use std::process::{Command, Stdio};

fn report(mode: &str, input: &str, exit_code: i32) -> String {
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/nightly-status.sh");
    let mut child = Command::new("bash")
        .arg(script)
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("bash runs");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write");
    let out = child.wait_with_output().expect("bash ends");
    assert_eq!(out.status.code(), Some(exit_code), "{out:?}");
    String::from_utf8(out.stdout).expect("utf-8")
}

/// Only rows of the step table count: the tables of the reports appended below it (round trip
/// pairs, provenance runs, parity worlds, ...) have rows of the same shape that are no steps.
#[test]
fn only_the_step_table_names_steps() {
    let summary = "\
/var/lib/soulshale-nightly/20261212-2330-4959765 1765600000 inactive success
Nightly heavy tests of dev 4959765ed042, started 2026-12-12 23:30 UTC

| step | result | minutes |
|---|---|---|
| build | ok | 8 |
| parity-worlds | FAILED (1) | 36 |
| roundtrip | FAILED (1) | 17 |
| weak-hardware | time limit (35 min) | 35 |
| parity-fuzz | skipped (no time left) | 0 |

## provenance: new common runs
| file | lines | source | source file | lines | tokens | accepted | anchor |
|---|---|---|---|---|---|---|---|

## worldgen sweep
| area | chunks | identical | blocks differ |
|---|---|---|---|
| amplified seed 1 chunks -8,-8 +16 | 256 | 256 | 0 |

## parity worlds
| scenario | ticks | result |
|---|---|---|
| mchess | datapacks | not started |
| bamboo_8x8x8 | 1200 | diverges at tick 1 (day 1, +1) |

## world round trips
| pair | what | differences | in baseline | allowed | new |
|---|---|---|---|---|---|
| v0-x1 | Soulshale loads a Vanilla world | 4 | 0 | 0 | 4 |
| world | group | count |
| scenario | ticks | result |
| area | chunk snapshots | x |

Finished 2026-12-13 04:10 UTC
";
    assert_eq!(
        report("--heavy-steps", summary, 0),
        "parity-worlds: FAILED (1)\nroundtrip: FAILED (1)\nweak-hardware: time limit (35 min)\n\
         parity-fuzz: skipped (no time left)\n"
    );
}

/// A summary whose steps are all ok names none.
#[test]
fn green_summary_names_no_step() {
    let summary =
        "| step | result | minutes |\n|---|---|---|\n| build | ok | 8 |\n\n| pair | what |\n";
    assert_eq!(report("--heavy-steps", summary, 0), "");
}

#[test]
fn replay_exceptions_match_only_the_recorded_failure() {
    let stray = "30100/2026-12-05_21-51-53";
    let movement = "not compared, the replay strays: p0 does not follow its recorded moves from tick 551 on: 20 moves";
    let timeout = "30001/2026-11-27_21-55-04";
    let legacy = "replay aborted twice (killed or out of memory)";
    let stalled = "replay aborted twice without getting further (killed or out of memory)";
    let known = format!("FAIL {stray} {movement}\nFAIL {timeout} {legacy}\n");
    assert!(report("--replays", &known, 0).starts_with("ok    replays"));

    let failures = [
        format!("{} {movement}", stray.replace("30100/", "30001/")),
        format!("{} {movement}", stray.replace("30100/", "30100/world/")),
        format!("{stray} {}", movement.replace("p0", "p1")),
        format!("{stray} {}", movement.replace("551", "552")),
        format!("{stray} {legacy}"),
        format!("{timeout} {stalled}"),
        format!("{} {legacy}", timeout.replace("30001/", "30100/")),
        format!("{timeout} {movement}"),
    ];
    let mixed = format!("{known}FAIL {}\n", failures.join("\nFAIL "));
    let out = report("--replays", &mixed, 1);
    for failure in failures {
        let (session, verdict) = failure.split_once(' ').expect("session and verdict");
        assert!(
            out.lines().any(
                |line| line.starts_with(&format!("RED   replays: {verdict}:"))
                    && line.split_whitespace().any(|word| word == session)
            ),
            "{failure}: {out}"
        );
    }
}
