//! The tick time of block entities, scheduled block and fluid ticks, block events and random
//! ticks by kind and chunk, and of the natural spawn attempts by category, taken only while the
//! server measures (`/soulshale lag`, `/soulshale profile`).
//!
//! The tick loops are generic over a [`Timer`]: without a measurement they run with
//! [`Untimed`], whose calls compile to nothing, so the loops cost the same as without timing.

use soulshale_platform::time::{Duration, Instant};

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockPos, ChunkPos};

/// What a timed block cost belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockCost {
    /// A block entity's tick (hoppers, furnaces, spawners), by `minecraft:block_entity_type`
    /// id.
    BlockEntity(u16),
    /// A scheduled block tick (repeaters, observers, command blocks), by block id.
    BlockTick(u16),
    /// A scheduled fluid tick, by `minecraft:fluid` id.
    FluidTick(u16),
    /// A block event (pistons, note blocks, chests), by block id.
    BlockEvent(u16),
    /// The random tick of a block and its fluid (crops, grass, leaves, lava), by block id.
    RandomTick(u16),
    /// The precipitation check of a chunk's random ticks (snow, ice, cauldrons).
    Precipitation,
}

/// The measured block costs: time and count by kind and chunk.
#[derive(Debug, Default)]
pub struct BlockTimings {
    /// Time and count by kind and chunk.
    pub costs: FxHashMap<(BlockCost, ChunkPos), (Duration, u64)>,
    /// Time and count of the natural spawn attempts by category, in
    /// [`Category::ALL`](crate::mob::spawn::Category::ALL) order. In tile mode the attempts
    /// run in parallel: their times are summed over the threads.
    pub spawning: [(Duration, u64); 7],
    /// Selected phase wall-clock operations; indices and labels are in `PHASE_DETAILS`.
    pub phase_details: [(Duration, u64); PHASE_DETAILS.len()],
    /// Site is the end of an inclusive measured scope, not a sampled hot instruction.
    pub phase_sites: FxHashMap<(usize, &'static str, u32), (Duration, u64)>,
    /// Inclusive serial random-tick chunk loop times, by chunk.
    pub random_chunks: FxHashMap<ChunkPos, (Duration, u64)>,
}

/// Select phase details. Each row describes exactly the enclosed call, including nested work.
pub const PHASE_DETAILS: [&str; 30] = [
    "serial spawn: build mob counts and caps",
    "serial spawn: collect and prepare spawning chunks",
    "random ticks: select/copy chunk candidates (serial or tiled)",
    "serial random ticks: tick selected chunks (includes handlers)",
    "tiled random ticks: propose picks (wall, includes worker wait)",
    "tiled random ticks: apply picks (includes handlers)",
    "tiled spawn: prepare counts, caps and jobs",
    "tiled spawn: propose spawns (wall, includes worker wait)",
    "tiled spawn: apply spawns and tick chunks",
    "chunk system: update player tickets",
    "chunk system: pregen and chunk runtime (includes plugin hooks)",
    "chunk system: post-process",
    "chunk system: block update queue",
    "chunk system: custom/special spawning",
    "entities: tracking and pairing",
    "entities: entity walk including mobs and deferred paths",
    "entities: dimension travel",
    "entities: entity manager and chunk visibility changes",
    "block entities: ticking (includes handler timings)",
    "player ticks: inside-block effects",
    "player ticks: survival tick",
    "serial random ticks: precipitation rolls and checks (inside selected chunks)",
    "serial random ticks: section picks and handlers (inside selected chunks)",
    "serial random ticks: speculative pick prefetch (inside section picks)",
    "serial spawn: load candidate chunk list",
    "serial spawn: prepare reach memo",
    "serial spawn: evaluate candidate chunks (wall, includes worker wait)",
    "serial spawn: sort, shuffle and transfer selected chunks",
    "serial spawn: update player reach index",
    "serial spawn: filter candidates when no category is due (wall, includes worker wait)",
];

impl BlockTimings {
    /// Starts a phase detail only if timings are enabled.
    #[inline]
    pub fn mark(timings: &Option<Box<Self>>) -> Option<Instant> {
        timings.is_some().then(soulshale_platform::time::now)
    }

    /// Adds one wall-clock sample for a selected phase detail.
    #[inline]
    #[track_caller]
    pub fn record_phase(timings: &mut Option<Box<Self>>, index: usize, start: Option<Instant>) {
        if let (Some(timings), Some(start)) = (timings.as_mut(), start)
            && let Some(slot) = timings.phase_details.get_mut(index)
        {
            let elapsed = start.elapsed();
            slot.0 += elapsed;
            slot.1 += 1;
            let at = std::panic::Location::caller();
            let site = timings
                .phase_sites
                .entry((index, at.file(), at.line()))
                .or_default();
            site.0 += elapsed;
            site.1 += 1;
        }
    }
}

/// Times the blocks of a tick loop.
pub(crate) trait Timer {
    /// What a start leaves for [`Timer::record`].
    type Mark: Copy;
    /// A timed block starts.
    fn start(&self) -> Self::Mark;
    /// The block at `pos` that started at `mark` ended; `cost` names it (only asked when timed).
    fn record(&mut self, pos: BlockPos, mark: Self::Mark, cost: impl FnOnce() -> BlockCost);
}

/// No measurement runs: nothing is timed.
pub(crate) struct Untimed;

impl Timer for Untimed {
    type Mark = ();

    #[inline]
    fn start(&self) {}

    #[inline]
    fn record(&mut self, _: BlockPos, (): (), _: impl FnOnce() -> BlockCost) {}
}

impl Timer for BlockTimings {
    type Mark = Instant;

    fn start(&self) -> Instant {
        soulshale_platform::time::now()
    }

    fn record(&mut self, pos: BlockPos, mark: Instant, cost: impl FnOnce() -> BlockCost) {
        let spent = mark.elapsed();
        let slot = self.costs.entry((cost(), pos.chunk())).or_default();
        slot.0 += spent;
        slot.1 += 1;
    }
}

#[cfg(test)]
mod site_tests {
    use super::*;

    #[test]
    fn records_phase_call_sites_only_when_enabled() {
        let mut off = None;
        let mark = BlockTimings::mark(&off);
        BlockTimings::record_phase(&mut off, 24, mark);
        assert!(off.is_none());
        let mut timings = Some(Box::<BlockTimings>::default());
        for _ in 0..2 {
            let mark = BlockTimings::mark(&timings);
            BlockTimings::record_phase(&mut timings, 24, mark);
        }
        let timings = timings.unwrap();
        assert_eq!(timings.phase_details[24].1, 2);
        assert_eq!(timings.phase_sites.len(), 1);
        let ((index, file, line), (_, calls)) = timings.phase_sites.iter().next().unwrap();
        assert_eq!((*index, *calls), (24, 2));
        assert!(file.ends_with("level/timings.rs"));
        assert!(*line > 0);
    }
}
