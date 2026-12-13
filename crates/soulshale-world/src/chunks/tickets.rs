//! Chunk tickets, simulation tickets and the level changes they cause.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "view and simulation distances are clamped to 2..32, chunk levels fit u8"
)]

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

impl Chunks {
    /// Adds a ticket: chunks within `33 - level` of `pos` become full, one ring further at
    /// least lit; what is missing is generated (forced chunks: level 31, Vanilla's `ChunkLevel.byStatus(ENTITY_TICKING)`).
    pub fn add_ticket(&mut self, pos: ChunkPos, level: u8) -> TicketId {
        let id = self.insert_ticket(pos, level);
        if self.settings.blocking_tickets && level <= FULL_LEVEL {
            let radius = i32::from(FULL_LEVEL - level);
            self.run_blocking(false, |c| {
                (-radius..=radius).all(|dx| {
                    (-radius..=radius).all(|dz| c.is_full_at(ChunkPos::new(pos.x + dx, pos.z + dz)))
                })
            });
        }
        id
    }

    /// [`Chunks::add_ticket`] that never waits for its chunks, also with
    /// [`ChunkSettings::blocking_tickets`]: a ticket Vanilla adds without a synchronous
    /// `getChunk` (the dragon fight's), whose chunks load with the next run of the chunk
    /// system.
    pub fn add_ticket_deferred(&mut self, pos: ChunkPos, level: u8) -> TicketId {
        self.insert_ticket(pos, level)
    }

    /// Vanilla's `getChunk(x, z, status, true)` on the server thread for every chunk of
    /// `positions` at once: a ticket at the level that asks for `status` (`ChunkLevel.byStatus`)
    /// for each, then waits until they all reached it. Returns the tickets (Vanilla's expire with
    /// the next purge: remove them then) and whether the chunks got there.
    pub fn add_tickets_for_status(
        &mut self,
        positions: &[ChunkPos],
        status: ChunkStatus,
    ) -> (Vec<TicketId>, bool) {
        let level = (0..=MAX_LEVEL)
            .rev()
            .find(|&l| required_status(l).is_some_and(|s| s >= status))
            .unwrap_or(FULL_LEVEL);
        let ids = positions
            .iter()
            .map(|&pos| self.insert_ticket(pos, level))
            .collect();
        let reached = self.run_blocking(true, |c| {
            positions.iter().all(|pos| {
                c.holders
                    .get(pos)
                    .and_then(Holder::status)
                    .is_some_and(|s| s >= status)
            })
        });
        (ids, reached)
    }

    pub(super) fn insert_ticket(&mut self, pos: ChunkPos, level: u8) -> TicketId {
        let id = TicketId(self.next_ticket);
        self.next_ticket += 1;
        self.tickets.insert(id, (pos, level));
        self.levels.add(pos, level, &mut self.level_changes);
        id
    }

    /// Removes a ticket.
    pub fn remove_ticket(&mut self, id: TicketId) {
        if let Some((pos, level)) = self.tickets.remove(&id) {
            self.levels.remove(pos, level, &mut self.level_changes);
        }
    }

    /// Moves a ticket to `pos` (a player changing chunk): only the chunks whose level changes
    /// are touched.
    pub fn move_ticket(&mut self, id: TicketId, pos: ChunkPos) {
        if let Some((from, level)) = self.tickets.get_mut(&id) {
            self.levels
                .shift(*from, pos, *level, &mut self.level_changes);
            *from = pos;
        }
    }

    /// The ticket level of a player's load ticket at its centre chunk: Vanilla's
    /// `PlayerTicketTracker` puts a `PLAYER_LOADING` ticket at entity-ticking level (31) on
    /// every chunk within the view distance, so chunks one further block tick (and are spawn
    /// candidates) and two further are full.
    pub fn player_ticket_level(&self) -> u8 {
        ENTITY_TICKING_LEVEL.saturating_sub(self.settings.view_distance as u8)
    }

    /// The ticket level of a chunk (above [`MAX_TICKET_LEVEL`]: no ticket reaches it).
    pub fn level(&self, pos: ChunkPos) -> u8 {
        self.levels.level(pos)
    }

    /// Adds a simulation ticket: chunks within `31 - level` of `pos` tick entities and random
    /// ticks, one chunk further block ticks.
    pub fn add_simulation_ticket(&mut self, pos: ChunkPos, level: u8) -> TicketId {
        let id = TicketId(self.next_ticket);
        self.next_ticket += 1;
        self.simulation_tickets.insert(id, (pos, level));
        self.simulation.add_ticket(pos, level);
        self.simulation.run_updates();
        id
    }

    /// Removes a simulation ticket.
    pub fn remove_simulation_ticket(&mut self, id: TicketId) {
        if let Some((pos, level)) = self.simulation_tickets.remove(&id) {
            self.simulation.remove_ticket(pos, level);
            self.simulation.run_updates();
        }
    }

    /// Moves a simulation ticket to `pos`: like a player changing chunks in Vanilla
    /// (`ChunkMap.move`), the old ticket goes, the new one comes, then the levels update.
    pub fn move_simulation_ticket(&mut self, id: TicketId, pos: ChunkPos) {
        if let Some((from, level)) = self.simulation_tickets.get_mut(&id) {
            if *from == pos {
                return;
            }
            self.simulation.remove_ticket(*from, *level);
            self.simulation.add_ticket(pos, *level);
            self.simulation.run_updates();
            *from = pos;
        }
    }

    /// The simulation ticket level that lets a player's surroundings tick
    /// (`DistanceManager.getPlayerTicketLevel`).
    pub fn player_simulation_level(&self) -> u8 {
        (i32::from(ENTITY_TICKING_LEVEL) - self.settings.simulation_distance).max(0) as u8
    }

    /// Whether a chunk is full and loaded to block ticking (Vanilla's ticking chunk: its
    /// ticking future completes once the 3 × 3 chunks around it are full; `getTickingChunk`).
    /// The holder level counts, not the simulation distance.
    pub fn is_ticking_chunk(&self, pos: ChunkPos) -> bool {
        self.holders
            .get(&pos)
            .is_some_and(|h| h.level <= BLOCK_TICKING_LEVEL && h.is_full())
            && neighbours_full(&self.holders, pos)
    }

    /// Whether scheduled ticks run in a chunk (`isPositionTickingWithEntitiesLoaded`).
    pub fn is_block_ticking(&self, pos: ChunkPos) -> bool {
        tick_check(&self.holders, &self.simulation, pos)
    }

    /// The ticket level of a chunk's holder (`ChunkHolder.getTicketLevel`), `None` without a
    /// holder. `LevelChunk.getFullStatus` follows it.
    pub fn holder_level(&self, pos: ChunkPos) -> Option<u8> {
        self.holders.get(&pos).map(|h| h.level)
    }

    /// Whether the stored entities of a chunk are live (`areEntitiesLoaded`).
    pub fn entities_loaded(&self, pos: ChunkPos) -> bool {
        self.holders.get(&pos).is_some_and(|h| h.entities_loaded)
    }

    /// Marks the stored entities of a loaded chunk live or not (`ChunkLoadStatus`).
    pub fn set_entities_loaded(&mut self, pos: ChunkPos, loaded: bool) {
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.entities_loaded = loaded;
        }
    }

    /// The chunks that get random ticks this tick (`forEachBlockTickingChunk`: entity ticking
    /// by simulation level and a ticking chunk), in Vanilla's order.
    pub fn random_ticking_chunks(&self, out: &mut Vec<ChunkPos>) {
        out.extend(
            self.simulation
                .iter()
                .filter(|&(pos, level)| level <= ENTITY_TICKING_LEVEL && self.is_ticking_chunk(pos))
                .map(|(pos, _)| pos),
        );
    }

    /// The chunks [`Self::random_ticking_chunks`] chooses from, by simulation level only;
    /// [`Self::is_random_ticking`] is the rest of its check. For phases that check the chunks
    /// on several threads (tile region mode).
    pub fn random_ticking_candidates(&self, out: &mut Vec<ChunkPos>) {
        out.extend(
            self.simulation
                .iter()
                .filter(|&(_, level)| level <= ENTITY_TICKING_LEVEL)
                .map(|(pos, _)| pos),
        );
    }

    /// Whether a chunk of [`Self::random_ticking_candidates`] ticks randomly.
    pub fn is_random_ticking(&self, pos: ChunkPos) -> bool {
        self.is_ticking_chunk(pos)
    }

    pub(super) fn apply_level_changes(&mut self) {
        // Moving a generation ticket reports more changes; apply them too.
        while !self.level_changes.is_empty() {
            let mut changes = std::mem::take(&mut self.level_changes);
            self.keep_read_chunks(&changes);
            for change in &changes {
                self.apply_level_change(change.pos);
            }
            changes.clear();
            if self.level_changes.is_empty() {
                self.level_changes = changes;
            }
        }
    }

    /// Vanilla's reads of accessible chunks (`ServerChunkCache.getChunk(x, z, FULL, true)`)
    /// reset an `unknown` ticket at full level on every chunk they touch (#432). The ticket
    /// changes no level while the chunk's other tickets keep it at most full, so reads only
    /// stamp their chunks ([`Holders::stamp`]) and the ticket is made here, once a chunk read
    /// in the last two purges would leave full level without it.
    pub(super) fn keep_read_chunks(&mut self, changes: &[LevelChange]) {
        for change in changes {
            // The level can only leave full level through a source that leaves it.
            if change.old > FULL_LEVEL || change.new <= FULL_LEVEL {
                continue;
            }
            let pos = change.pos;
            let Some(read) = self
                .holders
                .get(&pos)
                .filter(|h| h.level <= FULL_LEVEL)
                .and_then(|h| self.holders.recent_read(h))
            else {
                continue;
            };
            // An existing ticket (also one made for an earlier change) keeps it at full level.
            if self.levels.level(pos).min(self.generation.level(pos)) <= FULL_LEVEL {
                continue;
            }
            let id = self.insert_ticket(pos, FULL_LEVEL);
            self.unknown.insert(pos, (id, AtomicBool::new(read)));
            if !read {
                *self.unread.get_mut() += 1;
            }
        }
    }

    /// Brings a chunk's holder to its current level (the lower of ticket and generation level).
    pub(super) fn apply_level_change(&mut self, pos: ChunkPos) {
        let ticket = self.levels.level(pos);
        if self.generation_tickets.contains_key(&pos) {
            // The pyramid of a chunk being generated follows its ticket level.
            self.set_generation_ticket(pos, generation_ticket_level(ticket));
        }
        let new = ticket.min(self.generation.level(pos));
        let old = self
            .holders
            .get(&pos)
            .map_or(levels::UNLOADED, |holder| holder.level);
        if old == new {
            return;
        }
        self.ticking_changed = true;
        if visibility_of_level(old) != visibility_of_level(new) {
            self.visibility_check.push(pos);
        }
        if new <= MAX_LEVEL {
            // Chunks only the generation pyramid reaches are added once a step needs them.
            if ticket > MAX_TICKET_LEVEL && !self.holders.contains_key(&pos) {
                return;
            }
            let visibility = &self.visibility;
            let holder = self.holders.map_mut().entry(pos).or_insert_with(|| Holder {
                accessible: visibility.contains_key(&pos),
                ..Holder::default()
            });
            if holder.queued {
                let job = !holder.queued_inline;
                let reach = holder.queued_reach;
                let (level, rank, urgent) = (holder.level, holder.rank, holder.urgent);
                self.check
                    .remove(&(job, urgency(level, reach, urgent), level, rank, pos));
                self.check
                    .insert((job, urgency(new, reach, urgent), new, rank, pos));
            }
            // A step beyond what the chunk needs now is skipped if it did not start (#798).
            if let Some(unneeded) = &holder.unneeded {
                let beyond = holder.planned > required_status(new);
                unneeded.store(beyond, Ordering::Relaxed);
            }
            holder.level = new;
            holder.unload_at = None;
            self.unload_candidates.remove(&pos);
            // Only a new required status gives the chunk work: a full chunk moving
            // closer to a player (level 25 to 24) needs no check.
            if new < old && required_status(new) != required_status(old) {
                self.enqueue(pos);
            } else if new > old
                && required_status(new) != required_status(old)
                && self.settings.vanilla_feature_order
            {
                // Chunks waiting to decorate after it may not have to any more.
                self.wake(pos);
            }
        } else if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            if holder.queued {
                let job = !holder.queued_inline;
                let reach = holder.queued_reach;
                let (level, rank, urgent) = (holder.level, holder.rank, holder.urgent);
                self.check
                    .remove(&(job, urgency(level, reach, urgent), level, rank, pos));
                holder.queued = false;
            }
            // A generation step nobody needs any more is skipped if it did not start.
            if let Some(unneeded) = &holder.unneeded {
                unneeded.store(true, Ordering::Relaxed);
            }
            holder.level = new;
            // At least one tick later: the game writes back what the chunk holds first.
            holder.unload_at = Some(self.tick + self.settings.unload_delay.max(1));
            self.unload_candidates.insert(pos);
            // A queued load nobody needs any more is dropped before IO and decoding.
            if holder.chunk.is_none()
                && let Some(token) = holder.loading
            {
                self.slots.store.cancel(token);
            }
            if self.settings.vanilla_feature_order {
                self.wake(pos);
            }
        }
    }

    /// Places, moves or (`None`) removes the generation ticket of a chunk.
    pub(super) fn set_generation_ticket(&mut self, pos: ChunkPos, level: Option<u8>) {
        let current = self.generation_tickets.get(&pos).copied();
        if current == level {
            return;
        }
        if let Some(current) = current {
            self.generation
                .remove(pos, current, &mut self.level_changes);
            self.generation_tickets.remove(&pos);
        }
        if let Some(level) = level {
            self.generation.add(pos, level, &mut self.level_changes);
            self.generation_tickets.insert(pos, level);
        }
    }

    pub(super) fn enqueue(&mut self, pos: ChunkPos) {
        let rank = self.rank(pos);
        let urgent = self.is_urgent(pos);
        if let Some(holder) = self.holders.map_mut().get_mut(&pos)
            && !holder.queued
            && holder.level <= MAX_LEVEL
        {
            holder.queued = true;
            holder.rank = rank;
            holder.urgent = urgent;
            holder.queued_inline = holder.inline_next();
            holder.queued_reach = holder.next_reach();
            self.check.insert((
                !holder.queued_inline,
                urgency(holder.level, holder.queued_reach, urgent),
                holder.level,
                rank,
                pos,
            ));
        }
    }

    /// Re-checks the chunks parked on `pos`.
    pub(super) fn wake(&mut self, pos: ChunkPos) {
        if let Some(waiters) = self.waiters.remove(&pos) {
            for waiter in waiters {
                self.enqueue(waiter);
            }
        }
        self.enqueue(pos);
    }

    // --- Synchronous loads ---------------------------------------------------------------
}
