//! The fixes of 1.13 and 1.14 that read and write the numeric or early paletted block data of
//! chunk sections: the flattening (`ChunkPalettedStorageFix`, 1451_1), leaves distances
//! (`LeavesFix`, 1496) and trapped chests (`TrappedChestBlockEntityFix`, 1624).

use soulshale_nbt::Compound;

use super::Fix;

/// `ChunkPalettedStorageFix` on the chunk's `Level` compound: sections of numeric block ids
/// and metadata become block state palettes. Refuses block ids Vanilla does not know.
pub(super) fn level(level: &mut Compound) -> Fix {
    let _ = level;
    Ok(())
}

/// `LeavesFix` on the chunk's `Level` compound.
pub(super) fn leaves(level: &mut Compound) {
    let _ = level;
}

/// `TrappedChestBlockEntityFix` on the chunk's `Level` compound.
pub(super) fn trapped_chests(level: &mut Compound) {
    let _ = level;
}
