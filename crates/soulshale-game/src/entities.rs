//! The entities of one world: the core store plus one kind store per entity kind.

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::BlockState;
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_world::entity::{
    EntityId, EntityStore, NetworkId, NetworkIds, NewEntity, Removed, Rotation,
};

use crate::experience_orb::ExperienceOrbData;
use soulshale_base::hash::{FxHashMap, FxHashSet};

use crate::item_entity::ItemData;
use crate::mob::MobData;
use crate::mob::boss::special::{SpecialData, is_special_kind};
use crate::mob::projectile::ArrowData;
use crate::player::PlayerData;

mod access;
mod kinds;
mod membership;

pub use access::{Riding, SplitWorld};
pub use kinds::KindData;
pub use membership::{EntityCallbacks, Pairing};

/// A leash knot (`LeashFenceKnotEntity`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnotData {
    /// The fence block (`BlockAttachedEntity.pos`).
    pub pos: BlockPos,
    /// Whether a lead was ever tied to it: only then does losing its last lead discard it
    /// (`notifyLeasheeRemoved`); a summoned knot stays.
    pub held: bool,
    /// `ticksSinceLastCheck`.
    pub since_check: i32,
}

impl KnotData {
    /// A new knot on the fence at `pos`.
    pub fn new(pos: BlockPos) -> KnotData {
        KnotData {
            pos,
            held: false,
            since_check: 0,
        }
    }
}

/// The kind data of a `falling_block` (`FallingBlockEntity`).
#[derive(Clone, Debug, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent flags of `FallingBlockEntity` as Vanilla keeps them"
)]
pub struct FallingBlockData {
    /// The falling block.
    pub state: BlockState,
    /// Ticks since it started falling.
    pub time: i32,
    /// Whether it drops as an item where it cannot land (`dropItem`).
    pub drop_item: bool,
    /// Where it started falling (`DATA_START_POS`).
    pub start: BlockPos,
    /// `hurtEntities`, `fallDamagePerDistance` and `fallDamageMax`: anvils and falling
    /// stalactite tips hurt the entities they land on.
    pub hurt_entities: bool,
    pub fall_hurt_amount: f32,
    pub fall_hurt_max: i32,
    /// `cancelDrop`: an anvil broke on landing.
    pub cancel_drop: bool,
    /// `fallDistance`.
    pub fall_distance: f64,
    /// The water tracker's `touchedWhileMoving`: a falling block never updates its fluids, so
    /// water once touched on the way keeps its fall distance multiplier at 0.
    pub water_touched: bool,
    /// `stuckSpeedMultiplier`: cobwebs and powder snow slow the next move.
    pub stuck: soulshale_base::Vec3,
    /// The seed of the entity's own random (`Entity.random`), drawn once by an anvil's chip
    /// roll.
    pub seed: i64,
    /// `blockData` (`TileEntityData`): merged into the block entity of the landed block.
    pub block_data: Option<Box<soulshale_nbt::Compound>>,
}

impl FallingBlockData {
    /// A falling block that hurts nobody (`new FallingBlockEntity(level, x, y, z, state)`).
    pub fn new(state: BlockState, drop_item: bool, start: BlockPos, seed: i64) -> Self {
        FallingBlockData {
            state,
            time: 0,
            drop_item,
            start,
            hurt_entities: false,
            fall_hurt_amount: 0.0,
            fall_hurt_max: 40,
            cancel_drop: false,
            fall_distance: 0.0,
            water_touched: false,
            stuck: soulshale_base::Vec3::ZERO,
            seed,
            block_data: None,
        }
    }
}

/// The kind data of a `tnt` entity (`PrimedTnt`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimedTntData {
    /// Ticks until it explodes (`DATA_FUSE_ID`).
    pub fuse: i32,
    /// The block it shows (`DATA_BLOCK_STATE_ID`).
    pub state: BlockState,
    /// The entity that primed it (`owner`).
    pub owner: Option<EntityId>,
    /// `explosionPower`.
    pub explosion_power: f32,
    /// `fallDistance`.
    pub fall_distance: f64,
    /// The last fluid update kept a fluid tracker (not saved; see `FluidContact::tracked`).
    pub fluid_tracked: bool,
    /// `stuckSpeedMultiplier`: cobweb or powder snow slow the next move.
    pub stuck: Vec3,
    /// `usedPortal`: it came through a portal (not saved), so its explosion spares nether
    /// portal blocks.
    pub used_portal: bool,
    /// `tickCount`: the ticks it lived (not saved).
    pub tick_count: u32,
}

/// The key of the plugins' persistent data in an entity's NBT (Paper's `BukkitValues`).
pub const PERSISTENT_DATA: &str = "BukkitValues";

/// Whether a key of saved entity data is one Paper, Spigot or Bukkit adds and Vanilla never
/// reads (`Paper.SpawnReason`, `Bukkit.Aware`, `Spigot.ticksLived`, `WorldUUIDMost`, ...) or
/// one of a mod ([`mod_data_key`]). Soulshale keeps them on the entity and saves them again, so
/// a world goes back to Paper or the mod's server with them (#461).
pub fn foreign_entity_key(key: &str) -> bool {
    key.starts_with("Paper.")
        || key.starts_with("Bukkit.")
        || key.starts_with("Spigot.")
        || key == "WorldUUIDMost"
        || key == "WorldUUIDLeast"
        || mod_data_key(key)
}

/// Whether a root key of saved entity or block entity data holds a mod's data, which Vanilla
/// never reads: a namespaced key (`neoforge:attachments`, `fabric:attachments`; Vanilla's keys
/// have no namespace) or one of the mod loaders' data roots (`ForgeCaps`, `ForgeData`,
/// `NeoForgeData`, `cardinal_components`).
pub fn mod_data_key(key: &str) -> bool {
    key.contains(':')
        || matches!(
            key,
            "ForgeCaps" | "ForgeData" | "NeoForgeData" | "cardinal_components"
        )
}

/// The keys of saved entity data that [`foreign_entity_key`] accepts; empty (and allocating
/// nothing) for data without any.
pub fn foreign_entity_data(nbt: &soulshale_nbt::Compound) -> soulshale_nbt::Compound {
    let mut foreign = soulshale_nbt::Compound::new();
    for (key, value) in nbt.iter() {
        if foreign_entity_key(key) {
            foreign.insert(key, value.clone());
        }
    }
    foreign
}

/// Entity state few entities have, set by NBT.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityExtra {
    /// `Entity.customData` (the `data` tag).
    pub data: Option<soulshale_nbt::Compound>,
    /// `Mob.lootTable` (`DeathLootTable`): drops instead of the type's table.
    pub death_loot_table: Option<String>,
    /// `Mob.lootTableSeed` (`DeathLootTableSeed`); 0 = the table's random sequence.
    pub death_loot_seed: i64,
    /// The `attributes` a mob was given by NBT or a base value change, which its save keeps.
    pub attributes: crate::mob::entity_nbt::NbtAttributes,
}

/// How long [`Entities::departed_uuid`] knows a player that left: longer than the slowest
/// boss bar player update (once a second).
const DEPARTED_TICKS: i64 = 100;

/// All entities of a world. Kinds without own data yet only live in the core store.
///
/// The core columns of each entity live in the store, its kind data and side state in
/// [`KindData`]. What is not one entity's (indexes, queues, the POI and raids) is the world's.
#[derive(Debug, Default)]
pub struct Entities {
    /// Whether the world has the `minecart_improvements` experiment
    /// (`AbstractMinecart.useExperimentalMovement`): minecarts move with `NewMinecartBehavior`.
    pub minecart_improvements: bool,
    /// What the world hides of the items other players see (`anticheat.obfuscation.items`).
    pub item_obfuscation: crate::item_obfuscation::ItemObfuscation,
    /// The level's game time now, for what a mob reads of its level when it is created
    /// (`Villager.registerBrainGoals`); the level keeps it current.
    pub game_time: i64,
    /// The time of the overworld day now, like [`Entities::game_time`]; the world sets it with
    /// each tick's environment.
    pub day_time: i64,
    /// Core columns, tick order and section index.
    pub store: EntityStore,
    /// The kind data and side state.
    pub(crate) kinds: KindData,
    /// Network id → entity of mobs (attack and interaction packets name their target by it).
    pub by_network_id: FxHashMap<i32, EntityId>,
    /// The plugins' NPCs ([`Entities::npc`]); empty in a world without any.
    pub npcs: FxHashMap<EntityId, crate::npc::Npc>,
    /// The mobs given a `waypoint_transmit_range` (base value or modifier) since they were
    /// added: the locator bar looks at these only and drops those gone or not transmitting.
    pub waypoint_mobs: FxHashSet<EntityId>,
    /// The mobs whose `waypoint_transmit_range` was updated since the last locator bar update
    /// (`onAttributeUpdated`: `trackWaypoint` remakes their connections).
    pub waypoint_retrack: FxHashSet<EntityId>,
    /// Mobs whose effects changed the synched effect data (`effectsDirty`): their invisibility
    /// and glowing flags follow after the entity tick (`ChunkMap.sendEntityChanges`, see
    /// [`crate::effect::living::update_dirty_flags`]).
    pub(crate) effect_flags: Vec<EntityId>,
    /// The UUIDs of the player NPCs removed since [`Entities::take_npcs_gone`].
    pub(crate) npcs_gone: Vec<u128>,
    /// The cause of the orbs added now ([`Entities::with_orb_cause`]).
    pub(crate) orb_cause: Option<crate::plugin_state::more::OrbCause>,
    /// The UUIDs of the entities (not players) destroyed since [`Entities::take_destroyed`]
    /// (`EntityCallbacks.onDestroyed`): their scores and team go (`Scoreboard.entityRemoved`).
    destroyed: Vec<u128>,
    /// Player entities by UUID (owners and leash holders are found by it).
    pub players_by_uuid: FxHashMap<u128, EntityId>,
    /// Players that left for another world ([`Entities::despawn_player`]) by their id here,
    /// with their UUID and the game time they left: the world's boss bars hold the id until
    /// their next player update and still reach the player through it, like Vanilla's
    /// `ServerBossEvent` holding the `ServerPlayer`.
    departed: FxHashMap<EntityId, (u128, i64)>,
    /// The points of interest of the world's live chunks (`ServerLevel.getPoiManager`): here,
    /// so mob ticks can claim and release tickets while the entities are out of the level.
    pub poi: crate::poi::PoiManager,
    /// The raids of the world (`ServerLevel.getRaids`), next to the POI for the same reason.
    pub raids: crate::raid::Raids,
    /// Mobs whose equipment a menu changed: the next tick sends it to the players tracking
    /// them (`LivingEntity.detectEquipmentUpdates`).
    pub equipment_updates: Vec<EntityId>,
    /// Projectiles just shot whose ammo or weapon has `projectile_spawned` effects beyond an
    /// unconditional `ignite`, with that stack (`Projectile.applyOnProjectileSpawned`; run by
    /// [`crate::mob::projectile::run_projectile_spawned`]).
    pub projectile_spawned: Vec<(EntityId, crate::item::ItemStack)>,
    /// The plugin hooks of the world (a copy of the level's), so the code that only holds the
    /// entities (mob ticks, spawning) reaches them; `None` without plugins.
    hooks: EntityHooks,
    /// The players of the other worlds (projectile owners that went through a portal).
    pub elsewhere: crate::presence::Elsewhere,
    /// Vehicles and their passengers (`Entity.vehicle`, `Entity.passengers`).
    pub(crate) riding: Riding,
    /// The leashed entities and what holds them (`leashHolder`): a player, mob or leash knot.
    pub(crate) leashes: FxHashMap<EntityId, EntityId>,
    /// The goals plugins added to mobs, out of line: mobs without any keep Vanilla's goals
    /// (see [`crate::mob::goals::plugin`]).
    pub plugin_goals: crate::mob::goals::plugin::PluginGoals,
    /// The seam where entities enter and leave the level ([`membership`]).
    membership: membership::Membership,
}

/// The plugin hooks [`Entities`] keeps ([`Entities::hooks_for`]).
#[derive(Clone, Default)]
struct EntityHooks(Option<std::sync::Arc<dyn crate::hooks::GameHooks + Send>>);

impl std::fmt::Debug for EntityHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "Hooks" } else { "NoHooks" })
    }
}

impl Entities {
    /// No entities.
    pub fn new() -> Entities {
        Entities::default()
    }

    /// The UUIDs of the entities destroyed since the last call.
    pub fn take_destroyed(&mut self) -> Vec<u128> {
        std::mem::take(&mut self.destroyed)
    }

    /// Installs the plugin hooks of the world ([`crate::level::Level::set_hooks`]).
    pub(crate) fn set_hooks(&mut self, hooks: std::sync::Arc<dyn crate::hooks::GameHooks + Send>) {
        self.hooks = EntityHooks(Some(hooks));
    }

    /// The plugin hooks when a plugin listens to `kind`, like
    /// [`crate::level::Level::hooks_for`] for code that only holds the entities.
    #[inline]
    pub fn hooks_for(
        &self,
        kind: crate::hooks::EventKind,
    ) -> Option<std::sync::Arc<dyn crate::hooks::GameHooks + Send>> {
        match &self.hooks.0 {
            Some(h) if h.wants(kind) => Some(std::sync::Arc::clone(h)),
            _ => None,
        }
    }

    /// The UUID and type of `id` as the dropper of an item it drops on its own (Bukkit's
    /// `EntityDropItemEvent`, [`crate::survival::Effect::DropItem`]).
    pub fn dropper(&self, id: EntityId) -> Option<(u128, soulshale_data::entity::EntityTypeId)> {
        self.store.get(id).map(|e| (e.uuid(), e.kind()))
    }

    /// `addFreshEntity`'s spawn event (`crate::hooks::EventKind::EntitySpawn`) of an entity just
    /// added with a reason of `crate::hooks::codes::spawn_reason`; `parent` is the parent or spawner
    /// entity (0 for none). `level` is the level these entities were taken out of (plugins
    /// read its blocks and chunks); use [`crate::level::Level::spawned`] while they are in it.
    /// A cancelled spawn removes the entity again (it was never sent to a client). Returns
    /// whether the entity stays. Without listeners one branch.
    pub fn spawned(
        &mut self,
        level: Option<&crate::level::Level>,
        id: EntityId,
        reason: u32,
        parent: u128,
    ) -> bool {
        self.spawned_by(level, id, reason, parent, 0)
    }

    /// [`Self::spawned`] of a boat or minecart `placer` (a player's UUID, 0 for none) placed
    /// from its item: the placer goes with the vehicle's create event.
    pub fn spawned_by(
        &mut self,
        level: Option<&crate::level::Level>,
        id: EntityId,
        reason: u32,
        parent: u128,
        placer: u128,
    ) -> bool {
        let world = crate::hooks::HookWorld {
            level,
            entities: Some(self),
            player: None,
            attributes: None,
        };
        if self.spawn_event_by(world, id, reason, parent, placer) {
            self.added_fresh(id, reason);
            return true;
        }
        self.despawn_unspawned(id);
        false
    }

    /// Whether plugins are loaded in this world.
    #[inline]
    pub(crate) fn has_hooks(&self) -> bool {
        self.hooks.0.is_some()
    }

    /// The create event (`crate::hooks::EventKind::VehicleCreate`) of a boat or minecart `id`
    /// about to enter the world by any `addFreshEntity` (its item, a dispenser, `/summon`, a
    /// structure, a plugin), before its spawn event; `placer` is the player who placed it (0 for
    /// none). Whether it may stay; other entities and no listener: `true` at one branch.
    fn vehicle_created(
        &self,
        world: crate::hooks::HookWorld<'_>,
        id: EntityId,
        placer: u128,
    ) -> bool {
        let Some(hooks) = self.hooks_for(crate::hooks::EventKind::VehicleCreate) else {
            return true;
        };
        let Some(e) = self.store.get(id) else {
            return true;
        };
        let kind = e.kind();
        if crate::vehicle::BoatKind::of(kind).is_none()
            && crate::minecart::MinecartKind::of(kind).is_none()
        {
            return true;
        }
        crate::inventory_events::vehicle_create(&*hooks, world, e.uuid(), kind.name(), placer)
    }

    /// The spawn event of [`Self::spawned`] with what plugins may read; whether the entity may
    /// stay (the caller removes it otherwise).
    pub(crate) fn spawn_event(
        &self,
        world: crate::hooks::HookWorld<'_>,
        id: EntityId,
        reason: u32,
        parent: u128,
    ) -> bool {
        self.spawn_event_by(world, id, reason, parent, 0)
    }

    /// [`Self::spawn_event`] with the `placer` of a vehicle ([`Self::spawned_by`]).
    fn spawn_event_by(
        &self,
        world: crate::hooks::HookWorld<'_>,
        id: EntityId,
        reason: u32,
        parent: u128,
        placer: u128,
    ) -> bool {
        if !self.vehicle_created(world, id, placer) {
            return false;
        }
        let Some(hooks) = self.hooks_for(crate::hooks::EventKind::EntitySpawn) else {
            return true;
        };
        let Some(e) = self.store.get(id) else {
            return false;
        };
        if e.kind() == ids::PLAYER {
            return true;
        }
        let r = e.rot();
        let mut ev = crate::hooks::Event {
            entity: e.uuid(),
            entity_type: e.kind().name().to_owned(),
            cause: reason,
            other: parent,
            to: crate::hooks::Place::looking(e.pos(), r.y_rot, r.x_rot),
            ..crate::hooks::Event::new(crate::hooks::EventKind::EntitySpawn)
        };
        hooks.event(world, &mut ev);
        !ev.cancelled
    }

    /// A projectile just added by `shooter` (`Projectile.spawnProjectile`): the spawn event
    /// (`crate::hooks::codes::spawn_reason::DEFAULT`), then the launch event
    /// (`crate::hooks::EventKind::ProjectileLaunch`); `level` as in [`Self::spawned`]. Either
    /// cancelled removes the projectile again. Returns whether it stays. Without listeners two
    /// branches.
    pub fn launched(
        &mut self,
        level: Option<&crate::level::Level>,
        id: EntityId,
        shooter: Option<EntityId>,
    ) -> bool {
        let shooter = shooter
            .and_then(|s| self.store.get(s))
            .map_or(0, |e| e.uuid());
        if !self.spawned(
            level,
            id,
            crate::hooks::codes::spawn_reason::DEFAULT,
            shooter,
        ) {
            return false;
        }
        let Some(hooks) = self.hooks_for(crate::hooks::EventKind::ProjectileLaunch) else {
            return true;
        };
        let Some(e) = self.store.get(id) else {
            return false;
        };
        let mut ev = crate::hooks::Event {
            entity: e.uuid(),
            entity_type: e.kind().name().to_owned(),
            other: shooter,
            to: crate::hooks::Place::at(e.pos()),
            ..crate::hooks::Event::new(crate::hooks::EventKind::ProjectileLaunch)
        };
        let world = crate::hooks::HookWorld {
            level,
            entities: Some(self),
            player: None,
            attributes: None,
        };
        hooks.event(world, &mut ev);
        if ev.cancelled {
            self.despawn_unspawned(id);
            return false;
        }
        true
    }

    /// The transform event (`crate::hooks::EventKind::EntityTransform`, `convertTo`) of `id`
    /// about to become an entity of `into` with the UUID `new_uuid`, for a reason of
    /// `crate::hooks::codes::transform_reason`. Returns whether it may (`false`: it stays as it is).
    /// Without listeners one branch.
    pub fn transforming(
        &self,
        id: EntityId,
        into: EntityTypeId,
        new_uuid: u128,
        reason: u32,
    ) -> bool {
        let Some(hooks) = self.hooks_for(crate::hooks::EventKind::EntityTransform) else {
            return true;
        };
        let Some(e) = self.store.get(id) else {
            return true;
        };
        let mut ev = crate::hooks::Event {
            entity: e.uuid(),
            entity_type: e.kind().name().to_owned(),
            key: into.name().to_owned(),
            other: new_uuid,
            cause: reason,
            ..crate::hooks::Event::new(crate::hooks::EventKind::EntityTransform)
        };
        hooks.event(crate::hooks::HookWorld::entities(self), &mut ev);
        !ev.cancelled
    }

    /// Adds a player entity.
    pub fn spawn_player(
        &mut self,
        network_ids: &NetworkIds,
        uuid: u128,
        pos: Vec3,
        rot: Rotation,
        data: PlayerData,
    ) -> EntityId {
        self.spawn_player_as(network_ids.next(), uuid, pos, rot, data)
    }

    /// Adds a player entity with a given network id (a respawned player keeps its id).
    pub fn spawn_player_as(
        &mut self,
        network_id: soulshale_world::entity::NetworkId,
        uuid: u128,
        pos: Vec3,
        rot: Rotation,
        data: PlayerData,
    ) -> EntityId {
        let mut new = NewEntity::new(ids::PLAYER, network_id, uuid, pos);
        new.rot = rot;
        let id = self.spawn_with(new, |kinds, id| kinds.players.push(id, data));
        self.by_network_id.insert(network_id.0, id);
        self.players_by_uuid.insert(uuid, id);
        id
    }

    /// Adds an item entity (`new ItemEntity`): a random yaw like Vanilla's constructor.
    pub fn spawn_item(
        &mut self,
        network_id: NetworkId,
        uuid: u128,
        pos: Vec3,
        velocity: Vec3,
        y_rot: f32,
        data: ItemData,
    ) -> EntityId {
        let mut new = NewEntity::new(ids::ITEM, network_id, uuid, pos);
        new.velocity = velocity;
        new.rot = Rotation {
            y_rot,
            x_rot: 0.0,
            y_head_rot: y_rot,
        };
        let id = self.spawn_with(new, |kinds, id| kinds.items.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// Adds a falling block entity.
    pub fn spawn_falling_block(&mut self, new: NewEntity, data: FallingBlockData) -> EntityId {
        let id = self.spawn_with(new, |kinds, id| kinds.falling_blocks.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The falling block data of an entity.
    #[inline]
    pub fn falling_block(&self, id: EntityId) -> Option<&FallingBlockData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::FALLING_BLOCK)
            .then(|| self.kinds.falling_blocks.get(loc.kind_row))
            .flatten()
    }

    /// The falling block data of an entity, mutably.
    #[inline]
    pub fn falling_block_mut(&mut self, id: EntityId) -> Option<&mut FallingBlockData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::FALLING_BLOCK {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.falling_blocks.get_mut(row)
    }

    /// Adds a mob.
    pub fn spawn_mob(&mut self, new: NewEntity, data: MobData) -> EntityId {
        let network_id = new.network_id.0;
        let parts = if data.kind == crate::mob::Kind::EnderDragon {
            8
        } else {
            0
        };
        let waypoint = crate::effect::living::has_waypoint_range(&data);
        let id = self.spawn_with(new, |kinds, id| kinds.mobs.push(id, data));
        if waypoint {
            self.waypoint_mobs.insert(id);
        }
        self.by_network_id.insert(network_id, id);
        for i in 1..=parts {
            self.by_network_id.insert(network_id.wrapping_add(i), id);
        }
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// Adds an arrow.
    pub fn spawn_arrow(&mut self, new: NewEntity, data: ArrowData) -> EntityId {
        let id = self.spawn_with(new, |kinds, id| kinds.arrows.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// Adds a projectile of the missile store.
    pub fn spawn_missile(
        &mut self,
        new: NewEntity,
        data: crate::mob::missile::MissileData,
    ) -> EntityId {
        let network_id = new.network_id.0;
        let id = self.spawn_with(new, |kinds, id| kinds.missiles.push(id, data));
        // Players hit fireballs, wind charges and shulker bullets.
        self.by_network_id.insert(network_id, id);
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The missile data of an entity.
    #[inline]
    pub fn missile(&self, id: EntityId) -> Option<&crate::mob::missile::MissileData> {
        let loc = self.store.loc(id)?;
        if !crate::mob::missile::is_missile_kind(loc.kind) {
            return None;
        }
        self.kinds.missiles.get(loc.kind_row)
    }

    /// The missile data of an entity, mutably.
    #[inline]
    pub fn missile_mut(&mut self, id: EntityId) -> Option<&mut crate::mob::missile::MissileData> {
        let loc = self.store.loc(id)?;
        if !crate::mob::missile::is_missile_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.missiles.get_mut(row)
    }

    /// Adds a special entity (see [`crate::mob::boss::special`]).
    pub fn spawn_special(&mut self, new: NewEntity, data: SpecialData) -> EntityId {
        let network_id = new.network_id.0;
        let id = self.spawn_with(new, |kinds, id| kinds.specials.push(id, data));
        // End crystals are attacked by players.
        self.by_network_id.insert(network_id, id);
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The special data of an entity.
    #[inline]
    pub fn special(&self, id: EntityId) -> Option<&SpecialData> {
        let loc = self.store.loc(id)?;
        if !is_special_kind(loc.kind) {
            return None;
        }
        self.kinds.specials.get(loc.kind_row)
    }

    /// The special data of an entity, mutably.
    #[inline]
    pub fn special_mut(&mut self, id: EntityId) -> Option<&mut SpecialData> {
        let loc = self.store.loc(id)?;
        if !is_special_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.specials.get_mut(row)
    }

    /// `addEffect` on a living entity (player or mob) from outside its tick (bosses, block
    /// entities): `canBeAffected` and the kinds that refuse every effect are checked here,
    /// `can_be_affected` is an extra verdict of the caller. The client packets, flags and
    /// attributes follow with the entity's next tick. Returns whether it was added or changed.
    pub fn add_effect(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        id: EntityId,
        effect: crate::effect::EffectInstance,
        can_be_affected: bool,
    ) -> bool {
        can_be_affected && crate::effect::living::add_detached(game_data, self, id, effect)
    }

    /// The active effects of a living entity (player or mob), mutably (`removeEffect`,
    /// `removeAllEffects`); the packets and attributes follow with the entity's next tick.
    #[inline]
    pub fn effects_mut(&mut self, id: EntityId) -> Option<&mut crate::effect::ActiveEffects> {
        if self.mob(id).is_some() {
            return self.mob_mut(id).map(|m| &mut m.effects);
        }
        self.player_mut(id).map(|p| &mut p.survival.effects)
    }

    /// The active effects of a living entity (player or mob).
    #[inline]
    pub fn effects(&self, id: EntityId) -> Option<&crate::effect::ActiveEffects> {
        if let Some(m) = self.mob(id) {
            return Some(&m.effects);
        }
        self.player(id).map(|p| &p.survival.effects)
    }

    /// The mob data of an entity.
    #[inline]
    pub fn mob(&self, id: EntityId) -> Option<&MobData> {
        let loc = self.store.loc(id)?;
        if !is_mob_kind(loc.kind) {
            return None;
        }
        self.kinds.mobs.get(loc.kind_row)
    }

    /// The mob data of an entity, mutably.
    #[inline]
    pub fn mob_mut(&mut self, id: EntityId) -> Option<&mut MobData> {
        let loc = self.store.loc(id)?;
        if !is_mob_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.mobs.get_mut(row)
    }

    /// The arrow data of an entity.
    #[inline]
    pub fn arrow(&self, id: EntityId) -> Option<&ArrowData> {
        let loc = self.store.loc(id)?;
        crate::mob::projectile::is_arrow_kind(loc.kind)
            .then(|| self.kinds.arrows.get(loc.kind_row))
            .flatten()
    }

    /// The arrow data of an entity, mutably.
    #[inline]
    pub fn arrow_mut(&mut self, id: EntityId) -> Option<&mut ArrowData> {
        let loc = self.store.loc(id)?;
        if !crate::mob::projectile::is_arrow_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.arrows.get_mut(row)
    }

    /// The entity with a network id: mobs, players, boats, minecarts and leash knots.
    pub fn by_network_id(&self, network_id: i32) -> Option<EntityId> {
        self.by_network_id
            .get(&network_id)
            .copied()
            .filter(|&id| self.store.contains(id))
    }

    /// Adds a primed TNT entity.
    pub fn spawn_primed_tnt(&mut self, new: NewEntity, data: PrimedTntData) -> EntityId {
        let id = self.spawn_with(new, |kinds, id| kinds.primed_tnts.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// Adds an area effect cloud.
    pub fn spawn_cloud(
        &mut self,
        new: NewEntity,
        data: crate::effect::cloud::CloudData,
    ) -> EntityId {
        let id = self.spawn_with(new, |kinds, id| kinds.clouds.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The area effect cloud data of an entity.
    #[inline]
    pub fn cloud(&self, id: EntityId) -> Option<&crate::effect::cloud::CloudData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::AREA_EFFECT_CLOUD)
            .then(|| self.kinds.clouds.get(loc.kind_row))
            .flatten()
    }

    /// The area effect cloud data of an entity, mutably.
    #[inline]
    pub fn cloud_mut(&mut self, id: EntityId) -> Option<&mut crate::effect::cloud::CloudData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::AREA_EFFECT_CLOUD {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.clouds.get_mut(row)
    }

    /// The primed TNT data of an entity.
    #[inline]
    pub fn primed_tnt(&self, id: EntityId) -> Option<&PrimedTntData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::TNT)
            .then(|| self.kinds.primed_tnts.get(loc.kind_row))
            .flatten()
    }

    /// The primed TNT data of an entity, mutably.
    #[inline]
    pub fn primed_tnt_mut(&mut self, id: EntityId) -> Option<&mut PrimedTntData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::TNT {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.primed_tnts.get_mut(row)
    }

    /// The tags of an entity (`entityTags`).
    pub fn tags_of(&self, id: EntityId) -> &[String] {
        self.kinds_of(id)
            .and_then(|p| p.tags.get(&id))
            .map_or(&[], Vec::as_slice)
    }

    /// The `Tags` list of an entity's data (`List.copyOf(tags)` of Vanilla's `HashSet`):
    /// `None` without tags.
    pub fn tags_nbt(&self, id: EntityId) -> Option<soulshale_nbt::Tag> {
        let tags = self.tags_of(id);
        if tags.is_empty() {
            return None;
        }
        Some(soulshale_nbt::Tag::List(soulshale_nbt::List(
            java_hash_set_order(tags)
                .into_iter()
                .map(|t| soulshale_nbt::Tag::String(t.clone()))
                .collect(),
        )))
    }

    /// Replaces the tags of an entity.
    pub fn set_tags(&mut self, id: EntityId, tags: Vec<String>) {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return;
        };
        if tags.is_empty() {
            kinds.tags.remove(&id);
        } else {
            kinds.tags.insert(id, tags);
        }
    }

    /// The plugins' persistent data of an entity (`BukkitValues`), if it has any.
    #[inline]
    pub fn persistent_data(&self, id: EntityId) -> Option<&soulshale_nbt::Compound> {
        self.kinds_of(id)?
            .persistent
            .get(&id)
            .filter(|d| !d.is_empty())
    }

    /// The plugins' persistent data of a live entity, for changing (created empty).
    #[inline]
    pub fn persistent_data_mut(&mut self, id: EntityId) -> Option<&mut soulshale_nbt::Compound> {
        Some(self.kinds_of_mut(id)?.persistent.entry(id).or_default())
    }

    /// `Entity.customData` of an entity (NBT `data`), if it has any.
    #[inline]
    pub fn custom_data(&self, id: EntityId) -> Option<&soulshale_nbt::Compound> {
        self.extra(id).and_then(|x| x.data.as_ref())
    }

    /// Replaces `Entity.customData` of an entity (loading, `custom_data` of the item it was
    /// made from).
    pub fn set_custom_data(&mut self, id: EntityId, data: Option<soulshale_nbt::Compound>) {
        let mut extra = self.extra(id).cloned().unwrap_or_default();
        extra.data = data.filter(|d| !d.is_empty());
        self.set_extra(id, extra);
    }

    /// Replaces the plugins' persistent data of an entity (loading, travelling).
    pub fn set_persistent_data(&mut self, id: EntityId, data: Option<soulshale_nbt::Compound>) {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return;
        };
        match data.filter(|d| !d.is_empty()) {
            Some(data) => {
                kinds.persistent.insert(id, data);
            }
            None => {
                kinds.persistent.remove(&id);
            }
        }
    }

    /// The keys of another server ([`foreign_entity_key`]) an entity was loaded with.
    #[inline]
    pub fn foreign_data(&self, id: EntityId) -> Option<&soulshale_nbt::Compound> {
        self.kinds_of(id)?.foreign.get(&id)
    }

    /// Replaces the keys of another server an entity keeps (loading).
    pub fn set_foreign_data(&mut self, id: EntityId, mut data: soulshale_nbt::Compound) {
        if !self.store.contains(id) {
            return;
        }
        self.load_spawn_info(id, &mut data);
        if data.is_empty() {
            if let Some(kinds) = self.kinds_of_mut(id) {
                kinds.foreign.remove(&id);
            }
        } else {
            self.load_paper(id, &data);
            if let Some(kinds) = self.kinds_of_mut(id) {
                kinds.foreign.insert(id, data);
            }
        }
    }

    /// The rare NBT state of an entity.
    #[inline]
    pub fn extra(&self, id: EntityId) -> Option<&EntityExtra> {
        self.kinds_of(id)?.extras.get(&id)
    }

    /// The rare NBT state of an entity, mutably.
    #[inline]
    pub fn extra_mut(&mut self, id: EntityId) -> Option<&mut EntityExtra> {
        self.kinds_of_mut(id)?.extras.get_mut(&id)
    }

    /// Replaces the rare NBT state of an entity.
    pub fn set_extra(&mut self, id: EntityId, extra: EntityExtra) {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return;
        };
        if extra == EntityExtra::default() {
            kinds.extras.remove(&id);
        } else {
            kinds.extras.insert(id, extra);
        }
    }

    /// `addTag`: false when the entity has it or already has 1024 tags.
    pub fn add_tag(&mut self, id: EntityId, tag: &str) -> bool {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return false;
        };
        let tags = kinds.tags.entry(id).or_default();
        if tags.len() >= 1024 || tags.iter().any(|t| t == tag) {
            return false;
        }
        tags.push(tag.to_owned());
        true
    }

    /// `removeTag`.
    pub fn remove_tag(&mut self, id: EntityId, tag: &str) -> bool {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return false;
        };
        let Some(tags) = kinds.tags.get_mut(&id) else {
            return false;
        };
        let before = tags.len();
        tags.retain(|t| t != tag);
        let removed = tags.len() != before;
        if tags.is_empty() {
            kinds.tags.remove(&id);
        }
        removed
    }

    /// Adds an experience orb.
    pub fn spawn_experience_orb(&mut self, new: NewEntity, data: ExperienceOrbData) -> EntityId {
        let id = self.spawn_with(new, |kinds, id| kinds.experience_orbs.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The experience orb data of an entity.
    #[inline]
    pub fn experience_orb(&self, id: EntityId) -> Option<&ExperienceOrbData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::EXPERIENCE_ORB)
            .then(|| self.kinds.experience_orbs.get(loc.kind_row))
            .flatten()
    }

    /// The experience orb data of an entity, mutably.
    #[inline]
    pub fn experience_orb_mut(&mut self, id: EntityId) -> Option<&mut ExperienceOrbData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::EXPERIENCE_ORB {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.experience_orbs.get_mut(row)
    }

    /// Adds a decoration entity (players hit and use them by network id).
    pub fn spawn_decor(&mut self, new: NewEntity, data: crate::decoration::Decor) -> EntityId {
        let network_id = new.network_id.0;
        let id = self.spawn_with(new, |kinds, id| kinds.decor.push(id, data));
        self.by_network_id.insert(network_id, id);
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The decoration data of an entity.
    #[inline]
    pub fn decor(&self, id: EntityId) -> Option<&crate::decoration::Decor> {
        let loc = self.store.loc(id)?;
        if !crate::decoration::is_decor_kind(loc.kind) {
            return None;
        }
        self.kinds.decor.get(loc.kind_row)
    }

    /// The decoration data of an entity, mutably.
    #[inline]
    pub fn decor_mut(&mut self, id: EntityId) -> Option<&mut crate::decoration::Decor> {
        let loc = self.store.loc(id)?;
        if !crate::decoration::is_decor_kind(loc.kind) {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.decor.get_mut(row)
    }

    /// Whether entities of `kind` have a kind store (a bare core entity of such a kind would
    /// alias another entity's data).
    pub fn has_kind_store(kind: EntityTypeId) -> bool {
        kinds::KindStore::of(kind).is_some()
    }

    /// Adds a lightning bolt.
    pub fn spawn_bolt(
        &mut self,
        new: NewEntity,
        data: crate::lightning::LightningData,
    ) -> EntityId {
        let id = self.spawn_with(new, |kinds, id| kinds.bolts.push(id, data));
        crate::gameplay_actions::added_to_world(self, id);
        id
    }

    /// The lightning bolt data of an entity.
    #[inline]
    pub fn bolt(&self, id: EntityId) -> Option<&crate::lightning::LightningData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LIGHTNING_BOLT {
            return None;
        }
        self.kinds.bolts.get(loc.kind_row)
    }

    /// The lightning bolt data of an entity, mutably.
    #[inline]
    pub fn bolt_mut(&mut self, id: EntityId) -> Option<&mut crate::lightning::LightningData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LIGHTNING_BOLT {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.bolts.get_mut(row)
    }

    /// Removes an entity of any kind together with its kind data: it is destroyed (killed or
    /// discarded, [`Entities::take_destroyed`]).
    pub fn despawn(&mut self, id: EntityId) -> Option<Removed> {
        self.despawn_for(id, crate::gameplay_actions::remove_cause::DISCARD)
    }

    /// [`Entities::despawn`] for `cause` (`remove_cause`: picked up, died), as plugins see it.
    pub fn despawn_for(&mut self, id: EntityId, cause: u32) -> Option<Removed> {
        if let Some(e) = self.store.get(id)
            && e.kind() != ids::PLAYER
        {
            self.destroyed.push(e.uuid());
        }
        crate::gameplay_actions::removed_from_world(self, id, cause);
        self.take_out(id)
    }

    /// [`Entities::despawn`] of an entity whose spawn a plugin cancelled: it never was in the
    /// world, so plugins see no removal (as on Paper).
    pub fn despawn_unspawned(&mut self, id: EntityId) -> Option<Removed> {
        if let Some(e) = self.store.get(id)
            && e.kind() != ids::PLAYER
        {
            self.destroyed.push(e.uuid());
        }
        self.leaving(id, false);
        self.take_out(id)
    }

    /// [`Entities::despawn`] of a mob marked removed after its tick: killed (after the death
    /// animation) at no health, else discarded.
    pub fn despawn_removed_mob(&mut self, id: EntityId) -> Option<Removed> {
        let dead = self.mob(id).is_some_and(|m| m.health <= 0.0 || m.killed);
        let cause = if dead {
            crate::gameplay_actions::remove_cause::DEATH
        } else if self.mob(id).is_some_and(|m| m.despawned) {
            crate::gameplay_actions::remove_cause::DESPAWN
        } else {
            crate::gameplay_actions::remove_cause::DISCARD
        };
        self.despawn_for(id, cause)
    }

    /// A mob's `invulnerableDuration`: Vanilla's 20 unless a plugin changed it.
    pub fn max_damage_cooldown_of(&self, id: EntityId) -> i32 {
        self.kinds_of(id)
            .filter(|p| !p.max_damage_cooldown.is_empty())
            .and_then(|p| p.max_damage_cooldown.get(&id).copied())
            .unwrap_or(20)
    }

    /// [`Entities::despawn`] of an entity that lives on elsewhere (unloaded into its chunk,
    /// moved to another world): it keeps its scores.
    pub fn despawn_kept(&mut self, id: EntityId) -> Option<Removed> {
        crate::gameplay_actions::removed_from_world(
            self,
            id,
            crate::gameplay_actions::remove_cause::UNLOAD,
        );
        self.take_out(id)
    }

    fn take_out(&mut self, id: EntityId) -> Option<Removed> {
        if !self.npcs.is_empty()
            && let Some(npc) = self.npcs.remove(&id)
            && npc.player.is_some()
            && let Some(e) = self.store.get(id)
        {
            self.npcs_gone.push(e.uuid());
        }
        self.unlink(id);
        let removed = self.store.despawn(id)?;
        self.leaving(id, true);
        self.kinds.forget(id);
        if !self.plugin_goals.is_empty() {
            // Dropping them frees the plugins' data.
            self.plugin_goals.remove_mob(id);
        }
        if self.by_network_id.get(&removed.network_id.0) == Some(&id) {
            self.by_network_id.remove(&removed.network_id.0);
            if removed.kind == ids::ENDER_DRAGON {
                for i in 1..=8 {
                    self.by_network_id
                        .remove(&removed.network_id.0.wrapping_add(i));
                }
            }
        }
        let moved = self.kinds.remove_kind_row(removed.kind, removed.kind_row);
        if let Some(moved) = moved {
            self.store.set_kind_row(moved, removed.kind_row);
        }
        Some(removed)
    }

    /// Removes a player entity and returns its player data (respawn moves it to a new entity).
    pub fn despawn_player(&mut self, id: EntityId) -> Option<(Removed, PlayerData)> {
        let entity = self.store.get(id)?;
        if entity.kind() != ids::PLAYER {
            return None;
        }
        let uuid = entity.uuid();
        self.unlink(id);
        let removed = self.store.despawn(id)?;
        self.leaving(id, true);
        self.kinds.forget_player(id);
        if self.by_network_id.get(&removed.network_id.0) == Some(&id) {
            self.by_network_id.remove(&removed.network_id.0);
        }
        if self.players_by_uuid.get(&uuid) == Some(&id) {
            self.players_by_uuid.remove(&uuid);
        }
        let now = self.game_time;
        self.departed
            .retain(|_, &mut (_, left)| now.wrapping_sub(left) < DEPARTED_TICKS);
        self.departed.insert(id, (uuid, now));
        let (data, moved) = self.kinds.players.swap_remove(removed.kind_row)?;
        if let Some(moved) = moved {
            self.store.set_kind_row(moved, removed.kind_row);
        }
        Some((removed, data))
    }

    /// The UUID of a player that left this world for another one as `id` (see
    /// [`Entities::despawn_player`]); `None` for players still here and other ids.
    pub fn departed_uuid(&self, id: EntityId) -> Option<u128> {
        self.departed.get(&id).map(|&(uuid, _)| uuid)
    }

    /// Drops the riding and leash links of a removed entity (`ejectPassengers`,
    /// `removeVehicle`, `dropLeash`); clients learn it from the removal itself.
    fn unlink(&mut self, id: EntityId) {
        if self.riding_is_empty() && !self.any_leashes() {
            return;
        }
        self.remove_passenger(id);
        let passengers: Vec<EntityId> = self.passengers_of(id).to_vec();
        for p in passengers {
            self.remove_passenger(p);
        }
        self.remove_leash(id);
    }

    /// The player entity with a UUID.
    pub fn player_by_uuid(&self, uuid: u128) -> Option<EntityId> {
        self.players_by_uuid
            .get(&uuid)
            .copied()
            .filter(|&id| self.store.contains(id))
    }

    /// The player data of an entity, `None` if it is no (live) player.
    #[inline]
    pub fn player(&self, id: EntityId) -> Option<&PlayerData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::PLAYER {
            return None;
        }
        self.kinds.players.get(loc.kind_row)
    }

    /// The player data of an entity, mutably.
    #[inline]
    pub fn player_mut(&mut self, id: EntityId) -> Option<&mut PlayerData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::PLAYER {
            return None;
        }
        self.kinds.players.get_mut(loc.kind_row)
    }
}

/// The tick loop's check of an entity in the tick order (`ServerLevel.tick`): players always
/// tick, other entities only in entity ticking range (`inEntityTickingRange`).
pub fn in_ticking_range(level: &crate::level::Level, id: EntityId) -> bool {
    level.entities.store.get(id).is_some_and(|entity| {
        entity.kind() == ids::PLAYER || {
            let pos = entity.pos();
            let chunk = soulshale_base::ChunkPos::new(
                soulshale_base::math::floor(pos.x) >> 4,
                soulshale_base::math::floor(pos.z) >> 4,
            );
            level.chunks.in_entity_ticking_range(chunk)
        }
    })
}

/// `ServerLevel.isPositionEntityTicking`: the entities of the chunk at `pos` tick
/// (`canPositionTick`) and it is in simulation distance (`inEntityTickingRange`).
pub fn is_position_entity_ticking(
    chunks: &soulshale_world::chunks::Chunks,
    store: &EntityStore,
    pos: Vec3,
) -> bool {
    let (x, z) = (
        soulshale_base::math::floor(pos.x) >> 4,
        soulshale_base::math::floor(pos.z) >> 4,
    );
    store.is_chunk_ticking(x, z)
        && chunks.in_entity_ticking_range(soulshale_base::ChunkPos::new(x, z))
}

/// `isPushable` of an entity in the mob store (`LivingEntity.isPushable` and the kinds'
/// overrides): a living entity outside entity-ticking chunks is not pushed and pushes nobody
/// in the others' `pushEntities`. A climbing spider (`Spider.onClimbable`) is not pushable
/// either; a `#climbable` block at the feet is the caller's (only the ticking mob checks it).
pub fn mob_pushable(
    chunks: &soulshale_world::chunks::Chunks,
    ents: &Entities,
    id: EntityId,
    m: &MobData,
) -> bool {
    use crate::mob::Kind;
    match m.kind {
        Kind::ArmorStand | Kind::Bat => false,
        Kind::Parrot => true,
        // `AbstractHorse.isPushable`: not while carrying someone.
        k if k.is_abstract_horse() => ents.passengers_of(id).is_empty(),
        k => {
            m.is_alive()
                && !(matches!(k, Kind::Spider | Kind::CaveSpider) && m.climbing)
                && ents
                    .store
                    .get(id)
                    .is_some_and(|e| is_position_entity_ticking(chunks, &ents.store, e.pos()))
                && (k != Kind::Creaking || crate::mob::fam::mount::creaking::can_move(m))
                && (k != Kind::Warden
                    || !crate::mob::boss::warden::is_digging_or_emerging(ents, id))
        }
    }
}

/// `LivingEntity.push(Entity)` does nothing while the entity sleeps (`isSleeping`: a villager
/// in bed, a sleeping fox, a player in bed): another's `doPush` moves neither of them.
pub fn ignores_pushes(ents: &Entities, id: EntityId) -> bool {
    if let Some(m) = ents.mob(id) {
        return crate::mob::fam::village::villager::is_villager_sleeping(m)
            || crate::mob::fam::companion::fox::is_sleeping(m);
    }
    ents.player(id)
        .is_some_and(|p| p.survival.sleeping_pos.is_some())
}

/// Whether entities of `kind` keep their data in the mob store.
#[inline]
pub fn is_mob_kind(kind: EntityTypeId) -> bool {
    crate::mob::Kind::of(kind).is_some()
}

/// `tickNonPassenger` of the non-player entity kinds that tick: the one dispatch the world tick
/// and the scenario world share.
pub fn tick_entity(level: &mut crate::level::Level, id: EntityId, kind: EntityTypeId) {
    if kind == ids::FALLING_BLOCK {
        crate::block::falling::tick_entity(level, id);
    } else if kind == ids::TNT {
        crate::block::tnt::tick_entity(level, id);
    } else if kind == ids::EXPERIENCE_ORB {
        crate::experience_orb::tick_entity(level, id);
    }
}

impl Entities {
    /// The item data of an entity, `None` if it is no (live) item entity.
    #[inline]
    pub fn item(&self, id: EntityId) -> Option<&ItemData> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::ITEM)
            .then(|| self.kinds.items.get(loc.kind_row))
            .flatten()
    }

    /// The item data of an entity, mutably.
    #[inline]
    pub fn item_mut(&mut self, id: EntityId) -> Option<&mut ItemData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::ITEM {
            return None;
        }
        let row = loc.kind_row;
        self.kinds.items.get_mut(row)
    }
}

/// The iteration order of a Java `HashSet<String>` filled in the order of `items`: by the
/// bucket of the spread `String.hashCode` in a table of the capacity the size needs (16,
/// doubled past three quarters), then in insertion order.
pub fn java_hash_set_order(items: &[String]) -> Vec<&String> {
    let mut out: Vec<&String> = items.iter().collect();
    java_hash_order_by(&mut out, |s| s.as_str());
    out
}

/// Sorts `items` (in insertion order) into the iteration order of a Java `HashMap` or
/// `HashSet` keyed by the string `key` gives ([`java_hash_set_order`]).
pub fn java_hash_order_by<T>(items: &mut [T], key: impl Fn(&T) -> &str) {
    java_hash_order_by_code(items, |item| {
        soulshale_base::math::java_string_hash(key(item))
    });
}

/// [`java_hash_order_by`] with the keys' `hashCode`.
pub fn java_hash_order_by_code<T>(items: &mut [T], hash_code: impl Fn(&T) -> i32) {
    java_hash_order_sized(items, items.len(), hash_code);
}

/// [`java_hash_order_by_code`] for `items` of a `HashMap` that held up to `entries` entries
/// (its table never shrinks).
pub fn java_hash_order_sized<T>(items: &mut [T], entries: usize, hash_code: impl Fn(&T) -> i32) {
    let mut capacity: usize = 16;
    while entries.max(items.len()) > capacity / 4 * 3 {
        capacity *= 2;
    }
    let bucket = |h: i32| {
        let h = u32::from_ne_bytes(h.to_ne_bytes());
        usize::try_from(h ^ (h >> 16)).unwrap_or(0) & (capacity - 1)
    };
    items.sort_by_key(|item| bucket(hash_code(item)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_world::entity::NetworkId;

    #[test]
    fn players_ride_in_front() {
        let mut ents = Entities::new();
        let mut add = |kind, n| {
            ents.store
                .spawn(NewEntity::new(kind, NetworkId(n), 0, Vec3::ZERO), |_| 0)
        };
        let (v, mob, player) = (add(ids::PIG, 1), add(ids::PIG, 2), add(ids::PLAYER, 3));
        ents.add_passenger(mob, v, false);
        assert!(ents.player_goes_first(v));
        ents.add_passenger(player, v, true);
        assert!(!ents.player_goes_first(v));
        assert_eq!(ents.passengers_of(v), &[player, mob]);
        assert_eq!(ents.remove_passenger(player), Some(v));
        assert_eq!(ents.passengers_of(v), &[mob]);
        assert_eq!(ents.remove_passenger(mob), Some(v));
        assert!(ents.riding_is_empty());
    }
}
