use soulshale_base::random::LegacyRandom;
use soulshale_world::entity::EntityId;

/// The kind data of a `lightning_bolt` (`LightningBolt`).
#[derive(Clone, Debug)]
pub struct LightningData {
    /// Ticks of the current flash left (`life`).
    pub life: i32,
    /// The seed of the bolt's shape on clients (`seed`).
    pub seed: i64,
    /// Flashes left after the current one.
    pub flashes: i32,
    /// Neither fire nor damage (the bolt of a skeleton trap).
    pub visual_only: bool,
    /// The entity's own random (`Entity.random`).
    pub random: LegacyRandom,
    /// `blocksSetOnFire`.
    pub blocks_set_on_fire: i32,
    /// `hitEntities`: every entity a flash struck.
    pub hit_entities: Vec<EntityId>,
    /// `cause`: the player whose Channeling summoned the bolt.
    pub cause: Option<EntityId>,
}
