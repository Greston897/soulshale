//! Players in a world: joining, their packets, chunk sending, entity updates and leaving. The
//! network layer hands over connections; the handlers themselves live in
//! `soulshale_game::player`.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_game::entities::PERSISTENT_DATA;
use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, ChunkPos, Vec3};
use soulshale_config::GameMode;
use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_game::player::actor::player_actor;
use soulshale_game::player::chat::ChatInbox;
use soulshale_game::player::data_sync::{DataSync, SentData};
use soulshale_game::player::encode::encode_update_with;
use soulshale_game::player::join::{self, LevelInfo};
use soulshale_game::player::play::Actor;

use soulshale_game::player::sink::BatchSlot;
use soulshale_game::player::{Body, ChunkSource, ClientInformation, GameProfile, PacketSink};
use soulshale_game::survival::player::Survival;
use soulshale_protocol::tap::{BatchMark, PacketTap, Stage};
use soulshale_protocol::text::Component;
use soulshale_protocol::{Direction, SharedPacket};
use soulshale_storage::player_data::{self, PlayerDataStore};
use soulshale_world::chunks::Chunks;
use soulshale_world::entity::{EntityFlags, EntityId, EntityRef};
use soulshale_world::tracking::{EntityTracker, EntityUpdate, TrackerOutput};

use crate::chunk_packets::ChunkPackets;
use crate::compute::Compute;
use crate::global::Global;
pub(crate) use crate::net_sink::NetSink;
use encode_job::{EncodeState, JobResult, MsgPrep, PrepPackets};

mod arrival;
mod connection_tick;
mod encode_job;
mod menus;
mod orbs;
mod protection;
mod reload;
mod riders;
pub(crate) use arrival::SpawnAt;
pub(crate) use menus::drop_menus_on_leave;

mod joining;
mod tick;
pub(crate) use tick::PlayerWalk;

/// Packets handled per player and tick; the rest waits for the next tick (SEC-16).
pub(crate) const PACKETS_PER_TICK: usize = 128;
/// Ticks between latency updates of the tab list (Vanilla's `PlayerList.tick`).
const LATENCY_UPDATE_TICKS: u64 = 600;
/// Fewer players are handled on one thread: working out their collisions and walks ahead
/// would cost more than it saves.
const AHEAD_MIN_PLAYERS: usize = 16;
/// Players per part of the work done ahead.
pub(crate) const AHEAD_PART: usize = 8;

/// Whether the per-player work of a phase is worked out ahead in parallel for `players`
/// players: with several tick phase threads and enough players.
pub(crate) fn works_ahead(compute: &Compute, players: usize) -> bool {
    compute.phase_threads() > 1 && players >= AHEAD_MIN_PLAYERS
}

/// Pairs (message, viewer) per fan-out job at least: fewer are copied on the world thread.
const FAN_OUT_PAIRS_PER_JOB: usize = 64 * 1024;

/// Encode once, one batch per viewer: the tracker's messages are encoded once into frames in
/// an arena (adjacent messages with the same viewers merged into one run), then jobs over
/// ranges of runs with about the same number of (run, viewer) pairs append each run to the
/// batches of its viewers, one batch per job and viewer, in parallel on the compute pool.
/// Each viewer's batches are queued in job order, so it gets its packets in message order.
/// The appends only touch the ends of the viewers' batches, which stay in cache.
#[derive(Debug, Default)]
pub(crate) struct FanOut {
    /// The frames of one tick and the viewers' batches: moved to the encode job while it
    /// runs ([`FanOut::run`]), queued at its join ([`FanOut::finish_encode`]).
    encode: EncodeState,
    /// The synched data sent of each entity: `set_entity_data` carries only what changed.
    data: DataSync,
    /// The attribute changes due this tick by entity, for [`EntityUpdate::Attributes`].
    pub(crate) attributes: Vec<(EntityId, Arc<SharedPacket>)>,
    /// The encode job in flight, if any.
    pending: Option<PendingEncode>,
}

/// While the encode job runs: its result and the batch slots to open if it does not finish.
struct PendingEncode {
    /// The job's delivery ([`JobResult`]).
    result: std::sync::mpsc::Receiver<JobResult>,
    /// The batch slots the sinks queue ([`FanOut::run`]): opened when the job does not finish.
    slots: Vec<BatchSlot>,
}

impl std::fmt::Debug for PendingEncode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingEncode")
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl FanOut {
    /// What was sent of a leaving player's synched data ([`DataSync::take`]).
    pub(crate) fn take_sent(&mut self, id: EntityId) -> Option<SentData> {
        self.data.take(id)
    }

    /// What was sent of an arriving player's synched data in its old world
    /// ([`DataSync::restore`]).
    pub(crate) fn restore_sent(&mut self, id: EntityId, sent: SentData) {
        self.data.restore(id, sent);
    }

    fn run(
        &mut self,
        entities: &Entities,
        updates: &TrackerOutput,
        tracker: &dyn EntityTracker,
        compute: &Compute,
        tap: &Arc<PacketTap>,
    ) {
        self.finish_encode(compute);
        for &id in updates.data_packed() {
            self.data.packed(entities, id);
        }
        let messages = updates.messages();
        if messages.is_empty() {
            return;
        }
        let threshold = entities
            .all_players()
            .next()
            .and_then(|(_, player)| player.connection.sink.frame_threshold());

        // Viewer slots: the players of this world with their sinks.
        let sinks: Vec<Arc<dyn PacketSink>> = entities
            .all_players()
            .map(|(_, player)| Arc::clone(&player.connection.sink))
            .collect();
        let viewers_n = sinks.len();
        self.encode.fill_slots(entities);
        let mut prepared = self.prepare(entities, updates, tracker);

        // The job owns everything it reads: the world thread keeps working while it encodes
        // the messages and fills the batches. Each viewer's batch goes into a slot that takes
        // its place in the stream now and its frames with the job, so the packets reach the
        // connections in the tick's one write, in the order they were always queued.
        let mut state = std::mem::take(&mut self.encode);
        let job_updates = updates.copy();
        let tapped = tap.active(Direction::Clientbound);
        let receivers = tapped && tap.listens(Stage::Receiver);
        let mark = tap.batch_mark();
        let slots: Vec<BatchSlot> = (0..viewers_n).map(|_| Arc::default()).collect();
        let job_slots = slots.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let tap = Arc::clone(tap);
        let job = move || {
            /// Opens what the fill leaves (a panicking job): the writer drops an open slot.
            struct OpenSlots(Vec<BatchSlot>);
            impl Drop for OpenSlots {
                fn drop(&mut self) {
                    for slot in &self.0 {
                        slot.get_or_init(Vec::new);
                    }
                }
            }
            let _open = OpenSlots(job_slots.clone());
            let mut enc = riders::Encoding {
                tap: tap.as_ref(),
                tapped,
                receivers,
                mark,
                threshold,
            };
            let pairs = state.encode_runs(&mut prepared, &job_updates, &mut enc);
            let jobs = state.fill_batches(&job_updates, 1, viewers_n, pairs);
            for row in state.batches.iter_mut().take(jobs) {
                for (slot, batch) in job_slots.iter().zip(row.iter_mut()).take(viewers_n) {
                    slot.set(std::mem::take(batch)).ok();
                }
            }
            tx.send(JobResult { state }).ok();
        };
        compute.scheduler().spawn_urgent(Box::new(job));
        // The batch takes its place in the stream here (the frames arrive with the job): a
        // tapped batch may have been rebuilt, whose mark the job knows only later, so those
        // go as UNKNOWN (always right, the writer then looks into them).
        let send_mark = if tapped { BatchMark::UNKNOWN } else { mark };
        for (i, sink) in sinks.iter().enumerate() {
            sink.send_batch_slot(Arc::clone(&slots[i]), threshold, send_mark);
        }
        self.pending = Some(PendingEncode { result: rx, slots });
    }

    /// The world thread's part of the encode ([`FanOut::run`]): the packets that read the
    /// entity store and the vehicle passengers of a spawn, resolved ahead for the job.
    fn prepare(
        &mut self,
        entities: &Entities,
        updates: &TrackerOutput,
        tracker: &dyn EntityTracker,
    ) -> Vec<MsgPrep> {
        let messages = updates.messages();
        let mut prepared = Vec::with_capacity(messages.len());
        let mut known = riders::KnownVehicles::default();
        for (index, message) in messages.iter().enumerate() {
            let rider = known.split(entities, updates, tracker, index, message);
            let packets = if matches!(message.update, EntityUpdate::Data) {
                PrepPackets::Ready(
                    self.data
                        .changes(entities, message.entity, message.network_id.0)
                        .map(|p| vec![p]),
                )
            } else if matches!(message.update, EntityUpdate::Attributes) {
                PrepPackets::Ready(
                    self.attributes
                        .iter()
                        .find(|(e, _)| *e == message.entity)
                        .map(|(_, p)| vec![Arc::clone(p)]),
                )
            } else if matches!(
                message.update,
                EntityUpdate::Spawn { .. }
                    | EntityUpdate::TrackedMotion(_)
                    | EntityUpdate::MinecartMove { pending: true, .. }
            ) {
                PrepPackets::Ready(encode_update_with(message, entities, rider.is_none()))
            } else {
                PrepPackets::Pure
            };
            let riders = match rider {
                Some((vehicle, keep)) if !keep.is_empty() => {
                    soulshale_game::riding::passengers_packet(entities, vehicle)
                        .map(|packet| (keep, SharedPacket::of(&packet)))
                }
                _ => None,
            };
            prepared.push(MsgPrep { packets, riders });
        }
        prepared
    }

    /// Waits for the encode job of this tick ([`FanOut::run`]): the batches reached their
    /// slots at the run, and the tick's one write takes them with the job's frames. The wait helps the urgent
    /// queue ([`Compute::scheduler`]) like a fork-join scope does: a pool whose helpers idle
    /// runs the job there, a pool without helpers runs it here — never a wait without work.
    pub(crate) fn finish_encode(&mut self, compute: &Compute) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let scheduler = compute.scheduler();
        let result = loop {
            match pending.result.try_recv() {
                Ok(result) => break result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    if !scheduler.help() {
                        std::thread::yield_now();
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // The job panicked: fresh frames and batches for the next tick, and the
                    // slots the sinks queue open (the writer drops an unfilled one).
                    for slot in &pending.slots {
                        slot.get_or_init(Vec::new);
                    }
                    self.encode = EncodeState::default();
                    return;
                }
            }
        };
        self.encode = result.state;
    }
}

/// A player on the way into a world.
pub(crate) struct Arrival {
    pub(crate) uuid: u128,
    pub(crate) profile: GameProfile,
    pub(crate) client: ClientInformation,
    pub(crate) game_mode: GameMode,
    pub(crate) sink: Arc<dyn PacketSink>,
    pub(crate) inbound: soulshale_protocol::InboundReceiver,
    pub(crate) memory_connection: bool,
    /// A virtual connection (test bot, Bedrock player): no chat session, chat is unsigned.
    pub(crate) virtual_connection: bool,
    pub(crate) saved: Option<player_data::PlayerData>,
    /// The statistics file.
    pub(crate) stats: Option<String>,
    /// The advancements file.
    pub(crate) advancements: Option<String>,
    pub(crate) address: String,
    pub(crate) inbox: Arc<Mutex<ChatInbox>>,
    /// Transferred from another server: no `server_data` at join.
    pub(crate) transferred: bool,
    /// Protocol, brand and packet counts of a network connection.
    pub(crate) details: Option<Arc<soulshale_net::ClientDetails>>,
    /// Where a plugin puts a new player (`PLAYER_SPAWN_LOCATION`).
    pub(crate) spawn_at: Option<SpawnAt>,
}

impl Arrival {
    /// A player the previous server process handed over (`restart.keep-players`): how long
    /// the restart took for it. It joins without a join message.
    pub(crate) fn resumed(&self) -> Option<std::time::Duration> {
        self.details.as_ref().and_then(|d| d.resumed())
    }
}

/// "<name> joined the game" with the player's display name.
pub(crate) fn joined_message(
    global: &crate::global::Global,
    name: &str,
    uuid: u128,
) -> soulshale_protocol::text::Component {
    soulshale_game::player::join::joined_message(crate::scoreboard::display_name(
        &global.parts(),
        name,
        uuid,
    ))
}

/// The players' side of a world.
pub(crate) struct WorldPlayers {
    pub(crate) level: LevelInfo,
    /// A plugin's own spawn of the default world's Nether or End (Paper's level overrides);
    /// the server's respawn data stays untouched.
    pub(crate) own_spawn: Option<soulshale_storage::level_dat::Spawn>,
    store: PlayerDataStore,
    view_distance: i32,
    leaving: Vec<(EntityId, Option<Box<Component>>)>,
    /// Players that left this tick; their tab list entries go after the entity removal.
    /// The players that left the world this tick, and whether they went back to configuration.
    left: Vec<(u128, bool)>,
    /// Players a plugin sends back to configuration (`switchToConfig`).
    reconfiguring: Vec<EntityId>,
    /// Players with chat or command requests this tick.
    chatting: Vec<EntityId>,
    /// Dead players that asked to respawn this tick.
    respawns: Vec<EntityId>,
    /// Players with packets that wait for their queued entity actions
    /// (`Connection::resume_packets`).
    waiting: bool,
    /// The locator bar.
    waypoints: crate::waypoints::Waypoints,
    /// The attribute updates of equipment changes, sent with the next tick's entity tracking
    /// (`ServerEntity.sendDirtyEntityData`).
    dirty_attributes: Vec<(
        EntityId,
        soulshale_protocol::packets::play::clientbound::UpdateAttributes,
    )>,
    /// The collisions of the players' moves, worked out ahead on the tick phase threads (by
    /// player row; empty while the packets are handled on one thread).
    moves_ahead: Vec<soulshale_game::player::movement::MovesAhead>,
    /// The structure lookups of the advancement checks, kept from tick to tick.
    structures: crate::progress::StructureCaches,
}

fn chunk_of(pos: Vec3) -> ChunkPos {
    ChunkPos::new(
        soulshale_base::math::floor(pos.x) >> 4,
        soulshale_base::math::floor(pos.z) >> 4,
    )
}

impl WorldPlayers {
    /// Whether no per-player deferred leave, chat, respawn, wait or attribute update is pending.
    pub(crate) fn is_idle(&self) -> bool {
        self.leaving.is_empty()
            && self.left.is_empty()
            && self.reconfiguring.is_empty()
            && self.chatting.is_empty()
            && self.respawns.is_empty()
            && !self.waiting
            && self.dirty_attributes.is_empty()
    }

    pub(crate) fn new(level: LevelInfo, store: PlayerDataStore) -> WorldPlayers {
        WorldPlayers {
            view_distance: level.view_distance,
            level,
            own_spawn: None,
            store,
            leaving: Vec::new(),
            left: Vec::new(),
            reconfiguring: Vec::new(),
            chatting: Vec::new(),
            respawns: Vec::new(),
            waiting: false,
            dirty_attributes: Vec::new(),
            moves_ahead: Vec::new(),
            structures: crate::progress::StructureCaches::default(),
            waypoints: crate::waypoints::Waypoints::default(),
        }
    }

    /// Ticks between two position updates on the locator bar
    /// (`performance.crowd.waypoint-interval`).
    pub(crate) fn set_waypoint_interval(&mut self, interval: u8) {
        self.waypoints.interval = interval;
    }

    /// The players that asked to respawn since the last call.
    pub(crate) fn take_respawns(&mut self) -> Vec<EntityId> {
        std::mem::take(&mut self.respawns)
    }

    /// The world's view distance in chunks.
    pub(crate) fn view_distance(&self) -> i32 {
        self.view_distance
    }

    /// Changes the world's view distance; every player's view follows in the next tick.
    pub(crate) fn set_view_distance(&mut self, distance: i32) {
        self.view_distance = distance;
    }

    /// Spawn protection of this world for the game's `Level::may_interact`: its square and
    /// the operators among the world's players.
    pub(crate) fn level_spawn_protection(
        &self,
        global: &Global,
        level: &Level,
    ) -> soulshale_game::level::SpawnProtection {
        let p = self.spawn_protection(global, level);
        if !p.active {
            return soulshale_game::level::SpawnProtection::default();
        }
        let operators = level
            .entities
            .all_players()
            .map(|(id, _)| id)
            .filter(|&id| {
                level.entities.store.get(id).is_some_and(|e| {
                    crate::commands::permission_level(&global.parts(), e.uuid()) > 0
                })
            })
            .collect();
        soulshale_game::level::SpawnProtection {
            area: Some((p.x, p.z, p.radius)),
            operators,
        }
    }

    /// `ChunkMap.tick`: one chunk batch per player ([`ChunkPackets::send`]), after each heard
    /// which chunks may have become ready (`ready`).
    pub(crate) fn send_chunks(
        entities: &mut Entities,
        packets: &mut ChunkPackets,
        ready: &soulshale_world::chunks::ReadyChanges,
        (chunks, block_entities): (&Chunks, &soulshale_game::level::BlockEntities),
        compute: &Compute,
    ) {
        let mut players: Vec<(_, &dyn PacketSink)> = entities
            .all_players_mut()
            .map(|(_, player)| {
                let connection = &mut player.connection;
                (&mut connection.chunks, connection.sink.as_ref())
            })
            .collect();
        packets.send(&mut players, ready, chunks, block_entities, compute);
    }

    /// Writes what was queued for a player just placed (it may be placed between ticks). With
    /// `fast_fill` (`performance.chunks.fast-view-fill`) its first chunk batch goes out with it,
    /// not with the world's next tick; also `min-chunks-per-tick` and `player-max-send-rate`.
    pub(crate) fn send_first_chunks(
        entities: &mut Entities,
        player: EntityId,
        source: &dyn ChunkSource,
        rules: &soulshale_config::ChunkRules,
    ) {
        if let Some(player) = entities.player_mut(player) {
            let connection = &mut player.connection;
            connection.chunks.set_pacing(rules);
            if rules.fast_view_fill {
                connection
                    .chunks
                    .send_next_chunks(source, connection.sink.as_ref());
            }
            connection.sink.flush();
        }
    }

    /// Whether `chunk` is in view of `player` but not sent yet.
    pub(crate) fn chunk_pending(entities: &Entities, player: EntityId, chunk: ChunkPos) -> bool {
        entities
            .player(player)
            .is_some_and(|p| p.connection.chunks.is_pending(chunk))
    }

    /// Sends the tracker's updates: each encoded once, then copied into one batch per viewer
    /// and tick, which is queued as a single entry ([`FanOut`]).
    /// The attribute updates of the last tick's equipment changes to the players and those
    /// tracking them.
    /// `updatePlayerAttributes` in the players' `ServerPlayer.tick`: the interaction ranges of
    /// a player's first tick or after a change into or out of creative mode, sent with this
    /// tick's entity tracking.
    pub(crate) fn update_player_attributes(&mut self, entities: &mut Entities) {
        let (store, kinds) = entities.split_kinds();
        for (id, player) in kinds.players.iter_mut() {
            let Some(mut entity) = store.get_mut(id) else {
                continue;
            };
            soulshale_game::effect::living::sync_player_attributes(&mut entity, player);
            let network_id = entity.as_ref().network_id().0;
            self.dirty_attributes.extend(
                player
                    .survival
                    .attribute_updates
                    .drain(..)
                    .map(|update| (id, update)),
            );
            if let Some(update) =
                soulshale_game::effect::living::player_range_update(network_id, player)
            {
                self.dirty_attributes.push((id, update));
            }
        }
        self.mark_dirty_attributes(entities);
    }

    /// `setSprinting` of the players since the last tracking: their movement speed with the
    /// sprinting modifier or without, for this tick's tracking.
    pub(crate) fn sprint_attributes(&mut self, entities: &mut Entities) {
        let (store, kinds) = entities.split_kinds();
        for (id, player) in kinds.players.iter_mut() {
            let Some(entity) = store.get(id) else {
                continue;
            };
            let sprinting = entity.flags().contains(EntityFlags::SPRINTING);
            let network_id = entity.network_id().0;
            if let Some(update) =
                soulshale_game::effect::living::player_sprint_update(network_id, player, sprinting)
            {
                self.dirty_attributes.push((id, update));
            }
        }
        self.mark_dirty_attributes(entities);
    }

    /// The movement speed instances the mobs' first `aiStep` created, for this tick's
    /// tracking.
    pub(crate) fn mob_speed_instances(&mut self, entities: &Entities, mobs: &[EntityId]) {
        for &id in mobs {
            let (Some(entity), Some(mob)) = (entities.store.get(id), entities.mob(id)) else {
                continue;
            };
            if let Some(update) = soulshale_game::effect::living::mob_attributes_update(
                entity.network_id().0,
                mob,
                &[soulshale_game::effect::attribute::Attribute::MOVEMENT_SPEED],
            ) {
                self.dirty_attributes.push((id, update));
            }
        }
    }

    /// The attribute changes of a player leaving for another world (the same
    /// `ServerPlayer` sends them from there).
    pub(crate) fn take_dirty_attributes(
        &mut self,
        id: EntityId,
    ) -> Vec<soulshale_protocol::packets::play::clientbound::UpdateAttributes> {
        let mut taken = Vec::new();
        self.dirty_attributes.retain_mut(|(e, packet)| {
            if *e != id {
                return true;
            }
            taken.push(std::mem::replace(
                packet,
                soulshale_protocol::packets::play::clientbound::UpdateAttributes {
                    body: Vec::new(),
                },
            ));
            false
        });
        taken
    }

    /// The attribute changes a player brought from another world, for this world's tracking.
    pub(crate) fn add_dirty_attributes(
        &mut self,
        entities: &mut Entities,
        id: EntityId,
        updates: Vec<soulshale_protocol::packets::play::clientbound::UpdateAttributes>,
    ) {
        if updates.is_empty() {
            return;
        }
        self.dirty_attributes
            .extend(updates.into_iter().map(|u| (id, u)));
        self.mark_dirty_attributes(entities);
    }

    /// Flags the entities with attribute changes waiting for the tracker.
    pub(crate) fn mark_dirty_attributes(&self, entities: &mut Entities) {
        for (id, _) in &self.dirty_attributes {
            if let Some(mut entity) = entities.store.get_mut(*id) {
                entity.set_flags(EntityFlags::ATTRIBUTES_DIRTY, true);
            }
        }
    }

    /// `ServerEntity.sendDirtyEntityData`: the attribute changes of the entities the tracker
    /// updated this tick (`due`), one packet per entity, for the fan-out to send in the
    /// tracker's order; the others wait.
    pub(crate) fn take_due_attributes(
        &mut self,
        entities: &mut Entities,
        due: &[EntityId],
    ) -> Vec<(EntityId, Arc<SharedPacket>)> {
        if self.dirty_attributes.is_empty() {
            return Vec::new();
        }
        let mut sent: Vec<(EntityId, Vec<u8>)> = Vec::new();
        self.dirty_attributes.retain_mut(|(id, packet)| {
            if entities.store.get(*id).is_none() {
                return false;
            }
            if !due.contains(id) {
                return true;
            }
            let body = std::mem::take(&mut packet.body);
            // All of an entity's dirty attributes go out in one packet (`getAttributesToSync`).
            match sent.iter_mut().find(|(e, _)| e == id) {
                Some((_, merged)) => {
                    if let Some(both) =
                        soulshale_game::effect::attribute::merge_updates(merged, &body)
                    {
                        *merged = both;
                    }
                }
                None => sent.push((*id, body)),
            }
            false
        });
        for (id, _) in &sent {
            if let Some(mut entity) = entities.store.get_mut(*id) {
                entity.set_flags(EntityFlags::ATTRIBUTES_DIRTY, false);
            }
        }
        sent.into_iter()
            .map(|(id, body)| {
                (
                    id,
                    SharedPacket::of(
                        &soulshale_protocol::packets::play::clientbound::UpdateAttributes { body },
                    ),
                )
            })
            .collect()
    }

    pub(crate) fn send_entity_updates(
        entities: &Entities,
        updates: &TrackerOutput,
        tracker: &dyn EntityTracker,
        compute: &Compute,
        fan_out: &mut FanOut,
        tap: &Arc<PacketTap>,
    ) {
        fan_out.run(entities, updates, tracker, compute, tap);
    }
}

/// The keys of a player data file that only exist for some live states: dropped before the
/// live state is written, so a stale value never stays.
const LIVE_KEYS: [&str; 17] = [
    "Tags",
    "equipment",
    PERSISTENT_DATA,
    "previousPlayerGameType",
    "LastDeathLocation",
    "active_effects",
    "respawn",
    "entered_nether_pos",
    "RootVehicle",
    "sleeping_pos",
    "TicksFrozen",
    "current_explosion_impact_pos",
    "last_explosion_impact_pos",
    "last_hurt_by_mob",
    "ticks_since_last_hurt_by_mob",
    "last_hurt_by_player",
    "last_hurt_by_player_memory_time",
];

/// The players tracking `id` (`ServerEntity.seenBy`) for a packet to them: the tracker's,
/// or for an entity paired at entry that the tracker has not taken over those players, after
/// they got its spawn ([`Entities::pair_now`]).
pub(crate) fn trackers_of<'a>(
    tracker: &'a dyn EntityTracker,
    entities: &'a Entities,
    id: EntityId,
) -> &'a [EntityId] {
    if tracker.tracks(id) {
        return tracker.seen_by(id);
    }
    entities.pair_now(id).unwrap_or_default()
}

/// What the block and item handling of a tick needs from the world.
pub(crate) struct WorldBlocks<'a> {
    pub(crate) tracker: &'a dyn EntityTracker,
}

/// `isUnderSpawnProtection` of one world for one tick.
#[derive(Clone, Copy, Debug)]
struct SpawnProtection {
    /// Overworld, a radius above 0 and at least one operator.
    active: bool,
    x: i32,
    z: i32,
    radius: i32,
}

impl SpawnProtection {
    /// Whether a non-operator may not change the block at `pos`.
    fn protects(self, pos: BlockPos, op: bool) -> bool {
        if !self.active || op {
            return false;
        }
        let dx = pos.x.saturating_sub(self.x).saturating_abs();
        let dz = pos.z.saturating_sub(self.z).saturating_abs();
        dx.max(dz) <= self.radius
    }
}

/// The acting player for the block and item handlers.
fn actor_of(
    entity: &EntityRef<'_>,
    game_mode: GameMode,
    survival: &Survival,
    inventory: &soulshale_game::inventory::PlayerInventory,
    global: &Global,
    chunks: &Chunks,
) -> Actor {
    let permission_level = crate::commands::permission_level(&global.parts(), entity.uuid());
    player_actor(
        entity,
        game_mode,
        survival,
        inventory,
        permission_level,
        chunks,
    )
}

fn body_of(entities: &Entities, id: EntityId) -> Body {
    match entities.store.get(id) {
        Some(e) => Body {
            pos: e.pos(),
            velocity: e.velocity(),
            y_rot: e.rot().y_rot,
            x_rot: e.rot().x_rot,
            on_ground: e.flags().contains(EntityFlags::ON_GROUND),
            horizontal_collision: false,
            fall_flying: false,
        },
        None => Body {
            pos: Vec3::ZERO,
            velocity: Vec3::ZERO,
            y_rot: 0.0,
            x_rot: 0.0,
            on_ground: false,
            horizontal_collision: false,
            fall_flying: false,
        },
    }
}

use soulshale_command_exec::game_mode;
mod pearls;

pub(crate) use game_mode::{game_mode_by_id, game_mode_id};

#[cfg(test)]
mod gate_tests;

/// The entry of a player that joins into `world`.
pub(crate) fn player_entry(
    arrival: &Arrival,
    world: crate::world::WorldId,
    address: std::net::SocketAddr,
) -> crate::player_list::PlayerEntry {
    crate::player_list::PlayerEntry {
        uuid: crate::player_list::Uuid(arrival.uuid),
        name: arrival.profile.name.clone(),
        world,
        info: soulshale_game::player::join::InfoEntry {
            uuid: arrival.uuid,
            profile: arrival.profile.clone(),
            game_mode: arrival.game_mode,
            latency: arrival.sink.latency_ms(),
            model_customisation: arrival.client.model_customisation,
            chat_session: None,
            display_name: None,
            list_order: 0,
        },
        sink: Arc::clone(&arrival.sink),
        inbox: Arc::clone(&arrival.inbox),
        ip: address.ip().to_string(),
        port: address.port(),
        allows_listing: arrival.client.allows_listing,
        details: arrival.details.clone(),
        bedrock: arrival.virtual_connection && !arrival.memory_connection,
        debug_subscriptions: 0,
        presence: Arc::default(),
        own_time: None,
        own_weather: None,
        hidden: Vec::new(),
        chat_name: None,
    }
}
