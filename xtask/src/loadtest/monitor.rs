//! Arrival times and counters from the remote load test monitor.

use std::io::{BufRead, BufReader};
use std::sync::Mutex;
use std::time::Instant;

use super::{Collected, Sample};

pub(super) fn read_monitor(out: impl std::io::Read, start: Instant, data: &Mutex<Collected>) {
    for line in BufReader::new(out).lines().map_while(std::io::Result::ok) {
        let t = start.elapsed().as_secs_f64();
        let mut words = line.split_whitespace();
        let kind = words.next();
        let Ok(mut d) = data.lock() else { return };
        match kind {
            Some("H") => d.clock_ticks = words.next().and_then(|w| w.parse().ok()).unwrap_or(100),
            Some("S") => {
                let v: Vec<u64> = words.filter_map(|w| w.parse().ok()).collect();
                match v[..] {
                    [rss, cpu, rx, tx] => {
                        d.server.push(Sample::Stats(t, [rss, cpu, rx, tx, 0, 0, 0]));
                    }
                    [rss, cpu, rx, tx, syscr, read, write] => d
                        .server
                        .push(Sample::Stats(t, [rss, cpu, rx, tx, syscr, read, write])),
                    _ => {}
                }
            }
            Some("C") => {
                if let [Some(periods), Some(throttled), Some(usec)] =
                    std::array::from_fn(|_| words.next().and_then(|w| w.parse().ok()))
                {
                    d.server
                        .push(Sample::CpuStat(t, [periods, throttled, usec]));
                }
            }
            Some("T") => {
                if let Some(ns) = words.next().and_then(|w| w.parse().ok()) {
                    d.server.push(Sample::Tick(t, ns));
                }
            }
            Some("Q") => {
                // "... Percentiles: P50: 1.2ms P95: 3.4ms P99: 5.6ms. Sample: 100"
                let p = |key: &str| {
                    line.split(key)
                        .nth(1)
                        .and_then(|r| r.split("ms").next())
                        .and_then(|v| v.trim().parse::<f64>().ok())
                };
                if let (Some(a), Some(b), Some(c)) = (p("P50:"), p("P95:"), p("P99:")) {
                    let mean = p("Average time per tick:").unwrap_or(f64::NAN);
                    d.server.push(Sample::Query(t, [a, b, c, mean]));
                }
            }
            Some("F") => {
                let after = |key: &str| {
                    line.split(key)
                        .nth(1)
                        .and_then(|r| r.split_whitespace().next())
                        .and_then(|v| v.trim_end_matches('%').replace(',', "").parse::<f64>().ok())
                };
                let parts: Vec<&str> = line.split(" MSPT").collect();
                let worst = parts.split_last().and_then(|(_, before)| {
                    before
                        .iter()
                        .filter_map(|part| {
                            part.rsplit(' ')
                                .next()?
                                .replace(',', "")
                                .parse::<f64>()
                                .ok()
                        })
                        .reduce(f64::max)
                });
                if let (Some(low), Some(median)) =
                    (after("Lowest Region TPS:"), after("Median Region TPS:"))
                {
                    d.server.push(Sample::Regions(
                        t,
                        [
                            low,
                            median,
                            worst.unwrap_or(0.0),
                            after("Utilisation:").unwrap_or(f64::NAN),
                            after("Total regions:").unwrap_or(f64::NAN),
                        ],
                    ));
                }
            }
            _ => {}
        }
    }
}
