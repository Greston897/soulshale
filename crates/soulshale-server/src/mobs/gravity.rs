//! The tick of falling blocks and primed TNT in a world's entity tick.

use soulshale_data::entity::ids;
use soulshale_game::block::falling;
use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_game::portal;
use soulshale_world::entity::EntityId;

use super::{END_DIMENSION, WorldMobs};
use crate::global::Global;
use crate::survival::WorldSurvival;

impl WorldMobs {
    /// `FallingBlockEntity.tick` or `PrimedTnt.tick` of `id` with the level's entities taken
    /// out as `ents`. TNT handles the portal before it moves, a falling block
    /// right after (inside [`falling::resume_tick`]).
    #[allow(
        clippy::too_many_arguments,
        reason = "shared state and frame are separate parameters"
    )]
    pub(super) fn tick_gravity_entity(
        &mut self,
        level: &mut Level,
        ents: &mut Entities,
        survival: &mut WorldSurvival,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
        dimension: &str,
        id: EntityId,
    ) {
        let in_end = dimension == END_DIMENSION;
        let falling = ents
            .store
            .get(id)
            .is_some_and(|e| e.kind() == ids::FALLING_BLOCK);
        if !falling && portal::tick_portal(level, &mut *ents, id, in_end, &mut self.cx.travel) {
            return;
        }
        std::mem::swap(&mut level.entities, ents);
        if falling {
            // The entities a landing block hurts take the damage before it lands.
            if let Some(resume) = falling::tick_until_hurt(level, id, in_end, &mut self.cx) {
                self.apply_explosion_hurts(level, survival, global, frame, dimension);
                falling::resume_tick(level, id, resume, in_end, &mut self.cx);
            }
        } else {
            soulshale_game::entities::tick_entity(level, id, ids::TNT);
        }
        self.apply_explosion_hurts(level, survival, global, frame, dimension);
        self.apply_actions(level, survival, global, frame, dimension);
        std::mem::swap(&mut level.entities, ents);
        if !falling {
            portal::enter_portals(level, &mut *ents, id, &mut self.cx.gateways);
        }
    }
}
