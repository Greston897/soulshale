//! Block states and block names of 1.12 to 1.19.

use soulshale_nbt::Compound;

use crate::Ctx;

/// A block state (`BLOCK_STATE`, `{Name, Properties}`).
pub(super) fn block_state(c: &mut Compound, cx: Ctx) {
    let _ = (c, cx);
}

/// A block name (`BLOCK_NAME`, e.g. of a block tick or a `FallingBlock` name).
pub(super) fn block_name(name: &mut String, cx: Ctx) {
    let _ = (name, cx);
}
