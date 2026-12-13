//! The plugins' say on connections and commands (`soulshale.events` 1.3): where a joining
//! player appears, closed connections, console and RCON commands, unknown commands.

use std::borrow::Cow;

use soulshale_abi::events::event;
use soulshale_base::Vec3;
use soulshale_plugin_host::{GameEvent, Location, NewText};
use soulshale_protocol::text::Component;

use super::player_events::{is_empty, new_component};
use crate::global::Global;
use crate::player_list::PlayerEntry;
use crate::players::{Arrival, SpawnAt};
use crate::world::WorldId;

/// Paper's `AsyncPlayerSpawnLocationEvent` and Spigot's `PlayerSpawnLocationEvent`
/// (`PLAYER_SPAWN_LOCATION`): where a joining player appears, its saved place or the world
/// spawn. A plugin's place in a loaded world goes into the arrival: the saved place of a known
/// player, the exact landing place of a new one.
pub(crate) fn spawn_location(global: &Global, arrival: &mut Arrival) {
    let host = &global.plugin.plugins;
    if !host.wants(event::PLAYER_SPAWN_LOCATION) {
        return;
    }
    let (world, pos, yaw, pitch) = if let Some(s) = &arrival.saved {
        let world = global
            .world
            .dimensions
            .world(&s.dimension)
            .unwrap_or(WorldId(0));
        (world, s.pos, s.rotation[0], s.rotation[1])
    } else {
        let spawn = global.systems.game.spawn();
        (WorldId(0), [spawn.x, spawn.y, spawn.z], 0.0, 0.0)
    };
    let from = Location {
        world: u32::from(world.0),
        pos,
        yaw,
        pitch,
    };
    let name = arrival.profile.name.clone();
    let mut ev = GameEvent {
        kind: event::PLAYER_SPAWN_LOCATION,
        entity: arrival.uuid,
        entity_type: "minecraft:player",
        key: &name,
        flags: u32::from(arrival.saved.is_none()),
        to: from,
        ..GameEvent::default()
    };
    host.game_event(None, &mut ev);
    let to = ev.to;
    if to == from || !to.pos.iter().all(|v| v.is_finite() && v.abs() < 3.0e7) {
        return;
    }
    let Some(world) = u16::try_from(to.world).ok().map(WorldId) else {
        return;
    };
    let Some(dimension) = global
        .world
        .dimensions
        .is_loaded(world)
        .then(|| global.world.dimensions.name(world))
        .flatten()
    else {
        return;
    };
    let (yaw, pitch) = (to.yaw, to.pitch.clamp(-90.0, 90.0));
    match &mut arrival.saved {
        Some(saved) => {
            dimension.clone_into(&mut saved.dimension);
            saved.pos = to.pos;
            saved.rotation = [yaw, pitch];
        }
        None => {
            arrival.spawn_at = Some(SpawnAt {
                dimension: dimension.to_owned(),
                pos: Vec3::new(to.pos[0], to.pos[1], to.pos[2]),
                rot: (yaw, pitch),
            });
        }
    }
}

/// Paper's `PlayerConnectionCloseEvent` (`PLAYER_CONNECTION_CLOSE`): a player who joined is
/// gone from the player list.
pub(crate) fn connection_close(global: &Global, entry: &PlayerEntry) {
    let host = &global.plugin.plugins;
    if !host.wants(event::PLAYER_CONNECTION_CLOSE) {
        return;
    }
    let mut ev = GameEvent {
        kind: event::PLAYER_CONNECTION_CLOSE,
        entity: entry.uuid.0,
        entity_type: "minecraft:player",
        key: &entry.name,
        text: &entry.ip,
        ..GameEvent::default()
    };
    host.game_event(None, &mut ev);
}

/// Bukkit's `ServerCommandEvent` and `RemoteServerCommandEvent` (`SERVER_COMMAND`): the
/// command line that runs, `None` when a plugin cancelled it.
pub(crate) fn server_command<'a>(
    global: &Global,
    sender: u32,
    address: &str,
    command: &'a str,
) -> Option<Cow<'a, str>> {
    let host = &global.plugin.plugins;
    if !host.wants(event::SERVER_COMMAND) {
        return Some(Cow::Borrowed(command));
    }
    let mut ev = GameEvent {
        kind: event::SERVER_COMMAND,
        cause: sender,
        key: address,
        text: command,
        ..GameEvent::default()
    };
    host.game_event(None, &mut ev);
    if ev.cancelled {
        return None;
    }
    Some(match ev.text_out {
        Some(NewText::Plain(s) | NewText::Json(s)) => {
            Cow::Owned(s.trim().trim_start_matches('/').to_owned())
        }
        None => Cow::Borrowed(command),
    })
}

/// What the plugins made of the message of an unknown command.
pub(crate) enum UnknownCommandMessage {
    /// Vanilla's error lines.
    Vanilla,
    /// No message.
    Hidden,
    /// A plugin's message instead.
    Plugin(Box<Component>),
}

/// Bukkit's `UnknownCommandEvent` (`UNKNOWN_COMMAND`) for a command no command of the tree
/// matched, with Vanilla's error `message`.
pub(crate) fn unknown_command(
    global: &Global,
    player: Option<u128>,
    command: &str,
    message: &Component,
) -> UnknownCommandMessage {
    let host = &global.plugin.plugins;
    if !host.wants(event::UNKNOWN_COMMAND) {
        return UnknownCommandMessage::Vanilla;
    }
    let json = message.to_json_string();
    let mut ev = GameEvent {
        kind: event::UNKNOWN_COMMAND,
        entity: player.unwrap_or(0),
        entity_type: "minecraft:player",
        key: command,
        text: &json,
        ..GameEvent::default()
    };
    host.game_event(None, &mut ev);
    match ev.text_out {
        None => UnknownCommandMessage::Vanilla,
        Some(text) if is_empty(&text) => UnknownCommandMessage::Hidden,
        Some(text) => UnknownCommandMessage::Plugin(Box::new(new_component(&text))),
    }
}
