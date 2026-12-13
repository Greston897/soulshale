//! The compute pool as the chunk runtime's executor.
//!
//! The compute workers run below the tick threads' priority (`compute-idle`: the idle
//! scheduling class). A world thread that waits for a chunk job (a synchronous load, the spawn
//! preparation, a flush) must therefore never depend on a worker getting a core: on a machine
//! whose cores are all busy at the normal priority an idle-class worker gets next to no CPU, and
//! the waiting thread would stall for minutes (a priority inversion). Every queued job stays in
//! a queue of its own until a thread takes it, so a waiting thread runs any job a worker has not
//! started yet itself ([`Executor::help`]), also one queued before the wait began.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_world::chunks::Executor;

use crate::compute::Compute;

/// The compute pool as the chunk runtime's executor: background jobs by priority, with the
/// budget told when a world waits for them; a waiting thread runs queued jobs itself
/// ([`Executor::help`]). With `plugin` the jobs run plugin code (a world of a plugin generator,
/// [`Compute::spawn_plugin`]).
#[derive(Debug)]
pub(crate) struct ComputeExecutor {
    compute: Compute,
    budget: Arc<crate::budget::Budget>,
    plugin: bool,
    open: Mutex<OpenJobs>,
}

impl ComputeExecutor {
    pub(crate) fn new(compute: Compute, budget: Arc<crate::budget::Budget>, plugin: bool) -> Self {
        ComputeExecutor {
            compute,
            budget,
            plugin,
            open: Mutex::new(OpenJobs::default()),
        }
    }

    /// Queues `job` on the pool: on its plugin threads with `plugin`.
    fn queue(&self, priority: u32, job: impl FnOnce() + Send + 'static) {
        if self.plugin {
            self.compute.spawn_plugin(priority, job);
        } else {
            self.compute.spawn_background(priority, job);
        }
    }
}

/// A queued job that either a worker or a waiting thread takes, never both.
type JobSlot = Arc<Mutex<Option<crate::compute::Job>>>;

/// The jobs no thread has taken yet, for the waiting threads: by priority (lower first), then
/// age. Entries whose job a worker took stay until a waiting thread meets them or a prune
/// drops them.
#[derive(Debug, Default)]
struct OpenJobs {
    heap: BinaryHeap<Open>,
    /// Queued jobs so far (the age of the next one).
    queued: u64,
    /// The size at which the next push first drops the taken entries.
    prune_at: usize,
}

/// Entries below which the open jobs are never pruned.
const MIN_PRUNE: usize = 256;

impl OpenJobs {
    fn push(&mut self, priority: u32, slot: JobSlot) {
        if self.heap.len() >= self.prune_at {
            // Amortised: the next prune waits until the open entries doubled.
            self.heap.retain(|o| lock(&o.slot).is_some());
            self.prune_at = (self.heap.len() * 2).max(MIN_PRUNE);
        }
        self.heap.push(Open {
            priority,
            age: self.queued,
            slot,
        });
        self.queued += 1;
    }
}

struct Open {
    priority: u32,
    age: u64,
    slot: JobSlot,
}

impl std::fmt::Debug for Open {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Open")
            .field("priority", &self.priority)
            .field("age", &self.age)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Open {
    /// The max-heap's greatest is the lowest priority number, then the oldest.
    fn cmp(&self, other: &Self) -> Ordering {
        (other.priority, other.age).cmp(&(self.priority, self.age))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Executor for ComputeExecutor {
    fn spawn(&self, priority: u32, job: Box<dyn FnOnce() + Send>) {
        // The spawner's game data, for whichever thread runs it.
        let game = soulshale_game::player::play::bound_game_data();
        let job: crate::compute::Job = Box::new(move || {
            let _game = soulshale_game::player::play::bind_game_data(game);
            job();
        });
        let slot: JobSlot = Arc::new(Mutex::new(Some(job)));
        lock(&self.open).push(priority, Arc::clone(&slot));
        self.queue(priority, move || {
            let job = lock(&slot).take();
            if let Some(job) = job {
                job();
            }
        });
    }

    fn blocked(&self, blocked: bool) {
        self.budget.set_blocked(blocked);
    }

    fn help(&self) -> bool {
        loop {
            let Some(open) = lock(&self.open).heap.pop() else {
                return false;
            };
            let job = lock(&open.slot).take();
            if let Some(job) = job {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    log::error!("A chunk job panicked; the job was dropped");
                }
                return true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{Budget, Limits};
    use crate::compute::{Job, Scheduler};

    /// A pool whose workers never get a core: it keeps every job it is handed.
    #[derive(Default)]
    struct Starved(Mutex<Vec<Job>>);

    impl Scheduler for Starved {
        fn workers(&self) -> usize {
            1
        }
        fn spawn_urgent(&self, job: Job) {
            lock(&self.0).push(job);
        }
        fn spawn_background(&self, _priority: u32, job: Job) {
            lock(&self.0).push(job);
        }
        fn help(&self) -> bool {
            false
        }
        fn spawn_thread(
            &self,
            _name: String,
            _body: Job,
        ) -> std::io::Result<std::thread::JoinHandle<()>> {
            Err(std::io::ErrorKind::Unsupported.into())
        }
        fn shutdown(&self) {}
    }

    /// A world that waits for jobs queued before its wait runs them itself, lowest priority
    /// number first, when the workers get no core; a job runs once whoever takes it.
    #[test]
    fn waiting_thread_runs_jobs_queued_before_the_wait() {
        let limits = Limits {
            cpu: 4.0,
            cpu_source: "test",
            allowed_cpus: 4.0,
            memory: None,
            memory_source: "test",
        };
        let pool = Arc::new(Starved::default());
        let executor = ComputeExecutor::new(
            Compute::new(pool.clone()),
            Arc::new(Budget::new(limits, 0, true)),
            false,
        );
        let ran = Arc::new(Mutex::new(Vec::new()));
        for priority in [5, 1, 3] {
            let ran = Arc::clone(&ran);
            executor.spawn(priority, Box::new(move || lock(&ran).push(priority)));
        }
        executor.blocked(true);
        assert!(executor.help() && executor.help());
        executor.blocked(false);
        // The workers run the third; a later waiter finds nothing left.
        for job in lock(&pool.0).drain(..) {
            job();
        }
        executor.blocked(true);
        assert!(!executor.help());
        executor.blocked(false);
        assert_eq!(*lock(&ran), [1, 3, 5]);
    }
}
