//! Block entity type lookup shared by maps and block behaviour.

use soulshale_base::Direction;
use soulshale_block as shared;
use soulshale_data::block::BlockId;
use soulshale_data::block::{BlockState, flags};

/// Whether a block has a `BannerBlockEntity`.
pub fn is_banner(block: BlockId) -> bool {
    block_entity_type(block) == "minecraft:banner"
}

/// The `minecraft:block_entity_type` name of a block (empty without one).
pub fn block_entity_type(block: BlockId) -> &'static str {
    let id = block.info().block_entity;
    if id == u16::MAX {
        return "";
    }
    soulshale_data::registry::BLOCK_ENTITY_TYPE
        .name(id)
        .unwrap_or_default()
}

/// `state.canBeReplaced()`.
pub fn can_be_replaced(state: BlockState) -> bool {
    state.has(flags::REPLACEABLE)
}

/// `state.isSolid()`.
pub fn is_solid(state: BlockState) -> bool {
    state.has(flags::SOLID)
}

/// `state.isFaceSturdy(level, pos, direction)` (full support).
pub fn is_face_sturdy(state: BlockState, direction: Direction) -> bool {
    shared::is_face_sturdy(state, direction, shared::SupportType::Full)
}
