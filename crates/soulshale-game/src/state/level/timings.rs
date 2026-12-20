//! The tick time of block entities, scheduled block and fluid ticks, block events and random
//! ticks by kind and chunk, and of the natural spawn attempts by category, taken only while the
//! server measures (`/soulshale lag`, `/soulshale profile`).
//!
//! The tick loops are generic over a [`Timer`]: without a measurement they run with
//! [`Untimed`], whose calls compile to nothing, so the loops cost the same as without timing.

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_platform::time::{Duration, Instant};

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

/// Detailed block timing samples one operation in sixteen to reduce instrumentation cost.
const BLOCK_TIMING_SAMPLE_EVERY: u64 = 16;

/// Sampled estimates of block costs: time and count by kind and chunk.
#[derive(Debug, Default)]
pub struct BlockTimings {
    /// Estimated time and count by kind and chunk from sampled events.
    pub costs: FxHashMap<(BlockCost, ChunkPos), (Duration, u64)>,
    /// Time and count of the natural spawn attempts by category, in
    /// [`Category::ALL`](crate::mob::spawn::Category::ALL) order. In tile mode the attempts
    /// run in parallel: their times are summed over the threads.
    pub spawning: [(Duration, u64); 7],
    sample_counter: u64,
}

/// Times the blocks of a tick loop.
pub(crate) trait Timer {
    /// What a start leaves for [`Timer::record`].
    type Mark: Copy;
    /// A timed block starts.
    fn start(&mut self) -> Self::Mark;
    /// The block at `pos` that started at `mark` ended; `cost` names it (only asked when timed).
    fn record(&mut self, pos: BlockPos, mark: Self::Mark, cost: impl FnOnce() -> BlockCost);
}

/// No measurement runs: nothing is timed.
pub(crate) struct Untimed;

impl Timer for Untimed {
    type Mark = ();

    #[inline]
    fn start(&mut self) {}

    #[inline]
    fn record(&mut self, _: BlockPos, (): (), _: impl FnOnce() -> BlockCost) {}
}

impl Timer for BlockTimings {
    type Mark = Option<Instant>;

    fn start(&mut self) -> Self::Mark {
        let sample = self.sample_counter;
        self.sample_counter = self.sample_counter.wrapping_add(1);
        sample
            .is_multiple_of(BLOCK_TIMING_SAMPLE_EVERY)
            .then(soulshale_platform::time::now)
    }

    fn record(&mut self, pos: BlockPos, mark: Self::Mark, cost: impl FnOnce() -> BlockCost) {
        let Some(mark) = mark else {
            return;
        };
        let spent = mark.elapsed() * u32::try_from(BLOCK_TIMING_SAMPLE_EVERY).expect("sample interval fits u32");
        let slot = self.costs.entry((cost(), pos.chunk())).or_default();
        slot.0 += spent;
        slot.1 += BLOCK_TIMING_SAMPLE_EVERY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_cost_timing_samples_one_in_sixteen_and_scales_count() {
        let mut timings = BlockTimings::default();
        let pos = BlockPos::ZERO;
        for _ in 0..BLOCK_TIMING_SAMPLE_EVERY {
            let mark = timings.start();
            timings.record(pos, mark, || BlockCost::Precipitation);
        }
        assert_eq!(
            timings
                .costs
                .get(&(BlockCost::Precipitation, pos.chunk()))
                .unwrap()
                .1,
            BLOCK_TIMING_SAMPLE_EVERY
        );
    }
}
