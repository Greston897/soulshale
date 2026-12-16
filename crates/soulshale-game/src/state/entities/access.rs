use soulshale_base::hash::FxHashMap;
use soulshale_world::entity::EntityId;

/// Who rides what (`Entity.vehicle`, `Entity.passengers`).
#[derive(Debug, Default)]
pub struct Riding {
    pub(crate) vehicle: FxHashMap<EntityId, EntityId>,
    pub(crate) passengers: FxHashMap<EntityId, Vec<EntityId>>,
}
