//! Active status effects and consumables, independent of living entity ticks.

pub(crate) mod active;
pub(crate) mod consume;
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
