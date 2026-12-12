//! The players' ticks of a world (`ServerPlayer.doTick` in the connection tick): on the
//! world's thread, or in lane rounds of the world's entity rounds
//! (`crate::mobs::WorldMobs::player_ticks`), where every runner ticks its players in player
//! order ([`WorldSurvival::tick_player_units`]) and the world finishes the phase
//! ([`WorldSurvival::finish_player_ticks`]).

use soulshale_base::BlockPos;
use soulshale_game::entities::Entities;
use soulshale_game::level::block_entity::BlockEntity;
use soulshale_game::portal::PortalKind;
use soulshale_game::survival::Effect;
use soulshale_game::survival::player::{self, Env, TickResult};
use soulshale_protocol::SharedPacket;
use soulshale_protocol::packets::play::clientbound::RemoveEntities;
use soulshale_protocol::types::VarIntList;
use soulshale_world::entity::EntityId;

use super::{WorldBlocks, WorldSurvival, raining_at};
use crate::compute::Compute;
use crate::global::Global;

/// The players' walks through the blocks of their tick (`applyEffectsFromBlocks`) worked out
/// ahead into `out` (by partition and player row), in parallel against the blocks as they are now; each
/// player's tick takes its walk only for the same way while the blocks are unchanged.
fn inside_ahead(
    compute: &Compute,
    entities: &soulshale_game::entities::Entities,
    blocks: &WorldBlocks<'_>,
    facts: &soulshale_game::survival::blocks::BlockFacts,
    out: &mut Vec<Vec<soulshale_game::survival::blocks::InsideAhead>>,
) {
    let store = &entities.store;
    out.resize_with(entities.parts().len(), Vec::new);
    for (p, out) in entities.parts().iter().zip(out.iter_mut()) {
        let (ids, rows) = p.players.rows();
        out.resize_with(rows.len(), Default::default);
        inside_ahead_part(compute, store, blocks, facts, ids, rows, out);
    }
}

/// [`inside_ahead`] of the players of one partition.
fn inside_ahead_part(
    compute: &Compute,
    store: &soulshale_world::entity::EntityStore,
    blocks: &WorldBlocks<'_>,
    facts: &soulshale_game::survival::blocks::BlockFacts,
    ids: &[EntityId],
    rows: &[soulshale_game::entities::PlayerRow],
    out: &mut [soulshale_game::survival::blocks::InsideAhead],
) {
    compute.parts(out, crate::players::AHEAD_PART, |offset, part| {
        for (out, (id, player)) in part
            .iter_mut()
            .zip(ids[offset..].iter().zip(&rows[offset..]))
        {
            out.clear();
            let (Some(e), Some(player)) = (store.get(*id), player.as_deref()) else {
                continue;
            };
            soulshale_game::survival::blocks::inside_blocks_ahead(
                blocks,
                facts,
                e.dims(),
                player.survival.fall_distance > 2.5,
                &player.connection.movement.path,
                e.pos(),
                out,
            );
        }
    });
}

/// What the players' tick asks of the world's portals.
#[derive(Debug, Default)]
pub(crate) struct PortalRequests {
    /// Players that go through a portal now: the portal and the block it entered.
    pub(crate) travels: Vec<(EntityId, PortalKind, BlockPos)>,
    /// Gateways that took a player this tick and start their cooldown.
    pub(crate) gateways: Vec<BlockPos>,
}

/// What the players' ticks of one runner leave for after the phase, in player order.
#[derive(Debug, Default)]
pub(crate) struct PlayerTicksOut {
    /// Players whose death animation ended or whose end credits started: they leave the
    /// others' view ([`WorldSurvival::finish_player_ticks`]).
    pub(crate) removed: Vec<EntityId>,
    pub(crate) portals: PortalRequests,
    /// In a round, where each unit's entries end.
    runs: PlayerTicksRuns,
}

/// Where each unit's entries of a [`PlayerTicksOut`] end.
#[derive(Debug, Default)]
struct PlayerTicksRuns {
    removed: soulshale_base::order::Runs,
    travels: soulshale_base::order::Runs,
    gateways: soulshale_base::order::Runs,
}

impl PlayerTicksOut {
    /// The unit at `position` of a round ended.
    fn mark(&mut self, position: u64) {
        self.runs.removed.mark(position, self.removed.len());
        self.runs.travels.mark(position, self.portals.travels.len());
        self.runs
            .gateways
            .mark(position, self.portals.gateways.len());
    }

    /// The outputs of a round's runners in player order.
    pub(crate) fn merge(runners: Vec<PlayerTicksOut>) -> PlayerTicksOut {
        use soulshale_base::order::merge_runs_owned;
        let mut removed = Vec::with_capacity(runners.len());
        let mut travels = Vec::with_capacity(runners.len());
        let mut gateways = Vec::with_capacity(runners.len());
        for runner in runners {
            let PlayerTicksOut {
                removed: r,
                portals:
                    PortalRequests {
                        travels: t,
                        gateways: g,
                    },
                runs,
            } = runner;
            removed.push((r, runs.removed));
            travels.push((t, runs.travels));
            gateways.push((g, runs.gateways));
        }
        let mut out = PlayerTicksOut::default();
        merge_runs_owned(&mut out.removed, removed);
        merge_runs_owned(&mut out.portals.travels, travels);
        merge_runs_owned(&mut out.portals.gateways, gateways);
        out
    }
}

/// What every runner of the players' ticks shares (read only).
#[derive(Clone, Copy)]
pub(crate) struct PlayerTicks<'a> {
    pub(crate) global: &'a Global,
    pub(crate) dimension: &'a str,
    /// Only the rest of the tick after a portal brought the player here.
    pub(crate) after_portal: bool,
    /// The players' walks through the blocks worked out ahead (empty: none).
    pub(crate) ahead: &'a [Vec<soulshale_game::survival::blocks::InsideAhead>],
}

/// The entities between the steps of a player's tick (`env.lend` is set while players tick).
#[allow(clippy::expect_used, reason = "`env.lend` is set while players tick")]
fn lent<R>(env: &mut Env<'_>, f: impl FnOnce(&mut Entities, &mut Env<'_>) -> R) -> R {
    let lend = env.lend.take().expect("the players' world is lent");
    let r = f(lend.entities(), env);
    env.lend = Some(lend);
    r
}

impl WorldSurvival {
    /// `ServerPlayer.doTick` of every player, in the connection tick. Players whose death
    /// animation ended or whose end credits started disappear for the others; players going
    /// through portals and the gateways they entered go to `portals`. A world whose entity
    /// rounds can take the players ticks them in lanes instead
    /// (`crate::mobs::WorldMobs::player_ticks`): [`Self::tick_player_units`] on every runner,
    /// then [`Self::finish_player_ticks`].
    pub(crate) fn do_tick(
        &mut self,
        level: &mut soulshale_game::level::Level,
        cx: &mut soulshale_game::mob::MobContext,
        global: &Global,
        dimension: &str,
        portals: &mut PortalRequests,
    ) {
        if level.entities.no_players() {
            self.tick_without_players(level, global);
        } else {
            self.tick_players(level, cx, global, dimension, portals, None);
        }
    }

    /// The rest of the tick of the player `id`, which a portal just brought to this world
    /// (`player::tick_after_portal`).
    pub(crate) fn finish_portal_tick(
        &mut self,
        level: &mut soulshale_game::level::Level,
        cx: &mut soulshale_game::mob::MobContext,
        global: &Global,
        dimension: &str,
        id: EntityId,
    ) {
        self.tick_players(
            level,
            cx,
            global,
            dimension,
            &mut PortalRequests::default(),
            Some(id),
        );
    }

    /// [`Self::tick_players`] of a world without players: no player ticks, and nothing to
    /// work ahead for.
    fn tick_without_players(&mut self, world: &mut soulshale_game::level::Level, global: &Global) {
        self.ticking.clear();
        if !self.inside_ahead.is_empty() {
            self.inside_ahead = Vec::new();
        }
        crate::scoreboard::update_criteria(global, &mut world.entities);
        self.deliver(world, global);
    }

    /// [`Self::do_tick`] on the world's thread, or with `arrived` only the rest of that
    /// player's tick.
    fn tick_players(
        &mut self,
        world: &mut soulshale_game::level::Level,
        cx: &mut soulshale_game::mob::MobContext,
        global: &Global,
        dimension: &str,
        portals: &mut PortalRequests,
        arrived: Option<EntityId>,
    ) {
        let mut ahead = std::mem::take(&mut self.inside_ahead);
        if arrived.is_none()
            && let Some(compute) = self
                .compute
                .as_ref()
                .filter(|c| crate::players::works_ahead(c, world.entities.player_count()))
        {
            let blocks = WorldBlocks(&world.chunks);
            let facts = &global.level.block_facts;
            inside_ahead(compute, &world.entities, &blocks, facts, &mut ahead);
        } else if !ahead.is_empty() {
            ahead = Vec::new();
        }
        let mut ids = std::mem::take(&mut self.ticking);
        ids.clear();
        ids.extend(
            world
                .entities
                .all_players()
                .map(|(id, _)| id)
                .filter(|&id| arrived.is_none_or(|a| a == id)),
        );
        let mut out = PlayerTicksOut {
            removed: std::mem::take(&mut self.scratch),
            portals: std::mem::take(portals),
            runs: PlayerTicksRuns::default(),
        };
        let units = ids.iter().map(|&id| (0, id));
        let ticks = PlayerTicks {
            global,
            dimension,
            after_portal: arrived.is_some(),
            ahead: &ahead,
        };
        self.tick_player_units(world, cx, &ticks, units, &mut out, None);
        self.ticking = ids;
        self.inside_ahead = ahead;
        *portals = out.portals;
        self.finish_player_ticks(world, global, &mut out.removed);
        self.scratch = out.removed;
    }

    /// The players' ticks of `units` (position and player, in player order) on one runner:
    /// the world's thread, or a runner of a round (`runner`), which takes the turn of every
    /// unit and gives the shared streams back after it. What the ticks leave for after the
    /// phase goes to `out`; their effects wait for [`Self::finish_player_ticks`].
    pub(crate) fn tick_player_units(
        &mut self,
        world_mut: &mut soulshale_game::level::Level,
        cx: &mut soulshale_game::mob::MobContext,
        ticks: &PlayerTicks<'_>,
        units: impl IntoIterator<Item = (u64, EntityId)>,
        out: &mut PlayerTicksOut,
        runner: Option<&soulshale_base::order::Runner>,
    ) {
        let PlayerTicks {
            global,
            dimension,
            after_portal,
            ahead,
        } = *ticks;
        let level = &global.level;
        let rules = level.rules().clone();
        // The players' `pushEntities` and `touch` see the level without its entities, as the
        // mob ticks do.
        let mut ents = std::mem::take(&mut world_mut.entities);
        let mut random = world_mut.lend_random();
        {
            let world: &soulshale_game::level::Level = world_mut;
            let (chunks, block_entities) = (&world.chunks, &world.block_entities);
            let blocks = WorldBlocks(chunks);
            let (weather, climate) = (self.weather, self.climate.clone());
            let raining = |pos| raining_at(chunks, climate.as_deref(), &weather, pos);
            let hooks = crate::plugins::Hooks::of(global, dimension);
            let names = |name: &str, uuid| crate::scoreboard::display_name(global, name, uuid);
            let teams = |holder: &str| crate::scoreboard::entity_team(global, holder);
            // The plugins' damage and death events of a ticking player see the world.
            let mut spares = self.lend_spares.take();
            let mut solids = Vec::new();
            for (position, id) in units {
                if let Some(runner) = runner {
                    runner.advance(position);
                }
                // `EndGatewayBlock.entityInside`: a gateway takes a player unless it cools
                // down, then starts its cooldown (applied after the tick, seen at once by the
                // others).
                let gateways = &mut out.portals.gateways;
                let mut enter_gateway = |pos: BlockPos| {
                    let ready = matches!(
                        block_entities.get(pos),
                        Some(BlockEntity::EndGateway(gateway)) if !gateway.is_cooling_down()
                    ) && !gateways.contains(&pos);
                    if ready {
                        gateways.push(pos);
                    }
                    ready
                };
                let result = {
                    let mut lend =
                        player::PlayerLend::new(Some(world), &mut ents, &hooks, &mut spares);
                    let mut env = self.env(
                        &mut random,
                        level,
                        &rules,
                        &blocks,
                        &raining,
                        dimension,
                        &mut enter_gateway,
                        &hooks,
                        &names,
                        &teams,
                    );
                    env.border = Some(&world.border);
                    env.inside_ahead = ahead;
                    env.lend = Some(&mut lend);
                    tick_player(&mut env, world, cx, id, after_portal, &mut solids)
                };
                match result {
                    Some(TickResult::Remove | TickResult::Credits) => out.removed.push(id),
                    Some(TickResult::Portal(kind, entry)) => {
                        out.portals.travels.push((id, kind, entry));
                    }
                    Some(TickResult::Alive) | None => {}
                }
                if let Some(runner) = runner {
                    // The level is read only here: of its streams only the lent random moves.
                    runner.give_back(soulshale_base::order::Stream::Level, &mut random);
                    cx.give_back(runner);
                    soulshale_game::lanes::streams::give_back(runner);
                    ents.mark_unit(position);
                    cx.mark_unit(position);
                    self.mark_unit(position);
                    out.mark(position);
                }
            }
            self.lend_spares = spares;
        }
        world_mut.entities = ents;
        world_mut.restore_random(random);
    }

    /// The end of the players' ticks on the world's thread: the players in `removed` leave
    /// the others' view, the scoreboard criteria update and the effects are delivered.
    pub(crate) fn finish_player_ticks(
        &mut self,
        world: &mut soulshale_game::level::Level,
        global: &Global,
        removed: &mut Vec<EntityId>,
    ) {
        let mut seen = Vec::new();
        for id in removed.drain(..) {
            // `ChunkMap.removeEntity` → `TrackedEntity.removePlayer`: everything the player saw
            // leaves its view (the viewers drop it without packets from now on).
            seen.clear();
            self.tracker.seen_of(id, &mut seen);
            if !seen.is_empty() {
                self.effects.push(Effect::To {
                    player: id,
                    packet: SharedPacket::of(&RemoveEntities {
                        ids: VarIntList(seen.iter().map(|n| n.0).collect()),
                    }),
                });
            }
            // `remove(KILLED)`: the entity leaves the others' view; the player itself stays
            // until it respawns.
            if let Some(entity) = world.entities.store.get(id) {
                self.effects.push(Effect::Tracking {
                    entity: id,
                    with_self: false,
                    packet: SharedPacket::of(&RemoveEntities {
                        ids: VarIntList(vec![entity.network_id().0]),
                    }),
                });
            }
            // `updatePlayerStatus(false)` → `applyChunkTrackingView(EMPTY)`: the player tracks
            // no chunk until it respawns, so it gets no block, light or block entity updates
            // and no chunks; `dropChunk` sends a dead player no forget packets.
            if let Some(player) = world.entities.player_mut(id) {
                player.connection.chunks.reset();
            }
        }
        crate::scoreboard::update_criteria(global, &mut world.entities);
        self.deliver(world, global);
    }
}

/// One player's `doTick` (with `after_portal`, the rest of it after a portal brought the
/// player here): the base tick with the effects, `updatingUsingItem`, `aiStep` with
/// `pushEntities` and `touch`, and the end of the tick. `None` when the player is gone.
fn tick_player(
    env: &mut Env<'_>,
    world: &soulshale_game::level::Level,
    cx: &mut soulshale_game::mob::MobContext,
    id: EntityId,
    after_portal: bool,
    solids: &mut Vec<soulshale_base::Aabb>,
) -> Option<TickResult> {
    if let Some(lend) = env.lend.as_deref_mut() {
        player::forget_last_hurt_by_mob(lend.entities(), id, !after_portal);
    }
    // The base tick with the effects.
    let base = player::with_player(env, id, |entity, data, env| {
        if after_portal {
            std::ops::ControlFlow::Continue(player::base_tick_after_portal(entity, data, env))
        } else {
            player::do_tick_base(entity, data, env)
        }
    })?;
    let result = match base {
        std::ops::ControlFlow::Break(result) => result,
        std::ops::ControlFlow::Continue(result) => {
            // `updatingUsingItem`, then `aiStep` and the rest of the tick.
            lent(env, |entities, env| {
                soulshale_game::player::using::tick(entities, env, id);
                player::client_travel::server_step_solids(entities, id, solids);
            });
            let result = player::with_player(env, id, |entity, data, env| {
                player::do_tick_ai(entity, data, env, result, solids)
            })?;
            // `pushEntities` and `touch` at the end of the player's `aiStep`; the world picks
            // up items, arrows and orbs in the connection tick.
            lent(env, |entities, env| {
                soulshale_game::mob::living::player_ai_step_end(
                    world,
                    entities,
                    env,
                    cx,
                    id,
                    |_, _| {},
                );
            });
            player::with_player(env, id, |entity, data, env| {
                tick_end(entity, data, env, result)
            })?
        }
    };
    // A death protection used in the tick teleports (`teleport_randomly`).
    lent(env, |entities, env| {
        soulshale_game::player::chorus::apply_pending_teleports(entities, env, id);
    });
    Some(result)
}

/// `player::do_tick_end` with Bukkit's `EntityPoseChangeEvent` when the player's pose changed.
fn tick_end(
    entity: &mut soulshale_world::entity::EntityMut<'_>,
    data: &mut soulshale_game::player::PlayerData,
    env: &mut Env<'_>,
    result: TickResult,
) -> TickResult {
    let before = entity.as_ref().pose();
    let result = player::do_tick_end(entity, data, env, result);
    let pose = entity.as_ref().pose();
    let action = soulshale_game::gameplay_actions::action::POSE_CHANGE;
    if pose != before && soulshale_game::gameplay_actions::wants(env.hooks, action) {
        let uuid = entity.as_ref().uuid();
        player::event_world(env, entity, data, |hooks, world| {
            soulshale_game::gameplay_actions::player_pose_changed(hooks, world, uuid, pose);
        });
    }
    result
}
