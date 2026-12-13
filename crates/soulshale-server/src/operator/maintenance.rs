//! Maintenance mode (`/soulshale maintenance`): only players with
//! `soulshale.command.maintenance.bypass` may join, the server list shows `maintenance.motd`.

use soulshale_game::commands::SoulshaleOp;
use soulshale_protocol::text::Component;

use crate::global::Global;
use crate::player_list::Uuid;
use crate::server::Server;

/// Whether a player may join while maintenance mode is on: the permission plugin's answer for
/// the bypass node, else operators of its default level.
pub(crate) fn may_bypass(global: &Global, uuid: u128) -> bool {
    let (node, level) = SoulshaleOp::MAINTENANCE_BYPASS;
    let op_level = global.roster.access.op_level(uuid);
    global
        .plugin
        .plugins
        .permission_answer(uuid, node, op_level.is_some())
        .unwrap_or_else(|| op_level.is_some_and(|l| l >= level))
}

/// The message of a refused or kicked player: `maintenance.kick-message`, then the reason.
pub(crate) fn kick_message(server: &Server, reason: &str) -> Component {
    let message = &server.config().server.maintenance.kick_message;
    let mut text = Component::text(message.clone());
    if !reason.is_empty() {
        text = text.append(Component::text(format!("\n{reason}")));
    }
    text
}

/// The server list's message of the day for the mode.
pub(crate) fn motd(server: &Server, on: bool) -> Component {
    let config = server.config();
    if on {
        Component::text(config.server.maintenance.motd.clone())
    } else {
        Component::text(config.properties.motd.clone())
    }
}

/// What [`set`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The mode (or its reason) changed; with the number of players kicked.
    Changed(usize),
    /// It already was so.
    Unchanged,
    /// A plugin cancelled it (`SERVER_MAINTENANCE`).
    Cancelled,
}

/// Turns maintenance mode on with a reason (`Some`) or off (`None`) on the server; with `kick`
/// the players online without bypass are kicked.
pub(crate) fn set(server: &mut Server, reason: Option<&str>, kick: bool) -> Outcome {
    let frame = std::sync::Arc::clone(server.frame());
    let global = std::sync::Arc::clone(server.global_arc());
    let operator = &frame.operator;
    let before = operator.maintenance();
    let mut outcome = Outcome::Unchanged;
    if before.as_deref() != reason {
        let on = reason.is_some();
        if !super::events::maintenance(&global, on, reason.unwrap_or("")) {
            return Outcome::Cancelled;
        }
        operator.set_maintenance_state(reason.map(str::to_owned));
        operator.save();
        *global
            .edge
            .motd
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(motd(server, on));
        match reason {
            Some("") => log::info!("Maintenance mode is on"),
            Some(r) => log::info!("Maintenance mode is on: {r}"),
            None => log::info!("Maintenance mode is off"),
        }
        outcome = Outcome::Changed(0);
    }
    if kick && let Some(r) = reason {
        let message = kick_message(server, r);
        let mut kicked = 0;
        for player in global.roster.players.snapshot() {
            if !may_bypass(&global, player.uuid.0) {
                player.sink.kick(message.clone());
                kicked += 1;
            }
        }
        outcome = Outcome::Changed(kicked);
    }
    outcome
}

/// Whether a login is refused for maintenance mode, with the message.
pub(crate) fn refusal(server: &Server, uuid: Uuid) -> Option<Component> {
    let frame = std::sync::Arc::clone(server.frame());
    let global = server.global();
    if !frame.operator.maintenance_on() || may_bypass(global, uuid.0) {
        return None;
    }
    let reason = frame.operator.maintenance().unwrap_or_default();
    Some(kick_message(server, &reason))
}
