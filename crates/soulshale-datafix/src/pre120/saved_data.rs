//! Saved data of 1.12 to 1.19 (`data/*.dat`).

use soulshale_nbt::Compound;

use crate::Ctx;

/// A saved data file's root (`SAVED_DATA_*` by `id`).
pub(super) fn saved_data(id: &str, root: &mut Compound, cx: Ctx) {
    let _ = (id, root, cx);
}
