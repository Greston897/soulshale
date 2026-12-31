//! The order of the player list (TAB's `tablist-sorting`) and who sees whom in it (TAB's
//! `per-world-playerlist`). Both use the host's per-player calls, so each one is only sent when
//! it differs from what was sent last.

use std::collections::HashMap;

use soulshale_plugin::{Player, Uuid, raw};

use crate::config::PerWorld;
use crate::display::Target;

/// The sort key of a player for `mode`, or `None` for no sorting. `weight` and `name` are the
/// player's, `placeholder` the resolved `sorting.placeholder`. Keys sort ascending, so a higher
/// weight gives a smaller key.
pub(crate) fn key(mode: &str, weight: i32, name: &str, placeholder: &str) -> Option<String> {
    match mode {
        "name" => Some(name.to_lowercase()),
        "weight" => Some(format!(
            "{:011}|{}",
            i64::from(i32::MAX) - i64::from(weight),
            name.to_lowercase()
        )),
        "placeholder" => Some(placeholder.to_lowercase()),
        _ => None,
    }
}

/// Sets each player's place: the first in key order is the highest number. `orders` holds
/// what each player was last set to.
pub(crate) fn sort(keyed: &mut [(Uuid, String)], orders: &mut HashMap<u128, i32>) {
    keyed.sort_by(|a, b| a.1.cmp(&b.1));
    let count = i32::try_from(keyed.len()).unwrap_or(i32::MAX);
    for (index, (uuid, _)) in keyed.iter().enumerate() {
        let index = i32::try_from(index).unwrap_or(i32::MAX);
        let order = count.saturating_sub(index);
        let key = uuid.to_u128();
        if orders.get(&key) == Some(&order) {
            continue;
        }
        if Player::new(*uuid).set_list_order(order).is_ok() {
            orders.insert(key, order);
        }
    }
}

/// Lists each viewer only the players of its own world (or every player, for a viewer with the
/// bypass permission). `listed` holds what was last sent for each (viewer, player) pair.
pub(crate) fn visibility(
    settings: &PerWorld,
    targets: &[Target],
    listed: &mut HashMap<(u128, u128), bool>,
) {
    if !settings.enabled {
        // Switched off: everyone is listed again, once.
        for ((viewer, player), _) in listed.drain() {
            let _ = raw::client::tab_listed(Uuid::from_u128(viewer), Uuid::from_u128(player), true);
        }
        return;
    }
    for viewer in targets {
        for player in targets {
            if viewer.uuid.to_u128() == player.uuid.to_u128() {
                continue;
            }
            let wanted = viewer.see_all || viewer.world == player.world;
            let pair = (viewer.uuid.to_u128(), player.uuid.to_u128());
            if listed.get(&pair) == Some(&wanted) {
                continue;
            }
            if raw::client::tab_listed(viewer.uuid, player.uuid, wanted).is_ok() {
                listed.insert(pair, wanted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavier_groups_sort_first() {
        let heavy = key("weight", 10, "zed", "").expect("key");
        let light = key("weight", 1, "amy", "").expect("key");
        assert!(heavy < light);
        let a = key("weight", 1, "amy", "").expect("key");
        let b = key("weight", 1, "bob", "").expect("key");
        assert!(a < b);
    }

    #[test]
    fn no_mode_no_key() {
        assert!(key("none", 0, "x", "").is_none());
        assert_eq!(key("name", 0, "Bob", "").as_deref(), Some("bob"));
    }
}
