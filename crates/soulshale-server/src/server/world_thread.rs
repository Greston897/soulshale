//! The thread of a world in parallel mode: ticks on command, runs the world's tasks in between,
//! and keeps a world whose tick panicked until the stop saves it.

use soulshale_platform::thread::mailbox::{self, Receiver, Sender};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SendError;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{SaveDone, Server, ServerMsg, StartError, Worlds, crash, lent};
use crate::budget::Budget;
use crate::compute::Compute;
use crate::global::Global;
use crate::watchdog::Heartbeat;
use crate::world::{ServerWorld, TickContext, WorldId, WorldTask};

/// One slot of [`Worlds::Parallel`]: the overworld (`WorldId(0)`) lives on the server thread
/// and ticks inline while the other dimensions run on their own threads.
pub(super) enum ParallelWorld {
    Local(Box<ServerWorld>),
    Thread(WorldThread),
}

/// Completes one world's slot in [`SaveDone`] on drop, so a stopped, unloaded or crashed world
/// never leaves `save-all` or backup callbacks waiting forever.
pub(super) struct SaveTicket(pub(super) Option<Arc<SaveDone>>);

impl Drop for SaveTicket {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            done.world_saved();
        }
    }
}

pub(super) type GatherPending<T, F> = (Vec<Option<T>>, usize, Option<F>);

/// Completes one world's slot in [`Server::gather_worlds`], including when its task is dropped
/// on unload, crash or panic.
pub(super) struct GatherTicket<T, F: FnOnce(Vec<T>)> {
    state: Arc<Mutex<GatherPending<T, F>>>,
    index: usize,
    done: bool,
}

impl<T, F: FnOnce(Vec<T>)> GatherTicket<T, F> {
    pub(super) fn new(state: Arc<Mutex<GatherPending<T, F>>>, index: usize) -> Self {
        Self {
            state,
            index,
            done: false,
        }
    }

    pub(super) fn finish(mut self, value: T) {
        self.done = true;
        self.complete(Some(value));
    }

    fn complete(&self, value: Option<T>) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = s.0.get_mut(self.index) {
            *slot = value;
        }
        s.1 = s.1.saturating_sub(1);
        if s.1 == 0
            && let Some(then) = s.2.take()
        {
            let results = std::mem::take(&mut s.0).into_iter().flatten().collect();
            drop(s);
            then(results);
        }
    }
}

impl<T, F: FnOnce(Vec<T>)> Drop for GatherTicket<T, F> {
    fn drop(&mut self) {
        if !self.done {
            self.complete(None);
        }
    }
}

/// What the server sends a world thread.
pub(super) enum WorldMsg {
    Tick {
        tick: u64,
        /// The game time when the tick began ([`TickContext::packet_time`]).
        packet_time: i64,
        runs_normally: bool,
        /// When the tick should end (clock nanoseconds).
        deadline: u64,
    },
    Task(WorldTask),
    /// Advances a running save round during a held/paused tick without bumping `activity`.
    StepSave {
        budget: Duration,
        seq: u64,
    },
    /// Asks an idle thread that did work since its last release to hand back allocator memory.
    ReleaseMemory,
    /// Lends the world to the server thread for global plugin callbacks and waits until it is
    /// given back ([`lent`]).
    Lend(std::sync::mpsc::Sender<lent::LentWorld>),
    /// Saves (chunks only with `save`) and ends the thread.
    Stop {
        save: bool,
    },
}

/// Sender to a world thread that records non-tick activity so the server can skip ticking an
/// idle world without racing against incoming tasks or wakers.
#[derive(Clone)]
pub(super) struct WorldSender {
    tx: Sender<WorldMsg>,
    /// Incremented before and after every non-tick send; even when no wake is in flight.
    activity: Arc<AtomicU64>,
}

impl WorldSender {
    fn new(tx: Sender<WorldMsg>) -> WorldSender {
        WorldSender {
            tx,
            activity: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(super) fn send(&self, msg: WorldMsg) -> Result<(), SendError<WorldMsg>> {
        self.activity.fetch_add(1, Ordering::SeqCst);
        let result = self.tx.send(msg);
        self.activity.fetch_add(1, Ordering::SeqCst);
        result
    }

    /// Sends a maintenance message (`StepSave`, `ReleaseMemory`) that cannot make an idle world
    /// active, so it leaves `activity` unchanged.
    pub(super) fn send_maintenance(&self, msg: WorldMsg) -> Result<(), SendError<WorldMsg>> {
        self.tx.send(msg)
    }

    pub(super) fn send_tick(&self, msg: WorldMsg) -> u64 {
        let seq = self.activity.load(Ordering::SeqCst);
        let _ = self.tx.send(msg);
        seq
    }

    pub(super) fn activity(&self) -> u64 {
        self.activity.load(Ordering::SeqCst)
    }
}

pub(super) struct WorldThread {
    pub(super) sender: WorldSender,
    /// When `Some(seq)`, the world finished its last tick idle and `seq` was `sender`'s
    /// activity counter when that tick was dispatched.
    pub(super) idle_at: Option<u64>,
    /// `sender`'s activity counter when the in-flight tick was dispatched.
    pub(super) pending_seq: u64,
    /// Even `activity` counter at which the world had no actionable save work; `u64::MAX` when
    /// unknown or after a tick starts.
    pub(super) save_clean_at: Arc<AtomicU64>,
    /// A `WorldMsg::Tick` is currently in flight on this thread.
    pub(super) ticking: bool,
    /// The thread panicked and entered [`crashed_loop`].
    pub(super) crashed: bool,
    /// Ends with an error when the world could not be saved after a crash.
    pub(super) handle: JoinHandle<()>,
}

/// Clears the flag when the world thread exits so [`Budget`] reaps its idle waker.
struct Alive(Arc<AtomicBool>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) fn spawn_world_thread(
    mut world: ServerWorld,
    compute: &Compute,
    budget: &Arc<Budget>,
    global: &Arc<Global>,
    server: Sender<ServerMsg>,
    heartbeat: Arc<Heartbeat>,
) -> Result<WorldThread, StartError> {
    let (raw_sender, receiver) = mailbox::channel::<WorldMsg>();
    let sender = WorldSender::new(raw_sender);
    let wake = sender.clone();
    world.set_chunk_waker(Arc::new(move || {
        let _ = wake.send(WorldMsg::Task(Box::new(ServerWorld::pump_chunks)));
    }));
    let save_clean_at = Arc::new(AtomicU64::new(u64::MAX));
    let dirty = Arc::new(AtomicBool::new(true));
    let alive = Arc::new(AtomicBool::new(true));
    let name = format!("World {}", world.dimension());
    let crash_context = format!("Ticking world {}", world.dimension());
    let id = world.id();
    let frame = Arc::clone(world.frame());
    // Boxed and in an `Option`, so a lend can move it to the server thread and back cheaply.
    let mut world = Some(Box::new(world));
    let thread_compute = compute.clone();
    let global = Arc::clone(global);
    let thread_budget = Arc::clone(budget);
    let thread_save_clean = Arc::clone(&save_clean_at);
    let thread_dirty = Arc::clone(&dirty);
    let thread_alive = Arc::clone(&alive);
    let body = move || {
        let _alive = Alive(thread_alive);
        soulshale_game::player::play::set_thread_game_data(Arc::clone(global.world.game_cell()));
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            world_loop(
                &mut world,
                &receiver,
                &server,
                &thread_compute,
                &thread_budget,
                &global,
                &frame,
                &heartbeat,
                &thread_save_clean,
                &thread_dirty,
            );
        }));
        if let Err(payload) = result {
            heartbeat.leave();
            crash::report(
                frame.operator.dir(),
                &global.edge.version,
                &crash_context,
                payload.as_ref(),
            );
            let _ = server.send(ServerMsg::WorldCrashed(id));
            if let Some(world) = world.as_deref_mut() {
                crashed_loop(world, &receiver, &server, &global);
            }
        }
    };
    let handle = compute
        .scheduler()
        .spawn_thread(name, Box::new(body))
        .map_err(|e| StartError::Io(format!("cannot start a world thread: {e}")))?;
    // A paused or idle world gets no ticks: wake it only if it ran work since its last release.
    let idle = sender.clone();
    budget.add_cancellable_idle_waker(Box::new(move || {
        if !alive.load(Ordering::Acquire) {
            return false;
        }
        if !dirty.load(Ordering::SeqCst) {
            return true;
        }
        idle.send_maintenance(WorldMsg::ReleaseMemory).is_ok()
    }));
    Ok(WorldThread {
        sender,
        idle_at: None,
        pending_seq: 0,
        save_clean_at,
        ticking: false,
        crashed: false,
        handle,
    })
}

/// The loop of a world thread: ticks on command and runs the world's tasks in between. Ends
/// when the world does not come back from a lend (it always does: see [`lent::lend`]).
#[allow(
    clippy::too_many_arguments,
    reason = "shared state, frame and atomic flags are separate parameters"
)]
fn world_loop(
    slot: &mut Option<Box<ServerWorld>>,
    receiver: &Receiver<WorldMsg>,
    server: &Sender<ServerMsg>,
    compute: &Compute,
    budget: &Budget,
    global: &Global,
    frame: &Arc<crate::frame::Frame>,
    heartbeat: &Heartbeat,
    save_clean_at: &AtomicU64,
    dirty: &AtomicBool,
) {
    for msg in receiver {
        if matches!(msg, WorldMsg::ReleaseMemory) {
            release_if_due(budget, dirty);
            continue;
        }
        heartbeat.enter(&global.ticking.clock);
        let Some(world) = slot.as_deref_mut() else {
            heartbeat.leave();
            return;
        };
        match msg {
            WorldMsg::Tick {
                tick,
                packet_time,
                runs_normally,
                deadline,
            } => {
                dirty.store(true, Ordering::SeqCst);
                let mut outbox = Vec::new();
                let mut ctx = TickContext::new(
                    world.id(),
                    tick,
                    packet_time,
                    runs_normally,
                    deadline,
                    compute,
                    global,
                    frame,
                    &mut outbox,
                );
                world.tick(&mut ctx);
                let _ = server.send(ServerMsg::WorldTicked(world.id(), outbox, world.is_idle()));
            }
            WorldMsg::Task(task) => {
                dirty.store(true, Ordering::SeqCst);
                task(world);
            }
            WorldMsg::StepSave { budget: left, seq } => {
                if world.has_actionable_save() {
                    dirty.store(true, Ordering::SeqCst);
                    world.step_save_round(left);
                }
                if !world.has_actionable_save() && seq.is_multiple_of(2) {
                    save_clean_at.store(seq, Ordering::SeqCst);
                }
            }
            WorldMsg::Lend(reply) => {
                dirty.store(true, Ordering::SeqCst);
                if let Some(lent) = slot.take() {
                    *slot = lent::lend(lent, reply, || heartbeat.leave());
                }
            }
            WorldMsg::ReleaseMemory => {}
            WorldMsg::Stop { save } => {
                world.stop(global, frame, save);
                heartbeat.leave();
                return;
            }
        }
        heartbeat.leave();
        release_if_due(budget, dirty);
    }
}

fn release_if_due(budget: &Budget, dirty: &AtomicBool) {
    if budget.thread_release_due() {
        budget.release_thread_memory();
        dirty.store(false, Ordering::Release);
    }
}

impl Server {
    /// Waits for `remaining` in-flight parallel world ticks, ignoring stale completions or
    /// crashes from worlds that were not dispatched in this tick.
    pub(super) fn wait_parallel_worlds(
        &mut self,
        mut remaining: usize,
        outboxes: &mut [Vec<(WorldId, WorldTask)>],
    ) {
        while remaining > 0 {
            let Ok(msg) = self.receiver.recv() else {
                break;
            };
            match msg {
                ServerMsg::WorldTicked(id, outbox, idle) => {
                    let matched = if let Worlds::Parallel(slots) = &mut self.worlds
                        && let Some(Some(ParallelWorld::Thread(thread))) = slots.get_mut(id.index())
                        && std::mem::take(&mut thread.ticking)
                    {
                        if idle && thread.pending_seq.is_multiple_of(2) {
                            thread.idle_at = Some(thread.pending_seq);
                            thread
                                .save_clean_at
                                .store(thread.pending_seq, Ordering::Relaxed);
                        }
                        true
                    } else {
                        false
                    };
                    if matched {
                        if let Some(slot) = outboxes.get_mut(id.index()) {
                            *slot = outbox;
                        }
                        remaining -= 1;
                    } else {
                        log::warn!("Unexpected tick completion of world {}", id.0);
                    }
                }
                ServerMsg::WorldCrashed(id) => {
                    self.world_crashed(id);
                    if let Worlds::Parallel(slots) = &mut self.worlds
                        && let Some(Some(ParallelWorld::Thread(thread))) = slots.get_mut(id.index())
                        && std::mem::take(&mut thread.ticking)
                    {
                        remaining -= 1;
                    }
                }
                other => self.global_queue.push_back(other),
            }
        }
    }
}

/// After a panic the world neither ticks nor runs tasks any more; the server stops, and the
/// stop saves the world as it was at the crash, like Vanilla's `stopServer` after a crashed
/// tick. A panic of that save ends the thread with an error, so the shutdown can say the world
/// was not saved.
fn crashed_loop(
    world: &mut ServerWorld,
    receiver: &Receiver<WorldMsg>,
    server: &Sender<ServerMsg>,
    global: &Global,
) {
    for msg in receiver {
        match msg {
            // The server may have sent the tick before it saw the crash: it waits for an answer.
            WorldMsg::Tick { .. } => {
                let _ = server.send(ServerMsg::WorldTicked(world.id(), Vec::new(), false));
            }
            // A dropped reply tells the server the world is not lent.
            WorldMsg::Task(_)
            | WorldMsg::StepSave { .. }
            | WorldMsg::ReleaseMemory
            | WorldMsg::Lend(_) => {}
            WorldMsg::Stop { save } => {
                world.stop(global, &Arc::clone(world.frame()), save);
                return;
            }
        }
    }
}
