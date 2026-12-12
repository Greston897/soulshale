//! More of the entity state Paper adds to Vanilla's (entities 1.8): why and where an entity
//! was added to its world (`getEntitySpawnReason`, `getOrigin`, saved under Paper's keys), a
//! fishing hook's wait times and lure angles (`FishHook.setMinWaitTime`, ...) and a player's own
//! settings (`setViewDistance`, `setFlyingFallDamage`, the transfer flag and the blocks a
//! plugin breaks for it). Only entities that have any keep an entry: a world without plugins
//! pays nothing.

use soulshale_base::random::RandomSource;
use soulshale_base::{BlockPos, Vec3};
use soulshale_nbt::{Compound, List, Tag};
use soulshale_world::entity::EntityId;

use crate::entities::Entities;

/// Paper's saved key of [`SpawnInfo::reason`] (a Bukkit `SpawnReason` name).
pub const SPAWN_REASON_KEY: &str = "Paper.SpawnReason";
/// Paper's saved key of [`SpawnInfo::origin`] (three doubles).
pub const ORIGIN_KEY: &str = "Paper.Origin";

/// Why and where an entity was added to its world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnInfo {
    /// One of `soulshale_abi::events::entity::spawn_reason`.
    pub reason: u8,
    /// Where it was added; `None` when only the reason is known.
    pub origin: Option<Vec3>,
}

/// The Bukkit names of the spawn reasons, by `spawn_reason` id (as the Bukkit layer maps them).
const REASON_NAMES: [&str; 20] = [
    "DEFAULT",
    "NATURAL",
    "CHUNK_GEN",
    "SPAWNER",
    "DEFAULT",
    "BREEDING",
    "DEFAULT",
    "JOCKEY",
    "RAID",
    "DEFAULT",
    "REINFORCEMENTS",
    "TRAP",
    "BUCKET",
    "SPAWNER_EGG",
    "COMMAND",
    "DISPENSE_EGG",
    "PATROL",
    "TRIAL_SPAWNER",
    "DEFAULT",
    "CUSTOM",
];

/// The Bukkit name of a spawn reason.
pub fn reason_name(reason: u8) -> &'static str {
    REASON_NAMES
        .get(usize::from(reason))
        .copied()
        .unwrap_or("DEFAULT")
}

/// The spawn reason of a Bukkit name that maps back to one id (`None` for the others, which
/// stay with the entity's foreign keys as they are).
fn reason_of(name: &str) -> Option<u8> {
    let i = REASON_NAMES.iter().position(|n| *n == name)?;
    let unique = REASON_NAMES.iter().filter(|n| **n == name).count() == 1;
    (unique || name == "DEFAULT")
        .then(|| u8::try_from(i).ok())
        .flatten()
}

/// A fishing hook's wait times and lure angles (Paper's `FishingHook` fields); the default is
/// Vanilla's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HookMods {
    /// `minWaitTime`.
    pub min_wait: i32,
    /// `maxWaitTime`.
    pub max_wait: i32,
    /// `minLureAngle`.
    pub min_angle: f32,
    /// `maxLureAngle`.
    pub max_angle: f32,
    /// `applyLure`.
    pub apply_lure: bool,
    /// `minLureTime`: the shortest wait of a lured fish before it bites.
    pub min_lure_time: i32,
    /// `maxLureTime`.
    pub max_lure_time: i32,
    /// Paper's `maxFishHookDistance`: how far the hook may be from its owner, in blocks.
    pub max_distance: f32,
    /// Paper's `rainInfluenced`: rain may shorten the wait.
    pub rain: bool,
    /// Paper's `skyInfluenced`: a covered sky may lengthen the wait.
    pub sky: bool,
}

impl Default for HookMods {
    fn default() -> Self {
        HookMods {
            min_wait: 100,
            max_wait: 600,
            min_angle: 0.0,
            max_angle: 360.0,
            apply_lure: true,
            min_lure_time: 20,
            max_lure_time: 80,
            max_distance: 32.0,
            rain: true,
            sky: true,
        }
    }
}

impl HookMods {
    /// `Mth.nextFloat(random, minLureAngle, maxLureAngle)` (Vanilla: 0 to 360).
    pub fn fish_angle(&self, r: &mut impl RandomSource) -> f32 {
        if self.min_angle >= self.max_angle {
            self.min_angle
        } else {
            r.next_float() * (self.max_angle - self.min_angle) + self.min_angle
        }
    }

    /// `Mth.nextInt(random, minLureTime, maxLureTime)` (Vanilla: 20 to 80).
    pub fn bite_time(&self, r: &mut impl RandomSource) -> i32 {
        next_int(r, self.min_lure_time, self.max_lure_time)
    }

    /// The lure countdown: `Mth.nextInt(random, minWaitTime, maxWaitTime)` (Vanilla: 100 to
    /// 600), shortened by the lure as [`HookMods::lured_time`].
    pub fn wait_time(&self, r: &mut impl RandomSource, lure_speed: i32) -> i32 {
        self.lured_time(next_int(r, self.min_wait, self.max_wait), lure_speed)
    }

    /// The lure countdown of a roll `rolled` within the wait times and the hook's lure speed
    /// (Paper: the lure shortens it unless it would end the wait at once).
    pub fn lured_time(&self, rolled: i32, lure_speed: i32) -> i32 {
        if !self.apply_lure {
            rolled
        } else if lure_speed >= self.max_wait {
            1
        } else {
            rolled - lure_speed
        }
    }
}

/// `Mth.nextInt(random, min, max)`: `min` without a roll when the range is empty.
fn next_int(r: &mut impl RandomSource, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        r.next_int_between_inclusive(min, max)
    }
}

/// A player's own settings plugins give it (Paper's per-player API); the default is Vanilla's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaperPlayer {
    /// The handshake's intent was a transfer from another server.
    pub transferred: bool,
    /// `setViewDistance`: an own view distance.
    pub view_distance: Option<u8>,
    /// `setSimulationDistance`: an own simulation distance (only the client learns it).
    pub simulation_distance: Option<u8>,
    /// `flyingFallDamage`: `Some(true)` takes fall damage while it may fly.
    pub flying_fall_damage: Option<bool>,
    /// The blocks a plugin breaks for the player at its next tick (`Player.breakBlock`).
    pub breaks: Vec<BlockPos>,
}

impl PaperPlayer {
    /// The view distance chunks are sent with: the client's, within the player's own and the
    /// world's `server` distance.
    pub fn view_distance(&self, client: &crate::player::ClientInformation, server: i32) -> i32 {
        let own = self
            .view_distance
            .map_or(server, |d| i32::from(d).min(server));
        crate::player::effective_view_distance(client, own)
    }

    /// Whether flying (or being able to) keeps the player from fall damage, as in Vanilla.
    pub fn flying_spares_falls(&self) -> bool {
        self.flying_fall_damage != Some(true)
    }
}

/// `getDefaultGravity` of a type without a gravity attribute (living entities have one).
pub fn default_gravity(kind: soulshale_data::entity::EntityTypeId) -> f64 {
    match kind.name() {
        "minecraft:experience_orb"
        | "minecraft:fishing_bobber"
        | "minecraft:snowball"
        | "minecraft:ice_ball"
        | "minecraft:egg"
        | "minecraft:ender_pearl" => 0.03,
        "minecraft:arrow"
        | "minecraft:spectral_arrow"
        | "minecraft:trident"
        | "minecraft:splash_potion"
        | "minecraft:lingering_potion" => 0.05,
        "minecraft:experience_bottle" => 0.07,
        "minecraft:llama_spit" => 0.06,
        name if matches!(
            name,
            "minecraft:item" | "minecraft:tnt" | "minecraft:falling_block"
        ) || name.ends_with("minecart")
            || name.ends_with("boat")
            || name.ends_with("raft") =>
        {
            0.04
        }
        _ => 0.0,
    }
}

/// `getAirDrag` of a type that is no living entity.
pub fn default_air_drag(kind: soulshale_data::entity::EntityTypeId) -> f32 {
    match kind.name() {
        "minecraft:llama_spit"
        | "minecraft:snowball"
        | "minecraft:ice_ball"
        | "minecraft:egg"
        | "minecraft:ender_pearl"
        | "minecraft:experience_bottle"
        | "minecraft:splash_potion"
        | "minecraft:lingering_potion"
        | "minecraft:arrow"
        | "minecraft:spectral_arrow"
        | "minecraft:trident" => 0.99,
        name if name.ends_with("minecart") => 0.95,
        name if name.ends_with("boat") || name.ends_with("raft") => 1.0,
        _ => 0.98,
    }
}

/// `LivingEntity.getAirDrag`: 0.91 for the mobs that move alike in all directions in the air
/// (`omnidirectionalAirMover`), 0.98 for the others, with the `air_drag_modifier`.
pub fn living_air_drag(mob: Option<&crate::mob::MobData>, modifier: f32) -> f32 {
    let omni = mob.is_some_and(crate::mob::living::travel::omnidirectional_air_mover);
    crate::mob::living::travel::modified_friction(if omni { 0.91 } else { 0.98 }, modifier)
}

impl Entities {
    /// Records why and where `id` was added while plugins are loaded (Paper's spawn reason and
    /// origin); no-op without plugins.
    pub(crate) fn record_spawn(&mut self, id: EntityId, reason: u32) {
        if !self.has_hooks() {
            return;
        }
        let Some(e) = self.store.get(id) else {
            return;
        };
        if e.kind() == soulshale_data::entity::ids::PLAYER {
            return;
        }
        let origin = Some(e.pos());
        let reason = u8::try_from(reason).unwrap_or(0);
        if let Some(kinds) = self.kinds_of_mut(id) {
            kinds.spawn_info.insert(id, SpawnInfo { reason, origin });
        }
    }

    /// Paper's origin of a player that joins while plugins are loaded: where it joined first.
    pub fn record_player_origin(&mut self, id: EntityId) {
        if !self.has_hooks() {
            return;
        }
        let Some(pos) = self.store.get(id).map(|e| e.pos()) else {
            return;
        };
        if let Some(p) = self.player_mut(id)
            && p.survival.origin.is_none()
        {
            p.survival.origin = Some(pos);
        }
    }

    /// Why and where an entity was added, when known.
    pub fn spawn_info(&self, id: EntityId) -> Option<SpawnInfo> {
        if self.kinds.spawn_info.is_empty() {
            return None;
        }
        self.kinds_of(id)?.spawn_info.get(&id).copied()
    }

    /// Writes Paper's keys of the spawn info of `id` to its saved data.
    pub(crate) fn save_spawn_info(&self, id: EntityId, out: &mut Compound) {
        let Some(info) = self.spawn_info(id) else {
            return;
        };
        out.insert(
            SPAWN_REASON_KEY,
            Tag::String(reason_name(info.reason).into()),
        );
        save_origin(info.origin, out);
    }

    /// Takes Paper's spawn keys out of the foreign keys an entity was loaded with (those whose
    /// reason maps to one of ours; the others stay as they are).
    pub(crate) fn load_spawn_info(&mut self, id: EntityId, foreign: &mut Compound) {
        let reason = match foreign.get(SPAWN_REASON_KEY) {
            Some(Tag::String(name)) => reason_of(name),
            _ => None,
        };
        let Some(reason) = reason else {
            return;
        };
        let origin = load_origin(foreign);
        foreign.remove(SPAWN_REASON_KEY);
        if origin.is_some() {
            foreign.remove(ORIGIN_KEY);
        }
        if let Some(kinds) = self.kinds_of_mut(id) {
            kinds.spawn_info.insert(id, SpawnInfo { reason, origin });
        }
    }

    /// Whether a plugin set `noPhysics` on the entity.
    #[inline]
    pub fn no_physics(&self, id: EntityId) -> bool {
        self.paper(id).is_some_and(|p| p.no_physics)
    }

    /// `Player.tick`'s `noPhysics = isSpectator()`: a plugin's `noPhysics` on a player lasts
    /// until the player's next tick.
    pub fn reset_players_no_physics(&mut self) {
        if self.paper_empty() {
            return;
        }
        let set: Vec<EntityId> = self
            .all_players()
            .map(|(id, _)| id)
            .filter(|&id| self.no_physics(id))
            .collect();
        for id in set {
            self.change_paper(id, |s| s.no_physics = false);
        }
    }

    /// Whether a plugin set the riptide flag of the entity.
    #[inline]
    pub fn plugin_riptide(&self, id: EntityId) -> bool {
        self.paper(id).is_some_and(|p| p.riptide)
    }

    /// A fishing hook's wait times and lure angles.
    #[inline]
    pub fn hook_mods(&self, id: EntityId) -> HookMods {
        self.paper(id).map(|p| p.hook).unwrap_or_default()
    }
}

/// Paper's origin (`Paper.Origin`, three doubles) in saved data.
pub(crate) fn load_origin(data: &Compound) -> Option<Vec3> {
    match data.get(ORIGIN_KEY) {
        Some(Tag::List(l)) => match l.0.as_slice() {
            [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => Some(Vec3::new(*x, *y, *z)),
            _ => None,
        },
        _ => None,
    }
}

/// Writes Paper's origin (`Paper.Origin`) when there is one.
pub(crate) fn save_origin(origin: Option<Vec3>, out: &mut Compound) {
    if let Some(o) = origin {
        out.insert(
            ORIGIN_KEY,
            List(vec![Tag::Double(o.x), Tag::Double(o.y), Tag::Double(o.z)]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_names_round_trip() {
        for id in 0..20u8 {
            let name = reason_name(id);
            match reason_of(name) {
                Some(back) if name != "DEFAULT" => assert_eq!(back, id),
                Some(back) => assert_eq!(back, 0),
                None => panic!("{name} does not map back"),
            }
        }
        assert_eq!(reason_of("INFECTION"), None);
    }

    #[test]
    fn lure_shortens_the_wait_as_paper() {
        let m = HookMods::default();
        assert_eq!(m.lured_time(300, 100), 200);
        assert_eq!(m.lured_time(300, 600), 1);
        let off = HookMods {
            apply_lure: false,
            ..HookMods::default()
        };
        assert_eq!(off.lured_time(300, 100), 300);
    }
}
