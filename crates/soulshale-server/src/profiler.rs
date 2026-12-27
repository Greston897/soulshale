//! `/soulshale profile` and `/soulshale lag`: a phase profiler that runs only while a
//! measurement is taken (#250, #665).
//!
//! Without a measurement a world tick pays one relaxed atomic load and a branch per phase.
//! While one runs, each world times its tick phases, every ticked entity, block entity,
//! scheduled tick and block event (by kind and chunk) into its own [`WorldProfile`]: nothing on
//! the hot path is shared between worlds. The plugin host times each plugin's calls. At the end
//! the server takes the worlds' profiles between their ticks; a profile writes a text report
//! under the server folder and sends a summary, a lag measurement keeps its ranked
//! [`lag::LagReport`] for the pages of `/soulshale lag`.
#![allow(
    clippy::cast_precision_loss,
    reason = "statistics, timings and test data: counts and durations stay far below 2^52 and the target ranges"
)]

pub(crate) mod lag;

use soulshale_platform::time::{Duration, Instant};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_data::entity::EntityTypeId;
use soulshale_game::level::{BlockCost, BlockTimings};
use soulshale_game::mob::Category;
use soulshale_plugin_host::PluginTime;
use soulshale_world::chunks::{ChunkWaste, Relights};

use crate::commands::CommandSource;

/// A phase of a world tick, in tick order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The players' packets.
    NetworkIn,
    /// Plugin tasks and movement events (also the Open Bukkit Layer).
    Plugins,
    /// Player moves, actions, respawns and travel.
    Players,
    /// Data pack functions and schedules.
    Functions,
    /// Border, weather, time and the mob environment.
    WorldState,
    /// Scheduled block and fluid ticks (redstone, fluids, command blocks).
    BlockTicks,
    /// Raids.
    Raids,
    /// Chunk tickets, loading, unloading, light hand-off.
    Chunks,
    /// Natural spawning.
    Spawning,
    /// Of Spawning: choosing the chunks the spawn attempts run in (the chunks around the players).
    SpawnCollect,
    /// Of Spawning: counting the mobs per category, chunk and player (`createState`).
    SpawnCount,
    /// Of Spawning: the round over the chunks (the attempts by category included).
    SpawnChunks,
    /// Random ticks, weather ticks of the chunks.
    RandomTicks,
    /// Random ticks: choosing the chunks that tick (the chunk scan and its filter).
    RandomSelect,
    /// Random ticks: drawing the random positions of the tiles, in parallel.
    RandomDraw,
    /// Random ticks: scanning the sections for the picks, without the handlers they call.
    RandomScan,
    /// Block events (pistons, note blocks, chests).
    BlockEvents,
    /// Entity ticks.
    Entities,
    /// Of Entities: the mobs, items and other entities ticking in order.
    EntityWalk,
    /// Of Entities: the entities' travel (vehicles, portals).
    EntityTravel,
    /// Of Entities: the entity manager (chunks of entities loaded since the last tick).
    EntityManager,
    /// Of Entities: the mobs' base tick (effects, air, fluids).
    EntityBase,
    /// Of Entities: the mobs' goals, target selectors and navigation.
    EntityAi,
    /// Of Entities: the mobs' movement and collisions.
    EntityMove,
    /// Of Entities: the blocks the mobs stand in.
    EntityBlocks,
    /// Of Entities: pushing the entities the mobs touch.
    EntityPush,
    /// Of Entities: the per-entity setup before the dispatch (random, environment).
    EntitySetup,
    /// Of Entities: the per-kind dispatch of each entity (`think` or `tick`), with the mob parts.
    EntityDispatch,
    /// Of Entities: applying the actions the ticks queued.
    EntityActions,
    /// Of Entities: the mobs' path searches (run in parallel after the walk).
    EntityPaths,
    /// Of Entities: taking the next entity of the walk (the list and the riding order).
    EntityNext,
    /// Of Entities: the item entities' ticks (merging, physics, fire, portals).
    EntityItems,
    /// Block entity ticks (hoppers, furnaces, spawners).
    BlockEntities,
    /// The entity tracker: pairing entities with the players that see them.
    Tracking,
    /// The entity tracker's packets: what the tracked entities did this tick, to the players
    /// that see them.
    TrackingSend,
    /// Chunk packets.
    ChunkSending,
    /// The player ticks (sleep, survival, items).
    PlayerTicks,
    /// Connections, scoreboard and the packet flush.
    NetworkOut,
    /// Autosave rounds.
    Saving,
    /// Not part of a tick: the chunk system's work between ticks (finished generation, light
    /// and load jobs applied, next steps started, chunks a player waits for sent at once).
    ChunksBetweenTicks,
}

impl Phase {
    /// Every phase.
    pub(crate) const ALL: [Phase; 40] = [
        Phase::NetworkIn,
        Phase::Plugins,
        Phase::Players,
        Phase::Functions,
        Phase::WorldState,
        Phase::BlockTicks,
        Phase::Raids,
        Phase::Chunks,
        Phase::Spawning,
        Phase::SpawnCollect,
        Phase::SpawnCount,
        Phase::SpawnChunks,
        Phase::RandomTicks,
        Phase::RandomSelect,
        Phase::RandomDraw,
        Phase::RandomScan,
        Phase::BlockEvents,
        Phase::Entities,
        Phase::EntityWalk,
        Phase::EntityTravel,
        Phase::EntityManager,
        Phase::EntityBase,
        Phase::EntityAi,
        Phase::EntityMove,
        Phase::EntityBlocks,
        Phase::EntityPush,
        Phase::EntitySetup,
        Phase::EntityDispatch,
        Phase::EntityActions,
        Phase::EntityPaths,
        Phase::EntityNext,
        Phase::EntityItems,
        Phase::BlockEntities,
        Phase::Tracking,
        Phase::TrackingSend,
        Phase::ChunkSending,
        Phase::PlayerTicks,
        Phase::NetworkOut,
        Phase::Saving,
        Phase::ChunksBetweenTicks,
    ];

    fn index(self) -> usize {
        Phase::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }

    /// The name in the report.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Phase::NetworkIn => "network in (packets)",
            Phase::Plugins => "plugins",
            Phase::Players => "player actions",
            Phase::Functions => "functions",
            Phase::WorldState => "world state (weather, time)",
            Phase::BlockTicks => "block ticks (redstone, fluids)",
            Phase::Raids => "raids",
            Phase::Chunks => "chunk system (load, light)",
            Phase::Spawning => "mob spawning",
            Phase::SpawnCollect => "mob spawning (of which): choosing chunks",
            Phase::SpawnCount => "mob spawning (of which): counting mobs",
            Phase::SpawnChunks => "mob spawning (of which): round over the chunks",
            Phase::RandomTicks => "random ticks",
            Phase::RandomSelect => "random ticks: choosing chunks",
            Phase::RandomDraw => "random ticks: drawing picks (parallel)",
            Phase::RandomScan => "random ticks (of which): scanning sections",
            Phase::BlockEvents => "block events (pistons)",
            Phase::Entities => "entities",
            Phase::EntityWalk => "entities (of which): mob and item ticks",
            Phase::EntityTravel => "entities (of which): travel and portals",
            Phase::EntityManager => "entities (of which): entity manager",
            Phase::EntityBase => "entities (of which): mob base tick (effects, air)",
            Phase::EntityAi => "entities (of which): mob goals and navigation",
            Phase::EntityMove => "entities (of which): mob movement",
            Phase::EntityBlocks => "entities (of which): mob block effects",
            Phase::EntityPush => "entities (of which): pushing entities",
            Phase::EntitySetup => "entities (of which): per-entity setup",
            Phase::EntityDispatch => "entities (of which): dispatch incl. mob parts",
            Phase::EntityActions => "entities (of which): applying actions",
            Phase::EntityPaths => "entities (of which): mob path searches",
            Phase::EntityNext => "entities (of which): walking the entity list",
            Phase::EntityItems => "entities (of which): item entity ticks",
            Phase::BlockEntities => "block entities",
            Phase::Tracking => "entity tracking",
            Phase::TrackingSend => "entity tracking: sending changes",
            Phase::ChunkSending => "chunk sending",
            Phase::PlayerTicks => "player ticks",
            Phase::NetworkOut => "network out (flush)",
            Phase::Saving => "saving",
            Phase::ChunksBetweenTicks => "chunk system between ticks (not in tick time)",
        }
    }
}

/// One entity in this many gets an individual timer. Entity profiling otherwise takes two
/// clock reads and a hash-map update per entity, which can materially distort the phase it
/// measures. Phase timings remain exact; entity rows are explicitly estimates.
const ENTITY_PROFILE_SAMPLE_EVERY: u32 = 16;

/// Mob ticks by how many others are near them: the first step of the parallel entity tick
/// (docs/parallel-entity-tick.md). Counted for every mob tick while a profile runs, not sampled.
/// The three groups are disjoint: a player near a mob counts as `near_player` first.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Isolation {
    /// Mob ticks counted.
    pub(crate) ticks: u64,
    /// Ticks with no player and no other entity near.
    pub(crate) alone: u64,
    /// Ticks with a player within 16 blocks.
    pub(crate) near_player: u64,
    /// Ticks with another entity whose box reaches the mob's push box (and no player near).
    pub(crate) near_entity: u64,
}

impl Isolation {
    fn add(&mut self, other: Isolation) {
        self.ticks += other.ticks;
        self.alone += other.alone;
        self.near_player += other.near_player;
        self.near_entity += other.near_entity;
    }
}

/// The estimated time of sampled entity ticks by type and chunk.
#[derive(Debug, Default)]
pub(crate) struct EntityProfile {
    pub(crate) by: FxHashMap<(EntityTypeId, ChunkPos), (Duration, u64)>,
    pub(crate) isolation: Isolation,
    current: Option<(EntityTypeId, ChunkPos, Instant)>,
    visited: u64,
}

impl EntityProfile {
    /// Starts a sampled entity tick and closes the previous sampled tick. Unsampled entities
    /// only increment a counter: no clock read, allocation or map access on their behalf.
    pub(crate) fn next(&mut self, kind: EntityTypeId, chunk: ChunkPos) {
        if self.current.is_some() {
            self.close(soulshale_platform::time::now());
        }
        let sample = self
            .visited
            .is_multiple_of(u64::from(ENTITY_PROFILE_SAMPLE_EVERY));
        self.visited = self.visited.wrapping_add(1);
        if sample {
            self.current = Some((kind, chunk, soulshale_platform::time::now()));
        }
    }

    /// The last sampled entity tick ended.
    pub(crate) fn finish(&mut self) {
        if self.current.is_some() {
            self.close(soulshale_platform::time::now());
        }
    }

    /// One mob tick, with whether a player or another entity is near it.
    pub(crate) fn mob_ticked(&mut self, near_player: bool, near_entity: bool) {
        self.isolation.ticks += 1;
        if near_player {
            self.isolation.near_player += 1;
        } else if near_entity {
            self.isolation.near_entity += 1;
        } else {
            self.isolation.alone += 1;
        }
    }

    fn close(&mut self, now: Instant) {
        if let Some((kind, chunk, start)) = self.current.take() {
            let slot = self.by.entry((kind, chunk)).or_default();
            // Scale the sampled observations to the full population. Counts and times in
            // entity rows are estimates; the phase clock above them is not sampled.
            slot.0 += now.saturating_duration_since(start) * ENTITY_PROFILE_SAMPLE_EVERY;
            slot.1 += u64::from(ENTITY_PROFILE_SAMPLE_EVERY);
        }
    }
}

/// What a world measured during a profile.
#[derive(Debug)]
pub(crate) struct WorldProfile {
    phases: [Duration; Phase::ALL.len()],
    ticks: u64,
    last: Instant,
    /// Synchronous chunk loads (count, waited) when the profile started.
    pub(crate) sync_loads_at_start: (u64, Duration),
    /// Synchronous chunk loads during the profile.
    pub(crate) sync_loads: (u64, Duration),
    /// Light updates after block changes when the profile started.
    pub(crate) relights_at_start: Relights,
    /// Light updates after block changes during the profile.
    pub(crate) relights: Relights,
    pub(crate) entities: EntityProfile,
    /// Block entities, scheduled ticks and block events.
    pub(crate) blocks: BlockTimings,
    /// Chunk work done for nothing when the profile started, and during it.
    pub(crate) waste_at_start: ChunkWaste,
    pub(crate) waste: ChunkWaste,
}

impl WorldProfile {
    pub(crate) fn new(sync_loads: (u64, Duration), relights: Relights) -> Self {
        WorldProfile {
            phases: [Duration::ZERO; Phase::ALL.len()],
            ticks: 0,
            last: soulshale_platform::time::now(),
            sync_loads_at_start: sync_loads,
            sync_loads: (0, Duration::ZERO),
            relights_at_start: relights,
            relights: Relights::default(),
            entities: EntityProfile::default(),
            blocks: BlockTimings::default(),
            waste_at_start: ChunkWaste::default(),
            waste: ChunkWaste::default(),
        }
    }

    /// A world tick starts.
    pub(crate) fn begin_tick(&mut self) {
        self.ticks += 1;
        self.resume();
    }

    pub(crate) fn resume(&mut self) {
        self.last = soulshale_platform::time::now();
    }

    /// The time since the last lap belongs to `phase`.
    /// Moves `time` from `from` to `to` (a part of a phase that was timed with it).
    pub(crate) fn reassign(&mut self, from: Phase, to: Phase, time: Duration) {
        if let Some(slot) = self.phases.get_mut(from.index()) {
            *slot = slot.saturating_sub(time);
        }
        if let Some(slot) = self.phases.get_mut(to.index()) {
            *slot += time;
        }
    }

    pub(crate) fn lap(&mut self, phase: Phase) {
        let now = soulshale_platform::time::now();
        if let Some(slot) = self.phases.get_mut(phase.index()) {
            *slot += now.saturating_duration_since(self.last);
        }
        self.last = now;
    }

    /// The world's measured tick time by phase.
    pub(crate) fn phases(&self) -> impl Iterator<Item = (Phase, Duration)> + '_ {
        Phase::ALL.into_iter().zip(self.phases.iter().copied())
    }

    /// The world ticks measured.
    pub(crate) fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Adds `time` to `phase` outside the laps of a tick (work between ticks).
    pub(crate) fn add(&mut self, phase: Phase, time: Duration) {
        if let Some(slot) = self.phases.get_mut(phase.index()) {
            *slot += time;
        }
    }
}

/// What a measurement is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `/soulshale profile`: a report file and a summary.
    Profile,
    /// `/soulshale lag`: the ranked lag report.
    Lag,
}

/// A profile being taken.
struct Session<S> {
    source: S,
    kind: Kind,
    until: Instant,
    started: Instant,
    server: [Duration; 3],
    tick_time: Duration,
    ticks: u64,
}

/// What the server tick reports of itself while a profile runs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ServerLaps {
    pub(crate) before: Duration,
    pub(crate) worlds: Duration,
    pub(crate) after: Duration,
    pub(crate) total: Duration,
}

/// A finished profile's server part, handed to the report with the worlds' parts.
pub(crate) struct Finished<S = CommandSource> {
    pub(crate) source: S,
    pub(crate) kind: Kind,
    pub(crate) wall: Duration,
    pub(crate) ticks: u64,
    pub(crate) server: [Duration; 3],
    pub(crate) tick_time: Duration,
    /// The plugins' own time (the server adds it when the measurement ends).
    pub(crate) plugins: Vec<PluginTime>,
}

/// The profiler of the server (in [`Global`](crate::global::Global)).
pub(crate) struct Profiler<S = CommandSource> {
    active: AtomicBool,
    session: Mutex<Option<Session<S>>>,
    /// A finished profile waits for the worlds' parts.
    collecting: AtomicBool,
}

impl<S> std::fmt::Debug for Profiler<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profiler")
            .field("active", &self.is_active())
            .finish_non_exhaustive()
    }
}

impl<S> Default for Profiler<S> {
    fn default() -> Self {
        Profiler {
            active: AtomicBool::new(false),
            session: Mutex::new(None),
            collecting: AtomicBool::new(false),
        }
    }
}

impl<S> Profiler<S> {
    /// Whether a profile runs: one relaxed load, what the ticks pay without one.
    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    /// Starts a measurement of `seconds`; `false` when one runs or is still being collected.
    pub(crate) fn start(&self, source: S, kind: Kind, seconds: u32) -> bool {
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if session.is_some() || self.collecting.load(Ordering::Acquire) {
            return false;
        }
        let now = soulshale_platform::time::now();
        *session = Some(Session {
            source,
            kind,
            until: now + Duration::from_secs(u64::from(seconds)),
            started: now,
            server: [Duration::ZERO; 3],
            tick_time: Duration::ZERO,
            ticks: 0,
        });
        self.active.store(true, Ordering::Release);
        true
    }

    /// Ends a running measurement of `kind` with the next server tick; `false` without one.
    pub(crate) fn stop(&self, kind: Kind) -> bool {
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match session.as_mut() {
            Some(running) if running.kind == kind => {
                running.until = soulshale_platform::time::now();
                true
            }
            _ => false,
        }
    }

    /// The server tick ended (only called while active): adds its laps; returns the finished
    /// profile once its time is up.
    pub(crate) fn server_tick(&self, laps: ServerLaps) -> Option<Finished<S>> {
        let mut guard = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let session = guard.as_mut()?;
        session.ticks += 1;
        session.tick_time += laps.total;
        for (slot, lap) in session
            .server
            .iter_mut()
            .zip([laps.before, laps.worlds, laps.after])
        {
            *slot += lap;
        }
        if soulshale_platform::time::now() < session.until {
            return None;
        }
        let session = guard.take()?;
        self.collecting.store(true, Ordering::Release);
        self.active.store(false, Ordering::Release);
        Some(Finished {
            source: session.source,
            kind: session.kind,
            wall: session.started.elapsed(),
            ticks: session.ticks,
            server: session.server,
            tick_time: session.tick_time,
            plugins: Vec::new(),
        })
    }

    /// The report of the last profile is out; a new one may start.
    pub(crate) fn collected(&self) {
        self.collecting.store(false, Ordering::Release);
    }
}

/// One line of a report table: a name, the time and the count behind it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) millis_per_tick: f64,
    pub(crate) percent: f64,
    pub(crate) count: u64,
    /// `x z` of a chunk row, for the teleport click.
    pub(crate) chunk: Option<(String, ChunkPos)>,
}

/// A finished profile in numbers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Report {
    pub(crate) seconds: f64,
    pub(crate) ticks: u64,
    pub(crate) mspt: f64,
    pub(crate) phases: Vec<Row>,
    pub(crate) entity_types: Vec<Row>,
    pub(crate) chunks: Vec<Row>,
    pub(crate) plugins: Vec<Row>,
    /// The random tick behaviours by block.
    pub(crate) random_ticks: Vec<Row>,
    /// Sampled block work, aggregated by operation kind.
    pub(crate) block_work: Vec<Row>,
    /// Phase time not directly attributed by the detailed timers; includes loop and profiler overhead.
    pub(crate) unattributed: Vec<Row>,
    /// The natural spawn attempts by category.
    pub(crate) spawning: Vec<Row>,
    /// Mob ticks by their neighbours, all worlds.
    pub(crate) isolation: Isolation,
    pub(crate) sync_loads: (u64, Duration),
    /// Light updates after block changes, all worlds.
    pub(crate) relights: Relights,
    /// Chunk work done for nothing, all worlds.
    pub(crate) waste: ChunkWaste,
}

/// Rows of the report's top lists.
const TOP: usize = 10;

/// Builds the report of a profile from the server's part and each world's
/// (dimension name, profile).
#[allow(
    clippy::too_many_lines,
    reason = "keeps the profiler report aggregation together"
)]
pub(crate) fn report<S>(finished: &Finished<S>, worlds: &[(String, WorldProfile)]) -> Report {
    let ticks = finished.ticks.max(1);
    let per_tick = |d: Duration| d.as_secs_f64() * 1000.0 / ticks as f64;
    let tick_ms = per_tick(finished.tick_time);
    let percent = |ms: f64| {
        if tick_ms > 0.0 {
            ms * 100.0 / tick_ms
        } else {
            0.0
        }
    };
    let row = |name: String, time: Duration, count: u64| {
        let ms = per_tick(time);
        Row {
            name,
            millis_per_tick: ms,
            percent: percent(ms),
            count,
            chunk: None,
        }
    };
    let mut phases = Vec::new();
    phases.push(row(
        "server: before worlds (console, global tasks, joins)".into(),
        finished.server[0],
        0,
    ));
    phases.push(row(
        "server: after worlds (hand-offs, saving)".into(),
        finished.server[2],
        0,
    ));
    let mut types: FxHashMap<EntityTypeId, (Duration, u64)> = FxHashMap::default();
    let mut chunks = Vec::new();
    let mut sync_loads = (0, Duration::ZERO);
    let mut relights = Relights::default();
    let mut waste = ChunkWaste::default();
    let mut random_ticks: FxHashMap<&str, (Duration, u64)> = FxHashMap::default();
    let mut block_work: FxHashMap<String, (Duration, u64)> = FxHashMap::default();
    let mut detailed_entities = Duration::ZERO;
    let mut detailed_random = Duration::ZERO;
    let mut phase_entities = Duration::ZERO;
    let mut phase_random = Duration::ZERO;
    let mut spawning = [(Duration::ZERO, 0); 7];
    let mut isolation = Isolation::default();
    for (dimension, world) in worlds {
        isolation.add(world.entities.isolation);
        let short = dimension.strip_prefix("minecraft:").unwrap_or(dimension);
        for phase in Phase::ALL {
            let time = world.phases.get(phase.index()).copied().unwrap_or_default();
            match phase {
                Phase::Entities => phase_entities += time,
                Phase::RandomTicks => phase_random += time,
                _ => {}
            }
            if time > Duration::ZERO {
                phases.push(row(
                    format!("{short}: {}", phase.label()),
                    time,
                    world.ticks,
                ));
            }
        }
        let mut by_chunk: FxHashMap<ChunkPos, (Duration, u64)> = FxHashMap::default();
        for ((kind, pos), (time, count)) in &world.entities.by {
            detailed_entities += *time;
            for slot in [
                types.entry(*kind).or_default(),
                by_chunk.entry(*pos).or_default(),
            ] {
                slot.0 += *time;
                slot.1 += *count;
            }
        }
        for (pos, (time, count)) in by_chunk {
            let mut r = row(format!("{short} {} {}", pos.x, pos.z), time, count);
            r.chunk = Some((dimension.clone(), pos));
            chunks.push(r);
        }
        for ((cost, _), (time, count)) in &world.blocks.costs {
            let (registry, id, label) = match cost {
                BlockCost::BlockEntity(id) => (
                    Some(&soulshale_data::registry::BLOCK_ENTITY_TYPE),
                    *id,
                    "block entity",
                ),
                BlockCost::BlockTick(id) => (
                    Some(&soulshale_data::registry::BLOCK),
                    *id,
                    "scheduled block tick",
                ),
                BlockCost::FluidTick(id) => (
                    Some(&soulshale_data::registry::FLUID),
                    *id,
                    "scheduled fluid tick",
                ),
                BlockCost::BlockEvent(id) => {
                    (Some(&soulshale_data::registry::BLOCK), *id, "block event")
                }
                BlockCost::RandomTick(id) => {
                    (Some(&soulshale_data::registry::BLOCK), *id, "random tick")
                }
                BlockCost::Precipitation => (None, 0, "precipitation (snow, ice)"),
            };
            let name = registry.and_then(|r| r.name(id)).map_or_else(
                || label.to_owned(),
                |n| format!("{} ({label})", short_name(n)),
            );
            let slot = block_work.entry(name).or_default();
            slot.0 += *time;
            slot.1 += *count;
            match cost {
                BlockCost::RandomTick(_) | BlockCost::Precipitation => {
                    detailed_random += *time;
                    let random_name = match cost {
                        BlockCost::RandomTick(block) => soulshale_data::registry::BLOCK
                            .name(*block)
                            .map_or("unknown", short_name),
                        _ => "precipitation (snow, ice)",
                    };
                    let random = random_ticks.entry(random_name).or_default();
                    random.0 += *time;
                    random.1 += *count;
                }
                _ => {}
            }
        }
        for (slot, (time, count)) in spawning.iter_mut().zip(world.blocks.spawning) {
            slot.0 += time;
            slot.1 += count;
        }
        sync_loads.0 += world.sync_loads.0;
        sync_loads.1 += world.sync_loads.1;
        relights.computed += world.relights.computed;
        relights.discarded += world.relights.discarded;
        relights.time += world.relights.time;
        waste.add(world.waste);
    }
    let by_time = |a: &Row, b: &Row| b.millis_per_tick.total_cmp(&a.millis_per_tick);
    phases.sort_by(by_time);
    let mut entity_types: Vec<Row> = types
        .into_iter()
        .map(|(kind, (time, count))| {
            let name = kind.name();
            row(
                name.strip_prefix("minecraft:").unwrap_or(name).to_owned(),
                time,
                count,
            )
        })
        .collect();
    entity_types.sort_by(by_time);
    chunks.sort_by(by_time);
    chunks.truncate(TOP);
    let mut plugins: Vec<Row> = finished
        .plugins
        .iter()
        .map(|p| row(p.name.clone(), p.time, p.calls))
        .collect();
    plugins.sort_by(by_time);
    let mut random_ticks: Vec<Row> = random_ticks
        .into_iter()
        .map(|(name, (time, count))| row(name.to_owned(), time, count))
        .collect();
    random_ticks.sort_by(by_time);
    let mut spawning: Vec<Row> = Category::ALL
        .into_iter()
        .zip(spawning)
        .filter(|(_, (_, count))| *count > 0)
        .map(|(category, (time, count))| row(category.name().to_owned(), time, count))
        .collect();
    spawning.sort_by(by_time);
    let mut block_work: Vec<Row> = block_work
        .into_iter()
        .map(|(name, (time, count))| row(name, time, count))
        .collect();
    block_work.sort_by(by_time);
    let mut unattributed = Vec::new();
    for (name, phase, accounted) in [
        (
            "Entities: phase time not attributed to entity rows",
            phase_entities,
            detailed_entities,
        ),
        (
            "Random ticks: phase time not attributed to handlers",
            phase_random,
            detailed_random,
        ),
    ] {
        unattributed.push(row(name.to_owned(), phase.saturating_sub(accounted), 0));
    }
    Report {
        seconds: finished.wall.as_secs_f64(),
        ticks: finished.ticks,
        mspt: tick_ms,
        phases,
        entity_types,
        chunks,
        plugins,
        random_ticks,
        block_work,
        unattributed,
        spawning,
        isolation,
        sync_loads,
        relights,
        waste,
    }
}

fn short_name(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// The report as text (the file under `profiles/`).
pub(crate) fn report_text(report: &Report, version: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Soulshale profile ({version})");
    let _ = writeln!(
        out,
        "Phase times are direct. Entity and detailed block rows sample 1-in-{ENTITY_PROFILE_SAMPLE_EVERY} (estimated time/count); spawn categories are timed per attempt. Phase remainders include uninstrumented work and profiler overhead, so are not automatically waste."
    );
    let _ = writeln!(
        out,
        "{:.1} s, {} ticks, {:.2} ms per tick on average (TPS {:.2})",
        report.seconds,
        report.ticks,
        report.mspt,
        if report.seconds > 0.0 {
            report.ticks as f64 / report.seconds
        } else {
            0.0
        }
    );
    let _ = writeln!(
        out,
        "Synchronous chunk loads that blocked the tick: {} ({} ms)",
        report.sync_loads.0,
        report.sync_loads.1.as_millis()
    );
    let i = report.isolation;
    let share = |n: u64| {
        if i.ticks > 0 {
            n as f64 * 100.0 / i.ticks as f64
        } else {
            0.0
        }
    };
    let _ = writeln!(
        out,
        "Mob ticks by neighbours (step 1 of the parallel entity tick): {} ticks, {} alone ({:.1} %), {} with a player within 16 blocks ({:.1} %), {} with another entity whose box reaches theirs ({:.1} %)",
        i.ticks,
        i.alone,
        share(i.alone),
        i.near_player,
        share(i.near_player),
        i.near_entity,
        share(i.near_entity)
    );
    let _ = writeln!(
        out,
        "Light after block changes: {} changed chunks computed in {} ms (worker threads), {} of them thrown away and computed again",
        report.relights.computed,
        report.relights.time.as_millis(),
        report.relights.discarded
    );
    let w = &report.waste;
    let _ = writeln!(
        out,
        "Chunk work for nothing (of {} chunks made full): {} steps skipped and {} loads cancelled before they ran, {} jobs finished for chunks nobody needed any more, {} chunks unloaded before full, {} full chunks unloaded unsent, {} chunks loaded again within {} s of their unload",
        w.made_full,
        w.steps_skipped,
        w.loads_cancelled,
        w.done_unneeded,
        w.unloaded_unfinished,
        w.unloaded_unsent,
        w.reloaded,
        soulshale_world::chunks::RELOAD_WINDOW_TICKS / 20,
    );
    for (title, rows) in [
        ("Tick phases (direct wall-clock totals)", &report.phases),
        (
            "Unattributed phase time (not proven wasted)",
            &report.unattributed,
        ),
        ("Entities by type (sampled estimates)", &report.entity_types),
        ("Chunks by entity time", &report.chunks),
        ("Plugins (own time, calls)", &report.plugins),
        (
            "Block work by kind (sampled estimates, all rows)",
            &report.block_work,
        ),
        (
            "Random tick handlers by block (sampled time and estimated calls)",
            &report.random_ticks,
        ),
        (
            "Spawning by category (attempts; tile mode sums the threads)",
            &report.spawning,
        ),
    ] {
        let _ = writeln!(out, "\n{title}:");
        for r in rows {
            let _ = writeln!(
                out,
                "  {:>8.3} ms/tick {:>6.2} %  {:>9}  {}",
                r.millis_per_tick, r.percent, r.count, r.name
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished(ticks: u64, tick_ms: u64) -> Finished<()> {
        Finished {
            source: (),
            kind: Kind::Profile,
            wall: Duration::from_secs(1),
            ticks,
            server: [Duration::from_millis(ticks), Duration::ZERO, Duration::ZERO],
            tick_time: Duration::from_millis(ticks * tick_ms),
            plugins: Vec::new(),
        }
    }

    #[test]
    fn report_sorts_phases_types_and_chunks_by_time() {
        let mut world = WorldProfile::new((0, Duration::ZERO), Relights::default());
        world.ticks = 20;
        world.add(Phase::Entities, Duration::from_millis(60));
        world.add(Phase::Chunks, Duration::from_millis(30));
        let zombie = EntityTypeId::by_name("minecraft:zombie").unwrap();
        let cow = EntityTypeId::by_name("minecraft:cow").unwrap();
        world.entities.by.insert(
            (zombie, ChunkPos::new(1, 2)),
            (Duration::from_millis(40), 100),
        );
        world
            .entities
            .by
            .insert((cow, ChunkPos::new(1, 2)), (Duration::from_millis(10), 20));
        world
            .entities
            .by
            .insert((cow, ChunkPos::new(0, 0)), (Duration::from_millis(10), 20));
        let grass = soulshale_data::registry::BLOCK
            .id("minecraft:grass_block")
            .unwrap();
        world.blocks.costs.insert(
            (BlockCost::RandomTick(grass), ChunkPos::new(0, 0)),
            (Duration::from_millis(4), 80),
        );
        world.blocks.spawning[Category::Ambient.index()] = (Duration::from_millis(2), 50);
        let report = report(
            &finished(20, 5),
            &[("minecraft:overworld".to_owned(), world)],
        );
        assert_eq!(report.ticks, 20);
        assert!((report.mspt - 5.0).abs() < 1e-9);
        let names: Vec<&str> = report.phases.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "overworld: entities",
                "overworld: chunk system (load, light)",
                "server: before worlds (console, global tasks, joins)",
                "server: after worlds (hand-offs, saving)",
            ]
        );
        let first = &report.phases[0];
        assert!((first.millis_per_tick - 3.0).abs() < 1e-9);
        assert!((first.percent - 60.0).abs() < 1e-9);
        assert_eq!(report.entity_types[0].name, "zombie");
        assert_eq!(report.entity_types[1].name, "cow");
        assert_eq!(report.chunks[0].name, "overworld 1 2");
        assert_eq!(
            report.chunks[0].chunk,
            Some(("minecraft:overworld".to_owned(), ChunkPos::new(1, 2)))
        );
        assert_eq!(report.random_ticks[0].name, "grass_block");
        assert_eq!(report.random_ticks[0].count, 80);
        assert_eq!(report.spawning.len(), 1);
        assert_eq!(report.spawning[0].name, "ambient");
        assert!((report.spawning[0].millis_per_tick - 0.1).abs() < 1e-9);
        let text = report_text(&report, "Soulshale test");
        assert!(text.contains("20 ticks"), "{text}");
        assert!(text.contains("zombie"), "{text}");
        assert!(text.contains("Mob ticks by neighbours"), "{text}");
    }

    #[test]
    fn isolation_groups_are_disjoint_and_add_up() {
        let mut p = EntityProfile::default();
        p.mob_ticked(false, false);
        // A player near a mob counts as a player, not as an entity.
        p.mob_ticked(true, true);
        p.mob_ticked(false, true);
        assert_eq!(
            p.isolation,
            Isolation {
                ticks: 3,
                alone: 1,
                near_player: 1,
                near_entity: 1,
            }
        );
        let mut total = Isolation::default();
        total.add(p.isolation);
        total.add(p.isolation);
        assert_eq!(total.ticks, 6);
        assert_eq!(
            total.alone + total.near_player + total.near_entity,
            total.ticks
        );
    }

    #[test]
    fn entity_profile_samples_ticks_and_keeps_sampled_chunk() {
        let mut p = EntityProfile::default();
        let pig = EntityTypeId::by_name("minecraft:pig").unwrap();
        for i in 0..32 {
            let chunk = i32::from(i >= 16);
            p.next(pig, ChunkPos::new(0, chunk));
        }
        p.finish();
        assert_eq!(p.by.values().map(|t| t.1).sum::<u64>(), 32);
        assert_eq!(p.by.len(), 2);
        assert!(p.current.is_none());
    }

    #[test]
    fn one_profile_at_a_time() {
        let profiler = Profiler::<()>::default();
        assert!(!profiler.is_active());
        assert!(profiler.start((), Kind::Profile, 0));
        assert!(profiler.is_active());
        assert!(!profiler.start((), Kind::Profile, 0));
        let laps = ServerLaps {
            before: Duration::from_millis(1),
            worlds: Duration::from_millis(2),
            after: Duration::ZERO,
            total: Duration::from_millis(3),
        };
        let done = profiler
            .server_tick(laps)
            .expect("zero seconds end at once");
        assert_eq!(done.ticks, 1);
        assert!(!profiler.is_active());
        assert!(!profiler.start((), Kind::Profile, 0), "still collecting");
        profiler.collected();
        assert!(profiler.start((), Kind::Profile, 0));
    }
}
