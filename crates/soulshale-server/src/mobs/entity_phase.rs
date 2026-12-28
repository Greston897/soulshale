//! One entity's tick in the walk of the entity phase (`ServerLevel.tick`'s
//! `entityTickList.forEach`): [`WorldMobs::tick_one`], with what the walk lends every entity
//! ([`PhaseRun`]).

use soulshale_base::{BlockPos, LegacyRandom};
use soulshale_data::entity::ids;
use soulshale_game::entities::{Entities, is_mob_kind};
use soulshale_game::level::Level;
use soulshale_game::minecart::{self, MinecartKind};
use soulshale_game::mob::{self, Decision, MobPart, is_special_kind};
use soulshale_game::portal;
use soulshale_game::survival::GameRules;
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
    /// Whether each mob draws from its own stream (`performance.mobs.random-streams`).
    pub(super) mob_streams: bool,
    /// What `max-tnt-per-tick` still allows this tick.
    pub(super) tnt_left: Option<u32>,
    /// `/soulshale profile`: the time of each entity by type and chunk.
    pub(super) profile: Option<crate::profiler::EntityProfile>,
}

/// Whether a player is within 16 blocks of entity `id`, and whether another entity's box
/// reaches its box grown by half a block (what pushing and collisions reach). A box query
/// over the 16-block reach: for the profile's isolation count only.
fn isolation_neighbours(ents: &Entities, id: EntityId) -> (bool, bool) {
    let Some(e) = ents.store.get(id) else {
        return (false, false);
    };
    let aabb = e.aabb();
    let reach = aabb.inflate(16.0, 16.0, 16.0);
    let touch = aabb.inflate(0.5, 0.5, 0.5);
    let (mut near_player, mut near_entity) = (false, false);
    ents.store.for_each_in(&reach, false, |other| {
        if other == id {
            return;
        }
        if ents.player(other).is_some() {
            near_player = true;
        } else if let Some(o) = ents.store.get(other)
            && o.aabb().intersects(&touch)
        {
            near_entity = true;
        }
    });
    (near_player, near_entity)
}

/// The random stream of one mob's tick (docs/parallel-entity-tick.md, step 2): seeded by the
/// level seed, the game time and the mob's network id, so a mob's draws do not depend on the
/// mobs ticked before it. Vanilla draws every mob from the level's one stream in walk order;
/// this is the named deviation of the parallel entity tick.
fn mob_random(level_seed: i64, game_time: i64, network: i32) -> LegacyRandom {
    let mut h = u64::from_ne_bytes(level_seed.to_ne_bytes()) ^ 0x9E37_79B9_7F4A_7C15;
    h ^= u64::from_ne_bytes(game_time.to_ne_bytes()).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= u64::from(u32::from_ne_bytes(network.to_ne_bytes())).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    h = h.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    h ^= h >> 32;
    LegacyRandom::new(i64::from_ne_bytes(h.to_ne_bytes()))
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
        soulshale_platform::span!();
        let (global, frame, state, dimension, rules, hooks) = (
            run.global,
            run.frame,
            run.state,
            run.dimension,
            run.rules,
            run.hooks,
        );
        let (in_end, activation, items) = (run.in_end, run.activation, &run.items);
        let survival = &mut *run.survival;
        let tnt_left = &mut run.tnt_left;
        let profile = &mut run.profile;
        let Some(mut entity) = ents.store.get_mut(id) else {
            return;
        };
        entity.set_old_pos();
        let kind = entity.as_ref().kind();
        let pos = entity.as_ref().pos();
        if let Some(profile) = profile.as_mut() {
            profile.next(kind, BlockPos::containing(pos.x, pos.y, pos.z).chunk());
        }
        if kind == ids::LIGHTNING_BOLT {
            let chunk = BlockPos::containing(pos.x, pos.y, pos.z).chunk();
            if !level.chunks.in_entity_ticking_range(chunk) {
                return;
            }
            std::mem::swap(&mut level.entities, ents);
            self.tick_bolt(level, survival, global, frame, dimension, id);
            std::mem::swap(&mut level.entities, ents);
            return;
        }
        if kind == ids::OMINOUS_ITEM_SPAWNER {
            let chunk = BlockPos::containing(pos.x, pos.y, pos.z).chunk();
            if !level.chunks.in_entity_ticking_range(chunk) {
                return;
            }
            std::mem::swap(&mut level.entities, ents);
            soulshale_game::block::tick_item_spawner(level, id);
            std::mem::swap(&mut level.entities, ents);
            return;
        }
        if kind == ids::ITEM {
            // `ItemEntity.tick` in the same list as every other entity: `baseTick` handles
            // the portal before the item moves.
            let chunk = BlockPos::containing(pos.x, pos.y, pos.z).chunk();
            if !level.chunks.in_entity_ticking_range(chunk) {
                return;
            }
            let items_start = self.cx.timing_start();
            if portal::tick_portal(level, &mut *ents, id, in_end, &mut self.cx.travel) {
                self.cx.timing_end(MobPart::Items, items_start);
                return;
            }
            let burn = {
                let veto = soulshale_game::gameplay_actions::item_inside_veto(level, ents, id);
                let chunks = &level.chunks;
                let (weather, climate) = (&survival.weather, survival.climate());
                let raining = |pos| raining_at(chunks, climate.map(|c| &**c), weather, pos);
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
            self.cx.timing_end(MobPart::Items, items_start);
            return;
        }
        if kind == ids::FALLING_BLOCK || kind == ids::TNT {
            let chunk = BlockPos::containing(pos.x, pos.y, pos.z).chunk();
            if !level.chunks.in_entity_ticking_range(chunk) {
                return;
            }
            // `max-tnt-per-tick`: the rest waits for a later tick.
            if kind == ids::TNT
                && let Some(left) = tnt_left.as_mut()
            {
                if *left == 0 {
                    return;
                }
                *left -= 1;
            }
            self.tick_gravity_entity(level, ents, survival, global, frame, dimension, id);
            return;
        }
        if kind == ids::PLAYER {
            run.players.tick(level, ents, id);
            return;
        }
        let is_mob = is_mob_kind(kind);
        // Entity kinds are disjoint: mobs cannot be special entities, vehicles, missiles or
        // ticking decorations. Keep those classifiers off the common mob hot path; in
        // particular, BoatKind::of otherwise inspects the entity's name on every mob tick.
        let is_special = !is_mob && is_special_kind(kind);
        let is_boat = !is_mob && BoatKind::of(kind).is_some();
        let is_minecart = !is_mob && MinecartKind::of(kind).is_some();
        let is_missile = !is_mob && soulshale_game::mob::is_missile_kind(kind);
        let is_decor = !is_mob && soulshale_game::decoration::ticks(kind);
        if !is_mob
            && !is_special
            && !is_boat
            && !is_minecart
            && !is_missile
            && !is_decor
            && !mob::is_arrow_kind(kind)
            && kind != ids::EXPERIENCE_ORB
            && kind != ids::AREA_EFFECT_CLOUD
        {
            return;
        }
        let chunk = BlockPos::containing(pos.x, pos.y, pos.z).chunk();
        if !level.is_block_ticking(chunk) {
            // `checkDespawn` runs for the whole tick list, also outside the simulation distance.
            if is_mob && level.chunks.visibility(chunk) == Visibility::Ticking {
                self.despawn_idle(ents, state.difficulty(), id);
            }
            return;
        }
        if kind == ids::EXPERIENCE_ORB {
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
        if is_mob && activation {
            match self.activation.check(&mut *ents, id) {
                Decision::Active => {}
                Decision::Throttled => self.cx.ai_throttled = true,
                Decision::Inactive => {
                    if self.despawn_idle(ents, state.difficulty(), id) {
                        return;
                    }
                    if let Some(m) = ents.mob_mut(id) {
                        soulshale_game::mob::activation_age(m);
                    }
                    return;
                }
                Decision::Think => {
                    if self.despawn_idle(ents, state.difficulty(), id) {
                        return;
                    }
                    think = true;
                }
                Decision::Frozen => {
                    // A frozen mob does not tick at all; every 20th tick (staggered by its
                    // network id) it ages in bulk and its despawn may fire, so babies grow
                    // up and the despawn rules still apply.
                    let phase = ents
                        .store
                        .get(id)
                        .map_or(0, |e| u64::from(e.network_id().0.unsigned_abs()));
                    if self.activation.frozen_pulse(phase) {
                        if self.despawn_idle(ents, state.difficulty(), id) {
                            return;
                        }
                        if let Some(m) = ents.mob_mut(id) {
                            soulshale_game::mob::activation_age_bulk(m, 20);
                        }
                    }
                    return;
                }
            }
        }
        // Throwables handle portals inside their tick (`ThrowableProjectile.tick`).
        let throwable = is_missile && ents.missile(id).is_some_and(|d| d.kind.is_throwable());
        if !throwable
            && !think
            && portal::tick_portal(level, &mut *ents, id, in_end, &mut self.cx.travel)
        {
            return;
        }
        // Measurement only (docs/parallel-entity-tick.md, step 1): the mob's neighbours, counted
        // while a profile runs. Nothing here changes the tick.
        if is_mob && let Some(p) = profile.as_mut() {
            let (near_player, near_entity) = isolation_neighbours(&*ents, id);
            p.mob_ticked(near_player, near_entity);
        }
        let setup = self.cx.timing_start();
        // A mob draws from its own stream (`mob_random`); the other entities from the level's.
        let mob_stream = (is_mob && run.mob_streams).then(|| {
            let network = ents.store.get(id).map_or(0, |e| e.network_id().0);
            mob_random(level.seed(), level.game_time(), network)
        });
        let lent = mob_stream.is_none();
        let mut random = mob_stream.unwrap_or_else(|| level.lend_random());
        // The mob's effects go to a reused buffer, appended to the world's effects after the
        // tick: the same order as writing them straight to the world, and no allocation.
        let clock = survival.env_clock();
        let mut effects = std::mem::take(&mut self.effect_scratch);
        {
            let blocks = WorldBlocks(&level.chunks);
            // The block reads of this tick, remembered: the walk, the fluids, the support
            // check and `on_pos` read the same cells of the mob's box several times, and a
            // block cannot change while the entity ticks (its actions are queued). The stamp
            // of the chunk system drops the cache the moment that stops being true.
            let cached = crate::survival::CachedBlocks::new(&blocks);
            let (weather, climate) = (survival.weather, survival.climate().cloned());
            let chunks = &level.chunks;
            let raining = move |pos| raining_at(chunks, climate.as_deref(), &weather, pos);
            let mut no_gateway = |_| false;
            let names =
                |name: &str, uuid| crate::scoreboard::display_name(&global.parts(), name, uuid);
            let teams = |holder: &str| crate::scoreboard::entity_team(&global.parts(), holder);
            let mut env = crate::survival::env_over(
                clock,
                &mut effects,
                level.game_data(),
                &level.seeds,
                &mut random,
                state,
                rules,
                &cached,
                &raining,
                dimension,
                &mut no_gateway,
                hooks,
                &names,
                &teams,
            );
            let level_ref: &Level = level;
            self.cx.timing_end(MobPart::Setup, setup);
            let dispatch = self.cx.timing_start();
            if think {
                mob::think(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else if is_mob {
                mob::tick(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else if is_special {
                mob::special_tick(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else if is_boat {
                vehicle::tick_boat(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else if is_minecart {
                minecart::tick(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else if mob::is_arrow_kind(kind) {
                mob::tick_arrow(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            } else if is_missile {
                soulshale_game::mob::missile_tick(
                    level_ref,
                    &mut *ents,
                    &mut env,
                    &mut self.cx,
                    id,
                );
            } else if kind == ids::AREA_EFFECT_CLOUD {
                soulshale_game::effect::cloud_tick(
                    level_ref,
                    &mut *ents,
                    &mut env,
                    &mut self.cx,
                    id,
                );
            } else if is_decor {
                soulshale_game::decoration::tick(level_ref, &mut *ents, &mut env, &mut self.cx, id);
            }
            self.cx.timing_end(MobPart::Dispatch, dispatch);
        }
        survival.effects.append(&mut effects);
        self.effect_scratch = effects;
        if lent {
            level.restore_random(random);
        }
        self.cx.ai_throttled = false;
        if !self.cx.actions.is_empty() || !self.cx.dragon_events.is_empty() {
            std::mem::swap(&mut level.entities, ents);
            let actions = self.cx.timing_start();
            self.apply_actions(level, survival, global, frame, dimension);
            self.cx.timing_end(MobPart::Actions, actions);
            std::mem::swap(&mut level.entities, ents);
        }
        if !throwable && !think {
            portal::enter_portals(level, &mut *ents, id, &mut self.cx.gateways);
        }
        if ents.mob(id).is_some_and(|m| m.removed) {
            ents.despawn_removed_mob(id);
        }
        self.cx.despawn_removed(&mut *ents);
    }

    /// `checkDespawn` of a mob that does not tick ([`mob::living::check_despawn_idle`]);
    /// a despawned mob leaves the world. Returns whether it did.
    fn despawn_idle(
        &mut self,
        ents: &mut Entities,
        difficulty: soulshale_game::survival::Difficulty,
        id: EntityId,
    ) -> bool {
        if !mob::check_despawn_idle(ents, &self.cx, difficulty, id) {
            return false;
        }
        ents.despawn_removed_mob(id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::mob_random;

    #[test]
    fn a_mobs_stream_depends_only_on_its_seed_time_and_network_id() {
        let draws = |seed, time, net| {
            let mut r = mob_random(seed, time, net);
            (0..8).map(|_| r.next_bits(32)).collect::<Vec<_>>()
        };
        let a = draws(42, 1000, 7);
        assert_eq!(a, draws(42, 1000, 7), "same inputs, same draws");
        assert_ne!(a, draws(42, 1000, 8), "another mob draws another stream");
        assert_ne!(a, draws(42, 1001, 7), "the next tick draws another stream");
        assert_ne!(a, draws(43, 1000, 7), "another world draws another stream");
    }
}
