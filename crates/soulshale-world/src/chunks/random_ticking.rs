//! Ticking checks of a tile's chunks in one pass ([`Chunks::random_ticking_of`],
//! [`Chunks::block_ticking_of`]): every holder is looked up once, not once per neighbour.

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::ProtoChunk;

use super::{BLOCK_TICKING_LEVEL, Chunks, Holder};

impl Chunks {
    /// The chunks of `chunks` that tick randomly ([`Self::is_random_ticking`]), in their
    /// order, each with its full chunk ([`Self::chunk`]). For chunks close to each other (one
    /// tile): every holder is looked up once, not once per neighbour.
    pub fn random_ticking_of<'a>(
        &'a self,
        chunks: &[ChunkPos],
        out: &mut Vec<(ChunkPos, Option<&'a Arc<ProtoChunk>>)>,
    ) {
        self.ticking_of(
            chunks,
            |_, h| h.level <= BLOCK_TICKING_LEVEL,
            |pos, h| out.push((pos, h.chunk.as_ref())),
        );
    }

    /// The chunks of `chunks` where scheduled ticks run ([`Self::is_block_ticking`]), in their
    /// order. For chunks close to each other (one tile), like [`Self::random_ticking_of`].
    pub fn block_ticking_of(&self, chunks: &[ChunkPos], out: &mut Vec<ChunkPos>) {
        self.ticking_of(
            chunks,
            |pos, h| {
                h.entities_loaded
                    && h.level <= BLOCK_TICKING_LEVEL
                    && self.simulation.level(pos) <= BLOCK_TICKING_LEVEL
            },
            |pos, _| out.push(pos),
        );
    }

    /// Calls `keep` for the chunks of `chunks`, in their order, that are full, pass `own` and
    /// whose eight neighbours are full.
    fn ticking_of<'a>(
        &'a self,
        chunks: &[ChunkPos],
        own: impl Fn(ChunkPos, &Holder) -> bool,
        mut keep: impl FnMut(ChunkPos, &'a Holder),
    ) {
        let (Some(min_x), Some(max_x)) = (
            chunks.iter().map(|c| c.x).min(),
            chunks.iter().map(|c| c.x).max(),
        ) else {
            return;
        };
        let min_z = chunks.iter().map(|c| c.z).min().unwrap_or(0);
        let max_z = chunks.iter().map(|c| c.z).max().unwrap_or(0);
        let is_full = |pos: ChunkPos| self.holders.contains_key(&pos);
        // The box around the chunks and their neighbours; fullness per cell: 0 not looked up
        // yet, 1 full, 2 not full.
        let width = usize::try_from(i64::from(max_x) - i64::from(min_x) + 3).unwrap_or(usize::MAX);
        let depth = usize::try_from(i64::from(max_z) - i64::from(min_z) + 3).unwrap_or(usize::MAX);
        let mut full = if width.saturating_mul(depth) > 1 << 16 {
            Vec::new()
        } else {
            vec![0u8; width * depth]
        };
        let cell = |pos: ChunkPos| {
            usize::try_from(pos.z - min_z + 1).unwrap_or(0) * width
                + usize::try_from(pos.x - min_x + 1).unwrap_or(0)
        };
        for &pos in chunks {
            let Some(holder) = self.holders.get(&pos) else {
                continue;
            };
            if let Some(slot) = full.get_mut(cell(pos)) {
                *slot = 1;
            }
            if !own(pos, holder) {
                continue;
            }
            let neighbours_full = (-1..=1).all(|dz| {
                (-1..=1).all(|dx| {
                    let next = ChunkPos::new(pos.x + dx, pos.z + dz);
                    let Some(slot) = full.get_mut(cell(next)) else {
                        // A box too large for the cells: look every neighbour up.
                        return is_full(next);
                    };
                    if *slot == 0 {
                        *slot = if is_full(next) { 1 } else { 2 };
                    }
                    *slot == 1
                })
            });
            if neighbours_full {
                keep(pos, holder);
            }
        }
    }
}
