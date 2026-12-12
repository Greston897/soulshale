//! The partition façade of [`Entities`]: where an entity's data lives, sweeps over all
//! partitions, riding and leashes across partitions, and lending the players' data out.

use soulshale_base::hash::FxHashMap;
use soulshale_data::entity::ids;
use soulshale_world::entity::{Dense, EntityId, EntityStore, NewEntity, RowOrder};

use super::part::KindStore;

use super::players::PlayerRows;
use super::{Entities, KindPart, KnotData, PrimedTntData, is_mob_kind};
use crate::experience_orb::ExperienceOrbData;
use crate::item_entity::ItemData;
use crate::mob::MobData;
use crate::mob::boss::special::SpecialData;
use crate::player::PlayerData;

/// Most partitions [`Entities::any_part`] asks one by one.
const ANY_PART_SCAN: usize = 8;

/// Where a player's data is: its partition and its row in the player store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerSlot {
    /// The partition.
    pub part: u32,
    /// The row in the partition's player store.
    pub row: u32,
}

/// The player data of the runner's players, taken out by [`Entities::lend_players`]: the rows
/// of the partition they live in (partition 0, or in a lane round the lane's players').
#[derive(Debug, Default)]
pub struct LentPlayers {
    part: u32,
    rows: PlayerRows,
}

impl LentPlayers {
    /// The player data in `slot`.
    #[inline]
    pub fn get(&self, slot: PlayerSlot) -> Option<&PlayerData> {
        if slot.part != self.part {
            return None;
        }
        self.rows.get(slot.row)
    }

    /// The player data in `slot`, mutably.
    #[inline]
    pub fn get_mut(&mut self, slot: PlayerSlot) -> Option<&mut PlayerData> {
        if slot.part != self.part {
            return None;
        }
        self.rows.get_mut(slot.row)
    }

    /// Every player with its data, in row order.
    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &PlayerData)> {
        self.rows.iter()
    }

    /// Every player with its data, mutably.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut PlayerData)> {
        self.rows.iter_mut()
    }

    /// The player store, for sweeps over its rows.
    pub fn rows_mut(&mut self) -> &mut PlayerRows {
        &mut self.rows
    }

    /// Number of players.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// [`Entities::split_at`] with the world's indexes besides.
#[derive(Debug)]
pub struct SplitWorld<'a> {
    /// The store.
    pub store: &'a mut EntityStore,
    /// The partition of the entity.
    pub part: &'a mut KindPart,
    /// [`Entities::players_by_uuid`].
    pub players_by_uuid: &'a mut FxHashMap<u128, EntityId>,
    /// [`Entities::by_network_id`].
    pub by_network_id: &'a mut FxHashMap<i32, EntityId>,
    /// [`Entities::poi`].
    pub poi: &'a mut crate::poi::PoiManager,
    /// [`Entities::raids`].
    pub raids: &'a mut crate::raid::Raids,
}

/// Who rides what (`Entity.vehicle`, `Entity.passengers`).
#[derive(Debug, Default)]
pub struct Riding {
    pub(super) vehicle: FxHashMap<EntityId, EntityId>,
    passengers: FxHashMap<EntityId, Vec<EntityId>>,
}

impl Riding {
    /// The vehicle `id` rides.
    pub fn vehicle_of(&self, id: EntityId) -> Option<EntityId> {
        self.vehicle.get(&id).copied()
    }

    /// The passengers of `id` in order (the first one controls).
    pub fn passengers_of(&self, id: EntityId) -> &[EntityId] {
        self.passengers.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Whether anything rides anything.
    pub fn is_empty(&self) -> bool {
        self.vehicle.is_empty()
    }

    /// Splits off the links of the entities `lane_of` puts into one of `lanes` lanes: a
    /// rider's vehicle goes with the rider, a vehicle's passengers go with the vehicle.
    pub(super) fn split(
        &mut self,
        lanes: usize,
        lane_of: impl Fn(EntityId) -> Option<usize>,
    ) -> Vec<Riding> {
        let mut out: Vec<Riding> = (0..lanes).map(|_| Riding::default()).collect();
        if self.is_empty() {
            return out;
        }
        for (lane, vehicle) in split_map(&mut self.vehicle, lanes, &lane_of)
            .into_iter()
            .zip(&mut out)
        {
            vehicle.vehicle = lane;
        }
        for (lane, riding) in split_map(&mut self.passengers, lanes, &lane_of)
            .into_iter()
            .zip(&mut out)
        {
            riding.passengers = lane;
        }
        out
    }

    /// Takes the links of `other` (a lane's, see [`Riding::split`]) back.
    pub(super) fn absorb(&mut self, other: Riding) {
        self.vehicle.extend(other.vehicle);
        self.passengers.extend(other.passengers);
    }
}

/// Moves the entries of `map` whose key `lane_of` puts into a lane into that lane's map.
pub(super) fn split_map<V>(
    map: &mut FxHashMap<EntityId, V>,
    lanes: usize,
    lane_of: &impl Fn(EntityId) -> Option<usize>,
) -> Vec<FxHashMap<EntityId, V>> {
    let mut out: Vec<FxHashMap<EntityId, V>> = (0..lanes).map(|_| FxHashMap::default()).collect();
    if map.is_empty() {
        return out;
    }
    let keys: Vec<(EntityId, usize)> = map
        .keys()
        .filter_map(|&k| Some((k, lane_of(k).filter(|&l| l < lanes)?)))
        .collect();
    for (key, lane) in keys {
        if let Some(value) = map.remove(&key) {
            out[lane].insert(key, value);
        }
    }
    out
}

impl Entities {
    /// The partitions' kind data and side state, index for index with the store's.
    #[inline]
    pub fn parts(&self) -> &[KindPart] {
        &self.parts
    }

    /// The partition `id` lives in. In a lane round a player the runner only reads has no
    /// side state here (an escape).
    #[inline]
    pub fn part_of(&self, id: EntityId) -> Option<&KindPart> {
        let loc = self.store.loc(id)?;
        if self.round.is_some() && !self.store.holds(id) {
            self.store.lane_escape();
        }
        self.parts.get(loc.part as usize)
    }

    /// The partition `id` lives in, mutably (see [`Entities::part_of`]).
    #[inline]
    pub fn part_of_mut(&mut self, id: EntityId) -> Option<&mut KindPart> {
        let loc = self.store.loc(id)?;
        if self.round.is_some() && !self.store.holds(id) {
            self.store.lane_escape();
        }
        self.parts.get_mut(loc.part as usize)
    }

    /// Adds an entity (`store.spawn`) with its kind data: `kind_row` pushes the data into the
    /// partition's kind store and returns the row.
    #[inline]
    pub fn spawn_with(
        &mut self,
        new: NewEntity,
        kind_row: impl FnOnce(&mut KindPart, EntityId) -> u32,
    ) -> EntityId {
        let id = if self.is_partitioned() {
            self.spawn_partitioned(new, kind_row)
        } else {
            let part = &mut self.parts[0];
            self.store.spawn(new, |id| kind_row(part, id))
        };
        self.entered(id);
        id
    }

    /// [`Entities::spawn_with`] while partitioned: into the cell's partition (players into
    /// the players' partition) and the row orders.
    #[cold]
    fn spawn_partitioned(
        &mut self,
        new: NewEntity,
        kind_row: impl FnOnce(&mut KindPart, EntityId) -> u32,
    ) -> EntityId {
        let kind = new.kind;
        let p = if kind == ids::PLAYER {
            self.players_part()
        } else {
            self.store.part_at(new.pos)
        };
        self.sync_parts();
        let p = if (p as usize) < self.parts.len() {
            p
        } else {
            0
        };
        let part = &mut self.parts[p as usize];
        let id = self.store.spawn_in(p, new, |id| kind_row(part, id));
        self.order_spawned(id, kind);
        id
    }

    /// Where the player data of `id` is ([`LentPlayers`]); `None` for other entities.
    #[inline]
    pub fn player_slot(&self, id: EntityId) -> Option<PlayerSlot> {
        let loc = self.store.loc(id)?;
        (loc.kind == ids::PLAYER).then_some(PlayerSlot {
            part: loc.part,
            row: loc.kind_row,
        })
    }

    /// The index of player `id` among all players in [`Entities::all_players`] order (its
    /// row in partition 0); `None` for other entities.
    #[inline]
    pub fn player_index(&self, id: EntityId) -> Option<u32> {
        let slot = self.player_slot(id)?;
        let rows = self.player_rows()?;
        (slot.part == self.players_part() && (slot.row as usize) < rows.len()).then_some(slot.row)
    }

    /// The player at `index` in [`Entities::all_players`] order.
    pub fn player_at_index(&self, index: u32) -> Option<&PlayerData> {
        self.player_rows()?.get(index)
    }

    /// The player data in `slot`, mutably.
    #[inline]
    pub fn player_in_mut(&mut self, slot: PlayerSlot) -> Option<&mut PlayerData> {
        self.parts
            .get_mut(slot.part as usize)?
            .players
            .get_mut(slot.row)
    }

    /// Takes the runner's player data out ([`Entities::players_part`]), to change some of it
    /// while the rest of the world is lent elsewhere; give it back with
    /// [`Entities::restore_players`].
    pub fn lend_players(&mut self) -> LentPlayers {
        let part = self.players_part();
        LentPlayers {
            part,
            rows: self
                .parts
                .get_mut(part as usize)
                .map(|p| std::mem::take(&mut p.players))
                .unwrap_or_default(),
        }
    }

    /// Puts the player data taken by [`Entities::lend_players`] back.
    pub fn restore_players(&mut self, lent: LentPlayers) {
        if let Some(part) = self.parts.get_mut(lent.part as usize) {
            part.players = lent.rows;
        }
    }

    /// The leash knot data of an entity.
    #[inline]
    pub fn knot(&self, id: EntityId) -> Option<&KnotData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LEASH_KNOT {
            return None;
        }
        self.parts.get(loc.part as usize)?.knots.get(loc.kind_row)
    }

    /// The leash knot data of an entity, mutably.
    #[inline]
    pub fn knot_mut(&mut self, id: EntityId) -> Option<&mut KnotData> {
        let loc = self.store.loc(id)?;
        if loc.kind != ids::LEASH_KNOT {
            return None;
        }
        let row = loc.kind_row;
        self.parts.get_mut(loc.part as usize)?.knots.get_mut(row)
    }

    /// The store and the partition `id` lives in, borrowed apart (an entity and its kind
    /// data at once).
    #[inline]
    pub fn split_at(&mut self, id: EntityId) -> Option<(&mut EntityStore, &mut KindPart)> {
        let loc = self.store.loc(id)?;
        Some((&mut self.store, self.parts.get_mut(loc.part as usize)?))
    }

    /// The store and all partitions, borrowed apart (sweeps over a kind store that read the
    /// core columns too).
    #[inline]
    pub fn split_parts(&mut self) -> (&mut EntityStore, &mut [KindPart]) {
        (&mut self.store, &mut self.parts)
    }

    /// A player entity and its player data at once; `None` for other entities.
    #[inline]
    pub fn player_entity_mut(
        &mut self,
        id: EntityId,
    ) -> Option<(soulshale_world::entity::EntityMut<'_>, &mut PlayerData)> {
        let (store, part) = self.split_at(id)?;
        let entity = store.get_mut(id)?;
        if entity.as_ref().kind() != ids::PLAYER {
            return None;
        }
        let row = entity.as_ref().kind_row();
        Some((entity, part.players.get_mut(row)?))
    }

    /// A mob and its mob data at once; `None` for other entities.
    #[inline]
    pub fn mob_entity_mut(
        &mut self,
        id: EntityId,
    ) -> Option<(soulshale_world::entity::EntityMut<'_>, &mut MobData)> {
        let (store, part) = self.split_at(id)?;
        let entity = store.get_mut(id)?;
        if !is_mob_kind(entity.as_ref().kind()) {
            return None;
        }
        let row = entity.as_ref().kind_row();
        Some((entity, part.mobs.get_mut(row)?))
    }

    /// [`Entities::split_at`] with the world's indexes besides.
    #[inline]
    pub fn split_world(&mut self, id: EntityId) -> Option<SplitWorld<'_>> {
        let loc = self.store.loc(id)?;
        Some(SplitWorld {
            store: &mut self.store,
            part: self.parts.get_mut(loc.part as usize)?,
            players_by_uuid: &mut self.players_by_uuid,
            by_network_id: &mut self.by_network_id,
            poi: &mut self.poi,
            raids: &mut self.raids,
        })
    }

    /// Frees the spare capacity of the store and the kind stores (`release-when-empty`).
    pub fn shrink_to_fit(&mut self) {
        self.store.shrink_to_fit();
        for p in &mut self.parts {
            p.mobs.shrink_to_fit();
            p.items.shrink_to_fit();
            p.players.shrink_to_fit();
            p.falling_blocks.shrink_to_fit();
            p.arrows.shrink_to_fit();
            p.primed_tnts.shrink_to_fit();
            p.stuck_arrows.shrink_to_fit();
        }
        self.by_network_id.shrink_to_fit();
    }

    /// Whether `f` holds for any partition (a fast "nobody has such state" check). With many
    /// partitions (tile mode) the answer is `true` without asking them: the check runs per
    /// entity, and the caller's lookup by id costs less than visiting every partition.
    #[inline]
    pub fn any_part(&self, f: impl Fn(&KindPart) -> bool) -> bool {
        self.parts.len() > ANY_PART_SCAN || self.parts.iter().any(f)
    }

    /// The entities of a kind store with their data, in the order of one partition.
    #[inline]
    fn sweep<'a, T: 'a>(
        &'a self,
        store: KindStore,
        of: fn(&KindPart) -> &Dense<T>,
    ) -> impl Iterator<Item = (EntityId, &'a T)> + 'a {
        if self.round.is_some() {
            // No runner of a lane round holds every entity.
            self.store.lane_escape();
        }
        match self.kind_order(store) {
            None => Sweep::One(self.parts.iter().flat_map(move |p| of(p).iter())),
            Some(order) => Sweep::Ordered(order.ids().iter().filter_map(move |&id| {
                let loc = self.store.loc(id)?;
                Some((
                    id,
                    of(self.parts.get(loc.part as usize)?).get(loc.kind_row)?,
                ))
            })),
        }
    }

    /// [`Entities::sweep`], mutably.
    #[inline]
    fn sweep_mut<'a, T: 'a>(
        &'a mut self,
        store: KindStore,
        of: fn(&mut KindPart) -> &mut Dense<T>,
    ) -> impl Iterator<Item = (EntityId, &'a mut T)> + 'a {
        if self.round.is_some() {
            self.store.lane_escape();
        }
        let order = self
            .kind_orders
            .as_ref()
            .and_then(|o| o.get(store as usize));
        match order {
            None => Sweep::One(self.parts.iter_mut().flat_map(move |p| of(p).iter_mut())),
            Some(order) => Sweep::Ordered(sorted_rows(&mut self.parts, order, of)),
        }
    }

    /// The specials (end crystals, eyes of ender, …) of all partitions with their data.
    pub fn all_specials(&self) -> impl Iterator<Item = (EntityId, &SpecialData)> {
        self.sweep(KindStore::Specials, |p| &p.specials)
    }

    /// The missiles of all partitions with their data.
    pub fn all_missiles(
        &self,
    ) -> impl Iterator<Item = (EntityId, &crate::mob::missile::MissileData)> {
        self.sweep(KindStore::Missiles, |p| &p.missiles)
    }

    /// The players of the world with their data, in their order (rows of partition 0). In a
    /// lane round a runner holds only the players of its territory: asking for all of them
    /// while others hold some is an escape (and yields the runner's own).
    pub fn all_players(&self) -> impl Iterator<Item = (EntityId, &PlayerData)> {
        self.player_rows().into_iter().flat_map(PlayerRows::iter)
    }

    /// The runner's player store, counting an escape in a round where it does not hold every
    /// player.
    #[inline]
    fn player_rows(&self) -> Option<&PlayerRows> {
        if self.round.as_ref().is_some_and(|r| !r.holds_all_players()) {
            self.store.lane_escape();
        }
        self.parts
            .get(self.players_part() as usize)
            .map(|p| &p.players)
    }

    /// The players of the world with their data, mutably (see [`Entities::all_players`]).
    pub fn all_players_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut PlayerData)> {
        if self.round.as_ref().is_some_and(|r| !r.holds_all_players()) {
            self.store.lane_escape();
        }
        let part = self.players_part() as usize;
        self.parts
            .get_mut(part)
            .into_iter()
            .flat_map(|p| p.players.iter_mut())
    }

    /// The partition the runner's players live in: partition 0, which is no cell's, or in a
    /// lane the partition with the players of its territory.
    #[inline]
    pub fn players_part(&self) -> u32 {
        self.round.as_ref().map_or(0, |r| r.players_part())
    }

    /// Number of players of the world.
    pub fn player_count(&self) -> usize {
        match &self.round {
            Some(round) => round.player_count(),
            None => self.parts.first().map_or(0, |p| p.players.len()),
        }
    }

    /// Whether the world has no players.
    pub fn no_players(&self) -> bool {
        self.player_count() == 0
    }

    /// The item entities of all partitions with their data.
    pub fn all_items(&self) -> impl Iterator<Item = (EntityId, &ItemData)> {
        self.sweep(KindStore::Items, |p| &p.items)
    }

    /// Number of item entities.
    pub fn item_count(&self) -> usize {
        self.parts.iter().map(|p| p.items.len()).sum()
    }

    /// The mobs of all partitions with their data.
    pub fn all_mobs(&self) -> impl Iterator<Item = (EntityId, &MobData)> {
        self.sweep(KindStore::Mobs, |p| &p.mobs)
    }

    /// The mobs this runner holds that were given a path since they last had none or
    /// finished one ([`super::part::KindPart::pathing`]), partition by partition: every such mob outside
    /// lane rounds. Only for sweeps whose effect on each mob does not depend on the others or
    /// on their order, and that cannot reach a mob beyond its reach
    /// ([`crate::mob::nav::block_shape_changed`]): the planner gives a lane every mob whose
    /// reach covers its territory.
    pub fn held_pathing(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.parts.iter().flat_map(|p| p.pathing.iter().copied())
    }

    /// Notes that the mob `id` was given a path ([`Self::held_pathing`]).
    pub(crate) fn note_pathing(&mut self, id: EntityId) {
        if let Some(loc) = self.store.loc(id)
            && let Some(part) = self.parts.get_mut(loc.part as usize)
        {
            part.pathing.insert(id);
        }
    }

    /// Forgets mobs of [`Self::held_pathing`] that are gone or have no path any more.
    pub(crate) fn forget_pathing(&mut self, ids: &[EntityId]) {
        for part in &mut self.parts {
            for id in ids {
                part.pathing.remove(id);
            }
        }
    }

    /// The mobs of all partitions with their data, mutably.
    pub fn all_mobs_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut MobData)> {
        self.sweep_mut(KindStore::Mobs, |p| &mut p.mobs)
    }

    /// The experience orbs of all partitions with their data.
    pub fn all_orbs(&self) -> impl Iterator<Item = (EntityId, &ExperienceOrbData)> {
        self.sweep(KindStore::Orbs, |p| &p.experience_orbs)
    }

    /// The leash knots of all partitions with their data.
    pub fn all_knots(&self) -> impl Iterator<Item = (EntityId, &KnotData)> {
        self.sweep(KindStore::Knots, |p| &p.knots)
    }

    /// The leash knots of all partitions with their data, mutably.
    pub fn all_knots_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut KnotData)> {
        self.sweep_mut(KindStore::Knots, |p| &mut p.knots)
    }

    /// Number of leash knots.
    pub fn knot_count(&self) -> usize {
        self.parts.iter().map(|p| p.knots.len()).sum()
    }

    /// The primed TNT of all partitions with their data.
    pub fn all_tnts(&self) -> impl Iterator<Item = (EntityId, &PrimedTntData)> {
        self.sweep(KindStore::Tnts, |p| &p.primed_tnts)
    }

    /// The vehicle `id` rides (`getVehicle`).
    #[inline]
    pub fn vehicle_of(&self, id: EntityId) -> Option<EntityId> {
        if self.riding.is_empty() {
            return None;
        }
        self.riding.vehicle_of(id)
    }

    /// The passengers of `id` in order (the first one controls).
    #[inline]
    pub fn passengers_of(&self, id: EntityId) -> &[EntityId] {
        if self.riding.passengers.is_empty() {
            return &[];
        }
        self.riding.passengers_of(id)
    }

    /// Whether nothing rides anything.
    #[inline]
    pub fn riding_is_empty(&self) -> bool {
        self.riding.is_empty()
    }

    /// Adds `passenger` to `vehicle` (`addPassenger`), in front with `first` (a player while
    /// the first passenger is no player, see [`Entities::player_goes_first`]).
    pub fn add_passenger(&mut self, passenger: EntityId, vehicle: EntityId, first: bool) {
        self.riding.vehicle.insert(passenger, vehicle);
        let list = self.riding.passengers.entry(vehicle).or_default();
        if first {
            list.insert(0, passenger);
        } else {
            list.push(passenger);
        }
    }

    /// `addPassenger` puts a player in front unless the first passenger is a player already.
    pub fn player_goes_first(&self, vehicle: EntityId) -> bool {
        self.passengers_of(vehicle)
            .first()
            .is_none_or(|&p| self.store.loc(p).is_none_or(|l| l.kind != ids::PLAYER))
    }

    /// Removes `passenger` from its vehicle (`removeVehicle`); returns the vehicle.
    pub fn remove_passenger(&mut self, passenger: EntityId) -> Option<EntityId> {
        let vehicle = self.riding.vehicle.remove(&passenger)?;
        let passengers = &mut self.riding.passengers;
        if let Some(list) = passengers.get_mut(&vehicle) {
            list.retain(|&p| p != passenger);
            if list.is_empty() {
                passengers.remove(&vehicle);
            }
        }
        Some(vehicle)
    }

    /// The vehicles that have passengers, sorted (never in the map's order, which depends on
    /// its history).
    pub fn vehicles(&self) -> Vec<EntityId> {
        let mut vehicles: Vec<EntityId> = self.riding.passengers.keys().copied().collect();
        vehicles.sort_unstable();
        vehicles
    }

    /// What holds `id` on a leash (`getLeashHolder`).
    #[inline]
    pub fn leash_holder(&self, id: EntityId) -> Option<EntityId> {
        if self.leashes.is_empty() {
            return None;
        }
        self.leashes.get(&id).copied()
    }

    /// Whether `id` is leashed.
    #[inline]
    pub fn is_leashed(&self, id: EntityId) -> bool {
        self.leash_holder(id).is_some()
    }

    /// Leashes `id` to `holder` (`setLeashedTo`'s link).
    pub fn set_leash(&mut self, id: EntityId, holder: EntityId) {
        self.leashes.insert(id, holder);
    }

    /// Drops the leash link of `id`; returns the holder.
    pub fn remove_leash(&mut self, id: EntityId) -> Option<EntityId> {
        self.leashes.remove(&id)
    }

    /// Whether any entity is leashed.
    #[inline]
    pub fn any_leashes(&self) -> bool {
        !self.leashes.is_empty()
    }

    /// The leashed entities and their holders, sorted by the leashed entity (never in the
    /// map's order, which depends on its history).
    pub fn all_leashes(&self) -> impl Iterator<Item = (EntityId, EntityId)> + '_ {
        let mut leashes: Vec<(EntityId, EntityId)> =
            self.leashes.iter().map(|(&l, &h)| (l, h)).collect();
        leashes.sort_unstable();
        leashes.into_iter()
    }
}

/// The rows of a kind store of all partitions in `order` (a sweep while partitioned).
#[cold]
fn sorted_rows<'a, T>(
    parts: &'a mut [KindPart],
    order: &RowOrder,
    of: fn(&mut KindPart) -> &mut Dense<T>,
) -> std::vec::IntoIter<(EntityId, &'a mut T)> {
    let mut rows: Vec<(EntityId, &mut T)> =
        parts.iter_mut().flat_map(|p| of(p).iter_mut()).collect();
    rows.sort_unstable_by_key(|(id, _)| order.position(*id).unwrap_or(u32::MAX));
    rows.into_iter()
}

/// A sweep over one partition or, while partitioned, in row order.
enum Sweep<A, B> {
    One(A),
    Ordered(B),
}

impl<A: Iterator, B: Iterator<Item = A::Item>> Iterator for Sweep<A, B> {
    type Item = A::Item;

    #[inline]
    fn next(&mut self) -> Option<A::Item> {
        match self {
            Sweep::One(a) => a.next(),
            Sweep::Ordered(b) => b.next(),
        }
    }
}
