//! What a joining player brings along: the parts of its saved data the join reads, and where
//! a plugin puts it.

use soulshale_base::Vec3;
use soulshale_game::hooks::GameHooks;
use soulshale_game::player::ClientInformation;
use soulshale_nbt::Tag;

use super::Arrival;
use crate::global::Global;

/// Where a plugin put a new player (`PLAYER_SPAWN_LOCATION`): it lands exactly there instead
/// of around the world spawn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpawnAt {
    /// The dimension, e.g. `minecraft:overworld`.
    pub(crate) dimension: String,
    /// The position.
    pub(crate) pos: Vec3,
    /// Yaw and pitch in degrees.
    pub(crate) rot: (f32, f32),
}

impl Arrival {
    /// The dimension the player joins in: its saved one, or where a plugin put a new player;
    /// `None` for the overworld default.
    pub(crate) fn dimension(&self) -> Option<&str> {
        match (&self.saved, &self.spawn_at) {
            (Some(saved), _) => Some(saved.dimension.as_str()),
            (None, Some(at)) => Some(at.dimension.as_str()),
            (None, None) => None,
        }
    }
}

/// `Entity.load`'s `Tags`.
pub(super) fn load_tags(data: &soulshale_nbt::Compound) -> Vec<String> {
    match data.get("Tags") {
        Some(Tag::List(list)) => list
            .0
            .iter()
            .filter_map(|t| t.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// `Entity.load`'s `Motion`: components beyond 10 become 0.
pub(super) fn load_motion(data: &soulshale_nbt::Compound) -> Vec3 {
    let clamp = |v: f64| {
        if v.is_finite() && v.abs() <= 10.0 {
            v
        } else {
            0.0
        }
    };
    match data.get("Motion") {
        Some(Tag::List(list)) => match list.0.as_slice() {
            [Tag::Double(x), Tag::Double(y), Tag::Double(z)] => {
                Vec3::new(clamp(*x), clamp(*y), clamp(*z))
            }
            _ => Vec3::ZERO,
        },
        _ => Vec3::ZERO,
    }
}

/// `ServerPlayer.readAdditionalSaveData`'s `post_effects`: the valid identifiers.
pub(super) fn load_post_effects(data: &soulshale_nbt::Compound) -> Vec<String> {
    let Some(soulshale_nbt::Tag::List(list)) = data.get("post_effects") else {
        return Vec::new();
    };
    list.0
        .iter()
        .filter_map(|t| t.as_str())
        .filter_map(|id| soulshale_protocol::types::Identifier::new(id).ok())
        .map(|id| id.to_string())
        .collect()
}

/// Paper's `PlayerClientOptionsChangeEvent` with the options the client sent while it
/// configured, once it joins (`PLAYER_CLIENT_OPTIONS`).
pub(super) fn initial_client_options(
    global: &Global,
    dimension: &str,
    player: u128,
    client: &ClientInformation,
) {
    let hooks = crate::plugins::Hooks::of(global, dimension);
    if hooks.wants(soulshale_game::hooks::EventKind::PlayerClientOptions) {
        let mut ev = soulshale_game::player::client_options_event(player, client);
        hooks.event(&mut ev);
    }
}
