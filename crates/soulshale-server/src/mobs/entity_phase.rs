//! One entity's tick in the walk of the entity phase (`ServerLevel.tick`'s
//! `entityTickList.forEach`): [`WorldMobs::tick_one`], with what the walk lends every entity
//! ([`PhaseRun`]).

use std::sync::Arc;

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_game::block::weather::Climate;
use soulshale_game::entities::{Entities, is_mob_kind};
use soulshale_game::level::Level;
use soulshale_game::minecart::{self, MinecartKind};
use soulshale_game::mob::activation::Decision;
use soulshale_game::mob::boss::special::{self, is_special_kind};
use soulshale_game::mob::{self, projectile};
use soulshale_game::portal;
use soulshale_game::survival::rules::GameRules;
use soulshale_game::vehicle::{self, BoatKind};
use soulshale_world::chunks::Visibility;
use soulshale_world::entity::EntityId;

use super::{ItemTick, WorldMobs};
use crate::global::Global;
use crate::survival::{WorldBlocks, WorldSurvival, raining_at};

/// What the walk of the entity phase lends each entity's tick, and what it carries from one
/// entity to the next.
pub(super) struct PhaseRun<'a> {
    pub(super) survival: &'a mut WorldSurvival,
    /// Shared climate handle for this walk, avoiding a per-entity `Arc` clone.
    pub(super) climate: Option<Arc<Climate>>,
    pub(super) global: &'a Global,
    /// The server's handle and operator tools.
    pub(super) frame: &'a std::sync::Arc<crate::frame::Frame>,
    pub(super) state: &'a crate::level::LevelState,
    pub(super) dimension: &'a str,
    pub(super) rules: &'a GameRules,
    pub(super) hooks: &'a crate::plugins::Hooks<'a>,
    pub(super) items: ItemTick,
    /// The players' `ServerPlayer.tick`.
    pub(super) players: &'a crate::players::PlayerWalk<'a>,
    pub(super) in_end: bool,
    /// Whether the activation range is on (`performance.activation-range`).
    pub(super) activation: bool,
    /// What `max-tnt-per-tick` still allows this tick.
    pub(super) tnt_left: Option<u32>,
    /// `/soulshale profile`: the time of each entity by type and chunk.
    pub(super) profile: Option<crate::profiler::EntityProfile>,
}

impl PhaseRun<'_> {
    /// Closes any active entity timing sample before work outside an entity's tick.
    #[inline]
    pub(super) fn pause_profile(&mut self) {
        if let Some(profile) = &mut self.profile {
            profile.finish();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TickKind {
    Mob,
    Special,
    Boat,
    Minecart,
    Arrow,
    Missile,
    Orb,
    Cloud,
    Decor,
}

#[inline]
fn classify_kind(kind: EntityTypeId) -> Option<TickKind> {
    if is_mob_kind(kind) {
        Some(TickKind::Mob)
    } else if is_special_kind(kind) {
        Some(TickKind::Special)
    } else if BoatKind::of(kind).is_some() {
        Some(TickKind::Boat)
    } else if MinecartKind::of(kind).is_some() {
        Some(TickKind::Minecart)
    } else if projectile::is_arrow_kind(kind) {
        Some(TickKind::Arrow)
    } else if soulshale_game::mob::missile::is_missile_kind(kind) {
        Some(TickKind::Missile)
    } else if kind == ids::EXPERIENCE_ORB {
        Some(TickKind::Orb)
    } else if kind == ids::AREA_EFFECT_CLOUD {
        Some(TickKind::Cloud)
    } else if soulshale_game::decoration::ticks(kind) {
        Some(TickKind::Decor)
    } else {
        None
    }
}

#[inline]
fn start_profile(
    profile: &mut Option<crate::profiler::EntityProfile>,
    kind: EntityTypeId,
    chunk: ChunkPos,
) {
    if let Some(profile) = profile.as_mut() {
        profile.next(kind, chunk);
    }
}

#[inline]
fn stop_profile(profile: &mut Option<crate::profiler::EntityProfile>) {
    if let Some(profile) = profile.as_mut() {
        profile.finish();
    }
}

impl WorldMobs {
    /// The tick of entity `id` in the walk; `ents` are the world's entities, taken out of
    /// `level` (they go back into it around the ticks that need the whole level).
    #[allow(
        clippy::too_many_lines,
        reason = "the per-kind dispatch of the walk, one branch per kind as in `ServerLevel.tick`"
    )]
    pub(super) fn tick_one(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        ents: &mut Entities,
        id: EntityId,
    ) {
        let (global, frame, state, dimension, rules, hooks) = (
            run.global,
            run.frame,
            run.state,
            run.dimension,
            run.rules,
            run.hooks,
        );
        let (in_end, activation, items, climate) = (
            run.in_end,
            run.activation,
            &run.items,
            run.climate.as_deref(),
        );
        let survival = &mut *run.survival;
        let tnt_left = &mut run.tnt_left;
        let profile = &mut run.profile;
        let Some(mut entity) = ents.store.get_mut(id) else {
            stop_profile(profile);
            return;
        };
        entity.set_old_pos();
        let kind = entity.as_ref().kind();
        let pos = entity.as_ref().pos();
        let chunk = BlockPos::containing(pos.x, pos.y, pos.z).chunk();
        if kind == ids::LIGHTNING_BOLT {
            if !level.chunks.in_entity_ticking_range(chunk) {
                stop_profile(profile);
                return;
            }
            start_profile(profile, kind, chunk);
            std::mem::swap(&mut level.entities, ents);
            self.tick_bolt(level, survival, global, frame, dimension, id);
            std::mem::swap(&mut level.entities, ents);
            return;
        }
        if kind == ids::OMINOUS_ITEM_SPAWNER {
            if !level.chunks.in_entity_ticking_range(chunk) {
                stop_profile(profile);
                return;
            }
            start_profile(profile, kind, chunk);
            std::mem::swap(&mut level.entities, ents);
            soulshale_game::block::trial_spawner::tick_item_spawner(level, id);
            std::mem::swap(&mut level.entities, ents);
            return;
        }
        if kind == ids::ITEM {
            // `ItemEntity.tick` in the same list as every other entity: `baseTick` handles
            // the portal before the item moves.
            if !level.chunks.in_entity_ticking_range(chunk) {
                stop_profile(profile);
                return;
            }
            start_profile(profile, kind, chunk);
            if portal::tick_portal(level, &mut *ents, id, in_end, &mut self.cx.travel) {
                return;
            }
            let burn = {
                let veto = soulshale_game::gameplay_actions::item_inside_veto(level, ents, id);
                let chunks = &level.chunks;
                let weather = &survival.weather;
                let raining = |pos| raining_at(chunks, climate, weather, pos);
                crate::blocks::tick_item(
                    &mut *ents,
                    level,
                    id,
                    level.min_y(),
                    items.settings,
                    &mut self.item_scratch,
                    &soulshale_game::item_entity::FireWorld {
                        blocks: &WorldBlocks(chunks),
                        facts: &state.block_facts,
                        types: &state.damage_types,
                        raining_at: &raining,
                        reacts: &|s| level.has_entity_inside(s),
                        veto: veto.as_ref().map(|v| v as _),
                    },
                )
            };
            if !burn.is_none() {
                // Rare: the item took fire or lava damage.
                std::mem::swap(&mut level.entities, ents);
                soulshale_game::item_entity::burn_effects(level, id, &burn);
                std::mem::swap(&mut level.entities, ents);
            }
            portal::enter_portals(level, &mut *ents, id, &mut self.cx.gateways);
            return;
        }
        if kind == ids::FALLING_BLOCK || kind == ids::TNT {
            if !level.chunks.in_entity_ticking_range(chunk) {
                stop_profile(profile);
                return;
            }
            // `max-tnt-per-tick`: the rest waits for a later tick — but the fuse never
            // pauses, and the blast runs within the explosion budget while it waits
            // (`performance.explosions.tick-budget-ms`).
            if kind == ids::TNT
                && let Some(left) = tnt_left.as_mut()
            {
                if *left == 0 {
                    std::mem::swap(&mut level.entities, ents);
                    soulshale_game::block::tnt::waiting_tick(level, id);
                    std::mem::swap(&mut level.entities, ents);
                    self.apply_explosion_hurts(level, survival, global, frame, dimension);
                    stop_profile(profile);
                    return;
                }
                *left -= 1;
            }
            start_profile(profile, kind, chunk);
            self.tick_gravity_entity(level, ents, survival, global, frame, dimension, id);
            return;
        }
        if kind == ids::PLAYER {
            start_profile(profile, kind, chunk);
            run.players.tick(level, ents, id);
            return;
        }
        let Some(tick_kind) = classify_kind(kind) else {
            stop_profile(profile);
            return;
        };
        let is_mob = tick_kind == TickKind::Mob;
        if !level.is_block_ticking(chunk) {
            stop_profile(profile);
            // `checkDespawn` runs for the whole tick list, also outside the simulation distance.
            if is_mob && level.chunks.visibility(chunk) == Visibility::Ticking {
                self.despawn_idle(ents, state.difficulty(), id, true);
            }
            return;
        }
        start_profile(profile, kind, chunk);
        if tick_kind == TickKind::Orb {
            if portal::tick_portal(level, &mut *ents, id, in_end, &mut self.cx.travel) {
                return;
            }
            std::mem::swap(&mut level.entities, ents);
            soulshale_game::entities::tick_entity(level, id, kind);
            std::mem::swap(&mut level.entities, ents);
            portal::enter_portals(level, &mut *ents, id, &mut self.cx.gateways);
            return;
        }
        // `performance.activation-range`: inactive mobs only age or think.
        let mut think = false;
        self.cx.ai_throttled = false;
        if is_mob {
            let decision = if activation {
                let start = self
                    .cx
                    .profile_parts
                    .as_ref()
                    .map(|_| soulshale_platform::time::now());
                let decision = self.activation.check(&mut *ents, id);
                if let (Some(start), Some(parts)) = (start, self.cx.profile_parts.as_mut()) {
                    parts.record(kind, mob::profile::MobPart::Activation, start.elapsed());
                }
                decision
            } else {
                Decision::Active
            };
            if let Some(profile) = profile.as_mut() {
                let index = match decision {
                    Decision::Active => 0,
                    Decision::Throttled => 1,
                    Decision::Inactive => 2,
                    Decision::Think => 3,
                };
                profile.decisions.entry(kind).or_default()[index] += 1;
            }
            match decision {
                Decision::Active => {}
                Decision::Throttled => self.cx.ai_throttled = true,
                Decision::Inactive => {
                    if self.despawn_idle(ents, state.difficulty(), id, false) {
                        return;
                    }
                    if let Some(m) = ents.mob_mut(id) {
                        soulshale_game::mob::activation::age(m);
                    }
                    return;
                }
                Decision::Think => {
                    if self.despawn_idle(ents, state.difficulty(), id, false) {
                        return;
                    }
                    think = true;
                }
            }
        }
        // Throwables handle portals inside their tick (`ThrowableProjectile.tick`).
        let throwable = tick_kind == TickKind::Missile
            && ents.missile(id).is_some_and(|d| d.kind.is_throwable());
        if !throwable
            && !think
            && portal::tick_portal(level, &mut *ents, id, in_end, &mut self.cx.travel)
        {
            return;
        }
        let mut random = level.lend_random();
        {
            let blocks = WorldBlocks(&level.chunks);
            let weather = survival.weather;
            let chunks = &level.chunks;
            let raining = move |pos| raining_at(chunks, climate, &weather, pos);
            let mut no_gateway = |_| false;
            let names =
                |name: &str, uuid| crate::scoreboard::display_name(&global.parts(), name, uuid);
            let teams = |holder: &str| crate::scoreboard::entity_team(&global.parts(), holder);
            let mut env = survival.env(
                &mut random,
                state,
                rules,
                &blocks,
                &raining,
                dimension,
                &mut no_gateway,
                hooks,
                &names,
                &teams,
            );
            let level_ref: &Level = level;
            if think {
                mob::think(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else {
                match tick_kind {
                    TickKind::Mob => mob::tick(level_ref, &mut *ents, &mut env, &mut self.cx, id),
                    TickKind::Special => {
                        special::tick(level_ref, &mut *ents, &mut env, &mut self.cx, id);
                    }
                    TickKind::Boat => {
                        vehicle::tick_boat(level_ref, &mut *ents, &mut env, &mut self.cx, id);
                    }
                    TickKind::Minecart => {
                        minecart::tick(level_ref, &mut *ents, &mut env, &mut self.cx, id);
                    }
                    TickKind::Arrow => {
                        projectile::tick_arrow(level_ref, &mut *ents, &mut env, &mut self.cx, id);
                    }
                    TickKind::Missile => soulshale_game::mob::missile::tick(
                        level_ref,
                        &mut *ents,
                        &mut env,
                        &mut self.cx,
                        id,
                    ),
                    TickKind::Cloud => soulshale_game::effect::cloud::tick(
                        level_ref,
                        &mut *ents,
                        &mut env,
                        &mut self.cx,
                        id,
                    ),
                    TickKind::Decor => soulshale_game::decoration::tick(
                        level_ref,
                        &mut *ents,
                        &mut env,
                        &mut self.cx,
                        id,
                    ),
                    TickKind::Orb => {}
                }
            }
        }
        level.restore_random(random);
        self.cx.ai_throttled = false;
        if !self.cx.actions.is_empty() || !self.cx.dragon_events.is_empty() {
            std::mem::swap(&mut level.entities, ents);
            self.apply_actions(level, survival, global, frame, dimension);
            std::mem::swap(&mut level.entities, ents);
        }
        if !throwable && !think {
            portal::enter_portals(level, &mut *ents, id, &mut self.cx.gateways);
        }
        if is_mob && ents.mob(id).is_some_and(|m| m.removed) {
            ents.despawn_removed_mob(id);
        }
        self.cx.despawn_removed(&mut *ents);
    }

    /// `checkDespawn` of a mob that does not tick ([`mob::living::check_despawn_idle`]);
    /// a despawned mob leaves the world. Returns whether it did.
    fn despawn_idle(
        &mut self,
        ents: &mut Entities,
        difficulty: soulshale_game::survival::rules::Difficulty,
        id: EntityId,
        outside: bool,
    ) -> bool {
        let sample = self.cx.profile_parts.as_ref().and_then(|_| {
            ents.store
                .get(id)
                .map(|e| (e.kind(), soulshale_platform::time::now()))
        });
        let removed = mob::living::check_despawn_idle(ents, &self.cx, difficulty, id);
        if let (Some((kind, start)), Some(parts)) = (sample, self.cx.profile_parts.as_mut()) {
            let part = if outside {
                mob::profile::MobPart::DespawnOutside
            } else {
                mob::profile::MobPart::DespawnIdle
            };
            parts.record(kind, part, start.elapsed());
        }
        if !removed {
            return false;
        }
        ents.despawn_removed_mob(id);
        true
    }
}
