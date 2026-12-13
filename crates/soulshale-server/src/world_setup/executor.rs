//! The compute pool as the chunk runtime's executor.
//!
//! The compute workers run below the tick threads' priority (`compute-idle`: the idle
//! scheduling class). A world thread that waits for a chunk job (a synchronous load, the spawn
//! preparation, a flush) must therefore never depend on a worker getting a core: on a machine
//! whose cores are all busy at the normal priority an idle-class worker gets next to no CPU, and
//! the waiting thread would stall for minutes (a priority inversion). Every queued job stays in
//! a queue of its own until a thread takes it, so a waiting thread runs any job a worker has not
//! started yet itself ([`Executor::help`]), also one queued before the wait began.
//!
//! While a thread waits, the tick helpers (at the tick threads' priority, one per core) are lent
//! to it and run the queued jobs too, and the workers leave the jobs they would start to them
//! (queued again when the wait ends). On a host whose other processes keep every core busy, an
//! idle-class worker gets next to no CPU: a job it started would hold the wait up for seconds,
//! and the waiting thread alone would generate a new chunk and its neighbours one job after the
//! other (a plugin's synchronous loads of far chunks stalled the server for a minute).
//!
//! The jobs a player waits for without blocking a thread (the chunks of a join's spawn or a
//! traveller's destination, [`Executor::spawn_awaited`]) are taken only by turns on the pool's
//! plugin threads, at the normal priority, up to one thread less than the workers (and by
//! waiting threads): on such a host a teleport into another world would otherwise wait seconds
//! or minutes for its destination, also behind a job an idle-class worker started.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_world::chunks::Executor;

use soulshale_platform::thread::Inbox;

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
    open: Arc<Mutex<OpenJobs>>,
    lend: Arc<Lend>,
    prompt: Arc<Prompt>,
}

/// The jobs players wait for ([`Executor::spawn_awaited`]) and the turns that take them at the
/// normal priority.
#[derive(Debug, Default)]
struct Prompt {
    /// Awaited jobs queued that no thread has started yet.
    open: AtomicUsize,
    /// Turns queued or running on the plugin threads.
    turns: AtomicUsize,
}

/// The waits for this executor's jobs and the tick helpers lent to them.
#[derive(Default)]
struct Lend {
    /// Threads waiting for jobs now ([`Executor::blocked`]).
    waits: AtomicUsize,
    /// Tick helpers lent (queued or running a lent job).
    helpers: AtomicUsize,
    /// Jobs a worker left to the waiting threads, queued again when the last wait ends. A
    /// lock-free list: the workers at the lowered priority add to it, the waiting world thread
    /// takes from it.
    deferred: Inbox<(u32, JobSlot)>,
}

impl std::fmt::Debug for Lend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lend")
            .field("waits", &self.waits)
            .field("helpers", &self.helpers)
            .finish_non_exhaustive()
    }
}

impl ComputeExecutor {
    pub(crate) fn new(compute: Compute, budget: Arc<crate::budget::Budget>, plugin: bool) -> Self {
        ComputeExecutor {
            compute,
            budget,
            plugin,
            open: Arc::new(Mutex::new(OpenJobs::default())),
            lend: Arc::new(Lend::default()),
            prompt: Arc::new(Prompt::default()),
        }
    }

    /// Queues the pool's turn of a job in `slot`. With tick helpers to lend, a worker of the
    /// lowered priority that takes it while a thread waits leaves it to the waiting thread and
    /// the lent helpers ([`Lend::deferred`]).
    fn queue_slot(&self, priority: u32, slot: JobSlot) {
        if self.plugin {
            self.compute.spawn_plugin(priority, move || slot.run());
        } else if self.compute.phase_threads() > 1 {
            queue_lendable(&self.compute, &self.lend, priority, slot);
        } else {
            self.compute.spawn_background(priority, move || slot.run());
        }
    }

    /// Puts `job` with the spawner's game data among the open jobs ([`run_open`]).
    fn open_slot(&self, priority: u32, job: Box<dyn FnOnce() + Send>) -> JobSlot {
        let game = soulshale_game::player::play::bound_game_data();
        let job: crate::compute::Job = Box::new(move || {
            let _game = soulshale_game::player::play::bind_game_data(game);
            job();
        });
        let slot = Slot::new(job);
        lock(&self.open).push(priority, Arc::clone(&slot));
        slot
    }

    /// Lends idle tick helpers to a waiting thread, one per queued job beyond the one it runs
    /// itself, up to the helpers of a tick phase. Not for plugin jobs: they run on threads at
    /// the normal priority anyway.
    fn lend_helpers(&self) {
        if self.plugin {
            return;
        }
        let helpers = self.compute.phase_threads().saturating_sub(1);
        let want = helpers.min(lock(&self.open).heap.len().saturating_sub(1));
        let mut lent = self.lend.helpers.load(AtomicOrdering::Acquire);
        while lent < want {
            match self.lend.helpers.compare_exchange_weak(
                lent,
                lent + 1,
                AtomicOrdering::AcqRel,
                AtomicOrdering::Acquire,
            ) {
                Ok(_) => {
                    lent_job(
                        self.compute.clone(),
                        Arc::clone(&self.open),
                        Arc::clone(&self.lend),
                    );
                    lent += 1;
                }
                Err(now) => lent = now,
            }
        }
    }
}

/// Queues the workers' turn of the job in `slot`; a worker of the lowered priority that takes
/// it while a thread waits leaves it to the waiting thread and the lent helpers
/// ([`Lend::deferred`]).
fn queue_lendable(compute: &Compute, lend: &Arc<Lend>, priority: u32, slot: JobSlot) {
    let (requeue, lend) = (compute.clone(), Arc::clone(lend));
    compute.spawn_background(priority, move || {
        if lend.waits.load(AtomicOrdering::SeqCst) == 0 || !crate::compute::on_lowered_worker() {
            slot.run();
            return;
        }
        if slot.is_taken() {
            return;
        }
        lend.deferred.push((priority, slot));
        // The last wait may have ended before the push and missed it: queue again what it
        // left (each job is taken once, by whoever drains it first).
        if lend.waits.load(AtomicOrdering::SeqCst) == 0 {
            lend.deferred.drain(|(priority, slot)| {
                if !slot.is_taken() {
                    queue_lendable(&requeue, &lend, priority, slot);
                }
            });
        }
    });
}

/// A queued job that either a worker or a waiting thread takes, never both.
type JobSlot = Arc<Slot>;

/// The job of a [`JobSlot`]: whoever wins the swap of `taken` takes it, so a worker at the
/// lowered priority never holds a lock a waiting world thread needs (the winner alone ever
/// locks `job`, so that lock is never contended).
struct Slot {
    taken: AtomicBool,
    job: Mutex<Option<crate::compute::Job>>,
}

impl Slot {
    fn new(job: crate::compute::Job) -> JobSlot {
        Arc::new(Slot {
            taken: AtomicBool::new(false),
            job: Mutex::new(Some(job)),
        })
    }

    /// The job, for the first caller only.
    fn take(&self) -> Option<crate::compute::Job> {
        if self.taken.swap(true, AtomicOrdering::AcqRel) {
            return None;
        }
        lock(&self.job).take()
    }

    fn is_taken(&self) -> bool {
        self.taken.load(AtomicOrdering::Acquire)
    }

    /// Runs the job unless another thread took it.
    fn run(&self) {
        if let Some(job) = self.take() {
            job();
        }
    }
}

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
            self.heap.retain(|o| !o.slot.is_taken());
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

/// Runs the first queued job no thread has taken yet; `false` if there was none.
fn run_open(open: &Mutex<OpenJobs>) -> bool {
    loop {
        let Some(entry) = lock(open).heap.pop() else {
            return false;
        };
        if let Some(job) = entry.slot.take() {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                log::error!("A chunk job panicked; the job was dropped");
            }
            return true;
        }
    }
}

/// Queues a lent tick helper's turn as an urgent job: on a tick helper, while a thread waits,
/// it runs one queued job and queues its next turn behind the urgent jobs of the tick phases
/// queued meanwhile; else it ends the loan. A thread that waits for its own tick phase and
/// takes the turn ([`crate::compute::Scheduler::help`]) ends it too.
fn lent_job(compute: Compute, open: Arc<Mutex<OpenJobs>>, lend: Arc<Lend>) {
    let scheduler = compute.clone();
    scheduler.scheduler().spawn_urgent(Box::new(move || {
        if crate::compute::on_tick_helper()
            && lend.waits.load(AtomicOrdering::Acquire) > 0
            && run_open(&open)
        {
            lent_job(compute, open, lend);
        } else {
            lend.helpers.fetch_sub(1, AtomicOrdering::AcqRel);
        }
    }));
}

/// Turns at the normal priority (on the plugin threads) that run the queued jobs, lowest
/// priority number first, while an awaited job waits: at most one less than the workers, so a
/// core stays for the tick threads.
fn lend_prompt(compute: &Compute, open: &Arc<Mutex<OpenJobs>>, prompt: &Arc<Prompt>) {
    let most = compute.scheduler().workers().saturating_sub(1).max(1);
    let want = most.min(prompt.open.load(AtomicOrdering::Acquire));
    let mut turns = prompt.turns.load(AtomicOrdering::Acquire);
    while turns < want {
        match prompt.turns.compare_exchange_weak(
            turns,
            turns + 1,
            AtomicOrdering::AcqRel,
            AtomicOrdering::Acquire,
        ) {
            Ok(_) => {
                prompt_turn(compute.clone(), Arc::clone(open), Arc::clone(prompt));
                turns += 1;
            }
            Err(now) => turns = now,
        }
    }
}

/// Queues one turn of [`lend_prompt`] on the plugin threads: it runs one queued job and queues
/// its next turn behind the plugin jobs queued meanwhile, until no awaited job waits.
fn prompt_turn(compute: Compute, open: Arc<Mutex<OpenJobs>>, prompt: Arc<Prompt>) {
    let scheduler = compute.clone();
    scheduler.spawn_plugin(0, move || {
        if prompt.open.load(AtomicOrdering::Acquire) > 0 && run_open(&open) {
            prompt_turn(compute, open, prompt);
            return;
        }
        prompt.turns.fetch_sub(1, AtomicOrdering::AcqRel);
        // An awaited job queued while this turn ended found it still counted.
        lend_prompt(&compute, &open, &prompt);
    });
}

impl Executor for ComputeExecutor {
    fn spawn_awaited(&self, priority: u32, job: Box<dyn FnOnce() + Send>) {
        if self.plugin || !self.budget.lowers_workers() {
            self.spawn(priority, job);
            return;
        }
        // Only the turns (and waiting threads) take it, never an idle-class worker: one that
        // started it could hold it for seconds on a busy host.
        let prompt = Arc::clone(&self.prompt);
        prompt.open.fetch_add(1, AtomicOrdering::AcqRel);
        self.open_slot(
            priority,
            Box::new(move || {
                prompt.open.fetch_sub(1, AtomicOrdering::AcqRel);
                job();
            }),
        );
        lend_prompt(&self.compute, &self.open, &self.prompt);
    }

    fn spawn(&self, priority: u32, job: Box<dyn FnOnce() + Send>) {
        let slot = self.open_slot(priority, job);
        self.queue_slot(priority, slot);
    }

    fn blocked(&self, blocked: bool) {
        if blocked {
            self.lend.waits.fetch_add(1, AtomicOrdering::SeqCst);
        } else if self.lend.waits.fetch_sub(1, AtomicOrdering::SeqCst) == 1 {
            self.lend.deferred.drain(|(priority, slot)| {
                if !slot.is_taken() {
                    self.queue_slot(priority, slot);
                }
            });
        }
        self.budget.set_blocked(blocked);
    }

    fn help(&self) -> bool {
        self.lend_helpers();
        run_open(&self.open)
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
