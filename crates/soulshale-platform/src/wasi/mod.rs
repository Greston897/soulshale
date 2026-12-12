//! The WASI backend (`wasm32-wasip1-threads`): std's WASI support, threads through
//! `wasi-threads`. The host (wasmtime, or the browser's JS host) provides the clocks and the
//! files; it sets no limits the process could read, and threads have no scheduling classes.

use std::io;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant, SystemTime};

use crate::limits::{Limits, ProcessStats};
use crate::random::Random;
use crate::thread::{STACK, ThreadClass, Threads};
use crate::time::Clock;

/// The WASI backend.
#[derive(Clone, Copy, Debug)]
pub struct Wasi;

impl Clock for Wasi {
    #[inline(always)]
    fn now() -> Instant {
        Instant::now()
    }

    #[inline(always)]
    fn wall() -> SystemTime {
        SystemTime::now()
    }
}

impl Threads for Wasi {
    const CLASSES: bool = false;

    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that builds threads"
    )]
    #[inline]
    fn builder(name: String) -> std::thread::Builder {
        std::thread::Builder::new().name(name).stack_size(STACK)
    }

    #[inline]
    fn set_class(_class: ThreadClass) -> io::Result<()> {
        Ok(())
    }

    #[inline]
    fn nice() -> i32 {
        0
    }

    #[inline]
    fn cores() -> Option<NonZeroUsize> {
        std::thread::available_parallelism().ok()
    }

    #[inline]
    fn sleep(duration: Duration) {
        std::thread::sleep(duration);
    }

    fn os_name() -> Option<String> {
        None
    }
}

impl Limits for Wasi {
    #[inline]
    fn memory_limit() -> Option<(u64, &'static str)> {
        None
    }

    #[inline]
    fn limited_memory() -> Option<u64> {
        None
    }

    #[inline]
    fn cpu_quota() -> Option<f64> {
        None
    }

    #[inline]
    fn allowed_cpus() -> Option<usize> {
        None
    }

    #[inline]
    fn process_cpu() -> Duration {
        Duration::ZERO
    }

    #[inline]
    fn total_memory() -> Option<u64> {
        None
    }

    #[inline]
    fn available_memory() -> Option<u64> {
        None
    }

    #[inline]
    fn process() -> ProcessStats {
        ProcessStats::default()
    }

    #[inline]
    fn huge_page_memory() -> Option<u64> {
        None
    }

    #[inline]
    fn cpu_model() -> Option<String> {
        None
    }

    #[inline]
    fn steal_share() -> f64 {
        0.0
    }

    #[inline]
    fn raise_open_files() -> Option<u64> {
        None
    }

    #[inline]
    fn page_out_program() {}

    #[inline]
    fn huge_pages_always() -> bool {
        false
    }

    #[inline]
    fn set_huge_pages_off(_off: bool) {}
}

impl Random for Wasi {
    type Rng = getrandom::SysRng;
}
