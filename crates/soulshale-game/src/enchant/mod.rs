//! Enchantments: the definitions and effects ([`soulshale_gamedata::enchant`]) and their
//! application to entities and the level.

pub use soulshale_gamedata::enchant::*;

pub(crate) mod location;
#[allow(
    hidden_glob_reexports,
    reason = "extends the data crate's `world` module; callers use the re-exports below"
)]
pub(crate) mod world;

pub use world::apply as world_apply;
