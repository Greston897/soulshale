//! One partition's kind data and side state ([`KindPart`]).

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_world::entity::{Dense, EntityId, RowOrder};

use soulshale_data::entity::{EntityTypeId, ids};

use super::players::KindRows;
use super::{EntityExtra, FallingBlockData, KnotData, PrimedTntData, is_mob_kind};
use crate::experience_orb::ExperienceOrbData;
use crate::item_entity::ItemData;
use crate::mob::MobData;
use crate::mob::boss::special::{SpecialData, is_special_kind};
use crate::mob::projectile::ArrowData;

/// The kind stores and the side state of the entities of one partition of
/// [`super::Entities`]: everything of an entity besides its core columns, which live in the
/// store's partition with the same index. Side maps are keyed by the entity and hold only the
/// entities that have such state.
#[derive(Debug, Default)]
pub struct KindPart {
    /// Player kind data.
    pub players: super::players::PlayerRows,
    /// Item entity kind data.
    pub items: Dense<ItemData>,
    /// Falling block kind data.
    pub falling_blocks: Dense<FallingBlockData>,
    /// Mob kind data (every type with a [`crate::mob::Kind`]).
    pub mobs: Dense<MobData>,
    /// Arrow kind data.
    pub arrows: Dense<ArrowData>,
    /// Primed TNT kind data.
    pub primed_tnts: Dense<PrimedTntData>,
    /// Area effect cloud kind data.
    pub clouds: Dense<crate::effect::cloud::CloudData>,
    /// Experience orb kind data.
    pub experience_orbs: Dense<ExperienceOrbData>,
    /// Kind data of the bosses' non-living entities (skulls, crystals, fireballs).
    pub specials: Dense<SpecialData>,
    /// Boat kind data (every type of [`crate::vehicle::BoatKind`]).
    pub boats: Dense<crate::vehicle::BoatData>,
    /// Leash knot kind data.
    pub knots: Dense<KnotData>,
    /// Projectile kind data besides arrows (every type of [`crate::mob::missile::MissileKind`]).
    pub missiles: Dense<crate::mob::missile::MissileData>,
    /// Minecart kind data (every type of [`crate::minecart::MinecartKind`]).
    pub minecarts: Dense<crate::minecart::MinecartData>,
    /// Lightning bolt kind data.
    pub bolts: Dense<crate::lightning::LightningData>,
    /// Decoration kind data: item frames, paintings, cushions, markers, interactions and
    /// displays (see [`crate::decoration`]).
    pub decor: Dense<crate::decoration::Decor>,
    /// Entity tags (`Entity.tags`) of the entities that have any.
    pub(crate) tags: std::collections::HashMap<EntityId, Vec<String>>,
    /// Plugins' persistent data (`BukkitValues`, as Paper saves it) of the entities that have
    /// any.
    pub(crate) persistent: std::collections::HashMap<EntityId, soulshale_nbt::Compound>,
    /// The keys Paper, Spigot and Bukkit add to saved entities
    /// ([`super::foreign_entity_key`]) of the entities loaded with any: kept as they are and
    /// saved again.
    pub(crate) foreign: std::collections::HashMap<EntityId, soulshale_nbt::Compound>,
    /// The Paper state of the entities a plugin changed ([`super::Entities::paper`]); empty
    /// in a world without any.
    pub(crate) paper: FxHashMap<EntityId, crate::paper_entity::PaperState>,
    /// Why and where entities were added while plugins were loaded
    /// ([`super::Entities::spawn_info`]); empty in a world without plugins.
    pub(crate) spawn_info: FxHashMap<EntityId, crate::paper_extra::SpawnInfo>,
    /// Why experience orbs were added while plugins were loaded
    /// ([`super::Entities::orb_cause`]); empty in a world without plugins.
    pub(crate) orb_info: FxHashMap<EntityId, crate::paper_more::OrbCause>,
    /// `DATA_ARROW_COUNT_ID` and `removeArrowTime` of the mobs with arrows stuck in them
    /// (players keep theirs in their survival state).
    pub stuck_arrows: FxHashMap<EntityId, crate::mob::projectile::StuckArrows>,
    /// The combat trackers of the mobs that took damage (players keep theirs in their
    /// survival state; `recheckStatus` runs when one is recorded to or read).
    pub combat: FxHashMap<EntityId, crate::survival::combat::CombatTracker>,
    /// Rare `Entity` and `Mob` NBT state of the entities that have any.
    pub(crate) extras: std::collections::HashMap<EntityId, EntityExtra>,
    /// `LeashData.angularMomentum` of the leashed entities.
    pub leash_momentum: FxHashMap<EntityId, f64>,
    /// The portal state (`portalProcess`, `portalCooldown`) of the entities besides players
    /// that are in a portal or cool down after one; players keep theirs in their data.
    pub portals: FxHashMap<EntityId, crate::portal::PortalState>,
    /// The mobs a plugin gave other ticks of invulnerability after a full hit than Vanilla's
    /// 20 (`LivingEntity.setMaximumNoDamageTicks`; not saved).
    pub max_damage_cooldown: FxHashMap<EntityId, i32>,
    /// The attributes plugins gave mobs and players beyond their type's
    /// (`Attributable.registerAttribute`; not saved).
    pub registered_attributes: FxHashMap<EntityId, Vec<crate::effect::attribute::Attribute>>,
    /// The equipment of the mobs that held any when a plugin listening to
    /// `EQUIPMENT_CHANGE` last saw them (`lastEquipmentItems`, by `EquipmentSlot` ordinal):
    /// empty while no plugin listens ([`crate::mob::equipment::changed_event`]).
    pub equipment_seen: FxHashMap<EntityId, Box<[crate::item::ItemStack; 8]>>,
    /// The mobs given a path since they last had none or finished one
    /// (`ServerLevel.navigatingMobs` narrowed to those that can react): a block shape change
    /// looks at these only ([`crate::mob::nav::block_shape_changed`]), which also drops those
    /// whose path is gone or done.
    pub(crate) pathing: FxHashSet<EntityId>,
}

/// Calls `$m!` with every kind store as `Variant => field`, in the order kinds are matched
/// ([`KindStore::of`]).
macro_rules! kind_stores {
    ($m:ident) => {
        $m!(
            Players => players,
            Items => items,
            FallingBlocks => falling_blocks,
            Arrows => arrows,
            Mobs => mobs,
            Missiles => missiles,
            Clouds => clouds,
            Specials => specials,
            Tnts => primed_tnts,
            Orbs => experience_orbs,
            Boats => boats,
            Knots => knots,
            Minecarts => minecarts,
            Bolts => bolts,
            Decor => decor
        )
    };
}

/// The kind stores of a partition: one per group of kinds with own data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KindStore {
    Players,
    Items,
    FallingBlocks,
    Arrows,
    Mobs,
    Missiles,
    Clouds,
    Specials,
    Tnts,
    Orbs,
    Boats,
    Knots,
    Minecarts,
    Bolts,
    Decor,
}

impl KindStore {
    /// The kind store of `kind`; `None` for kinds without own data.
    pub(crate) fn of(kind: EntityTypeId) -> Option<KindStore> {
        Some(if kind == ids::PLAYER {
            KindStore::Players
        } else if kind == ids::ITEM {
            KindStore::Items
        } else if kind == ids::FALLING_BLOCK {
            KindStore::FallingBlocks
        } else if crate::mob::projectile::is_arrow_kind(kind) {
            KindStore::Arrows
        } else if is_mob_kind(kind) {
            KindStore::Mobs
        } else if crate::mob::missile::is_missile_kind(kind) {
            KindStore::Missiles
        } else if kind == ids::AREA_EFFECT_CLOUD {
            KindStore::Clouds
        } else if is_special_kind(kind) {
            KindStore::Specials
        } else if kind == ids::TNT {
            KindStore::Tnts
        } else if kind == ids::EXPERIENCE_ORB {
            KindStore::Orbs
        } else if crate::vehicle::BoatKind::of(kind).is_some() {
            KindStore::Boats
        } else if kind == ids::LEASH_KNOT {
            KindStore::Knots
        } else if crate::minecart::MinecartKind::of(kind).is_some() {
            KindStore::Minecarts
        } else if kind == ids::LIGHTNING_BOLT {
            KindStore::Bolts
        } else if crate::decoration::is_decor_kind(kind) {
            KindStore::Decor
        } else {
            return None;
        })
    }
}

impl KindPart {
    /// Removes a kind store row; returns the entity that moved into it.
    pub(super) fn remove_kind_row(&mut self, kind: EntityTypeId, row: u32) -> Option<EntityId> {
        let store = KindStore::of(kind)?;
        macro_rules! remove {
            ($($v:ident => $f:ident),*) => {
                match store {
                    $(KindStore::$v => self.$f.take_row(row).and_then(|(_, moved)| moved),)*
                }
            };
        }
        kind_stores!(remove)
    }

    /// The row order of every kind store, index for index with [`KindStore`].
    pub(super) fn kind_orders(&self) -> Vec<RowOrder> {
        macro_rules! orders {
            ($($v:ident => $f:ident),*) => {
                vec![$(RowOrder::of(self.$f.row_ids().iter().copied())),*]
            };
        }
        kind_stores!(orders)
    }

    /// Merges the partitions back into one: the kind rows in the order `orders` keeps
    /// ([`KindPart::kind_orders`]), the side state united. `set_row` learns every new kind row.
    pub(super) fn merge(
        parts: Vec<KindPart>,
        orders: &[RowOrder],
        mut set_row: impl FnMut(EntityId, u32),
    ) -> KindPart {
        let mut parts = parts;
        let mut one = KindPart::default();
        macro_rules! merge {
            ($($v:ident => $f:ident),*) => {
                $(merge_store(
                    parts.iter_mut().map(|p| std::mem::take(&mut p.$f)),
                    &mut one.$f,
                    orders.get(KindStore::$v as usize),
                    &mut set_row,
                );)*
            };
        }
        kind_stores!(merge);
        for p in parts {
            one.tags.extend(p.tags);
            one.persistent.extend(p.persistent);
            one.foreign.extend(p.foreign);
            one.paper.extend(p.paper);
            one.spawn_info.extend(p.spawn_info);
            one.orb_info.extend(p.orb_info);
            one.stuck_arrows.extend(p.stuck_arrows);
            one.combat.extend(p.combat);
            one.extras.extend(p.extras);
            one.leash_momentum.extend(p.leash_momentum);
            one.portals.extend(p.portals);
            one.max_damage_cooldown.extend(p.max_damage_cooldown);
            one.registered_attributes.extend(p.registered_attributes);
            one.equipment_seen.extend(p.equipment_seen);
            one.pathing.extend(p.pathing);
        }
        one
    }

    /// Moves the kind data of `id` (row `row` of `store`) and its side state to `to`.
    /// Returns its new kind row and the entity that moved into the freed row here.
    pub(super) fn move_to(
        &mut self,
        to: &mut KindPart,
        id: EntityId,
        store: Option<KindStore>,
        row: u32,
    ) -> (Option<u32>, Option<EntityId>) {
        self.move_side_state(to, id);
        let Some(store) = store else {
            return (None, None);
        };
        macro_rules! move_row {
            ($($v:ident => $f:ident),*) => {
                match store {
                    $(KindStore::$v => move_kind_row(&mut self.$f, &mut to.$f, id, row),)*
                }
            };
        }
        kind_stores!(move_row)
    }

    /// Moves the per-entity side state of `id` to `to`.
    pub(super) fn move_side_state(&mut self, to: &mut KindPart, id: EntityId) {
        fn mv<V, S: std::hash::BuildHasher>(
            from: &mut std::collections::HashMap<EntityId, V, S>,
            to: &mut std::collections::HashMap<EntityId, V, S>,
            id: EntityId,
        ) {
            if !from.is_empty()
                && let Some(v) = from.remove(&id)
            {
                to.insert(id, v);
            }
        }
        mv(&mut self.tags, &mut to.tags, id);
        mv(&mut self.persistent, &mut to.persistent, id);
        mv(&mut self.foreign, &mut to.foreign, id);
        mv(&mut self.paper, &mut to.paper, id);
        mv(&mut self.spawn_info, &mut to.spawn_info, id);
        mv(&mut self.orb_info, &mut to.orb_info, id);
        mv(&mut self.stuck_arrows, &mut to.stuck_arrows, id);
        mv(&mut self.combat, &mut to.combat, id);
        mv(&mut self.extras, &mut to.extras, id);
        mv(&mut self.leash_momentum, &mut to.leash_momentum, id);
        mv(&mut self.portals, &mut to.portals, id);
        mv(
            &mut self.max_damage_cooldown,
            &mut to.max_damage_cooldown,
            id,
        );
        mv(
            &mut self.registered_attributes,
            &mut to.registered_attributes,
            id,
        );
        mv(&mut self.equipment_seen, &mut to.equipment_seen, id);
        if !self.pathing.is_empty() && self.pathing.remove(&id) {
            to.pathing.insert(id);
        }
    }

    /// Drops the side state of a removed entity.
    pub(super) fn forget(&mut self, id: EntityId) {
        if !self.portals.is_empty() {
            self.portals.remove(&id);
        }
        if !self.max_damage_cooldown.is_empty() {
            self.max_damage_cooldown.remove(&id);
        }
        if !self.equipment_seen.is_empty() {
            self.equipment_seen.remove(&id);
        }
        if !self.registered_attributes.is_empty() {
            self.registered_attributes.remove(&id);
        }
        self.forget_player(id);
        if !self.combat.is_empty() {
            self.combat.remove(&id);
        }
        if !self.pathing.is_empty() {
            self.pathing.remove(&id);
        }
    }

    /// Drops the side state a removed player has.
    pub(super) fn forget_player(&mut self, id: EntityId) {
        self.tags.remove(&id);
        self.persistent.remove(&id);
        if !self.foreign.is_empty() {
            self.foreign.remove(&id);
        }
        if !self.paper.is_empty() {
            self.paper.remove(&id);
        }
        if !self.spawn_info.is_empty() {
            self.spawn_info.remove(&id);
        }
        if !self.orb_info.is_empty() {
            self.orb_info.remove(&id);
        }
        self.extras.remove(&id);
        if !self.stuck_arrows.is_empty() {
            self.stuck_arrows.remove(&id);
        }
    }
}

/// Moves the kind stores of `from` into `to`, in `order`.
fn merge_store<R: KindRows>(
    from: impl Iterator<Item = R>,
    to: &mut R,
    order: Option<&RowOrder>,
    set_row: &mut impl FnMut(EntityId, u32),
) {
    let mut data: FxHashMap<EntityId, R::Value> = from.flat_map(KindRows::drain_rows).collect();
    for &id in order.map_or(&[][..], RowOrder::ids) {
        if let Some(d) = data.remove(&id) {
            set_row(id, to.push_row(id, d));
        }
    }
}

/// Moves kind row `row` of `id` from `from` to `to`; returns its new row and the entity that
/// moved into the freed one.
fn move_kind_row<R: KindRows>(
    from: &mut R,
    to: &mut R,
    id: EntityId,
    row: u32,
) -> (Option<u32>, Option<EntityId>) {
    match from.take_row(row) {
        Some((data, moved)) => (Some(to.push_row(id, data)), moved),
        None => (None, None),
    }
}
