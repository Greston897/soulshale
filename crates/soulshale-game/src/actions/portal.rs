use crate::contact_blocks::InsidePortals;
use crate::state::hooks::{GameHooks, HookWorld};
use crate::state::portal::{PortalKind, TravelRequest};
use crate::state::{Entities, Level};
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_chunk::HeightmapKind;
use soulshale_world::entity::EntityId;

pub(crate) trait PortalActions {
    fn enter_portals(level: &Level, ents: &mut Entities, id: EntityId, taken: &mut Vec<BlockPos>);
    fn enter_pushed(level: &mut Level, id: EntityId, swept: Aabb);
    fn entered(
        hooks: &dyn GameHooks,
        world: HookWorld<'_>,
        entity: u128,
        at: Vec3,
        portals: &mut InsidePortals,
    );
    fn height_at(level: &Level, kind: HeightmapKind, x: i32, z: i32) -> i32;
    fn portal_ready(
        hooks: &dyn GameHooks,
        world: HookWorld<'_>,
        entity: u128,
        kind: PortalKind,
        entry: BlockPos,
        at: Vec3,
    ) -> bool;
    fn tick_portal(
        level: &Level,
        ents: &mut Entities,
        id: EntityId,
        in_end: bool,
        travel: &mut Vec<TravelRequest>,
    ) -> bool;
}
