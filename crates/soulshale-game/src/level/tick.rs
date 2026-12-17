//! The simulation phases of the world tick (`ServerLevel.tick`): game time, scheduled block and
//! fluid ticks, post-processing of new chunks, random ticks and block events.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use std::collections::VecDeque;

use soulshale_base::random::RandomSource;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_worldgen::behaviour as shared;

use super::tiles::{PHASE_PART, Phases};
use super::timings::{BlockCost, Timer, Untimed};
use super::{BlockEvent, Level, update};
use crate::block::{self, fluid};
use soulshale_data::block::BlockState;

impl Level {
    /// `tickTime`: the game time advances.
    pub fn tick_time(&mut self) {
        self.handling_tick = true;
        self.game_time += 1;
        self.chunks.set_game_time(self.game_time);
        self.entities.game_time = self.game_time;
    }

    /// Sets the game time: all worlds run on the overworld's (`DerivedLevelData`).
    pub fn set_game_time(&mut self, game_time: i64) {
        self.game_time = game_time;
        self.chunks.set_game_time(game_time);
        self.entities.game_time = game_time;
    }

    /// Whether the level has no pending block events, entity loads, explosions, raids or dragon
    /// events waiting for a tick.
    pub fn is_idle(&self) -> bool {
        self.block_events.is_empty()
            && self.pending_entity_loads.is_empty()
            && self.entity_loads_next_tick.is_empty()
            && self.pushed_up_players.is_empty()
            && self.tracking_effects.is_empty()
            && self.pending_blast.is_none()
            && self.custom_explosion.is_none()
            && self.entities.raids.raids.is_empty()
            && !self.entities.raids.dirty
            && !self.output.try_dragon_respawn
            && self.output.dragon_events.is_empty()
    }

    /// `blockTicks.tick(...)` and `fluidTicks.tick(...)`: the scheduled ticks due now, block
    /// ticks first.
    pub fn run_scheduled_ticks(&mut self) {
        match self.timings.take() {
            Some(mut timings) => {
                self.run_scheduled_ticks_with(&mut *timings);
                self.timings = Some(timings);
            }
            None => self.run_scheduled_ticks_with(&mut Untimed),
        }
    }

    fn run_scheduled_ticks_with<T: Timer>(&mut self, timer: &mut T) {
        self.chunks
            .collect_block_ticks(self.settings.max_block_ticks);
        while let Some((pos, kind)) = self.chunks.next_block_tick() {
            // `tickBlock`: only if the block is still there.
            let state = self.block(pos);
            if state.block().0 == kind
                && let Some(tick) = self.behaviours.get(state.block()).tick
            {
                let mark = timer.start();
                tick(self, state, pos);
                timer.record(pos, mark, || BlockCost::BlockTick(kind));
            }
        }
        self.chunks
            .collect_fluid_ticks(self.settings.max_fluid_ticks);
        while let Some((pos, kind)) = self.chunks.next_fluid_tick() {
            // `tickFluid`: only if the fluid is still there.
            let state = self.block(pos);
            let fluid = state.fluid_state();
            if !fluid.is_empty() && fluid.info().fluid == kind {
                let mark = timer.start();
                fluid::tick(self, pos, state, fluid);
                timer.record(pos, mark, || BlockCost::FluidTick(kind));
            }
        }
    }

    /// `LevelChunk.postProcessGeneration` of chunks that became live and whose neighbours are
    /// live: fluids generation left behind tick, other marked blocks update their shape.
    pub fn post_process(&mut self) {
        let mut ready = Vec::new();
        self.chunks.take_post_processing(&mut ready);
        for (_, marks) in ready {
            self.post_process_marks(marks);
        }
    }

    /// Test harnesses (the recorder's settle of a snapshot,
    /// [`Chunks::set_defer_ticking`](soulshale_world::chunks::Chunks::set_defer_ticking)):
    /// `ChunkMap.prepareTickingChunk` of every chunk that waits to start ticking, one after
    /// another by x, then z: its post-processing, then its stored ticks join the queues.
    /// Then the block entity tickers the chunks added meanwhile go in the order of their chunks
    /// ([`Level::set_defer_ticking`]).
    pub fn start_ticking_in_order(&mut self) {
        for pos in self.chunks.ticking_starts() {
            let marks = self.chunks.take_post_processing_of(pos);
            self.post_process_marks(marks);
            self.chunks.start_ticking_chunk(pos);
        }
        self.order_new_tickers();
    }

    fn post_process_marks(&mut self, marks: Vec<BlockPos>) {
        for pos in marks {
            let state = self.block(pos);
            let fluid = state.fluid_state();
            if !fluid.is_empty() {
                fluid::tick(self, pos, state, fluid);
            }
            if block::is_liquid(state) {
                if let Some(tick) = self.behaviours.get(state.block()).tick {
                    tick(self, state, pos);
                }
            } else {
                let new = shared::update_from_neighbour_shapes(self, state, pos);
                if new != state {
                    self.set_block(
                        pos,
                        new,
                        update::INVISIBLE
                            | update::KNOWN_SHAPE
                            | update::SKIP_BLOCK_ENTITY_SIDEEFFECTS,
                    );
                }
            }
        }
    }

    /// `ServerChunkCache.tickChunks` as far as blocks go: random ticks of every chunk in
    /// simulation distance (`ServerLevel.tickChunk`).
    pub fn tick_chunks(&mut self, scratch: &mut Vec<ChunkPos>, phases: &Phases<'_>) {
        let mark = super::timings::BlockTimings::mark(&self.timings);
        let epoch = self.chunks.ticking_epoch();
        if self.random_ticking_cache.0 != epoch {
            let mut cached = std::mem::take(&mut self.random_ticking_cache.1);
            cached.clear();
            self.random_ticking_chunks(&mut cached, phases);
            self.random_ticking_cache = (epoch, cached);
        }
        scratch.clear();
        scratch.extend_from_slice(&self.random_ticking_cache.1);
        super::timings::BlockTimings::record_phase(&mut self.timings, 2, mark);
        self.tick_listed_chunks(scratch);
    }

    /// [`Level::tick_chunks`] over its chunks, already chosen.
    pub(super) fn tick_listed_chunks(&mut self, scratch: &[ChunkPos]) {
        let mark = super::timings::BlockTimings::mark(&self.timings);
        let speed = self.settings.random_tick_speed;
        for (i, &chunk) in scratch.iter().enumerate() {
            if speed > 0 {
                // The chunks ahead start loading into the cache while this one ticks.
                for (ahead, stage) in [(4, 0), (3, 1), (2, 2)] {
                    if let Some(&next) = scratch.get(i + ahead) {
                        self.chunks.prefetch(next, stage);
                    }
                }
            }
            let chunk_mark = super::timings::BlockTimings::mark(&self.timings);
            self.tick_chunk(chunk, speed, scratch.get(i + 1).copied());
            if let (Some(timings), Some(start)) = (&mut self.timings, chunk_mark) {
                let entry = timings.random_chunks.entry(chunk).or_default();
                entry.0 += start.elapsed();
                entry.1 += 1;
            }
        }
        super::timings::BlockTimings::record_phase(&mut self.timings, 3, mark);
    }

    /// The chunks that get random ticks this tick, in Vanilla's order
    /// ([`Chunks::random_ticking_chunks`](soulshale_world::chunks::Chunks::random_ticking_chunks)):
    /// the ticking checks run as a parallel phase.
    fn random_ticking_chunks(&self, out: &mut Vec<ChunkPos>, phases: &Phases<'_>) {
        if phases.threads <= 1 {
            self.chunks.random_ticking_chunks(out);
            return;
        }
        self.chunks.random_ticking_candidates(out);
        if out.len() <= PHASE_PART {
            out.retain(|&c| self.chunks.is_random_ticking(c));
            return;
        }
        let filtered = phases.map(out, PHASE_PART, |part, dst| {
            dst.extend(
                part.iter()
                    .copied()
                    .filter(|&c| self.chunks.is_random_ticking(c)),
            );
        });
        out.clear();
        out.extend(filtered);
    }

    /// `ServerLevel.tickChunk`: precipitation checks and `randomTickSpeed` random ticks per
    /// section that has randomly ticking blocks or fluids. `next` is the chunk that ticks
    /// next: the blocks its random ticks will probably pick start loading into the cache.
    pub(super) fn tick_chunk(&mut self, chunk: ChunkPos, speed: i32, next: Option<ChunkPos>) {
        let min_x = chunk.x * 16;
        let min_z = chunk.z * 16;
        let mark = super::timings::BlockTimings::mark(&self.timings);
        for _ in 0..speed {
            if self.random.next_int_bounded(48) == 0 {
                let pos = self.block_random_pos(min_x, 0, min_z, 15);
                self.tick_precipitation_at(pos);
            }
        }
        super::timings::BlockTimings::record_phase(&mut self.timings, 21, mark);
        if speed <= 0 {
            return;
        }
        let mark = super::timings::BlockTimings::mark(&self.timings);
        self.tick_random_chunk_picks(chunk, speed, next);
        super::timings::BlockTimings::record_phase(&mut self.timings, 22, mark);
    }

    /// The random section picks after precipitation. The surrounding timer includes handlers.
    fn tick_random_chunk_picks(&mut self, chunk: ChunkPos, speed: i32, next: Option<ChunkPos>) {
        let min_x = chunk.x * 16;
        let min_z = chunk.z * 16;
        let mut upcoming = next;
        let min_section = self.min_y >> 4;
        // The section being ticked and the picks it has left. The next randomly ticking
        // section is found when the loop gets there (ticks of lower sections may change it);
        // each pick reads the section in place (`section.getBlockState`) until one ticks, and
        // the chunk is looked up again only after a tick, which may change it.
        let mut next = 0;
        let mut index = 0;
        let mut left = 0;
        loop {
            let mut hit = None;
            let rand_value = &mut self.rand_value;
            let Some(c) = self.chunks.chunk(chunk) else {
                // Not loaded any more: air, nothing ticks; the picks are still drawn.
                let min_y = (min_section + index as i32) * 16;
                for _ in 0..left {
                    random_pos(rand_value, min_x, min_y, min_z, 15);
                }
                break;
            };
            if let Some(after) = upcoming.take()
                && speed <= MAX_PREFETCH_SPEED
                && let Some(there) = self.chunks.chunk(after)
            {
                let mark = super::timings::BlockTimings::mark(&self.timings);
                Self::prefetch_picks(c, there, speed, *rand_value);
                super::timings::BlockTimings::record_phase(&mut self.timings, 23, mark);
            }
            let sections = c.chunk.sections();
            loop {
                if left == 0 {
                    let Some(found) = c.chunk.next_randomly_ticking(next) else {
                        return;
                    };
                    index = found;
                    next = index + 1;
                    left = speed;
                }
                let section = &sections[index];
                let min_y = (min_section + index as i32) * 16;
                while left > 0 {
                    left -= 1;
                    let pos = random_pos(rand_value, min_x, min_y, min_z, 15);
                    let state = BlockState(section.block(
                        (pos.x & 15) as u32,
                        (pos.y & 15) as u32,
                        (pos.z & 15) as u32,
                    ));
                    if state.random_ticks() || state.fluid_state().info().random_ticks {
                        hit = Some((pos, state));
                        break;
                    }
                }
                if hit.is_some() {
                    break;
                }
            }
            if let Some((pos, state)) = hit {
                self.random_tick_state(pos, state);
            }
        }
    }

    /// Prefetch hint for the random ticks of `there` after `here`: the blocks they pick if the
    /// randomly ticking sections of both stay as they are and `there` draws no precipitation
    /// position, or one (each section's picks plus one). Only reads; a wrong guess only costs
    /// the cache lines.
    fn prefetch_picks(
        here: &soulshale_chunk::ProtoChunk,
        there: &soulshale_chunk::ProtoChunk,
        speed: i32,
        mut value: i32,
    ) {
        let Some(first_there) = there.chunk.next_randomly_ticking(0) else {
            return;
        };
        let mut index = 0;
        while let Some(found) = here.chunk.next_randomly_ticking(index) {
            for _ in 0..speed {
                random_pos(&mut value, 0, 0, 0, 0);
            }
            index = found + 1;
        }
        let sections = there.chunk.sections();
        let mut index = first_there;
        while let Some(found) = there.chunk.next_randomly_ticking(index) {
            let section = &sections[found];
            let mut pick = value;
            for _ in 0..=speed {
                let pos = random_pos(&mut pick, 0, 0, 0, 15);
                section.prefetch_block(pos.x as u32, pos.y as u32, pos.z as u32);
            }
            for _ in 0..speed {
                random_pos(&mut value, 0, 0, 0, 0);
            }
            index = found + 1;
        }
    }

    /// The random tick of the block and of the fluid at `pos`, if they tick randomly.
    #[inline]
    pub(super) fn random_tick_at(&mut self, pos: BlockPos) {
        let state = self.block(pos);
        self.random_tick_state(pos, state);
    }

    /// [`Level::random_tick_at`] with the block state at `pos` already read; timed by block
    /// while the server measures.
    #[inline]
    fn random_tick_state(&mut self, pos: BlockPos, state: BlockState) {
        if self.timings.is_some() {
            self.random_tick_timed(pos, state);
        } else {
            self.random_tick_untimed(pos, state);
        }
    }

    #[cold]
    #[inline(never)]
    fn random_tick_timed(&mut self, pos: BlockPos, state: BlockState) {
        let start = soulshale_platform::time::now();
        self.random_tick_untimed(pos, state);
        if let Some(timings) = self.timings.as_mut() {
            timings.record(pos, start, || BlockCost::RandomTick(state.block().0));
        }
    }

    /// `tickPrecipitation` at `pos`; timed while the server measures.
    #[inline]
    pub(super) fn tick_precipitation_at(&mut self, pos: BlockPos) {
        if self.timings.is_none() {
            block::weather::tick_precipitation(self, pos);
            return;
        }
        let start = soulshale_platform::time::now();
        block::weather::tick_precipitation(self, pos);
        if let Some(timings) = self.timings.as_mut() {
            timings.record(pos, start, || BlockCost::Precipitation);
        }
    }

    #[inline]
    fn random_tick_untimed(&mut self, pos: BlockPos, state: BlockState) {
        if state.random_ticks()
            && let Some(random_tick) = self.behaviours.get(state.block()).random_tick
        {
            random_tick(self, state, pos);
        }
        let fluid = state.fluid_state();
        if fluid.info().random_ticks {
            fluid::random_tick(self, pos, fluid);
        }
    }

    /// The block's scheduled tick now (`BlockState.tick`), for plugins.
    pub fn block_tick_now(&mut self, pos: BlockPos) {
        let state = self.block(pos);
        if let Some(tick) = self.behaviours.get(state.block()).tick {
            tick(self, state, pos);
        }
    }

    /// The block's random tick now (`BlockState.randomTick`), for plugins.
    pub fn block_random_tick_now(&mut self, pos: BlockPos) {
        let state = self.block(pos);
        if let Some(random_tick) = self.behaviours.get(state.block()).random_tick {
            random_tick(self, state, pos);
        }
    }

    /// The fluid's scheduled tick now (`FluidState.tick`), for plugins.
    pub fn fluid_tick_now(&mut self, pos: BlockPos) {
        let state = self.block(pos);
        let fluid = state.fluid_state();
        if !fluid.is_empty() {
            fluid::tick(self, pos, state, fluid);
        }
    }

    /// `getBlockRandomPos(x, y, z, mask)`: Vanilla's cheap LCG over `randValue`.
    pub fn block_random_pos(&mut self, x: i32, y: i32, z: i32, mask: i32) -> BlockPos {
        random_pos(&mut self.rand_value, x, y, z, mask)
    }

    /// `runBlockEvents`: every queued block event whose chunk ticks runs (events added meanwhile
    /// too); events in chunks that do not tick wait for a later tick.
    pub fn run_block_events(&mut self) {
        match self.timings.take() {
            Some(mut timings) => {
                self.run_block_events_with(&mut *timings);
                self.timings = Some(timings);
            }
            None => self.run_block_events_with(&mut Untimed),
        }
    }

    fn run_block_events_with<T: Timer>(&mut self, timer: &mut T) {
        let mut queue: VecDeque<BlockEvent> = std::mem::take(&mut self.block_events).into();
        let mut reschedule = Vec::new();
        loop {
            // Events queued by running events run in the same loop.
            queue.extend(self.block_events.drain(..));
            let Some(event) = queue.pop_front() else {
                break;
            };
            // `removeFirst` of the linked set: the event may be queued again from now on.
            self.block_event_set.remove(&event);
            if !self.is_block_ticking(event.pos.chunk()) {
                reschedule.push(event);
                continue;
            }
            let state = self.block(event.pos);
            if state.block() != event.block {
                continue;
            }
            let Some(trigger) = self.behaviours.get(state.block()).trigger_event else {
                continue;
            };
            let mark = timer.start();
            let ran = trigger(self, state, event.pos, event.a, event.b);
            timer.record(event.pos, mark, || BlockCost::BlockEvent(state.block().0));
            if ran {
                self.output.block_events.push(event);
                self.output.order.push(super::EventKind::Block);
            }
        }
        // `blockEvents.addAll(blockEventsToReschedule)`.
        for event in reschedule {
            self.block_event(event.pos, event.block, event.a, event.b);
        }
        self.handling_tick = false;
    }
}

/// Above this `randomTickSpeed`, the picks of the next chunk are not prefetched.
const MAX_PREFETCH_SPEED: i32 = 16;

/// `getBlockRandomPos` over a `randValue`: the level's, or a tile's in tile region mode.
#[inline]
pub(super) fn random_pos(rand_value: &mut i32, x: i32, y: i32, z: i32, mask: i32) -> BlockPos {
    *rand_value = rand_value.wrapping_mul(3).wrapping_add(1_013_904_223);
    let value = *rand_value >> 2;
    BlockPos::new(
        x + (value & mask),
        y + (value >> 16 & mask),
        z + (value >> 8 & mask),
    )
}
