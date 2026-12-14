//! A player's vehicle input and the dismounts the entity walk asks for.

use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_game::mob::MobContext;
use soulshale_game::player::VehicleInput;
use soulshale_game::riding;
use soulshale_world::entity::EntityId;

use crate::global::Global;
use crate::survival::{WorldBlocks, WorldSurvival};

/// The vehicle input of a player since the last tick (`handleMoveVehicle`,
/// `handlePaddleBoat`, riding jumps, sneaking off a vehicle).
pub fn player_vehicle_input(
    level: &Level,
    ents: &mut Entities,
    env: &mut soulshale_game::survival::player::Env<'_>,
    cx: &mut MobContext,
    player: EntityId,
    input: VehicleInput,
) {
    if let Some((pos, y_rot, x_rot, on_ground)) = input.moved {
        let target = (pos, y_rot, x_rot, on_ground, !input.too_fast_exempt);
        riding::move_vehicle(level, ents, env, cx, player, target);
    }
    riding::paddle_boat(ents, player, input.paddles.0, input.paddles.1);
    if let Some(strength) = input.jump {
        riding::riding_jump(ents, env, player, strength);
    }
    // Sneaking gets a player off its vehicle in its `rideTick` after the vehicles ticked
    // ([`riding::TickWalk`]).
}

/// `stopRiding` asked for by the entity walk ([`riding::TickWalk`]): rare, so out of the
/// walk's loop.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
pub(super) fn stop_riding_in_walk(
    level: &mut Level,
    survival: &mut WorldSurvival,
    global: &Global,
    dimension: &str,
    rules: &soulshale_game::survival::rules::GameRules,
    hooks: &crate::plugins::Hooks<'_>,
    ents: &mut Entities,
    id: EntityId,
) {
    let mut random = level.lend_random();
    {
        let level: &Level = level;
        let blocks = WorldBlocks(&level.chunks);
        let raining = |_| false;
        let mut no_gateway = |_| false;
        let names = |name: &str, uuid| crate::scoreboard::display_name(&global.parts(), name, uuid);
        let teams = |holder: &str| crate::scoreboard::entity_team(&global.parts(), holder);
        let mut env = survival.env(
            level.game_data(),
            &level.seeds,
            &mut random,
            &global.world.level,
            rules,
            &blocks,
            &raining,
            dimension,
            &mut no_gateway,
            hooks,
            &names,
            &teams,
        );
        // The exit event and the dismount teleport: plugins read the level's blocks.
        env.hook_world = soulshale_game::hooks::HookWorld {
            level: Some(level),
            entities: None,
            player: None,
            attributes: None,
        };
        riding::stop_riding(ents, &mut env, id);
    }
    level.restore_random(random);
}
