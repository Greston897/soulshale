//! The watchdog: detects a hanging server, warns early and stops the process at the hard limit
//! (`max-tick-time`), like Vanilla's `ServerWatchdog` with Paper-style early warnings. Before
//! it stops the process it writes a crash report and saves what still responds, bounded in
//! time. Plugins that set a hang report (a runtime's thread dump) add it to each warning and
//! to the hang report.
#![allow(
    clippy::cast_precision_loss,
    reason = "statistics, timings and test data: counts and durations stay far below 2^52 and the target ranges"
)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::clock::Clock;
use crate::tick_rate::NANOS_PER_SECOND;

/// Marks a thread as busy with a tick or a task, so the watchdog can name the culprit.
#[derive(Debug)]
pub struct Heartbeat {
    name: String,
    busy_since: AtomicU64,
}

impl Heartbeat {
    /// A heartbeat for the thread or world `name`.
    pub fn new(name: impl Into<String>) -> Heartbeat {
        Heartbeat {
            name: name.into(),
            busy_since: AtomicU64::new(0),
        }
    }

    /// Starts a unit of work.
    /// Starts a unit of work. On the working thread: a watchdog kill blames the plugins this
    /// thread is in.
    pub fn enter(&self, clock: &Clock) {
        if self.busy_since.swap(clock.now(), Ordering::Relaxed) == 0 {
            soulshale_plugin_host::crash::tick_enter();
        }
    }

    /// Ends the unit of work, on the thread that started it.
    pub fn leave(&self) {
        if self.busy_since.swap(0, Ordering::Relaxed) != 0 {
            soulshale_plugin_host::crash::tick_leave();
        }
    }
}

/// State the tick loop publishes for the watchdog.
#[derive(Debug)]
pub struct WatchState {
    /// Clock time of the last tick start or end; 0 = nothing to watch (before the first tick,
    /// during shutdown). An overloaded server that falls behind still makes progress; only a
    /// tick that does not finish (or a server thread that never starts the next one) counts.
    pub progress: AtomicU64,
    /// Nanoseconds after the deadline before the first warning; 0 = no early warnings.
    pub early_warning: AtomicU64,
    /// Nanoseconds between further warnings.
    pub warning_interval: AtomicU64,
    heartbeats: Mutex<Vec<Arc<Heartbeat>>>,
}

impl WatchState {
    /// New state with the given warning settings in seconds.
    pub fn new(early_warning_secs: Option<u32>, interval_secs: u32) -> WatchState {
        let state = WatchState {
            progress: AtomicU64::new(0),
            early_warning: AtomicU64::new(0),
            warning_interval: AtomicU64::new(0),
            heartbeats: Mutex::new(Vec::new()),
        };
        state.configure(early_warning_secs, interval_secs);
        state
    }

    /// Changes the warning settings (config reload).
    pub fn configure(&self, early_warning_secs: Option<u32>, interval_secs: u32) {
        let early = early_warning_secs.map_or(0, |s| u64::from(s) * NANOS_PER_SECOND);
        self.early_warning.store(early, Ordering::Relaxed);
        self.warning_interval.store(
            u64::from(interval_secs) * NANOS_PER_SECOND,
            Ordering::Relaxed,
        );
    }

    /// Registers a heartbeat to report.
    pub fn register(&self, heartbeat: Arc<Heartbeat>) {
        self.heartbeats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(heartbeat);
    }

    fn report_busy(&self, now: u64, mut log: impl FnMut(&str)) {
        let heartbeats = self
            .heartbeats
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for heartbeat in heartbeats.iter() {
            let since = heartbeat.busy_since.load(Ordering::Relaxed);
            if since != 0 {
                let secs = now.saturating_sub(since) as f64 / 1e9;
                log(&format!(
                    "  {} has been busy for {secs:.2} s",
                    heartbeat.name
                ));
            }
        }
        for (thread, plugin) in soulshale_plugin_host::crash::active_plugins() {
            log(&format!("  thread {thread} is inside plugin {plugin}"));
        }
    }
}

/// The running watchdog thread.
#[derive(Debug)]
pub struct Watchdog {
    stop: Sender<()>,
    handle: Option<JoinHandle<()>>,
}

impl Watchdog {
    /// Starts the watchdog. `max_tick_millis <= 0` disables the hard limit (Vanilla). At the
    /// hard limit `emergency` gets the hang report and `emergency_time` to save what it can.
    pub fn start(
        state: Arc<WatchState>,
        clock: Clock,
        max_tick_millis: i64,
        emergency: Box<dyn FnOnce(&str) + Send>,
        emergency_time: Duration,
    ) -> std::io::Result<Watchdog> {
        let (stop, stopped) = mpsc::channel::<()>();
        let hard_limit = u64::try_from(max_tick_millis)
            .ok()
            .filter(|&ms| ms > 0)
            .map(|ms| ms.saturating_mul(1_000_000));
        let handle =
            soulshale_platform::thread::named("Server Watchdog".to_owned()).spawn(move || {
                let mut last_warning = 0u64;
                loop {
                    match stopped.recv_timeout(Duration::from_secs(1)) {
                        Err(RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                    if let Some(details) = check(&state, &clock, hard_limit, &mut last_warning) {
                        run_emergency(emergency, details, emergency_time);
                        log::logger().flush();
                        soulshale_platform::process::exit(1);
                    }
                }
            })?;
        Ok(Watchdog {
            stop,
            handle: Some(handle),
        })
    }

    /// Stops the watchdog thread.
    pub fn stop(mut self) {
        let _ = self.stop.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Runs the emergency save on its own thread (it may block on what the hang holds) and waits
/// for it at most `time`.
fn run_emergency(emergency: Box<dyn FnOnce(&str) + Send>, details: String, time: Duration) {
    let (done, finished) = mpsc::channel::<()>();
    let spawned = soulshale_platform::thread::named("Emergency save".to_owned()).spawn(move || {
        emergency(&details);
        let _ = done.send(());
    });
    if spawned.is_ok() && finished.recv_timeout(time).is_err() {
        log::error!("The emergency save did not finish in time");
    }
}

/// Checks the tick progress; at the hard limit returns the hang report for the crash report.
fn check(
    state: &WatchState,
    clock: &Clock,
    hard_limit: Option<u64>,
    last_warning: &mut u64,
) -> Option<String> {
    let progress = state.progress.load(Ordering::Relaxed);
    let now = clock.now();
    if progress == 0 || now <= progress {
        return None;
    }
    let behind = now - progress;
    if let Some(limit) = hard_limit
        && behind > limit
    {
        let headline = format!(
            "A single server tick took {:.2} seconds (should be max {:.2})",
            behind as f64 / 1e9,
            0.05
        );
        log::error!("{headline}");
        let mut details = headline;
        state.report_busy(now, |line| {
            log::error!("{line}");
            details.push('\n');
            details.push_str(line);
        });
        for line in
            soulshale_plugin_host::hang_report::collect(soulshale_plugin_host::hang_report::TIMEOUT)
        {
            log::error!("{line}");
            details.push('\n');
            details.push_str(&line);
        }
        let plugins = soulshale_plugin_host::crash::record_crash();
        if !plugins.is_empty() {
            log::error!(
                "The hang is attributed to plugin(s) {} on the ticking thread(s); if they crash the server again \
                 right after the next start, the start after that goes without them once",
                plugins.join(", ")
            );
        }
        log::error!("Considering it to be crashed, server will forcibly shutdown.");
        return Some(details);
    }
    let early = state.early_warning.load(Ordering::Relaxed);
    let interval = state.warning_interval.load(Ordering::Relaxed);
    if early != 0 && behind > early && now.saturating_sub(*last_warning) >= interval {
        *last_warning = now;
        log::warn!(
            "The server has not responded for {:.1} seconds",
            behind as f64 / 1e9
        );
        state.report_busy(now, |line| log::warn!("{line}"));
        for line in
            soulshale_plugin_host::hang_report::collect(soulshale_plugin_host::hang_report::TIMEOUT)
        {
            log::warn!("{line}");
        }
    }
    None
}
