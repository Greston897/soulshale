//! `commands.grant`/`revoke` for plugins: grants the host answers before the permission
//! provider. A change sends the player its command tree again and fires
//! `PERMISSIONS_CHANGED` on the global owner.

use soulshale_abi::Uuid;
use soulshale_abi::events::permission_change;
use soulshale_plugin_host::EndedGrant;
use soulshale_plugin_host::api::{Error, Result};

use crate::global::Global;

/// The longest permission node in bytes.
const MAX_NODE: usize = 256;

/// A plugin's grant for an online player; its handle.
pub(super) fn grant(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    plugin: &str,
    player: Uuid,
    node: &str,
    value: bool,
    ticks: u32,
) -> Result<u64> {
    if node.is_empty() || node.len() > MAX_NODE {
        return Err(Error::invalid("a permission node has 1 to 256 bytes"));
    }
    let player = player.to_u128();
    if global
        .roster
        .players
        .connection(crate::player_list::Uuid(player))
        .is_none()
    {
        return Err(Error::not_found("the player is offline"));
    }
    let now = global
        .ticking
        .tick_times
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ticks();
    let until = (ticks > 0).then(|| now.saturating_add(u64::from(ticks)));
    let id = global
        .plugin
        .plugins
        .grant_permission(plugin, player, node, value, until);
    changed(
        global,
        frame,
        &[(player, node.to_owned())],
        permission_change::GRANTED,
    );
    Ok(id)
}

/// Ends a plugin's grant.
pub(super) fn revoke(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    plugin: &str,
    grant: u64,
) -> Result<()> {
    let ended = global
        .plugin
        .plugins
        .revoke_permission(plugin, grant)
        .ok_or_else(|| Error::not_found("no such grant of the plugin"))?;
    changed(global, frame, &[ended], permission_change::REVOKED);
    Ok(())
}

/// The grants that ran out by server tick `tick` end (one atomic load while there are none).
pub(crate) fn expire(global: &Global, frame: &std::sync::Arc<crate::frame::Frame>, tick: u64) {
    let ended = global.plugin.plugins.expire_permissions(tick);
    if !ended.is_empty() {
        changed(global, frame, &ended, permission_change::EXPIRED);
    }
}

/// A disabled plugin's grants end.
pub(super) fn plugin_disabled(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    plugin: &str,
) {
    let ended = global.plugin.plugins.drop_plugin_grants(plugin);
    if !ended.is_empty() {
        changed(global, frame, &ended, permission_change::REVOKED);
    }
}

/// The players of `ended` get their command trees again; `PERMISSIONS_CHANGED` fires for each
/// on the global owner.
fn changed(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    ended: &[EndedGrant],
    change: u32,
) {
    let mut players: Vec<u128> = ended.iter().map(|(p, _)| *p).collect();
    players.sort_unstable();
    players.dedup();
    for &player in &players {
        crate::commands::permissions_changed(&global.parts(), &**frame, player);
    }
    if !global
        .plugin
        .plugins
        .wants(soulshale_abi::events::event::PERMISSIONS_CHANGED)
    {
        return;
    }
    let Some(handle) = frame.handle.get() else {
        return;
    };
    let ended = ended.to_vec();
    handle.run_global(move |server| {
        for (player, node) in &ended {
            server
                .global()
                .plugin
                .plugins
                .permissions_changed(*player, node, change);
        }
    });
}
