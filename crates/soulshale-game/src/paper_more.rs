//! More of the entity state Paper adds to Vanilla's (entities 1.13): whether a wandering
//! trader drinks (`setCanDrinkMilk`, `setCanDrinkPotion`), whether a wither uses portals
//! (`setCanTravelThroughPortals`), a bee's rolling override, whether a cube mob wanders
//! (`setWander`), whether a falling block expires (`shouldAutoExpire`), the player whose
//! insomnia brought a phantom (`getSpawningEntity`), a piglin's own barter and interest items
//! and why an experience orb was added (`getSpawnReason`, `getSourceEntityId`,
//! `getTriggerEntityId`). The first ones live in [`crate::paper_entity::PaperState`] (only
//! for entities a plugin changed), the piglin items in the piglin's state, the orb causes in
//! their own map while plugins are loaded. What Paper saves is saved under its keys with the
//! other keys of another server.

use soulshale_nbt::{Compound, List, Tag};
use soulshale_world::entity::EntityId;

use crate::entities::Entities;

/// Paper's saved key of [`PaperMore::trader_milk`].
pub const DRINK_MILK_KEY: &str = "Paper.CanDrinkMilk";
/// Paper's saved key of [`PaperMore::trader_potion`].
pub const DRINK_POTION_KEY: &str = "Paper.CanDrinkPotion";
/// Paper's saved key of [`PaperMore::cube_wander`].
pub const WANDER_KEY: &str = "Paper.canWander";
/// Paper's saved key of [`PaperMore::phantom_spawner`] (a UUID as four ints).
pub const SPAWNING_ENTITY_KEY: &str = "Paper.SpawningEntity";
/// Bukkit's saved key of a piglin's barter items (item keys).
pub const BARTER_KEY: &str = "Bukkit.BarterList";
/// Bukkit's saved key of a piglin's interest items (item keys).
pub const INTEREST_KEY: &str = "Bukkit.InterestList";

/// More Paper state of one entity; the default is Vanilla's behaviour.
#[derive(Clone, Debug, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent flags of Paper's API, each with its own setter"
)]
pub struct PaperMore {
    /// A wandering trader's `canDrinkMilk`.
    pub trader_milk: bool,
    /// A wandering trader's `canDrinkPotion`.
    pub trader_potion: bool,
    /// A wither's `canPortal` (Vanilla's withers stay).
    pub wither_portals: bool,
    /// A bee's `rollingOverride`, `None`: Vanilla's rolling.
    pub bee_rolling: Option<bool>,
    /// A slime's, magma cube's or sulfur cube's `canWander`.
    pub cube_wander: bool,
    /// A falling block's `autoExpire`.
    pub falling_expire: bool,
    /// A phantom's `spawningEntity`.
    pub phantom_spawner: Option<u128>,
}

impl Default for PaperMore {
    fn default() -> Self {
        PaperMore {
            trader_milk: true,
            trader_potion: true,
            wither_portals: false,
            bee_rolling: None,
            cube_wander: true,
            falling_expire: true,
            phantom_spawner: None,
        }
    }
}

impl PaperMore {
    /// The saved part from the keys of another server an entity was loaded with.
    pub(crate) fn load(foreign: &Compound) -> PaperMore {
        let flag = |key: &str| !matches!(foreign.get(key), Some(Tag::Byte(0)));
        PaperMore {
            trader_milk: flag(DRINK_MILK_KEY),
            trader_potion: flag(DRINK_POTION_KEY),
            cube_wander: flag(WANDER_KEY),
            phantom_spawner: crate::mob::nbt::uuid_from_tag(foreign.get(SPAWNING_ENTITY_KEY)),
            ..PaperMore::default()
        }
    }
}

/// Why an experience orb was added (`soulshale_abi::entities::xp_orb_reason`) and the
/// UUIDs of the entities it comes from (`source`) and that made it drop (`trigger`), 0 for
/// none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrbCause {
    pub reason: u32,
    pub source: u128,
    pub trigger: u128,
}

/// Which of a piglin's item lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiglinItems {
    /// Its barter currency.
    Barter,
    /// Its loved (interest) items.
    Interest,
}

impl PiglinItems {
    fn key(self) -> &'static str {
        match self {
            PiglinItems::Barter => BARTER_KEY,
            PiglinItems::Interest => INTEREST_KEY,
        }
    }
}

impl Entities {
    /// Changes the more Paper state of an entity and saves `key` with `value`; false when it
    /// is gone.
    fn change_more(
        &mut self,
        id: EntityId,
        change: impl FnOnce(&mut PaperMore),
        saved: Option<(&str, Option<Tag>)>,
    ) -> bool {
        if !self.change_paper(id, |p| change(&mut p.more)) {
            return false;
        }
        if let Some((key, value)) = saved {
            self.set_foreign_key(id, key, value);
        }
        true
    }

    /// Sets a wandering trader's `canDrinkMilk` (`milk`) or `canDrinkPotion`.
    pub fn set_trader_drinks(&mut self, id: EntityId, milk: bool, on: bool) -> bool {
        let key = if milk {
            DRINK_MILK_KEY
        } else {
            DRINK_POTION_KEY
        };
        let saved = Some((key, (!on).then_some(Tag::Byte(0))));
        self.change_more(
            id,
            |m| {
                if milk {
                    m.trader_milk = on;
                } else {
                    m.trader_potion = on;
                }
            },
            saved,
        )
    }

    /// Sets whether a wither may use portals (not saved).
    pub fn set_wither_portals(&mut self, id: EntityId, on: bool) -> bool {
        self.change_more(id, |m| m.wither_portals = on, None)
    }

    /// Sets a bee's rolling override (not saved).
    pub fn set_bee_rolling(&mut self, id: EntityId, rolling: Option<bool>) -> bool {
        self.change_more(id, |m| m.bee_rolling = rolling, None)
    }

    /// Sets whether a cube mob wanders on its own.
    pub fn set_cube_wander(&mut self, id: EntityId, on: bool) -> bool {
        let saved = Some((WANDER_KEY, (!on).then_some(Tag::Byte(0))));
        self.change_more(id, |m| m.cube_wander = on, saved)
    }

    /// Sets whether a falling block expires (not saved).
    pub fn set_falling_expire(&mut self, id: EntityId, on: bool) -> bool {
        self.change_more(id, |m| m.falling_expire = on, None)
    }

    /// Records the player whose insomnia brought the phantom `id` while plugins are loaded.
    pub fn set_phantom_spawner(&mut self, id: EntityId, player: u128) {
        if !self.has_hooks() {
            return;
        }
        let saved = Some((SPAWNING_ENTITY_KEY, Some(crate::mob::nbt::uuid_tag(player))));
        self.change_more(id, |m| m.phantom_spawner = Some(player), saved);
    }

    /// The player whose insomnia brought a phantom, when known.
    pub fn phantom_spawner(&self, id: EntityId) -> Option<u128> {
        self.paper(id).and_then(|p| p.more.phantom_spawner)
    }

    /// The items of a piglin's list (item registry ids).
    pub fn piglin_items(&self, id: EntityId, list: PiglinItems) -> Vec<u16> {
        let Some(m) = self.mob(id) else {
            return Vec::new();
        };
        let s = crate::mob::fam::brainy::state(m);
        match list {
            PiglinItems::Barter => s.barter_items.clone(),
            PiglinItems::Interest => s.interest_items.clone(),
        }
    }

    /// Replaces the items of a piglin's list and saves them; false for an entity that is no
    /// piglin.
    pub fn set_piglin_items(&mut self, id: EntityId, list: PiglinItems, items: Vec<u16>) -> bool {
        let Some(m) = self.mob_mut(id) else {
            return false;
        };
        if m.kind != crate::mob::Kind::Piglin {
            return false;
        }
        let names: Vec<Tag> = items
            .iter()
            .map(|&i| Tag::String(soulshale_data::item::ItemId(i).name().into()))
            .collect();
        let s = crate::mob::fam::brainy::state_mut(m);
        match list {
            PiglinItems::Barter => s.barter_items = items,
            PiglinItems::Interest => s.interest_items = items,
        }
        let value = (!names.is_empty()).then_some(Tag::List(List(names)));
        self.set_foreign_key(id, list.key(), value);
        true
    }

    /// Takes a piglin's saved item lists from the keys of another server.
    pub(crate) fn load_piglin_items(&mut self, id: EntityId, foreign: &Compound) {
        for list in [PiglinItems::Barter, PiglinItems::Interest] {
            let Some(Tag::List(names)) = foreign.get(list.key()) else {
                continue;
            };
            let items: Vec<u16> = names
                .0
                .iter()
                .filter_map(|t| match t {
                    Tag::String(s) => soulshale_data::item::ItemId::by_name(s).map(|i| i.0),
                    _ => None,
                })
                .collect();
            let Some(m) = self
                .mob_mut(id)
                .filter(|m| m.kind == crate::mob::Kind::Piglin)
            else {
                return;
            };
            let s = crate::mob::fam::brainy::state_mut(m);
            match list {
                PiglinItems::Barter => s.barter_items = items,
                PiglinItems::Interest => s.interest_items = items,
            }
        }
    }

    /// Runs `f` with `cause` as the cause of the experience orbs it adds.
    pub fn with_orb_cause<R>(&mut self, cause: OrbCause, f: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.orb_cause.replace(cause);
        let r = f(self);
        self.orb_cause = before;
        r
    }

    /// Records the cause of a new orb while plugins are loaded.
    pub(crate) fn record_orb(&mut self, id: EntityId) {
        if let Some(cause) = self.orb_cause
            && self.has_hooks()
            && let Some(kinds) = self.kinds_of_mut(id)
        {
            kinds.orb_info.insert(id, cause);
        }
    }

    /// Why an experience orb was added, when known.
    pub fn orb_cause(&self, id: EntityId) -> Option<OrbCause> {
        if self.kinds.orb_info.is_empty() {
            return None;
        }
        self.kinds_of(id)?.orb_info.get(&id).copied()
    }
}

impl crate::level::Level {
    /// `ExperienceOrb.award` with the cause of the orbs (Paper's spawn reason, source and
    /// trigger).
    pub fn award_experience_by(&mut self, pos: soulshale_base::Vec3, amount: i32, cause: OrbCause) {
        let before = self.entities.orb_cause.replace(cause);
        crate::experience_orb::award(self, pos, amount);
        self.entities.orb_cause = before;
    }

    /// Runs `f` with `cause` as the cause of the experience orbs it adds.
    pub fn with_orb_cause<R>(&mut self, cause: OrbCause, f: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.entities.orb_cause.replace(cause);
        let r = f(self);
        self.entities.orb_cause = before;
        r
    }
}

/// The UUID of `id` in the hook world (its entities or its level's), 0 when unknown.
pub fn uuid_in(world: &crate::hooks::HookWorld<'_>, id: Option<EntityId>) -> u128 {
    let Some(id) = id else {
        return 0;
    };
    world
        .entities
        .or(world.level.map(|l| &l.entities))
        .and_then(|e| e.store.get(id))
        .map_or(0, |e| e.uuid())
}

/// The experience a dead player (`dead`) drops at `pos`, with the killer's UUID as the trigger.
pub fn player_death_orbs(
    env: &mut crate::survival::player::Env<'_>,
    pos: soulshale_base::Vec3,
    amount: i32,
    dead: u128,
    killer: Option<EntityId>,
) {
    let reason = soulshale_abi::entities::xp_orb_reason::PLAYER_DEATH;
    let cause = orb_cause(reason, dead, uuid_in(&env.hook_world, killer));
    env.out
        .push(crate::survival::Effect::Experience { pos, amount, cause });
}

/// The cause of orbs the player `trigger` gets for `reason`, from `source` (0: none).
pub fn orb_cause(reason: u32, source: u128, trigger: u128) -> OrbCause {
    OrbCause {
        reason,
        source,
        trigger,
    }
}
