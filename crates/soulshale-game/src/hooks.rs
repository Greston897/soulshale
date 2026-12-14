//! Hooks the server installs into the game so plugins can observe and change game events
//! (block breaking and placing, damage, deaths, item use, thrown projectiles, totems, fishing,
//! sheep dyeing, entity transformation, item drops of mobs). Each method has a no-op default; the server checks
//! for listeners before it does any work, so an unused hook costs one virtual call.
//!
//! The event kinds without a hook method of their own go through one generic [`Event`]: a hook site asks
//! [`Level::hooks_for`](crate::level::Level::hooks_for) (no plugins: a `None` check; with
//! plugins: one bit of the subscription mask), builds the event only then, fires it with
//! [`GameHooks::event`] and applies what the kind allows.

use soulshale_base::BlockPos;

pub mod codes;
mod kinds;
pub(crate) mod stat_events;

pub use stat_events::{StatEventsExt, listened};

pub use kinds::EventKind;

use crate::entities::Entities;
use crate::level::Level;
use soulshale_data::block::BlockState;
use soulshale_protocol::text::Component;

/// What a player's death does that hooks may change.
#[derive(Clone, Debug, PartialEq)]
pub struct Death {
    /// The death message; `None` shows none.
    pub message: Option<Component>,
    /// The player keeps its inventory and experience.
    pub keep_inventory: bool,
}

/// A place in a world for [`Event::from`] and [`Event::to`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    /// The world index; `None` for the hooks' own world.
    pub world: Option<u32>,
    /// The position.
    pub pos: [f64; 3],
    /// Yaw in degrees.
    pub yaw: f32,
    /// Pitch in degrees.
    pub pitch: f32,
}

impl Place {
    /// A position in the hooks' own world.
    pub fn at(pos: soulshale_base::Vec3) -> Place {
        Place {
            world: None,
            pos: [pos.x, pos.y, pos.z],
            yaw: 0.0,
            pitch: 0.0,
        }
    }

    /// A position with a rotation in the hooks' own world.
    pub fn looking(pos: soulshale_base::Vec3, yaw: f32, pitch: f32) -> Place {
        Place {
            yaw,
            pitch,
            ..Place::at(pos)
        }
    }

    /// The position.
    pub fn vec(&self) -> soulshale_base::Vec3 {
        soulshale_base::Vec3::new(self.pos[0], self.pos[1], self.pos[2])
    }
}

/// A text a handler put in place of the event's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewText {
    /// Plain text.
    Plain(String),
    /// A JSON text component.
    Json(String),
}

impl NewText {
    /// As a text component (bad JSON becomes plain text).
    pub fn component(&self) -> Component {
        match self {
            NewText::Plain(s) => Component::text(s),
            NewText::Json(s) => serde_json::from_str::<serde_json::Value>(s)
                .map_or_else(|_| Component::text(s), |v| Component::from_json(&v)),
        }
    }

    /// The text as given.
    pub fn as_str(&self) -> &str {
        match self {
            NewText::Plain(s) | NewText::Json(s) => s,
        }
    }
}

/// Block positions as an event text (`x,y,z;x,y,z`; explosions and pistons).
pub fn positions_text<'a>(positions: impl Iterator<Item = &'a BlockPos>) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for p in positions {
        if !out.is_empty() {
            out.push(';');
        }
        let _ = write!(out, "{},{},{}", p.x, p.y, p.z);
    }
    out
}

/// Entity ids as an event text (`hex;hex`; bell raiders, raid waves).
pub fn ids_text(ids: impl Iterator<Item = u128>) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for id in ids {
        if !out.is_empty() {
            out.push(';');
        }
        let _ = write!(out, "{id:032x}");
    }
    out
}

/// The entity ids of an event text written as [`ids_text`] does.
pub fn parse_ids(text: &str) -> impl Iterator<Item = u128> + '_ {
    text.split(';')
        .filter_map(|p| u128::from_str_radix(p.trim(), 16).ok())
}

/// The block positions of an event text written as [`positions_text`] does; malformed entries
/// are skipped.
pub fn parse_positions(text: &str) -> impl Iterator<Item = BlockPos> + '_ {
    text.split(';').filter_map(|p| {
        let mut it = p.split(',').map(|n| n.trim().parse::<i32>());
        match (it.next(), it.next(), it.next(), it.next()) {
            (Some(Ok(x)), Some(Ok(y)), Some(Ok(z)), None) => Some(BlockPos::new(x, y, z)),
            _ => None,
        }
    })
}

/// What plugins may read of the event's world while a hook runs: its blocks and its entities,
/// as far as the hook site can lend them (entities may be taken out of the level while mobs
/// tick). The server answers plugin reads from it; writes wait as before.
#[derive(Clone, Copy, Default)]
pub struct HookWorld<'a> {
    /// The level (blocks, block entities, biomes; its entities unless [`Self::entities`] is set).
    pub level: Option<&'a Level>,
    /// The entities, when they are not (only) in `level`.
    pub entities: Option<&'a Entities>,
    /// The acting player (UUID) and its inventory, which is out of the level while its own
    /// packets are handled: plugins read its slots from here.
    pub player: Option<(u128, &'a crate::inventory::PlayerInventory)>,
    /// The acting player's attribute modifiers, out of the level with it while its own packets
    /// are handled: plugins read its attributes from here.
    pub attributes: Option<LentAttributes<'a>>,
}

/// A player's own attribute modifiers (effects, plugins) and its equipment's, lent to the
/// hooks of its own actions.
#[derive(Clone, Copy, Debug)]
pub struct LentAttributes<'a> {
    /// The player's UUID.
    pub uuid: u128,
    /// Its own modifiers and attribute bases.
    pub own: &'a crate::effect::attribute::Modifiers,
    /// The modifiers of its equipment.
    pub equipment: &'a crate::effect::attribute::Modifiers,
    /// Its movement keys (`getCurrentInput`), kept current as its input packets come.
    pub input: soulshale_protocol::packets::play::serverbound::Input,
    /// Its fall distance as its last handled moves left it (`getFallDistance` in its move
    /// events: Paper's handler runs before the move's own `doCheckFallDamage`).
    pub fall_distance: f64,
    /// The acting player's live statistics while handling its packets.
    pub stats: Option<&'a dyn LentStats>,
}

impl<'a> LentAttributes<'a> {
    pub(crate) fn with_stats(
        mut self,
        stats: Option<&'a std::cell::RefCell<&mut crate::stats::StatsCounter>>,
    ) -> Self {
        self.stats = stats.map(|s| s as &dyn LentStats);
        self
    }
}

/// Access to the statistics held by a play handler during a synchronous plugin call.
pub trait LentStats: std::fmt::Debug {
    fn get(&self, stat: crate::stats::Stat) -> i32;
    fn set(&self, stat: crate::stats::Stat, value: i32);
}

impl LentStats for std::cell::RefCell<&mut crate::stats::StatsCounter> {
    fn get(&self, stat: crate::stats::Stat) -> i32 {
        self.borrow().get(stat)
    }

    fn set(&self, stat: crate::stats::Stat, value: i32) {
        self.borrow_mut().set_by_plugin(stat, value);
    }
}

impl<'a> HookWorld<'a> {
    /// Nothing to read.
    pub const NONE: HookWorld<'static> = HookWorld {
        level: None,
        entities: None,
        player: None,
        attributes: None,
    };

    /// A whole level.
    pub fn of(level: &'a Level) -> Self {
        HookWorld {
            level: Some(level),
            entities: Some(&level.entities),
            player: None,
            attributes: None,
        }
    }

    /// A level whose entities are lent out to `entities`.
    pub fn split(level: &'a Level, entities: &'a Entities) -> Self {
        HookWorld {
            level: Some(level),
            entities: Some(entities),
            player: None,
            attributes: None,
        }
    }

    /// Only entities.
    pub fn entities(entities: &'a Entities) -> Self {
        HookWorld {
            level: None,
            entities: Some(entities),
            player: None,
            attributes: None,
        }
    }
}

impl<'a> HookWorld<'a> {
    /// With the acting player's inventory readable.
    #[must_use]
    pub fn with_player(
        mut self,
        uuid: u128,
        inventory: &'a crate::inventory::PlayerInventory,
    ) -> Self {
        self.player = Some((uuid, inventory));
        self
    }

    /// With the acting player's attributes readable.
    #[must_use]
    pub fn with_attributes(mut self, attributes: Option<LentAttributes<'a>>) -> Self {
        self.attributes = attributes;
        self
    }
}

/// How a player places a block ([`GameHooks::block_place`]).
#[derive(Clone, Copy, Debug)]
pub struct BlockPlaced<'a> {
    /// The block it is placed against.
    pub against: BlockPos,
    /// The hand (0 main, 1 off).
    pub hand: u32,
    /// The item placed, before it is used up.
    pub item: &'a crate::item::ItemStack,
}

/// The acting player's inventory and open menu, lent to the plugins of its own click
/// ([`GameHooks::event_lent`]): their reads see the live stacks and their writes change them
/// at once, before the click goes on (as on Paper).
pub trait LentMenu {
    /// The player's inventory.
    fn inventory(&self) -> &crate::inventory::PlayerInventory;
    /// The player's inventory, to change.
    fn inventory_mut(&mut self) -> &mut crate::inventory::PlayerInventory;
    /// The slots of the open menu (the inventory menu when no container is open).
    fn slots(&self) -> &dyn crate::menu::MenuSlots;
    /// The slots of the open menu, to change.
    fn slots_mut(&mut self) -> &mut dyn crate::menu::MenuSlots;
    /// The player's level, when the lent menu holds it (an open container's view): what the
    /// handlers read of the world besides [`HookWorld`].
    fn level(&self) -> Option<&crate::level::Level> {
        None
    }
    /// The player's level to change, when the lent menu holds it: plugin block, block entity
    /// and block container writes inside the click apply at once. The click re-checks the
    /// menu afterwards when they did ([`crate::level::Level::plugin_writes`]).
    fn level_mut(&mut self) -> Option<&mut crate::level::Level> {
        None
    }
}

/// What the handlers of an event may change through a [`LentLevel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LentWrites {
    /// Blocks, block entities, block containers and the plugin data of loaded chunks. The
    /// site re-validates its running action when [`crate::level::Level::plugin_writes`] moved.
    World,
    /// Only the plugin data of loaded chunks (`Chunk.getPersistentDataContainer`), which the
    /// game never reads: the site's running action needs no re-validation, so any site that
    /// holds the level exclusively may lend it this way (block change and fluid flow events).
    /// Block writes stay `WRONG_OWNER`.
    PluginData,
}

/// A level a hook site lends writable to the handlers of one event
/// ([`GameHooks::event_level`], [`GameHooks::player_interact_level`]): plugin writes within
/// [`Self::writes`] apply at once, as on Paper. The site owns the level for the event and,
/// lending [`LentWrites::World`], re-validates its running action afterwards when
/// [`crate::level::Level::plugin_writes`] moved; nested events stay read-only.
pub struct LentLevel<'a> {
    /// The level.
    pub level: &'a mut Level,
    /// What the handlers may change.
    pub writes: LentWrites,
    /// The acting player (UUID) and its inventory, out of the level while its own packets are
    /// handled: read only.
    pub player: Option<(u128, &'a crate::inventory::PlayerInventory)>,
    /// The acting player's attribute modifiers, out of the level with it.
    pub attributes: Option<LentAttributes<'a>>,
}

impl std::fmt::Debug for LentLevel<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LentLevel")
            .field("writes", &self.writes)
            .field("player", &self.player.map(|(uuid, _)| uuid))
            .finish_non_exhaustive()
    }
}

impl<'a> LentLevel<'a> {
    /// A whole level, no acting player.
    pub fn of(level: &'a mut Level) -> Self {
        LentLevel {
            level,
            writes: LentWrites::World,
            player: None,
            attributes: None,
        }
    }

    /// A level whose chunk plugin data alone the handlers change ([`LentWrites::PluginData`]),
    /// no acting player.
    pub fn plugin_data(level: &'a mut Level) -> Self {
        LentLevel {
            writes: LentWrites::PluginData,
            ..Self::of(level)
        }
    }

    /// The read-only view of it (what [`GameHooks::event`] gets).
    pub fn hook_world(&self) -> HookWorld<'_> {
        HookWorld {
            level: Some(self.level),
            entities: Some(&self.level.entities),
            player: self.player,
            attributes: self.attributes,
        }
    }
}

impl std::fmt::Debug for HookWorld<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookWorld")
            .field("level", &self.level.is_some())
            .field("entities", &self.entities.is_some())
            .field("player", &self.player.map(|(uuid, _)| uuid))
            .finish()
    }
}

/// A plugin event of a kind without its own hook method ([`EventKind`]).
/// The hook site fills what the kind documents; after [`GameHooks::event`] the fields hold the
/// handlers' changes (`cancelled`, `to`, `amount`, `value`, `extra`, `flags`, `item_out`,
/// `text_out`) and the site applies what the kind allows.
#[derive(Clone, Debug)]
pub struct Event {
    /// The kind.
    pub kind: EventKind,
    /// Cancelled.
    pub cancelled: bool,
    /// The entity the event is about (0 for none).
    pub entity: u128,
    /// Its type, e.g. `minecraft:zombie`.
    pub entity_type: String,
    /// A second entity (0 for none).
    pub other: u128,
    /// Its type.
    pub other_type: String,
    /// A third entity (0 for none).
    pub source: u128,
    /// The player behind it (0 for none).
    pub player: u128,
    /// A code of the kind.
    pub cause: u32,
    /// An identifier of the kind.
    pub key: String,
    /// A second block state of the kinds that take one in `key`, in place of its text there
    /// (no text to build and parse again on hot paths).
    pub key_state: Option<BlockState>,
    /// A block.
    pub pos: BlockPos,
    /// A block state.
    pub state: Option<BlockState>,
    /// Where from.
    pub from: Place,
    /// Where to.
    pub to: Place,
    /// An item or a list of items as SNBT ([`item_snbt`], [`items_snbt`]).
    pub item: String,
    /// A second item as SNBT.
    pub other_item: String,
    /// A text.
    pub text: String,
    /// A number.
    pub amount: f64,
    /// An integer.
    pub value: i64,
    /// A second integer.
    pub extra: i64,
    /// Flags.
    pub flags: u32,
    /// Out: the item SNBT a handler put in place of `item` ([`parse_item`], [`parse_items`]).
    pub item_out: Option<String>,
    /// Out: the text a handler put in place of `text`.
    pub text_out: Option<NewText>,
    /// A list of entities (UUIDs), for the kinds about many.
    pub entities: Vec<u128>,
}

impl Event {
    /// An event of `kind` with everything else empty.
    pub fn new(kind: EventKind) -> Event {
        Event {
            kind,
            cancelled: false,
            entity: 0,
            entity_type: String::new(),
            other: 0,
            other_type: String::new(),
            source: 0,
            player: 0,
            cause: 0,
            key: String::new(),
            key_state: None,
            pos: BlockPos::new(0, 0, 0),
            state: None,
            from: Place::default(),
            to: Place::default(),
            item: String::new(),
            other_item: String::new(),
            text: String::new(),
            amount: 0.0,
            value: 0,
            extra: 0,
            flags: 0,
            item_out: None,
            text_out: None,
            entities: Vec::new(),
        }
    }
}

/// An item stack as SNBT (`{id:"minecraft:stone",count:3}`; `{}` for none).
pub fn item_snbt(stack: &crate::item::ItemStack) -> String {
    if stack.is_empty() {
        return "{}".to_owned();
    }
    soulshale_nbt::snbt::to_string(&soulshale_nbt::Tag::Compound(
        soulshale_item::item_nbt::stack_to_nbt(stack),
    ))
}

/// Item stacks as an SNBT list.
pub fn items_snbt<'a>(stacks: impl IntoIterator<Item = &'a crate::item::ItemStack>) -> String {
    let list = stacks
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(|s| soulshale_nbt::Tag::Compound(soulshale_item::item_nbt::stack_to_nbt(s)))
        .collect();
    soulshale_nbt::snbt::to_string(&soulshale_nbt::Tag::List(soulshale_nbt::List(list)))
}

/// An item stack from SNBT (`{}` and unknown items: empty); `None` for bad SNBT.
pub fn parse_item(snbt: &str) -> Option<crate::item::ItemStack> {
    if snbt.trim().is_empty() {
        return Some(crate::item::ItemStack::EMPTY);
    }
    let c = soulshale_nbt::snbt::parse_compound(snbt).ok()?;
    if c.is_empty() {
        return Some(crate::item::ItemStack::EMPTY);
    }
    Some(soulshale_item::item_nbt::stack_from_nbt(&c))
}

/// Item stacks from an SNBT list (empty stacks dropped); `None` for bad SNBT.
pub fn parse_items(snbt: &str) -> Option<Vec<crate::item::ItemStack>> {
    if snbt.trim().is_empty() {
        return Some(Vec::new());
    }
    match soulshale_nbt::snbt::parse(snbt).ok()? {
        soulshale_nbt::Tag::List(list) => Some(
            list.0
                .iter()
                .filter_map(|t| match t {
                    soulshale_nbt::Tag::Compound(c) => {
                        Some(soulshale_item::item_nbt::stack_from_nbt(c))
                    }
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .collect(),
        ),
        _ => None,
    }
}

/// The most experience a handler may set (`value` of [`EventKind::EntityDrops`]
/// and [`EventKind::EntityBreed`]): a few hundred orbs at most.
pub const MAX_EXPERIENCE: i64 = 1_000_000;

/// The most stacks a handler may put in place of drops (`item_out`).
pub const MAX_DROPS: usize = 256;

/// The most an explosion's radius may become by a handler (`amount` of
/// [`EventKind::EntityExplode`]); Vanilla's fireballs reach 127.
pub const MAX_EXPLOSION_RADIUS: f64 = 128.0;

/// A handler's experience (`value`), clamped to `0..=`[`MAX_EXPERIENCE`].
pub fn experience_value(value: i64) -> i32 {
    i32::try_from(value.clamp(0, MAX_EXPERIENCE)).unwrap_or(0)
}

/// The drops a handler put in place of an event's (`item_out`, an SNBT list): `None` when
/// it changed nothing or sent bad SNBT, else at most [`MAX_DROPS`] stacks.
pub fn drops_out(event: &Event) -> Option<Vec<crate::item::ItemStack>> {
    let mut items = parse_items(event.item_out.as_deref()?)?;
    items.truncate(MAX_DROPS);
    Some(items)
}

/// The details of a fishing rod action ([`GameHooks::player_fish`]).
#[derive(Clone, Debug, Default)]
pub struct FishCatch {
    /// The bobber (0 before the cast).
    pub hook: u128,
    /// The entity hooked or the item caught (0 for none).
    pub caught: u128,
    /// The hand holding the rod (`hand`: 0 main, 1 off).
    pub hand: u32,
    /// The experience of a fish; changeable.
    pub experience: i32,
    /// The item caught.
    pub item: Option<crate::item::ItemStack>,
}

/// What a plugin goal sees of its mob.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GoalMob {
    /// The mob.
    pub mob: u128,
    /// Its position.
    pub pos: [f64; 3],
    /// Its yaw.
    pub yaw: f32,
    /// Its pitch.
    pub pitch: f32,
    /// Its health.
    pub health: f32,
    /// On the ground.
    pub on_ground: bool,
    /// Its navigation follows a path.
    pub navigating: bool,
    /// Its target (0 for none).
    pub target: u128,
    /// The target's position.
    pub target_pos: [f64; 3],
    /// The world's game time.
    pub game_time: i64,
}

/// What a plugin goal's tick makes its mob do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GoalAction {
    /// [`codes::goal_action`] bits.
    pub actions: u32,
    /// Where to walk.
    pub move_to: [f64; 3],
    /// Speed modifier.
    pub speed: f64,
    /// Where to look.
    pub look_at: [f64; 3],
    /// The new target (0 forgets it).
    pub target: u128,
}

/// A plugin goal of one mob, run by the mob's goal selector like a Vanilla goal. Each call
/// gets the mob's tick (`t.id` is the mob): a goal with a context lends it to the plugin.
pub trait PluginGoal: Send + Sync + std::fmt::Debug {
    /// Priority (lower runs first).
    fn priority(&self) -> i32;
    /// `Goal.Flag` bits it controls ([`codes::goal_flag`]).
    fn flags(&self) -> u32;
    /// It belongs to the target selector.
    fn is_target(&self) -> bool;
    /// Its key (Paper's `GoalKey`) as `namespace:path`.
    fn key(&self) -> &str;
    /// Whether it should start.
    fn can_use(&self, t: &mut crate::mob::Tick<'_, '_>, mob: &GoalMob) -> bool;
    /// Whether it should go on.
    fn can_continue(&self, t: &mut crate::mob::Tick<'_, '_>, mob: &GoalMob) -> bool;
    /// It starts.
    fn start(&self, t: &mut crate::mob::Tick<'_, '_>, mob: &GoalMob);
    /// It stops.
    fn stop(&self, t: &mut crate::mob::Tick<'_, '_>, mob: &GoalMob);
    /// One tick.
    fn tick(&self, t: &mut crate::mob::Tick<'_, '_>, mob: &GoalMob) -> GoalAction;
}

/// One `BLOCK_PHYSICS` event of a batch ([`GameHooks::physics_batch`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicsEntry {
    /// The block that reacts.
    pub pos: BlockPos,
    /// Its state.
    pub state: BlockState,
    /// Out: a plugin cancelled it (the block keeps its state).
    pub cancelled: bool,
}

/// Game events the server forwards to plugins.
pub trait GameHooks: Sync {
    /// Whether a plugin listens to an event kind of [`Event`]. With no plugin at all the
    /// level holds no hooks, so this is only asked when plugins are loaded.
    fn wants(&self, _kind: EventKind) -> bool {
        false
    }

    /// Fires an event of the generic kinds; the handlers' changes are written back.
    fn event(&self, _world: HookWorld<'_>, _event: &mut Event) {}

    /// Fires the `BLOCK_PHYSICS` events of one block change's neighbours (`entries`, in the
    /// order of their single events; `source` the state of the block that changed) in one
    /// call when the plugins take them as a batch, writing each outcome to its `cancelled`.
    /// `false` when they do not: nothing was fired, the caller fires the single events.
    fn physics_batch(
        &self,
        _world: HookWorld<'_>,
        _source: BlockState,
        _entries: &mut [PhysicsEntry],
    ) -> bool {
        false
    }

    /// [`Self::event`] of the player `player`'s own click: its inventory and open menu are
    /// lent to the handlers ([`LentMenu`]).
    fn event_lent(
        &self,
        world: HookWorld<'_>,
        event: &mut Event,
        _player: u128,
        _lent: &mut dyn LentMenu,
    ) {
        self.event(world, event);
    }

    /// [`Self::event`] with the level lent writable ([`LentLevel`]). The default lends it
    /// read-only, as [`Self::event`].
    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        self.event(lent.hook_world(), event);
    }

    /// How many changes plugins deferred on this thread so far (writes they could not make
    /// inside an event): a player's packet after which it changed ends the player's packets
    /// of the tick, so the next one sees the change.
    fn deferred_writes(&self) -> u64 {
        0
    }

    /// Fires `event` when a plugin listens to its kind: whether it goes on (not cancelled).
    fn cancellable(&self, world: HookWorld<'_>, mut event: Event) -> bool {
        if !self.wants(event.kind) {
            return true;
        }
        self.event(world, &mut event);
        !event.cancelled
    }

    /// An entity is about to take `amount` damage of `damage_type` (e.g. `minecraft:fall`)
    /// from `attacker` (the responsible entity) and `direct` (e.g. its projectile);
    /// `protection` is its enchantments' damage protection against it. Returns the damage to
    /// apply, or `None` to cancel it.
    #[allow(clippy::too_many_arguments, reason = "one parameter per field")]
    fn entity_damage(
        &self,
        _world: HookWorld<'_>,
        _entity: u128,
        _entity_type: &str,
        _damage_type: &str,
        amount: f32,
        _protection: f32,
        _attacker: Option<u128>,
        _direct: Option<u128>,
    ) -> Option<f32> {
        Some(amount)
    }

    /// A player is about to break the block `state` at `pos`. `false` cancels it.
    fn block_break(
        &self,
        _world: HookWorld<'_>,
        _player: u128,
        _pos: BlockPos,
        _state: BlockState,
    ) -> bool {
        true
    }

    /// A player is about to place `state` at `pos` as `placed` says. `false` cancels it.
    fn block_place(
        &self,
        _world: HookWorld<'_>,
        _player: u128,
        _pos: BlockPos,
        _state: BlockState,
        _placed: &BlockPlaced<'_>,
    ) -> bool {
        true
    }

    /// A player is about to throw or shoot a projectile of `projectile_type` (e.g.
    /// `minecraft:snowball`; Paper's `PlayerLaunchProjectileEvent`). `false` cancels it: the
    /// item stays.
    fn projectile_launch(
        &self,
        world: HookWorld<'_>,
        shooter: u128,
        projectile_type: &str,
    ) -> bool {
        self.cancellable(
            world,
            Event {
                entity: shooter,
                entity_type: "minecraft:player".to_owned(),
                key: projectile_type.to_owned(),
                ..Event::new(EventKind::PlayerLaunchProjectile)
            },
        )
    }

    /// `entity` is about to die of damage a totem of undying (`death_protection`) can save
    /// from (Paper's `EntityResurrectEvent`); `cancelled` (no totem in a hand) when nothing
    /// saves it unless a plugin allows it. `false` lets it die.
    fn entity_resurrect(
        &self,
        world: HookWorld<'_>,
        entity: u128,
        entity_type: &str,
        cancelled: bool,
    ) -> bool {
        if !self.wants(EventKind::EntityResurrect) {
            return !cancelled;
        }
        let mut event = Event {
            entity,
            entity_type: entity_type.to_owned(),
            cancelled,
            ..Event::new(EventKind::EntityResurrect)
        };
        self.event(world, &mut event);
        !event.cancelled
    }

    /// A fishing rod action of `player` (Paper's `PlayerFishEvent`): `state` is `fishing`
    /// (the cast), `caught_entity`, `caught_fish`, `in_ground` or `reel_in`. `false` cancels
    /// it: no cast, or the bobber stays without pulling or loot. `catch` tells the bobber, the
    /// catch, the hand and the experience of a fish (changeable).
    fn player_fish(
        &self,
        world: HookWorld<'_>,
        player: u128,
        state: &str,
        catch: &mut FishCatch,
    ) -> bool {
        use codes::fish_state;
        let cause = match state {
            "caught_entity" => fish_state::CAUGHT_ENTITY,
            "caught_fish" => fish_state::CAUGHT_FISH,
            "in_ground" => fish_state::IN_GROUND,
            "reel_in" => fish_state::REEL_IN,
            _ => fish_state::FISHING,
        };
        if !self.wants(EventKind::PlayerFish) {
            return true;
        }
        let mut ev = Event {
            entity: player,
            entity_type: "minecraft:player".to_owned(),
            cause,
            other: catch.hook,
            source: catch.caught,
            flags: catch.hand,
            value: i64::from(catch.experience),
            item: catch.item.as_ref().map(item_snbt).unwrap_or_default(),
            ..Event::new(EventKind::PlayerFish)
        };
        self.event(world, &mut ev);
        catch.experience = i32::try_from(ev.value.clamp(0, i64::from(i32::MAX))).unwrap_or(0);
        !ev.cancelled
    }

    /// `player` is about to dye the sheep `sheep` with the dye colour `color` (e.g. `lime`;
    /// Paper's `SheepDyeWoolEvent`). `false` cancels it: the dye stays.
    fn sheep_dye_wool(&self, world: HookWorld<'_>, sheep: u128, color: &str, player: u128) -> bool {
        self.cancellable(
            world,
            Event {
                entity: sheep,
                entity_type: "minecraft:sheep".to_owned(),
                player,
                key: color.to_owned(),
                ..Event::new(EventKind::SheepDyeWool)
            },
        )
    }

    /// `entity` of `from_type` is about to turn into `to_type` (e.g. `minecraft:pig` into
    /// `minecraft:zombified_piglin`) for `reason` (`lightning`; Paper's
    /// `EntityTransformEvent`). `false` cancels it: the entity stays what it is.
    fn entity_transform(
        &self,
        world: HookWorld<'_>,
        entity: u128,
        from_type: &str,
        to_type: &str,
        reason: &str,
    ) -> bool {
        use codes::transform_reason;
        let cause = match reason {
            "lightning" => transform_reason::LIGHTNING,
            _ => transform_reason::UNKNOWN,
        };
        self.cancellable(
            world,
            Event {
                entity,
                entity_type: from_type.to_owned(),
                key: to_type.to_owned(),
                cause,
                ..Event::new(EventKind::EntityTransform)
            },
        )
    }

    /// A player is about to fall asleep in the bed `state` whose head is at `pos`. `false`
    /// cancels it (the respawn point a bed sets is already set).
    fn bed_enter(&self, _player: u128, _pos: BlockPos, _state: BlockState) -> bool {
        true
    }

    /// A player left the bed `state` at `pos` (woke up, was woken or left it).
    fn bed_leave(&self, _player: u128, _pos: BlockPos, _state: BlockState) {}

    /// A bed or respawn anchor (`state` at `pos`) is about to become the player's respawn
    /// point. `false` cancels it.
    fn spawn_change(&self, _player: u128, _pos: BlockPos, _state: BlockState) -> bool {
        true
    }

    /// A player died of `damage_type`, caused by `killer` when known; hooks may change its
    /// death message and whether it keeps its inventory.
    fn player_death(
        &self,
        _world: HookWorld<'_>,
        _player: u128,
        _damage_type: &str,
        _killer: Option<u128>,
        _death: &mut Death,
    ) {
    }

    /// A mob of `entity_type` died of `damage_type`, caused by `killer` when known.
    fn entity_death(
        &self,
        _world: HookWorld<'_>,
        _entity: u128,
        _entity_type: &str,
        _damage_type: &str,
        _killer: Option<u128>,
    ) {
    }

    /// A player uses `item` in `hand` (0 main, 1 off) on a block (position, clicked face as
    /// `Direction` index, state, where the cursor is on it for a use) or in the air; `action` is one of [`codes::interact`]
    /// (left clicks on blocks and in the air, steps on pressure plates, tripwire and farmland
    /// too). `false` cancels it.
    fn player_interact(
        &self,
        _world: HookWorld<'_>,
        _player: u128,
        _action: u32,
        _hand: u32,
        _item: &crate::item::ItemStack,
        _block: Option<InteractBlock>,
    ) -> bool {
        true
    }

    /// [`Self::player_interact`] with the level lent writable ([`LentLevel`]). The default
    /// lends it read-only.
    fn player_interact_level(
        &self,
        lent: &mut LentLevel<'_>,
        player: u128,
        action: u32,
        hand: u32,
        item: &crate::item::ItemStack,
        block: Option<InteractBlock>,
    ) -> bool {
        self.player_interact(lent.hook_world(), player, action, hand, item, block)
    }

    /// A structure search is about to run (`STRUCTURES_LOCATE`, Paper's
    /// `StructuresLocateEvent`); the handlers' changes are written back. Sites go through
    /// [`crate::level::locate::search_with_event`].
    fn structures_locate(
        &self,
        _world: HookWorld<'_>,
        _locate: &mut crate::level::locate::StructuresLocate,
    ) {
    }
}

/// The block of [`GameHooks::player_interact`]: its position, the clicked face as `Direction`
/// index, its state and, for a use on it, where the cursor is on it (relative to its corner).
pub type InteractBlock = (BlockPos, u32, BlockState, Option<soulshale_base::Vec3>);

/// No hooks (tests, worlds without plugins).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoHooks;

impl GameHooks for NoHooks {}
