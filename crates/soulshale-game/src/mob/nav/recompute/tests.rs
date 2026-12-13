use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::ids;
use soulshale_world::entity::EntityId;

use crate::level::{Level, update};
use crate::mob::fam::SpawnReason;
use crate::mob::{Kind, MobData, Tick};

const NOW: i64 = 1000;

/// Cows walking east across the flat world, a third of them with a recent recomputation.
fn walking_cows() -> (Level, Vec<EntityId>) {
    let mut level = crate::level::tests::flat_level();
    level.set_game_time(NOW);
    let ids: Vec<EntityId> = (0..48i32)
        .map(|i| {
            let at = Vec3::new(
                0.5 + f64::from(i % 6) * 2.0,
                -60.0,
                0.5 + f64::from(i / 6) * 2.0,
            );
            let mob = MobData::new(Kind::Cow, i64::from(i));
            let id = crate::mob::spawn::add_mob(&mut level, mob, at, 0.0, SpawnReason::Natural);
            if let Some(mut cow) = level.entities.store.get_mut(id) {
                cow.set_flags(soulshale_world::entity::EntityFlags::ON_GROUND, true);
            }
            id
        })
        .collect();
    crate::level::mob_env::with_mob_env(&mut level, |level, ents, env, cx| {
        cx.path_budget = u64::MAX;
        for (i, &id) in ids.iter().enumerate() {
            let mut t = Tick {
                level,
                ents: &mut *ents,
                env: &mut *env,
                cx: &mut *cx,
                id,
            };
            let at = t.ents.store.get(id).map(|e| e.pos()).expect("cow");
            let to = Vec3::new(at.x + 8.0 + (i % 5) as f64, at.y, at.z + (i % 3) as f64);
            assert!(
                crate::mob::nav::move_to_pos(&mut t, to, 1.0),
                "cow {i} walks"
            );
            if i % 3 == 0 {
                t.mob().nav.time_last_recompute = NOW - 5;
            }
        }
    });
    (level, ids)
}

/// Walls across the cows' paths, then holes in them: shape changes near most paths.
fn changes() -> Vec<(BlockPos, soulshale_data::block::BlockState)> {
    let stone = ids::STONE.default_state();
    let mut changes = Vec::new();
    for x in [12, 15, 18] {
        for z in -2..20 {
            changes.push((BlockPos::new(x, -60, z), stone));
        }
    }
    for z in (0..18).step_by(4) {
        changes.push((
            BlockPos::new(15, -60, z),
            soulshale_data::block::BlockState::AIR,
        ));
    }
    changes
}

fn navigation(level: &Level, ids: &[EntityId]) -> Vec<String> {
    ids.iter()
        .map(|&id| format!("{:?}", level.entities.mob(id).map(|m| &m.nav)))
        .collect()
}

/// A batch of block changes recomputes and delays exactly the paths that the same changes
/// one by one do (`ServerLevel.sendBlockUpdated` per block), with one read of the mobs.
#[test]
fn a_block_batch_changes_the_paths_like_single_changes() {
    let (mut single, ids) = walking_cows();
    for (pos, state) in changes() {
        single.set_block(pos, state, update::ALL);
    }
    let (mut batched, batched_ids) = walking_cows();
    assert_eq!(ids, batched_ids);
    batched.block_batch(|level| {
        for (pos, state) in changes() {
            level.set_block(pos, state, update::ALL);
        }
    });
    assert!(
        batched.path_batch.is_none(),
        "the batch ends with its changes"
    );
    let expected = navigation(&single, &ids);
    assert_eq!(expected, navigation(&batched, &ids));
    let recomputed = ids
        .iter()
        .filter(|&&id| {
            single
                .entities
                .mob(id)
                .is_some_and(|m| m.nav.time_last_recompute == NOW)
        })
        .count();
    let delayed = ids
        .iter()
        .filter(|&&id| {
            single
                .entities
                .mob(id)
                .is_some_and(|m| m.nav.has_delayed_recomputation)
        })
        .count();
    assert!(
        recomputed > 0 && delayed > 0,
        "{recomputed} recomputed, {delayed} delayed"
    );
}
