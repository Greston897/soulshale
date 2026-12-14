//! Block breaking and placing, item use and dropping (Vanilla's `ServerPlayerGameMode` and the
//! matching handlers of `ServerGamePacketListenerImpl`).

use soulshale_base::jcast;
use soulshale_data::block::property::{EYE, LIT, WATERLOGGED};
use std::collections::HashMap;

use soulshale_base::{Aabb, BlockPos, Direction, Vec3};
use soulshale_config::GameMode;
use soulshale_data::block::{BlockKind, BlockState};
use soulshale_protocol::codec::Reader;
use soulshale_protocol::components::ids;
use soulshale_protocol::packets::play::clientbound::BlockUpdate;
use soulshale_protocol::packets::play::serverbound::Hand;

use super::sink::PacketSink;
use crate::advancements::trigger::{Event, TriggerKind};
use crate::block::place::BlockReader;
use crate::inventory::{Drop, PlayerInventory};
use crate::item::{self, ItemStack, ToolTable};
use crate::level::update;
use crate::loot::LootTables;
use crate::player::world::PlayLevel;
use crate::stats::{Stat, custom};

mod block_effects;
mod creative;
mod dig_events;
pub(crate) mod item_use;

pub use item_use::adventure_allows;
pub(crate) use item_use::{flush_equips, on_equip_item};
mod wear;
use wear::hurt_and_break;

mod breaking;
mod drops;
mod placing;
mod use_on;
pub use drops::*;

/// Static gameplay data the handlers read: tool rules, loot tables and enchantment ids.
#[derive(Clone, Debug, Default)]
pub struct GameData {
    /// Tool rules with resolved tags.
    pub tools: ToolTable,
    /// Block loot tables.
    pub loot: std::sync::Arc<LootTables>,
    /// The item, block and entity type tags as bits ([`crate::tags`]).
    pub tags: crate::tags::GameTags,
    /// The combat effects of the enchantments, by registry id.
    pub enchants: crate::enchant::Enchantments,
    /// Recipes.
    pub recipes: std::sync::Arc<crate::recipe::Recipes>,
    /// Enchantment data.
    pub enchanting: std::sync::Arc<crate::enchant::Enchanting>,
    /// The `minecraft:trial_spawner` registry.
    pub trial_spawner_configs: crate::block::trial_spawner::TrialConfigs,
    /// The `minecraft:block_transformer` registry.
    pub block_transformers: crate::block::transformer::BlockTransformers,
    /// The `minecraft:banner_pattern` registry.
    pub banner_patterns: crate::menu::BannerPatterns,
    /// The tags of the registries: registry → tag id (without `#`) → entry ids in tag order.
    pub registry_tags: std::sync::Arc<HashMap<String, HashMap<String, Vec<u32>>>>,
    /// The `minecraft:instrument` registry, by id.
    pub instruments: Vec<super::items::Instrument>,
    /// The `minecraft:painting_variant` registry: width and height by id.
    pub painting_variants: Vec<(i32, i32)>,
    /// The `minecraft:context_int_provider` registry (compostable layers).
    pub compostables: HashMap<String, crate::block::composter::IntProvider>,
    /// The `minecraft:villager_trade` and `minecraft:trade_set` registries.
    pub trades: std::sync::Arc<crate::trading::data::TradeData>,
    /// The `minecraft:jukebox_song` registry, by registry id.
    pub jukebox_songs: Vec<crate::block::jukebox::JukeboxSong>,
    /// The mob variant and sound variant registries.
    pub variants: std::sync::Arc<crate::mob::variants::Variants>,
    /// The float environment attributes of the dimension types, biomes and timelines.
    pub environment: std::sync::Arc<crate::environment::EnvironmentAttributes>,
    /// The `minecraft:sulfur_cube_archetype` registry.
    pub sulfur_archetypes: std::sync::Arc<crate::mob::SulfurArchetypes>,
}

impl soulshale_item::TagSource for GameData {
    #[inline]
    fn tags(&self) -> &crate::tags::GameTags {
        &self.tags
    }

    #[inline]
    fn registry_tags(&self) -> &soulshale_item::RegistryTags {
        &self.registry_tags
    }
}

impl crate::predicate::EntityTags for GameData {
    fn entity_in_tag(&self, kind: soulshale_data::entity::EntityTypeId, tag: &str) -> bool {
        self.tags.entity_named(kind, tag)
    }
}

impl GameData {
    /// `LootTable.getRandomItems(params, random)` of a table with the level's registries (the
    /// enchantments and tags its functions read) and an optional `origin`.
    pub fn random_items(
        &self,
        game_data: Option<&crate::player::play::GameData>,
        table: &str,
        origin: Option<soulshale_base::Vec3>,
        rng: &mut dyn crate::loot::LootRandom,
        out: &mut Vec<crate::item::ItemStack>,
    ) {
        let item_in_tag = |item: u16, tag: &str| self.item_in_tag(item, tag);
        let holder_set = |registry: &str, entry: &str| self.holder_set(registry, entry);
        let ctx = crate::loot::LootContext {
            origin,
            item_in_tag: &item_in_tag,
            enchanting: Some(&self.enchanting),
            holder_set: &holder_set,
            ..crate::loot::LootContext::empty()
        };
        self.loot.random_items_in(game_data, table, &ctx, rng, out);
    }

    /// Level of the enchantment `name` on `stack`.
    pub fn enchantment_level(&self, stack: &ItemStack, name: &str) -> i32 {
        let Some(id) = self.enchantment_id(name) else {
            return 0;
        };
        item::enchantments(stack)
            .into_iter()
            .find(|(e, _)| *e == id)
            .map_or(0, |(_, level)| level)
    }

    /// `EnchantmentHelper.getEnchantmentLevel(enchantment, entity)`: the highest level of the
    /// enchantment `name` on the `equipment` of an entity ([`crate::mob::attack::equipment`]) in
    /// the slots it works in (Looting of a killer, whatever entity it is).
    pub fn equipment_enchantment_level(
        &self,
        equipment: &[(item::EquipmentSlot, ItemStack)],
        name: &str,
    ) -> i32 {
        let Some(info) = self
            .enchantment_id(name)
            .and_then(|id| self.enchanting.get(id))
        else {
            return 0;
        };
        equipment
            .iter()
            .filter(|(slot, _)| info.matches_slot(*slot))
            .map(|(_, stack)| self.enchantment_level(stack, name))
            .max()
            .unwrap_or(0)
    }

    /// `EnchantmentHelper.has(stack, PREVENT_ARMOR_CHANGE)` (Curse of Binding).
    pub fn prevents_armor_change(&self, stack: &ItemStack) -> bool {
        self.enchants.of(stack).any(|(e, _)| e.prevent_armor_change)
    }

    /// `EnchantmentHelper.has(stack, PREVENT_EQUIPMENT_DROP)` (Curse of Vanishing).
    pub fn prevents_equipment_drop(&self, stack: &ItemStack) -> bool {
        self.enchants
            .of(stack)
            .any(|(e, _)| e.prevent_equipment_drop)
    }

    /// The `minecraft:enchantment` id of the enchantment `name` (qualified).
    pub fn enchantment_id(&self, name: &str) -> Option<u32> {
        self.enchanting.id(name)
    }

    /// Whether a block (by block id) is in the block tag `tag` (qualified, without `#`), a tag
    /// named by data; code tests built-in tags by handle ([`crate::tags::GameTags::block`]).
    pub fn block_in_tag(&self, block: u16, tag: &str) -> bool {
        self.tags.block_named(block, tag)
    }

    /// Whether an item is in the item tag `tag` (qualified, without `#`), a tag named by data;
    /// code tests built-in tags by handle ([`crate::tags::GameTags::item`]).
    pub fn item_in_tag(&self, item: u16, tag: &str) -> bool {
        self.tags.item_named(item, tag)
    }

    /// The entries of the tag `tag` (qualified, without `#`) of `registry` that fit a `u16`, in
    /// tag order; `None` for an unknown tag.
    pub fn tag_entries(&self, registry: &str, tag: &str) -> Option<Vec<u16>> {
        let entries = self.registry_tags.get(registry)?.get(tag)?;
        Some(
            entries
                .iter()
                .filter_map(|&e| u16::try_from(e).ok())
                .collect(),
        )
    }

    /// One holder set entry of `registry` (`"ns:id"` or `"#ns:tag"`) as entry ids, in tag
    /// order; unknown entries give none.
    pub fn holder_set(&self, registry: &str, entry: &str) -> Vec<u32> {
        use soulshale_protocol::components_nbt::RegistryNames;
        let entry = match soulshale_data::registry::HolderSetRef::parse(entry) {
            soulshale_data::registry::HolderSetRef::Tag(tag) => {
                return self
                    .registry_tags
                    .get(registry)
                    .and_then(|tags| tags.get(&*tag))
                    .cloned()
                    .unwrap_or_default();
            }
            soulshale_data::registry::HolderSetRef::Id(id) => id,
        };
        if registry == "minecraft:enchantment" {
            return self.enchantment_id(&entry).into_iter().collect();
        }
        if let Some(r) = soulshale_data::registry::Registry::by_name(registry) {
            return r.id(&entry).map(u32::from).into_iter().collect();
        }
        soulshale_protocol::item::InstalledRegistries
            .entry_id(registry, &entry)
            .and_then(|id| u32::try_from(id).ok())
            .into_iter()
            .collect()
    }
}

/// The acting player.
#[derive(Clone, Copy, Debug)]
pub struct Actor {
    /// Entity id in the world (`None` in tests without a world).
    pub entity: Option<soulshale_world::entity::EntityId>,
    /// Entity network id.
    pub network_id: i32,
    /// UUID.
    pub uuid: u128,
    /// Feet position.
    pub pos: Vec3,
    /// Eye height of the current pose.
    pub eye_height: f64,
    /// Yaw.
    pub y_rot: f32,
    /// Pitch.
    pub x_rot: f32,
    /// On ground.
    pub on_ground: bool,
    /// Sneaking (`isSecondaryUseActive`).
    pub sneaking: bool,
    /// Game mode.
    pub game_mode: GameMode,
    /// `getAbilities()`.
    pub abilities: crate::survival::player::Abilities,
    /// Operator permission level (0–4).
    pub permission_level: u8,
    /// Whether the player's eyes are in water.
    pub eyes_in_water: bool,
    /// `MobEffectUtil.getDigSpeedAmplification` when Haste or Conduit Power is active.
    pub dig_speed: Option<i32>,
    /// The amplifier of Mining Fatigue, if active.
    pub mining_fatigue: Option<i32>,
    /// The player's respawn position if it is in this world.
    pub respawn_here: Option<BlockPos>,
    /// The player holds the lead of some mob (`FenceBlock.useWithoutItem` binds them).
    pub leads_mobs: bool,
    /// `blockInteractionRange()` and `entityInteractionRange()` (see [`interaction_ranges`]).
    pub ranges: (f64, f64),
    /// The player's own mining attribute base values and modifiers, if any ([`own_mining`]).
    pub own_mining: Option<OwnMining>,
    /// `Player.getLuck()` (the `luck` attribute).
    pub luck: f32,
    /// `isDeadOrDying`: health 0 (on the death screen).
    pub dead: bool,
}

/// The mining attributes [`destroy_progress`] reads, in the order of [`OwnMining`].
pub(super) const MINING_ATTRIBUTES: [&str; 3] = [
    "minecraft:mining_efficiency",
    "minecraft:block_break_speed",
    "minecraft:submerged_mining_speed",
];

/// Per mining attribute (`mining_efficiency`, `block_break_speed`, `submerged_mining_speed`):
/// the own base value (if set) and the sums of the own modifiers by operation (add value,
/// add multiplied base, the product of the multiplied totals).
pub type OwnMining = [(Option<f64>, f64, f64, f64); 3];

/// The [`OwnMining`] of a player's own attribute modifiers (`AttributeMap` without the
/// equipment), `None` when none of the mining attributes has a base value or modifier.
pub fn own_mining(own: &crate::effect::attribute::Modifiers) -> Option<OwnMining> {
    use crate::effect::Operation;
    if own.is_empty() {
        return None;
    }
    let mut out: OwnMining = [(None, 0.0, 0.0, 1.0); 3];
    let mut any = false;
    for (slot, name) in out.iter_mut().zip(MINING_ATTRIBUTES) {
        let Some(attribute) = item::attribute_id(name)
            .and_then(|id| u8::try_from(id).ok())
            .map(crate::effect::attribute::Attribute)
        else {
            continue;
        };
        slot.0 = own.base(attribute);
        any |= slot.0.is_some();
        for m in own.of(attribute) {
            any = true;
            match m.operation {
                Operation::AddValue => slot.1 += m.amount,
                Operation::AddMultipliedBase => slot.2 += m.amount,
                Operation::AddMultipliedTotal => slot.3 *= 1.0 + m.amount,
            }
        }
    }
    any.then_some(out)
}

/// The `block_interaction_range` (base 4.5) and `entity_interaction_range` (base 3) of a
/// player: its equipment's modifiers and the creative mode ones (+0.5 / +2,
/// `Player.updatePlayerAttributes`).
pub fn interaction_ranges(
    data: Option<&crate::player::play::GameData>,
    inventory: &PlayerInventory,
    game_mode: GameMode,
) -> (f64, f64) {
    let creative = game_mode == GameMode::Creative;
    let range = |name: &str, base: f64, bonus: f64| {
        let mut modifiers = Vec::new();
        for slot in super::encode::EQUIPMENT_SLOTS {
            item::attribute_modifiers(data, inventory.equipment(slot), slot, name, &mut modifiers);
        }
        if creative {
            modifiers.push((0, bonus));
        }
        item::attribute_value(base, &modifiers, 0.0, 64.0)
    };
    (
        range("minecraft:block_interaction_range", 4.5, 0.5),
        range("minecraft:entity_interaction_range", 3.0, 2.0),
    )
}

impl Actor {
    fn creative(&self) -> bool {
        self.game_mode == GameMode::Creative
    }

    fn eye(&self) -> Vec3 {
        Vec3::new(self.pos.x, self.pos.y + self.eye_height, self.pos.z)
    }

    /// `blockInteractionRange`.
    fn block_range(&self) -> f64 {
        self.ranges.0
    }

    /// `isWithinBlockInteractionRange(pos, buffer)`.
    pub fn within_block_range(&self, pos: BlockPos, buffer: f64) -> bool {
        let max = self.block_range() + buffer;
        aabb_distance_sqr(&Aabb::of_block(pos), self.eye()) < max * max
    }

    /// `isWithinEntityInteractionRange(box, buffer)`.
    pub fn within_entity_range(&self, aabb: &Aabb, buffer: f64) -> bool {
        let max = self.ranges.1 + buffer;
        aabb_distance_sqr(aabb, self.eye()) < max * max
    }
}

/// `AABB.distanceToSqr(Vec3)`.
fn aabb_distance_sqr(b: &Aabb, p: Vec3) -> f64 {
    let dx = (b.min_x - p.x).max(p.x - b.max_x).max(0.0);
    let dy = (b.min_y - p.y).max(p.y - b.max_y).max(0.0);
    let dz = (b.min_z - p.z).max(p.z - b.max_z).max(0.0);
    dx * dx + dy * dy + dz * dz
}

/// What a play handler needs besides the connection.
pub struct PlayContext<'a> {
    /// The world.
    pub level: &'a mut dyn PlayLevel,
    /// The player's inventory.
    pub inventory: &'a mut PlayerInventory,
    /// The player's experience (`None` in tests).
    pub xp: Option<&'a mut crate::survival::player::Experience>,
    /// The player's own random (`Entity.random`; `None` in tests: the level random).
    pub random: Option<&'a mut soulshale_base::random::LegacyRandom>,
    /// The player's food (`None` in tests).
    pub food: Option<&'a mut crate::survival::food::FoodData>,
    /// The player's recipe book (`None` in tests).
    pub recipe_book: Option<&'a mut crate::recipe::book::PlayerRecipeBook>,
    /// The player.
    pub actor: Actor,
    /// Gameplay data.
    pub data: &'a GameData,
    /// Whether a block is protected around the spawn for this player.
    pub spawn_protected: &'a dyn Fn(BlockPos) -> bool,
    /// Stacks the player drops this tick.
    pub drops: &'a mut Vec<Drop>,
    /// Hand swings and how they show.
    pub swings: &'a mut Vec<(Hand, Swing)>,
    /// Plugin hooks (block breaking and placing).
    pub hooks: &'a dyn crate::hooks::GameHooks,
    /// The player's statistics (`None` in tests).
    pub stats: Option<&'a mut crate::stats::StatsCounter>,
    /// The player's advancements (`None` in tests).
    pub advancements: Option<&'a mut crate::advancements::PlayerAdvancements>,
    /// The player's item cooldowns (`None` in tests).
    pub cooldowns: Option<&'a mut crate::player::cooldowns::ItemCooldowns>,
    /// The player's attribute modifiers, for plugins (`None` in tests).
    pub attributes: Option<crate::hooks::LentAttributes<'a>>,
}

impl PlayContext<'_> {
    /// What plugins may read during the hooks of this player's action: the level and the
    /// player's own inventory (out of the level while its packets are handled).
    pub fn hook_world(&self) -> crate::hooks::HookWorld<'_> {
        self.level
            .hook_world()
            .with_player(self.actor.uuid, self.inventory)
            .with_attributes(self.attributes)
    }

    /// `PLAYER_INTERACT` of this player's action with the item in `hand`: `false` when a
    /// plugin cancelled it. The level is lent writable to the handlers
    /// ([`crate::hooks::LentLevel`]), so their block writes apply at once and they read them
    /// back; the action after it reads the world live.
    pub fn interact_event(
        &mut self,
        action: u32,
        hand: Hand,
        block: Option<crate::hooks::InteractBlock>,
    ) -> bool {
        let item = match hand {
            Hand::MainHand => self.inventory.selected_item(),
            Hand::OffHand => &self.inventory.offhand,
        };
        let player = self.actor.uuid;
        let Some(level) = self.level.level_mut() else {
            let world = self
                .level
                .hook_world()
                .with_player(player, self.inventory)
                .with_attributes(self.attributes);
            return self.hooks.player_interact(
                world,
                player,
                action,
                hand_index(hand),
                item,
                block,
            );
        };
        let mut lent = crate::hooks::LentLevel {
            level,
            writes: crate::hooks::LentWrites::World,
            player: Some((player, &*self.inventory)),
            attributes: self.attributes,
        };
        self.hooks
            .player_interact_level(&mut lent, player, action, hand_index(hand), item, block)
    }

    /// `ServerPlayer.awardStat`.
    /// Bukkit's `PlayerStatisticIncrementEvent` fires at once, as Paper fires it.
    pub fn award_stat(&mut self, stat: Stat, count: i32) {
        let Some(stats) = self.stats.as_deref_mut() else {
            return;
        };
        stats.award(stat, count);
        let Some(mut events) = stats.prepare_new(self.hooks) else {
            return;
        };
        events.fire(self.hooks, self.hook_world(), self.actor.uuid);
        if let Some(stats) = self.stats.as_deref_mut() {
            stats.apply_new(events);
        }
    }

    /// Paper's `PlayerInventorySlotChangeEvent` of the inventory's changes at once (the
    /// container listener of a menu closed by the client).
    pub fn slot_changes(&mut self) {
        let kind = crate::hooks::EventKind::InventorySlotChange;
        if let Some(advancements) = self.advancements.as_deref_mut()
            && self.hooks.wants(kind)
        {
            advancements.check_inventory(self.inventory, Some((self.hooks, self.actor.uuid)));
        }
    }

    /// `causeFoodExhaustion` with Bukkit's reason (`exhaustion_reason`): `EntityExhaustionEvent`
    /// fires at once, as Paper fires it.
    pub fn exhaust(&mut self, reason: u32, amount: f32) {
        if self.actor.creative() || self.food.is_none() {
            return;
        }
        let amount = crate::gameplay_events::exhaustion(
            self.hooks,
            self.hook_world(),
            self.actor.uuid,
            reason,
            amount,
        );
        if let (Some(amount), Some(food)) = (amount, self.food.as_deref_mut()) {
            food.add_exhaustion(amount);
        }
    }

    /// Fires a criterion trigger of the player.
    pub fn trigger(&mut self, event: Event) {
        if let Some(advancements) = self.advancements.as_deref_mut() {
            advancements.trigger(event);
        }
    }

    /// Fires the block trigger `kind` at `pos` that `make` builds from the state there now:
    /// Vanilla's location triggers read `getBlockState(pos)` when they fire, before the rest
    /// of the use changes the block (waxing, stripping). Nothing is read or built when no
    /// criterion listens.
    pub fn trigger_at(
        &mut self,
        kind: TriggerKind,
        pos: BlockPos,
        make: impl FnOnce(BlockState) -> Event,
    ) {
        if let Some(advancements) = self.advancements.as_deref_mut() {
            let level = &*self.level;
            advancements.trigger_with(kind, || make(level.block(pos)));
        }
    }
}

impl std::fmt::Debug for PlayContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlayContext")
            .field("actor", &self.actor)
            .finish_non_exhaustive()
    }
}

/// `Direction.from3DDataValue(abs(v % 6))`.
pub fn direction_from_byte(v: u8) -> Direction {
    Direction::ALL
        .get(usize::from(v % 6))
        .copied()
        .unwrap_or(Direction::Down)
}

/// `Direction.BY_ID` with `WRAP`.
pub fn direction_wrapped(v: i32) -> Direction {
    Direction::ALL
        .get(usize::try_from(v.rem_euclid(6)).unwrap_or(0))
        .copied()
        .unwrap_or(Direction::Down)
}

fn relative(pos: BlockPos, d: Direction) -> BlockPos {
    let [x, y, z] = d.normal();
    BlockPos::new(
        pos.x.wrapping_add(x),
        pos.y.wrapping_add(y),
        pos.z.wrapping_add(z),
    )
}

/// `ServerPlayer.sendSpawnProtectionMessage`. A hand as plugins number it (0 main, 1 off).
fn hand_index(hand: Hand) -> u32 {
    match hand {
        Hand::MainHand => 0,
        Hand::OffHand => 1,
    }
}

/// The item id of the stack in a hand, e.g. `minecraft:stick`.
fn held<'a>(ctx: &'a PlayContext<'_>, hand: Hand) -> &'a ItemStack {
    match hand {
        Hand::MainHand => ctx.inventory.selected_item(),
        Hand::OffHand => &ctx.inventory.offhand,
    }
}

/// `wasBlockPlacementAttempt`: a block item or a bucket with a fluid, not on cooldown.
fn was_block_placement_attempt(ctx: &PlayContext<'_>, stack: &ItemStack) -> bool {
    // `BucketItem` with a fluid: water and lava, and the mob buckets (water).
    use soulshale_data::item::ids as i;
    if stack.is_empty() {
        return false;
    }
    let id = item::item_id(stack);
    let bucket = [
        i::WATER_BUCKET,
        i::LAVA_BUCKET,
        i::PUFFERFISH_BUCKET,
        i::SALMON_BUCKET,
        i::COD_BUCKET,
        i::TROPICAL_FISH_BUCKET,
        i::AXOLOTL_BUCKET,
        i::TADPOLE_BUCKET,
    ]
    .contains(&id);
    (id.block().is_some() || bucket)
        && !ctx
            .cooldowns
            .as_deref()
            .is_some_and(|c| c.is_on_cooldown(stack))
}

/// `ServerPlayer.sendBuildLimitMessage`.
fn build_limit_message(sink: &dyn PacketSink, too_high: bool, limit: i32) {
    use soulshale_protocol::text::{Arg, Color, Component, NamedColor};
    let key = if too_high {
        "build.tooHigh"
    } else {
        "build.tooLow"
    };
    sink.send(
        &soulshale_protocol::packets::play::clientbound::SystemChat {
            content: Component::translatable_args(key, vec![Arg::Int(limit)])
                .color(Color::Named(NamedColor::Red)),
            overlay: true,
        },
    );
}

pub(crate) fn block_update(sink: &dyn PacketSink, level: &dyn PlayLevel, pos: BlockPos) {
    sink.send(&BlockUpdate {
        pos,
        state: i32::from(level.block(pos).0),
    });
}

/// Blocks only operators in creative may break or use (`GameMasterBlock`).
fn is_game_master_block(state: BlockState) -> bool {
    crate::block::technical::is_game_master_block(state)
}

/// Blocks whose `useWithoutItem`/`useItemOn` consume a click (doors, levers, containers, …).
/// Their interactions are not implemented yet; the click is consumed so no block is placed
/// against them, and the client's prediction is corrected by the block updates.
fn has_use_action(state: BlockState) -> bool {
    matches!(
        state.block().info().kind,
        BlockKind::DoorBlock
            | BlockKind::TrapDoorBlock
            | BlockKind::FenceGateBlock
            | BlockKind::ButtonBlock
            | BlockKind::LeverBlock
            | BlockKind::ChestBlock
            | BlockKind::TrappedChestBlock
            | BlockKind::CopperChestBlock
            | BlockKind::WeatheringCopperChestBlock
            | BlockKind::EnderChestBlock
            | BlockKind::BarrelBlock
            | BlockKind::ShulkerBoxBlock
            | BlockKind::FurnaceBlock
            | BlockKind::BlastFurnaceBlock
            | BlockKind::SmokerBlock
            | BlockKind::CraftingTableBlock
            | BlockKind::CrafterBlock
            | BlockKind::AnvilBlock
            | BlockKind::NoteBlock
            | BlockKind::RepeaterBlock
            | BlockKind::ComparatorBlock
            | BlockKind::DispenserBlock
            | BlockKind::DropperBlock
            | BlockKind::HopperBlock
            | BlockKind::EnchantingTableBlock
            | BlockKind::BrewingStandBlock
            | BlockKind::LoomBlock
            | BlockKind::CartographyTableBlock
            | BlockKind::GrindstoneBlock
            | BlockKind::StonecutterBlock
            | BlockKind::SmithingTableBlock
            | BlockKind::BeaconBlock
            | BlockKind::LecternBlock
            | BlockKind::DaylightDetectorBlock
            | BlockKind::CakeBlock
            | BlockKind::BellBlock
    )
}

/// Block access for the placement rules.
struct LevelReader<'a>(&'a dyn PlayLevel);

impl BlockReader for LevelReader<'_> {
    fn state(&self, pos: BlockPos) -> BlockState {
        self.0.block(pos)
    }

    fn min_y(&self) -> i32 {
        self.0.min_y()
    }

    fn max_y(&self) -> i32 {
        self.0.max_y().saturating_add(1)
    }

    fn level_neighbor_signal(&self, pos: BlockPos) -> Option<bool> {
        self.0.level().map(|level| level.has_neighbor_signal(pos))
    }

    fn within_border(&self, pos: BlockPos) -> bool {
        self.0.within_border(pos)
    }

    fn level(&self) -> Option<&crate::level::Level> {
        self.0.level()
    }
}

/// How a hand swing shows (`LivingEntity.swing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swing {
    /// A use (`SwingAnimation.DEFAULT`) the client predicted: the others see it.
    Use,
    /// A use whose result swings on the server only (`SUCCESS_SERVER`): the player sees it
    /// too (`sendToTrackingPlayersAndSelf`).
    UseServer,
    /// A punch with the main hand's `attack_animation`.
    Attack,
}

/// `ServerPlayerGameMode`: the digging state of a player.
#[derive(Clone, Debug, Default)]
pub struct Digging {
    game_ticks: i32,
    is_destroying: bool,
    destroy_progress_start: i32,
    destroy_pos: Option<BlockPos>,
    destroy_direction: u8,
    has_delayed_destroy: bool,
    delayed_destroy_pos: BlockPos,
    delayed_tick_start: i32,
    /// Last game tick at which a delayed destroy may still complete (`fast_break_check`).
    delayed_deadline: i32,
    last_sent_state: i32,
    /// The world rule `anticheat.digging.fast-break-check`: stops are checked against the real
    /// time spent digging instead of Vanilla's start tick, too-fast breaks are rejected.
    pub fast_break_check: bool,
    /// Highest block change sequence to acknowledge this tick (`ackBlockChangesUpTo`).
    pub ack_up_to: i32,
    /// `dropSpamThrottler` for creative drops.
    drop_spam: i32,
    /// Whether the last `use_item_on` reached the item's own use on entities (spawn eggs,
    /// leads, minecarts): no block reacted and the item has no block use of its own.
    pub entity_item_use: bool,
    /// `FenceBlock.useWithoutItem` of the last `use_item_on`: the fence the player's leashed
    /// mobs get tied to (the world runs it next).
    pub bind_fence: Option<BlockPos>,
    /// The block a survival player started to break with its state then: the world runs the
    /// `hit_block` enchantment effects of the main hand next (`EnchantmentHelper.onHitBlock`).
    pub hit_block: Option<(BlockPos, BlockState)>,
    /// `BlockItem.useOn` fell back to `Item.use` of a consumable block item (carrots, berries)
    /// that could not be placed: the world starts using it with this hand next.
    pub start_using: Option<Hand>,
    /// The use on a block was an item interaction (`ItemStack.useOn` succeeded).
    item_used: bool,
    /// The use on a block succeeded with `SUCCESS_SERVER`: the player sees its own swing.
    swing_server: bool,
    /// The item of the stack in the hand when the use on a block started.
    use_before: u16,
    /// A plugin cancelled the use or the placement the client already predicted: the
    /// inventory is sent again so the client shows the stack the use left untouched.
    plugin_denied: bool,
}

/// `getDestroyProgress` of `state` for the actor.
fn destroy_progress(ctx: &PlayContext<'_>, state: BlockState) -> f32 {
    super::mining::destroy_progress(&ctx.actor, ctx.inventory, ctx.data, state)
}

/// `getAttributeValue(name)` of a player whose attribute `name` has the base value `base`:
/// the modifiers of its equipment and of their enchantments (`minecraft:attributes`).
pub fn equipment_attribute(
    data: Option<&crate::player::play::GameData>,
    inventory: &PlayerInventory,
    name: &str,
    base: f64,
) -> f64 {
    let mut modifiers = Vec::new();
    for slot in super::encode::EQUIPMENT_SLOTS {
        item::attribute_modifiers(data, inventory.equipment(slot), slot, name, &mut modifiers);
    }
    let attribute = item::attribute_id(name)
        .and_then(|id| u8::try_from(id).ok())
        .map(crate::effect::attribute::Attribute);
    let value = item::attribute_value(base, &modifiers, f64::MIN, f64::MAX);
    attribute.map_or(value, |a| a.sanitize(value))
}

/// `Player.getDestroySpeed`'s effect part: Haste / Conduit Power speed it up by 20 % per level,
/// Mining Fatigue slows it to `0.3^(level)`.
pub fn dig_effects(speed: f32, dig_speed: Option<i32>, fatigue: Option<i32>) -> f32 {
    let mut speed = speed;
    if let Some(amplification) = dig_speed {
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "Java's primitive cast"
        )]
        let factor = 1.0 + (amplification as f32 + 1.0) * 0.2;
        speed *= factor;
    }
    if let Some(amplifier) = fatigue {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "Java's primitive cast"
        )]
        let scale = soulshale_base::jmath::pow(0.3, f64::from(amplifier.saturating_add(1))) as f32;
        speed *= scale;
    }
    speed
}

/// Ticks beyond the dig time seen so far within which a delayed destroy must complete under
/// the fast-break check (network jitter between the start and the stop packet).
const FAST_BREAK_GRACE_TICKS: i32 = 20;

/// `(int)(progress * 10.0F)`.
fn crack_state(progress: f32) -> i32 {
    let v = progress * 10.0;
    if v.is_nan() {
        0
    } else {
        #[allow(
            clippy::as_conversions,
            reason = "saturating float-to-int like Java's `(int)`"
        )]
        let i = jcast::f2i(v);
        i
    }
}

impl Digging {
    /// The state of a joining player (`ackBlockChangesUpTo = -1`).
    pub fn new() -> Digging {
        Digging {
            ack_up_to: -1,
            last_sent_state: -1,
            ..Digging::default()
        }
    }

    /// A new `ServerPlayerGameMode` (a respawned player): no dig in progress or delayed.
    pub fn reset_game_mode(&mut self) {
        *self = Digging {
            fast_break_check: self.fast_break_check,
            ack_up_to: self.ack_up_to,
            drop_spam: self.drop_spam,
            ..Digging::new()
        };
    }
}

/// `ANY_BLOCK_USE` after a use that consumed the click, with the stack now in the hand.
/// `ANY_BLOCK_USE` with the stack object the use started with (`before`: its item): what the
/// use left of it in the hand, or an empty stack when the hand holds another item now (the
/// used stack was used up and replaced, e.g. a filled bottle).
fn any_block_use(ctx: &mut PlayContext<'_>, hand: Hand, pos: BlockPos, before: u16) {
    let held = match hand {
        Hand::MainHand => ctx.inventory.selected_item().clone(),
        Hand::OffHand => ctx.inventory.offhand.clone(),
    };
    let held = if !held.is_empty() && held.item == before {
        held
    } else {
        ItemStack::EMPTY
    };
    ctx.trigger_at(TriggerKind::ANY_BLOCK_USE, pos, |state| {
        Event::AnyBlockUse(pos, state, held)
    });
}

/// `ItemStack.applyAfterUseComponentSideEffects` of a successful item interaction on a block:
/// the `use_remainder` of a stack the use shrank (it replaces an emptied stack, else goes to
/// the inventory or is dropped) and the `use_cooldown`.
fn after_item_use(
    ctx: &mut PlayContext<'_>,
    hand: Hand,
    before: &ItemStack,
    sink: &dyn PacketSink,
) {
    if !ctx.actor.creative()
        && let Some(remainder) = soulshale_item::consumable::use_remainder(before)
    {
        let slot = match hand {
            Hand::MainHand => ctx.inventory.selected_item_mut(),
            Hand::OffHand => Some(&mut ctx.inventory.offhand),
        };
        let mut extra = None;
        if let Some(slot) = slot {
            // `usedStack.getCount() < stackCountBeforeUsing`.
            if slot.is_empty() || slot.count < before.count {
                if slot.is_empty() {
                    *slot = remainder;
                } else {
                    extra = Some(remainder);
                }
            }
        }
        // `handleExtraItemsCreatedOnUse`: `inventory.add`, else `drop(extra, false)`.
        if let Some(mut rest) = extra
            && !ctx.inventory.add(None, &mut rest, false)
            && !rest.is_empty()
        {
            ctx.drops.push(Drop {
                stack: rest,
                thrown: false,
            });
        }
    }
    if let Some(c) = ctx.cooldowns.as_deref_mut() {
        c.apply_use_cooldown(before, sink);
    }
}

/// The statistic a block awards when it opens its menu (`getOpenChestStat`,
/// `INTERACT_WITH_*`, `INSPECT_*`).
fn open_stat(block: soulshale_data::block::BlockId) -> Option<Stat> {
    let name = block.name().strip_prefix("minecraft:").unwrap_or("");
    Some(match name {
        "trapped_chest" => custom::TRIGGER_TRAPPED_CHEST,
        "ender_chest" => custom::OPEN_ENDERCHEST,
        "barrel" => custom::OPEN_BARREL,
        "dispenser" => custom::INSPECT_DISPENSER,
        "dropper" => custom::INSPECT_DROPPER,
        "hopper" => custom::INSPECT_HOPPER,
        "crafting_table" => custom::INTERACT_WITH_CRAFTING_TABLE,
        "furnace" => custom::INTERACT_WITH_FURNACE,
        "blast_furnace" => custom::INTERACT_WITH_BLAST_FURNACE,
        "smoker" => custom::INTERACT_WITH_SMOKER,
        "stonecutter" => custom::INTERACT_WITH_STONECUTTER,
        "anvil" | "chipped_anvil" | "damaged_anvil" => custom::INTERACT_WITH_ANVIL,
        "grindstone" => custom::INTERACT_WITH_GRINDSTONE,
        "smithing_table" => custom::INTERACT_WITH_SMITHING_TABLE,
        "brewing_stand" => custom::INTERACT_WITH_BREWINGSTAND,
        "cartography_table" => custom::INTERACT_WITH_CARTOGRAPHY_TABLE,
        "loom" => custom::INTERACT_WITH_LOOM,
        "beacon" => custom::INTERACT_WITH_BEACON,
        "lectern" => custom::INTERACT_WITH_LECTERN,
        _ if name.ends_with("shulker_box") => custom::OPEN_SHULKER_BOX,
        _ if name == "chest" || name.ends_with("copper_chest") => custom::OPEN_CHEST,
        _ => return None,
    })
}

/// `ServerPlayer.openMenu` for a menu a block asked for.
fn open_menu(
    ctx: &mut PlayContext<'_>,
    request: crate::menu::container::MenuRequest,
    sink: &dyn PacketSink,
) {
    let Some(level) = ctx.level.level_mut() else {
        return;
    };
    let who = crate::menu::container::Opener {
        spectator: ctx.actor.game_mode == GameMode::Spectator,
        infinite: ctx.actor.creative(),
        disconnected: false,
    };
    // Spectators open menus without using the block, so without its statistic.
    let stat = open_stat(request.block).filter(|_| !who.spectator);
    crate::menu::container::open(ctx.inventory, level, request, who, ctx.drops, sink);
    // As Paper: a menu a plugin kept shut awards nothing.
    if let Some(stat) = stat.filter(|_| ctx.inventory.container.is_some()) {
        ctx.award_stat(stat, 1);
    }
}

/// `CampfireBlock.canLight`, `CandleBlock.canLight` and `CandleCakeBlock.canLight`: an unlit
/// (and, for campfires and candles, dry) one.
fn can_light(state: BlockState) -> bool {
    let blocks = &soulshale_block::tags().blocks;
    let unlit = state.get(LIT) == Some(false);
    let dry = state.get(WATERLOGGED) == Some(false);
    if blocks.campfires.contains(state) || blocks.candles.contains(state) {
        unlit && dry
    } else {
        blocks.candle_cakes.contains(state) && unlit
    }
}

/// `EnderEyeItem.useOn`: an eye into an empty End portal frame.
fn use_ender_eye(ctx: &mut PlayContext<'_>, hand: Hand, pos: BlockPos) -> bool {
    let state = ctx.level.block(pos);
    if state.block() != soulshale_data::block::ids::END_PORTAL_FRAME
        || state.get(EYE) != Some(false)
    {
        return false;
    }
    let filled = state.with(EYE, true).unwrap_or(state);
    // `Block.pushEntitiesUp`: entities on the frame move onto the eye.
    if let Some(level) = ctx.level.level_mut() {
        let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        crate::block::contact::push_entities_up_from(
            level,
            soulshale_base::Aabb::new(x + 0.25, y + 0.8125, z + 0.25, x + 0.75, y + 1.0, z + 0.75),
        );
    }
    ctx.level.set_block(pos, filled, update::CLIENTS);
    if !ctx.actor.creative() {
        let slot = match hand {
            Hand::MainHand => ctx.inventory.selected_item_mut(),
            Hand::OffHand => Some(&mut ctx.inventory.offhand),
        };
        if let Some(slot) = slot {
            slot.shrink(1);
        }
    }
    // The comparators, the eye's particles and sound (1503), then the portal.
    ctx.level.end_portal_frame_filled(pos);
    true
}

/// `blockActionRestricted`: spectators never, adventure players only with a main hand item
/// whose `can_break` matches the block.
fn block_action_restricted(ctx: &PlayContext<'_>, pos: BlockPos) -> bool {
    match ctx.actor.game_mode {
        GameMode::Spectator => true,
        GameMode::Adventure => {
            let tool = ctx.inventory.selected_item();
            tool.is_empty() || !item_use::can_break(ctx, tool, pos)
        }
        _ => false,
    }
}

/// `BlockItem.updateBlockStateFromTag`: the `block_state` component sets properties.
pub(crate) fn apply_block_state_component(
    stack: &ItemStack,
    state: BlockState,
) -> Option<BlockState> {
    let data = stack.component(ids::BLOCK_STATE)?;
    let mut r = Reader::new(data);
    let n = r.varint().ok()?;
    let mut out = state;
    for _ in 0..n.clamp(0, 64) {
        let key = r.string(32767).ok()?;
        let value = r.string(32767).ok()?;
        if let Some(s) = out.with_by_name(key, value) {
            out = s;
        }
    }
    (out != state).then_some(out)
}

/// `DoublePlantBlock` and its subclasses (tall flowers, tall grass, large fern, tall seagrass,
/// small dripleaf, pitcher crop).
fn is_double_plant(state: BlockState) -> bool {
    use soulshale_data::block::BlockKind;
    matches!(
        state.block().info().kind,
        BlockKind::DoublePlantBlock
            | BlockKind::TallFlowerBlock
            | BlockKind::TallSeagrassBlock
            | BlockKind::SmallDripleafBlock
            | BlockKind::PitcherCropBlock
    )
}

#[cfg(test)]
#[path = "play_tests.rs"]
mod tests;

/// The Vanilla game event ids.
fn events_ids() -> &'static crate::level::game_event::GameEvents {
    crate::level::game_event::events()
}
