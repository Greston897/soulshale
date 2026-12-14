//! A player's air supply beyond its tick: Respiration, and the maximum a plugin set.

use soulshale_nbt::{Compound, Tag};

use crate::player::PlayerData;
use crate::plugin_state::entity::MAX_AIR_KEY;
use soulshale_base::random::RandomSource;

/// `LivingEntity.decreaseAirSupply`: with `OXYGEN_BONUS` (Respiration) a tick may keep the air,
/// drawing from the player's random.
pub(super) fn decrease(
    data: Option<&soulshale_gamedata::GameData>,
    player: &mut PlayerData,
    air: i32,
) -> i32 {
    let bonus = crate::player::play::equipment_attribute(
        data,
        &player.inventory,
        "minecraft:oxygen_bonus",
        0.0,
    );
    if bonus > 0.0 && player.survival.random.next_double() >= 1.0 / (bonus + 1.0) {
        air
    } else {
        air - 1
    }
}

/// The maximum air a plugin set, as Paper saves it (`Bukkit.MaxAirSupply`).
pub(super) fn load_max(data: &Compound) -> Option<i32> {
    match data.get(MAX_AIR_KEY) {
        Some(Tag::Int(v)) if *v != super::MAX_AIR => Some(*v),
        _ => None,
    }
}

/// Saves the maximum air a plugin set as Paper does: only one other than the default.
pub(super) fn save_max(max: Option<i32>, out: &mut Compound) {
    match max {
        Some(v) if v != super::MAX_AIR => out.insert(MAX_AIR_KEY, Tag::Int(v)),
        _ => {
            out.remove(MAX_AIR_KEY);
        }
    }
}
