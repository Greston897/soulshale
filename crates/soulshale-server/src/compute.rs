//! The compute pool and the `scheduler` slot.
//!
//! There is exactly one pool. It has two queues: *urgent* jobs belong to a running tick phase
//! (fork-join, see [`Compute::scope`]) and always go first; *background* jobs (chunk generation,
//! lighting, saving, compression) run by priority, lowest number first. The built-in pool runs
//! them on separate threads: *tick helpers* at the tick threads' OS priority take only urgent
//! jobs, the *workers* (lower priority, see [`Budget::worker_started`]) take background jobs.
//! A tick phase thus never waits for a part that runs at the workers' priority. Nothing else in
//! the server creates threads for computation.

use std::any::Any;
use std::cell::Cell;
use std::collections::{BinaryHeap, VecDeque};
use std::marker::PhantomData;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;
use std::{cmp, fmt, io};

use crate::budget::Budget;

/// A unit of work.
pub type Job = Box<dyn FnOnce() + Send + 'static>;

/// The `scheduler` slot: runs jobs and owns the threads of the server.
pub trait Scheduler: Send + Sync + 'static {
    /// Number of worker threads (0 when jobs run inline).
    fn workers(&self) -> usize;

    /// Number of threads that run urgent jobs besides the thread waiting for them; a parallel
    /// tick phase splits into one part more than this.
    fn phase_helpers(&self) -> usize {
        self.workers()
    }

    /// Queues a job of a running tick phase. Urgent jobs run before any background job.
    fn spawn_urgent(&self, job: Job);

    /// Queues a background job. Lower `priority` runs first; equal priorities run in
    /// submission order.
    fn spawn_background(&self, priority: u32, job: Job);

    /// Queues a background job that runs plugin code (a plugin generator's chunk work, a
    /// plugin's async task) on a thread at the normal OS priority: threads the plugin starts
    /// from it inherit that priority instead of the workers' lower one, and the plugin's
    /// threads never wait for a step that the plugin's other threads keep from the core.
    /// Without such threads it is a background job.
    fn spawn_plugin(&self, priority: u32, job: Job) {
        self.spawn_background(priority, job);
    }

    /// Runs one queued urgent job on the calling thread. Returns `false` if there was none.
    /// Threads that wait for a fork-join scope call this instead of idling.
    fn help(&self) -> bool;

    /// Background jobs (plugin jobs included) queued and not started yet: work that only uses
    /// spare capacity starts and goes on only while there are none.
    fn background_queued(&self) -> usize {
        0
    }

    /// Reserves up to `want` threads that are idle now for a *gang*: jobs that must all run
    /// at the same time because they wait for each other ([`Scheduler::spawn_gang`]). Returns
    /// how many it reserved (0 = none free, or no gangs in this scheduler).
    fn reserve_gang(&self, want: usize) -> usize {
        let _ = want;
        0
    }

    /// Runs `jobs` (at most as many as reserved) on the reserved threads, each at once on a
    /// thread of its own; the rest of the reservation is released.
    fn spawn_gang(&self, jobs: Vec<Job>, reserved: usize) {
        let _ = reserved;
        for job in jobs {
            self.spawn_urgent(job);
        }
    }

    /// Starts a long-running named thread (world tick threads, the watchdog).
    fn spawn_thread(&self, name: String, body: Job) -> io::Result<JoinHandle<()>>;

    /// Frees what the worker threads keep between jobs (thread-local scratch buffers and
    /// compression contexts, used stack pages). Queued and running jobs are not affected.
    fn release_memory(&self) {}

    /// Stops the workers after all queued jobs have run. Owners cancel jobs they no longer need
    /// before shutdown (the pool cannot know which ones matter).
    fn shutdown(&self);
}

/// A cheap, cloneable handle to the scheduler with the typed helpers.
#[derive(Clone)]
pub struct Compute {
    scheduler: Arc<dyn Scheduler>,
    /// Threads of a parallel tick phase, the calling thread included (at least 1).
    phase_threads: usize,
}

impl fmt::Debug for Compute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Compute")
            .field("workers", &self.scheduler.workers())
            .finish_non_exhaustive()
    }
}

impl Compute {
    /// Wraps a scheduler.
    pub fn new(scheduler: Arc<dyn Scheduler>) -> Self {
        let phase_threads = scheduler.phase_helpers() + 1;
        Compute {
            scheduler,
            phase_threads,
        }
    }

    /// Limits the threads of a parallel tick phase (`performance.threads.tick-phases`):
    /// 0 = the phase helpers plus the calling thread, 1 = the calling thread alone.
    #[must_use]
    pub fn with_phase_threads(mut self, threads: usize) -> Self {
        let all = self.scheduler.phase_helpers() + 1;
        self.phase_threads = if threads == 0 { all } else { threads.min(all) };
        self
    }

    /// Threads of a parallel tick phase, the calling thread included (at least 1).
    pub fn phase_threads(&self) -> usize {
        self.phase_threads
    }

    /// A parallel tick phase over `items`: splits them into at most
    /// [`Compute::phase_threads`] contiguous parts of at least `min_part` items and runs
    /// `job(offset, part)` for each, the first on the calling thread; returns when all are
    /// done. With one part (few items, one thread) it runs inline. Each part sees only its
    /// own items, so the result does not depend on how they were split.
    pub fn parts<T: Send>(
        &self,
        items: &mut [T],
        min_part: usize,
        job: impl Fn(usize, &mut [T]) + Sync,
    ) {
        let n = items.len();
        let parts = self.phase_threads.min(n.div_ceil(min_part.max(1))).max(1);
        if parts == 1 {
            job(0, items);
            return;
        }
        let per = n.div_ceil(parts);
        let job = &job;
        self.scope(|scope| {
            let mut chunks = items.chunks_mut(per).enumerate();
            let first = chunks.next();
            for (i, part) in chunks {
                scope.spawn(move || job(i * per, part));
            }
            if let Some((_, part)) = first {
                job(0, part);
            }
        });
    }

    /// [`Compute::parts`] over two lists of the same length, split alike: `job(offset, a,
    /// b)` sees the items of both at the same positions.
    pub fn parts_zip<A: Send, B: Send>(
        &self,
        a: &mut [A],
        b: &mut [B],
        min_part: usize,
        job: impl Fn(usize, &mut [A], &mut [B]) + Sync,
    ) {
        debug_assert_eq!(a.len(), b.len());
        let n = a.len().min(b.len());
        let (a, b) = (&mut a[..n], &mut b[..n]);
        let parts = self.phase_threads.min(n.div_ceil(min_part.max(1))).max(1);
        if parts == 1 {
            job(0, a, b);
            return;
        }
        let per = n.div_ceil(parts);
        let job = &job;
        self.scope(|scope| {
            let mut chunks = a.chunks_mut(per).zip(b.chunks_mut(per)).enumerate();
            let first = chunks.next();
            for (i, (a, b)) in chunks {
                scope.spawn(move || job(i * per, a, b));
            }
            if let Some((_, (a, b))) = first {
                job(0, a, b);
            }
        });
    }

    /// A scheduler that runs every job inline at submission, for deterministic tests.
    pub fn inline() -> Self {
        Compute::new(Arc::new(InlineScheduler))
    }

    /// The scheduler behind this handle.
    pub fn scheduler(&self) -> &dyn Scheduler {
        &*self.scheduler
    }

    /// See [`Scheduler::release_memory`].
    pub fn release_memory(&self) {
        self.scheduler.release_memory();
    }

    /// See [`Scheduler::background_queued`].
    pub fn background_queued(&self) -> usize {
        self.scheduler.background_queued()
    }

    /// Queues a background job; see [`Scheduler::spawn_background`].
    pub fn spawn_background(&self, priority: u32, job: impl FnOnce() + Send + 'static) {
        self.scheduler
            .spawn_background(priority, Self::with_game_data(job));
    }

    /// Runs `job` at once on a thread of its own at the calling thread's OS priority (inline
    /// when this scheduler runs jobs inline): rare, short work a waiting player needs. As a
    /// background job it would queue behind the others and run at the workers' lower
    /// priority, which gets almost no CPU time on a busy host. Without a thread it becomes a
    /// background job.
    pub fn spawn_prompt(&self, name: &str, job: impl FnOnce() + Send + 'static) {
        let job = Self::with_game_data(job);
        if self.scheduler.workers() == 0 {
            job();
            return;
        }
        let slot = Arc::new(Mutex::new(Some(job)));
        let taken = Arc::clone(&slot);
        let body: Job = Box::new(move || {
            let job = taken.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(job) = job {
                job();
            }
        });
        if let Err(e) = self.scheduler.spawn_thread(name.to_owned(), body) {
            log::debug!("Cannot start the thread {name}, running it as a background job: {e}");
            let job = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(job) = job {
                self.scheduler.spawn_background(0, job);
            }
        }
    }

    /// Queues a background job that runs plugin code; see [`Scheduler::spawn_plugin`].
    pub fn spawn_plugin(&self, priority: u32, job: impl FnOnce() + Send + 'static) {
        self.scheduler
            .spawn_plugin(priority, Self::with_game_data(job));
    }

    /// `job` with the calling thread's game data bound while it runs.
    fn with_game_data(job: impl FnOnce() + Send + 'static) -> Job {
        let game = soulshale_game::player::play::bound_game_data();
        Box::new(move || {
            let _game = soulshale_game::player::play::bind_game_data(game);
            job();
        })
    }

    /// Runs `job(0)`, …, `job(n - 1)` on [`Compute::phase_threads`] threads (the calling
    /// thread included) and returns when all are done. The indices are handed out one by one,
    /// so uneven jobs balance out.
    pub fn for_each(&self, n: usize, job: &(dyn Fn(usize) + Sync)) {
        let workers = self.phase_threads - 1;
        if n <= 1 || workers == 0 {
            for i in 0..n {
                job(i);
            }
            return;
        }
        let next = AtomicUsize::new(0);
        let run = || {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                job(i);
            }
        };
        self.scope(|scope| {
            for _ in 0..workers.min(n - 1) {
                scope.spawn(run);
            }
            run();
        });
    }

    /// Fork-join: jobs spawned on the scope may borrow from the caller and all of them have
    /// finished when `scope` returns. The calling thread helps with urgent jobs while it waits,
    /// so a scope never deadlocks, even with one worker. A panic in a job is re-raised here.
    pub fn scope<'env, F, T>(&self, f: F) -> T
    where
        F: for<'scope> FnOnce(&'scope Scope<'scope, 'env>) -> T,
    {
        let scope = Scope {
            compute: self,
            state: Arc::new(ScopeState::default()),
            _invariant: PhantomData,
            _env: PhantomData,
        };
        let result = panic::catch_unwind(AssertUnwindSafe(|| f(&scope)));
        scope.wait();
        let job_panic = scope
            .state
            .panic
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match (result, job_panic) {
            (Err(payload), _) | (Ok(_), Some(payload)) => panic::resume_unwind(payload),
            (Ok(value), None) => value,
        }
    }
}

/// A fork-join scope; see [`Compute::scope`].
pub struct Scope<'scope, 'env: 'scope> {
    compute: &'scope Compute,
    state: Arc<ScopeState>,
    _invariant: PhantomData<&'scope mut &'scope ()>,
    _env: PhantomData<&'env mut &'env ()>,
}

impl fmt::Debug for Scope<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope")
            .field("pending", &self.state.pending.load(Ordering::Relaxed))
            .finish()
    }
}

#[derive(Default)]
struct ScopeState {
    pending: AtomicUsize,
    panic: Mutex<Option<Box<dyn Any + Send>>>,
    lock: Mutex<()>,
    done: Condvar,
}

impl<'scope> Scope<'scope, '_> {
    /// Runs `job` as an urgent job of this scope.
    pub fn spawn(&self, job: impl FnOnce() + Send + 'scope) {
        let job = self.wrap(job);
        self.compute.scheduler.spawn_urgent(job);
    }

    /// Wraps `job` as a job of this scope: counted, its panic kept, the game data bound.
    fn wrap(&self, job: impl FnOnce() + Send + 'scope) -> Job {
        self.state.pending.fetch_add(1, Ordering::AcqRel);
        let state = Arc::clone(&self.state);
        // The job reads the game data of the server that forks.
        let game = soulshale_game::player::play::bound_game_data();
        let job: Box<dyn FnOnce() + Send + 'scope> = Box::new(move || {
            let _game = soulshale_game::player::play::bind_game_data(game);
            if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(job)) {
                let mut slot = state.panic.lock().unwrap_or_else(PoisonError::into_inner);
                slot.get_or_insert(payload);
            }
            if state.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _guard = state.lock.lock().unwrap_or_else(PoisonError::into_inner);
                state.done.notify_all();
            }
        });
        // SAFETY: `Compute::scope` does not return (not even by unwinding) before `pending` is
        // back to zero, i.e. before this job has run to completion. Everything the job borrows
        // for `'scope` therefore outlives it, so erasing the lifetime is sound.
        unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + 'scope>, Job>(job) }
    }

    fn wait(&self) {
        while self.state.pending.load(Ordering::Acquire) != 0 {
            if self.compute.scheduler.help() {
                continue;
            }
            let guard = self
                .state
                .lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if self.state.pending.load(Ordering::Acquire) == 0 {
                break;
            }
            // Short timeout: new urgent jobs we could help with do not notify this condvar.
            let _ = self
                .state
                .done
                .wait_timeout(guard, Duration::from_micros(200));
        }
    }
}

impl<'scope, 'env> Scope<'scope, 'env> {
    /// Reserves up to `want` threads for a gang of this scope ([`Scheduler::reserve_gang`]):
    /// the jobs given to [`Gang::spawn`] run at the same time, each on a thread of its own,
    /// so they may wait for each other. A gang of 0 threads runs nothing in parallel.
    pub fn gang(&self, want: usize) -> Gang<'_, 'scope, 'env> {
        Gang {
            scope: self,
            reserved: self.compute.scheduler.reserve_gang(want),
        }
    }
}

/// Threads reserved for a gang of a scope ([`Scope::gang`]); dropped unused, they are free
/// again.
pub struct Gang<'g, 'scope, 'env: 'scope> {
    scope: &'g Scope<'scope, 'env>,
    reserved: usize,
}

impl<'scope> Gang<'_, 'scope, '_> {
    /// The threads reserved.
    pub fn threads(&self) -> usize {
        self.reserved
    }

    /// Runs `jobs` (at most [`Self::threads`]) at the same time, each on a reserved thread.
    pub fn spawn(mut self, jobs: Vec<Box<dyn FnOnce() + Send + 'scope>>) {
        let jobs = jobs.into_iter().map(|job| self.scope.wrap(job)).collect();
        let reserved = std::mem::take(&mut self.reserved);
        self.scope.compute.scheduler.spawn_gang(jobs, reserved);
    }
}

impl Drop for Gang<'_, '_, '_> {
    fn drop(&mut self) {
        if self.reserved > 0 {
            self.scope
                .compute
                .scheduler
                .spawn_gang(Vec::new(), std::mem::take(&mut self.reserved));
        }
    }
}

impl fmt::Debug for Gang<'_, '_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gang")
            .field("reserved", &self.reserved)
            .finish()
    }
}

/// Runs every job inline in submission order: deterministic, no threads (test mode).
#[derive(Debug)]
pub struct InlineScheduler;

impl Scheduler for InlineScheduler {
    fn workers(&self) -> usize {
        0
    }
    fn spawn_urgent(&self, job: Job) {
        job();
    }
    fn spawn_background(&self, _priority: u32, job: Job) {
        job();
    }
    fn help(&self) -> bool {
        false
    }
    fn spawn_thread(&self, name: String, body: Job) -> io::Result<JoinHandle<()>> {
        soulshale_platform::thread::named(name).spawn(body)
    }
    fn shutdown(&self) {}
}

/// The built-in compute pool: a fixed set of workers and tick helpers over one urgent FIFO and
/// one background priority heap.
pub struct ComputePool {
    shared: Arc<Shared>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    count: usize,
}

/// What a pool thread runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Background jobs, at the workers' priority; urgent jobs too in a pool without helpers.
    Worker,
    /// Urgent jobs only, at the priority the pool was started with.
    Helper,
    /// Jobs of [`Scheduler::spawn_plugin`] only, at the priority the pool was started with.
    Plugin,
}

impl ComputePool {
    /// Starts the plugin threads unless they run: false if they cannot, or not yet (asked
    /// from a thread at the workers' lowered priority, which they would inherit; the job
    /// runs as a background job then).
    fn start_plugin_threads(&self) -> bool {
        match self.shared.plugin_state.load(Ordering::Acquire) {
            PLUGIN_THREADS_RUNNING => return true,
            PLUGIN_THREADS_FAILED => return false,
            _ if LOWERED.get() => return false,
            _ => {}
        }
        let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
        let state = self.shared.plugin_state.load(Ordering::Acquire);
        if state != PLUGIN_THREADS_IDLE {
            return state == PLUGIN_THREADS_RUNNING;
        }
        let mut started = 0;
        for index in 0..self.shared.plugin_threads {
            // They outlive the worker generations of `release_memory`.
            match spawn_thread(&self.shared, Role::Plugin, index, 0) {
                Ok(handle) => {
                    workers.push(handle);
                    started += 1;
                }
                Err(e) => {
                    log::warn!("Cannot start the plugin compute threads: {e}");
                    break;
                }
            }
        }
        let state = if started > 0 {
            PLUGIN_THREADS_RUNNING
        } else {
            PLUGIN_THREADS_FAILED
        };
        self.shared.plugin_state.store(state, Ordering::Release);
        started > 0
    }
}

impl fmt::Debug for ComputePool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputePool")
            .field("workers", &self.count)
            .field("helpers", &self.shared.helpers)
            .finish()
    }
}

struct Shared {
    queues: Mutex<Queues>,
    /// Wakes workers (background jobs, and urgent ones without helpers).
    available: Condvar,
    /// Wakes tick helpers (urgent jobs).
    urgent_ready: Condvar,
    /// Wakes the plugin threads ([`Scheduler::spawn_plugin`]).
    plugin_ready: Condvar,
    /// Plugin threads; 0 = plugin jobs are background jobs (the workers keep the normal
    /// priority, or a pool without a budget).
    plugin_threads: usize,
    /// Whether the plugin threads run: started with the first plugin job, so a server without
    /// plugin code has none ([`PLUGIN_THREADS_IDLE`] and the others).
    plugin_state: AtomicU8,
    /// Tick helpers; 0 = the workers take the urgent jobs.
    helpers: usize,
    /// Decides when background jobs may start ([`Budget::background_wait`]).
    budget: Option<Arc<Budget>>,
}

#[derive(Default)]
struct Queues {
    urgent: VecDeque<Job>,
    /// Jobs of a gang: tick helpers take them before any other ([`Scheduler::spawn_gang`]).
    gang: VecDeque<Job>,
    /// Tick helpers waiting for work.
    idle_helpers: usize,
    /// Idle tick helpers promised to a gang (they take no urgent job meanwhile).
    reserved: usize,
    background: BinaryHeap<BackgroundJob>,
    /// Jobs of [`Scheduler::spawn_plugin`] while the pool has plugin threads.
    plugin: BinaryHeap<BackgroundJob>,
    next_seq: u64,
    stopping: bool,
    /// Workers started before this generation end after their job
    /// ([`Scheduler::release_memory`]).
    generation: u64,
    /// Jobs taken by workers of the current generation.
    jobs_taken: u64,
}

struct BackgroundJob {
    priority: u32,
    seq: u64,
    job: Job,
}

impl PartialEq for BackgroundJob {
    fn eq(&self, other: &Self) -> bool {
        (self.priority, self.seq) == (other.priority, other.seq)
    }
}
impl Eq for BackgroundJob {}
impl PartialOrd for BackgroundJob {
    fn partial_cmp(&self, other: &Self) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for BackgroundJob {
    /// `BinaryHeap` is a max-heap: the lowest priority number and then the oldest job is
    /// the greatest.
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        (other.priority, other.seq).cmp(&(self.priority, self.seq))
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ComputePool {
    /// Starts a pool with `workers` threads (at least one) that also run the urgent jobs.
    pub fn new(workers: usize) -> io::Result<ComputePool> {
        Self::start(workers, 0, None)
    }

    /// Starts a pool whose background jobs wait for `budget` ([`Budget::background_wait`]) and
    /// run at its worker priority, with `helpers` tick helpers for the urgent jobs (0 = the
    /// workers run them).
    pub fn with_budget(
        workers: usize,
        helpers: usize,
        budget: Arc<Budget>,
    ) -> io::Result<ComputePool> {
        Self::start(workers, helpers, Some(budget))
    }

    fn start(
        workers: usize,
        helpers: usize,
        budget: Option<Arc<Budget>>,
    ) -> io::Result<ComputePool> {
        let count = workers.max(1);
        // As many plugin threads as workers, at the normal priority (see
        // `start_plugin_threads`).
        let plugin_threads = if budget.as_ref().is_some_and(|b| b.lowers_workers()) {
            count
        } else {
            0
        };
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues::default()),
            available: Condvar::new(),
            urgent_ready: Condvar::new(),
            plugin_ready: Condvar::new(),
            plugin_threads,
            plugin_state: AtomicU8::new(PLUGIN_THREADS_IDLE),
            helpers,
            budget,
        });
        if let Some(budget) = &shared.budget {
            let weak = Arc::downgrade(&shared);
            budget.set_wake(Box::new(move || {
                if let Some(shared) = weak.upgrade() {
                    // Under the lock: a worker that just found the budget closed is waiting
                    // before this notification can happen.
                    let _queues = shared.lock();
                    shared.available.notify_all();
                    shared.plugin_ready.notify_all();
                }
            }));
            let weak = Arc::downgrade(&shared);
            budget.add_idle_waker(Box::new(move || {
                if let Some(shared) = weak.upgrade() {
                    let _queues = shared.lock();
                    shared.available.notify_all();
                    shared.urgent_ready.notify_all();
                    shared.plugin_ready.notify_all();
                }
            }));
        }
        let handles = spawn_threads(&shared, count, 0)?;
        Ok(ComputePool {
            shared,
            workers: Mutex::new(handles),
            count,
        })
    }
}

/// No plugin job came yet: the plugin threads are not started.
const PLUGIN_THREADS_IDLE: u8 = 0;
/// The plugin threads run.
const PLUGIN_THREADS_RUNNING: u8 = 1;
/// The plugin threads could not start: plugin jobs are background jobs.
const PLUGIN_THREADS_FAILED: u8 = 2;

thread_local! {
    /// Whether this thread runs at the workers' lowered priority: threads it starts would
    /// inherit it.
    static LOWERED: Cell<bool> = const { Cell::new(false) };
}

/// Starts the `workers` workers and the tick helpers of `generation`.
fn spawn_threads(
    shared: &Arc<Shared>,
    workers: usize,
    generation: u64,
) -> io::Result<Vec<JoinHandle<()>>> {
    let roles = (0..workers)
        .map(|index| (Role::Worker, index))
        .chain((0..shared.helpers).map(|index| (Role::Helper, index)));
    roles
        .map(|(role, index)| spawn_thread(shared, role, index, generation))
        .collect()
}

/// Starts thread `index` of `role` and `generation`.
fn spawn_thread(
    shared: &Arc<Shared>,
    role: Role,
    index: usize,
    generation: u64,
) -> io::Result<JoinHandle<()>> {
    let shared = Arc::clone(shared);
    let name = match role {
        Role::Worker => format!("Compute #{index}"),
        Role::Helper => format!("Tick helper #{index}"),
        Role::Plugin => format!("Plugin compute #{index}"),
    };
    soulshale_platform::thread::named(name).spawn(move || match role {
        Role::Worker => {
            if let Some(budget) = &shared.budget {
                budget.worker_started();
                LOWERED.set(budget.lowers_workers());
            }
            worker(&shared, generation);
        }
        Role::Helper => helper(&shared, generation),
        Role::Plugin => plugin_worker(&shared),
    })
}

/// A tick helper: runs gang jobs and urgent jobs as they come. While helpers are reserved
/// for a gang, it takes urgent jobs only if enough other helpers stay idle for the gang.
fn helper(shared: &Shared, generation: u64) {
    let mut queues = shared.lock();
    loop {
        if queues.generation != generation {
            return;
        }
        let job = match queues.gang.pop_front() {
            Some(job) => Some(job),
            None if queues.idle_helpers >= queues.reserved => queues.urgent.pop_front(),
            None => None,
        };
        match job {
            Some(job) => {
                queues.jobs_taken += 1;
                drop(queues);
                run_job(job);
                queues = shared.lock();
            }
            None if queues.stopping => return,
            None if release_due(shared) => {
                drop(queues);
                release_thread_memory(shared);
                queues = shared.lock();
            }
            None => {
                queues.idle_helpers += 1;
                queues = shared
                    .urgent_ready
                    .wait(queues)
                    .unwrap_or_else(PoisonError::into_inner);
                queues.idle_helpers -= 1;
            }
        }
    }
}

fn worker(shared: &Shared, generation: u64) {
    let mut queues = shared.lock();
    loop {
        if queues.generation != generation {
            // Replaced by a fresh thread: ending this one frees what it kept.
            return;
        }
        let urgent = if shared.helpers == 0 {
            queues.urgent.pop_front()
        } else {
            None
        };
        let job = match urgent {
            Some(job) => job,
            None if !queues.background.is_empty()
                && let Some(wait) = shared.budget.as_ref().and_then(|b| b.background_wait()) =>
            {
                queues = shared
                    .available
                    .wait_timeout(queues, wait)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                continue;
            }
            None => match queues.background.pop() {
                Some(background) => background.job,
                None if queues.stopping => return,
                None if release_due(shared) => {
                    drop(queues);
                    release_thread_memory(shared);
                    queues = shared.lock();
                    continue;
                }
                None => {
                    queues = shared
                        .available
                        .wait(queues)
                        .unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
            },
        };
        queues.jobs_taken += 1;
        drop(queues);
        run_job(job);
        queues = shared.lock();
    }
}

/// A plugin thread: runs the jobs of [`Scheduler::spawn_plugin`] when the budget lets
/// background jobs start, like a worker but at the normal priority.
fn plugin_worker(shared: &Shared) {
    let mut queues = shared.lock();
    loop {
        if !queues.plugin.is_empty()
            && let Some(wait) = shared.budget.as_ref().and_then(|b| b.background_wait())
        {
            queues = shared
                .plugin_ready
                .wait_timeout(queues, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        match queues.plugin.pop() {
            Some(background) => {
                drop(queues);
                run_job(background.job);
                queues = shared.lock();
            }
            None if queues.stopping => return,
            None if release_due(shared) => {
                drop(queues);
                release_thread_memory(shared);
                queues = shared.lock();
            }
            None => {
                queues = shared
                    .plugin_ready
                    .wait(queues)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }
}

/// Whether this thread, out of work, should first hand back what its allocator heap keeps
/// ([`Budget::release_thread_memory`]).
fn release_due(shared: &Shared) -> bool {
    shared
        .budget
        .as_ref()
        .is_some_and(|budget| budget.thread_release_due())
}

/// See [`release_due`]; runs without the queue lock.
fn release_thread_memory(shared: &Shared) {
    if let Some(budget) = &shared.budget {
        budget.release_thread_memory();
    }
}

fn run_job(job: Job) {
    if panic::catch_unwind(AssertUnwindSafe(job)).is_err() {
        log::error!("A compute job panicked; the job was dropped");
    }
}

impl Scheduler for ComputePool {
    fn workers(&self) -> usize {
        self.count
    }

    fn phase_helpers(&self) -> usize {
        match self.shared.helpers {
            0 => self.count,
            helpers => helpers,
        }
    }

    fn spawn_urgent(&self, job: Job) {
        self.shared.lock().urgent.push_back(job);
        if self.shared.helpers == 0 {
            self.shared.available.notify_one();
        } else {
            self.shared.urgent_ready.notify_one();
        }
    }

    fn spawn_background(&self, priority: u32, job: Job) {
        let mut queues = self.shared.lock();
        let seq = queues.next_seq;
        queues.next_seq += 1;
        queues.background.push(BackgroundJob { priority, seq, job });
        drop(queues);
        self.shared.available.notify_one();
    }

    fn spawn_plugin(&self, priority: u32, job: Job) {
        if self.shared.plugin_threads == 0 || !self.start_plugin_threads() {
            self.spawn_background(priority, job);
            return;
        }
        let mut queues = self.shared.lock();
        let seq = queues.next_seq;
        queues.next_seq += 1;
        queues.plugin.push(BackgroundJob { priority, seq, job });
        drop(queues);
        self.shared.plugin_ready.notify_one();
    }

    fn reserve_gang(&self, want: usize) -> usize {
        if self.shared.helpers == 0 {
            return 0;
        }
        let mut queues = self.shared.lock();
        let free = queues
            .idle_helpers
            .saturating_sub(queues.reserved + queues.gang.len());
        let granted = want.min(free);
        queues.reserved += granted;
        granted
    }

    fn spawn_gang(&self, jobs: Vec<Job>, reserved: usize) {
        let mut queues = self.shared.lock();
        queues.reserved = queues.reserved.saturating_sub(reserved);
        let mut overflow = Vec::new();
        for (i, job) in jobs.into_iter().enumerate() {
            if i < reserved {
                queues.gang.push_back(job);
            } else {
                overflow.push(job);
            }
        }
        queues.urgent.extend(overflow);
        drop(queues);
        self.shared.urgent_ready.notify_all();
    }

    fn help(&self) -> bool {
        let job = self.shared.lock().urgent.pop_front();
        match job {
            Some(job) => {
                // Scope jobs catch their own panics; this only guards foreign urgent jobs.
                run_job(job);
                true
            }
            None => false,
        }
    }

    fn background_queued(&self) -> usize {
        let queues = self.shared.lock();
        queues.background.len() + queues.plugin.len()
    }

    fn spawn_thread(&self, name: String, body: Job) -> io::Result<JoinHandle<()>> {
        soulshale_platform::thread::named(name).spawn(body)
    }

    fn release_memory(&self) {
        let mut workers = self.workers.lock().unwrap_or_else(PoisonError::into_inner);
        let mut queues = self.shared.lock();
        if queues.jobs_taken == 0 || queues.stopping {
            // Fresh threads keep nothing.
            return;
        }
        // Fresh workers first (they wait for the queue lock held here); the old ones are
        // only retired once all of them exist, and end after the job they run.
        let generation = queues.generation + 1;
        match spawn_threads(&self.shared, self.count, generation) {
            Ok(fresh) => {
                queues.generation = generation;
                queues.jobs_taken = 0;
                workers.retain(|worker| !worker.is_finished());
                workers.extend(fresh);
            }
            // Those that did start end at once: their generation never begins.
            Err(e) => log::warn!("Cannot replace the compute workers: {e}"),
        }
        drop(queues);
        self.shared.available.notify_all();
        self.shared.urgent_ready.notify_all();
    }

    fn shutdown(&self) {
        self.shared.lock().stopping = true;
        self.shared.available.notify_all();
        self.shared.urgent_ready.notify_all();
        self.shared.plugin_ready.notify_all();
        let handles =
            std::mem::take(&mut *self.workers.lock().unwrap_or_else(PoisonError::into_inner));
        for handle in handles {
            let _ = handle.join();
        }
    }
}
