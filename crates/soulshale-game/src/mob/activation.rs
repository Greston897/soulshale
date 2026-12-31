//! The activation range (`performance.activation-range.*`, off in the Vanilla profile): mobs
//! farther than their group's range from every player are inactive. An inactive mob gets a
//! full tick only every 20th tick (staggered by its network id); in between it only ages
//! ([`age`]) and, with the goal selector throttle, chooses goals now and then ([`super::think`]).
//!
//! Immunities keep mobs active that are busy with something a player may care about: fresh
//! mobs, leashed, burning or just hurt ones at once; mobs in water, falling, riding or ridden,
//! with a target, recently attacked, in love, and panicking or working villagers from the
//! check every 20 ticks of inactivity. The wake-up plan lets a capped number of long inactive
//! mobs per group and tick run fully for a while, so breeders and villages still progress.
//!
//! The players come from a [`NearbyPlayers`] index of the world (or region) by chunk, so a
//! mob's check costs one chunk lookup and the players around it.
//!
//! `freeze-unseen` goes further: a mob that no player sees is frozen - no tick at all, only
//! its ageing every 20th tick ([`age_bulk`]) and a despawn check. A player sees a mob within
//! [`SIGHT_RANGE`] blocks inside their 75° view cone (closer than 1 block is always seen).
//! The sight check runs every [`ViewCache::CHECK_INTERVAL`] ticks and is cached in one word
//! per mob ([`ViewCache`]), so most ticks cost one comparison. Frozen mobs thaw at once when a
//! player looks at them or the setting turns off; busy mobs (fresh, hurt, burning, leashed,
//! in water, falling, riding, with a target, attacked, in love, in powder snow, frozen, and
//! panicking or working villagers) never freeze, bosses and plugin NPCs neither.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use std::sync::OnceLock;

use soulshale_base::Vec3;
use soulshale_world::entity::{EntityFlags, EntityId, Rotation};

use super::brain::Activity;
use super::nearby::NearbyPlayers;
use super::spawn::Category;
use super::{Kind, MobData, view_vector};
use crate::state::Entities;

pub use crate::state::mob::activation::{ActivationSettings, Dynamic, Group, WakeUp};

impl Group {
    /// Number of groups.
    pub const COUNT: usize = 7;

    /// The group of a kind; `None` for the kinds that always tick (the bosses).
    pub fn of(kind: Kind) -> Option<Group> {
        static GROUPS: OnceLock<Vec<Option<Group>>> = OnceLock::new();
        GROUPS
            .get_or_init(|| Kind::ALL.iter().map(|&k| Group::compute(k)).collect())
            .get(kind as usize)
            .copied()
            .flatten()
    }

    fn compute(kind: Kind) -> Option<Group> {
        Some(match kind {
            Kind::Wither | Kind::EnderDragon => return None,
            Kind::Villager | Kind::WanderingTrader => Group::Villagers,
            Kind::Ghast | Kind::Phantom | Kind::Blaze | Kind::Vex => Group::Flying,
            k if k.is_raider() => Group::Raiders,
            k => match Category::of(k.type_id()) {
                Some(
                    Category::WaterCreature
                    | Category::WaterAmbient
                    | Category::UndergroundWaterCreature
                    | Category::Axolotls,
                ) => Group::Water,
                Some(Category::Monster) => Group::Monsters,
                Some(Category::Creature | Category::Ambient) => Group::Animals,
                None if k.extends_monster() => Group::Monsters,
                None => Group::Misc,
            },
        })
    }
}

impl Dynamic {
    /// Ticks between the thinking ticks of a mob `distance_sqr` blocks² from the nearest
    /// player.
    pub fn interval(&self, distance_sqr: f64) -> u64 {
        let start = f64::from(self.start_distance);
        if distance_sqr < start * start {
            return 1;
        }
        let max = u64::from(self.max_interval.max(1));
        // Saturating float to integer: infinity (no player near) gives the maximum.
        let d = distance_sqr as u64;
        (d >> self.distance_shift.min(63)).clamp(1, max)
    }

    /// Blocks from a player beyond which the interval is the maximum.
    fn full_distance(self) -> f64 {
        let max = f64::from(self.max_interval.max(1));
        (max * f64::from(1u32 << self.distance_shift.min(16))).sqrt()
    }
}

/// Largest range: the index around a player reaches 8 chunks.
pub const MAX_RANGE: u16 = 128;

/// Blocks within which a player sees a mob at all (`freeze-unseen`): 12 chunks, the client's
/// default render distance. Beyond it no player has the mob in view.
pub const SIGHT_RANGE: f64 = 192.0;
/// Cosine of the half angle of the view cone a player sees mobs in (75°).
const COS_VIEW: f64 = 0.2588190458507236;

impl ActivationSettings {
    /// Whether the activation range or the freeze of unseen mobs is on.
    pub fn enabled(&self) -> bool {
        self.ranges.iter().any(|&r| r > 0) || self.dynamic.is_some() || self.freeze_unseen
    }
}

/// What a mob does this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The full tick.
    Active,
    /// Only [`age`].
    Inactive,
    /// [`super::think`]: ageing and the goal and target selectors.
    Think,
    /// The full tick without the goal and target selectors and the brain (dynamic
    /// activation): the mob moves on with what it chose before.
    Throttled,
    /// Frozen (`freeze-unseen`): no tick at all; every 20th tick (staggered by the network
    /// id) the server ages it in bulk ([`age_bulk`]) and checks its despawn.
    Frozen,
}

/// Ticks a mob stays immune after it was created or loaded (`tickCount`).
const FRESH_TICKS: i32 = 200;
/// Ticks between the full ticks of an inactive mob (and its immunity checks).
const INACTIVE_INTERVAL: u64 = 20;

/// The activation state of a world (or a region): the players by chunk and the wake-up
/// budgets of the tick.
#[derive(Debug)]
pub struct Activation {
    settings: ActivationSettings,
    nearby: NearbyPlayers,
    budget: [u16; Group::COUNT],
    now: u64,
    /// The players' sight of the tick for `freeze-unseen` (eye and look vector), reused:
    /// the trig of the look vector is worked out once per player and tick, not once per mob
    /// the sight check asks about.
    sights: Vec<(Vec3, Vec3)>,
}

impl Default for Activation {
    fn default() -> Self {
        Activation {
            settings: ActivationSettings::default(),
            nearby: NearbyPlayers::new(0, false),
            budget: [0; Group::COUNT],
            now: 0,
            sights: Vec::new(),
        }
    }
}

impl Activation {
    /// Starts world tick `now` with the players that activate mobs (no spectators) and, for
    /// `freeze-unseen`, their positions and rotations (spectators included: a watched mob
    /// never freezes).
    pub fn begin_tick(
        &mut self,
        settings: ActivationSettings,
        now: u64,
        players: &[(EntityId, Vec3)],
        views: &[(Vec3, Rotation)],
    ) {
        self.settings = settings;
        self.now = now;
        self.sights.clear();
        if settings.freeze_unseen {
            self.sights.extend(views.iter().map(|&(p, rot)| {
                (
                    Vec3::new(p.x, p.y + 1.62, p.z),
                    view_vector(rot.x_rot, rot.y_rot),
                )
            }));
        }
        if !settings.enabled() {
            if !self.nearby.is_empty() {
                self.nearby.update(&[]);
            }
            return;
        }
        let mut max = f64::from(settings.ranges.iter().copied().max().unwrap_or(0));
        if let Some(d) = settings.dynamic {
            max = max.max(d.full_distance());
        }
        let max = max.min(f64::from(MAX_RANGE)).ceil() as i32;
        self.nearby.set_radius(max / 16 + 1);
        self.nearby.update(players);
        // One more wake-up per tick, saved up to the maximum: about one per tick on average.
        for (budget, wake) in self.budget.iter_mut().zip(&settings.wake_up) {
            *budget = budget.saturating_add(1).min(wake.max_per_tick);
        }
    }

    /// Whether the activation range or the freeze is on this tick.
    #[inline]
    pub fn enabled(&self) -> bool {
        self.settings.enabled()
    }

    /// What mob `id` does this tick.
    pub fn check(&mut self, ents: &mut Entities, id: EntityId) -> Decision {
        let now = self.now;
        // A plugin's NPC is steered every tick (`npc_spawn`).
        if ents.npc(id).is_some() {
            return Decision::Active;
        }
        let Some(e) = ents.store.get(id) else {
            return Decision::Active;
        };
        let (pos, velocity, flags) = (e.pos(), e.velocity(), e.flags());
        let phase = u64::from(e.network_id().0.unsigned_abs());
        let leashed = ents.is_leashed(id);
        let riding = ents.vehicle_of(id).is_some() || !ents.passengers_of(id).is_empty();
        let Some(m) = ents.mob_mut(id) else {
            return Decision::Active;
        };
        let Some(group) = Group::of(m.kind) else {
            // Bosses always tick: they never freeze either.
            return Decision::Active;
        };
        let range = self.settings.ranges[group as usize].min(MAX_RANGE);
        let busy = m.tick_count < FRESH_TICKS
            || !m.is_alive()
            || m.hurt_time > 0
            || m.fire_ticks > 0
            || leashed;
        // `freeze-unseen`: a mob no player sees is frozen before any range check - nobody
        // sees it, so the activation range cannot wake it.
        if let Some(frozen) = self.freeze(m, group, pos, flags, velocity, riding, busy, now, phase)
            && frozen
        {
            return Decision::Frozen;
        }
        if range == 0 {
            if busy {
                return Decision::Active;
            }
            return self.dynamic(m, group, pos, flags, velocity, riding, phase);
        }
        if now <= m.active_until {
            return Decision::Active;
        }
        if busy {
            m.active_until = now;
            return Decision::Active;
        }
        if self.nearby.any_within_xz(pos, f64::from(range)) {
            m.active_until = now;
            return self.dynamic(m, group, pos, flags, velocity, riding, phase);
        }
        if (now + phase).is_multiple_of(INACTIVE_INTERVAL) {
            let inactive_for = now - m.active_until;
            if let Some(ticks) = self.immunity(m, group, flags, velocity, riding, inactive_for) {
                m.active_until = now + ticks - 1;
                return Decision::Active;
            }
            let wake = self.settings.wake_up[group as usize];
            if wake.ticks > 0 && inactive_for >= u64::from(wake.every) {
                let budget = &mut self.budget[group as usize];
                if *budget > 0 {
                    *budget -= 1;
                    m.active_until = now + u64::from(wake.ticks) - 1;
                }
            }
            // The full tick of an inactive mob.
            return Decision::Active;
        }
        match self.settings.goal_throttle {
            Some(n) if n > 0 && (now + phase).is_multiple_of(u64::from(n)) => Decision::Think,
            _ => Decision::Inactive,
        }
    }

    /// The freeze state of mob `m` this tick (`freeze-unseen`): `Some(true)` = frozen (no tick
    /// at all), `Some(false)` = seen, `None` = the setting is off (a frozen mob thaws at
    /// once). The sight check runs every [`ViewCache::CHECK_INTERVAL`] ticks and is cached in
    /// [`MobData::view_cache`], so most ticks cost one comparison.
    #[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
    fn freeze(
        &self,
        m: &mut MobData,
        group: Group,
        pos: Vec3,
        flags: EntityFlags,
        velocity: Vec3,
        riding: bool,
        busy: bool,
        now: u64,
        phase: u64,
    ) -> Option<bool> {
        let mut view = ViewCache(m.view_cache);
        if !self.settings.freeze_unseen {
            // The setting is off (or just turned off): frozen mobs thaw at once.
            if view.frozen() {
                view.thaw();
                m.view_cache = view.0;
            }
            return None;
        }
        // Mobs busy with something a player cares about never freeze: their state resets, so
        // they start from "seen" once they are idle again.
        let needed = busy
            || Self::doing_something(m, group, flags, velocity, riding)
            || m.in_powder_snow
            || m.ticks_frozen > 0
            || (group == Group::Villagers
                && m.brain
                    .as_ref()
                    .is_some_and(|b| b.is_active(Activity::Panic) || b.is_active(Activity::Work)));
        if needed {
            m.view_cache = ViewCache::default().0;
            return Some(false);
        }
        // The sight check every `CHECK_INTERVAL` ticks, staggered by the network id.
        if (now + phase).is_multiple_of(u64::from(ViewCache::CHECK_INTERVAL)) {
            if self.seen_by(pos) {
                view.mark_seen();
            } else {
                view.mark_unseen(self.settings.freeze_unseen_after);
            }
            m.view_cache = view.0;
        }
        Some(view.frozen())
    }

    /// Whether any player sees a mob at `pos` this tick: within [`SIGHT_RANGE`] blocks, inside
    /// the player's 75° view cone from their eyes (1.62 up), or within 1 block of the eye at
    /// any angle (a player standing on it sees it).
    fn seen_by(&self, pos: Vec3) -> bool {
        for &(eye, look) in &self.sights {
            let d = Vec3::new(pos.x - eye.x, pos.y - eye.y, pos.z - eye.z);
            let distance_sqr = d.x * d.x + d.y * d.y + d.z * d.z;
            if distance_sqr < 1.0 {
                return true;
            }
            if distance_sqr > SIGHT_RANGE * SIGHT_RANGE {
                continue;
            }
            let dot = d.x * look.x + d.y * look.y + d.z * look.z;
            if dot > 0.0 && dot * dot >= COS_VIEW * COS_VIEW * distance_sqr {
                return true;
            }
        }
        false
    }

    /// Whether a frozen mob with this `phase` (the absolute network id) gets its bulk ageing
    /// and despawn check this tick: every 20th tick, staggered like the inactive ticks.
    #[inline]
    pub fn frozen_pulse(&self, phase: u64) -> bool {
        Self::frozen_pulse_at(self.now, phase)
    }

    /// [`Activation::frozen_pulse`] for the world tick `now` and the mob's `phase`.
    pub fn frozen_pulse_at(now: u64, phase: u64) -> bool {
        (now + phase).is_multiple_of(INACTIVE_INTERVAL)
    }

    /// Dynamic activation of an active mob that is not otherwise busy: whether it thinks this
    /// tick.
    #[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
    fn dynamic(
        &self,
        m: &MobData,
        group: Group,
        pos: Vec3,
        flags: EntityFlags,
        velocity: Vec3,
        riding: bool,
        phase: u64,
    ) -> Decision {
        let Some(d) = self.settings.dynamic else {
            return Decision::Active;
        };
        let start = f64::from(d.start_distance);
        let distance = self.nearby.nearest_distance_sqr(pos, start * start);
        let interval = d.interval(distance);
        if interval <= 1
            || (self.now + phase).is_multiple_of(interval)
            || Self::doing_something(m, group, flags, velocity, riding)
            || (group == Group::Villagers
                && m.brain
                    .as_ref()
                    .is_some_and(|b| b.is_active(Activity::Panic) || b.is_active(Activity::Work)))
        {
            return Decision::Active;
        }
        Decision::Throttled
    }

    /// The immunities of mobs in water, falling, riding or ridden, with a target, recently
    /// attacked or in love.
    fn doing_something(
        m: &MobData,
        group: Group,
        flags: EntityFlags,
        velocity: Vec3,
        riding: bool,
    ) -> bool {
        let falling = !flags.contains(EntityFlags::ON_GROUND) && velocity.y < 0.0;
        let attacked = (m.last_hurt_by_mob.is_some()
            && m.tick_count - m.last_hurt_by_mob_time < 100)
            || (m.last_hurt_by_player.is_some() && m.last_hurt_by_player_time > 0);
        (group != Group::Water && m.fluids.in_water())
            || (falling && group != Group::Flying)
            || riding
            || m.target.is_some()
            || attacked
            || m.in_love > 0
    }

    /// Ticks an inactive mob stays active for what it is doing; `None`: it is idle.
    fn immunity(
        &self,
        m: &MobData,
        group: Group,
        flags: EntityFlags,
        velocity: Vec3,
        riding: bool,
        inactive_for: u64,
    ) -> Option<u64> {
        if Self::doing_something(m, group, flags, velocity, riding) {
            return Some(INACTIVE_INTERVAL);
        }
        if group == Group::Villagers
            && let Some(brain) = &m.brain
        {
            if self.settings.villager_panic && brain.is_active(Activity::Panic) {
                return Some(100);
            }
            let s = &self.settings;
            if s.villager_work_after > 0
                && s.villager_work_for > 0
                && inactive_for >= u64::from(s.villager_work_after)
                && brain.is_active(Activity::Work)
            {
                return Some(u64::from(s.villager_work_for));
            }
        }
        None
    }
}

/// What an inactive mob does every tick: `tickCount` and the age of animals go on, so babies
/// grow up and breeding cooldowns end in time (the change of size waits for the next full
/// tick).
pub fn age(m: &mut MobData) {
    if m.invulnerable_time > 0 {
        m.invulnerable_time -= 1;
    }
    m.tick_count += 1;
    if m.kind.ageable() && m.is_alive() {
        if m.age < 0 && !m.age_locked {
            m.age += 1;
        } else if m.age > 0 {
            m.age -= 1;
        }
    }
}

/// What a frozen mob does on its pulse tick: [`age`] `ticks` times at once, so `tickCount`,
/// the age of animals (babies grow up, breeding cooldowns end) and `invulnerableTime` end up
/// where `ticks` ticks of [`age`] would have taken them. The change of size of a grown baby
/// waits for its first full tick, like an inactive mob's.
pub fn age_bulk(m: &mut MobData, ticks: i32) {
    if m.invulnerable_time > 0 {
        m.invulnerable_time = (m.invulnerable_time - ticks).max(0);
    }
    m.tick_count += ticks;
    if m.kind.ageable() && m.is_alive() {
        if m.age < 0 && !m.age_locked {
            m.age = (m.age + ticks).min(0);
        } else if m.age > 0 {
            m.age = (m.age - ticks).max(0);
        }
    }
}

/// The sight-freeze state of one mob packed into a word (`MobData::view_cache`): seen by a
/// player (bit 32), frozen (bit 49) and the ticks it has been unseen in a row (bits 33..48).
/// The sight check writes it every [`ViewCache::CHECK_INTERVAL`] ticks; every other tick only
/// reads the frozen bit, so the whole freeze costs one comparison most ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewCache(pub u64);

impl ViewCache {
    /// Ticks between two sight checks of a mob (`freeze-unseen`).
    pub const CHECK_INTERVAL: u32 = 10;
    /// The mob was seen by a player.
    const SEEN: u64 = 1 << 32;
    /// The mob is frozen.
    const FROZEN: u64 = 1 << 49;
    /// The unseen streak in ticks (bits 33..48).
    const STREAK_SHIFT: u32 = 33;
    const STREAK_MASK: u64 = 0xFFFF;

    /// Whether the mob is frozen.
    pub fn frozen(self) -> bool {
        self.0 & Self::FROZEN != 0
    }

    /// The ticks the mob has been unseen in a row.
    pub fn streak(self) -> u32 {
        ((self.0 >> Self::STREAK_SHIFT) & Self::STREAK_MASK) as u32
    }

    /// The mob was seen: no streak, not frozen.
    pub fn mark_seen(&mut self) {
        self.0 = Self::SEEN;
    }

    /// The mob is unseen for one more check interval: the streak grows by
    /// [`Self::CHECK_INTERVAL`] ticks; at `after` ticks in a row the mob freezes.
    pub fn mark_unseen(&mut self, after: u32) {
        let streak = (self.streak() + Self::CHECK_INTERVAL).min(0xFFFF);
        let mut word = self.0 & !(Self::SEEN | (Self::STREAK_MASK << Self::STREAK_SHIFT));
        word |= u64::from(streak) << Self::STREAK_SHIFT;
        if streak >= after.max(1) {
            word |= Self::FROZEN;
        }
        self.0 = word;
    }

    /// The mob is frozen no more and starts from "never checked".
    pub fn thaw(&mut self) {
        self.0 = 0;
    }
}

/// Software prefetch for the next mobs to tick (#592): with thousands of mobs the tick waits
/// mostly on cache misses of their data, which is far larger than the caches. The tick order
/// follows the rows of the mob store until mobs are removed, so the rows after this one tick
/// next: the data of the mob two rows on, and the lists of the next one (whose data an earlier
/// call fetched, so reading their addresses does not wait). Only hints: behaviour is the same.
/// Called by the tick walk ([`crate::riding::TickWalk`]) for the entity it hands out next.
pub fn prefetch_ahead(ents: &Entities, id: EntityId) {
    use soulshale_base::prefetch::lines;
    let Some((row, mobs)) = ents
        .store
        .loc(id)
        .filter(|loc| crate::mob_kind::is_mob_kind(loc.kind))
        .map(|loc| (loc.kind_row, &ents.kinds.mobs))
    else {
        return;
    };
    if let Some(m) = mobs.get(row.wrapping_add(2)) {
        lines(m);
    }
    if let Some(m) = mobs.get(row.wrapping_add(1)) {
        lines(m.goals.slots.as_slice());
        lines(m.targets.slots.as_slice());
        m.effects.modifiers.prefetch();
        if let Some(b) = &m.brain {
            b.prefetch();
        }
    }
}

#[cfg(test)]
mod tests {
    use soulshale_world::entity::{NetworkId, NewEntity};

    use super::super::brain;
    use super::*;

    fn spawn(ents: &mut Entities, kind: Kind, nid: i32, x: f64) -> EntityId {
        let mut new = NewEntity::new(kind.type_id(), NetworkId(nid), 0, Vec3::new(x, 64.0, 0.0));
        new.flags = EntityFlags::ON_GROUND;
        let mut m = MobData::new(kind, 1);
        m.tick_count = 1000;
        ents.spawn_mob(new, m)
    }

    fn settings() -> ActivationSettings {
        let mut s = ActivationSettings {
            ranges: [32; Group::COUNT],
            villager_work_after: 100,
            villager_work_for: 20,
            villager_panic: true,
            ..ActivationSettings::default()
        };
        s.wake_up[Group::Animals as usize] = WakeUp {
            max_per_tick: 1,
            every: 1200,
            ticks: 100,
        };
        s
    }

    /// `freeze-unseen` on, freeze after 20 ticks, no ranges: only the freeze decides.
    fn freeze_settings() -> ActivationSettings {
        ActivationSettings {
            ranges: [0; Group::COUNT],
            freeze_unseen: true,
            freeze_unseen_after: 20,
            ..ActivationSettings::default()
        }
    }

    /// A player at the origin looking along +X (yaw −90 in Vanilla's convention).
    const LOOK_X: Rotation = Rotation {
        y_rot: -90.0,
        x_rot: 0.0,
        y_head_rot: -90.0,
    };
    /// The same player looking along −X (yaw +90).
    const LOOK_BACK: Rotation = Rotation {
        y_rot: 90.0,
        x_rot: 0.0,
        y_head_rot: 90.0,
    };

    /// Active ticks of each of `ids` over ticks `from..from + 20`, starting each tick with one
    /// player at the origin 60 blocks up (any id: the index only keys by it).
    fn run(a: &mut Activation, ents: &mut Entities, ids: &[EntityId], from: u64) -> Vec<usize> {
        let player = [(ids[0], Vec3::new(0.0, 124.0, 0.0))];
        let mut active = vec![0; ids.len()];
        for now in from..from + 20 {
            a.begin_tick(settings(), now, &player, &[]);
            for (i, &id) in ids.iter().enumerate() {
                if a.check(ents, id) == Decision::Active {
                    active[i] += 1;
                }
            }
        }
        active
    }

    /// Mobs in range tick fully at any height; idle far ones once per 20 ticks; far animals in
    /// love, leashed mobs and working villagers stay active; the wake-up plan wakes one far
    /// animal per tick.
    #[test]
    fn farms_and_villagers_keep_working() {
        let mut ents = Entities::default();
        let near = spawn(&mut ents, Kind::Cow, 1, 20.0);
        let far = spawn(&mut ents, Kind::Cow, 2, 200.0);
        let in_love = spawn(&mut ents, Kind::Cow, 3, 210.0);
        let leashed = spawn(&mut ents, Kind::Sheep, 4, 220.0);
        let villager = spawn(&mut ents, Kind::Villager, 5, 230.0);
        ents.mob_mut(in_love).unwrap().in_love = 600;
        ents.set_leash(leashed, near);
        let mut brain = brain::Brain::default();
        brain.set_default_activity(Activity::Work);
        brain.use_default_activity();
        ents.mob_mut(villager).unwrap().brain = Some(Box::new(brain));
        let ids = [near, far, in_love, leashed, villager];
        let mut a = Activation::default();
        run(&mut a, &mut ents, &ids, 1000);
        // The villager works again only after 100 inactive ticks: 15 + its full tick.
        assert_eq!(run(&mut a, &mut ents, &ids, 1020), [20, 1, 20, 20, 16]);
        // Two far animals inactive for longer than `every` with the same phase: one wake-up
        // per tick.
        let pig = spawn(&mut ents, Kind::Pig, 22, 240.0);
        assert_eq!(run(&mut a, &mut ents, &[far, pig], 2400), [2, 1]);
        assert_eq!(ents.mob(far).unwrap().active_until, 2418 + 99);
        assert_eq!(ents.mob(pig).unwrap().active_until, 0);
    }

    /// The performance values: every tick within 16 blocks, every 2nd at 24, every 4th at 32,
    /// every 20th from 72 blocks and without a player near.
    #[test]
    fn dynamic_interval_by_distance() {
        let d = Dynamic {
            start_distance: 12,
            max_interval: 20,
            distance_shift: 8,
        };
        let at = |blocks: f64| d.interval(blocks * blocks);
        assert_eq!(
            [at(5.0), at(16.0), at(24.0), at(32.0), at(72.0), at(200.0)],
            [1, 1, 2, 4, 20, 20]
        );
        assert_eq!(d.interval(f64::INFINITY), 20);
    }

    /// A cow no player looks at freezes after `freeze-unseen-after` ticks (50 of the first 60)
    /// and ticks fully again when the player turns to it; it re-freezes when the player looks
    /// away.
    #[test]
    fn unseen_mobs_freeze_and_thaw_when_looked_at() {
        let mut ents = Entities::default();
        // Network id 0: its sight check runs at every multiple of 10, so the numbers are exact.
        let cow = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let mut a = Activation::default();
        let player = [(cow, Vec3::new(0.0, 64.0, 0.0))];
        let (mut frozen, mut active) = (0, 0);
        for now in 0..60 {
            a.begin_tick(
                freeze_settings(),
                now,
                &player,
                &[(Vec3::new(0.0, 64.0, 0.0), LOOK_X)],
            );
            match a.check(&mut ents, cow) {
                Decision::Frozen => frozen += 1,
                Decision::Active => active += 1,
                other => panic!("no other decision without ranges: {other:?}"),
            }
        }
        assert_eq!((frozen, active), (50, 10));
        // Turn around (yaw +90): the cow at −10 is in the view cone and thaws at once.
        let (mut frozen, mut active) = (0, 0);
        for now in 60..120 {
            a.begin_tick(
                freeze_settings(),
                now,
                &player,
                &[(Vec3::new(0.0, 64.0, 0.0), LOOK_BACK)],
            );
            match a.check(&mut ents, cow) {
                Decision::Frozen => frozen += 1,
                Decision::Active => active += 1,
                other => panic!("no other decision without ranges: {other:?}"),
            }
        }
        assert_eq!((frozen, active), (0, 60));
        // Look away again: it re-freezes.
        let (mut frozen, mut active) = (0, 0);
        for now in 120..180 {
            a.begin_tick(
                freeze_settings(),
                now,
                &player,
                &[(Vec3::new(0.0, 64.0, 0.0), LOOK_X)],
            );
            match a.check(&mut ents, cow) {
                Decision::Frozen => frozen += 1,
                Decision::Active => active += 1,
                other => panic!("no other decision without ranges: {other:?}"),
            }
        }
        assert_eq!((frozen, active), (50, 10));
    }

    /// A mob in the 75° view cone of a player ticks; one behind their back freezes.
    #[test]
    fn mobs_in_the_view_cone_tick_and_behind_it_freeze() {
        let mut ents = Entities::default();
        let front = spawn(&mut ents, Kind::Cow, 0, 10.0);
        let back = spawn(&mut ents, Kind::Pig, 10, -10.0);
        let mut a = Activation::default();
        let player = [(front, Vec3::new(0.0, 64.0, 0.0))];
        let views = [(Vec3::new(0.0, 64.0, 0.0), LOOK_X)];
        let (mut front_active, mut front_frozen, mut back_active, mut back_frozen) = (0, 0, 0, 0);
        for now in 0..60 {
            a.begin_tick(freeze_settings(), now, &player, &views);
            match a.check(&mut ents, front) {
                Decision::Active => front_active += 1,
                Decision::Frozen => front_frozen += 1,
                other => panic!("no other decision without ranges: {other:?}"),
            }
            match a.check(&mut ents, back) {
                Decision::Active => back_active += 1,
                Decision::Frozen => back_frozen += 1,
                other => panic!("no other decision without ranges: {other:?}"),
            }
        }
        assert_eq!((front_active, front_frozen), (60, 0));
        assert_eq!((back_active, back_frozen), (10, 50));
    }

    /// Mobs busy with something a player cares about never freeze: fresh, hurt, burning, in
    /// love, in water, with a target, and bosses.
    #[test]
    fn needed_mobs_never_freeze() {
        let mut ents = Entities::default();
        let fresh = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let hurt = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let burning = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let in_love = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let wet = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let targeter = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let dragon = spawn(&mut ents, Kind::EnderDragon, 0, -10.0);
        ents.mob_mut(fresh).unwrap().tick_count = 10;
        ents.mob_mut(hurt).unwrap().hurt_time = 10;
        ents.mob_mut(burning).unwrap().fire_ticks = 10;
        ents.mob_mut(in_love).unwrap().in_love = 600;
        ents.mob_mut(wet).unwrap().fluids.water_height = 1.0;
        ents.mob_mut(targeter).unwrap().target = Some(targeter);
        let ids = [fresh, hurt, burning, in_love, wet, targeter, dragon];
        let mut a = Activation::default();
        let player = [(fresh, Vec3::new(0.0, 64.0, 0.0))];
        let views = [(Vec3::new(0.0, 64.0, 0.0), LOOK_X)];
        let mut frozen = 0;
        for now in 0..60 {
            a.begin_tick(freeze_settings(), now, &player, &views);
            for &id in &ids {
                if a.check(&mut ents, id) == Decision::Frozen {
                    frozen += 1;
                }
            }
        }
        assert_eq!(frozen, 0);
    }

    /// The Vanilla settings: nothing freezes, ever.
    #[test]
    fn vanilla_never_freezes() {
        let mut ents = Entities::default();
        let cow = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let mut a = Activation::default();
        let player = [(cow, Vec3::new(0.0, 64.0, 0.0))];
        let mut frozen = 0;
        for now in 0..100 {
            a.begin_tick(ActivationSettings::default(), now, &player, &[]);
            if a.check(&mut ents, cow) == Decision::Frozen {
                frozen += 1;
            }
        }
        assert_eq!(frozen, 0);
    }

    /// Turning `freeze-unseen` off thaws frozen mobs at once.
    #[test]
    fn turning_the_system_off_thaws_frozen_mobs() {
        let mut ents = Entities::default();
        let cow = spawn(&mut ents, Kind::Cow, 0, -10.0);
        let mut a = Activation::default();
        let player = [(cow, Vec3::new(0.0, 64.0, 0.0))];
        let away = [(Vec3::new(0.0, 64.0, 0.0), LOOK_X)];
        for now in 0..30 {
            a.begin_tick(freeze_settings(), now, &player, &away);
            a.check(&mut ents, cow);
        }
        assert!(ViewCache(ents.mob(cow).unwrap().view_cache).frozen());
        // The setting turns off: the mob thaws in the very next check.
        let mut off = freeze_settings();
        off.freeze_unseen = false;
        a.begin_tick(off, 30, &player, &away);
        assert_ne!(a.check(&mut ents, cow), Decision::Frozen);
        assert!(!ViewCache(ents.mob(cow).unwrap().view_cache).frozen());
    }

    /// Frozen mobs age in bulk every 20th tick, staggered by their network id: mob 3 pulses at
    /// tick 17 (17 + 3 = 20), not at 18.
    #[test]
    fn frozen_pulse_every_20th_tick() {
        assert!(Activation::frozen_pulse_at(17, 3));
        assert!(!Activation::frozen_pulse_at(18, 3));
        assert!(Activation::frozen_pulse_at(37, 3));
        assert!(!Activation::frozen_pulse_at(38, 3));
    }

    /// [`age_bulk`] does the same as `ticks` calls of [`age`]: a baby grows to 0, the breeding
    /// cooldown and the invulnerability run out, `tickCount` goes on; locked babies stay.
    #[test]
    fn age_bulk_matches_age() {
        let mut m = MobData::new(Kind::Cow, 1);
        m.age = -5;
        m.invulnerable_time = 3;
        m.tick_count = 100;
        age_bulk(&mut m, 20);
        assert_eq!(m.age, 0);
        assert_eq!(m.invulnerable_time, 0);
        assert_eq!(m.tick_count, 120);
        let mut m = MobData::new(Kind::Cow, 1);
        m.age = 4;
        age_bulk(&mut m, 20);
        assert_eq!(m.age, 0);
        let mut m = MobData::new(Kind::Cow, 1);
        m.age = -5;
        m.age_locked = true;
        age_bulk(&mut m, 20);
        assert_eq!(m.age, -5);
    }

    /// [`ViewCache`] packs seen, frozen and the unseen streak into one word.
    #[test]
    fn view_cache_packs_its_state() {
        let mut v = ViewCache::default();
        assert!(!v.frozen());
        assert_eq!(v.streak(), 0);
        v.mark_unseen(20);
        assert_eq!(v.streak(), ViewCache::CHECK_INTERVAL);
        assert!(!v.frozen());
        v.mark_unseen(20);
        assert_eq!(v.streak(), 20);
        assert!(v.frozen(), "two unseen checks reach after = 20");
        v.mark_seen();
        assert!(!v.frozen());
        assert_eq!(v.streak(), 0);
        assert_eq!(v, ViewCache(1 << 32));
        v.mark_unseen(1);
        assert!(v.frozen(), "after = 1 freezes at the first check");
        v.thaw();
        assert_eq!(v, ViewCache::default());
        assert!(!v.frozen());
    }
}
