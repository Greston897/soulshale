//! Writes held back while the server's tick runs ([`crate::NetConfig::tick_gate`]): with less
//! than two cores, a writer woken in the middle of a tick frames and compresses on the core the
//! tick needs, and the tick waits for it. Held, the writers start once the tick is done.

use super::Flushes;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Holds the wake-ups of the connections' writers from [`TickGate::hold`] to
/// [`TickGate::release`]; what they would have written then goes out at the release.
#[derive(Debug, Default)]
pub struct TickGate {
    held: AtomicBool,
    /// Set before checking `held` in [`Self::wake`] so [`Self::release`] skips the lock when no
    /// writer was gated during the tick.
    has_waiting: AtomicBool,
    /// Writers to wake at the release.
    waiting: Mutex<Vec<Arc<Flushes>>>,
}

impl TickGate {
    /// The tick starts: writers woken from now on wait for its end.
    pub fn hold(&self) {
        self.held.store(true, Ordering::Release);
    }

    /// The tick ended: wakes the writers that were woken meanwhile.
    pub fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
        if !self.has_waiting.load(Ordering::SeqCst) {
            return;
        }
        let waiting = {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            self.has_waiting.store(false, Ordering::Relaxed);
            std::mem::take(&mut *waiting)
        };
        for flushes in waiting {
            flushes.gated.store(false, Ordering::Relaxed);
            flushes.notify.notify_one();
        }
    }

    /// Wakes the writer of `flushes` now, or at the release while the gate holds.
    pub(super) fn wake(&self, flushes: &Arc<Flushes>) {
        if self.held.load(Ordering::Acquire) {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            self.has_waiting.store(true, Ordering::SeqCst);
            // Checked again under the lock: a release that skipped the lock already cleared `held`.
            if self.held.load(Ordering::SeqCst) {
                if !flushes.gated.swap(true, Ordering::Relaxed) {
                    waiting.push(Arc::clone(flushes));
                }
                return;
            }
            if waiting.is_empty() {
                self.has_waiting.store(false, Ordering::Relaxed);
            }
        }
        flushes.notify.notify_one();
    }
}
