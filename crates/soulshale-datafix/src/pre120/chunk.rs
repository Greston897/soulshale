//! Chunk records of 1.12 to 1.19: the steps of the chunk itself (format, heights, biomes,
//! statuses, ticks, structures, light, blending), then its sections, block entities, entities
//! and ticks at their 1.20 places.

use soulshale_nbt::Compound;

use super::{ChunkContext, Fix};
use crate::Ctx;

/// A chunk record (`CHUNK`).
pub(super) fn chunk(root: &mut Compound, context: ChunkContext<'_>, cx: Ctx) -> Fix {
    let _ = (root, context, cx);
    Err(super::Refusal("chunks of 1.12 to 1.19 are not upgraded yet".to_owned()))
}
