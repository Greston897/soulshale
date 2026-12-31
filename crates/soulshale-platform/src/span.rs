//! The span profiler: where the time goes, by file, line and function.
//!
//! `soulshale_platform::span!();` at the top of a function times the function while a
//! measurement runs (`/soulshale profile`): its *self* time leaves out the spans it calls, its
//! *total* time includes them. Each thread keeps its own stack and table, so a span takes no
//! shared lock except its thread's own table; the tables are merged when the report is written.
//!
//! Without a measurement a span costs one relaxed atomic load and a branch. While one runs a
//! span costs about two clock reads and a table update (tens of nanoseconds), so spans on very
//! frequent paths add that overhead to their own time: the report says how many times each
//! span ran.

#![allow(
    clippy::cast_precision_loss,
    reason = "statistics: counts and durations stay far below 2^52"
)]

use crate::time::{Duration, Instant, now};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

static ON: AtomicBool = AtomicBool::new(false);
static REGISTRY: Mutex<Vec<Arc<Mutex<Table>>>> = Mutex::new(Vec::new());

/// Where a span is: the file and line of the macro, and the path of the function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Site {
    /// The source file (`file!()`).
    pub file: &'static str,
    /// The line of the macro (`line!()`).
    pub line: u32,
    /// The function path, such as `soulshale_game::mob::living::ai_step`.
    pub func: &'static str,
}

/// The totals of one site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stat {
    /// How many times the span ran.
    pub calls: u64,
    /// Time from entry to exit, with the spans it calls.
    pub total: Duration,
    /// Time from entry to exit without the spans it calls.
    pub own: Duration,
}

/// The table key of a site: the addresses of its two strings and its line. Hashing the file
/// and function names on every span cost more than the span's clock reads; the address of a
/// literal is fixed within a build, and [`rows`] merges the keys that name the same site.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    file: usize,
    func: usize,
    line: u32,
}

impl Key {
    fn of(site: &Site) -> Self {
        Self {
            file: site.file.as_ptr().addr(),
            func: site.func.as_ptr().addr(),
            line: site.line,
        }
    }
}

/// Mixes the words of a key with one multiply each (the keys are addresses, not text).
#[derive(Default)]
struct WordHasher(u64);

impl WordHasher {
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for WordHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.mix(u64::from(byte));
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.mix(u64::from(n));
    }

    fn write_usize(&mut self, n: usize) {
        self.mix(u64::try_from(n).unwrap_or(u64::MAX));
    }
}

/// Per thread: each key with its site and totals.
type Table = HashMap<Key, (Site, Stat), BuildHasherDefault<WordHasher>>;

struct Frame {
    start: Instant,
    /// The total time of the spans called inside this one.
    children: Duration,
}

struct Local {
    frames: RefCell<Vec<Frame>>,
    table: Arc<Mutex<Table>>,
}

thread_local! {
    static LOCAL: Local = {
        let table = Arc::new(Mutex::new(Table::default()));
        REGISTRY.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::clone(&table));
        Local {
            frames: RefCell::new(Vec::new()),
            table,
        }
    };
}

/// A running span: dropping it adds its time to its site.
#[must_use = "the span times the scope it is bound to"]
#[derive(Debug)]
pub struct Span(Option<Site>);

/// Enters a span (called by [`span!`]); a span entered while no measurement runs does nothing.
#[inline]
pub fn enter(file: &'static str, line: u32, func: &'static str) -> Span {
    if !ON.load(Ordering::Relaxed) {
        return Span(None);
    }
    let pushed = LOCAL.try_with(|l| {
        l.frames.borrow_mut().push(Frame {
            start: now(),
            children: Duration::ZERO,
        });
    });
    match pushed {
        Ok(()) => Span(Some(Site { file, line, func })),
        Err(_) => Span(None),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(site) = self.0 else {
            return;
        };
        // Pops the frame this span pushed, also when the measurement has stopped since.
        let _ = LOCAL.try_with(|l| {
            let popped = l.frames.borrow_mut().pop();
            let Some(frame) = popped else {
                return;
            };
            let total = now().saturating_duration_since(frame.start);
            let own = total.saturating_sub(frame.children);
            if let Some(parent) = l.frames.borrow_mut().last_mut() {
                parent.children += total;
            }
            let mut table = l.table.lock().unwrap_or_else(PoisonError::into_inner);
            let (_, stat) = table
                .entry(Key::of(&site))
                .or_insert_with(|| (site, Stat::default()));
            stat.calls += 1;
            stat.total += total;
            stat.own += own;
        });
    }
}

/// Starts a measurement: clears the tables and times every span from now on.
pub fn start() {
    for table in tables() {
        table.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
    ON.store(true, Ordering::Release);
}

/// Stops timing the spans; the tables keep their totals until the next [`start`].
pub fn stop() {
    ON.store(false, Ordering::Release);
}

/// Whether the environment asks for the span profiler (`SOULSHALE_SPANS=1`). It is read here,
/// in the platform layer, because the core may not read the environment itself.
pub fn requested_by_env() -> bool {
    std::env::var("SOULSHALE_SPANS").is_ok_and(|v| v == "1")
}

/// Whether a measurement runs.
pub fn is_on() -> bool {
    ON.load(Ordering::Acquire)
}

fn tables() -> Vec<Arc<Mutex<Table>>> {
    REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Every site with its totals over all threads, the largest self time first.
pub fn rows() -> Vec<(Site, Stat)> {
    let mut merged: HashMap<Site, Stat> = HashMap::new();
    for table in tables() {
        let table = table.lock().unwrap_or_else(PoisonError::into_inner);
        for (site, stat) in table.values() {
            let into = merged.entry(*site).or_default();
            into.calls += stat.calls;
            into.total += stat.total;
            into.own += stat.own;
        }
    }
    let mut rows: Vec<(Site, Stat)> = merged.into_iter().collect();
    rows.sort_by(|a, b| b.1.own.cmp(&a.1.own).then_with(|| a.0.file.cmp(b.0.file)));
    rows
}

/// The table of [`rows`]: self time, its share of `measured` (the time the measurement took),
/// total time, calls, the average self time of a call, and the site.
pub fn report_text(measured: Duration) -> String {
    let measured_ms = measured.as_secs_f64() * 1000.0;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Span profile: where the time goes, by file and function."
    );
    let _ = writeln!(
        out,
        "Self = without the spans the function calls; total = with them."
    );
    let _ = writeln!(out, "Share = self / {measured_ms:.1} ms measured.");
    let _ = writeln!(
        out,
        "Each span costs about 50 ns; frequent spans carry that overhead."
    );
    let _ = writeln!(
        out,
        "{:>10} {:>8} {:>10} {:>11} {:>10}  function (file:line)",
        "self ms", "share", "total ms", "calls", "self us"
    );
    for (site, stat) in rows() {
        let self_ms = stat.own.as_secs_f64() * 1000.0;
        let total_ms = stat.total.as_secs_f64() * 1000.0;
        let share = if measured_ms > 0.0 {
            self_ms / measured_ms * 100.0
        } else {
            0.0
        };
        let per_call_us = if stat.calls > 0 {
            stat.own.as_secs_f64() * 1e6 / stat.calls as f64
        } else {
            0.0
        };
        let _ = writeln!(
            out,
            "{self_ms:>10.3} {share:>7.2}% {total_ms:>10.3} {calls:>11} {per_call_us:>10.2}  {func} ({file}:{line})",
            calls = stat.calls,
            func = site.func,
            file = site.file,
            line = site.line,
        );
    }
    out
}

/// Opens a span over the rest of the enclosing block, named after its function.
///
/// The name comes from the type of an inner function, so it is the path of the function the
/// macro is written in.
#[macro_export]
macro_rules! span {
    () => {
        let _span = {
            fn __soulshale_span() {}
            fn __soulshale_name<T>(_: T) -> &'static str {
                ::std::any::type_name::<T>()
            }
            let path = __soulshale_name(__soulshale_span);
            let func = path.strip_suffix("::__soulshale_span").unwrap_or(path);
            $crate::span::enter(file!(), line!(), func)
        };
    };
}

#[cfg(test)]
mod tests {
    use super::{enter, rows, start, stop};

    #[test]
    fn spans_of_one_site_merge_into_one_row() {
        start();
        for _ in 0..3 {
            let _span = enter("span_test.rs", 7, "span_test::site");
        }
        stop();
        let calls: Vec<u64> = rows()
            .iter()
            .filter(|(site, _)| site.func == "span_test::site")
            .map(|(_, stat)| stat.calls)
            .collect();
        assert_eq!(calls, vec![3]);
    }
}
