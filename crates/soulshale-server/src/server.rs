//! Startup, the tick loop (a port of Vanilla's `MinecraftServer.runServer`), world threads,
//! global phases, autosave, config reload and shutdown.
use soulshale_base::jcast;
use soulshale_platform::fs::{self, File};
use soulshale_platform::thread::mailbox::{Receiver, Sender};
use soulshale_platform::time::{Duration, Instant};
use std::collections::VecDeque;
use std::io::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::{fmt, io};

use soulshale_chunk::slots::{
    ChunkGeneratorProvider, ChunkStoreProvider, DimensionId, LightEngineProvider,
};
use soulshale_config::{Config, Profile, SOULSHALE_FILE, VanillaOr};
use soulshale_light::BfsLightEngineProvider;
use soulshale_storage::player_data::{
    PlayerDataStore, PlayerDataStoreProvider, PlayerDataWorld, PlayerFilesProvider,
};
use soulshale_storage::writer::FileWriter;
use soulshale_storage::{IoPool, RegionStoreProvider, StoreSettings, WorldFormat, WorldLayout};
use soulshale_world::chunks::SaveSettings;
use soulshale_world::entity::NetworkIds;
use soulshale_world::tracking::{ChunkTrackerProvider, EntityTrackerProvider};

use crate::compute::{Compute, ComputePool, Scheduler};
use crate::global::Global;
use crate::net::{NetState, VanillaPack};
use crate::player_list::{PlayerList, Uuid};
use crate::slot::{Origin, Slot, SlotError};
use crate::tick_rate::{NANOS_PER_SECOND, TickRateManager};
use crate::watchdog::{Heartbeat, ServerPhase, WatchState, Watchdog};
use crate::world::{ServerWorld, TickContext, WorldId, WorldTask};
use crate::{budget::Budget, clock::Clock};
use soulshale_net::VirtualOpener;

pub use soulshale_server_state::VANILLA_DIMENSIONS;

/// How far behind the server must be before "Can't keep up!" (plus 20 ticks).
const OVERLOADED_THRESHOLD: u64 = NANOS_PER_SECOND;
/// Ticks between the hand-backs of freed memory to the system ([`Budget::release_memory`]).
const MEMORY_RELEASE_TICKS: u64 = 600;
/// Compute pool priority of the hand-backs: before chunk jobs. On one core generation for
/// explorers never catches up, so a job behind chunk jobs never ran and freed memory stayed
/// resident for the whole time (#321); a hand-back takes a few milliseconds.
const MEMORY_RELEASE_PRIORITY: u32 = 0;
/// Minimum time between two "Can't keep up!" warnings (plus 100 ticks).
const OVERLOADED_WARNING_INTERVAL: u64 = 10 * NANOS_PER_SECOND;
/// Vanilla's autosave period in seconds of game time.
const AUTOSAVE_SECONDS: f32 = 300.0;

/// Work that runs on the server thread in the global pre-phase, with `&mut` to everything.
pub type GlobalTask = Box<dyn FnOnce(&mut Server) + Send + 'static>;

/// Work that runs once a save of every world is done.
pub type AfterSave = Box<dyn FnOnce() + Send + 'static>;

/// Counts the worlds of a save down; the last one runs the follow-up.
struct SaveDone {
    remaining: AtomicUsize,
    /// Waited for before the follow-up when the save flushes.
    writer: Option<FileWriter>,
    then: Mutex<Option<AfterSave>>,
    /// Told when every world saved ([`crate::ServerEvent::Saved`]).
    events: crate::events::Events,
}

impl SaveDone {
    pub(super) fn world_saved(&self) {
        if self.remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.finish();
        }
    }

    fn finish(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
        let then = self
            .then
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(then) = then {
            then();
        }
        self.events.saved(self.writer.is_some());
    }
}

enum ServerMsg {
    Console(String),
    Global(GlobalTask),
    Stop,
    /// A task for a world owned by the server thread (sequential mode).
    WorldTask(WorldId, WorldTask),
    /// A world thread finished its tick (parallel mode), with whether the world is idle.
    WorldTicked(WorldId, Vec<(WorldId, WorldTask)>, bool),
    /// A world thread panicked.
    WorldCrashed(WorldId),
    /// A login or a finished configuration waits in the network's arrivals: decided and
    /// placed between ticks, like Vanilla's `server.execute`.
    Arrivals,
}

#[derive(Clone)]
enum Route {
    Server,
    World(WorldSender),
}

/// How tasks reach each world, by world index; `None` for unloaded worlds.
type Routes = Arc<std::sync::RwLock<Vec<Option<Route>>>>;

/// Who owns the worlds, by world index; `None` for unloaded extra worlds.
enum Worlds {
    /// The server thread ticks all worlds one after another (exact Vanilla order).
    Sequential(Vec<Option<ServerWorld>>),
    /// `WorldId(0)` lives on the server thread; every other world has its own thread.
    Parallel(Vec<Option<ParallelWorld>>),
}

/// Puts a built world into the slot of its index: in parallel mode `WorldId(0)` stays on the
/// server thread and every other world gets its own thread; in sequential mode every world
/// uses the server thread.
#[allow(clippy::too_many_arguments, reason = "wires up separate parts")]
fn attach_world(
    worlds: &mut Worlds,
    routes: &Routes,
    mut world: ServerWorld,
    compute: &Compute,
    budget: &Arc<Budget>,
    global: &Arc<Global>,
    sender: &Sender<ServerMsg>,
    watch: &WatchState,
) -> Result<(), StartError> {
    let id = world.id();
    world.start_reports();
    watch.register_world(world.dimension(), Arc::clone(&world.phase));
    let route = match worlds {
        Worlds::Parallel(slots) if id == WorldId(0) => {
            let wake = sender.clone();
            world.set_chunk_waker(Arc::new(move || {
                let _ = wake.send(ServerMsg::WorldTask(id, Box::new(ServerWorld::pump_chunks)));
            }));
            put(slots, id, ParallelWorld::Local(Box::new(world)));
            Route::Server
        }
        Worlds::Parallel(slots) => {
            let heartbeat = Arc::new(Heartbeat::new(format!("World {}", world.dimension())));
            watch.register(Arc::clone(&heartbeat));
            let thread =
                spawn_world_thread(world, compute, budget, global, sender.clone(), heartbeat)?;
            let route = Route::World(thread.sender.clone());
            put(slots, id, ParallelWorld::Thread(thread));
            route
        }
        Worlds::Sequential(worlds) => {
            let wake = sender.clone();
            world.set_chunk_waker(Arc::new(move || {
                let _ = wake.send(ServerMsg::WorldTask(id, Box::new(ServerWorld::pump_chunks)));
            }));
            put(worlds, id, world);
            Route::Server
        }
    };
    put(
        &mut routes.write().unwrap_or_else(PoisonError::into_inner),
        id,
        route,
    );
    Ok(())
}

/// Sets the slot of a world, growing the list.
fn put<T>(slots: &mut Vec<Option<T>>, id: WorldId, value: T) {
    if slots.len() <= id.index() {
        slots.resize_with(id.index() + 1, || None);
    }
    slots[id.index()] = Some(value);
}

/// A handle to a running server, usable from any thread (console, network, signals).
#[derive(Clone)]
pub struct ServerHandle {
    sender: Sender<ServerMsg>,
    routes: Routes,
}

impl fmt::Debug for ServerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerHandle").finish_non_exhaustive()
    }
}

impl ServerHandle {
    /// Asks the server to stop after the current tick.
    pub fn stop(&self) {
        let _ = self.sender.send(ServerMsg::Stop);
    }

    /// Queues a console command for the next global pre-phase.
    pub fn console(&self, line: String) {
        let _ = self.sender.send(ServerMsg::Console(line));
    }

    /// Queues work for the next global pre-phase.
    pub fn run_global(&self, task: impl FnOnce(&mut Server) + Send + 'static) {
        let _ = self.sender.send(ServerMsg::Global(Box::new(task)));
    }

    /// Runs work on a world between its ticks; `false` for an unknown world or a stopped server.
    pub fn run_in_world(
        &self,
        world: WorldId,
        task: impl FnOnce(&mut ServerWorld) + Send + 'static,
    ) -> bool {
        let task: WorldTask = Box::new(task);
        let route = self
            .routes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(world.index())
            .cloned()
            .flatten();
        match route {
            Some(Route::Server) => self.sender.send(ServerMsg::WorldTask(world, task)).is_ok(),
            Some(Route::World(sender)) => sender.send(WorldMsg::Task(task)).is_ok(),
            None => false,
        }
    }
}

/// A running server. [`Server::run`] runs the tick loop on the calling thread until stopped.
pub struct Server {
    dir: PathBuf,
    config: Config,
    hardware: crate::hardware::Hardware,
    compute: Compute,
    budget: Arc<Budget>,
    global: Arc<Global>,
    /// The handle and the operator tools ([`crate::frame`]).
    frame: Arc<crate::frame::Frame>,
    worlds: Worlds,
    routes: Routes,
    sender: Sender<ServerMsg>,
    receiver: Receiver<ServerMsg>,
    /// Console commands and global tasks waiting for the next global pre-phase.
    global_queue: VecDeque<ServerMsg>,
    /// Reused per-world cross-dimension task buffers collected during [`Server::tick_worlds`].
    outboxes: Vec<Vec<(WorldId, WorldTask)>>,
    tick_count: u64,
    next_tick: u64,
    empty_ticks: u64,
    /// Ticks until the memory an empty server released is handed back to the system; 0 = no
    /// hand-back is due.
    memory_settle_ticks: u32,
    /// The worlds' generators are not built (yet or again): the next login builds them ahead.
    generators_released: bool,
    /// `performance.sleep`.
    sleep: idle::Sleep,
    /// The tick of the last server-list ping that built ahead what a join needs.
    last_join_hint: Option<u64>,
    /// [`Server::warm_up`] ran after the start.
    warmed_up: bool,
    ticks_until_autosave: i64,
    average_tick_nanos: f64,
    /// `lastTickNanos`: when the last full tick (tick and wait) ended.
    last_tick_nanos: u64,
    /// Load test tick log (`SOULSHALE_TICK_LOG`): one line with the duration in nanoseconds per
    /// tick. A stand-in for the metrics endpoint of architecture 3.8.
    tick_log: Option<io::BufWriter<File>>,
    running: bool,
    /// The world whose thread crashed: the process ends with code 1.
    crashed: Option<WorldId>,
    heartbeat: Arc<Heartbeat>,
    watch: Arc<WatchState>,
    watchdog: Option<Watchdog>,
    net: Option<NetState>,
    /// UUIDs of the test bots this server started (`debug.test-bots`).
    test_bots: Vec<u128>,
    /// Who asked for the running reload of the hosted plugins (`soulshale plugins reload`).
    plugin_reload: Option<plugin_reload::Pending>,
    /// Joins whose UUID was still online, with the tick they arrived in: they wait until the
    /// kicked older session has left (Vanilla's `WAITING_FOR_DUPE_DISCONNECT`).
    dupe_waiting: Vec<(soulshale_net::Joined, u64)>,
    /// Joins taken into the game since the tick started (`security.max-joins-per-tick`
    /// counts the tick and the time after it).
    joins_this_tick: u32,
    /// The login threads of the plugins' pre-login event, once one listens.
    pre_logins: Option<pre_login::PreLogins>,
    layout: WorldLayout,
    /// Player data files, written in the background.
    player_store: PlayerDataStore,
    /// Builds the worlds that load while the server runs.
    factory: crate::worlds::WorldFactory,
    /// The `session.lock` of each loaded extra world's folder.
    extra_locks: soulshale_base::hash::FxHashMap<WorldId, File>,
    /// The extra worlds being prepared on their own threads, by dimension key
    /// ([`Server::open_world_in_background`]).
    preparing: soulshale_base::hash::FxHashMap<String, WorldId>,
    /// The default world's generator settings (extra worlds may take a dimension's generator).
    world_gen: crate::world_setup::WorldGen,
    /// When the next automatic backup is due.
    next_backup: Instant,
    /// The thread of the running or last backup.
    backup: Option<JoinHandle<()>>,
    /// The disk IO threads of the storage service.
    io: IoPool,
    /// The embedder's status events ([`ServerBuilder::events`]).
    events: crate::events::Events,
    /// The players [`crate::ServerEvent::Players`] last told.
    players_seen: crate::events::PlayersSeen,
    /// The embedder's changes to every configuration it loads ([`ServerBuilder::configure`]).
    configure: Option<fn(&mut Config)>,
    _session_lock: File,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("dir", &self.dir)
            .field("tick_count", &self.tick_count)
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Opens in-memory connections for vouched-for profiles (architecture 14.1), from any
    /// thread while the server runs; they log in like a client from the handshake on.
    pub fn virtual_opener(&self) -> Option<VirtualOpener> {
        self.net.as_ref().map(|n| n.network.virtual_opener())
    }

    /// The network, while it runs.
    pub(crate) fn network(&self) -> Option<&soulshale_net::Network> {
        self.net.as_ref().map(|n| &n.network)
    }

    /// The UDP address of the Bedrock frontend, if it runs.
    pub fn bedrock_addr(&self) -> Option<std::net::SocketAddr> {
        self.net
            .as_ref()?
            .bedrock
            .as_ref()
            .map(|(f, _)| f.local_addr())
    }

    /// The address the network listens on.
    pub fn local_addr(&self) -> Option<std::net::SocketAddr> {
        self.net.as_ref().map(|n| n.network.local_addr())
    }

    /// A handle for other threads.
    pub fn handle(&self) -> ServerHandle {
        ServerHandle {
            sender: self.sender.clone(),
            routes: Arc::clone(&self.routes),
        }
    }

    /// The loaded configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The shared state as the `Arc` work for other threads clones.
    pub(crate) fn global_arc(&self) -> &Arc<Global> {
        &self.global
    }

    /// Server-wide state.
    pub fn global(&self) -> &Global {
        &self.global
    }

    /// The server's handle and operator tools ([`crate::frame`]).
    pub fn frame(&self) -> &Arc<crate::frame::Frame> {
        &self.frame
    }

    /// The compute pool.
    pub fn compute(&self) -> &Compute {
        &self.compute
    }

    /// The tick rate state (`/tick`).
    pub fn tick_rate(&self) -> std::sync::MutexGuard<'_, TickRateManager> {
        self.global.ticking.tick_rate()
    }

    /// Ticks run since start.
    pub fn tick_count(&self) -> u64 {
        self.tick_count
    }

    /// The smoothed time of a server tick in milliseconds (MSPT).
    pub fn average_tick_millis(&self) -> f64 {
        self.average_tick_nanos / 1e6
    }

    /// Stops the server after the current tick.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Runs the tick loop until the server is stopped, then shuts down. Returns the process's
    /// exit code: 0, or `restart.exit-code` after `/soulshale restart`, 1 after a crash.
    pub fn run(self) -> u8 {
        match self.run_or_sleep() {
            Ended::Exit(code) | Ended::KeepPlayers(code, _) => code,
            Ended::Sleep(_) => 0,
        }
    }

    /// [`Server::run`] that ends with [`Ended::Sleep`] when the server went to sleep
    /// ([`ServerBuilder::sleep`]): it stopped like `/stop`, but the listener stays open; and
    /// with [`Ended::KeepPlayers`] after a restart with `restart.keep-players`.
    pub fn run_or_sleep(mut self) -> Ended {
        let _game = soulshale_game::player::play::bind_game_data(Arc::clone(
            self.global.world.game_cell(),
        ));
        self.sleep.prepare(&self.config, &self.global);
        let clock = self.global.ticking.clock;
        self.next_tick = clock.now();
        self.last_tick_nanos = self.next_tick;
        self.take_startup_messages();
        crate::operator::resume(&mut self);
        // A panic of the server thread (sequential worlds included) ends the ticks; the stop
        // still saves every world, like Vanilla's `runServer` after a crashed tick.
        let ticked = panic::catch_unwind(AssertUnwindSafe(|| self.tick_loop()));
        let crashed = match ticked {
            Ok(()) => self.crashed.is_some(),
            Err(payload) => {
                let description = "Exception in server tick loop";
                crash::report(
                    &self.dir,
                    &self.global.edge.version,
                    description,
                    payload.as_ref(),
                );
                true
            }
        };
        let code = if crashed {
            1
        } else {
            self.frame.operator.restart.exit_code()
        };
        let handover = self.sleep.handover.take().filter(|_| !crashed);
        let package = self.shutdown_keeping(!crashed && handover.is_none());
        match (handover, package) {
            (Some(handover), _) => Ended::Sleep(handover),
            (None, Some(package)) => Ended::KeepPlayers(code, package),
            (None, None) => Ended::Exit(code),
        }
    }

    /// The ticks of [`Server::run`] until the server stops.
    fn tick_loop(&mut self) {
        let clock = self.global.ticking.clock;
        let mut last_overload_warning = self.next_tick;
        while self.running {
            let now = clock.now();
            let (sprint_tick, finished, nanos_per_tick) = {
                let mut rate = self.global.ticking.tick_rate();
                let sprint = rate.is_sprinting() && rate.check_should_sprint_this_tick(now);
                (sprint, rate.take_finished_sprint(), rate.nanos_per_tick())
            };
            if let Some(report) = finished {
                crate::commands::sprint_finished(&self.global.parts(), &*self.frame, &report);
            }
            let this_tick = if sprint_tick {
                self.next_tick = now;
                last_overload_warning = now;
                0
            } else {
                let this_tick = nanos_per_tick;
                let behind = now.saturating_sub(self.next_tick);
                if behind > OVERLOADED_THRESHOLD + 20 * this_tick
                    && self.next_tick.saturating_sub(last_overload_warning)
                        >= OVERLOADED_WARNING_INTERVAL + 100 * this_tick
                {
                    let missed = behind / this_tick;
                    log::warn!(
                        "Can't keep up! Is the server overloaded? Running {}ms or {missed} ticks behind",
                        behind / 1_000_000
                    );
                    self.next_tick += missed * this_tick;
                    last_overload_warning = self.next_tick;
                }
                this_tick
            };
            let sprinting = this_tick == 0;
            self.next_tick += this_tick;
            let tick_started = clock.now();
            self.tick_server();
            let wait_started = clock.now();
            let idle = self.wait_until_next_tick(this_tick, sprinting);
            let waited = clock.now().saturating_sub(wait_started);
            if sprinting {
                self.global.ticking.tick_rate().end_tick_work(clock.now());
            }
            self.log_full_tick_time([
                wait_started.saturating_sub(tick_started),
                waited.saturating_sub(idle),
                idle,
            ]);
        }
    }

    /// One tick; on scarce cores the connections' writers start once it is done
    /// (`NetConfig::tick_gate`).
    fn tick_server(&mut self) {
        let gate = self
            .net
            .as_ref()
            .and_then(|net| net.network.tick_gate())
            .cloned();
        if let Some(gate) = &gate {
            gate.hold();
        }
        self.tick_game();
        if let Some(gate) = gate {
            gate.release();
        }
    }

    /// Vanilla's `tickServer`: pause check, global pre-phase, world phase, global post-phase.
    fn tick_game(&mut self) {
        let clock = self.global.ticking.clock;
        let started = clock.now();
        self.budget.enter_tick();
        self.heartbeat.enter(&clock);
        self.heartbeat.phase(ServerPhase::Start);
        self.watch.progress.store(started, Ordering::Relaxed);

        self.count_empty_tick();
        crate::operator::pregen::idle(self);
        self.release_memory_when_empty();
        if !self.warmed_up && self.tick_count + 1 >= START_RELEASE_TICKS {
            // After the start's release: what the first joins need comes back at once.
            self.warmed_up = true;
            self.warm_up();
        }
        self.budget.release_thread_memory();
        let pause_seconds =
            u64::try_from(self.config.properties.pause_when_empty_seconds).unwrap_or(0);
        if pause_seconds > 0 && self.global.ticking.tick_rate().pause_allowed() {
            let threshold = pause_seconds * 20;
            if self.empty_ticks >= threshold {
                if self.empty_ticks == threshold {
                    log::info!("Server empty for {pause_seconds} seconds, pausing");
                    // Vanilla's `autoSave`: the held ticks take the save round, so the server
                    // thread does not wait for the disk.
                    self.ticks_until_autosave = self.autosave_interval();
                    self.save_everything(false, false, None);
                }
                self.sleep_when_paused(threshold);
                // The console stays responsive while paused, like Vanilla.
                return self.held_tick(started, true);
            }
        }
        if self.plugin_reload.is_some() {
            return self.held_tick(started, false);
        }

        self.tick_count += 1;
        if self.global.diagnostics.session.is_on() {
            self.global.diagnostics.session.begin_server_tick(
                self.tick_count,
                &self.loaded_worlds(),
                &self.global,
            );
        }
        self.global.ticking.tick_rate().tick();
        if self.global.plugin.plugins.wants_ticks() {
            self.global
                .plugin
                .plugins
                .tick_event(false, self.tick_count, 0, 0);
        }
        // `/soulshale profile`: the laps are taken only while a profile runs.
        let profiling = self.global.diagnostics.stats.profiler.is_active();
        self.heartbeat.phase(ServerPhase::Commands);
        self.global_pre_phase();
        if self.plugin_reload.is_some() {
            return self.leave_held_tick(started);
        }
        self.heartbeat.phase(ServerPhase::Joins);
        self.tick_clocks();
        // Joins left over from the last tick's limit (others are taken between ticks, see
        // `ServerMsg::Arrivals`). Until its login a player gets no broadcast (`NetSink`'s
        // gate); the login carries the time.
        self.joins_this_tick = 0;
        self.accept_joins();
        let before_worlds = profiling.then(|| clock.now());
        self.heartbeat.phase(ServerPhase::Worlds);
        self.tick_worlds();
        self.global
            .diagnostics
            .session
            .end_server_tick(&self.global);
        let after_worlds = profiling.then(|| clock.now());
        self.heartbeat.phase(ServerPhase::Post);
        self.global_post_phase();

        let elapsed_nanos = clock.now().saturating_sub(started);
        if self.global.plugin.plugins.wants_ticks() {
            let interval = self.global.ticking.tick_rate().nanos_per_tick();
            let remaining = i64::try_from(interval).unwrap_or(i64::MAX)
                - i64::try_from(elapsed_nanos).unwrap_or(i64::MAX);
            self.global
                .plugin
                .plugins
                .tick_event(true, self.tick_count, elapsed_nanos, remaining);
        }
        if let (Some(before), Some(after)) = (before_worlds, after_worlds) {
            let nanos = Duration::from_nanos;
            self.profile_tick(crate::profiler::ServerLaps {
                before: nanos(before.saturating_sub(started)),
                worlds: nanos(after.saturating_sub(before)),
                after: nanos(started.saturating_add(elapsed_nanos).saturating_sub(after)),
                total: nanos(elapsed_nanos),
            });
        }
        self.global
            .ticking
            .tick_times
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_tick(self.tick_count, started, elapsed_nanos);
        #[allow(
            clippy::cast_precision_loss,
            reason = "tick durations stay far below 2^52 nanoseconds"
        )]
        let elapsed = elapsed_nanos as f64;
        self.average_tick_nanos = self.average_tick_nanos * 0.8 + elapsed * 0.2;
        if let Some(log) = &mut self.tick_log {
            let written = writeln!(log, "{}", clock.now().saturating_sub(started));
            if written.is_err() || (self.tick_count.is_multiple_of(20) && log.flush().is_err()) {
                log::warn!("Cannot write the tick log, disabling it");
                self.tick_log = None;
            }
        }
        self.heartbeat.leave();
        self.budget.leave_tick(elapsed_nanos);
        if self.tick_count.is_multiple_of(MEMORY_RELEASE_TICKS) {
            let budget = Arc::clone(&self.budget);
            let templates = Arc::clone(&self.global.world.templates);
            self.compute
                .spawn_background(MEMORY_RELEASE_PRIORITY, move || {
                    templates.trim_unused();
                    budget.release_memory();
                });
        }
        self.watch.progress.store(clock.now(), Ordering::Relaxed);
    }

    /// Hands freed memory back to the system on a background thread, after work that peaks
    /// well above what it keeps (the start, `/reload`).
    pub(crate) fn release_memory_soon(&self) {
        let budget = Arc::clone(&self.budget);
        self.compute
            .spawn_background(MEMORY_RELEASE_PRIORITY, move || budget.release_memory());
    }

    /// G1: console commands and global tasks, with `&mut` to everything (no world is ticking).
    fn global_pre_phase(&mut self) {
        while let Some(msg) = self.global_queue.pop_front() {
            match msg {
                ServerMsg::Console(line) => self.run_console_command(&line),
                ServerMsg::Global(task) => task(self),
                other => self.dispatch(other),
            }
        }
        let global = Arc::clone(&self.global);
        let tick = self.tick_count;
        global
            .plugin
            .plugins
            .run_global_tasks(tick, &mut lent::LentWorlds::new(self));
        crate::plugins::permission_grants::expire(&*self.frame, tick);
        self.plugin_reload_tick();
    }

    /// Commands plugins registered after the start (Bukkit plugins in `onEnable`), collected
    /// over the tick: a new tree with them appended, sent to every player again.
    fn add_late_plugin_commands(&self) {
        crate::plugins::plugin_run::add_late_plugin_commands(&*self.frame);
    }

    /// `tickChildren`'s clocks and the game time sync every second (by default).
    fn tick_clocks(&mut self) {
        let level = &self.global.world.level;
        if self.global.ticking.tick_rate().runs_normally() {
            let advance = level
                .rules()
                .bool(soulshale_game::survival::rules::Rule::ADVANCE_TIME);
            level.clocks().tick(advance);
        }
        let interval = u64::from(self.config.server.survival.time_sync_interval.max(1));
        let sync = if self.tick_count.is_multiple_of(interval) {
            level.game_time()
        } else {
            i64::MIN
        };
        level
            .time_sync
            .store(sync, std::sync::atomic::Ordering::Relaxed);
    }

    /// Builds ahead, in the background, what a join needs and an empty server released: the
    /// advancements and the spawn world's generator; with `performance.chunks.warm-spawn` the
    /// spawn area is kept loaded from now on. After the start and when a client asks for the
    /// status (the server list pings before a join), so a join waits for none of it.
    fn warm_up(&mut self) {
        crate::progress::prefetch_advancements(&self.global, &self.compute);
        self.run_in_world(
            WorldId(0),
            Box::new(|w: &mut ServerWorld| {
                w.prepare_generator();
                w.warm_spawn();
            }),
        );
    }

    /// Decides the waiting logins, then takes joined connections into the game, at most
    /// `security.max-joins-per-tick`.
    fn accept_joins(&mut self) {
        if self
            .net
            .as_ref()
            .is_some_and(|net| net.network.take_join_hint())
        {
            self.last_join_hint = Some(self.tick_count);
            self.warm_up();
        }
        self.take_logins();
        for (joined, since) in std::mem::take(&mut self.dupe_waiting) {
            self.accept_waiting(joined, since);
        }
        let max = self.config.server.security.max_joins_per_tick;
        while self.joins_this_tick < max {
            let Some(joined) = self.net.as_ref().and_then(NetState::next_join) else {
                break;
            };
            self.joins_this_tick += 1;
            if self
                .global
                .roster
                .players
                .contains(Uuid(joined.profile.id.0))
            {
                // `disconnectAllPlayersWithProfile`: the older session goes, the new one waits.
                if let Some((sink, _)) = self
                    .global
                    .roster
                    .players
                    .connection(Uuid(joined.profile.id.0))
                {
                    sink.kick(soulshale_protocol::text::Component::translatable(
                        "multiplayer.disconnect.duplicate_login",
                        vec![],
                    ));
                }
                self.accept_waiting(joined, self.tick_count);
            } else {
                self.accept(joined);
            }
        }
    }

    /// A join waiting for its older session to leave: accepted once it has left, refused with
    /// `slow_login` after Vanilla's login limit of 600 ticks.
    fn accept_waiting(&mut self, joined: soulshale_net::Joined, since: u64) {
        if !self
            .global
            .roster
            .players
            .contains(Uuid(joined.profile.id.0))
        {
            self.accept(joined);
        } else if self.tick_count.saturating_sub(since) >= 600 {
            let properties = &self.config.properties;
            let (_, sink) = crate::net::arrival(joined, None, properties.gamemode, properties);
            sink.kick(soulshale_protocol::text::Component::translatable(
                "multiplayer.disconnect.slow_login",
                vec![],
            ));
        } else {
            self.dupe_waiting.push((joined, since));
        }
    }

    /// `PlayerList.placeNewPlayer`, global part: checks, player data, the player list; the
    /// world part runs on the player's world.
    fn accept(&mut self, joined: soulshale_net::Joined) {
        let uuid = joined.profile.id.0;
        // Until the player is online, plugins cannot change its saved data.
        let _joining = self.player_store.joining(uuid);
        // `ServerPlayer.getIpAddress`.
        let (address, ip) = (joined.address, joined.address.ip().to_string());
        // A store that cannot answer now refuses the join: playing without the saved data
        // would replace it at the next save.
        let records = match self.player_store.load_join(uuid) {
            Ok(records) => records,
            Err(e) => {
                log::error!("Failed to load player data of {}: {e}", joined.profile.name);
                let properties = &self.config.properties;
                let (_, sink) = crate::net::arrival(joined, None, properties.gamemode, properties);
                sink.kick(soulshale_protocol::text::Component::text(
                    "Your player data cannot be read right now. Please try again later.",
                ));
                return;
            }
        };
        let saved = records.data;
        let properties = &self.config.properties;
        // `getDefaultGameType`: `level.dat`'s game type, which `/defaultgamemode` changes.
        let default_mode =
            crate::players::game_mode_by_id(self.global.world.level.default_game_type())
                .unwrap_or(properties.gamemode);
        let overridden = joined.login_overridden;
        let (mut arrival, sink) = crate::net::arrival(joined, saved, default_mode, properties);
        crate::commands::sync_rate_exempt(&self.global.parts(), uuid, arrival.details.as_deref());
        // `handleConfigurationFinished` checks `canPlayerLogin` again (a ban or a full server
        // since the login); a plugin's earlier override stands.
        if !overridden
            && let (_, Some(reason)) = self.can_player_login(uuid, &ip, arrival.memory_connection)
        {
            sink.kick(reason);
            return;
        }
        // `PlayerList.getPlayerStats` and `getPlayerAdvancements`.
        arrival.stats = records.stats;
        arrival.advancements = records.advancements;
        let name = arrival.profile.name.clone();
        if let Some((dimension, pos, rot)) = crate::plugins::spawn_location(
            &*self.frame,
            arrival.uuid,
            &name,
            arrival.saved.as_mut(),
        ) {
            arrival.spawn_at = Some(crate::players::SpawnAt {
                dimension,
                pos,
                rot,
            });
        }
        self.place_new_player(arrival, address);
    }

    /// `PrepareSpawnTask.start`: the chunks around where an admitted player will appear start
    /// loading while the client configures, not only once it joins. A player still online
    /// (a duplicate login) is skipped: its data is saved when the old session leaves.
    fn prepare_spawn(
        &mut self,
        uuid: u128,
        connection: std::sync::Weak<soulshale_net::ClientDetails>,
    ) {
        if self.global.roster.players.contains(Uuid(uuid)) {
            return;
        }
        let saved = self.player_store.load(uuid).ok().flatten();
        // The same world and position as `place_new_player` and `ServerWorld::join_player`.
        let world = saved
            .as_ref()
            .and_then(|s| self.global.world.dimensions.world(&s.dimension))
            .unwrap_or(WorldId(0));
        let pos = saved.map(|s| s.pos);
        self.run_in_world(
            world,
            Box::new(move |w: &mut ServerWorld| w.prepare_spawn(uuid, pos, connection)),
        );
    }

    /// `PlayerList.canPlayerLogin`: why the player may not log in (a [`login_reason`] and the
    /// message), checked in Vanilla's order.
    ///
    /// [`login_reason`]: soulshale_abi::events::login_reason
    fn can_player_login(
        &self,
        uuid: u128,
        ip: &str,
        memory: bool,
    ) -> (u32, Option<soulshale_protocol::text::Component>) {
        use soulshale_abi::events::login_reason;
        use soulshale_protocol::text::Component;
        let players = &self.global.roster.players;
        let access = &self.global.roster.access;
        // The server's own test bots come over virtual connections it opened itself.
        let test_bot = memory && self.test_bots.contains(&uuid);
        if let Some(reason) = crate::commands::ban_reason(access, uuid, None) {
            (login_reason::BANNED, Some(reason))
        } else if !test_bot && !access.is_whitelisted(uuid) {
            (
                login_reason::NOT_WHITELISTED,
                Some(Component::translatable(
                    "multiplayer.disconnect.not_whitelisted",
                    vec![],
                )),
            )
        } else if let Some(reason) = crate::commands::ban_reason(access, uuid, Some(ip)) {
            (login_reason::BANNED, Some(reason))
        } else if players.count() >= players.max_players() && !access.bypasses_player_limit(uuid) {
            (
                login_reason::FULL,
                Some(Component::translatable(
                    "multiplayer.disconnect.server_full",
                    vec![],
                )),
            )
        } else {
            (login_reason::ALLOWED, None)
        }
    }

    /// The end of [`Server::accept`]: the player list entry, then the world part on the
    /// player's world.
    fn place_new_player(&mut self, arrival: crate::players::Arrival, from: std::net::SocketAddr) {
        let players = &self.global.roster.players;
        let world = (arrival.dimension())
            .and_then(|d| self.global.world.dimensions.world(d))
            .unwrap_or(WorldId(0));
        players.add(crate::players::player_entry(&arrival, world, from));
        let global = Arc::clone(&self.global);
        self.run_in_world(
            world,
            Box::new(move |w: &mut ServerWorld| {
                w.join_player(&global, &Arc::clone(w.frame()), arrival);
            }),
        );
    }

    /// The world phase and the cross-world hand-offs of G2, applied in world order.
    fn tick_worlds(&mut self) {
        let tick = self.tick_count;
        let packet_time = self.global.world.level.game_time();
        let runs_normally = self.global.ticking.tick_rate().runs_normally();
        let deadline = self.next_tick;
        let slots = match &self.worlds {
            Worlds::Sequential(worlds) => worlds.len(),
            Worlds::Parallel(threads) => threads.len(),
        };
        let mut outboxes = std::mem::take(&mut self.outboxes);
        outboxes.resize_with(slots, Vec::new);
        match &mut self.worlds {
            Worlds::Sequential(worlds) => {
                for (index, outbox) in outboxes.iter_mut().enumerate() {
                    let (before, rest) = worlds.split_at_mut(index);
                    let Some((world, after)) = rest.split_first_mut() else {
                        break;
                    };
                    let Some(world) = world else {
                        continue;
                    };
                    let mut ctx = TickContext::new(
                        world.id(),
                        tick,
                        packet_time,
                        runs_normally,
                        deadline,
                        &self.compute,
                        &self.global,
                        &self.frame,
                        outbox,
                    )
                    .with_others(before, after);
                    world.tick(&mut ctx);
                }
            }
            Worlds::Parallel(slots) => {
                let mut allow_skip: Option<bool> = None;
                let mut remaining = 0;
                for slot in slots.iter_mut().flatten() {
                    let ParallelWorld::Thread(thread) = slot else {
                        continue;
                    };
                    if thread.crashed {
                        continue;
                    }
                    if let Some(seq) = thread.idle_at
                        && thread.sender.activity() == seq
                        && *allow_skip.get_or_insert_with(|| {
                            !self.global.diagnostics.session.is_on()
                                && self.global.plugin.plugins.is_empty()
                        })
                    {
                        continue;
                    }
                    thread.idle_at = None;
                    thread.save_clean_at.store(u64::MAX, Ordering::Relaxed);
                    thread.ticking = true;
                    thread.pending_seq = thread.sender.send_tick(WorldMsg::Tick {
                        tick,
                        packet_time,
                        runs_normally,
                        deadline,
                    });
                    remaining += 1;
                }
                for (slot, outbox) in slots.iter_mut().zip(outboxes.iter_mut()) {
                    let Some(ParallelWorld::Local(world)) = slot else {
                        continue;
                    };
                    let mut ctx = TickContext::new(
                        world.id(),
                        tick,
                        packet_time,
                        runs_normally,
                        deadline,
                        &self.compute,
                        &self.global,
                        &self.frame,
                        outbox,
                    );
                    world.tick(&mut ctx);
                }
                if remaining > 0 {
                    self.wait_parallel_worlds(remaining, &mut outboxes);
                }
            }
        }
        for tasks in &mut outboxes {
            for (target, op) in tasks.drain(..) {
                self.run_in_world(target, op);
            }
        }
        self.outboxes = outboxes;
    }

    /// G2: player list and autosave.
    fn global_post_phase(&mut self) {
        let online = self.global.roster.players.count();
        self.tick_updates();
        crate::client_views::tick(&*self.frame);
        let properties = &self.config.properties;
        if let Some(net) = self.net.as_mut() {
            net.set_online(online);
            net.set_max_players(self.global.roster.players.max_players());
            let motd = self
                .global
                .edge
                .motd
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(motd) = motd {
                let data =
                    crate::admin::server_data(motd.clone(), self.global.edge.server_icon.clone());
                *self
                    .global
                    .edge
                    .server_data
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = data;
                net.set_motd(motd);
            }
            // `rebuildServerStatus` every 5 seconds; the Query names every second.
            let (sample_due, query_due) = (
                self.tick_count.is_multiple_of(100),
                self.tick_count.is_multiple_of(20),
            );
            if sample_due || (query_due && properties.enable_query) {
                let players = if online > 0 {
                    self.global.roster.players.snapshot()
                } else {
                    Vec::new()
                };
                if sample_due {
                    let listed: Vec<(String, u128, bool)> = players
                        .iter()
                        .map(|p| (p.name.clone(), p.uuid.0, p.allows_listing))
                        .collect();
                    net.update_sample(&listed, properties.hide_online_players);
                }
                if properties.enable_query {
                    net.query.set(players.into_iter().map(|p| p.name).collect());
                    let plugins = if self.config.server.admin.query_plugins {
                        self.global.plugin.plugins.list()
                    } else {
                        Vec::new()
                    };
                    net.query
                        .set_plugins(&crate::commands::plugins_cmd::query_plugins(
                            &self.global.edge.version,
                            &plugins,
                        ));
                }
            }
        }
        if self.events.on() && self.tick_count.is_multiple_of(20) {
            self.tell_status();
        }
        // Player list maintenance (latency updates, idle kicks) comes with players.
        self.ticks_until_autosave -= 1;
        if self.ticks_until_autosave <= 0 {
            self.autosave();
        }
        if self.config.server.backup.interval.get().is_some()
            && soulshale_platform::time::now() >= self.next_backup
        {
            self.next_backup = self.backup_due_after();
            self.start_backup(None);
        }
        crate::operator::tick(self, self.tick_count);
    }

    /// Starts a due update check (`updates`); paused servers check too.
    pub(super) fn tick_updates(&mut self) {
        if let Some(updates) = self.net.as_mut().and_then(|n| n.updates.as_mut()) {
            updates.tick();
        }
    }

    /// Runs messages between ticks until the next tick is due (Vanilla's `waitUntilNextTick`:
    /// when the tick ran late, queued work may still use up to one tick length).
    /// Returns the nanoseconds spent idle (waiting for messages).
    fn wait_until_next_tick(&mut self, this_tick: u64, sprinting: bool) -> u64 {
        let clock = self.global.ticking.clock;
        let mut idle = 0u64;
        if sprinting {
            while let Ok(msg) = self.receiver.try_recv() {
                self.dispatch(msg);
            }
            return idle;
        }
        let task_deadline = (clock.now() + this_tick).max(self.next_tick);
        let mut may_have_delayed = true;
        while self.running {
            let now = clock.now();
            let limit = if may_have_delayed {
                task_deadline
            } else {
                self.next_tick
            };
            if now >= limit {
                break;
            }
            match self.receiver.try_recv() {
                Ok(msg) => self.dispatch(msg),
                Err(TryRecvError::Disconnected) => break,
                Err(TryRecvError::Empty) => {
                    may_have_delayed = false;
                    if now >= self.next_tick {
                        break;
                    }
                    let received = self
                        .receiver
                        .recv_timeout(Duration::from_nanos(self.next_tick - now));
                    idle = idle.saturating_add(clock.now().saturating_sub(now));
                    match received {
                        Ok(msg) => self.dispatch(msg),
                        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
                    }
                }
            }
        }
        idle
    }

    /// `logFullTickTime` of the dedicated server's `RemoteSampleLogger`: the
    /// `TpsDebugDimensions` sample (full tick; `tick` = `tickServer`, scheduled tasks and idle
    /// time of the wait) goes to the operators that subscribed to
    /// `dedicated_server_tick_time` (the F3 tick time chart).
    fn log_full_tick_time(&mut self, [tick, tasks, idle]: [u64; 3]) {
        use soulshale_protocol::packets::play::clientbound::{
            DebugSample, DebugSampleType, debug_subscription,
        };
        let now = self.global.ticking.clock.now();
        let full = now.saturating_sub(self.last_tick_nanos);
        self.last_tick_nanos = now;
        let receivers = self
            .global
            .roster
            .players
            .debug_subscribers(debug_subscription::DEDICATED_SERVER_TICK_TIME);
        if receivers.is_empty() {
            return;
        }
        let nanos = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let packet = soulshale_protocol::SharedPacket::of(&DebugSample {
            sample: vec![nanos(full), nanos(tick), nanos(tasks), nanos(idle)],
            kind: DebugSampleType::TickTime,
        });
        for (uuid, sink) in receivers {
            // `ServerDebugSubscribers.hasRequiredPermissions`: operators only.
            if self.global.roster.access.op_level(uuid.0).is_some() {
                sink.send_shared(&packet);
            }
        }
    }

    /// Handles a message outside the world phase.
    fn dispatch(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Stop => self.running = false,
            ServerMsg::Console(_) | ServerMsg::Global(_) => self.global_queue.push_back(msg),
            ServerMsg::WorldTask(id, task) => self.run_in_world(id, task),
            ServerMsg::WorldCrashed(id) => self.world_crashed(id),
            ServerMsg::WorldTicked(id, _, _) => {
                log::warn!("Unexpected tick completion of world {}", id.0);
            }
            ServerMsg::Arrivals => self.accept_joins(),
        }
    }

    fn world_crashed(&mut self, id: WorldId) {
        log::error!(
            "The thread of world {} crashed; stopping the server",
            self.global.world.dimensions.name(id).unwrap_or("?")
        );
        if let Worlds::Parallel(slots) = &mut self.worlds
            && let Some(Some(ParallelWorld::Thread(thread))) = slots.get_mut(id.index())
        {
            thread.crashed = true;
            thread.idle_at = None;
        }
        self.running = false;
        self.crashed = Some(id);
    }

    /// Runs a task on a world: directly in sequential mode, between its ticks on its thread in
    /// parallel mode.
    fn run_in_world(&mut self, id: WorldId, task: WorldTask) {
        match &mut self.worlds {
            Worlds::Sequential(worlds) => match worlds.get_mut(id.index()).and_then(Option::as_mut)
            {
                Some(world) => task(world),
                None => log::warn!("Task for unknown world {} dropped", id.0),
            },
            Worlds::Parallel(slots) => match slots.get_mut(id.index()).and_then(Option::as_mut) {
                Some(ParallelWorld::Local(world)) => task(world),
                Some(ParallelWorld::Thread(thread)) if thread.crashed => {
                    log::warn!("Task for crashed world {} dropped", id.0);
                }
                Some(ParallelWorld::Thread(thread)) => {
                    if thread.sender.send(WorldMsg::Task(task)).is_err() {
                        log::warn!("Task for stopped world {} dropped", id.0);
                    }
                }
                None => log::warn!("Task for unknown world {} dropped", id.0),
            },
        }
    }

    /// Reloads `soulshale.toml` and swaps the rules at this tick boundary (`/soulshale reload
    /// config`); `server.properties` is read at startup only, like Vanilla. Returns the keys
    /// that take effect now and those that need a restart, or the error that kept the old
    /// values.
    pub(crate) fn reload_config_report(&mut self) -> Result<ReloadReport, String> {
        let mut new = match Config::load(&self.dir) {
            Ok(config) => config,
            Err(e) => {
                log::error!("Reloading {SOULSHALE_FILE} failed, keeping the old values: {e}");
                return Err(e.to_string());
            }
        };
        new.properties = self.config.properties.clone();
        self.hardware.adapt(&mut new);
        crate::hardware::fixed_savings(&mut new, self.config.server.hardware.fixed_savings);
        if let Some(configure) = self.configure {
            configure(&mut new);
        }
        let mut report = ReloadReport::default();
        changed_rules(&self.config.server, &new.server, None, &mut report);
        for dimension in self.global.world.dimensions.names() {
            changed_rules(
                &self.config.world_rules(dimension),
                &new.world_rules(dimension),
                Some(dimension),
                &mut report,
            );
        }
        for key in &report.restart {
            log::warn!("{key} changed; the new value takes effect after a restart");
        }
        self.watch.configure(
            new.server.watchdog.early_warning_after.get(),
            new.server.watchdog.warning_interval,
        );
        let dimensions = self.global.world.dimensions.clone();
        for (world, dimension, _) in dimensions.iter() {
            let rules = Arc::new(new.world_rules(dimension));
            let max_chained = new.properties.max_chained_neighbor_updates;
            self.run_in_world(world, Box::new(move |w| w.set_rules(rules, max_chained)));
        }
        self.config = new;
        self.apply_tunnel();
        log::info!("Reloaded {SOULSHALE_FILE}");
        Ok(report)
    }

    /// The CPU and memory limits the server runs under.
    pub(crate) fn limits(&self) -> &crate::budget::Limits {
        self.budget.limits()
    }

    /// What the allocator holds, as far as it tells.
    pub(crate) fn allocator_memory(&self) -> crate::budget::AllocatorMemory {
        self.budget.allocator_memory()
    }

    /// Runs `each` on every loaded world between its ticks (on its thread), then `then` with
    /// the results in world order once every world ran or dropped it (e.g. unload or crash).
    pub(crate) fn gather_worlds<T: Send + 'static>(
        &mut self,
        each: impl Fn(&mut ServerWorld) -> T + Send + Sync + 'static,
        then: impl FnOnce(Vec<T>) + Send + 'static,
    ) {
        let worlds = self.loaded_worlds();
        if worlds.is_empty() {
            then(Vec::new());
            return;
        }
        let each = Arc::new(each);
        let state: Arc<Mutex<GatherPending<T, _>>> = Arc::new(Mutex::new((
            std::iter::repeat_with(|| None).take(worlds.len()).collect(),
            worlds.len(),
            Some(then),
        )));
        for (index, id) in worlds.into_iter().enumerate() {
            let each = Arc::clone(&each);
            let ticket = GatherTicket::new(Arc::clone(&state), index);
            self.run_in_world(
                id,
                Box::new(move |w: &mut ServerWorld| ticket.finish(each(w))),
            );
        }
    }

    /// A server tick of a running profile ended: its laps go to the profile; a finished
    /// profile collects the worlds' parts and reports.
    fn profile_tick(&mut self, laps: crate::profiler::ServerLaps) {
        let Some(mut finished) = self.global.diagnostics.stats.profiler.server_tick(laps) else {
            return;
        };
        finished.plugins = self.global.plugin.plugins.stop_timings();
        let global = Arc::clone(&self.global);
        let dir = self.dir.join("profiles");
        self.gather_worlds(super::world::ServerWorld::take_profile, move |worlds| {
            let worlds: Vec<_> = worlds.into_iter().flatten().collect();
            match finished.kind {
                crate::profiler::Kind::Profile => {
                    crate::commands::profile_finished(&global, &dir, &finished, &worlds);
                }
                crate::profiler::Kind::Lag => {
                    crate::commands::lag_finished(&global, &finished, &worlds);
                }
            }
            global.diagnostics.stats.profiler.collected();
        });
    }

    /// Ticks until the next autosave (Vanilla's `computeNextAutosaveInterval`).
    fn autosave_interval(&self) -> i64 {
        match self.config.server.autosave.interval {
            VanillaOr::Value(ticks) => i64::from(ticks),
            VanillaOr::Vanilla => {
                let tick_rate = self.global.ticking.tick_rate();
                let rate = if tick_rate.is_sprinting() {
                    1e9 / (jcast::d2f(self.average_tick_nanos) + 1.0)
                } else {
                    tick_rate.tick_rate()
                };
                jcast::f2l(rate * AUTOSAVE_SECONDS).max(100)
            }
        }
    }

    fn autosave(&mut self) {
        self.ticks_until_autosave = self.autosave_interval();
        log::debug!("Autosave started");
        self.save_everything(false, false, None);
    }

    /// The ids of the loaded worlds.
    fn loaded_worlds(&self) -> Vec<WorldId> {
        match &self.worlds {
            Worlds::Sequential(worlds) => worlds.iter().flatten().map(ServerWorld::id).collect(),
            Worlds::Parallel(threads) => threads
                .iter()
                .enumerate()
                .filter(|(_, t)| t.is_some())
                .filter_map(|(i, _)| u16::try_from(i).ok().map(WorldId))
                .collect(),
        }
    }

    /// Vanilla's `saveEverything`: the players, `level.dat`, the saved data and the chunks of
    /// every world; after `/save-off` the chunks only when `force`d. Each world saves between
    /// its ticks; files are written in the background. `then` runs once every world has saved
    /// (with `flush`: once everything is on disk).
    pub(crate) fn save_everything(&mut self, flush: bool, force: bool, then: Option<AfterSave>) {
        let skip_chunks = !force && !self.global.world.level.auto_save.load(Ordering::Relaxed);
        self.global.systems.game.save(&self.global.world.level.data);
        self.global.world.level.save();
        let loaded = self.loaded_worlds();
        let done = Arc::new(SaveDone {
            remaining: AtomicUsize::new(loaded.len()),
            writer: flush.then(|| self.global.world.level.writer().clone()),
            then: Mutex::new(then),
            events: self.events.clone(),
        });
        if loaded.is_empty() {
            done.finish();
            return;
        }
        for id in loaded {
            let ticket = SaveTicket(Some(Arc::clone(&done)));
            // `then` (backups) waits until the world's save round is committed.
            self.run_in_world(
                id,
                Box::new(move |w| {
                    w.save(flush, skip_chunks);
                    w.when_saved(Box::new(move || drop(ticket)));
                }),
            );
        }
    }
}

/// What a config reload changed (`/soulshale reload config`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ReloadReport {
    /// Keys that take effect now (`world/key` for a world's rules).
    pub(crate) applied: Vec<String>,
    /// Keys that take effect after a restart.
    pub(crate) restart: Vec<String>,
}

#[path = "server/backup.rs"]
pub(crate) mod backup;
mod builder;
mod console;
#[path = "server/idle.rs"]
mod idle;
mod shutdown;
mod status;
#[cfg(feature = "test-support")]
use builder::GeneratorWrap;
pub use builder::ServerBuilder;
mod harness;
mod world_lifecycle;
pub use idle::Ended;
use idle::START_RELEASE_TICKS;

#[path = "server/lent.rs"]
mod lent;

#[path = "server/settings.rs"]
mod settings;
pub(crate) use settings::structure_searches;
use settings::{changed_rules, chat_settings, command_limits};

#[path = "server/startup.rs"]
mod startup;
pub(crate) use startup::lock_world;
use startup::{open_tick_log, prepare_levels};

#[path = "server/plugin_reload.rs"]
mod plugin_reload;
#[path = "server/pre_login.rs"]
mod pre_login;

#[path = "server/crash.rs"]
mod crash;
#[path = "server/start_error.rs"]
mod start_error;
#[path = "server/world_prep.rs"]
mod world_prep;
#[path = "server/world_thread.rs"]
mod world_thread;
pub use start_error::StartError;
use world_prep::{NewSpawn, WorldPrep};
use world_thread::{
    GatherPending, GatherTicket, ParallelWorld, SaveTicket, WorldMsg, WorldSender,
    spawn_world_thread,
};

#[cfg(test)]
#[path = "server/extra_worlds_tests.rs"]
mod extra_worlds_tests;

#[cfg(test)]
#[path = "server/soulshale_cmd_tests.rs"]
mod soulshale_cmd_tests;
