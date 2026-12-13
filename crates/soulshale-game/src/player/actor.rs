//! The player as the packet handlers see it ([`Actor`]), built from its entity and data.

use soulshale_base::BlockPos;
use soulshale_config::GameMode;
use soulshale_world::chunks::Chunks;
use soulshale_world::entity::{EntityFlags, EntityRef, Pose};

use crate::player::play::Actor;
use crate::survival::player::Survival;

/// The player as the packet handlers see it: eye height of its pose, eyes in water, mining
/// speed effects. The scenario harness builds its packet-level players' actor with it too.
pub fn player_actor(
    entity: &EntityRef<'_>,
    game_mode: GameMode,
    survival: &Survival,
    inventory: &crate::inventory::PlayerInventory,
    permission_level: u8,
    chunks: &Chunks,
) -> Actor {
    let effects = &survival.effects;
    let pose = entity.pose();
    // `Player.getDefaultDimensions(pose).eyeHeight()`.
    // Eye heights are floats in Vanilla (`EntityDimensions.eyeHeight`).
    let eye_height = f64::from(match pose {
        Pose::Crouching => 1.27f32,
        Pose::Swimming | Pose::FallFlying | Pose::SpinAttack => 0.4,
        Pose::Sleeping | Pose::Dying => 0.2,
        _ => 1.62,
    });
    let pos = entity.pos();
    // `Entity.updateFluidOnEyes`: the water at `getEyeY() - 0.11111111F` reaches above it
    // (`FluidState.getHeight`: a full block below water).
    let eye_y = pos.y + eye_height - f64::from(0.111_111_11_f32);
    let eye = BlockPos::new(
        soulshale_base::math::floor(pos.x),
        soulshale_base::math::floor(eye_y),
        soulshale_base::math::floor(pos.z),
    );
    let fluid_at = |p: BlockPos| {
        chunks
            .block(p)
            .map_or(soulshale_data::fluid::FluidState::EMPTY, |s| {
                soulshale_data::block::BlockState(s).fluid_state()
            })
    };
    let water =
        |f: soulshale_data::fluid::FluidState| !f.is_empty() && matches!(f.info().fluid, 1 | 2);
    let fluid = fluid_at(eye);
    let eyes_in_water = water(fluid) && {
        let height = if water(fluid_at(BlockPos::new(
            eye.x,
            eye.y.saturating_add(1),
            eye.z,
        ))) {
            1.0
        } else {
            fluid.info().own_height
        };
        f64::from(eye.y) + f64::from(height) > eye_y
    };
    let flags = entity.flags();
    Actor {
        entity: Some(entity.id()),
        network_id: entity.network_id().0,
        uuid: entity.uuid(),
        pos,
        eye_height,
        y_rot: entity.rot().y_rot,
        x_rot: entity.rot().x_rot,
        on_ground: flags.contains(EntityFlags::ON_GROUND),
        sneaking: flags.contains(EntityFlags::CROUCHING),
        game_mode,
        abilities: survival.abilities,
        permission_level,
        eyes_in_water,
        dig_speed: effects
            .has_dig_speed()
            .then(|| effects.dig_speed_amplification()),
        mining_fatigue: effects.amplifier(crate::effect::MobEffect::MINING_FATIGUE),
        respawn_here: None,
        leads_mobs: false,
        ranges: crate::player::play::interaction_ranges(inventory, game_mode),
        own_mining: crate::player::play::own_mining(&effects.modifiers),
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "Java's `(float)` of the attribute value"
        )]
        luck: effects.attribute(crate::effect::attribute::Attribute::LUCK, 0.0) as f32,
        dead: survival.is_dead_or_dying(),
    }
}
