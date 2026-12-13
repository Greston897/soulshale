//! Chunk packets for the players' chunk sending: encoded once per chunk and tick, shared by
//! every player that receives it, and sent per player on the compute pool when many players
//! wait for chunks ([`ChunkPackets::send`]).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "block positions inside a chunk: masked to 0..16 before the cast"
)]

use std::cell::RefCell;
use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_chunk::packet::BlockEntityWire;
use soulshale_game::player::ChunkSource;
use soulshale_game::player::PacketSink;
use soulshale_game::player::chunks::PlayerChunks;
use soulshale_protocol::packets::play::clientbound::LevelChunkWithLight;
use soulshale_protocol::{Packet, SharedPacket};
use soulshale_world::chunks::{Chunks, ReadyChanges};

use crate::compute::Compute;

/// Chunk packets for the players' chunk sending, encoded once per chunk and shared by every
/// player that receives it. Entries are dropped when a chunk's blocks or light change, and at
/// the next sweep ([`COMPACT_INTERVAL`]) once it unloaded. Once a writer built an entry's
/// compressed frame, the entry keeps only that ([`SharedPacket::compacted`]): at the next
/// request for it, or at the latest at the next sweep. An entry a further player asks for is compressed again at
/// `performance.chunks.packet-recompression` by a background job and replaced by the smaller
/// copy if the chunk did not change meanwhile ([`ChunkPackets::recompress`]): the writers keep
/// their fast level, the players that load the chunk later get fewer bytes.
#[derive(Debug, Default)]
pub(crate) struct ChunkPackets {
    cache: RefCell<FxHashMap<ChunkPos, Arc<SharedPacket>>>,
    /// `performance.chunks.packet-recompression`: the libdeflate level, 0 = off.
    recompress_level: u8,
    /// Cached packets asked for again, to compress again (at most [`MAX_REUSED`]).
    reused: RefCell<FxHashSet<ChunkPos>>,
    /// The result of the running recompression job.
    recompressing: Option<std::sync::mpsc::Receiver<Recompressed>>,
    /// Calls of [`ChunkPackets::invalidate`] (once per tick) until the next sweep.
    until_compact: u32,
    /// `anticheat.anti-xray`, `None` when disabled.
    anti_xray: Option<crate::anti_xray::AntiXray>,
    /// Block changes of the tick, for Anti-Xray.
    changes: Vec<soulshale_base::BlockPos>,
    /// The [`Chunks::light_stamp`] of cached packets encoded while their chunk had a light
    /// change not broadcast yet.
    stamps: RefCell<FxHashMap<ChunkPos, u64>>,
    /// `performance.chunks.fast-view-fill`: chunks go out once full, not once they tick.
    when_full: bool,
    /// `performance.chunks.trim-block-entities`.
    trim_block_entities: bool,
    /// Chunks whose packets were encoded for a send since [`ChunkPackets::mark_sent`].
    encoded: RefCell<Vec<ChunkPos>>,
}

impl ChunkPackets {
    /// Drops the encoded chunk packets; they are encoded again when a player needs them.
    pub(crate) fn release_memory(&mut self) {
        *self.cache.get_mut() = FxHashMap::default();
        *self.reused.get_mut() = FxHashSet::default();
        *self.stamps.get_mut() = FxHashMap::default();
        self.recompressing = None;
        self.changes.shrink_to_fit();
    }

    /// Heap bytes of the cached packets (`/soulshale memory`); walks the cache, only on demand.
    /// A packet a player's queue shares is counted here once.
    pub(crate) fn memory_bytes(&self) -> usize {
        let Ok(cache) = self.cache.try_borrow() else {
            return 0;
        };
        // The map's slots (and their control bytes), the `Arc` counts, the packets.
        let slot = size_of::<(ChunkPos, Arc<SharedPacket>)>() + 1;
        cache.capacity() * slot
            + cache
                .values()
                .map(|p| 2 * size_of::<usize>() + p.heap_bytes())
                .sum::<usize>()
    }

    /// Applies `performance.chunks.packet-recompression` and `fast-view-fill`.
    pub(crate) fn set_rules(&mut self, rules: &soulshale_config::ChunkRules) {
        self.when_full = rules.fast_view_fill;
        self.trim_block_entities = rules.trim_block_entities;
        let level = rules.packet_recompression;
        self.recompress_level = level;
        if level == 0 {
            *self.reused.get_mut() = FxHashSet::default();
            self.recompressing = None;
        }
    }

    /// Once per tick: takes the result of the finished recompression job (the copies of
    /// packets that are still cached replace them) and starts the next job for up to
    /// [`RECOMPRESS_BATCH`] packets asked for again, one job per world at a time, at the
    /// lowest background priority. It only uses spare capacity: it starts while no background
    /// job (chunk generation, light, saving) waits in the pool, and stops after the packet at
    /// hand once one does ([`recompress_batch`]).
    pub(crate) fn recompress(&mut self, compute: &Compute) {
        let cache = self.cache.get_mut();
        if let Some(rx) = &self.recompressing {
            match rx.try_recv() {
                Ok(done) => {
                    for (pos, old, new) in done {
                        if let Some(entry) = cache.get_mut(&pos)
                            && Arc::ptr_eq(entry, &old)
                        {
                            *entry = Arc::new(new);
                        }
                    }
                    self.recompressing = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.recompressing = None,
            }
        }
        let reused = self.reused.get_mut();
        if self.recompress_level == 0 || reused.is_empty() || compute.background_queued() > 0 {
            return;
        }
        let mut batch = Vec::new();
        for pos in reused.iter().copied() {
            if batch.len() >= RECOMPRESS_BATCH {
                break;
            }
            if let Some(packet) = cache.get(&pos)
                && !packet.is_recompressed()
            {
                batch.push((pos, Arc::clone(packet)));
            }
        }
        if batch.len() < RECOMPRESS_BATCH {
            reused.clear();
        } else {
            for (pos, _) in &batch {
                reused.remove(pos);
            }
        }
        if batch.is_empty() {
            return;
        }
        let level = i32::from(self.recompress_level);
        let (tx, rx) = std::sync::mpsc::channel();
        self.recompressing = Some(rx);
        let pool = compute.clone();
        compute.spawn_background(u32::MAX, move || {
            let done = recompress_batch(batch, level, || pool.background_queued() > 0);
            let _ = tx.send(done);
        });
    }

    /// Applies the world's `anticheat.anti-xray` rules; changed rules drop every packet.
    pub(crate) fn set_anti_xray(
        &mut self,
        rules: &soulshale_config::AntiXrayRules,
        dimension: &str,
    ) {
        let same = match &self.anti_xray {
            Some(current) => current.built_from(rules),
            None => rules.engine_mode == soulshale_config::AntiXrayMode::Disabled,
        };
        if !same {
            self.anti_xray = crate::anti_xray::AntiXray::new(rules, dimension);
            self.cache.get_mut().clear();
        }
    }

    /// Tells `chunks` which chunks went to players since the last call ([`Chunks::note_sent`]).
    pub(crate) fn mark_sent(&mut self, chunks: &mut Chunks) {
        let encoded = self.encoded.get_mut();
        if !encoded.is_empty() {
            chunks.note_sent(encoded);
            encoded.clear();
        }
    }

    /// Drops the packets of changed and unloaded chunks. With Anti-Xray, the masked blocks
    /// around changed blocks are added to `changed` (the tick's block updates), and changes at a
    /// chunk border also drop the neighbour's packet (its blocks may now be exposed).
    pub(crate) fn invalidate(
        &mut self,
        chunks: &mut Chunks,
        light: &[(ChunkPos, soulshale_world::chunks::LightChange)],
        changed: &mut FxHashMap<soulshale_base::SectionPos, soulshale_game::level::SectionChanges>,
    ) {
        let cache = self.cache.get_mut();
        for (pos, _) in light {
            cache.remove(pos);
        }
        // Every stamp belonged to a change taken now: its packet left the cache above.
        self.stamps.get_mut().clear();
        let blocks = &mut self.changes;
        blocks.clear();
        chunks.take_block_changes(blocks);
        for pos in blocks.iter() {
            cache.remove(&pos.chunk());
        }
        if let Some(anti_xray) = &self.anti_xray {
            for pos in blocks.iter() {
                let chunk = pos.chunk();
                let dx = match pos.x & 15 {
                    0 => -1,
                    15 => 1,
                    _ => 0,
                };
                let dz = match pos.z & 15 {
                    0 => -1,
                    15 => 1,
                    _ => 0,
                };
                if dx != 0 {
                    cache.remove(&ChunkPos::new(chunk.x.wrapping_add(dx), chunk.z));
                }
                if dz != 0 {
                    cache.remove(&ChunkPos::new(chunk.x, chunk.z.wrapping_add(dz)));
                }
            }
            anti_xray.reveal(chunks, blocks, changed);
        }
        if cache.len() > 4096 {
            cache.retain(|pos, _| chunks.is_loaded_full(*pos));
        }
        if self.until_compact == 0 {
            self.until_compact = COMPACT_INTERVAL;
            // Packets of unloaded chunks go too: after a fast flight thousands of them stayed
            // until the next cache overflow (#508).
            cache.retain(|pos, packet| {
                if !chunks.is_loaded_full(*pos) {
                    return false;
                }
                if let Some(compacted) = packet.compacted() {
                    *packet = Arc::new(compacted);
                }
                true
            });
            if cache.capacity() > 4 * cache.len().max(256) {
                cache.shrink_to_fit();
            }
        }
        self.until_compact -= 1;
    }

    /// Drops the packet of one chunk (its block entity data changed).
    pub(crate) fn invalidate_chunk(&mut self, pos: ChunkPos) {
        self.cache.get_mut().remove(&pos);
    }

    /// The source over a world's chunks and their live block entities.
    pub(crate) fn source<'a>(
        &'a self,
        chunks: &'a Chunks,
        block_entities: &'a soulshale_game::level::BlockEntities,
    ) -> WorldChunkSource<'a> {
        WorldChunkSource {
            encoder: self.encoder(chunks, block_entities),
            cache: &self.cache,
            stamps: &self.stamps,
            encoded: &self.encoded,
            reused: (self.recompress_level > 0).then_some(&self.reused),
        }
    }

    fn encoder<'a>(
        &'a self,
        chunks: &'a Chunks,
        block_entities: &'a soulshale_game::level::BlockEntities,
    ) -> Encoder<'a> {
        Encoder {
            chunks,
            block_entities,
            when_full: self.when_full,
            trim_block_entities: self.trim_block_entities,
            anti_xray: self.anti_xray.as_ref(),
        }
    }

    /// `ChunkMap.tick`'s chunk sending: one chunk batch per player
    /// ([`PlayerChunks::send_next_chunks`]); every player first hears which chunks may have
    /// become ready since the last sending (`ready`, [`PlayerChunks::note_ready`]).
    /// With several phase threads and enough players the players choose their batches in
    /// parallel, the chunk packets none of them has yet are encoded once each in parallel, and
    /// each connection gets its batch in parallel. Every connection gets the same packets in
    /// the same order as one player after the other, and the cache's bookkeeping (stamps,
    /// packets asked for again) follows the players' order.
    pub(crate) fn send(
        &mut self,
        players: &mut [(&mut PlayerChunks, &dyn PacketSink)],
        ready: &ReadyChanges,
        chunks: &Chunks,
        block_entities: &soulshale_game::level::BlockEntities,
        compute: &Compute,
    ) {
        if compute.phase_threads() == 1 || players.len() < PARALLEL_PLAYERS {
            let source = self.source(chunks, block_entities);
            for (player, sink) in players.iter_mut() {
                player.note_ready(ready);
                player.send_next_chunks(&source, *sink);
            }
            return;
        }
        // Field by field: the cache is written while the encoder reads the rules.
        let encoder = Encoder {
            chunks,
            block_entities,
            when_full: self.when_full,
            trim_block_entities: self.trim_block_entities,
            anti_xray: self.anti_xray.as_ref(),
        };
        {
            let frozen = Frozen {
                encoder,
                cache: self.cache.get_mut(),
                stamps: self.stamps.get_mut(),
            };
            compute.parts(players, PLAYERS_PER_PART, |_, part| {
                for (player, sink) in part.iter_mut() {
                    player.note_ready(ready);
                    player.choose_next_chunks(&frozen, *sink);
                }
            });
        }
        // The packets no player has yet, in the order the players ask for them.
        let cache = self.cache.get_mut();
        let mut seen = FxHashSet::default();
        let mut missing = Vec::new();
        for (player, _) in players.iter() {
            for &pos in player.chosen_chunks() {
                if !cache.contains_key(&pos) && seen.insert(pos) {
                    missing.push((pos, None));
                }
            }
        }
        compute.parts(&mut missing, ENCODES_PER_PART, |_, part| {
            for (pos, packet) in part.iter_mut() {
                *packet = encoder.encode(*pos);
            }
        });
        let stamps = self.stamps.get_mut();
        let mut fresh = FxHashSet::default();
        for (pos, packet) in missing {
            if let Some(packet) = packet {
                cache.insert(pos, packet);
                self.encoded.get_mut().push(pos);
                let stamp = chunks.light_stamp(pos);
                if stamp != 0 {
                    stamps.insert(pos, stamp);
                }
                fresh.insert(pos);
            }
        }
        // What the players' requests do to the cache, one after the other: the first request
        // of a fresh packet encoded it, every other request is a hit.
        let mut reused = (self.recompress_level > 0).then(|| self.reused.get_mut());
        for (player, _) in players.iter() {
            for pos in player.chosen_chunks() {
                if fresh.remove(pos) {
                    continue;
                }
                if let Some(packet) = cache.get_mut(pos) {
                    hit(*pos, packet, reused.as_deref_mut());
                }
            }
        }
        let frozen = Frozen {
            encoder,
            cache,
            stamps,
        };
        compute.parts(players, PLAYERS_PER_PART, |_, part| {
            for (player, sink) in part.iter_mut() {
                player.send_chosen_chunks(&frozen, *sink);
            }
        });
    }
}

/// Fewest players for the parallel chunk sending ([`ChunkPackets::send`]); fewer are sent to
/// one after the other, as are all on one phase thread.
const PARALLEL_PLAYERS: usize = 16;

/// Fewest players per part of the parallel chunk sending.
const PLAYERS_PER_PART: usize = 8;

/// Fewest chunk packets per part of the parallel encoding.
const ENCODES_PER_PART: usize = 2;

/// Ticks between the sweeps that compact the cached chunk packets.
const COMPACT_INTERVAL: u32 = 100;

/// Most cached chunk packets waiting to be compressed again.
const MAX_REUSED: usize = 4096;

/// Most chunk packets one recompression job compresses.
const RECOMPRESS_BATCH: usize = 64;

/// A recompression job's copies: the position, the packet compressed again, its copy.
type Recompressed = Vec<(ChunkPos, Arc<SharedPacket>, SharedPacket)>;

/// Compresses the packets of `batch` again at `level`, until `yield_now` says that other work
/// waits; the packets left are compressed again when players ask for them again.
fn recompress_batch(
    batch: Vec<(ChunkPos, Arc<SharedPacket>)>,
    level: i32,
    yield_now: impl Fn() -> bool,
) -> Recompressed {
    let mut codec = None;
    let mut done = Vec::new();
    for (pos, old) in batch {
        if yield_now() {
            break;
        }
        let codec = codec.get_or_insert_with(|| soulshale_protocol::compress::Codec::owned(level));
        if let Some(new) = old.recompressed(codec) {
            done.push((pos, old, new));
        }
    }
    done
}

/// A request for a cached packet: once a writer built its compressed frame the entry keeps
/// only that, and a packet asked for again is compressed again later ([`ChunkPackets::reused`]).
fn hit(pos: ChunkPos, packet: &mut Arc<SharedPacket>, reused: Option<&mut FxHashSet<ChunkPos>>) {
    if let Some(compacted) = packet.compacted() {
        *packet = Arc::new(compacted);
    }
    if let Some(reused) = reused
        && !packet.is_recompressed()
        && reused.len() < MAX_REUSED
    {
        reused.insert(pos);
    }
}

/// What a world's chunk packets are encoded from; only reads.
#[derive(Clone, Copy)]
struct Encoder<'a> {
    chunks: &'a Chunks,
    block_entities: &'a soulshale_game::level::BlockEntities,
    /// [`ChunkPackets::when_full`].
    when_full: bool,
    /// [`ChunkPackets::trim_block_entities`].
    trim_block_entities: bool,
    anti_xray: Option<&'a crate::anti_xray::AntiXray>,
}

impl Encoder<'_> {
    fn is_ready(&self, pos: ChunkPos) -> bool {
        if self.when_full {
            self.chunks.is_loaded_full(pos)
        } else {
            self.chunks.is_ready_to_send(pos)
        }
    }

    /// The `level_chunk_with_light` packet of a loaded chunk.
    fn encode(&self, pos: ChunkPos) -> Option<Arc<SharedPacket>> {
        let chunk = self.chunks.chunk(pos)?;
        // Block entities go out with their update tag (`getUpdateTag`): live ones from the
        // level, stored ones of kinds the level does not model with their type only.
        let mut tags: Vec<(soulshale_base::BlockPos, u32, Vec<u8>)> = Vec::new();
        for (bpos, entity) in self.block_entities.in_chunk(pos) {
            let Some(id) = self.chunks.block(bpos) else {
                continue;
            };
            let state = soulshale_data::block::BlockState(id);
            let kind = state.block().info().block_entity;
            if kind == u16::MAX {
                continue;
            }
            let mut nbt = Vec::new();
            // An empty update tag goes out as no tag at all (`BlockEntityInfo.create`).
            match soulshale_game::level::block_entity::update_tag(entity, state) {
                Some(tag) if !tag.is_empty() => {
                    if soulshale_nbt::write::write_network_compound(&tag, &mut nbt).is_err() {
                        nbt = vec![0];
                    }
                }
                _ => nbt.push(0),
            }
            tags.push((bpos, u32::from(kind), nbt));
        }
        for be in &chunk.block_entities {
            if tags.iter().any(|(p, _, _)| *p == be.pos) {
                continue;
            }
            if let Some(kind) = be.kind {
                tags.push((be.pos, u32::from(kind), vec![0]));
            }
        }
        // Anti-Xray: one check per chunk; masked sections are copies.
        let masked = self
            .anti_xray
            .and_then(|anti_xray| anti_xray.mask(self.chunks, pos, &chunk.chunk));
        if let Some(sections) = &masked {
            // Block entities of masked blocks would give them away.
            let min_section = chunk.chunk.min_section();
            tags.retain(|(bpos, _, _)| {
                let index = usize::try_from((bpos.y >> 4).wrapping_sub(min_section)).ok();
                match (
                    index.and_then(|i| sections.get(i)),
                    index.and_then(|i| chunk.chunk.sections().get(i)),
                ) {
                    (Some(sent), Some(real)) => {
                        Arc::ptr_eq(sent, real) || {
                            let (x, y, z) = (
                                (bpos.x & 15) as u32,
                                (bpos.y & 15) as u32,
                                (bpos.z & 15) as u32,
                            );
                            sent.block(x, y, z) == real.block(x, y, z)
                        }
                    }
                    _ => true,
                }
            });
        }
        if self.trim_block_entities {
            crate::oversized_chunks::trim_block_entities(&mut tags, pos);
        }
        let block_entities: Vec<BlockEntityWire<'_>> = tags
            .iter()
            .filter_map(|(bpos, kind, nbt)| {
                Some(BlockEntityWire {
                    packed_xz: (((bpos.x & 15) << 4) | (bpos.z & 15)) as u8,
                    y: i16::try_from(bpos.y).ok()?,
                    type_id: *kind,
                    nbt,
                })
            })
            .collect();
        let mut body = Vec::with_capacity(16 * 1024);
        soulshale_protocol::codec::write_varint(&mut body, LevelChunkWithLight::ID);
        soulshale_chunk::packet::encode_chunk_with_sections(
            &mut body,
            pos.x,
            pos.z,
            &chunk.chunk,
            masked.as_deref().unwrap_or(chunk.chunk.sections()),
            &block_entities,
        );
        Some(Arc::new(SharedPacket::new(body)))
    }
}

/// [`ChunkSource`] over the full chunks of a world.
pub(crate) struct WorldChunkSource<'a> {
    encoder: Encoder<'a>,
    cache: &'a RefCell<FxHashMap<ChunkPos, Arc<SharedPacket>>>,
    stamps: &'a RefCell<FxHashMap<ChunkPos, u64>>,
    /// [`ChunkPackets::encoded`].
    encoded: &'a RefCell<Vec<ChunkPos>>,
    /// [`ChunkPackets::reused`], `None` without recompression.
    reused: Option<&'a RefCell<FxHashSet<ChunkPos>>>,
}

impl ChunkSource for WorldChunkSource<'_> {
    fn is_ready(&self, pos: ChunkPos) -> bool {
        self.encoder.is_ready(pos)
    }

    fn light_stamp(&self, pos: ChunkPos) -> u64 {
        self.stamps.borrow().get(&pos).copied().unwrap_or(0)
    }

    fn chunk_packet(&self, pos: ChunkPos) -> Option<Arc<SharedPacket>> {
        if !self.is_ready(pos) {
            return None;
        }
        if let Some(packet) = self.cache.borrow_mut().get_mut(&pos) {
            match self.reused {
                Some(reused) => hit(pos, packet, Some(&mut reused.borrow_mut())),
                None => hit(pos, packet, None),
            }
            return Some(Arc::clone(packet));
        }
        let packet = self.encoder.encode(pos)?;
        self.cache.borrow_mut().insert(pos, Arc::clone(&packet));
        self.encoded.borrow_mut().push(pos);
        let stamp = self.encoder.chunks.light_stamp(pos);
        if stamp != 0 {
            self.stamps.borrow_mut().insert(pos, stamp);
        }
        Some(packet)
    }
}

/// [`ChunkSource`] over the cached packets only, for the parallel parts of
/// [`ChunkPackets::send`]: the packets of the chunks the players chose are cached by then.
struct Frozen<'a> {
    encoder: Encoder<'a>,
    cache: &'a FxHashMap<ChunkPos, Arc<SharedPacket>>,
    stamps: &'a FxHashMap<ChunkPos, u64>,
}

impl ChunkSource for Frozen<'_> {
    fn is_ready(&self, pos: ChunkPos) -> bool {
        self.encoder.is_ready(pos)
    }

    fn light_stamp(&self, pos: ChunkPos) -> u64 {
        self.stamps.get(&pos).copied().unwrap_or(0)
    }

    fn chunk_packet(&self, pos: ChunkPos) -> Option<Arc<SharedPacket>> {
        if !self.is_ready(pos) {
            return None;
        }
        self.cache.get(&pos).cloned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use soulshale_base::ChunkPos;
    use soulshale_config::RuleSet;
    use soulshale_game::player::PacketSink;
    use soulshale_game::player::chunks::PlayerChunks;
    use soulshale_protocol::SharedPacket;
    use soulshale_world::chunks::ReadyChanges;

    use super::ChunkPackets;
    use crate::compute::{Compute, ComputePool};

    /// Records every packet body it gets, in order.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<Vec<u8>>>);

    impl Recorder {
        fn push(&self, body: &[u8]) -> bool {
            self.0.lock().expect("recorder").push(body.to_vec());
            true
        }
    }

    impl PacketSink for Recorder {
        fn send_body(&self, body: Vec<u8>) -> bool {
            self.push(&body)
        }
        fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool {
            self.push(packet.body())
        }
        fn close(&self) {}
        fn is_closed(&self) -> bool {
            false
        }
        fn latency_ms(&self) -> u32 {
            0
        }
    }

    /// What 40 players with overlapping views get over four ticks of chunk sending.
    fn streams(compute: &Compute) -> Vec<Vec<Vec<u8>>> {
        let chunks = crate::anti_xray::tests::flat_chunks();
        let block_entities = soulshale_game::level::BlockEntities::default();
        let mut packets = ChunkPackets::default();
        let mut rules =
            soulshale_config::WorldRules::for_profile(soulshale_config::Profile::Paper).chunks;
        rules.packet_recompression = 4;
        packets.set_rules(&rules);
        let sinks: Vec<Recorder> = (0..40).map(|_| Recorder::default()).collect();
        let mut players: Vec<PlayerChunks> = (0..40_i32)
            .map(|i| {
                let mut player = PlayerChunks::new(false);
                let center = ChunkPos::new(i % 5 - 2, i / 8 - 2);
                player.update_view(center, 2 + i % 3, &sinks[i as usize]);
                player
            })
            .collect();
        for _ in 0..4 {
            let mut rows: Vec<(&mut PlayerChunks, &dyn PacketSink)> = players
                .iter_mut()
                .zip(&sinks)
                .map(|(player, sink)| (player, sink as &dyn PacketSink))
                .collect();
            packets.send(
                &mut rows,
                &ReadyChanges::default(),
                &chunks,
                &block_entities,
                compute,
            );
            for player in &mut players {
                player.batch_received(5.0);
            }
        }
        sinks
            .into_iter()
            .map(|sink| sink.0.into_inner().expect("recorder"))
            .collect()
    }

    /// The recompression only uses spare capacity: it does not start while a background job
    /// (chunk generation, light) waits in the pool, and a running one stops once one does.
    #[test]
    fn recompression_never_competes_with_queued_jobs() {
        let compute =
            Compute::new(Arc::new(ComputePool::new(1).expect("pool"))).with_phase_threads(1);
        let chunks = crate::anti_xray::tests::flat_chunks();
        let block_entities = soulshale_game::level::BlockEntities::default();
        let mut packets = ChunkPackets::default();
        let mut rules =
            soulshale_config::WorldRules::for_profile(soulshale_config::Profile::Paper).chunks;
        rules.packet_recompression = 4;
        packets.set_rules(&rules);
        let sinks: Vec<Recorder> = (0..2).map(|_| Recorder::default()).collect();
        let mut players: Vec<PlayerChunks> = sinks
            .iter()
            .map(|sink| {
                let mut player = PlayerChunks::new(false);
                player.update_view(ChunkPos::new(0, 0), 2, sink);
                player
            })
            .collect();
        let mut rows: Vec<(&mut PlayerChunks, &dyn PacketSink)> = players
            .iter_mut()
            .zip(&sinks)
            .map(|(player, sink)| (player, sink as &dyn PacketSink))
            .collect();
        packets.send(
            &mut rows,
            &ReadyChanges::default(),
            &chunks,
            &block_entities,
            &compute,
        );
        assert!(
            !packets.reused.borrow().is_empty(),
            "the second player reused packets"
        );

        // The only worker runs a job and another one waits behind it.
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        compute.spawn_background(0, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
        });
        started_rx.recv().expect("worker started");
        compute.spawn_background(0, || {});
        assert_eq!(compute.background_queued(), 1);
        packets.recompress(&compute);
        assert!(
            packets.recompressing.is_none(),
            "started beside a queued job"
        );
        assert!(!packets.reused.borrow().is_empty(), "kept for later");

        release_tx.send(()).expect("release");
        let start = soulshale_platform::time::now();
        while compute.background_queued() > 0 {
            assert!(start.elapsed().as_secs() < 10, "queued job never ran");
            std::thread::yield_now();
        }
        packets.recompress(&compute);
        assert!(packets.recompressing.is_some(), "started on an idle pool");

        // A job that sees queued work stops before the next packet.
        let batch: Vec<_> = packets
            .cache
            .borrow()
            .iter()
            .map(|(pos, packet)| (*pos, Arc::clone(packet)))
            .collect();
        assert!(!batch.is_empty());
        let asked = std::cell::Cell::new(0);
        let done = super::recompress_batch(batch, 4, || {
            asked.set(asked.get() + 1);
            true
        });
        assert!(done.is_empty());
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn parallel_chunk_sending_sends_what_one_thread_sends() {
        let one = streams(&Compute::inline().with_phase_threads(1));
        let pool = ComputePool::new(3).expect("pool");
        let many = streams(&Compute::new(Arc::new(pool)).with_phase_threads(4));
        // Centre, batch start, chunks, batch end: every player got chunks.
        assert!(one.iter().all(|stream| stream.len() > 3));
        assert_eq!(one, many);
    }
}
