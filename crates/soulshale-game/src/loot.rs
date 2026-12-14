//! Loot tables ([`soulshale_gamedata::loot`]) and the level as their world.

pub use soulshale_gamedata::loot::*;

use soulshale_base::Vec3;
use soulshale_data::block::BlockState;

use crate::item::ItemStack;
use crate::level::Level;

/// The level's access to the server's [`LootWorld`] (installed by the server on each level,
/// like the command runner): game loot (block and mob drops, fishing, containers) reaches the
/// full predicates of data pack conditions through it.
pub trait LootAccess: Send + Sync {
    /// Runs `f` with the level as data pack conditions read it; `entities` are the level's
    /// (they may be taken out of it meanwhile), `this` the entity the predicates are tested
    /// for.
    fn with_world(
        &self,
        level: &crate::level::Level,
        entities: &crate::entities::Entities,
        this: Option<soulshale_world::entity::EntityId>,
        f: &mut dyn FnMut(&dyn LootWorld),
    );
}

/// A [`LootWorld`] of a level that builds the server's world only when a condition asks it
/// (Vanilla's own tables never do, so their rolls cost nothing extra).
#[allow(
    missing_debug_implementations,
    reason = "a short-lived bundle of borrows; nothing to debug-print"
)]
pub struct LevelLootWorld<'a> {
    access: &'a dyn LootAccess,
    level: &'a crate::level::Level,
    entities: &'a crate::entities::Entities,
    this: Option<soulshale_world::entity::EntityId>,
}

impl<'a> LevelLootWorld<'a> {
    /// This world as a [`LootWorld`].
    pub fn as_dyn(&self) -> &dyn LootWorld {
        self
    }

    /// The level's loot world, if the server installed its access.
    pub fn of(
        level: &'a crate::level::Level,
        entities: &'a crate::entities::Entities,
        this: Option<soulshale_world::entity::EntityId>,
    ) -> Option<LevelLootWorld<'a>> {
        Some(LevelLootWorld {
            access: level.loot_access()?,
            level,
            entities,
            this,
        })
    }

    fn with<R: Default>(&self, f: impl FnOnce(&dyn LootWorld) -> R) -> R {
        let mut f = Some(f);
        let mut out = R::default();
        self.access
            .with_world(self.level, self.entities, self.this, &mut |w| {
                if let Some(f) = f.take() {
                    out = f(w);
                }
            });
        out
    }
}

impl LootWorld for LevelLootWorld<'_> {
    fn entity_matches(
        &self,
        entity: soulshale_world::entity::EntityId,
        predicate: &crate::advancements::predicate::EntityPredicate,
        origin: Option<Vec3>,
    ) -> bool {
        self.with(|w| w.entity_matches(entity, predicate, origin))
    }

    fn location_matches(
        &self,
        predicate: &crate::advancements::predicate::LocationPredicate,
        at: Vec3,
    ) -> bool {
        self.with(|w| w.location_matches(predicate, at))
    }

    fn item_matches(
        &self,
        predicate: &crate::advancements::predicate::ItemPredicate,
        stack: &ItemStack,
    ) -> bool {
        self.with(|w| w.item_matches(predicate, stack))
    }

    fn clock_ticks(&self, clock: &str) -> Option<i64> {
        self.with(|w| w.clock_ticks(clock))
    }

    fn profile(&self, entity: soulshale_world::entity::EntityId) -> Option<soulshale_nbt::Tag> {
        self.with(|w| w.profile(entity))
    }

    fn entity_component(
        &self,
        entity: soulshale_world::entity::EntityId,
        component: u16,
    ) -> Option<Box<[u8]>> {
        crate::mob::item_components::entity_component(self.entities, entity, component)
    }

    fn entity_nbt(
        &self,
        entity: soulshale_world::entity::EntityId,
    ) -> Option<soulshale_nbt::Compound> {
        crate::mob::entity_nbt::save_full(self.level.game_data(), self.entities, entity)
    }

    fn storage(&self, id: &str) -> Option<soulshale_nbt::Compound> {
        self.with(|w| w.storage(id))
    }

    fn nbt_get(
        &self,
        path: &soulshale_command::nbt_path::NbtPath,
        root: &soulshale_nbt::Tag,
    ) -> Vec<soulshale_nbt::Tag> {
        self.with(|w| w.nbt_get(path, root))
    }

    fn nbt_merge(
        &self,
        path: &soulshale_command::nbt_path::NbtPath,
        op: NbtMerge,
        sources: &[soulshale_nbt::Tag],
        target: &mut soulshale_nbt::Tag,
    ) {
        self.with(|w| w.nbt_merge(path, op, sources, target));
    }

    fn score(&self, entity: soulshale_world::entity::EntityId, objective: &str) -> Option<i32> {
        self.with(|w| w.score(entity, objective))
    }

    fn block_matches(
        &self,
        predicate: &crate::advancements::predicate::BlockPredicate,
        state: BlockState,
        nbt: Option<&soulshale_nbt::Compound>,
        components: Option<&ComponentList>,
    ) -> bool {
        self.with(|w| w.block_matches(predicate, state, nbt, components))
    }

    fn environment(
        &self,
        attribute: u16,
        at: Option<Vec3>,
    ) -> Option<soulshale_gamedata::environment::Discrete> {
        self.with(|w| w.environment(attribute, at))
    }
}

/// Rolling loot tables with the random sequences of a level.
pub trait RollLoot {
    /// [`LootTables::block_drops`] with the table's random sequence of `level`
    /// (`LootContext.Builder.create(randomSequence)`), else with `fallback` (the level random).
    fn roll_block(
        &self,
        level: &Level,
        pos: soulshale_base::BlockPos,
        ctx: &BlockLootContext<'_>,
        fallback: &mut dyn LootRandom,
        out: &mut Vec<ItemStack>,
    );

    /// [`LootTables::table_drops`] with the table's random sequence of `level`, else with
    /// `fallback` (the level random).
    fn roll_table(
        &self,
        level: &Level,
        table: &str,
        ctx: &BlockLootContext<'_>,
        fallback: &mut dyn LootRandom,
        out: &mut Vec<ItemStack>,
    );
}

impl RollLoot for LootTables {
    fn roll_block(
        &self,
        level: &Level,
        pos: soulshale_base::BlockPos,
        ctx: &BlockLootContext<'_>,
        fallback: &mut dyn LootRandom,
        out: &mut Vec<ItemStack>,
    ) {
        let neighbour = |dx, dy, dz| level.chunks.block(pos.offset(dx, dy, dz)).map(BlockState);
        let neighbour: &dyn Fn(i32, i32, i32) -> Option<BlockState> = &neighbour;
        match self.block_random_sequence(ctx.state) {
            Some(key) => level.with_random_sequence(key, |r| {
                self.block_drops_at(level.game_data(), ctx, Some(neighbour), r, out);
            }),
            None => self.block_drops_at(level.game_data(), ctx, Some(neighbour), fallback, out),
        }
    }

    fn roll_table(
        &self,
        level: &Level,
        table: &str,
        ctx: &BlockLootContext<'_>,
        fallback: &mut dyn LootRandom,
        out: &mut Vec<ItemStack>,
    ) {
        match self.random_sequence(table) {
            Some(key) => {
                level.with_random_sequence(key, |r| {
                    self.table_drops(level.game_data(), table, ctx, r, out);
                });
            }
            None => self.table_drops(level.game_data(), table, ctx, fallback, out),
        }
    }
}
