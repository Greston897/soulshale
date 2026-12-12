//! The connection tick of a world's players (`ServerGamePacketListenerImpl.tick`).

use soulshale_game::level::Level;
use soulshale_game::player::movement::Body;
use soulshale_world::entity::{EntityFlags, EntityId};

use super::{LATENCY_UPDATE_TICKS, WorldBlocks, WorldPlayers, join};
use crate::compute::Compute;
use crate::global::Global;
use crate::player_list::Uuid;

impl WorldPlayers {
    /// The connection tick (`ServerGamePacketListenerImpl.tick`) after the world tick.
    pub(crate) fn tick_connections(
        &mut self,
        level: &mut Level,
        tick: u64,
        global: &Global,
        world: crate::world::WorldId,
        blocks: &mut WorldBlocks<'_>,
        compute: &Compute,
    ) {
        crate::commands::answer_suggestions(&mut level.entities, global, world);
        for (uuid, reconfigured) in std::mem::take(&mut self.left) {
            crate::scoreboard::left(global, uuid);
            crate::client_views::left(global, uuid, reconfigured);
            global.systems.bossbars().player_disconnected(uuid);
            if let Some(entry) = global.players.remove(Uuid(uuid)) {
                crate::voice::leave(global, uuid);
                global
                    .players
                    .broadcast(&join::player_info_remove(uuid), None);
                if !reconfigured {
                    crate::plugins::connection_close(global, &entry);
                }
            }
        }
        self.tick_players(level, global, world, blocks);
        crate::progress::tick_location(
            level,
            global,
            world,
            self.level.dimension.as_str(),
            compute,
            &self.structures,
        );
        let entities = &mut level.entities;
        let (store, parts) = entities.split_parts();
        let mut floating = Vec::new();
        for (id, player) in parts.iter_mut().flat_map(|p| p.players.iter_mut()) {
            if let Some(entity) = store.get(id) {
                let body = Body {
                    pos: entity.pos(),
                    velocity: entity.velocity(),
                    y_rot: entity.rot().y_rot,
                    x_rot: entity.rot().x_rot,
                    on_ground: entity.flags().contains(EntityFlags::ON_GROUND),
                    horizontal_collision: false,
                    fall_flying: entity.flags().contains(EntityFlags::FALL_FLYING),
                };
                player.connection.movement.tick(&body);
            }
            if player.connection.movement.floating.active() {
                floating.push(id);
            } else {
                player.connection.movement.floating.rest();
            }
            player.connection.chat.chat_spam.tick();
            player.connection.chat.command_spam.tick();
        }
        self.kick_floating(level, global, world, floating);
        let entities = &mut level.entities;
        self.waypoints
            .tick(entities, global, compute, &global.packet_tap, tick);
        // `PlayerList.tick`: latencies for the tab list. The first world sends them for all.
        if tick.is_multiple_of(LATENCY_UPDATE_TICKS)
            && self.level.dimension.as_str() == "minecraft:overworld"
        {
            let entries = global.players.info_entries();
            if !entries.is_empty() {
                let update = soulshale_protocol::packets::play::clientbound::PlayerInfoUpdate {
                    actions:
                        soulshale_protocol::packets::play::clientbound::info_action::UPDATE_LATENCY,
                    ..join::player_info_add(&entries)
                };
                global.players.broadcast_info(&update, None);
            }
        }
    }

    /// The progress part of the players' `ServerPlayer.tick` in the level tick, before the
    /// entity tracking: statistics, advancement triggers (`TICK` and the checks), the recipes
    /// they unlock, `containerMenu.broadcastChanges` and `advancements.flushDirty`.
    /// `broadcastChanges` fires the inventory's container listener (`inventory_changed`) before
    /// each slot packet, so its slot packets follow the rewards of the checks.
    pub(crate) fn tick_progress(
        &mut self,
        level: &mut Level,
        global: &Global,
        world: crate::world::WorldId,
        compute: &Compute,
    ) {
        crate::progress::tick(
            level,
            global,
            world,
            self.level.dimension.as_str(),
            compute,
            &self.structures,
        );
        super::tick::broadcast_inventories_rest(level);
        crate::progress::flush(level);
    }

    /// The floating part of the connection tick for the players that float
    /// ([`soulshale_game::player::floating`]): those that floated too long are kicked.
    fn kick_floating(
        &mut self,
        level: &mut Level,
        global: &Global,
        world: crate::world::WorldId,
        floating: Vec<EntityId>,
    ) {
        use soulshale_game::player::{floating::float_tick, movement::Kick};
        for id in floating {
            let tick = float_tick(&level.entities, id);
            let Some(player) = level.entities.player_mut(id) else {
                continue;
            };
            let Some(Kick(reason)) =
                tick.and_then(|t| player.connection.movement.floating.tick(&t))
            else {
                continue;
            };
            let Some(uuid) = level.entities.store.get(id).map(|e| e.uuid()) else {
                continue;
            };
            if let Some(reason) =
                crate::plugins::player_kick(&global.plugins, u32::from(world.0), uuid, *reason)
            {
                self.leave(level, global, id, Some(Box::new(reason)));
            }
        }
    }
}
