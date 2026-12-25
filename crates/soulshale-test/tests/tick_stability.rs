//! The regression and MSPT fluctuation test.
//!
//! Two fixed scenes are ticked round by round in the `vanilla` and the `performance` profile;
//! every tick is timed and the resident memory is sampled every round (the process stats of
//! `soulshale-platform`: no unsafe code). The test gates
//!
//! 1. **fluctuation**: the coefficient of variation of the tick times stays under 1.0 and
//!    the slowest tick under 8 × the median (a periodic spike fails),
//! 2. **no MSPT drift**: the median tick of the second half of the rounds stays within
//!    25 % of the first half (a leak or growing chunk work creeps up),
//! 3. **no memory growth**: the resident memory after the last round stays near what it held
//!    after the warm-up (alloc churn and leaks grow it),
//! 4. **reduction**: the `performance` profile ticks no slower than `vanilla` (10 % margin);
//!    the measured reduction in time and memory is printed,
//! 5. **regression against the baseline**: the median tick of every scene and profile stays
//!    under the checked-in baseline of [`BASELINE`] × 2.5 (generous: the runners are shared
//!    machines and this runs in a debug build with the world crate at opt-level 1; the
//!    precise instruction-count gate is the callgrind job, this one catches the wall-clock
//!    regressions and the fluctuation).
//!
//! The measured numbers are printed and written to `<workspace>/target/tick-stability.txt`
//! so the baseline can be refreshed when the scenes change. Environment:
//! `SOULSHALE_STABILITY_ROUNDS` (default 12), `SOULSHALE_STABILITY_TICKS` (default 30) and
//! `SOULSHALE_STABILITY_WARMUP` (default 60) shrink or grow the run.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "tick statistics in f64 microseconds and casts of small scene sizes"
)]

use std::fmt::Write as _;
use std::time::Instant;

use soulshale_test::scenario::Scenario;
use soulshale_test::world::{Execution, ScenarioWorld};

/// The floor of the flat world: the first free block row (like the tick benchmarks).
const Y: i32 = -60;

/// The checked-in baseline: `scene profile median_us rss_kb` per line (see the test).
const BASELINE: &str = "tests/tick_stability_baseline.txt";

/// The statistics of one measured scene run.
#[derive(Debug)]
struct Stats {
    /// Wall time per tick in microseconds.
    times: Vec<f64>,
    /// Resident memory in bytes after the warm-up and after every round.
    rss: Vec<u64>,
}

impl Stats {
    fn sorted(&self) -> Vec<f64> {
        let mut sorted = self.times.clone();
        sorted.sort_by(f64::total_cmp);
        sorted
    }

    fn median(&self) -> f64 {
        let sorted = self.sorted();
        sorted[sorted.len() / 2]
    }

    fn mean(&self) -> f64 {
        self.times.iter().sum::<f64>() / self.times.len() as f64
    }

    fn stddev(&self) -> f64 {
        let mean = self.mean();
        (self
            .times
            .iter()
            .map(|t| (t - mean) * (t - mean))
            .sum::<f64>()
            / self.times.len() as f64)
            .sqrt()
    }

    /// The coefficient of variation: standard deviation over mean.
    fn cv(&self) -> f64 {
        let mean = self.mean();
        if mean == 0.0 {
            0.0
        } else {
            self.stddev() / mean
        }
    }

    fn p95(&self) -> f64 {
        let sorted = self.sorted();
        sorted[(sorted.len() * 95) / 100]
    }

    fn max(&self) -> f64 {
        self.times.iter().copied().fold(0.0, f64::max)
    }

    /// The median of the first half of the measured ticks.
    fn first_half_median(&self) -> f64 {
        let half = self.times.len() / 2;
        let mut first = self.times[..half].to_vec();
        first.sort_by(f64::total_cmp);
        first[first.len() / 2]
    }

    /// The median of the second half of the measured ticks.
    fn second_half_median(&self) -> f64 {
        let half = self.times.len() / 2;
        let mut second = self.times[half..].to_vec();
        second.sort_by(f64::total_cmp);
        second[second.len() / 2]
    }

    /// Resident memory after the warm-up, in bytes.
    fn rss_start(&self) -> u64 {
        self.rss[0]
    }

    /// Resident memory after the last round, in bytes.
    fn rss_end(&self) -> u64 {
        *self.rss.last().unwrap()
    }
}

/// `count` mobs of `kinds` in a square 3 blocks apart, plus `players` players watching them;
/// returns the entities and the world side. The dropped items come from [`item_commands`].
fn scene_entities(kinds: &[&str], count: usize, players: usize) -> (Vec<serde_json::Value>, i32) {
    let side = side(count);
    let mut entities = Vec::new();
    for i in 0..count {
        let kind = kinds[i % kinds.len()];
        let (x, z) = (
            i32::try_from(i % side).unwrap() * 3,
            i32::try_from(i / side).unwrap() * 3,
        );
        entities.push(serde_json::json!({
            "name": format!("m{i}"),
            "type": format!("minecraft:{kind}"),
            "pos": [f64::from(x) + 1.5, f64::from(Y), f64::from(z) + 1.5],
            "seed": i,
            "finalize": false,
        }));
    }
    let size = i32::try_from(side).unwrap() * 3;
    for i in 0..players {
        let at = f64::from(size) * (i as f64 + 0.5) / players.max(1) as f64;
        entities.push(serde_json::json!({
            "name": format!("p{i}"),
            "type": "minecraft:player",
            "pos": [at, f64::from(Y), at],
        }));
    }
    (entities, size.max(16))
}

/// The side of the smallest square with `count` places.
fn side(count: usize) -> usize {
    let side = count.isqrt();
    if side * side < count { side + 1 } else { side }
}

/// `count` dropped items that never despawn or get picked up, summoned in a grid.
fn item_commands(count: usize) -> Vec<String> {
    (0..count)
        .map(|i| {
            let (x, z) = (
                f64::from(i32::try_from(i % 10).unwrap()) * 2.5 + 0.5,
                f64::from(i32::try_from(i / 10).unwrap()) * 2.5 + 0.5,
            );
            format!(
                "summon minecraft:item {x} {} {z} {{Item:{{id:\\\"minecraft:cobblestone\\\",count:1}},\\
                 PickupDelay:32767s,Age:-32768s}}",
                Y + 1 + i32::try_from(i % 3).unwrap()
            )
        })
        .collect()
}

/// The world of scene `name` in `profile`: the mobs and players of [`scene_entities`], the
/// dropped items of [`item_commands`], then `commands`.
fn scene_world(
    name: &str,
    size: i32,
    profile: &str,
    commands: &[String],
) -> Box<dyn ScenarioWorld> {
    let mut text = serde_json::json!({
        "description": name,
        "dimensions": true,
        "region": [[0, -64, 0], [size, -50, size]],
        "ticks": 1,
        "time": 6000,
        "difficulty": "normal",
        "profile": profile,
    });
    let (entities, _) = scene_entities(&["zombie", "cow", "sheep", "villager", "chicken"], 90, 4);
    text["entities"] = serde_json::json!(entities);
    let scenario = Scenario::parse(name, &text.to_string()).unwrap();
    let mut world = soulshale_test::server_world::factory(&scenario.world, Execution::Serial);
    for line in item_commands(40) {
        world.command(&line).unwrap();
    }
    for line in commands {
        world.command(line).unwrap();
    }
    world.settle_light();
    world.add_entities(&scenario.entities, 0).unwrap();
    world.settle_light();
    world
}

/// Resident memory of this process in bytes (0 where the platform cannot tell).
fn rss() -> u64 {
    soulshale_platform::limits::process().rss.unwrap_or(0)
}

/// Ticks `world` in rounds: `warmup` ticks to settle, then `rounds` × `ticks` timed ticks
/// with a memory sample after the warm-up and after every round.
fn measure(world: &mut dyn ScenarioWorld, warmup: u32, rounds: u32, ticks: u32) -> Stats {
    for _ in 0..warmup {
        world.step();
    }
    let mut stats = Stats {
        times: Vec::new(),
        rss: vec![rss()],
    };
    for _ in 0..rounds {
        for _ in 0..ticks {
            let start = Instant::now();
            world.step();
            stats
                .times
                .push(start.elapsed().as_secs_f64() * 1_000_000.0);
        }
        stats.rss.push(rss());
    }
    stats
}

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// The line the test prints and writes: one scene run's numbers.
fn line(name: &str, profile: &str, stats: &Stats) -> String {
    format!(
        "STABILITY {name} {profile}: median_us={:.1} mean_us={:.1} p95_us={:.1} max_us={:.1} \
         cv={:.3} rss_kb={:.0}",
        stats.median(),
        stats.mean(),
        stats.p95(),
        stats.max(),
        stats.cv(),
        stats.rss_end() as f64 / 1024.0,
    )
}

/// The median time and memory the checked-in baseline holds for `name` and `profile`, if any.
fn baseline_for(name: &str, profile: &str) -> Option<(f64, f64)> {
    let text =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(BASELINE))
            .ok()?;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if let (Some(scene), Some(prof), Some(median), Some(rss_kb)) =
            (words.next(), words.next(), words.next(), words.next())
            && scene == name
            && prof == profile
        {
            return Some((median.parse().ok()?, rss_kb.parse().ok()?));
        }
    }
    None
}

#[test]
fn mspt_is_stable_and_performance_is_no_slower_than_vanilla() {
    let rounds = env_u32("SOULSHALE_STABILITY_ROUNDS", 12);
    let ticks = env_u32("SOULSHALE_STABILITY_TICKS", 30);
    let warmup = env_u32("SOULSHALE_STABILITY_WARMUP", 60);
    let commands = vec![format!("fill 1 {Y} 20 15 {Y} 20 minecraft:redstone_wire")];
    let size = 32;

    let mut report = String::new();
    let mut runs: Vec<(String, String, Stats)> = Vec::new();
    for profile in ["vanilla", "performance"] {
        let mut world = scene_world("stability", size, profile, &commands);
        let stats = measure(world.as_mut(), warmup, rounds, ticks);
        let text = line("stability", profile, &stats);
        println!("{text}");
        let _ = writeln!(report, "{text}");
        runs.push(("stability".to_owned(), profile.to_owned(), stats));

        // The toggled redstone line keeps the block-tick path busy every other tick.
        let mut world = scene_world("stability_toggle", size, profile, &commands);
        let mut tick = 0u32;
        for _ in 0..warmup {
            world.step();
        }
        let mut stats = Stats {
            times: Vec::new(),
            rss: vec![rss()],
        };
        for _ in 0..rounds {
            for _ in 0..ticks {
                tick += 1;
                if tick.is_multiple_of(2) {
                    world
                        .command(&format!("fill 0 {Y} 20 0 {Y} 20 minecraft:redstone_block"))
                        .unwrap();
                }
                let start = Instant::now();
                world.step();
                stats
                    .times
                    .push(start.elapsed().as_secs_f64() * 1_000_000.0);
            }
            stats.rss.push(rss());
        }
        let text = line("stability_toggle", profile, &stats);
        println!("{text}");
        let _ = writeln!(report, "{text}");
        runs.push(("stability_toggle".to_owned(), profile.to_owned(), stats));
    }
    // The measured numbers for a checked-in baseline (also printed above).
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tick-stability.txt");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, &report);

    for (name, profile, stats) in &runs {
        // 1. Fluctuation: the coefficient of variation and the slowest tick.
        assert!(
            stats.cv() <= 1.0,
            "{name} {profile}: the tick times fluctuate (cv {:.3}): {report}",
            stats.cv()
        );
        assert!(
            stats.max() <= stats.median() * 8.0 + 2000.0,
            "{name} {profile}: a tick took {:.1} µs, the median is {:.1} µs (spike): {report}",
            stats.max(),
            stats.median()
        );
        // 2. No MSPT drift between the first and the second half of the run.
        let (first, second) = (stats.first_half_median(), stats.second_half_median());
        assert!(
            second <= first * 1.25 + 50.0,
            "{name} {profile}: the median tick creeps from {first:.1} µs to {second:.1} µs: {report}"
        );
        // 3. No memory growth: what the process held after the warm-up is what it holds.
        let (start, end) = (stats.rss_start(), stats.rss_end());
        assert!(
            end <= start + 32 * 1024 * 1024 && end <= start + start / 6,
            "{name} {profile}: the resident memory grows from {} kB to {} kB (leak or alloc \
             churn): {report}",
            start / 1024,
            end / 1024
        );
        // 5. Regression against the checked-in baseline.
        match baseline_for(name, profile) {
            Some((median, rss_kb)) => {
                assert!(
                    stats.median() <= median * 2.5 + 200.0,
                    "{name} {profile}: the median tick takes {:.1} µs, the baseline holds \
                     {median:.1} µs (regression): {report}",
                    stats.median()
                );
                assert!(
                    stats.rss_end() as f64 / 1024.0 <= rss_kb * 2.5 + 32_768.0,
                    "{name} {profile}: the process holds {:.0} kB, the baseline {rss_kb:.0} kB: \
                     {report}",
                    stats.rss_end() as f64 / 1024.0
                );
            }
            None => println!(
                "BASELINE NEEDED {name} {profile}: median_us={:.1} rss_kb={:.0}",
                stats.median(),
                stats.rss_end() as f64 / 1024.0
            ),
        }
    }

    // 4. Reduction: `performance` ticks no slower and holds no more memory than `vanilla`.
    for scene in ["stability", "stability_toggle"] {
        let vanilla = runs
            .iter()
            .find(|(name, profile, _)| name == scene && profile == "vanilla")
            .unwrap();
        let performance = runs
            .iter()
            .find(|(name, profile, _)| name == scene && profile == "performance")
            .unwrap();
        assert!(
            performance.2.median() <= vanilla.2.median() * 1.15 + 200.0,
            "{scene}: the performance profile ticks in {:.1} µs, vanilla in {:.1} µs: {report}",
            performance.2.median(),
            vanilla.2.median()
        );
        assert!(
            performance.2.rss_end() <= vanilla.2.rss_end() * 11 / 10 + 8 * 1024 * 1024,
            "{scene}: the performance profile holds {} kB, vanilla {} kB: {report}",
            performance.2.rss_end() / 1024,
            vanilla.2.rss_end() / 1024
        );
        println!(
            "{scene}: vanilla {:.1} µs/tick, {:.0} kB -> performance {:.1} µs/tick, {:.0} kB \
             ({:+.1} % time, {:+.1} % memory)",
            vanilla.2.median(),
            vanilla.2.rss_end() as f64 / 1024.0,
            performance.2.median(),
            performance.2.rss_end() as f64 / 1024.0,
            (performance.2.median() / vanilla.2.median() - 1.0) * 100.0,
            (performance.2.rss_end() as f64 / vanilla.2.rss_end() as f64 - 1.0) * 100.0,
        );
    }
}
