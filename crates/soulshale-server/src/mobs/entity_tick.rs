//! Parts of [`WorldMobs::tick_entities`]: the piglin anger of the players' packets, the
//! parallel path phase and the leads after the walk.

use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_game::mob::tame;
use soulshale_game::survival::rules::GameRules;

use super::WorldMobs;
use crate::global::Global;
use crate::survival::{WorldBlocks, WorldSurvival};

impl WorldMobs {
    /// Whether the entity tick can return immediately without cloning rules or locking the
    /// scoreboard (empty world with no pending mob, spawner or survival follow-ups).
    pub(super) fn can_skip_entity_tick(&self, level: &mut Level, survival: &WorldSurvival) -> bool {
        if !level.entities.store.is_empty()
            || !level.entities.equipment_updates.is_empty()
            || !level.block_entities.is_empty()
            || !self.cx.actions.is_empty()
            || !self.cx.gateways.is_empty()
            || !self.cx.boss_bars.is_empty()
            || !self.cx.paths.is_empty()
            || survival.unsettled(level)
        {
            return false;
        }
        let out = level.output();
        out.summon_checks.is_empty() && out.piglin_anger.is_empty()
    }

    /// `PiglinAi.angerNearbyPiglins` of the block uses and breaks of the players' packets.
    #[inline]
    pub(super) fn anger_piglins(
        &mut self,
        level: &mut Level,
        survival: &mut WorldSurvival,
        global: &Global,
        dimension: &str,
        rules: &GameRules,
        hooks: &crate::plugins::Hooks<'_>,
    ) {
        let state = &global.world.level;
        let anger = std::mem::take(&mut level.output().piglin_anger);
        if !anger.is_empty() {
            let mut ents = std::mem::take(&mut level.entities);
            let mut random = level.lend_random();
            {
                let blocks = WorldBlocks(&level.chunks);
                let raining = |_| false;
                let mut no_gateway = |_| false;
                let names =
                    |name: &str, uuid| crate::scoreboard::display_name(&global.parts(), name, uuid);
                let teams = |holder: &str| crate::scoreboard::entity_team(&global.parts(), holder);
                let mut env = survival.env(
                    &mut random,
                    state,
                    rules,
                    &blocks,
                    &raining,
                    dimension,
                    &mut no_gateway,
                    hooks,
                    &names,
                    &teams,
                );
                for (player, only_if_seen) in anger {
                    soulshale_game::mob::fam::brainy::piglin::anger_nearby_piglins(
                        level,
                        &mut ents,
                        &mut env,
                        &mut self.cx,
                        player,
                        only_if_seen,
                    );
                }
            }
            level.restore_random(random);
            level.entities = ents;
        }
    }

    /// The parallel path phase: the searches queued by the entities' tick run against the
    /// world as it is now; each mob takes its path at its next tick.
    #[inline]
    pub(super) fn run_paths(
        &mut self,
        level: &Level,
        survival: &WorldSurvival,
        path_threads: usize,
    ) {
        if !self.cx.paths.is_empty() {
            let view = level.view();
            let threads = if self.cx.paths.len() >= MIN_PARALLEL_PATHS {
                path_threads
            } else {
                1
            };
            let (requests, lanes) = self.cx.paths.lanes(threads);
            match &survival.compute {
                Some(compute) => compute.parts(lanes, 1, |_, part| {
                    for lane in part {
                        lane.run(requests, &view);
                    }
                }),
                None => lanes.iter_mut().for_each(|lane| lane.run(requests, &view)),
            }
            self.cx.paths.deliver();
        }
    }
}

/// Below this many queued path searches, running inline avoids waking the compute pool.
const MIN_PARALLEL_PATHS: usize = 8;

/// The leads of knots and loaded mobs, after the walk of the entity phase.
#[inline]
pub(super) fn tick_leashes(
    level: &mut Level,
    ents: &mut Entities,
    survival: &mut WorldSurvival,
    global: &Global,
    dimension: &str,
    rules: &GameRules,
    hooks: &crate::plugins::Hooks<'_>,
) {
    if ents.all_knots().next().is_none() && !ents.any_leashes() {
        return;
    }
    let state = &global.world.level;
    let mut random = level.lend_random();
    {
        let blocks = WorldBlocks(&level.chunks);
        let raining = |_| false;
        let mut no_gateway = |_| false;
        let names = |name: &str, uuid| crate::scoreboard::display_name(&global.parts(), name, uuid);
        let teams = |holder: &str| crate::scoreboard::entity_team(&global.parts(), holder);
        let mut env = survival.env(
            &mut random,
            state,
            rules,
            &blocks,
            &raining,
            dimension,
            &mut no_gateway,
            hooks,
            &names,
            &teams,
        );
        // Leads of knots and loaded mobs.
        let mut discarded = Vec::new();
        tame::tick_leashes(level, ents, &mut env, &mut discarded);
        for d in discarded {
            ents.despawn(d);
        }
    }
    level.restore_random(random);
}
