//! Item stacks of 1.12 to 1.19 (`{id, Count, Damage, tag}`) and their nested block entities,
//! entities and items.

use soulshale_nbt::Tag;

use crate::Ctx;

/// An item stack value (`ITEM_STACK`).
pub(super) fn item(tag: &mut Tag, cx: Ctx) {
    let _ = (tag, cx);
}
