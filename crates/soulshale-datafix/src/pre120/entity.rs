//! Entities and player data of 1.12 to 1.19 and their nested items, passengers and block states.

use soulshale_nbt::{Compound, Tag};

use crate::Ctx;

/// An entity with its passengers (`ENTITY_TREE`).
pub(super) fn entity_tree(tag: &mut Tag, cx: Ctx) {
    let _ = (tag, cx);
}

/// A player (`PLAYER`): the entity fields, inventories and shoulder entities.
pub(super) fn player(root: &mut Compound, cx: Ctx) {
    let _ = (root, cx);
}
