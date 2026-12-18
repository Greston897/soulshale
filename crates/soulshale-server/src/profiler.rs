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
use soulshale_game::level::timings::{BlockCost, BlockTimings};
use soulshale_game::mob::spawn::Category;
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
    /// Random ticks, weather ticks of the chunks.
    RandomTicks,
    /// Block events (pistons, note blocks, chests).
    BlockEvents,
    /// Entity ticks.
    Entities,
    /// Block entity ticks (hoppers, furnaces, spawners).
    BlockEntities,
    /// The entity tracker and its packets.
    Tracking,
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
    pub(crate) const ALL: [Phase; 19] = [
        Phase::NetworkIn,
        Phase::Plugins,
        Phase::Players,
        Phase::Functions,
        Phase::WorldState,
        Phase::BlockTicks,
        Phase::Raids,
        Phase::Chunks,
        Phase::Spawning,
        Phase::RandomTicks,
        Phase::BlockEvents,
        Phase::Entities,
        Phase::BlockEntities,
        Phase::Tracking,
        Phase::ChunkSending,
        Phase::PlayerTicks,
        Phase::NetworkOut,
        Phase::Saving,
        Phase::ChunksBetweenTicks,
    ];

    #[inline]
    fn index(self) -> usize {
        usize::from(self as u8)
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
            Phase::RandomTicks => "random ticks",
            Phase::BlockEvents => "block events (pistons)",
            Phase::Entities => "entities",
            Phase::BlockEntities => "block entities",
            Phase::Tracking => "entity tracking",
            Phase::ChunkSending => "chunk sending",
            Phase::PlayerTicks => "player ticks",
            Phase::NetworkOut => "network out (flush)",
            Phase::Saving => "saving",
            Phase::ChunksBetweenTicks => "chunk system between ticks (not in tick time)",
        }
    }
}

/// The time of the ticked entities by type and chunk. One entity tick in
/// [`EntityProfile::sample_every`] is timed and stands for that many: the report keeps
/// its rows while the profile costs a fraction of every entity tick.
#[derive(Debug)]
pub(crate) struct EntityProfile {
    pub(crate) by: FxHashMap<(EntityTypeId, ChunkPos), (Duration, u64)>,
    current: Option<(EntityTypeId, ChunkPos, Instant)>,
    /// The entities seen this profile, to sample one in [`EntityProfile::sample_every`].
    seen: u32,
    /// How many entity ticks one timed one stands for ([`soulshale_game::mob::profile::SAMPLE_RATE`]
    /// in the server; `1` times every entity exactly).
    sample_every: u32,
    /// Mob tick decisions by type: full, throttled, inactive, selectors only.
    pub(crate) decisions: FxHashMap<EntityTypeId, [u64; 4]>,
    /// Wall time and number of deferred path requests, outside the individual mob timers.
    pub(crate) paths: (Duration, u64),
    /// Selected operations within individual mob ticks; brain details are nested in AI.
    pub(crate) parts: soulshale_game::mob::profile::MobParts,
}

impl Default for EntityProfile {
    fn default() -> Self {
        Self {
            by: FxHashMap::default(),
            current: None,
            seen: 0,
            sample_every: soulshale_game::mob::profile::SAMPLE_RATE,
            decisions: FxHashMap::default(),
            paths: (Duration::ZERO, 0),
            parts: soulshale_game::mob::profile::MobParts::default(),
        }
    }
}

impl EntityProfile {
    /// The next entity's tick starts; the one before ends. One entity in
    /// [`EntityProfile::sample_every`] is timed and stands for that many; the others cost
    /// no clock when no span is open.
    pub(crate) fn next(&mut self, kind: EntityTypeId, chunk: ChunkPos) {
        self.seen = self.seen.wrapping_add(1);
        let sample = self.seen.is_multiple_of(self.sample_every);
        if self.current.is_none() && !sample {
            return;
        }
        let now = soulshale_platform::time::now();
        self.close(now);
        if sample {
            self.current = Some((kind, chunk, now));
        }
    }

    /// The last entity's tick ended.
    pub(crate) fn finish(&mut self) {
        if self.current.is_some() {
            self.close(soulshale_platform::time::now());
        }
    }

    fn close(&mut self, now: Instant) {
        if let Some((kind, chunk, start)) = self.current.take() {
            let spent = now.saturating_duration_since(start);
            let slot = self.by.entry((kind, chunk)).or_default();
            slot.0 += spent.saturating_mul(self.sample_every);
            slot.1 += u64::from(self.sample_every);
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
    /// Owner-thread operations inside chunk ticks (not between-tick pump or worker CPU).
    pub(crate) chunk_runtime:
        [(Duration, u64); soulshale_world::chunks::CHUNK_PROFILE_LABELS.len()],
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
            chunk_runtime: [(Duration::ZERO, 0);
                soulshale_world::chunks::CHUNK_PROFILE_LABELS.len()],
        }
    }

    /// A world tick starts.
    #[cfg(test)]
    pub(crate) fn begin_tick(&mut self) {
        self.begin_tick_at(soulshale_platform::time::now());
    }

    /// A world tick starts at `now` (reusing the caller's timestamp).
    pub(crate) fn begin_tick_at(&mut self, now: Instant) {
        self.ticks += 1;
        self.last = now;
    }

    /// The time since the last lap belongs to `phase`.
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
    tick_samples: Vec<Duration>,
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
    /// Per-tick durations, bounded to avoid unbounded memory use.
    pub(crate) tick_samples: Vec<Duration>,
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
            tick_samples: Vec::new(),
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
        // A 600-second profile normally has about 12,000 ticks.
        if session.tick_samples.len() < 100_000 {
            session.tick_samples.push(laps.total);
        }
        for (slot, lap) in session
            .server
            .iter_mut()
            .zip([laps.before, laps.worlds, laps.after])
        {
            *slot += lap;
        }
        let now = soulshale_platform::time::now();
        if now < session.until {
            return None;
        }
        let session = guard.take()?;
        self.collecting.store(true, Ordering::Release);
        self.active.store(false, Ordering::Release);
        Some(Finished {
            source: session.source,
            kind: session.kind,
            wall: now.saturating_duration_since(session.started),
            ticks: session.ticks,
            server: session.server,
            tick_time: session.tick_time,
            tick_samples: session.tick_samples,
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
    /// Sorted tick durations in milliseconds, for percentiles in the text report.
    pub(crate) tick_samples_ms: Vec<f64>,
    /// Per world, per kind counts of activation decisions.
    pub(crate) mob_decisions: Vec<(String, String, [u64; 4])>,
    /// Deferred path wall time and requests by world.
    pub(crate) path_phases: Vec<(String, f64, u64)>,
    /// Measured operations inside mob ticks, by dimension and mob kind.
    pub(crate) mob_parts: Vec<Row>,
    /// Entity timings by dimension, chunk and type.
    pub(crate) entity_locations: Vec<Row>,
    /// Timed block entities, scheduled block/fluid ticks and events.
    pub(crate) block_work: Vec<Row>,
    /// Selected spawning and random tick operations, wall time per world.
    pub(crate) phase_details: Vec<Row>,
    /// Chunk-level random tick loops and block-related hotspots.
    pub(crate) random_chunk_work: Vec<Row>,
    pub(crate) block_locations: Vec<Row>,
    pub(crate) phases: Vec<Row>,
    pub(crate) entity_types: Vec<Row>,
    pub(crate) chunks: Vec<Row>,
    pub(crate) plugins: Vec<Row>,
    /// The random tick behaviours by block.
    pub(crate) random_ticks: Vec<Row>,
    /// The natural spawn attempts by category.
    pub(crate) spawning: Vec<Row>,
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
    reason = "the tables of the report are one straight walk over the measured parts"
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
    let mut tick_samples_ms: Vec<f64> = finished
        .tick_samples
        .iter()
        .map(|d| d.as_secs_f64() * 1000.0)
        .collect();
    tick_samples_ms.sort_by(f64::total_cmp);
    let mut mob_decisions = Vec::new();
    let mut mob_parts = Vec::new();
    let mut entity_locations = Vec::new();
    let mut block_work: FxHashMap<String, (Duration, u64)> = FxHashMap::default();
    let mut phase_details = Vec::new();
    let mut random_chunk_work = Vec::new();
    let mut block_locations = Vec::new();
    let mut path_phases = Vec::new();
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
    let mut spawning = [(Duration::ZERO, 0); 7];
    for (dimension, world) in worlds {
        let short = dimension.strip_prefix("minecraft:").unwrap_or(dimension);
        for phase in Phase::ALL {
            let time = world.phases.get(phase.index()).copied().unwrap_or_default();
            if time > Duration::ZERO {
                phases.push(row(
                    format!("{short}: {}", phase.label()),
                    time,
                    world.ticks,
                ));
            }
        }
        for (label, (time, count)) in soulshale_world::chunks::CHUNK_PROFILE_LABELS
            .iter()
            .zip(world.chunk_runtime)
        {
            if count > 0 {
                phase_details.push(row(format!("{short}: chunk tick / {label}"), time, count));
            }
        }
        for (index, (label, (time, count))) in soulshale_game::level::timings::PHASE_DETAILS
            .iter()
            .zip(world.blocks.phase_details)
            .enumerate()
        {
            // The same phase can be measured at several distinct call sites. Keep them apart.
            let mut found_site = false;
            for (&(site_index, file, line), &(spent, calls)) in &world.blocks.phase_sites {
                if site_index == index && calls > 0 {
                    found_site = true;
                    phase_details.push(row(
                        format!("{short}: {label} [timer end: {file}:{line}]"),
                        spent,
                        calls,
                    ));
                }
            }
            if !found_site && count > 0 {
                phase_details.push(row(
                    format!("{short}: {label} [source unavailable]"),
                    time,
                    count,
                ));
            }
        }
        for (pos, (time, count)) in &world.blocks.random_chunks {
            random_chunk_work.push(row(format!("{short} {} {}", pos.x, pos.z), *time, *count));
        }
        for (kind, part, site, time, count) in world.entities.parts.rows() {
            mob_parts.push(row(
                format!(
                    "{short}: {} / {} [timer call: {}:{}]",
                    short_name(kind.name()),
                    part.label(),
                    site.file,
                    site.line
                ),
                time,
                count,
            ));
        }
        for (kind, counts) in &world.entities.decisions {
            mob_decisions.push((
                short.to_owned(),
                short_name(kind.name()).to_owned(),
                *counts,
            ));
        }
        if world.entities.paths.1 > 0 {
            path_phases.push((
                short.to_owned(),
                per_tick(world.entities.paths.0),
                world.entities.paths.1,
            ));
        }
        let mut by_chunk: FxHashMap<ChunkPos, (Duration, u64)> = FxHashMap::default();
        for ((kind, pos), (time, count)) in &world.entities.by {
            entity_locations.push(row(
                format!("{short} {} {}: {}", pos.x, pos.z, short_name(kind.name())),
                *time,
                *count,
            ));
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
        for ((cost, pos), (time, count)) in &world.blocks.costs {
            let kind = match cost {
                BlockCost::BlockEntity(id) => format!(
                    "block entity {}",
                    soulshale_data::registry::BLOCK_ENTITY_TYPE
                        .name(*id)
                        .map_or("unknown", short_name)
                ),
                BlockCost::BlockTick(id) => format!(
                    "scheduled block {}",
                    soulshale_data::registry::BLOCK
                        .name(*id)
                        .map_or("unknown", short_name)
                ),
                BlockCost::FluidTick(id) => format!(
                    "scheduled fluid {}",
                    soulshale_data::registry::FLUID
                        .name(*id)
                        .map_or("unknown", short_name)
                ),
                BlockCost::BlockEvent(id) => format!(
                    "block event {}",
                    soulshale_data::registry::BLOCK
                        .name(*id)
                        .map_or("unknown", short_name)
                ),
                BlockCost::RandomTick(id) => format!(
                    "random block {}",
                    soulshale_data::registry::BLOCK
                        .name(*id)
                        .map_or("unknown", short_name)
                ),
                BlockCost::Precipitation => "precipitation".to_owned(),
            };
            block_locations.push(row(
                format!("{short} {} {}: {kind}", pos.x, pos.z),
                *time,
                *count,
            ));
            let block_name = |id| {
                soulshale_data::registry::BLOCK
                    .name(id)
                    .map_or("unknown", short_name)
            };
            let work = match cost {
                BlockCost::BlockEntity(id) => Some(format!(
                    "{short}: block entity {}",
                    soulshale_data::registry::BLOCK_ENTITY_TYPE
                        .name(*id)
                        .map_or("unknown", short_name)
                )),
                BlockCost::BlockTick(id) => {
                    Some(format!("{short}: scheduled block {}", block_name(*id)))
                }
                BlockCost::FluidTick(id) => Some(format!(
                    "{short}: scheduled fluid {}",
                    soulshale_data::registry::FLUID
                        .name(*id)
                        .map_or("unknown", short_name)
                )),
                BlockCost::BlockEvent(id) => {
                    Some(format!("{short}: block event {}", block_name(*id)))
                }
                _ => None,
            };
            if let Some(name) = work {
                let slot = block_work.entry(name).or_default();
                slot.0 += *time;
                slot.1 += *count;
            }
            let name = match cost {
                BlockCost::RandomTick(block) => soulshale_data::registry::BLOCK
                    .name(*block)
                    .map_or("unknown", short_name),
                BlockCost::Precipitation => "precipitation (snow, ice)",
                _ => continue,
            };
            let slot = random_ticks.entry(name).or_default();
            slot.0 += *time;
            slot.1 += *count;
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
    mob_parts.sort_by(by_time);
    entity_locations.sort_by(by_time);
    phase_details.sort_by(by_time);
    random_chunk_work.sort_by(by_time);
    random_chunk_work.truncate(30);
    block_locations.sort_by(by_time);
    block_locations.truncate(40);
    entity_locations.truncate(30);
    let mut block_work: Vec<Row> = block_work
        .into_iter()
        .map(|(name, (time, count))| row(name, time, count))
        .collect();
    block_work.sort_by(by_time);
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
    mob_decisions.sort_by(|a, b| {
        b.2.iter()
            .sum::<u64>()
            .cmp(&a.2.iter().sum::<u64>())
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    path_phases.sort_by(|a, b| b.1.total_cmp(&a.1));
    Report {
        tick_samples_ms,
        mob_decisions,
        path_phases,
        mob_parts,
        entity_locations,
        block_work,
        phase_details,
        random_chunk_work,
        block_locations,
        seconds: finished.wall.as_secs_f64(),
        ticks: finished.ticks,
        mspt: tick_ms,
        phases,
        entity_types,
        chunks,
        plugins,
        random_ticks,
        spawning,
        sync_loads,
        relights,
        waste,
    }
}

fn short_name(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// The report as text (the file under `profiles/`).
#[allow(
    clippy::too_many_lines,
    reason = "the text of the report is one straight render of its tables"
)]
pub(crate) fn report_text(report: &Report, version: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Soulshale profile ({version})");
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
    if !report.tick_samples_ms.is_empty() {
        let percentile = |percent: usize| {
            let n = report.tick_samples_ms.len();
            let index = (n * percent).div_ceil(100).saturating_sub(1).min(n - 1);
            report.tick_samples_ms[index]
        };
        let _ = writeln!(
            out,
            "Tick duration ({} samples): p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms, max {:.3} ms",
            report.tick_samples_ms.len(),
            percentile(50),
            percentile(95),
            percentile(99),
            report.tick_samples_ms[report.tick_samples_ms.len() - 1],
        );
        if (report.tick_samples_ms.len() as u64) < report.ticks {
            let _ = writeln!(
                out,
                "Tick sample limit reached: percentiles cover only the first {} ticks.",
                report.tick_samples_ms.len()
            );
        }
    }
    let _ = writeln!(
        out,
        "How to read: ms/tick is total measured time divided by server ticks, not wall duration. Percent is relative to average server tick. Count is measured calls or samples, never unique entities. World phases can run in parallel; spawn category times may sum worker threads. Do not add parallel or nested rows. Timed sub-operations cover only named calls; the remainder is not attributed. File:line is the timer call or end of the measured scope in this build, not the exact costly instruction; time includes everything called below that scope. Per-type entity time excludes deferred paths. Profiling itself adds overhead, especially for very short calls; compare normal MSPT separately."
    );
    let _ = writeln!(
        out,
        "Mob decisions: full = normal tick; throttled = movement with reduced AI; inactive = ageing/despawn work; selectors-only = limited goal work. These are tick decisions, not mob counts. Activation is checked only for eligible mobs in block-ticking chunks."
    );
    let _ = writeln!(
        out,
        "Chunk counters cover the measurement window, not necessarily the same chunks: full/unloaded/reloaded values are not a ratio. Unsent chunks can be needed as dependencies. Chunk runtime detail measures owner-thread Chunks::tick only; between-tick pump and background CPU have separate or incomplete coverage."
    );
    let _ = writeln!(
        out,
        "Synchronous chunk loads that blocked the tick: {} ({} ms)",
        report.sync_loads.0,
        report.sync_loads.1.as_millis()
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
    let _ = writeln!(
        out,
        "\nMob activation decisions by world and type (total decisions, not unique mobs; only mobs reaching the activation check):"
    );
    for (world, kind, counts) in &report.mob_decisions {
        let _ = writeln!(
            out,
            "  {world} {kind}: full {}  throttled {}  inactive {}  selectors-only {}",
            counts[0], counts[1], counts[2], counts[3]
        );
    }
    let _ = writeln!(
        out,
        "\nDeferred pathfinding (wall time in entity phase, includes dispatch and delivery; not worker CPU time or synchronous searches):"
    );
    for (world, ms, count) in &report.path_phases {
        let _ = writeln!(out, "  {world}: {ms:.3} ms/tick, {count} queued searches");
    }
    for (title, rows) in [
        ("Tick phases", &report.phases),
        (
            "Phase details (selected inclusive wall times; chunk tick details exclude pump and worker CPU)",
            &report.phase_details,
        ),
        ("Entities by type", &report.entity_types),
        (
            "Mob operations by world and type (selected wall-clock calls; base/travel/brain subparts are nested, and outside-range despawn is outside entity totals; do not add rows)",
            &report.mob_parts,
        ),
        (
            "Entity hotspots by world, chunk and type (top 30)",
            &report.entity_locations,
        ),
        (
            "Block entities, scheduled ticks and events by world and kind (included in their phases)",
            &report.block_work,
        ),
        (
            "Serial random tick hotspots by world and chunk (inclusive, top 30; not available in tiled mode)",
            &report.random_chunk_work,
        ),
        (
            "Block, fluid and precipitation hotspots by world and chunk (handler time only, top 40)",
            &report.block_locations,
        ),
        ("Chunks by entity time", &report.chunks),
        ("Plugins (own time, calls)", &report.plugins),
        (
            "Random ticks by block (behaviours, calls)",
            &report.random_ticks,
        ),
        (
            "Spawning by category (attempts; tile mode sums the threads)",
            &report.spawning,
        ),
    ] {
        let _ = writeln!(out, "\n{title}:");
        for r in rows {
            if r.count > 0 && report.ticks > 0 {
                let per_tick = r.count as f64 / report.ticks as f64;
                let micros = r.millis_per_tick * 1000.0 / per_tick;
                let _ = writeln!(
                    out,
                    "  {:>8.3} ms/tick {:>6.2} %  {:>9}  {:>8.2} calls/tick {:>9.2} us/call  {}",
                    r.millis_per_tick, r.percent, r.count, per_tick, micros, r.name
                );
            } else {
                let _ = writeln!(
                    out,
                    "  {:>8.3} ms/tick {:>6.2} %  {:>9}  {}",
                    r.millis_per_tick, r.percent, r.count, r.name
                );
            }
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
            tick_samples: vec![
                Duration::from_millis(tick_ms);
                usize::try_from(ticks).expect("a test's sample count fits usize")
            ],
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
        world.entities.decisions.insert(zombie, [10, 20, 30, 40]);
        for _ in 0..5 {
            world.entities.parts.record(
                zombie,
                soulshale_game::mob::profile::MobPart::Goals,
                Duration::from_millis(2),
            );
        }
        world.entities.paths = (Duration::from_millis(20), 12);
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
        world.blocks.phase_details[0] = (Duration::from_millis(4), 20);
        world
            .blocks
            .phase_sites
            .insert((0, "crates/example.rs", 42), (Duration::from_millis(4), 20));
        world.chunk_runtime[1] = (Duration::from_millis(6), 20);
        world
            .blocks
            .random_chunks
            .insert(ChunkPos::new(0, 0), (Duration::from_millis(10), 20));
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
        assert!(
            text.contains("overworld: zombie / goal selector [timer call:"),
            "{text}"
        );
        assert!(text.contains("profiler.rs:"), "{text}");
        assert!(
            text.contains(
                "serial spawn: build mob counts and caps [timer end: crates/example.rs:42]"
            ),
            "{text}"
        );
        assert!(text.contains("not the exact costly instruction"), "{text}");
        assert!(
            text.contains("chunk tick / apply completed chunk jobs"),
            "{text}"
        );
        assert!(text.contains("overworld 1 2: zombie"), "{text}");
        assert!(
            text.contains("overworld 0 0: random block grass_block"),
            "{text}"
        );
        assert_eq!(report.random_chunk_work.len(), 1);
        assert!(text.contains("p95 5.000 ms"), "{text}");
        assert!(
            text.contains("full 10  throttled 20  inactive 30  selectors-only 40"),
            "{text}"
        );
        assert!(
            text.contains("overworld: 1.000 ms/tick, 12 queued searches"),
            "{text}"
        );
    }

    #[test]
    fn entity_laps_go_to_the_entity_before() {
        let mut p = EntityProfile {
            sample_every: 1,
            ..Default::default()
        };
        let pig = EntityTypeId::by_name("minecraft:pig").unwrap();
        p.next(pig, ChunkPos::new(0, 0));
        p.next(pig, ChunkPos::new(0, 1));
        p.finish();
        assert_eq!(p.by.values().map(|t| t.1).sum::<u64>(), 2);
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
