//! `soulshale.server` for plugins: tick statistics, the server list's message, messages
//! to everyone and the access lists, as `/op`, `/whitelist`, `/ban` and `/ban-ip` change them.

use soulshale_abi::server::{AccessEntry, ServerStats, access_list, tick_flag};
use soulshale_abi::{Uuid as AbiUuid, WorldHandle, status};
use soulshale_plugin_host::Text;
use soulshale_plugin_host::api::{Caller, Error, Result, ServerGlobal};
use soulshale_protocol::text::Component;

use super::{Services, component};
use crate::access::{Ban, IpBan, UserBan};
use crate::global::Global;
use crate::player_list::Uuid;

/// Whether a player (or address) is on an access list.
pub(super) fn access_get(global: &Global, list: u32, player: u128, name: &str) -> Result<bool> {
    let access = &global.roster.access;
    match list {
        access_list::OPERATOR => Ok(access.op_level(player).is_some()),
        access_list::WHITELIST => Ok(access.is_whitelisted(player)),
        access_list::BAN => Ok(access.is_banned(player)),
        access_list::IP_BAN => Ok(access.is_ip_banned(name)),
        access_list::WHITELIST_ON => Ok(access.whitelist_enabled()),
        _ => Err(Error::invalid("unknown access list")),
    }
}

/// Adds an entry to an access list or removes it; whether the list changed.
pub(super) fn access_set(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    list: u32,
    player: u128,
    name: &str,
    add: bool,
    reason: &str,
) -> Result<bool> {
    let access = &global.roster.access;
    let reason = (!reason.is_empty()).then(|| reason.to_owned());
    let changed = match (list, add) {
        (access_list::OPERATOR, op) => {
            let changed = if op {
                access.op(player, name)
            } else {
                access.deop(player)
            };
            if changed {
                crate::commands::permissions_changed(global, frame, player);
            }
            changed
        }
        (access_list::WHITELIST, true) => access.whitelist_add(player, name),
        (access_list::WHITELIST, false) => access.whitelist_remove(player),
        (access_list::BAN, true) => {
            access.ban(UserBan {
                uuid: Uuid(player),
                name: name.to_owned(),
                ban: Ban::now("Server", reason),
            });
            if let Some((sink, _)) = global.roster.players.connection(Uuid(player)) {
                sink.kick(Component::translatable(
                    "multiplayer.disconnect.banned",
                    vec![],
                ));
            }
            true
        }
        (access_list::BAN, false) => access.pardon(player),
        (access_list::IP_BAN, true) => {
            if name.parse::<std::net::IpAddr>().is_err() {
                return Err(Error::invalid("not an IP address"));
            }
            access.ban_ip(IpBan {
                ip: name.to_owned(),
                ban: Ban::now("Server", reason),
            });
            for p in global
                .roster
                .players
                .snapshot()
                .iter()
                .filter(|p| p.ip == name)
            {
                p.sink.kick(Component::translatable(
                    "multiplayer.disconnect.ip_banned",
                    vec![],
                ));
            }
            true
        }
        (access_list::IP_BAN, false) => access.pardon_ip(name),
        (access_list::WHITELIST_ON, on) => {
            let changed = access.whitelist_enabled() != on;
            access.set_whitelist_enabled(on);
            changed
        }
        _ => return Err(Error::invalid("unknown access list")),
    };
    if list == access_list::OPERATOR && changed {
        crate::commands::permissions_changed(global, frame, player);
    }
    let unlisted = if add {
        access_list::WHITELIST_ON
    } else {
        access_list::WHITELIST
    };
    if list == unlisted {
        crate::commands::exec::kick_unlisted(global);
    }
    Ok(changed)
}

impl ServerGlobal for Services {
    fn stats(&self, _caller: &Caller<'_>) -> Result<ServerStats> {
        let global = self.live()?;
        let (tick, nanos) = {
            let times = global
                .ticking
                .tick_times
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (times.ticks(), times.average_nanos())
        };
        let tick_rate = f64::from(global.ticking.tick_rate().tick_rate());
        #[allow(
            clippy::cast_precision_loss,
            reason = "nanoseconds per tick fit a double"
        )]
        let mspt = nanos as f64 / 1e6;
        let tps = if mspt > 0.0 {
            (1000.0 / mspt).min(tick_rate)
        } else {
            tick_rate
        };
        Ok(ServerStats {
            size: soulshale_abi::size_of::<ServerStats>(),
            tick,
            mspt,
            tps,
            tick_rate,
            online: u32::try_from(global.roster.players.count()).unwrap_or(u32::MAX),
            max_players: u32::try_from(global.roster.players.max_players()).unwrap_or(u32::MAX),
        })
    }

    fn set_motd(&self, _caller: &Caller<'_>, motd: Text<'_>) -> Result<()> {
        *self
            .live()?
            .edge
            .motd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(component(motd));
        Ok(())
    }

    fn broadcast(&self, _caller: &Caller<'_>, message: Text<'_>) -> Result<()> {
        let global = self.live()?;
        let content = component(message);
        log::info!("{}", global.edge.console_text(&content));
        global.roster.players.broadcast_system(content, false, None);
        Ok(())
    }

    fn access_set(&self, _caller: &Caller<'_>, entry: &AccessEntry, add: bool) -> Result<()> {
        let (name, reason) = (
            super::field_str(entry, entry.name)?,
            super::field_str(entry, entry.reason)?,
        );
        access_set(
            &*self.live()?,
            &self.live_frame()?,
            entry.list,
            entry.player.to_u128(),
            name,
            add,
            reason,
        )
        .map(drop)
    }

    fn access_get(
        &self,
        _caller: &Caller<'_>,
        list: u32,
        player: AbiUuid,
        name: &str,
    ) -> Result<bool> {
        access_get(&*self.live()?, list, player.to_u128(), name)
    }

    fn access_list(
        &self,
        _caller: &Caller<'_>,
        list: u32,
        out: &mut dyn FnMut(&AbiUuid),
    ) -> Result<()> {
        let global = self.live()?;
        let access = &global.roster.access;
        let players: Vec<u128> = match list {
            access_list::OPERATOR => access.ops().iter().map(|o| o.uuid.0).collect(),
            access_list::WHITELIST => access.whitelisted(),
            access_list::BAN => access.bans().iter().map(|b| b.uuid.0).collect(),
            _ => {
                return Err(Error::new(
                    status::INVALID_ARGUMENT,
                    "the list has no players",
                ));
            }
        };
        for player in players {
            out(&AbiUuid::from_u128(player));
        }
        Ok(())
    }

    fn tick_state(&self, _caller: &Caller<'_>) -> Result<u32> {
        let global = self.live()?;
        let rate = global.ticking.tick_rate();
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        Ok(flag(rate.is_frozen(), tick_flag::FROZEN)
            | flag(rate.is_sprinting(), tick_flag::SPRINTING)
            | flag(rate.is_stepping(), tick_flag::STEPPING))
    }

    fn set_pause_allowed(&self, caller: &Caller<'_>, allowed: bool) -> Result<()> {
        self.live()?
            .ticking
            .tick_rate()
            .set_pause_allowed(caller.id(), allowed);
        Ok(())
    }

    fn save_players(&self, _caller: &Caller<'_>) -> Result<()> {
        let global = self.live()?;
        for index in global.world.dimensions.worlds().map(|w| w.0) {
            self.live_frame()?
                .run_in_world(crate::world::WorldId(index), |w| {
                    w.players.save_all(w.level());
                });
        }
        Ok(())
    }

    fn whitelist_enforced(&self, _caller: &Caller<'_>) -> Result<bool> {
        Ok(self.live()?.roster.access.enforce_whitelist())
    }

    fn set_whitelist_enforced(&self, _caller: &Caller<'_>, enforced: bool) -> Result<()> {
        let global = self.live()?;
        global.roster.access.set_enforce_whitelist(enforced);
        crate::commands::exec::kick_unlisted(&global);
        Ok(())
    }

    fn spawn_protection(&self, _caller: &Caller<'_>) -> Result<i32> {
        Ok(self
            .live()?
            .world
            .spawn_protection
            .load(std::sync::atomic::Ordering::Relaxed))
    }

    fn set_spawn_protection(&self, _caller: &Caller<'_>, radius: i32) -> Result<()> {
        if radius < 0 {
            return Err(Error::invalid("the radius is negative"));
        }
        self.live()?
            .world
            .spawn_protection
            .store(radius, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    fn respawn_world(&self, _caller: &Caller<'_>) -> Result<WorldHandle> {
        let global = self.live()?;
        // `MinecraftServer.findRespawnDimension`: the respawn data's world when it is loaded.
        let world = global
            .world
            .level
            .spawn()
            .and_then(|s| global.world.dimensions.world(&s.dimension))
            .unwrap_or(crate::world::WorldId(0));
        super::owners::handle_of(&global, u32::from(world.0))
            .ok_or_else(|| Error::not_found("the world is not loaded"))
    }

    fn maintenance(&self, _caller: &Caller<'_>) -> Result<bool> {
        Ok(self.live_frame()?.operator.maintenance_on())
    }

    fn set_maintenance(&self, _caller: &Caller<'_>, on: bool, reason: &str) -> Result<()> {
        let reason = on.then(|| reason.to_owned());
        on_server(&self.live_frame()?, move |server| {
            crate::operator::maintenance::set(server, reason.as_deref(), false);
        })
    }

    fn schedule_restart(&self, _caller: &Caller<'_>, seconds: u32, reason: &str) -> Result<()> {
        let reason = reason.to_owned();
        on_server(&self.live_frame()?, move |server| {
            crate::operator::restart::schedule(
                server.global(),
                server.frame(),
                u64::from(seconds),
                &reason,
            );
        })
    }

    fn cancel_restart(&self, _caller: &Caller<'_>) -> Result<bool> {
        let frame = self.live_frame()?;
        let scheduled = frame.operator.restart.plan().is_some();
        on_server(&frame, |server| {
            crate::operator::restart::cancel(server.global(), server.frame());
        })?;
        Ok(scheduled)
    }

    fn start_backup(&self, _caller: &Caller<'_>) -> Result<()> {
        on_server(&self.live_frame()?, |server| {
            server.start_backup(None);
        })
    }

    fn start_pregen(
        &self,
        _caller: &Caller<'_>,
        world: WorldHandle,
        center_x: i32,
        center_z: i32,
        radius: i32,
    ) -> Result<()> {
        use crate::operator::pregen;
        if !(1..=pregen::MAX_RADIUS).contains(&radius) {
            return Err(Error::invalid("the radius is out of range"));
        }
        let global = self.live()?;
        let world = super::owners::world_of(&global, world)
            .ok_or_else(|| Error::not_found("the world is not loaded"))?;
        let frame = self.live_frame()?;
        if frame.operator.pregen.of(world).is_some() {
            return Err(Error::new(
                status::LIMIT,
                "the world is being pregenerated already",
            ));
        }
        let spec = pregen::Spec::new(
            world,
            pregen::Area {
                center: (center_x, center_z),
                radius,
                shape: pregen::Shape::Square,
            },
        );
        on_server(&frame, move |server| {
            let _ = pregen::start(server, spec, None);
        })
    }

    fn cancel_pregen(&self, _caller: &Caller<'_>, world: WorldHandle) -> Result<bool> {
        let global = self.live()?;
        let world = super::owners::world_of(&global, world)
            .ok_or_else(|| Error::not_found("the world is not loaded"))?;
        Ok(self.live_frame()?.operator.pregen.cancel(Some(world)) > 0)
    }

    fn tick_times(&self, _caller: &Caller<'_>, out: &mut dyn FnMut(&i64)) -> Result<()> {
        let samples = *self
            .live()?
            .ticking
            .tick_times
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .samples();
        for nanos in samples {
            out(&i64::try_from(nanos).unwrap_or(i64::MAX));
        }
        Ok(())
    }

    fn set_max_players(&self, _caller: &Caller<'_>, max: i32) -> Result<()> {
        let max = usize::try_from(max).map_err(|_| Error::invalid("the maximum is negative"))?;
        self.live()?.roster.players.set_max_players(max);
        Ok(())
    }

    fn set_pause_when_empty(&self, _caller: &Caller<'_>, seconds: i32) -> Result<()> {
        on_server(&self.live_frame()?, move |server| {
            server.set_pause_when_empty(seconds);
        })
    }

    fn set_respawn_world(&self, _caller: &Caller<'_>, world: WorldHandle) -> Result<()> {
        let global = self.live()?;
        let id = super::owners::world_of(&global, world)
            .ok_or_else(|| Error::not_found("the world is not loaded"))?;
        let dimension = global.world.dimensions.name_or_overworld(id).to_owned();
        let shared = std::sync::Arc::clone(&global);
        // The respawn data moves to the world's own spawn (`setRespawnData` with its position).
        self.live_frame()?.run_in_world(id, move |w| {
            let spawn = super::block_spawn::spawn_of(w, &shared);
            let [x, y, z] = spawn.pos;
            #[allow(
                clippy::cast_possible_truncation,
                reason = "spawn positions are floored block coordinates"
            )]
            let pos = soulshale_base::BlockPos::new(x as i32, y as i32, z as i32);
            crate::commands::world_cmd::set_respawn(
                &shared,
                w.frame(),
                &dimension,
                pos,
                spawn.yaw,
                spawn.pitch,
            );
        });
        Ok(())
    }

    fn update_resources(&self, _caller: &Caller<'_>) -> Result<()> {
        let global = self.live()?;
        let ids = global.systems.packs.repository().selected().to_vec();
        let mut source = crate::commands::CommandSource::new(
            std::sync::Arc::clone(&global),
            std::sync::Arc::clone(&self.live_frame()?),
            crate::commands::SourceKind::Server,
            4,
            crate::world::WorldId(0),
            soulshale_base::Vec3::new(0.0, 0.0, 0.0),
            (0.0, 0.0),
            None,
        );
        source.silent = true;
        crate::packs::reload(
            &global,
            &self.live_frame()?,
            &ids,
            &source,
            soulshale_abi::events::reload_cause::PLUGIN,
        );
        Ok(())
    }

    fn next_entity_id(&self, _caller: &Caller<'_>) -> Result<i32> {
        Ok(self.live()?.roster.network_ids.next().0)
    }

    fn frozen_ticks_to_run(&self, _caller: &Caller<'_>) -> Result<i32> {
        let steps = self.live()?.ticking.tick_rate().frozen_ticks_to_run();
        Ok(i32::try_from(steps).unwrap_or(i32::MAX))
    }
}

/// Runs `task` on the global owner with the next tick.
fn on_server(
    frame: &std::sync::Arc<crate::frame::Frame>,
    task: impl FnOnce(&mut crate::server::Server) + Send + 'static,
) -> Result<()> {
    let handle = frame
        .handle
        .get()
        .ok_or_else(|| Error::new(status::WRONG_PHASE, "the server is not running"))?;
    handle.run_global(task);
    Ok(())
}
