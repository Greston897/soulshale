//! Players in a world: joining, their packets, chunk sending, entity updates and leaving. The
//! network layer hands over connections; the handlers themselves live in
//! `soulshale_game::player`.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_game::entities::PERSISTENT_DATA;
use std::sync::{Arc, Mutex};

use soulshale_base::slot_map::SlotKey;
use soulshale_base::{BlockPos, ChunkPos, Vec3};
use soulshale_config::GameMode;
use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_game::player::chat::ChatInbox;
use soulshale_game::player::data_sync::{DataSync, SentData};
use soulshale_game::player::encode::encode_update;
use soulshale_game::player::join::{self, LevelInfo};
use soulshale_game::player::play::Actor;

use soulshale_game::player::{Body, ChunkSource, ClientInformation, GameProfile, PacketSink};
use soulshale_game::survival::player::Survival;
use soulshale_protocol::compress::Codec;
use soulshale_protocol::frame::encode_frame;
use soulshale_protocol::tap::{BatchMark, PacketTap, Stage, Verdict};
use soulshale_protocol::text::Component;
use soulshale_protocol::{Direction, SharedPacket, State};
use soulshale_storage::player_data::{self, PlayerDataStore};
use soulshale_world::chunks::Chunks;
use soulshale_world::entity::{EntityFlags, EntityId, EntityRef, Pose};
use soulshale_world::tracking::{EntityTracker, EntityUpdate, TrackerOutput};

use crate::chunk_packets::ChunkPackets;
use crate::compute::Compute;
use crate::global::Global;
pub(crate) use crate::net_sink::NetSink;

mod arrival;
mod connection_tick;
mod menus;
mod orbs;
mod protection;
mod reload;
pub(crate) use arrival::SpawnAt;
pub(crate) use menus::drop_menus_on_leave;

mod joining;
mod tick;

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

/// Viewers per fan-out job at least: fewer are sent on the world thread.
const FAN_OUT_VIEWERS_PER_JOB: usize = 64;
/// Pairs (message, viewer) per fan-out job at least: fewer are copied on the world thread.
const FAN_OUT_PAIRS_PER_JOB: usize = 64 * 1024;

/// One job's batches and their sizes for a range of viewer slots.
type BatchPart<'a> = (&'a mut [Vec<u8>], &'a mut [usize]);

/// Encode once, one batch per viewer: the tracker's messages are encoded once into frames in
/// an arena (adjacent messages with the same viewers merged into one run), then jobs over
/// ranges of runs with about the same number of (run, viewer) pairs append each run to the
/// batches of its viewers, one batch per job and viewer, in parallel on the compute pool.
/// Each viewer's batches are queued in job order, so it gets its packets in message order.
/// The appends only touch the ends of the viewers' batches, which stay in cache.
#[derive(Debug, Default)]
pub(crate) struct FanOut {
    /// Frames of this tick, built once for the viewers' compression threshold.
    arena: Vec<u8>,
    codec: Codec,
    /// Runs: arena range and the index of the message whose viewers receive it.
    runs: Vec<(u32, u32, u32)>,
    /// Generation and viewer slot by entity index (generation 0 = no viewer): one load per
    /// viewer of a message.
    slot_of: Vec<(u32, u32)>,
    /// Batches per job, by viewer slot.
    batches: Vec<Vec<Vec<u8>>>,
    /// Size of each batch at the last tick, by job and viewer slot: its capacity this tick.
    last_sizes: Vec<Vec<usize>>,
    /// The synched data sent of each entity: `set_entity_data` carries only what changed.
    data: DataSync,
    /// The attribute changes due this tick by entity, for [`EntityUpdate::Attributes`].
    pub(crate) attributes: Vec<(EntityId, Arc<SharedPacket>)>,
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
        compute: &Compute,
        tap: &PacketTap,
    ) {
        let messages = updates.messages();
        if messages.is_empty() {
            return;
        }
        let threshold = entities
            .all_players()
            .next()
            .and_then(|(_, player)| player.connection.sink.frame_threshold());

        // Viewer slots: the players of this world with their sinks.
        let sinks: Vec<&Arc<dyn PacketSink>> = entities
            .all_players()
            .map(|(_, player)| &player.connection.sink)
            .collect();
        let viewers_n = sinks.len();
        self.fill_slots(entities);
        let (pairs, mark) = self.encode_runs(entities, updates, tap, threshold);
        if pairs == 0 || viewers_n == 0 {
            return;
        }
        let workers = compute.phase_threads();
        let jobs = self.fill_batches(updates, compute, workers, viewers_n, pairs);

        // Queue each viewer's batches in job order, in parallel over ranges of viewers.
        let send_jobs = workers
            .min(viewers_n.div_ceil(FAN_OUT_VIEWERS_PER_JOB))
            .max(1);
        let per_range = viewers_n.div_ceil(send_jobs);
        let mut parts: Vec<Vec<BatchPart<'_>>> =
            (0..send_jobs).map(|_| Vec::with_capacity(jobs)).collect();
        for (batches, sizes) in self
            .batches
            .iter_mut()
            .zip(self.last_sizes.iter_mut())
            .take(jobs)
        {
            let chunks = batches[..viewers_n]
                .chunks_mut(per_range)
                .zip(sizes[..viewers_n].chunks_mut(per_range));
            for (part, chunk) in parts.iter_mut().zip(chunks) {
                part.push(chunk);
            }
        }
        let send = |first: usize, mut part: Vec<BatchPart<'_>>| {
            let len = part.first().map_or(0, |(batches, _)| batches.len());
            for i in 0..len {
                let Some(sink) = sinks.get(first + i) else {
                    continue;
                };
                for (batches, sizes) in &mut part {
                    let batch = std::mem::take(&mut batches[i]);
                    sizes[i] = batch.len();
                    if !batch.is_empty() {
                        sink.send_batch(batch, threshold, mark);
                    }
                }
            }
        };
        if send_jobs == 1 {
            for part in parts {
                send(0, part);
            }
            return;
        }
        compute.scope(|scope| {
            let send = &send;
            for (index, part) in parts.into_iter().enumerate() {
                scope.spawn(move || send(index * per_range, part));
            }
        });
    }

    /// The viewer slot of each player of this world by entity index ([`FanOut::run`]).
    fn fill_slots(&mut self, entities: &Entities) {
        self.slot_of.fill((0, u32::MAX));
        for (slot, (id, _)) in entities.all_players().enumerate() {
            let index = id.raw().index() as usize;
            if self.slot_of.len() <= index {
                self.slot_of.resize(index + 1, (0, u32::MAX));
            }
            self.slot_of[index] = (
                id.raw().generation(),
                u32::try_from(slot).unwrap_or(u32::MAX),
            );
        }
    }

    /// Encodes the tracker's messages once into runs in the arena ([`FanOut::run`]): returns
    /// the number of (run, viewer) pairs and the batch mark of the packet listeners.
    fn encode_runs(
        &mut self,
        entities: &Entities,
        updates: &TrackerOutput,
        tap: &PacketTap,
        threshold: Option<usize>,
    ) -> (usize, BatchMark) {
        let messages = updates.messages();
        // Packet listeners: the broadcast stage runs here, once per encoded packet; the
        // viewers' writers run the stage per receiver on their batches.
        let tapped = tap.active(Direction::Clientbound);
        // Whether a writer has to look into the batches for packet types with a listener per
        // receiver: only if this tick's packets hold one (#169).
        let receivers = tapped && tap.listens(Stage::Receiver);
        let mut mark = tap.batch_mark();

        // Encode once into runs.
        self.arena.clear();
        self.runs.clear();
        let mut pairs = 0usize;
        let mut last: Option<&[EntityId]> = None;
        for (index, message) in messages.iter().enumerate() {
            let packets = if matches!(message.update, EntityUpdate::Data) {
                self.data
                    .changes(entities, message.entity, message.network_id.0)
                    .map(|p| vec![p])
            } else if matches!(message.update, EntityUpdate::Attributes) {
                self.attributes
                    .iter()
                    .find(|(e, _)| *e == message.entity)
                    .map(|(_, p)| vec![Arc::clone(p)])
            } else {
                encode_update(message, entities)
            };
            let Some(packets) = packets else {
                continue;
            };
            let start = self.arena.len();
            for packet in &packets {
                let replaced;
                let packet = if tapped {
                    match tap.shared(State::Play, packet) {
                        Verdict::Pass => packet,
                        Verdict::Drop => continue,
                        Verdict::Replace(other) => {
                            replaced = other;
                            &replaced
                        }
                    }
                } else {
                    packet
                };
                if receivers
                    && mark != BatchMark::UNKNOWN
                    && packet
                        .id()
                        .is_none_or(|id| tap.wants_at(Stage::Receiver, State::Play, id))
                {
                    mark = BatchMark::UNKNOWN;
                }
                let before = self.arena.len();
                if encode_frame(packet.body(), threshold, &mut self.codec, &mut self.arena).is_err()
                {
                    self.arena.truncate(before);
                }
            }
            let end = self.arena.len();
            let (Ok(start32), Ok(end32), Ok(index32)) = (
                u32::try_from(start),
                u32::try_from(end),
                u32::try_from(index),
            ) else {
                break;
            };
            let viewers = updates.viewers_of(message);
            // `PosRot` + `HeadRot` and the like share one viewer list: one copy per viewer.
            if let (Some(prev), Some(run)) = (last, self.runs.last_mut())
                && std::ptr::eq(prev, viewers)
                && run.1 == start32
            {
                run.1 = end32;
                continue;
            }
            self.runs.push((start32, end32, index32));
            pairs += viewers.len();
            last = Some(viewers);
        }
        (pairs, mark)
    }

    /// Appends each run to the batches of its viewers, one batch per job and viewer, in jobs
    /// over ranges of runs with about the same number of pairs ([`FanOut::run`]): returns the
    /// number of jobs.
    fn fill_batches(
        &mut self,
        updates: &TrackerOutput,
        compute: &Compute,
        workers: usize,
        viewers_n: usize,
        pairs: usize,
    ) -> usize {
        let messages = updates.messages();
        let slot_of = &self.slot_of;
        let slot = |viewer: &EntityId| -> usize {
            match slot_of.get(viewer.raw().index() as usize) {
                Some(&(generation, s)) if generation == viewer.raw().generation() => s as usize,
                _ => usize::MAX,
            }
        };
        let runs = &self.runs;
        let arena = &self.arena;
        let viewers_of = |run: &(u32, u32, u32)| {
            messages
                .get(run.2 as usize)
                .map_or(&[][..], |message| updates.viewers_of(message))
        };

        // Jobs over ranges of runs with about the same number of pairs.
        let jobs = workers.min(pairs.div_ceil(FAN_OUT_PAIRS_PER_JOB)).max(1);
        let per_job = pairs.div_ceil(jobs);
        let mut ranges = Vec::with_capacity(jobs);
        let (mut first, mut acc) = (0, 0);
        for (i, run) in runs.iter().enumerate() {
            acc += viewers_of(run).len();
            if acc >= per_job {
                ranges.push(first..i + 1);
                first = i + 1;
                acc = 0;
            }
        }
        if first < runs.len() {
            ranges.push(first..runs.len());
        }
        let jobs = ranges.len();
        self.batches
            .resize_with(jobs.max(self.batches.len()), Vec::new);
        self.last_sizes
            .resize_with(jobs.max(self.last_sizes.len()), Vec::new);
        for (batches, sizes) in self.batches.iter_mut().zip(&mut self.last_sizes) {
            batches.resize_with(viewers_n, Vec::new);
            sizes.resize(viewers_n, 0);
        }
        let fill = |range: std::ops::Range<usize>, batches: &mut [Vec<u8>], sizes: &[usize]| {
            for run in &runs[range] {
                let bytes = &arena[run.0 as usize..run.1 as usize];
                for viewer in viewers_of(run) {
                    let s = slot(viewer);
                    if let Some(batch) = batches.get_mut(s) {
                        if batch.capacity() == 0 {
                            let hint = sizes.get(s).copied().unwrap_or(0);
                            batch.reserve(hint + hint / 4);
                        }
                        batch.extend_from_slice(bytes);
                    }
                }
            }
        };
        let per_job = self
            .batches
            .iter_mut()
            .zip(&self.last_sizes)
            .zip(ranges.iter().cloned());
        if jobs == 1 {
            for ((batches, sizes), range) in per_job {
                fill(range, batches, sizes);
            }
        } else {
            compute.scope(|scope| {
                let fill = &fill;
                for ((batches, sizes), range) in per_job {
                    scope.spawn(move || fill(range, batches, sizes));
                }
            });
        }
        jobs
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

    /// The player part of the entity tick (`ServerPlayer.tick`).
    #[allow(
        clippy::unused_self,
        reason = "one per-tick hook shape for all player systems; the call site stays the same"
    )]
    pub(crate) fn tick_entities(&mut self, entities: &mut Entities) {
        for (_, player) in entities.all_players_mut() {
            player.connection.movement.tick_client_load_timeout();
        }
        crate::spectator::tick(entities);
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
        compute: &Compute,
        fan_out: &mut FanOut,
        tap: &PacketTap,
    ) {
        fan_out.run(entities, updates, compute, tap);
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

/// The player as the packet handlers see it: eye height of its pose, eyes in water, mining
/// speed effects. The scenario harness builds its packet-level players' actor with it too.
pub fn player_actor(
    entity: &EntityRef<'_>,
    game_mode: GameMode,
    survival: &Survival,
    inventory: &soulshale_game::inventory::PlayerInventory,
    permission_level: u8,
    chunks: &Chunks,
) -> Actor {
    let effects = &survival.effects;
    let pose = entity.pose();
    // `Player.getDefaultDimensions(pose).eyeHeight()`.
    // Eye heights are floats in Vanilla (`EntityDimensions.eyeHeight`).
    let eye_height = f64::from(match pose {
        Pose::Crouching => 1.27f32,
        Pose::Swimming | Pose::FallFlying | Pose::SpinAttack => 0.4,
        Pose::Sleeping | Pose::Dying => 0.2,
        _ => 1.62,
    });
    let pos = entity.pos();
    // `Entity.updateFluidOnEyes`: the water at `getEyeY() - 0.11111111F` reaches above it
    // (`FluidState.getHeight`: a full block below water).
    let eye_y = pos.y + eye_height - f64::from(0.111_111_11_f32);
    let eye = BlockPos::new(
        soulshale_base::math::floor(pos.x),
        soulshale_base::math::floor(eye_y),
        soulshale_base::math::floor(pos.z),
    );
    let fluid_at = |p: BlockPos| {
        chunks
            .block(p)
            .map_or(soulshale_data::fluid::FluidState::EMPTY, |s| {
                soulshale_data::block::BlockState(s).fluid_state()
            })
    };
    let water =
        |f: soulshale_data::fluid::FluidState| !f.is_empty() && matches!(f.info().fluid, 1 | 2);
    let fluid = fluid_at(eye);
    let eyes_in_water = water(fluid) && {
        let height = if water(fluid_at(BlockPos::new(eye.x, eye.y + 1, eye.z))) {
            1.0
        } else {
            fluid.info().own_height
        };
        f64::from(eye.y) + f64::from(height) > eye_y
    };
    let flags = entity.flags();
    Actor {
        entity: Some(entity.id()),
        network_id: entity.network_id().0,
        uuid: entity.uuid(),
        pos,
        eye_height,
        y_rot: entity.rot().y_rot,
        x_rot: entity.rot().x_rot,
        on_ground: flags.contains(EntityFlags::ON_GROUND),
        sneaking: flags.contains(EntityFlags::CROUCHING),
        game_mode,
        abilities: survival.abilities,
        permission_level,
        eyes_in_water,
        dig_speed: effects
            .has_dig_speed()
            .then(|| effects.dig_speed_amplification()),
        mining_fatigue: effects.amplifier(soulshale_game::effect::MobEffect::MINING_FATIGUE),
        respawn_here: None,
        leads_mobs: false,
        ranges: soulshale_game::player::play::interaction_ranges(inventory, game_mode),
        own_mining: soulshale_game::player::play::own_mining(&effects.modifiers),
        luck: effects.attribute(soulshale_game::effect::attribute::Attribute::LUCK, 0.0) as f32,
        dead: survival.is_dead_or_dying(),
    }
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
