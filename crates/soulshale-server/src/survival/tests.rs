use super::drops::award_experience;
use super::*;

/// An [`Effect::Experience`] spawns its orbs (#134: it borrowed the orb random twice).
#[test]
fn experience_effects_spawn_orbs() {
    let seeds = &soulshale_game::seeds::Seeds::default();
    let ids = soulshale_world::entity::NetworkIds::new();
    let mut entities = Entities::new();
    let mut random = LegacyRandom::new(7);
    let effect = Effect::Experience {
        pos: Vec3::new(0.5, 64.0, 0.5),
        amount: 10,
        cause: soulshale_game::plugin_state::more::OrbCause::default(),
    };
    award_experience(seeds, &effect, &mut entities, None, &ids, &mut random);
    award_experience(seeds, &effect, &mut entities, None, &ids, &mut random);
    let total: i32 = entities.all_orbs().map(|(_, d)| d.value * d.count).sum();
    assert_eq!(total, 20);
}
