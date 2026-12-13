//! The chunk runtime of one world (architecture 9.2): chunk map, tickets and levels, the chunk
//! scheduler, block access and saving. Sending chunks to players is the game's
//! (`soulshale_game::player::chunks`); players keep their chunks loaded with tickets
//! ([`Chunks::player_ticket_level`]).
//!
//! [`Chunks`] is owned by the world's thread. Everything slow runs as background jobs on the
//! [`Executor`] (the compute pool): decoding and encoding chunk records with the world's
//! [`ChunkCodec`], generation steps through `chunk-generator`, light through `light-engine`.
//! Jobs get snapshots (`Arc<ProtoChunk>`, sections are `Arc`s too) and send their results back
//! over a channel; [`Chunks::tick`] applies them on the world thread. A live (full) chunk is
//! changed only by the world thread, copy-on-write if a job still holds a snapshot.
//!
//! Records are read and written through the asynchronous `chunk-storage` slot
//! ([`ChunkStore`], #47): requests carry a token, results arrive in this world's inbox. The
//! store answers a load of a chunk whose save is still queued from the pending save
//! (read-your-writes); only the short window while a snapshot is encoded is covered here.
//!
//! Saving runs in rounds ([`Chunks::start_save_round`]): the changed chunks are captured after
//! the world tick from the tick's remaining time ([`Chunks::autosave_step`]), at least
//! `min_chunks_per_tick` per tick, encoded on the pool in jobs of about 1 ms, and committed once
//! all are submitted. Chunks that unload are saved at once and committed within the commit
//! interval.
//!
//! Scheduling follows Vanilla's generation pyramid: a chunk's level decides the status it must
//! reach; a step runs once every chunk in its requirement radius has the required status.
//! Tickets reach only the levels the game reads ([`MAX_TICKET_LEVEL`]); a chunk with a ticket
//! that must still be generated gets a generation ticket, whose levels up to [`MAX_LEVEL`] keep
//! the chunks its steps need. Those are loaded only once a step asks for them, so already
//! generated terrain keeps no pyramid in memory (#47 D3). Chunks waiting for a neighbour are parked on it and checked again only when it makes
//! progress. Steps with a block write radius (features) take their neighbours exclusively;
//! light results combine by maximum and need no exclusive access.
//!
//! Between ticks the owner may call [`Chunks::pump`] when the runtime's waker
//! ([`Chunks::set_waker`]) reports finished jobs: it applies them and starts the next steps right
//! away instead of at the next tick, so the workers never wait for the tick. Everything that
//! changes the live world (chunks becoming full, tickets, unloading) still happens in
//! [`Chunks::tick`].
//!
//! Full chunks carry their scheduled block and fluid ticks in the world's [`LevelTicks`] while
//! they are live; they go back into the chunk when it is saved or unloaded. Simulation tickets
//! (Vanilla's `SimulationChunkTracker`) decide which chunks tick.
mod cold;
mod finished;
mod guard;
mod holders;
mod idle;
pub mod levels;
mod light_change;
mod order;
mod promote;
mod random_ticking;
mod ready;
#[cfg(test)]
mod refused_tests;
mod save;
mod scheduled;
mod settings;
pub mod simulation;
mod spawn_counter;
#[cfg(test)]
mod step_tests;
mod view;
mod waste;
use soulshale_base::jcast;
pub use view::ChunkView;
use view::full_blocks_in;
pub use waste::{ChunkWaste, RELOAD_WINDOW_TICKS};
mod access;
mod checkpoint;
mod completion;
mod reads;
mod step;
mod stored;
mod tickets;

use std::collections::{BTreeSet, VecDeque};

use cold::{Slot, ThawLog};
use holders::Holders;
pub use light_change::LightChange;
use light_change::note_light;
use order::{NOT_URGENT, job_priority, urgency};
pub use ready::ReadyChanges;
pub use settings::{ChunkSettings, SaveSettings};
use soulshale_platform::time::Duration;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    ChunkCodec, ChunkGenerator, ChunkStore, Completion, CompletionTarget, Decoded, DimensionId,
    LightEngine, Neighbours, Priority, RecordKey, RecordMeta, StoreOp, StoreResult, Token,
    TooOldRecord, WorldInfo,
};
use soulshale_chunk::{BlockStateId, ChunkStatus, ColdPacking, ProtoChunk, SectionSummary};

pub use levels::{
    BLOCK_TICKING_LEVEL, ENTITY_TICKING_LEVEL, FULL_LEVEL, LevelChange, MAX_LEVEL,
    MAX_TICKET_LEVEL, TicketLevels, required_status,
};
use levels::{generation_ticket_level, visibility_of_level};

use simulation::SimulationLevels;

/// The source level of a player in the natural spawn counter: `FixedPlayerDistanceChunkTracker`
/// keeps chunks up to 8 from a player, the simulation map keeps levels below 33.
const SPAWN_COUNTER_SOURCE: u8 = 33 - 9;

use crate::ticks::LevelTicks;

/// Most focus points a world orders its chunk work by ([`Chunks::set_focus`]).
pub const MAX_FOCUS: usize = 16;

/// Runs background jobs; the server's compute pool, or inline in tests.
pub trait Executor: Send + Sync {
    /// Queues a job; lower `priority` runs first.
    fn spawn(&self, priority: u32, job: Box<dyn FnOnce() + Send>);

    /// The owner thread starts (`true`) or stops (`false`) waiting for jobs (a synchronous
    /// load): an executor that holds background work back during ticks must run it now.
    fn blocked(&self, _blocked: bool) {}

    /// Runs one job queued while an owner waits ([`Executor::blocked`]) on the calling (waiting)
    /// thread, if a worker has not taken it yet; `false` when there is none.
    fn help(&self) -> bool {
        false
    }
}

/// Runs every job at once on the calling thread (deterministic tests, `World::headless`).
#[derive(Debug, Default)]
pub struct InlineExecutor;

impl Executor for InlineExecutor {
    fn spawn(&self, _: u32, job: Box<dyn FnOnce() + Send>) {
        job();
    }
}

/// Called from a worker when a job of the runtime finished and no wake is pending; the owner
/// then calls [`Chunks::pump`] on its thread. Must not block.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The pending-wake flag and the owner's waker, shared with the jobs.
#[derive(Default)]
struct WakeState {
    pending: AtomicBool,
    waker: OnceLock<Waker>,
}

/// The jobs' end of the result channel: sends and wakes the owner once per pump.
#[derive(Clone)]
struct DoneSender {
    tx: Sender<Done>,
    wake: Arc<WakeState>,
}

impl WakeState {
    /// Wakes the owner unless a wake is already pending.
    fn wake(&self) {
        if let Some(waker) = self.waker.get()
            && !self.pending.swap(true, Ordering::AcqRel)
        {
            waker();
        }
    }
}

impl DoneSender {
    fn send(&self, done: Done) {
        // A dropped runtime does not want results any more.
        if self.tx.send(done).is_ok() {
            self.wake.wake();
        }
    }
}

/// The slots one world's chunks run on.
#[derive(Clone)]
pub struct ChunkSlots {
    /// `chunk-storage`: the record store of this dimension.
    pub store: Arc<dyn ChunkStore>,
    /// Turns this world's records into chunks and back.
    pub codec: Arc<dyn ChunkCodec>,
    /// `chunk-generator`.
    pub generator: Arc<dyn ChunkGenerator>,
    /// `light-engine`.
    pub light: Arc<dyn LightEngine>,
    /// Where jobs run.
    pub executor: Arc<dyn Executor>,
}

impl fmt::Debug for ChunkSlots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChunkSlots").finish_non_exhaustive()
    }
}

/// Runs once a save round is committed.
pub type SavedCallback = Box<dyn FnOnce() + Send + Sync>;

/// A ticket keeping chunks loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TicketId(u64);

/// One chunk slot of the map.
#[derive(Debug, Default)]
struct Holder {
    /// The chunk; empty while it loads, packed while it is cold (#298).
    chunk: Slot,
    level: u8,
    /// A job writes this chunk (load, generation step).
    busy: bool,
    /// Blocks (everything but entities) changed since the last save; set through
    /// [`Holder::touch`].
    dirty: bool,
    /// Entities changed since the last save; set through [`Holder::touch_entities`].
    entities_dirty: bool,
    /// The chunk has an entities record in the store (an empty list deletes it).
    entities_stored: bool,
    /// The stored entities were upgraded by the data fixers when the chunk loaded. Like
    /// Vanilla, which reads an entities record only once its chunk is visible, the upgraded
    /// record is written once the game writes the chunk's entities back
    /// ([`Chunks::set_stored_entities`]), not for a chunk whose entities never load.
    entities_upgraded: bool,
    /// The POI changed since the last save; set through [`Holder::touch_poi`].
    poi_dirty: bool,
    /// The load request while the chunk is read.
    loading: Option<Token>,
    /// Tick from which an unneeded chunk may be unloaded.
    unload_at: Option<u64>,
    /// Queued for a scheduling check.
    queued: bool,
    /// The order within its level it was queued with ([`Chunks::set_focus`]).
    rank: u8,
    /// Whether it was queued within an urgent area ([`Chunks::set_urgent`]).
    urgent: bool,
    /// Whether it was queued with its next step running inline ([`Holder::inline_next`]).
    queued_inline: bool,
    /// The [`ChunkStatus::reach`] of the next step it was queued with ([`urgency`]).
    queued_reach: u8,
    /// Set while a queued generation step of this chunk is not needed any more (its level left
    /// [`MAX_LEVEL`]); the step is then skipped when it starts.
    unneeded: Option<Arc<AtomicBool>>,
    /// The step whose missing neighbours were last added as dependencies.
    planned: Option<ChunkStatus>,
    /// Where the last check of the planned step stopped in its scan of the neighbours (index
    /// into the square around the chunk): the next check resumes there.
    scan_from: u16,
    /// The chunk's stored entities are live (`ChunkLoadStatus.LOADED`); set by the entity
    /// storage at the end of the level tick, required for scheduled ticks.
    entities_loaded: bool,
    /// Inhabited ticks (`incrementInhabitedTime`) not yet folded into the shared chunk: they
    /// are written into it when the chunk is saved, so counting never copies a chunk.
    inhabited: i64,
    /// Mirrors `Chunks::visibility` containing this position (the chunk is accessible), so
    /// [`Chunks::accessible_block`] needs one map lookup.
    accessible: bool,
    /// Mirrors `chunk` being a full chunk ([`Holder::sync_full`] after every change of it), so
    /// the ticking checks of the eight neighbours read the holder only, not the chunk.
    full: bool,
    /// Mirrors the status of `chunk` like [`Holder::full`]: the neighbour checks of the
    /// generation steps (up to 288 chunks each) read the holder only, not the chunk.
    cached_status: Option<ChunkStatus>,
    /// The tick from which the chunk counts as cold (#298): it became cold or was unpacked.
    warm_since: u64,
    /// A job packs the chunk.
    packing: bool,
    /// The last purge a tracked read of the chunk ran in ([`Holders::stamp`], #432).
    read: holders::ReadStamp,
    /// The stored status of a loaded chunk whose stored light was not trusted (`isLightOn`
    /// 0): it runs the light steps again, but keeps and saves its stored status like Vanilla,
    /// which only lights it again, and its spawn step does not spawn the original mobs again.
    relit_from: Option<ChunkStatus>,
    /// The chunk was loaded with Vanilla's `retrogen` of its biomes per block (stored before
    /// 26.4, `MoveNoiseBiomesFix`): Vanilla loads it as a proto chunk, so the features of its
    /// neighbours write into it until it is full again, unlike a full chunk only lit again.
    retrogen: bool,
    /// A stored full chunk loaded while its level asks for less: Vanilla keeps it a proto chunk
    /// until its level asks for a full chunk (the FULL step, `protoChunkToFullChunk`), and only
    /// then its block entities, ticks and post-processing go live (#499). [`Chunks::promote`]
    /// runs then.
    unpromoted: bool,
    /// The stored chunk is too old to upgrade ([`TooOldRecord`]): the holder keeps an empty
    /// placeholder that takes no step and is never saved, so the record stays as it is.
    refused: bool,
    /// A player was sent the chunk since it was loaded ([`Chunks::note_sent`]).
    sent: bool,
}

impl Holder {
    /// Whether the next step runs inline on the world thread (spawn and full): it needs no
    /// job slot and frees the chunks waiting for this one.
    fn inline_next(&self) -> bool {
        matches!(self.status(), Some(ChunkStatus::Light | ChunkStatus::Spawn))
    }

    /// The [`ChunkStatus::reach`] of the next step (a load: the first one).
    fn next_reach(&self) -> u8 {
        self.status()
            .and_then(ChunkStatus::next)
            .unwrap_or(ChunkStatus::Empty)
            .reach()
    }

    #[inline]
    fn status(&self) -> Option<ChunkStatus> {
        debug_assert_eq!(self.cached_status, self.chunk.status());
        self.cached_status
    }

    /// Follows a change of the chunk or its status in [`Holder::full`] and
    /// [`Holder::cached_status`]; a chunk at `pos` that became full goes into `ready`.
    #[inline]
    fn sync_full(&mut self, pos: ChunkPos, ready: &mut ready::ReadyLog) {
        let was_full = self.full;
        self.cached_status = self.chunk.status();
        self.full = self.cached_status == Some(ChunkStatus::Full);
        if self.full && !was_full {
            ready.became_full(pos);
        }
    }

    /// Whether the chunk is full, from the mirror.
    #[inline]
    fn is_full(&self) -> bool {
        debug_assert_eq!(self.full, self.status() == Some(ChunkStatus::Full));
        self.full
    }

    /// Marks the chunk changed; the first change since the last save queues it for the next
    /// save round.
    fn touch(&mut self, pos: ChunkPos, changed: &mut Vec<ChunkPos>) {
        if !self.dirty {
            if !self.entities_dirty && !self.poi_dirty {
                changed.push(pos);
            }
            self.dirty = true;
        }
    }

    /// Marks the chunk's entities changed, like [`Holder::touch`].
    fn touch_entities(&mut self, pos: ChunkPos, changed: &mut Vec<ChunkPos>) {
        if !self.entities_dirty {
            if !self.dirty && !self.poi_dirty {
                changed.push(pos);
            }
            self.entities_dirty = true;
        }
    }

    /// Marks the chunk's POI changed, like [`Holder::touch`].
    fn touch_poi(&mut self, pos: ChunkPos, changed: &mut Vec<ChunkPos>) {
        if !self.poi_dirty {
            if !self.dirty && !self.entities_dirty {
                changed.push(pos);
            }
            self.poi_dirty = true;
        }
    }

    /// Whether anything is unsaved. A refused chunk never is: both save paths (rounds and
    /// unloads) ask this first, so nothing is ever written over its record.
    fn unsaved(&self) -> bool {
        !self.refused && (self.dirty || self.entities_dirty || self.poi_dirty)
    }
}

/// The newest encode job (its token) whose record of each kind a chunk's pending snapshots
/// submitted: a job that runs after a newer one skips the records that one already wrote.
#[derive(Default)]
struct Submitted {
    blocks: AtomicU64,
    entities: AtomicU64,
    poi: AtomicU64,
}

/// A full chunk taken by [`Chunks::checkpoint`]: the shared chunk and what a save writes into it.
#[derive(Debug)]
pub struct CheckpointChunk {
    chunk: Arc<ProtoChunk>,
    block_ticks: Vec<soulshale_chunk::slots::SavedTick>,
    fluid_ticks: Vec<soulshale_chunk::slots::SavedTick>,
    inhabited_time: i64,
    last_update: i64,
}

impl CheckpointChunk {
    /// The chunk as a save writes it (packed blocks, scheduled ticks relative to the
    /// checkpoint); copies the shared chunk, so call it off the world thread.
    pub fn into_chunk(self) -> Arc<ProtoChunk> {
        let mut shared = self.chunk;
        let chunk = Arc::make_mut(&mut shared);
        if chunk.chunk.is_dense() {
            chunk.chunk.pack_blocks();
        }
        chunk.block_ticks = self.block_ticks;
        chunk.fluid_ticks = self.fluid_ticks;
        chunk.inhabited_time = self.inhabited_time;
        chunk.last_update = self.last_update;
        shared
    }
}

/// A chunk captured for a reader on another thread ([`Chunks::capture_for_reader`]).
pub enum ChunkCapture {
    /// A full chunk in memory as it is now; [`CheckpointChunk::into_chunk`] completes it.
    Live(CheckpointChunk),
    /// A chunk that is not full in memory: its record, read from the store where the capture
    /// is completed.
    Stored {
        store: Arc<dyn ChunkStore>,
        codec: Arc<dyn ChunkCodec>,
        dimension: DimensionId,
        pos: ChunkPos,
    },
}

impl fmt::Debug for ChunkCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChunkCapture::Live(live) => f.debug_tuple("Live").field(&live.chunk.pos).finish(),
            ChunkCapture::Stored { pos, .. } => f.debug_tuple("Stored").field(pos).finish(),
        }
    }
}

/// What the world thread let go and a job frees ([`Chunks::free_dead`]).
#[derive(Default)]
struct Dead {
    chunks: Vec<Arc<ProtoChunk>>,
    other: Vec<Box<dyn Send + Sync>>,
}

impl Dead {
    /// A chunk version the world thread lets go: kept for the job if this is the last
    /// reference (a shared one only loses a count, and must not stay shared: a writer would
    /// copy it).
    fn chunk(&mut self, chunk: Arc<ProtoChunk>) {
        if Arc::strong_count(&chunk) == 1 {
            self.chunks.push(chunk);
        }
    }
}

/// A chunk captured for saving and the records to write.
#[derive(Clone)]
struct Snapshot {
    chunk: Arc<ProtoChunk>,
    /// Write the chunk record.
    blocks: bool,
    /// Write the entities record (delete it if the list is empty).
    entities: bool,
    /// Write the POI record (delete it if there is none).
    poi: bool,
}

/// A load waiting for the store: the chunk and the entities record.
#[derive(Default)]
struct PendingLoad {
    pos: ChunkPos,
    chunk: Option<StoreResult>,
    entities: Option<StoreResult>,
    poi: Option<StoreResult>,
}

/// The stored entities and POI of a loaded chunk.
type LoadedRecords = (
    io::Result<Option<Decoded<Vec<Arc<[u8]>>>>>,
    io::Result<Option<Decoded<Option<Arc<[u8]>>>>>,
);

/// A chunk read between ticks with its stored entities, waiting for the next tick.
type LoadedChunk = (ChunkPos, Decoded<Box<ProtoChunk>>, LoadedRecords);

/// A finished background job.
enum Done {
    /// A chunk was read (`None`: never saved) with its stored entities and POI (`None`: no
    /// record); records the codec upgraded are saved again ([`Decoded::upgraded`]).
    Loaded(
        ChunkPos,
        io::Result<Option<Decoded<Box<ProtoChunk>>>>,
        LoadedRecords,
    ),
    Stepped {
        status: ChunkStatus,
        targets: Vec<ProtoChunk>,
        written: Vec<Arc<ProtoChunk>>,
        /// The blocks of written chunks at `InitializeLight` or later whose change can change
        /// light, found on the worker that wrote them.
        relight: Vec<(ChunkPos, Vec<BlockPos>)>,
        /// What went into the sections of finished chunks ([`finished`]).
        patches: Vec<finished::Patch>,
    },
    /// A light step: the chunks with only the light it computed (no stored light), so light
    /// that changed while it ran does not come back.
    Lit {
        targets: Vec<ProtoChunk>,
        neighbours: Vec<Arc<ProtoChunk>>,
    },
    /// A generation step that was not needed any more when it started: nothing changed.
    Skipped {
        target: ChunkPos,
        written: Vec<ChunkPos>,
    },
    /// A light update: the changed blocks per chunk, the chunks it read and the new light.
    Relit {
        changes: Vec<(ChunkPos, Vec<BlockPos>)>,
        read: Vec<Arc<ProtoChunk>>,
        light: Vec<(ChunkPos, ChunkLight)>,
        /// How long the light took to compute.
        took: Duration,
    },
    /// A cold chunk was packed (`None`: too little to gain), from `chunk` as it was.
    Packed {
        chunk: Arc<ProtoChunk>,
        packing: Option<ColdPacking>,
    },
    /// An encode job submitted its records.
    Encoded {
        /// Captured for the save round.
        round: bool,
        chunks: Vec<Snapshot>,
        errors: Vec<(ChunkPos, io::Error)>,
        /// The streams of each chunk that could not be encoded.
        failed: Vec<Snapshot>,
    },
}

/// What a scheduling check of one chunk found.
enum Check {
    /// Nothing more to do.
    Done,
    /// Waits for this chunk to make progress.
    Blocked(ChunkPos),
    /// A job started or a step ran inline.
    Progress,
    /// The job budget is used up.
    Full,
}

/// The chunk runtime of one world.
pub struct Chunks {
    info: WorldInfo,
    settings: ChunkSettings,
    slots: ChunkSlots,
    holders: Holders,
    /// Levels of the tickets, up to [`MAX_TICKET_LEVEL`].
    levels: TicketLevels,
    tickets: FxHashMap<TicketId, (ChunkPos, u8)>,
    /// Levels of the generation tickets, up to [`MAX_LEVEL`]; a chunk's level is the lower of both.
    generation: TicketLevels,
    /// The generation ticket of each chunk with a ticket that is being generated.
    generation_tickets: FxHashMap<ChunkPos, u8>,
    next_ticket: u64,
    level_changes: Vec<LevelChange>,
    /// Chunks to check: those whose next step runs inline first (`false` sorts first), then
    /// the most urgent (lowest [`urgency`] of the next step), then the lowest level, then by
    /// rank (nearest to a focus).
    check: BTreeSet<(bool, u8, u8, u8, ChunkPos)>,
    /// Points the players' views move towards ([`Chunks::set_focus`]).
    focus: Vec<ChunkPos>,
    /// Centres and reaches of the areas whose work goes first ([`Chunks::set_urgent`]).
    urgent: Vec<(ChunkPos, u8)>,
    /// Chunks parked on a neighbour.
    waiters: FxHashMap<ChunkPos, Vec<ChunkPos>>,
    in_flight: usize,
    /// What runs while no job is in flight ([`idle`]).
    idle: idle::Idle,
    done_tx: DoneSender,
    done_rx: Mutex<Receiver<Done>>,
    /// This world's inbox for store results.
    inbox_tx: CompletionTarget,
    inbox: Mutex<Receiver<Completion>>,
    next_token: u64,
    /// Loads waiting for the store, by token.
    loads: FxHashMap<Token, PendingLoad>,
    /// Snapshots being encoded; a load of such a chunk takes this version. Once submitted,
    /// the store answers loads from the pending write.
    encoding: FxHashMap<ChunkPos, (Arc<ProtoChunk>, Arc<Submitted>)>,
    /// Held by encode jobs while they check [`Submitted`] and submit.
    submit_order: Arc<Mutex<()>>,
    /// Encode jobs whose records are not submitted yet.
    encode_jobs: usize,
    /// Heap bytes of the unloaded chunks in `encoding` (their only copy).
    unloaded_encoding_bytes: usize,
    /// Unloaded chunks whose records could not be encoded: saved again with the next round.
    unsaved_unloaded: Vec<Snapshot>,
    /// Encode jobs of the save round whose records are not submitted yet.
    round_jobs: usize,
    /// Chunks changed since they were last captured, in change order.
    changed: Vec<ChunkPos>,
    /// Chunks handed to storage with changed blocks since [`Chunks::track_saved`] ran.
    saved: Option<Vec<ChunkPos>>,
    /// The running save round.
    round: Option<SaveRound>,
    /// Number of the last commit started.
    commits: u64,
    /// Callbacks waiting for a commit, by commit number.
    commit_waiters: Vec<(u64, SavedCallback)>,
    /// A commit is running.
    committing: bool,
    /// Records were submitted since the last commit started.
    uncommitted: bool,
    /// Tick of the last commit.
    last_commit: u64,
    /// Inside [`Chunks::pump`]: nothing becomes full and no loaded full chunk goes live.
    between_ticks: bool,
    /// Loaded full chunks that arrived between ticks; they go live in the next tick.
    loaded_between_ticks: Vec<LoadedChunk>,
    /// Chunk versions the world thread replaced or let go, freed by a job
    /// ([`Chunks::free_dead`]): freeing them is no work for the world thread.
    dead: Dead,
    /// Chunks whose next step (spawn, full) waits for the next tick.
    due_next_tick: FxHashSet<ChunkPos>,
    /// Chunks that started waiting for the next tick (`due_next_tick`, `loaded_between_ticks`)
    /// since the last [`Chunks::take_due`].
    due_new: Vec<ChunkPos>,
    /// Inside [`Chunks::promote_between_ticks`]: the chunks that may go live.
    promote_now: FxHashSet<ChunkPos>,
    unload_candidates: FxHashSet<ChunkPos>,
    /// Changed blocks whose light is still to update, per chunk.
    relight: FxHashMap<ChunkPos, Vec<BlockPos>>,
    /// The chunks whose changes the light update in flight handles (none: no update in
    /// flight). The next one starts when it is applied, so every update reads the light the one
    /// before left. Light updates do not count against the job budget of loading and
    /// generation.
    relighting: FxHashSet<ChunkPos>,
    /// The chunks refused as too old to upgrade that were reported (once each).
    refused: FxHashSet<ChunkPos>,
    /// Sections whose sky and block light changed, per full chunk.
    light_changes: FxHashMap<ChunkPos, LightChange>,
    /// The last [`LightChange::stamp`] given out.
    light_stamp: u64,
    block_changes: Vec<BlockPos>,
    tick: u64,
    /// Simulation tickets and their levels.
    simulation: SimulationLevels,
    simulation_tickets: FxHashMap<TicketId, (ChunkPos, u8)>,
    /// `DistanceManager.naturalSpawnChunkCounter`: the chunks near a player, as levels
    /// shifted by [`SPAWN_COUNTER_SOURCE`] (same propagation and map, so the same order).
    spawn_counter: SimulationLevels,
    /// Scheduled block ticks of the live chunks.
    block_ticks: LevelTicks,
    /// Scheduled fluid ticks of the live chunks.
    fluid_ticks: LevelTicks,
    /// The world's game time, for scheduling and saving ticks.
    game_time: i64,
    /// The level's sub-tick counter (`nextSubTickCount`).
    sub_tick: i64,
    /// Live chunks with post-processing marks not handled yet, with the neighbour (index in
    /// the 3 x 3 area) that was not full at their last check: it is checked first, so a chunk
    /// still waiting costs one lookup.
    post_process: Vec<(ChunkPos, u8)>,
    /// Live chunks whose stored ticks wait for the chunk to tick (`startTickingChunk`).
    unpack_ticks: Vec<ChunkPos>,
    /// Whether a chunk became full or a level changed since [`Self::unpack_ticks`] was checked.
    ticking_changed: bool,
    /// Chunks that passed the spawn step since the last [`Self::take_generated`].
    generated: Vec<ChunkPos>,
    /// Chunks that became live since the last [`Chunks::take_promoted`].
    promoted: Vec<ChunkPos>,
    /// Chunks that may have become ready to send since [`Chunks::take_ready_changes`].
    ready: ready::ReadyLog,
    /// Chunks whose generation finished since the start of the last [`Chunks::tick`]
    /// ([`Chunks::generated_now`]).
    generated_full: Vec<ChunkPos>,
    /// `ServerLevel.noSave` (`/save-off`): unneeded chunks are not unloaded.
    no_save: bool,
    /// The visibility of every chunk that is not hidden.
    visibility: FxHashMap<ChunkPos, Visibility>,
    /// Chunks to check for a visibility change at the end of the tick.
    visibility_check: Vec<ChunkPos>,
    /// Visibility changes since the last [`Chunks::take_visibility_changes`].
    visibility_changes: Vec<VisibilityChange>,
    /// The `unknown` tickets of synchronous loads ([`Chunks::load_now`], `TicketType.UNKNOWN`:
    /// level 33, timeout 1) and whether their chunk was read since the last
    /// [`Chunks::purge_stale_tickets`] (Vanilla's ticks left: 1 if read, else 0).
    ///
    /// Vanilla resets the ticket on a read that misses `ServerChunkCache.lastChunkPos`. That
    /// cache is cleared at the end of every chunk source tick (right after the purge here) and
    /// on every ticket level change, and the reads that put a chunk into it without a ticket
    /// (`getChunkNow`, collisions) are not modelled. So the first read of a chunk after the
    /// purge always misses, and later reads change nothing: whether a ticket lives on depends
    /// only on whether its chunk was read in between, not on the order of the reads. Reads may
    /// therefore run on several threads and in any order while tickets exist (#427).
    unknown: FxHashMap<ChunkPos, (TicketId, AtomicBool)>,
    /// How many `unknown` tickets were not read since the last purge. While it is 0 reads have
    /// no side effects ([`Chunks::reads_are_pure`]).
    unread: AtomicUsize,
    /// Synchronous loads that blocked the tick ([`Chunks::load_now`]).
    sync_loads: SyncLoads,
    /// Light updates after block changes ([`Chunks::relights`]).
    relights: Relights,
    /// Chunk work done for nothing ([`Chunks::waste`]).
    waste: ChunkWaste,
    /// Chunks unloaded lately, to count those loaded again soon ([`ChunkWaste::reloaded`]).
    recent_unloads: waste::RecentUnloads,
    /// The world is prepared on its own thread before it ticks ([`Chunks::set_off_tick`]).
    off_tick: bool,
    /// Synchronous loads now come before the entity manager of the current or next tick
    /// ([`Chunks::set_sync_loads_in_tick`]).
    sync_loads_in_tick: bool,
    /// Chunks that may be packed from a tick on (#298), in tick order.
    cold_queue: VecDeque<(u64, ChunkPos)>,
    /// The cold chunks unpacked since the last tick.
    thaw_log: ThawLog,
}

/// Synchronous chunk loads that blocked the world thread (`getChunk(x, z, FULL, true)` of a
/// chunk that was not accessible), counted since the world started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncLoads {
    /// How many loads waited.
    pub count: u64,
    /// How long they waited together.
    pub waited: Duration,
}

/// Light updates after block changes, counted since the world started: the changed chunks
/// whose light was computed, and those whose computed light was thrown away and queued again
/// because a chunk it writes changed its light (or got busy) while it ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Relights {
    /// Changed chunks whose light was computed.
    pub computed: u64,
    /// Changed chunks whose computed light was thrown away and computed again later.
    pub discarded: u64,
    /// The time the light computations took together.
    pub time: Duration,
}

impl Relights {
    /// What was counted since `start`.
    #[must_use]
    pub fn since(self, start: Relights) -> Relights {
        Relights {
            computed: self.computed.saturating_sub(start.computed),
            discarded: self.discarded.saturating_sub(start.discarded),
            time: self.time.saturating_sub(start.time),
        }
    }
}

/// What the entities of a chunk do (Vanilla's `Visibility`, from the chunk's full status).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    /// Not accessible (level above full, or not loaded): its entities are stored.
    Hidden,
    /// Full or block ticking: its entities are loaded but do not tick.
    Tracked,
    /// Entity ticking: its entities tick.
    Ticking,
}

/// A chunk's visibility changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibilityChange {
    /// The chunk.
    pub pos: ChunkPos,
    /// Before.
    pub old: Visibility,
    /// Now.
    pub new: Visibility,
    /// It happened in a synchronous load (`getChunk` on the server thread) before a tick's
    /// entity manager ran, in the tick or in the tasks before it
    /// ([`Chunks::set_sync_loads_in_tick`]), not in the chunk system's own work between ticks:
    /// Vanilla's entity deserialization for it runs on the server's task queue after that tick,
    /// so the entity manager of the tick after adds them.
    pub in_tick: bool,
}

/// A save round: chunks changed before it started, captured from the ticks' remaining time.
#[derive(Default)]
struct SaveRound {
    pending: std::collections::VecDeque<ChunkPos>,
    waiters: Vec<SavedCallback>,
}

impl fmt::Debug for Chunks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunks")
            .field("dimension", &self.info.dimension)
            .field("holders", &self.holders.len())
            .field("in_flight", &self.in_flight)
            .finish_non_exhaustive()
    }
}

impl Chunks {
    /// The chunk runtime of a world.
    pub fn new(info: WorldInfo, settings: ChunkSettings, slots: ChunkSlots) -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        let wake = Arc::<WakeState>::default();
        // Store results wake the owner like job results, batched by the same pending flag.
        let inbox_wake = Arc::clone(&wake);
        let (inbox_tx, inbox) = CompletionTarget::with_waker(Arc::new(move || inbox_wake.wake()));
        Chunks {
            info,
            settings: ChunkSettings {
                view_distance: settings.view_distance.clamp(2, 32),
                simulation_distance: settings.simulation_distance.clamp(2, 32),
                ..settings
            },
            slots,
            holders: Holders::new(),
            levels: TicketLevels::with_max(MAX_TICKET_LEVEL),
            tickets: FxHashMap::default(),
            generation: TicketLevels::default(),
            generation_tickets: FxHashMap::default(),
            next_ticket: 0,
            level_changes: Vec::new(),
            check: BTreeSet::new(),
            focus: Vec::new(),
            urgent: Vec::new(),
            waiters: FxHashMap::default(),
            in_flight: 0,
            idle: idle::Idle::default(),
            done_tx: DoneSender { tx: done_tx, wake },
            done_rx: Mutex::new(done_rx),
            inbox_tx,
            inbox: Mutex::new(inbox),
            next_token: 0,
            loads: FxHashMap::default(),
            encoding: FxHashMap::default(),
            unsaved_unloaded: Vec::new(),
            submit_order: Arc::default(),
            encode_jobs: 0,
            unloaded_encoding_bytes: 0,
            round_jobs: 0,
            changed: Vec::new(),
            saved: None,
            round: None,
            commits: 0,
            commit_waiters: Vec::new(),
            committing: false,
            uncommitted: false,
            last_commit: 0,
            between_ticks: false,
            loaded_between_ticks: Vec::new(),
            dead: Dead::default(),
            due_next_tick: FxHashSet::default(),
            due_new: Vec::new(),
            promote_now: FxHashSet::default(),
            unload_candidates: FxHashSet::default(),
            relight: FxHashMap::default(),
            relighting: FxHashSet::default(),
            refused: FxHashSet::default(),
            light_changes: FxHashMap::default(),
            light_stamp: 0,
            block_changes: Vec::new(),
            tick: 0,
            simulation: {
                let mut simulation = SimulationLevels::default();
                if settings.cold_chunks.is_some() {
                    simulation.track_cooled();
                }
                simulation
            },
            simulation_tickets: FxHashMap::default(),
            spawn_counter: SimulationLevels::default(),
            block_ticks: LevelTicks::default(),
            fluid_ticks: LevelTicks::default(),
            game_time: 0,
            sub_tick: 0,
            post_process: Vec::new(),
            unpack_ticks: Vec::new(),
            ticking_changed: false,
            generated: Vec::new(),
            promoted: Vec::new(),
            ready: ready::ReadyLog::default(),
            generated_full: Vec::new(),
            no_save: false,
            visibility: FxHashMap::default(),
            visibility_check: Vec::new(),
            visibility_changes: Vec::new(),
            unknown: FxHashMap::default(),
            unread: AtomicUsize::new(0),
            sync_loads: SyncLoads::default(),
            relights: Relights::default(),
            waste: ChunkWaste::default(),
            recent_unloads: waste::RecentUnloads::default(),
            off_tick: false,
            sync_loads_in_tick: false,
            cold_queue: VecDeque::new(),
            thaw_log: ThawLog::default(),
        }
    }

    /// Sets the waker that asks the owner to call [`Chunks::pump`] between ticks (once; later
    /// calls are ignored). Without a waker, finished jobs are applied in [`Chunks::tick`].
    pub fn set_waker(&mut self, waker: Waker) {
        let _ = self.done_tx.wake.waker.set(waker);
    }

    /// Applies finished jobs and starts the next steps between ticks. Chunks only make progress
    /// towards full here: steps to [`ChunkStatus::Spawn`] and [`ChunkStatus::Full`] and loaded
    /// full chunks wait for the next [`Chunks::tick`], so the live world only changes in ticks
    /// (light of full chunks excepted, it is sent with the next tick's light changes).
    pub fn pump(&mut self) {
        self.done_tx.wake.pending.store(false, Ordering::Release);
        self.between_ticks = true;
        for _ in 0..1024 {
            let progress = self.drain_done() | self.dispatch();
            if !progress {
                break;
            }
        }
        self.between_ticks = false;
        self.free_dead();
    }

    /// Hands the chunk versions let go since the last call to a job that frees them.
    fn free_dead(&mut self) {
        if self.dead.chunks.is_empty() && self.dead.other.is_empty() {
            return;
        }
        let dead = std::mem::take(&mut self.dead);
        self.slots
            .executor
            .spawn(job_priority(0, 0, 0), Box::new(move || drop(dead)));
    }

    /// Moves the chunks that started waiting for the next tick to go live since the last call
    /// to `out` (their spawn or full step, or a loaded full chunk): the candidates for
    /// [`Chunks::promote_between_ticks`].
    pub fn take_due(&mut self, out: &mut Vec<ChunkPos>) {
        out.append(&mut self.due_new);
    }

    /// Lets those of `chunks` that wait for the next tick to go live go live now, between
    /// ticks, through the same steps as in [`Chunks::tick`] (Vanilla's main thread promotes
    /// chunks to full while it waits for the next tick, too), so a chunk a player waits for
    /// can be sent before the next tick. Only on the world's thread after a tick and before
    /// the next: then nothing reads or writes the world in between, and it is the same as if
    /// it ran at the start of the next tick. The chunks that went live are in
    /// [`Chunks::take_promoted`] and their visibility changes in
    /// [`Chunks::take_visibility_changes`]; returns whether any went live.
    pub fn promote_between_ticks(&mut self, chunks: &[ChunkPos]) -> bool {
        let before = self.promoted.len();
        self.between_ticks = true;
        self.promote_now.extend(chunks.iter().copied());
        for (pos, chunk, entities) in std::mem::take(&mut self.loaded_between_ticks) {
            if self.promote_now.contains(&pos) {
                self.apply_loaded(pos, Ok(Some(chunk)), entities);
            } else {
                self.loaded_between_ticks.push((pos, chunk, entities));
            }
        }
        for pos in chunks {
            if self.due_next_tick.remove(pos) {
                self.enqueue(*pos);
            }
        }
        for _ in 0..1024 {
            if !self.dispatch() {
                break;
            }
        }
        self.promote_now.clear();
        self.between_ticks = false;
        if self.promoted.len() == before {
            return false;
        }
        self.check_visibility(false);
        true
    }

    /// What the slots know about this world.
    pub fn info(&self) -> &WorldInfo {
        &self.info
    }

    /// Chunks whose light is recomputed per tick (config reload).
    pub fn set_max_relights(&mut self, max: usize) {
        self.settings.max_relights = max;
    }

    /// Changes the view distance ([`Chunks::player_ticket_level`]); the caller moves the
    /// players' tickets.
    pub fn set_view_distance(&mut self, distance: i32) {
        self.settings.view_distance = distance.clamp(2, 32);
    }

    /// Sets the simulation distance (2 to 32 chunks) for the simulation tickets added from now
    /// on ([`Self::player_simulation_level`]); the caller moves the players' tickets to the new
    /// level (`DistanceManager.updateSimulationDistance`).
    pub fn set_simulation_distance(&mut self, distance: i32) {
        self.settings.simulation_distance = distance.clamp(2, 32);
    }

    /// The settings.
    pub fn settings(&self) -> &ChunkSettings {
        &self.settings
    }

    /// Number of chunks in the map (all statuses).
    pub fn loaded(&self) -> usize {
        self.holders.len()
    }

    /// Number of full chunks (`/soulshale status`).
    pub fn full(&self) -> usize {
        self.holders.values().filter(|h| h.is_full()).count()
    }

    /// Whether the world generator's tables are in memory (`/soulshale memory`).
    pub fn generator_in_memory(&self) -> bool {
        self.slots.generator.tables_in_memory()
    }

    /// The generator's jobs running now and the heap bytes of the chunk copies they work on
    /// (`/soulshale memory`).
    pub fn generator_jobs(&self) -> (usize, usize) {
        self.slots.generator.jobs_in_flight()
    }

    /// Heap bytes of the loaded chunks' block, light and heightmap data (`/soulshale
    /// memory`); walks every chunk, only on demand.
    pub fn memory_bytes(&self) -> usize {
        self.holders
            .values()
            .map(|h| size_of::<Holder>() + h.chunk.heap_bytes())
            .sum::<usize>()
            + self.unloaded_encoding_bytes
    }

    /// Heap bytes of what the loaded chunks carry besides blocks, light and heightmaps: for
    /// storage (stored tags, ticks) and for their generation (the generator's state, noise
    /// biomes); `/soulshale memory`, walks every chunk, only on demand.
    pub fn carried_memory_bytes(&self) -> (usize, usize) {
        self.holders
            .values()
            .map(|h| h.chunk.carried_heap_bytes())
            .fold((0, 0), |(s, g), (hs, hg)| (s + hs, g + hg))
    }

    // --- Tickets -------------------------------------------------------------------------

    /// `TicketStorage.purgeStaleTickets` for the `unknown` tickets of synchronous loads: each
    /// counts down and goes once below zero, so a ticket lives through two purges. Runs once
    /// per world tick at the start of the chunk source tick while the game runs normally.
    /// A ticket read since the last purge (ticks left 1) stays, the others go.
    pub fn purge_stale_tickets(&mut self) {
        self.holders.next_purge();
        if self.unknown.is_empty() {
            return;
        }
        let mut expired = Vec::new();
        self.unknown.retain(|_, (id, read)| {
            if std::mem::replace(read.get_mut(), false) {
                true
            } else {
                expired.push(*id);
                false
            }
        });
        *self.unread.get_mut() = self.unknown.len();
        for id in expired {
            self.remove_ticket(id);
        }
    }

    // --- Tick ----------------------------------------------------------------------------

    /// Applies finished jobs and ticket changes, starts new jobs and unloads unneeded chunks.
    /// With an inline executor this runs until nothing can make progress.
    pub fn tick(&mut self) {
        self.tick_runtime(true);
    }

    /// [`Chunks::tick`] while the server prepares its levels (`prepareLevels`, before the first
    /// tick): chunks load and become full, but start ticking only with the first tick, like
    /// Vanilla's ticking chunks, so their stored ticks join the queues at its game time.
    pub fn prepare_tick(&mut self) {
        self.tick_runtime(false);
    }

    fn tick_runtime(&mut self, start_ticking: bool) {
        self.tick += 1;
        self.generated_full.clear();
        // Everything waiting goes live now.
        self.due_new.clear();
        for (pos, chunk, entities) in std::mem::take(&mut self.loaded_between_ticks) {
            self.apply_loaded(pos, Ok(Some(chunk)), entities);
        }
        for pos in std::mem::take(&mut self.due_next_tick) {
            self.enqueue(pos);
        }
        for _ in 0..1024 {
            let mut progress = self.drain_done();
            self.apply_level_changes();
            progress |= self.dispatch();
            if !progress {
                break;
            }
        }
        if start_ticking {
            self.start_ticking();
        }
        // What changed since the last tick ended (tasks between ticks).
        self.start_relights();
        self.unload();
        self.recent_unloads.expire(self.tick);
        self.check_visibility(false);
        self.note_cooled();
        self.run_cold();
        self.trim_when_idle();
        self.free_dead();
    }

    /// The visibility of a chunk (`ChunkMap.onFullChunkStatusChange`): hidden unless it is
    /// full with a level up to full.
    pub fn visibility(&self, pos: ChunkPos) -> Visibility {
        self.visibility
            .get(&pos)
            .copied()
            .unwrap_or(Visibility::Hidden)
    }

    fn current_visibility(&self, pos: ChunkPos) -> Visibility {
        self.holders
            .get(&pos)
            .filter(|h| h.status() == Some(ChunkStatus::Full))
            .map_or(Visibility::Hidden, |h| visibility_of_level(h.level))
    }

    /// Records the visibility changes of the chunks touched this tick, in touch order
    /// ([`VisibilityChange::in_tick`]).
    fn check_visibility(&mut self, in_tick: bool) {
        let check = std::mem::take(&mut self.visibility_check);
        for &pos in &check {
            let new = self.current_visibility(pos);
            let old = if new == Visibility::Hidden {
                self.visibility.remove(&pos)
            } else {
                self.visibility.insert(pos, new)
            }
            .unwrap_or(Visibility::Hidden);
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                holder.accessible = new != Visibility::Hidden;
            }
            if old != new {
                self.visibility_changes.push(VisibilityChange {
                    pos,
                    old,
                    new,
                    in_tick,
                });
            }
            self.note_cold(pos);
        }
        self.visibility_check = check;
        self.visibility_check.clear();
    }

    /// Visibility changes since the last call, in order
    /// (`PersistentEntitySectionManager.updateChunkStatus`). A chunk becomes hidden before it
    /// unloads, at least one [`Chunks::tick`] earlier.
    pub fn take_visibility_changes(&mut self, out: &mut Vec<VisibilityChange>) {
        out.append(&mut self.visibility_changes);
    }

    /// Whether no job, load, save or unload is pending: the chunks are as their tickets say.
    pub fn is_idle(&self) -> bool {
        self.in_flight == 0
            && self.encode_jobs == 0
            && (!self.ticking_changed || self.unpack_ticks.is_empty())
            && self.check.is_empty()
            && self.unload_candidates.is_empty()
            && self.visibility_changes.is_empty()
    }

    /// The chunks whose ticket level asks for a full chunk that is not full yet
    /// (`ChunkLoadCounter.pendingChunks`); ticket changes count from the next [`Chunks::tick`].
    pub fn pending_full(&self) -> usize {
        self.holders
            .values()
            .filter(|h| h.level <= FULL_LEVEL && h.status() != Some(ChunkStatus::Full))
            .count()
    }

    /// Whether a chunk is accessible as a full chunk (`hasChunk`: level up to full).
    pub fn is_accessible(&self, pos: ChunkPos) -> bool {
        self.visibility.contains_key(&pos)
    }

    /// `DistanceManager.inEntityTickingRange`: entities in this chunk tick by simulation distance.
    pub fn in_entity_ticking_range(&self, pos: ChunkPos) -> bool {
        self.simulation.level(pos) <= ENTITY_TICKING_LEVEL
    }

    fn dispatch(&mut self) -> bool {
        let mut progress = false;
        while let Some(&(job, urgency, level, rank, pos)) = self.check.first() {
            // Spawn and full steps (first in the queue) need no job slot: they must not wait
            // until the generation of the whole area is through, or every chunk of a new area
            // would become full in the same tick.
            if job && self.in_flight >= self.settings.max_jobs {
                break;
            }
            self.check.remove(&(job, urgency, level, rank, pos));
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                holder.queued = false;
            }
            match self.check_chunk(pos) {
                Check::Done => {}
                Check::Progress => progress = true,
                Check::Blocked(on) => self.waiters.entry(on).or_default().push(pos),
                Check::Full => {
                    self.enqueue(pos);
                    break;
                }
            }
        }
        progress
    }

    /// Advances a chunk by one step if it can.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "distances and scan positions are bounded by the view distance and the status list"
    )]
    fn check_chunk(&mut self, pos: ChunkPos) -> Check {
        let Some(holder) = self.holders.get(&pos) else {
            return Check::Done;
        };
        let Some(required) = required_status(holder.level) else {
            return Check::Done;
        };
        if holder.busy {
            return Check::Blocked(pos);
        }
        let Some(status) = holder.status() else {
            return self.start_load(pos);
        };
        if holder.refused {
            return Check::Done;
        }
        let next = status.next().filter(|_| status < required);
        // The first check of a step adds every missing neighbour it needs, so they load
        // together; later checks stop at the first one not ready.
        let plan = holder.planned != next;
        let unpromoted = holder.unpromoted && required == ChunkStatus::Full;
        let Some(next) = next else {
            self.set_generation_ticket(pos, None);
            if unpromoted {
                if self.between_ticks && !self.promote_now.contains(&pos) {
                    if self.due_next_tick.insert(pos) {
                        self.due_new.push(pos);
                    }
                    return Check::Done;
                }
                self.promote(pos);
                self.wake(pos);
                return Check::Progress;
            }
            return Check::Done;
        };
        if self.between_ticks
            && matches!(next, ChunkStatus::Spawn | ChunkStatus::Full)
            && !self.promote_now.contains(&pos)
        {
            if self.due_next_tick.insert(pos) {
                self.due_new.push(pos);
            }
            return Check::Done;
        }
        // Requirements by radius. A later check resumes at the neighbour the last one was
        // blocked on and wraps around, so every neighbour is still checked once before the
        // step runs, but a chunk woken by each of its neighbours in turn does not scan the
        // whole square every time.
        let radius = next.requirement_radius().cast_signed();
        let side = 2 * radius + 1;
        let cells = jcast::index(side * side);
        let resume = if plan {
            0
        } else {
            usize::from(holder.scan_from).min(cells)
        };
        let mut needs = [None; 16];
        for (distance, need) in needs.iter_mut().enumerate().take(jcast::index(radius) + 1) {
            *need = next.direct_requirement_at(distance as u32);
        }
        let mut blocked = None;
        for i in (resume..cells).chain(0..resume) {
            let (dz, dx) = (jcast::len(i) / side - radius, jcast::len(i) % side - radius);
            if dx == 0 && dz == 0 {
                continue;
            }
            let distance = dx.unsigned_abs().max(dz.unsigned_abs());
            let Some(needed) = needs[distance as usize] else {
                continue;
            };
            let other = ChunkPos::new(pos.x + dx, pos.z + dz);
            let other_holder = self.holders.get(&other);
            if other_holder
                .and_then(Holder::status)
                .is_some_and(|status| status >= needed)
            {
                continue;
            }
            match other_holder {
                None => self.add_dependency(pos, other),
                // Kept only by a generation ticket that is gone: this chunk's own
                // ticket keeps it.
                Some(other) if required_status(other.level) < Some(needed) => {
                    self.add_generation_ticket(pos);
                }
                Some(_) => {}
            }
            if !plan {
                if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                    holder.scan_from = i as u16;
                }
                return Check::Blocked(other);
            }
            blocked.get_or_insert((i, other));
        }
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.planned = Some(next);
            holder.scan_from = blocked.map_or(0, |(i, _)| i as u16);
        }
        let blocked = blocked.map(|(_, other)| other);
        if let Some(other) = blocked {
            return Check::Blocked(other);
        }
        if next == ChunkStatus::Features
            && self.settings.vanilla_feature_order
            && let Some(other) = self.decorates_before(pos)
        {
            // It may wait on this chunk after a level change swapped their order: it checks
            // again with the current order.
            self.enqueue(other);
            return Check::Blocked(other);
        }
        let write = next.write_radius().cast_signed();
        for dz in -write..=write {
            for dx in -write..=write {
                let other = ChunkPos::new(pos.x + dx, pos.z + dz);
                if self.holders.get(&other).is_some_and(|h| h.busy) {
                    return Check::Blocked(other);
                }
            }
        }
        if guard::stopped(&*self.slots.generator, next) {
            return Check::Done;
        }
        self.run_step(pos, next, radius, write);
        Check::Progress
    }

    /// Gives a chunk with a ticket that is being generated its generation ticket: it keeps the
    /// chunks its steps need while no ticket reaches them. Chunks without a ticket are needed
    /// only within such a pyramid, which already reaches everything they need.
    fn add_generation_ticket(&mut self, pos: ChunkPos) {
        let ticket = self.levels.level(pos);
        if ticket <= MAX_TICKET_LEVEL {
            self.set_generation_ticket(pos, generation_ticket_level(ticket));
        }
    }

    /// Adds the holder of a chunk that a step of `of` needs but no ticket reaches.
    fn add_dependency(&mut self, of: ChunkPos, pos: ChunkPos) {
        self.add_generation_ticket(of);
        let level = self.levels.level(pos).min(self.generation.level(pos));
        if level > MAX_LEVEL {
            return;
        }
        self.holders.map_mut().insert(
            pos,
            Holder {
                level,
                accessible: self.visibility.contains_key(&pos),
                ..Holder::default()
            },
        );
        self.enqueue(pos);
    }

    fn start_load(&mut self, pos: ChunkPos) -> Check {
        if self.in_flight >= self.settings.max_jobs {
            return Check::Full;
        }
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return Check::Done;
        };
        if self.recent_unloads.take(self.tick, pos) {
            self.waste.reloaded += 1;
        }
        if let Some(encoding) = self.encoding.get(&pos) {
            // A save being encoded answers the load.
            holder.chunk = Slot::Live(Arc::clone(&encoding.0));
            holder.sync_full(pos, &mut self.ready);
            holder.entities_stored = true;
            holder.touch(pos, &mut self.changed);
            holder.touch_entities(pos, &mut self.changed);
            self.promote(pos);
            self.wake(pos);
            return Check::Progress;
        }
        holder.busy = true;
        self.in_flight += 1;
        self.next_token += 1;
        let token = Token(self.next_token);
        holder.loading = Some(token);
        let priority = Priority::View(holder.level);
        self.loads.insert(
            token,
            PendingLoad {
                pos,
                ..PendingLoad::default()
            },
        );
        let dimension = self.settings.save.dimension;
        self.slots.store.submit(
            token,
            vec![
                StoreOp::Get(RecordKey::chunk(dimension, pos)),
                StoreOp::Get(RecordKey::entities(dimension, pos)),
                StoreOp::Get(RecordKey::poi(dimension, pos)),
            ],
            priority,
            self.inbox_tx.clone(),
        );
        Check::Progress
    }
}

/// [`Chunks::is_block_ticking`] over the fields, for use while the tick queues are borrowed.
fn tick_check(
    holders: &FxHashMap<ChunkPos, Holder>,
    simulation: &SimulationLevels,
    pos: ChunkPos,
) -> bool {
    simulation.level(pos) <= BLOCK_TICKING_LEVEL
        && holders
            .get(&pos)
            .is_some_and(|h| h.entities_loaded && h.level <= BLOCK_TICKING_LEVEL && h.is_full())
        && neighbours_full(holders, pos)
}

/// Whether the eight chunks around `pos` are full (`ChunkMap.prepareTickingChunk` waits for
/// the 3 × 3 area at `FULL` before a chunk ticks). A ticking chunk's neighbours are within the
/// accessible level, so a block change next to it never has to load a chunk synchronously.
fn neighbours_full(holders: &FxHashMap<ChunkPos, Holder>, pos: ChunkPos) -> bool {
    (-1..=1).all(|dz| {
        (-1..=1).all(|dx| {
            (dx == 0 && dz == 0)
                || holders
                    .get(&ChunkPos::new(pos.x + dx, pos.z + dz))
                    .is_some_and(Holder::is_full)
        })
    })
}
