//! The typed tags of the data packs ([`soulshale_item::tags`]) and their lookups in the game
//! data.

pub use soulshale_item::tags::*;

use soulshale_data::entity::EntityTypeId;
use soulshale_data::tags::{BlockTag, EntityTypeTag, ItemTag};

/// Whether entity type `kind` is in `tag` of the game data `data`; `None` without data packs.
#[inline]
pub fn entity_known(
    data: Option<&crate::player::play::GameData>,
    kind: EntityTypeId,
    tag: EntityTypeTag,
) -> Option<bool> {
    data?.tags.entity_known(kind, tag)
}

/// Whether block `block` is in `tag` of the game data `data`; `None` without data packs.
#[inline]
pub fn block_known(
    data: Option<&crate::player::play::GameData>,
    block: u16,
    tag: BlockTag,
) -> Option<bool> {
    data?.tags.block_known(block, tag)
}

/// Whether item `item` is in `tag` of the game data `data`; `None` without data packs.
#[inline]
pub fn item_known(
    data: Option<&crate::player::play::GameData>,
    item: u16,
    tag: ItemTag,
) -> Option<bool> {
    data?.tags.item_known(item, tag)
}
