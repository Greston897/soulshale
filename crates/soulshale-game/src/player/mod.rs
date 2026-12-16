//! The player kind: what a player entity holds besides its core columns, its connection, the
//! play packet handlers, movement validation and chunk sending.

// SEC-07: packet handler modules of the game deny the lints of the input-handling crates.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::as_conversions
)]

pub(crate) mod actor;
mod admin;
pub(crate) mod chat;
pub(crate) mod chorus;
pub(crate) mod chunks;
pub(crate) mod connection;
pub(crate) mod cooldowns;
pub(crate) mod data_sync;
pub(crate) mod edge;
pub(crate) mod encode;
pub(crate) mod floating;
pub(crate) mod item_use;
pub(crate) mod items;
pub(crate) mod join;
pub(crate) mod language;
pub(crate) mod mining;
pub(crate) mod movement;
pub(crate) mod play;
pub(crate) mod sink;
pub(crate) mod spectator;
pub mod using;
pub(crate) mod world;

pub use actor::player_actor;
pub use chat::{
    ChainError, ChatInbox, ChatMessage, ChatSettings, MessageBody, MessageChain, ServicesKeys,
    is_chat_message_illegal, now_millis,
};
pub use chorus::apply_pending_teleports;
pub use connection::RESUME_ROUNDS;
pub use data_sync::{DataSync, SentData};
pub use encode::{EQUIPMENT_SLOTS, all_entity_data, encode_update, encode_update_with, pose_id};
pub use floating::{float_tick, may_fly};
pub use item_use::{attack_entity, hurt_vehicle, use_item, use_item_on, uses_entities_on_block};
pub use items::Instrument;
pub use join::{
    InfoEntry, LevelInfo, LevelPackets, display_name, game_mode_name, in_range_of_ground,
    joined_message, left_message, player_info_add, player_info_remove, send_abilities,
    send_level_info, send_login, send_spawn_position, set_game_mode, spawn_info, team_display_name,
};
pub use language::install_language;
pub use mining::destroy_progress;
pub use movement::{MovesAhead, rotate_delta, teleport_event, teleport_within_world};
pub use play::{
    Actor, PlayContext, Swing, block_pos_of, direction_wrapped, interaction_ranges, own_mining,
    throw_item, throw_item_event, throw_motion,
};
pub use spectator::{set_camera, spectate, tick as spectator_tick};
pub use world::{PlayLevel, SoundSource};

pub use chunks::{ChunkSource, PlayerChunks};
pub use connection::{
    AdminRequest, AttackPose, ChatContext, ChatRequest, Connection, EntityAction, Handled, HeldAt,
    PlayerChatState, PlayerState, RecordedPlay, SignedCommand, VehicleInput, client_options,
    client_options_event, effective_view_distance,
};
pub use movement::{Body, Kick, MoveContext, MoveRequest, Movement};
pub use sink::PacketSink;

use soulshale_base::ChunkPos;
use soulshale_config::GameMode;
pub use soulshale_protocol::packets::common::ChatVisibility;
use soulshale_world::entity::{Dimensions, Pose};

/// One property of a game profile (`textures` carries the skin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileProperty {
    /// Name, e.g. `textures`.
    pub name: String,
    /// Base64 value.
    pub value: String,
    /// Mojang's signature, if any.
    pub signature: Option<String>,
}

/// A player's game profile. The UUID lives in the core columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameProfile {
    /// Player name.
    pub name: String,
    /// Properties (skin and cape).
    pub properties: Vec<ProfileProperty>,
}

/// Which hand is the main hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MainHand {
    /// Left.
    Left,
    /// Right.
    #[default]
    Right,
}

/// What the client reported in `client_information`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientInformation {
    /// Language, e.g. `en_us`.
    pub language: String,
    /// Requested view distance in chunks.
    pub view_distance: u8,
    /// Displayed skin parts (`DATA_PLAYER_MODE_CUSTOMISATION`).
    pub model_customisation: u8,
    /// Main hand (`DATA_PLAYER_MAIN_HAND`).
    pub main_hand: MainHand,
    /// Whether the player may be listed in the server list sample.
    pub allows_listing: bool,
    /// Which chat the player wants to see.
    pub chat_visibility: ChatVisibility,
    /// Whether chat colors are shown.
    pub chat_colors: bool,
    /// Whether text filtering is on.
    pub text_filtering: bool,
    /// Which particles the client shows.
    pub particle_status: soulshale_protocol::packets::common::ParticleStatus,
}

impl Default for ClientInformation {
    /// Vanilla's `ClientInformation.createDefault()`.
    fn default() -> Self {
        ClientInformation {
            language: "en_us".to_owned(),
            view_distance: 2,
            model_customisation: 0,
            main_hand: MainHand::Right,
            allows_listing: false,
            chat_visibility: ChatVisibility::Full,
            chat_colors: true,
            text_filtering: false,
            particle_status: soulshale_protocol::packets::common::ParticleStatus::All,
        }
    }
}

/// The chunks a player has loaded on its client (`ChunkTrackingView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkView {
    /// Centre chunk.
    pub center: ChunkPos,
    /// Effective view distance in chunks (client's request clamped to the server's).
    pub view_distance: i32,
}

/// The kind data of a player entity (`Dense<PlayerData>`).
#[derive(Debug)]
pub struct PlayerData {
    /// Profile with name and skin.
    pub profile: GameProfile,
    /// Game mode.
    pub game_mode: GameMode,
    /// `previousPlayerGameType`: the game mode before the last change.
    pub previous_game_mode: Option<GameMode>,
    /// Client settings.
    pub client: ClientInformation,
    /// Loaded chunks on the client.
    pub chunk_view: ChunkView,
    /// The connection to the client.
    pub connection: Connection,
    /// Inventory and inventory menu.
    pub inventory: crate::inventory::PlayerInventory,
    /// The equipment other players last saw (`detectEquipmentUpdates`), in
    /// [`encode::EQUIPMENT_SLOTS`] order.
    pub last_equipment: [crate::item::ItemStack; 6],
    /// Health, food, air, fire, experience and the combat tracker.
    pub survival: crate::survival::player::Survival,
    /// `ServerPlayer.postEffects` (`/posteffect`), saved as `post_effects`.
    pub post_effects: Vec<String>,
    /// Statistics (`ServerStatsCounter`).
    pub stats: crate::stats::StatsCounter,
    /// Advancement progress (`PlayerAdvancements`).
    pub advancements: crate::advancements::PlayerAdvancements,
    /// The recipes the player knows (`ServerRecipeBook`).
    pub recipe_book: crate::recipe::book::PlayerRecipeBook,
}

/// A sink that drops everything ([`PlayerData::placeholder`]).
pub(crate) struct NoSink;

impl sink::PacketSink for NoSink {
    fn send_body(&self, _: Vec<u8>) -> bool {
        false
    }
    fn send_shared(&self, _: &std::sync::Arc<soulshale_protocol::SharedPacket>) -> bool {
        false
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        true
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

impl PlayerData {
    /// `isSpectator()` as the world around the player sees it: mobs, block triggers,
    /// vibrations and other entities ignore a spectator.
    #[inline]
    pub fn unseen(&self) -> bool {
        self.game_mode == GameMode::Spectator
    }

    /// Takes the world actions of the player's moves.
    pub fn take_world_actions(&mut self) -> impl Iterator<Item = crate::mob::WorldAction> + '_ {
        self.survival.world_actions.drain(..)
    }

    /// [`PlayerData::unseen`] or in creative mode (`NO_CREATIVE_OR_SPECTATOR` negated).
    #[inline]
    pub fn unseen_or_creative(&self) -> bool {
        self.game_mode == GameMode::Creative || self.unseen()
    }

    /// `restoreFrom` after a death, with `keep_rule` the `keepInventory` game rule (a plugin's
    /// choice at death wins, spectators always keep). Without keeping, the new player starts
    /// empty (no `transferInventoryXpAndScore`), also of what reached the inventory on the
    /// death screen.
    pub fn restore_after_death(&mut self, keep_rule: bool) {
        let keep = self.survival.keep_inventory_override.unwrap_or(keep_rule)
            || self.game_mode == GameMode::Spectator;
        if !keep {
            let inventory = &mut self.inventory;
            inventory.items.fill(crate::item::ItemStack::EMPTY);
            inventory.armor.fill(crate::item::ItemStack::EMPTY);
            inventory.offhand = crate::item::ItemStack::EMPTY;
            inventory.body = crate::item::ItemStack::EMPTY;
            inventory.saddle = crate::item::ItemStack::EMPTY;
        }
        self.survival = self.survival.respawned(keep);
    }

    /// The data of no player, to hold a player's row while its own data is out (see
    /// [`crate::survival::player::PlayerLend`]); nobody reads it.
    pub fn placeholder() -> PlayerData {
        let (_tx, inbound) = soulshale_protocol::inbound_queue(1);
        PlayerData {
            profile: GameProfile::default(),
            game_mode: GameMode::Survival,
            previous_game_mode: None,
            client: ClientInformation::default(),
            chunk_view: ChunkView {
                center: ChunkPos::new(0, 0),
                view_distance: 0,
            },
            connection: Connection::new(
                std::sync::Arc::new(NoSink),
                inbound,
                soulshale_base::Vec3::ZERO,
                true,
                true,
                &chat::ChatSettings::default(),
                std::sync::Arc::default(),
            ),
            inventory: crate::inventory::PlayerInventory::default(),
            last_equipment: std::array::from_fn(|_| crate::item::ItemStack::EMPTY),
            survival: crate::survival::player::Survival::default(),
            recipe_book: crate::recipe::book::PlayerRecipeBook::default(),
            post_effects: Vec::new(),
            stats: crate::stats::StatsCounter::default(),
            advancements: crate::advancements::PlayerAdvancements::load(
                std::sync::Arc::default(),
                None,
            ),
        }
    }

    /// `ServerPlayer.awardRecipes`: unlocks recipes (by id, e.g. `minecraft:torch`) and tells
    /// the client; the number of newly unlocked recipe displays. Unknown and special recipes
    /// are skipped. With `events`, Bukkit's `PlayerRecipeDiscoverEvent` per recipe to unlock
    /// (cancelled: it stays locked; it may hide the toast).
    pub fn unlock_recipes(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        events: Option<crate::inventory_events::PlayerHooks<'_>>,
        ids: &[&str],
    ) -> usize {
        let Some(data) = game_data else {
            return 0;
        };
        let before: Vec<bool> = ids.iter().map(|id| self.recipe_book.contains(id)).collect();
        let discover = |id: &str, notify: bool| match events {
            Some((hooks, uuid)) => {
                crate::inventory_events::recipe_discover(hooks, uuid, id, notify)
            }
            None => Some(notify),
        };
        let (n, packet) = self
            .recipe_book
            .unlock(game_data, &data.recipes.book, ids, discover);
        if let Some(packet) = packet {
            self.connection.sink.send(&packet);
        }
        // `CriteriaTriggers.RECIPE_UNLOCKED` of every newly known recipe.
        for (id, known) in ids.iter().zip(before) {
            if !known && self.recipe_book.contains(id) {
                self.advancements
                    .trigger(crate::advancements::trigger::Event::RecipeUnlocked(
                        (*id).to_owned(),
                    ));
            }
        }
        n
    }

    /// Whether an equipment slot's stack changed since the last [`Self::equipment_changes`].
    pub fn equipment_changed(&self) -> bool {
        (self.last_equipment.iter().zip(encode::EQUIPMENT_SLOTS))
            .any(|(last, slot)| !crate::item::matches(last, self.inventory.equipment(slot)))
    }

    /// `LivingEntity.detectEquipmentUpdates`: the equipment slots (ordinals) whose stack
    /// changed since the last call, with the new stack. With `events`, Paper's
    /// `PlayerArmorChangeEvent` for each changed armour slot and then its
    /// `EntityEquipmentChangedEvent` of all of them, where plugins listen.
    pub fn equipment_changes(
        &mut self,
        events: Option<crate::inventory_events::PlayerHooks<'_>>,
    ) -> Vec<(u8, crate::item::ItemStack)> {
        use crate::item::EquipmentSlot;
        let mut changed = Vec::new();
        let listened = crate::hooks::EventKind::EquipmentChange;
        let changed_event = events.filter(|(hooks, _)| hooks.wants(listened));
        let mut olds = Vec::new();
        for (last, slot) in self.last_equipment.iter_mut().zip(encode::EQUIPMENT_SLOTS) {
            let now = self.inventory.equipment(slot);
            if crate::item::matches(last, now) {
                continue;
            }
            let old = std::mem::replace(last, now.clone());
            // The inventory menu's slot of the armour piece.
            let menu_slot = match slot {
                EquipmentSlot::Head => 5,
                EquipmentSlot::Chest => 6,
                EquipmentSlot::Legs => 7,
                EquipmentSlot::Feet => 8,
                _ => -1,
            };
            if let Some((hooks, uuid)) = events
                && menu_slot >= 0
            {
                let kind = crate::hooks::EventKind::ArmorChange;
                crate::inventory_events::slot_change(hooks, kind, uuid, menu_slot, &old, now);
            }
            if changed_event.is_some() {
                olds.push(old);
            }
            changed.push((slot.ordinal(), now.clone()));
        }
        if let Some((hooks, uuid)) = changed_event
            && !changed.is_empty()
        {
            let slots: Vec<_> = changed
                .iter()
                .zip(olds)
                .map(|((slot, now), old)| (*slot, old, now.clone()))
                .collect();
            crate::inventory_events::equipment_changed(hooks, uuid, "minecraft:player", &slots);
        }
        changed
    }

    /// `ServerPlayer.resetRecipes`: locks recipes and tells the client; the number of removed
    /// recipe displays.
    pub fn lock_recipes(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        ids: &[&str],
    ) -> usize {
        let Some(data) = game_data else {
            return 0;
        };
        let (n, packet) = self.recipe_book.lock(&data.recipes.book, ids);
        if let Some(packet) = packet {
            self.connection.sink.send(&packet);
        }
        n
    }
}

/// Runs `f` on player `id` of `entities`, with the hooks and its UUID when a plugin listens to
/// one of `kinds`; `None` without such a player.
pub fn with_player_hooks<R>(
    entities: &mut crate::entities::Entities,
    id: soulshale_world::entity::EntityId,
    kinds: &[crate::hooks::EventKind],
    f: impl FnOnce(&mut PlayerData, Option<crate::inventory_events::PlayerHooks<'_>>) -> R,
) -> Option<R> {
    let hooks = kinds.iter().find_map(|&k| entities.hooks_for(k));
    let uuid = entities.store.get(id).map(|e| e.uuid());
    let player = entities.player_mut(id)?;
    Some(f(player, hooks.as_deref().map(plain_hooks).zip(uuid)))
}

/// `containerMenu.broadcastChanges` of a player: sends the changed slots, then the inventory's
/// container listener (`slotChanged`) checks `inventory_changed` at once and fires
/// `INVENTORY_SLOT_CHANGE`. With a container open, the inventory menu is not the
/// `containerMenu`: the open menu's broadcast in the player's tick sends the change.
pub fn sync_inventory(
    entities: &mut crate::entities::Entities,
    id: soulshale_world::entity::EntityId,
) {
    if entities
        .player(id)
        .is_some_and(|p| p.inventory.container.is_none())
    {
        send_inventory(entities, id);
    }
    let kinds = [crate::hooks::EventKind::InventorySlotChange];
    with_player_hooks(entities, id, &kinds, |p, events| {
        p.advancements.check_inventory(&p.inventory, events);
    });
}

/// The slot packets of what a plugin put into a player's inventory, as Paper's
/// `CraftInventoryPlayer.setItem` sends them: the inventory's container listener
/// (`INVENTORY_SLOT_CHANGE`) notices the change in the player's next tick.
pub fn send_inventory(
    entities: &mut crate::entities::Entities,
    id: soulshale_world::entity::EntityId,
) {
    if let Some(p) = entities.player_mut(id) {
        let sink = std::sync::Arc::clone(&p.connection.sink);
        p.inventory.broadcast_changes(sink.as_ref());
    }
}

/// The hooks without the `Send` bound.
fn plain_hooks(h: &(dyn crate::hooks::GameHooks + Send)) -> &dyn crate::hooks::GameHooks {
    h
}

/// `Player.getDefaultDimensions(pose)`.
pub fn dimensions(pose: Pose) -> Dimensions {
    let (width, height) = match pose {
        Pose::Crouching => (0.6, 1.5),
        Pose::Swimming | Pose::FallFlying | Pose::SpinAttack => (0.6, 0.6),
        Pose::Sleeping | Pose::Dying => (0.2, 0.2),
        _ => (0.6, 1.8),
    };
    Dimensions { width, height }
}

/// `LivingEntity.getDimensions`: the pose's size scaled by `minecraft:scale` (sleeping and
/// dying are fixed).
pub fn scaled_dimensions(pose: Pose, scale: f64) -> Dimensions {
    let d = dimensions(pose);
    if matches!(pose, Pose::Sleeping | Pose::Dying) {
        return d;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "Java's primitive cast"
    )]
    let s = scale as f32;
    Dimensions {
        width: d.width * s,
        height: d.height * s,
    }
}

/// `Player.getEyeHeight(pose)`: the `EntityDimensions.eyeHeight` of the pose (`Avatar.POSES`)
/// scaled by `minecraft:scale` (`scale`); sleeping and dying have fixed dimensions.
pub fn eye_height(pose: Pose, scale: f64) -> f64 {
    let eye: f32 = match pose {
        Pose::Sleeping => return f64::from(0.2f32),
        Pose::Dying => return f64::from(1.62f32),
        Pose::Crouching => 1.27,
        Pose::Swimming | Pose::FallFlying | Pose::SpinAttack => 0.4,
        _ => 1.62,
    };
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "Java's (float) getScale()"
    )]
    let s = scale as f32;
    f64::from(eye * s)
}

/// [`eye_height`] of the player `id` in its current pose and scale (0 without the entity).
pub fn player_eye_height(
    ents: &crate::entities::Entities,
    id: soulshale_world::entity::EntityId,
) -> f64 {
    let Some(e) = ents.store.get(id) else {
        return 0.0;
    };
    let scale = ents.player(id).map_or(1.0, |p| {
        crate::effect::attribute_map::scale_of(&p.survival.effects.modifiers)
    });
    eye_height(e.pose(), scale)
}

/// Fires a player event of `kind` ([`crate::hooks::EventKind`]; `entity` the player) when a plugin
/// listens: `fill` sets the kind's other fields; handlers may read `world` (the player's).
/// Returns the event with the handlers' changes, `None` when nobody listens (nothing is built
/// then).
pub fn player_event(
    hooks: &dyn crate::hooks::GameHooks,
    world: crate::hooks::HookWorld<'_>,
    kind: crate::hooks::EventKind,
    player: u128,
    fill: impl FnOnce(&mut crate::hooks::Event),
) -> Option<crate::hooks::Event> {
    if !hooks.wants(kind) {
        return None;
    }
    let mut event = crate::hooks::Event {
        entity: player,
        entity_type: "minecraft:player".to_owned(),
        ..crate::hooks::Event::new(kind)
    };
    fill(&mut event);
    hooks.event(world, &mut event);
    Some(event)
}

/// What a player picks with a middle click: a block or an entity.
#[derive(Debug, Clone, Copy)]
pub enum Picked {
    /// The block at the position (`PLAYER_PICK_BLOCK`).
    Block(soulshale_base::BlockPos),
    /// The entity of the UUID and its type (`PLAYER_PICK_ENTITY`).
    Entity(u128, soulshale_data::entity::EntityTypeId),
}

/// Paper's `PlayerPickBlockEvent` and `PlayerPickEntityEvent` (`tryPickItem`) of `player`
/// picking `stack` into the `slots` of [`crate::inventory::PlayerInventory::pick_slots`]: the
/// slots to use as the handlers left them, `None` when cancelled. Without a listener the slots
/// as they are, after one check.
#[allow(clippy::too_many_arguments, reason = "the event's fields")]
pub fn pick_event(
    hooks: &dyn crate::hooks::GameHooks,
    world: crate::hooks::HookWorld<'_>,
    player: u128,
    picked: Picked,
    stack: &crate::item::ItemStack,
    include_data: bool,
    slots: (usize, Option<usize>),
) -> Option<(usize, Option<usize>)> {
    let kind = match picked {
        Picked::Block(_) => crate::hooks::EventKind::PlayerPickBlock,
        Picked::Entity(..) => crate::hooks::EventKind::PlayerPickEntity,
    };
    let source = |s: Option<usize>| s.and_then(|s| i64::try_from(s).ok()).unwrap_or(-1);
    let event = player_event(hooks, world, kind, player, |e| {
        e.player = player;
        match picked {
            Picked::Block(pos) => e.pos = pos,
            Picked::Entity(uuid, kind) => {
                e.other = uuid;
                kind.name().clone_into(&mut e.other_type);
            }
        }
        e.item = crate::hooks::item_snbt(stack);
        e.flags = u32::from(include_data);
        e.value = i64::try_from(slots.0).unwrap_or(0);
        e.extra = source(slots.1);
    });
    let Some(event) = event else {
        return Some(slots);
    };
    if event.cancelled {
        return None;
    }
    let target = usize::try_from(event.value).unwrap_or(usize::MAX);
    Some((target, usize::try_from(event.extra).ok()))
}

/// Paper's `PlayerLocaleChangeEvent` (`ServerPlayer.updateOptions`): the client reported
/// another language than before (`PLAYER_LOCALE_CHANGE`).
pub fn locale_change(
    level: &crate::level::Level,
    player: u128,
    before: &ClientInformation,
    state: &PlayerState,
) {
    let kind = crate::hooks::EventKind::PlayerLocaleChange;
    if let Some(client) = &state.client
        && client.language != before.language
        && let Some(hooks) = level.hooks_for(kind)
    {
        let world = crate::hooks::HookWorld::of(level);
        player_event(&*hooks, world, kind, player, |e| {
            e.key.clone_from(&client.language);
        });
    }
}

#[cfg(feature = "embedding")]
pub use language::retire;

#[cfg(test)]
mod eye_tests {
    use super::*;

    /// `getEyeHeight` scales with `minecraft:scale` instead of falling into a smaller pose's
    /// eye height; sleeping and dying keep their fixed eyes (#479).
    #[test]
    fn eye_height_follows_pose_and_scale() {
        assert_eq!(eye_height(Pose::Standing, 1.0), f64::from(1.62f32));
        assert_eq!(eye_height(Pose::Standing, 0.5), f64::from(1.62f32 * 0.5));
        assert_eq!(eye_height(Pose::Crouching, 2.0), f64::from(1.27f32 * 2.0));
        assert_eq!(eye_height(Pose::Swimming, 0.25), f64::from(0.4f32 * 0.25));
        assert_eq!(eye_height(Pose::Sleeping, 3.0), f64::from(0.2f32));
        assert_eq!(eye_height(Pose::Dying, 0.5), f64::from(1.62f32));
    }
}
