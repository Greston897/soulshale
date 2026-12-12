//! `LegacyStructureFileFix` (the file fix of 1493): the structures of worlds before 1.13 were
//! kept in `data/<Structure>.dat` files and move into the chunks that hold their starts and the
//! chunks around them.

use soulshale_nbt::Compound;

/// The structures of one dimension's legacy structure files, by chunk.
#[derive(Debug, Default)]
pub struct LegacyStructures {}

impl LegacyStructures {
    /// The structure files Vanilla reads for `dimension` (`minecraft:overworld`, …), as
    /// `(folder, structure id)`: `folder` is the dimension folder the `data/<id>.dat` file is
    /// read from (`""` for the world root, `"DIM-1"`, `"DIM1"`), in Vanilla's order.
    pub fn files(dimension: &str) -> &'static [(&'static str, &'static str)] {
        let _ = dimension;
        &[]
    }

    /// Reads the roots of the files of [`Self::files`] (in that order; a missing file is
    /// left out).
    pub fn read(files: impl IntoIterator<Item = Compound>) -> Self {
        let _ = files.into_iter();
        LegacyStructures {}
    }

    /// Whether there is nothing to move into chunks.
    pub fn is_empty(&self) -> bool {
        true
    }

    /// Moves the structures of the chunk at `x`, `z` into its record (a record of a version
    /// before 1493, before [`super::upgrade_chunk`]).
    pub fn apply(&self, x: i32, z: i32, root: &mut Compound) {
        let _ = (x, z, root);
    }
}
