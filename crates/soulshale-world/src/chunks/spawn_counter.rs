//! The natural spawn counter of the live chunks (`DistanceManager`'s
//! `naturalSpawnChunkCounter`): which chunks are close enough to a player for spawning.

use soulshale_base::ChunkPos;

use super::{Chunks, SPAWN_COUNTER_SOURCE};

impl Chunks {
    /// `DistanceManager.addPlayer` for the natural spawn counter: a player's chunk (its
    /// `lastSectionPos`) counts. The levels update when the counter is read.
    pub fn add_spawn_player(&mut self, pos: ChunkPos) {
        self.spawn_counter.add_ticket(pos, SPAWN_COUNTER_SOURCE);
        self.spawn_cache_dirty = true;
    }

    /// `DistanceManager.removePlayer` for the natural spawn counter.
    pub fn remove_spawn_player(&mut self, pos: ChunkPos) {
        self.spawn_counter.remove_ticket(pos, SPAWN_COUNTER_SOURCE);
        self.spawn_cache_dirty = true;
    }

    /// `DistanceManager.hasPlayersNearby`: `Some(true)` within 5 chunks of a counted player's
    /// chunk (`NaturalSpawner.INSCRIBED_SQUARE_SPAWN_DISTANCE_CHUNK`), `Some(false)` beyond 8,
    /// `None` (`TriState.DEFAULT`) between.
    pub fn has_players_nearby(&mut self, pos: ChunkPos) -> Option<bool> {
        self.spawn_counter.run_updates();
        let distance = self
            .spawn_counter
            .level(pos)
            .saturating_sub(SPAWN_COUNTER_SOURCE);
        if distance <= 5 {
            Some(true)
        } else if distance > 8 {
            Some(false)
        } else {
            None
        }
    }

    fn refresh_spawn_cache(&mut self) {
        if !self.spawn_cache_dirty {
            return;
        }
        self.spawn_counter.run_updates();
        self.spawn_cache.clear();
        self.spawn_cache
            .extend(self.spawn_counter.iter().map(|(pos, _)| pos));
        self.spawn_cache_dirty = false;
    }

    /// `DistanceManager.getNaturalSpawnChunkCount`: the chunks within 8 of a counted player's
    /// chunk.
    pub fn spawn_chunk_count(&mut self) -> usize {
        self.refresh_spawn_cache();
        self.spawn_cache.len()
    }

    /// `DistanceManager.getSpawnCandidateChunks`: the chunks within 8 of a player's chunk, in
    /// the order of Vanilla's map (`Util.shuffle` of the spawning chunks starts from it).
    pub fn spawn_candidates(&mut self, out: &mut Vec<ChunkPos>) {
        self.refresh_spawn_cache();
        out.extend_from_slice(&self.spawn_cache);
    }
}
