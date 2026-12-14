//! Status effects (Vanilla `MobEffect`, `MobEffectInstance`, `LivingEntity.activeEffects`) of
//! players and mobs, potions (`Potion`, `PotionContents`) and the attribute modifiers effects
//! add (`AttributeMap`).
//!
//! - [`MobEffect`] and [`info`]: the 40 effects of 26.3 with their category, colour, particle
//!   and attribute modifier templates.
//! - [`EffectInstance`]: duration, amplifier, flags and the chain of hidden effects
//!   (`MobEffectInstance.update`).
//! - [`ActiveEffects`]: the effects of one living entity: adding with Vanilla's merge rules,
//!   the per-tick effect behaviour through an [`EffectHost`], removal, the synched particles
//!   and the packets for the entity's own client.
//! - [`attribute`]: attribute values with modifiers ([`soulshale_item::effect::attribute`]).
//! - [`potion`]: the potion registry and the `potion_contents` / `suspicious_stew_effects`
//!   components.
//! - [`consume`]: what consuming an item does to the effects (food, potions, milk, honey).

pub(crate) mod active;
pub mod attribute_map;
pub(crate) mod cloud;
pub(crate) mod consume;
pub(crate) mod living;
pub(crate) mod thrown;

pub use cloud::{dims_of, tick as cloud_tick};
pub use living::{
    add_queued, add_queued_by_plugin, add_queued_from, add_to_entity, mob_attributes_update,
    mob_pairing_attributes, player_death_effects, player_equipment_modifiers,
    player_equipment_update, player_range_update, player_speed_instance, player_sprint_update,
    remove_queued, sync_player_attributes, update_packet as living_update_packet,
};
pub use thrown::{ThrownPotion, kind_of as thrown_kind_of};

pub use active::{ActiveEffects, EffectEvent, EffectHost, HurtKind};
pub use soulshale_item::effect::*;

/// Whether an entity type is in an entity type tag of the loaded data packs (`false` before
/// the game data is installed).
pub fn entity_in_tag(
    data: Option<&soulshale_gamedata::GameData>,
    kind: soulshale_data::entity::EntityTypeId,
    tag: soulshale_data::tags::EntityTypeTag,
) -> bool {
    crate::tags::entity_known(data, kind, tag).unwrap_or(false)
}

/// [`entity_in_tag`] of a tag named by data (qualified, without `#`).
pub fn entity_in_named_tag(
    data: Option<&soulshale_gamedata::GameData>,
    kind: soulshale_data::entity::EntityTypeId,
    tag: &str,
) -> bool {
    data.is_some_and(|d| d.tags.entity_named(kind, tag))
}

/// `LivingEntity.canBeAffected`: the `#immune_to_<effect>` entity type tags.
pub fn can_be_affected(
    data: Option<&soulshale_gamedata::GameData>,
    kind: soulshale_data::entity::EntityTypeId,
    effect: MobEffect,
) -> bool {
    let tag = match effect {
        MobEffect::INFESTED => soulshale_data::tags::entity_type::IMMUNE_TO_INFESTED,
        MobEffect::FREEZING => soulshale_data::tags::entity_type::IMMUNE_TO_FREEZING,
        MobEffect::OOZING => soulshale_data::tags::entity_type::IMMUNE_TO_OOZING,
        MobEffect::REGENERATION => soulshale_data::tags::entity_type::IMMUNE_TO_REGENERATION,
        MobEffect::POISON => soulshale_data::tags::entity_type::IMMUNE_TO_POISON,
        MobEffect::WITHER => soulshale_data::tags::entity_type::IMMUNE_TO_WITHER,
        MobEffect::WEAKNESS => soulshale_data::tags::entity_type::IMMUNE_TO_WEAKNESS,
        _ => return true,
    };
    !entity_in_tag(data, kind, tag)
}

/// `isInvertedHealAndHarm`.
pub fn inverted_heal_and_harm(
    data: Option<&soulshale_gamedata::GameData>,
    kind: soulshale_data::entity::EntityTypeId,
) -> bool {
    entity_in_tag(
        data,
        kind,
        soulshale_data::tags::entity_type::INVERTED_HEALING_AND_HARM,
    )
}
