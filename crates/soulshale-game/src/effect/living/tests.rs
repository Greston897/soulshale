//! Unit tests of the effects on living entities.
use super::*;

/// `InfestedMobEffect.spawnSilverfish`: each silverfish comes with its hurt sound (S-12 of
/// #272).
#[test]
fn infested_silverfish_play_their_hurt_sound() {
    let mut fx = ActiveEffects::default();
    fx.force_add(crate::effect::EffectInstance::new(
        MobEffect::INFESTED,
        100,
        0,
    ));
    let mut out = Vec::new();
    // A seed whose first float is at most 0.1 (the 10 % chance).
    let seed = (0..10_000_i64)
        .find(|&s| LegacyRandom::new(s).next_float() <= 0.1)
        .unwrap_or(0);
    let mut random = LegacyRandom::new(seed);
    let mut level_random = LegacyRandom::new(1);
    on_hurt(
        &fx,
        &mut random,
        &mut level_random,
        Vec3::ZERO,
        1.8,
        Vec3::new(0.0, 0.0, 1.0),
        &mut out,
    );
    let spawned = out
        .iter()
        .filter(|e| matches!(e, Effect::SpawnMob { .. }))
        .count();
    let sounds = out
        .iter()
        .filter(|e| matches!(e, Effect::Nearby { .. }))
        .count();
    assert!(spawned >= 1);
    assert_eq!(spawned, sounds);
}

/// Indirect magic damage (splash potions, area effect clouds) pushes a hurt player away from
/// the direct entity's position, matching `MobHost` and `DamageSource.getSourcePosition`
/// (#1168).
#[test]
fn indirect_magic_knockback_uses_direct_entity_position() {
    use std::sync::OnceLock;

    use soulshale_config::GameMode;

    use crate::mob::fam::SpawnReason;
    use crate::mob::{Kind, MobData};
    use crate::survival::damage::{DamageType, DamageTypes};
    use crate::survival::damage::{DeathMessageType, Effects, Scaling, tag};

    static TYPES: OnceLock<DamageTypes> = OnceLock::new();
    let types = TYPES.get_or_init(|| {
        let entry = |id: &str, tags: u64| DamageType {
            id: id.to_owned(),
            msg_id: id.to_owned(),
            scaling: Scaling::Never,
            exhaustion: 0.1,
            effects: Effects::Hurt,
            death_message_type: DeathMessageType::Default,
            tags,
        };
        DamageTypes::new(vec![
            entry("minecraft:generic", tag::BYPASSES_ARMOR),
            entry("minecraft:magic", tag::BYPASSES_ARMOR),
            entry("minecraft:indirect_magic", tag::BYPASSES_ARMOR),
        ])
    });

    let mut level = crate::level::tests::flat_level();
    let at = Vec3::new(0.5, -60.0, 0.5);
    let player = crate::block::spawner_tests::add_player(&mut level, at, GameMode::Survival);
    if let Some(p) = level.entities.player_mut(player) {
        p.connection.movement.mark_client_loaded();
    }
    let direct = crate::mob::spawn::add_mob(
        &mut level,
        MobData::new(Kind::Zombie, 1),
        Vec3::new(0.5, -60.0, 2.5),
        0.0,
        SpawnReason::Natural,
    );
    let source = HurtKind::IndirectMagic {
        direct: Some(direct),
        owner: None,
    };
    let ran = crate::level::mob_env::with_mob_env(&mut level, |level, ents, env, cx| {
        env.types = types;
        with_host_from(level, ents, env, cx, player, source, |host| {
            assert!(host.hurt(source, 4.0));
        })
    });
    assert_eq!(ran, Some(()));
    let velocity = level.entities.store.get(player).unwrap().velocity();
    assert!(velocity.x.abs() < 1.0e-12, "unexpected x: {velocity:?}");
    assert!(velocity.z < -0.1, "expected -z knockback: {velocity:?}");
}
