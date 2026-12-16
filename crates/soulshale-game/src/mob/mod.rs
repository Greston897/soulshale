//! Mobs and animals (`Mob`, `PathfinderMob`, `Monster`, `Animal`): their kind data, the
//! living entity tick in Vanilla's order (`Entity.baseTick`, `LivingEntity.aiStep`,
//! `Mob.serverAiStep`), movement physics, path finding, goals, combat and natural spawning.
//!
//! A mob tick works on the world's [`Entities`] taken out of the [`Level`] (the level stays
//! readable for blocks and light); what changes blocks (explosions, a sheep eating grass) is
//! queued as a [`WorldAction`] and applied by the world right after that mob's tick.

pub(crate) mod activation;
pub(crate) mod age_lock;
pub(crate) mod animal;
pub(crate) mod arrow_pickup;
pub(crate) mod attack;
pub(crate) mod boss;
pub(crate) mod brain;
pub(crate) mod combat;
pub(crate) mod common;
pub(crate) mod conversion;
pub(crate) mod entity_nbt;
pub(crate) mod equipment;
pub(crate) mod fam;
pub(crate) mod goals;
pub(crate) mod golem_build;
pub(crate) mod item_components;
pub(crate) mod kinds;
pub(crate) mod living;
pub(crate) mod missile;
pub(crate) mod movement;
pub(crate) mod nav;
pub(crate) mod nbt;
pub(crate) mod nearby;
pub(crate) mod path;
pub(crate) mod physics;
pub(crate) mod projectile;
pub(crate) mod randompos;
pub(crate) mod spawn;
pub(crate) mod structures;
pub(crate) mod supporting;
pub(crate) mod tame;
pub(crate) mod teleport;
pub(crate) mod variants;

use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_data::block::BlockState;
use soulshale_data::entity::{ATTRIBUTES, EntityTypeId};

use soulshale_world::entity::{EntityId, NetworkIds, NewEntity, Rotation};

use crate::entities::Entities;
use crate::level::Level;
use crate::survival::blocks::FluidContact;
use crate::survival::damage::DamageKind;
use crate::survival::player::Env;

pub use fam::Family;
pub use fam::undead::cubes::Archetypes as SulfurArchetypes;
pub use kinds::Kind;
pub use soulshale_world::entity::Dimensions;

mod tick_access;
mod world_action;

pub use activation::{
    Activation, ActivationSettings, Decision, Dynamic, WakeUp, age as activation_age,
};
pub use animal::{Interaction, can_use_slot, held, interact_on, item_picked_up};
pub use arrow_pickup::take as arrow_pickup_take;
pub use attack::{
    attack_strength_delay, attack_strength_scale, equipment as attack_equipment,
    facts as attack_facts, hit_block_effects, player_attack, with_attack_pose,
};
pub use boss::dragon::crystal::kill_crystal;
pub use boss::dragon::fight::{DragonFight, PluginAct, use_end_crystal};
pub use boss::dragon::{kill as dragon_kill, part_of, podium_origin};
pub use boss::guardian::{GuardianGoal, is_guardian, laser_ticks, set_laser_ticks};
pub use boss::special::{
    SpecialData, apply as special_apply, is_special_kind, tick as special_tick,
};
pub use boss::warden::disturb;
pub use boss::wither::{
    WitherGoal, bar_seed, check_spawn, is_wither_skull, plugin_bar, sweep_boss_bars,
};
pub use brain::behavior::swing as behavior_swing;
pub use brain::{MemValue, MemoryType, brain};
pub use combat::{
    attacker_name, blame_and_die, combat_tracker, custom_name_of, entity_source,
    hurt as combat_hurt, mob_attack, own_type_name_key, source_names,
};
pub use common::{CommonGoal, target_anger_on_load, tell_neutral_mobs_player_died};
pub use entity_nbt::{
    get_float as nbt_get_float, get_int as nbt_get_int, last_hurt_by_mob_uuid, load_base,
    motion as nbt_motion, rotation as nbt_rotation, save_full as nbt_save_full, vec3 as nbt_vec3,
};
pub use equipment::tracking_update;
pub use fam::brainy::armadillo::{is_scared as armadillo_is_scared, roll_out, roll_up};
pub use fam::brainy::piglin::anger_nearby_piglins;
pub use fam::brainy::sniffer::{
    calculate_dig_position, can_dig_here, explore as sniffer_explore, explored_positions,
    transition_to,
};
pub use fam::brainy::{state as brainy_state, state_mut as brainy_state_mut};
pub use fam::classic::{creeper, creeper_mut, enderman};
pub use fam::companion::llama::leave_caravan;
pub use fam::companion::panda::{PandaState, is_scared as panda_is_scared};
pub use fam::companion::{st as companion_st, st_mut as companion_st_mut};
pub use fam::illager::patrol::{PatrolInput, PatrolSpawner, patrol_spawner_tick};
pub use fam::illager::witch::drink as witch_drink;
pub use fam::illager::{is_raider, st as illager_st, st_mut as illager_st_mut};
pub use fam::mount::allay::{allay, duplicate_allay, force_dancing, set_jukebox_playing};
pub use fam::mount::copper_golem::{GolemState, Weather, golem, golem_mut};
pub use fam::mount::creaking::{
    activate as creaking_activate, creaking, deactivate as creaking_deactivate,
};
pub use fam::mount::wind::explode_now;
pub use fam::plugin_state;
pub use fam::shear::{ready as shear_ready, shear};
pub use fam::undead::cubes::{
    can_explode, ignite as cubes_ignite, set_sulfur_fuse, sulfur_fuse, swallow as cubes_swallow,
};
pub use fam::undead::phantom::{PhantomSpawner, phantom_spawner_tick};
pub use fam::undead::set_baby;
pub use fam::undead::skeletons::powder_snow_ticks;
pub use fam::village::conversions::zombify as conversions_zombify;
pub use fam::village::merchant::{
    OpenTradeError, offers_of, open_for_plugin, restock as merchant_restock, set_offers_in_level,
    set_unhappy, update_demand, update_trades,
};
pub use fam::village::state as village_state;
pub use fam::village::trader::spawner::{
    TraderData, TraderInput, TraderSpawner, tick as spawner_tick,
};
pub use fam::village::villager::{
    start_sleeping, stop_sleeping, vs as villager_vs, vs_mut as villager_vs_mut,
};
pub use fam::wildlife::bee::enter_hive;
pub use fam::wildlife::ender_pearl::{
    DIMENSION_TAG, TICKET_RADIUS, TICKET_TICKS, arrived as ender_pearl_arrived,
    land as ender_pearl_land, land_after, spawn_saved, take_owned,
};
pub use fam::wildlife::eye_of_ender::signal_to;
pub use fam::wildlife::fish::max_school_size;
pub use fam::wildlife::{st as wildlife_st, st_mut as wildlife_st_mut};
pub use fam::{FamGoal, SpawnContext, SpawnReason, perform_ranged_attack};
pub use goals::plugin as plugin_goals;
pub use goals::{Goal, MeleeKind, Slot};
pub use item_components::entity_component;
pub use kinds::{
    FarmClimate, experience_reward, explode_creeper, finalize_spawn, max_head_x_rot,
    mob_dimensions, teleport_randomly, teleport_towards,
};
pub use living::sun_burn::is_sun_burn_tick;
pub use living::{
    check_despawn_idle, despawns_in_peaceful, fluid_currents, player_ai_step_end, player_touch_area,
};
pub use missile::{
    MissileData, MissileKind, apply as missile_apply, is_missile_kind, resolve_owner,
    tick as missile_tick,
};
pub use movement::{MoveGoal, RemoveSounds};
pub use nav::{create_path_to, move_to_pos};
pub use nbt::{
    apply_arrow, apply_boat, apply_minecart, apply_mob, apply_orb, component_tag, load_mob,
    tag_component, uuid_of,
};
pub use path::{Path, PathType};
pub use physics::{
    Blocks, Collider, block_boxes, border_boxes, clip, collide, collision_offset,
    contains_any_liquid, fluid_shape_height, moved_shape, no_collision, shape_offset,
};
pub use projectile::plugin_hit::{plugin_can_hit, plugin_hit, splash_now};
pub use projectile::{
    StuckArrows, aabb_clip, is_arrow_kind, run_projectile_spawned, skeleton_shoot, tick_arrow,
    try_pickup,
};
pub use spawn::{
    BiomeSpawns, CatSpawner, Category, SpawnEntry, SpawnInput, SpawnLimits, SpawnTable, Spawner,
    StructureOverride, allowed_in_peaceful, cat_spawner_tick, due_categories, install_table,
    spawn_for_chunk_generation, summon_seeded, tick as spawn_tick, tick_tiled,
};
pub use structures::{StructureIndex, chunk_structures};
pub use tame::{
    bind_player_mobs, drop_leash, knot_interact, leash_holder, new_knot, set_leashed_to,
    tick_leashes,
};
pub use variants::Variants;
pub use world_action::*;

/// The attribute values a mob uses (`AttributeMap` with the base values and the spawn
/// modifiers folded in).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attrs {
    pub max_health: f64,
    pub movement_speed: f64,
    pub flying_speed: f64,
    pub follow_range: f64,
    pub attack_damage: f64,
    pub attack_knockback: f64,
    pub armor: f64,
    pub armor_toughness: f64,
    pub knockback_resistance: f64,
    pub step_height: f64,
    pub jump_strength: f64,
    pub gravity: f64,
    pub safe_fall_distance: f64,
    pub fall_damage_multiplier: f64,
    pub water_movement_efficiency: f64,
    pub movement_efficiency: f64,
    pub friction_modifier: f64,
    pub air_drag_modifier: f64,
    pub explosion_knockback_resistance: f64,
}

impl Attrs {
    /// The default attribute values of an entity type.
    pub fn of(kind: EntityTypeId) -> Attrs {
        let value = |name: &str| type_attribute(kind, name);
        Attrs {
            max_health: value("minecraft:max_health"),
            movement_speed: value("minecraft:movement_speed"),
            flying_speed: value("minecraft:flying_speed"),
            follow_range: value("minecraft:follow_range"),
            attack_damage: value("minecraft:attack_damage"),
            attack_knockback: value("minecraft:attack_knockback"),
            armor: value("minecraft:armor"),
            armor_toughness: value("minecraft:armor_toughness"),
            knockback_resistance: value("minecraft:knockback_resistance"),
            step_height: value("minecraft:step_height"),
            jump_strength: value("minecraft:jump_strength"),
            gravity: value("minecraft:gravity"),
            safe_fall_distance: value("minecraft:safe_fall_distance"),
            fall_damage_multiplier: value("minecraft:fall_damage_multiplier"),
            water_movement_efficiency: value("minecraft:water_movement_efficiency"),
            movement_efficiency: value("minecraft:movement_efficiency"),
            friction_modifier: value("minecraft:friction_modifier"),
            air_drag_modifier: value("minecraft:air_drag_modifier"),
            explosion_knockback_resistance: value("minecraft:explosion_knockback_resistance"),
        }
    }
}

/// The default value of the attribute `name` for the entity type `kind` (its
/// `createAttributes`, else the attribute's default; 0 for an unknown attribute).
pub fn type_attribute(kind: EntityTypeId, name: &str) -> f64 {
    let Some(id) = ATTRIBUTES.iter().position(|a| a.name == name) else {
        return 0.0;
    };
    kind.info()
        .attributes
        .iter()
        .find(|(a, _)| usize::from(*a) == id)
        .map_or(ATTRIBUTES[id].default, |&(_, v)| v)
}

/// `getAttributeValue(TEMPT_RANGE)` of a mob of `kind` (10, happy ghasts 16, sulfur cubes 8),
/// read from the type data once.
pub fn tempt_range(kind: EntityTypeId) -> f64 {
    static RANGES: std::sync::OnceLock<Box<[f64]>> = std::sync::OnceLock::new();
    let ranges = RANGES.get_or_init(|| {
        (0..soulshale_data::entity::ENTITY_TYPES.len())
            .map(|i| {
                let id = EntityTypeId(u16::try_from(i).unwrap_or(u16::MAX));
                type_attribute(id, "minecraft:tempt_range")
            })
            .collect()
    });
    ranges.get(usize::from(kind.0)).copied().unwrap_or(10.0)
}

/// The `SimpleContainer` of a mob that has one (`InventoryCarrier`), as `getSlot(300 + i)`
/// reaches it: villagers and wandering traders (8 slots), pillagers (5), allays (1).
pub fn inventory(m: &MobData) -> Option<&[crate::item::ItemStack]> {
    static EMPTY: [crate::item::ItemStack; 5] = [const { crate::item::ItemStack::EMPTY }; 5];
    match m.kind {
        Kind::Villager | Kind::WanderingTrader => {
            Some(&fam::village::state(m).merchant.inventory[..])
        }
        Kind::Allay => match fam::mount::state(m) {
            fam::mount::State::Allay(a) => Some(std::slice::from_ref(&a.inventory)),
            _ => Some(&EMPTY[..1]),
        },
        Kind::Pillager => Some(
            fam::illager::st(m)
                .inventory
                .as_deref()
                .map_or(&EMPTY[..], |i| &i[..]),
        ),
        _ => None,
    }
}

/// [`inventory`], mutably.
pub fn inventory_mut(m: &mut MobData) -> Option<&mut [crate::item::ItemStack]> {
    match m.kind {
        Kind::Villager | Kind::WanderingTrader => {
            Some(&mut fam::village::state_mut(m).merchant.inventory[..])
        }
        Kind::Allay => Some(std::slice::from_mut(
            &mut fam::mount::allay::allay_mut(m).inventory,
        )),
        Kind::Pillager => Some(
            &mut fam::illager::st_mut(m)
                .inventory
                .get_or_insert_with(Default::default)[..],
        ),
        _ => None,
    }
}

/// `getAttributeValue(TEMPT_RANGE)` of `m`: the type's value with the mob's own base value and
/// modifiers (`/attribute`, NBT).
pub fn mob_tempt_range(m: &MobData) -> f64 {
    let base = tempt_range(m.kind.type_id());
    m.effects
        .attribute(crate::effect::attribute::Attribute::TEMPT_RANGE, base)
}

/// The kind data of a mob (`Dense<MobData>`).
///
/// This is the record every mob carries: what every living mob ticks, plus the layers several
/// families share (breeding, taming, steering, anger, equipment). State that only one kind or
/// one family has lives in [`MobData::ext`] (a family's state, [`fam::classic`] for the kinds
/// without a family) or [`MobData::boss`], never here: a new kind adds its fields there, and
/// the test `mob_data_size` keeps this record from growing unnoticed.
#[derive(Clone, Debug)]
pub struct MobData {
    pub kind: Kind,
    /// The yaw `LivingEntity`'s constructor drew; a mob only placed with `snapTo` keeps it as
    /// its head yaw.
    pub constructor_y_rot: f32,
    /// The entity's own random (`Entity.random`).
    pub random: LegacyRandom,
    pub attrs: Attrs,
    pub health: f32,
    pub tick_count: i32,
    pub hurt_time: i32,
    /// `damageCooldownTime`.
    pub damage_cooldown: i32,
    /// `Entity.invulnerableTime`: ticks of full invulnerability (`isTemporarilyInvulnerable`).
    pub invulnerable_time: i32,
    pub last_hurt: f32,
    pub death_time: i32,
    pub dead: bool,
    /// Removed during its own tick (`isRemoved`); the world despawns it after the tick.
    pub removed: bool,
    /// Removed by `checkDespawn` (Bukkit's removal cause `DESPAWN`).
    pub despawned: bool,
    /// Removed by `kill` without dying (an armor stand): Bukkit's removal cause `DEATH`.
    pub killed: bool,
    pub no_action_time: i32,
    pub fall_distance: f64,
    pub fire_ticks: i32,
    pub(crate) extinguish_sound_cooldown: u8,
    pub air: i32,
    /// `getTicksFrozen` (`DATA_TICKS_FROZEN`).
    pub ticks_frozen: i32,
    /// `isInPowderSnow` (set by powder snow this tick) and `wasInPowderSnow`.
    pub in_powder_snow: bool,
    pub was_in_powder_snow: bool,
    pub y_body_rot: f32,
    pub speed: f32,
    pub xxa: f32,
    pub yya: f32,
    pub zza: f32,
    pub jumping: bool,
    pub no_jump_delay: i32,
    pub horizontal_collision: bool,
    pub vertical_collision: bool,
    /// `mainSupportingBlockPos` and `onGroundNoBlocks` (`Entity.checkSupportingBlock`).
    pub supporting: Option<BlockPos>,
    pub ground_no_blocks: bool,
    pub fluids: FluidContact,
    pub stuck_speed: Vec3,
    /// The last damage and the game time it was taken (`lastDamageSource`, `lastDamageStamp`).
    pub last_damage: Option<(DamageKind, i64)>,
    /// The causing entity of the last damage (`lastDamageSource.getEntity()`).
    pub last_damage_cause: Option<EntityId>,
    pub last_hurt_by_player: Option<EntityId>,
    pub last_hurt_by_player_time: i32,
    pub last_hurt_by_mob: Option<EntityId>,
    pub last_hurt_by_mob_time: i32,
    pub last_hurt_mob: Option<EntityId>,
    pub persistent: bool,
    pub no_ai: bool,
    pub silent: bool,
    /// The location based enchantment effects (`activeLocationDependentEnchantments`), once
    /// its equipment had any.
    pub location: Option<Box<crate::enchant::location::LocationState>>,
    pub ambient_sound_time: i32,
    pub target: Option<EntityId>,
    pub aggressive: bool,
    pub goals: goals::GoalSelector,
    pub targets: goals::GoalSelector,
    pub nav: nav::Navigation,
    pub move_ctl: nav::MoveControl,
    pub look: nav::LookControl,
    pub jump: bool,
    pub body: nav::BodyRotation,
    /// `Sensing`: line of sight results of this tick.
    pub seen: Vec<EntityId>,
    pub unseen: Vec<EntityId>,
    /// `AgeableMob.age`: negative for babies.
    pub age: i32,
    pub in_love: i32,
    pub baby: bool,
    /// `AgeableMob.AGE_LOCKED` (golden dandelion) and `ageLockParticleTimer`.
    pub age_locked: bool,
    pub age_lock_timer: u8,
    /// Ticks the mob draws its bow (`useItemRemaining` counted up), `-1` when not using it.
    pub using_item: i32,
    /// `Entity.lastKnownPosition` (`None` before the first tick).
    pub last_known_pos: Option<Vec3>,
    /// `Entity.lastKnownSpeed`: the movement between the starts of the last two ticks.
    pub known_speed: Vec3,
    /// `recentKineticEnemies`: the entities a kinetic weapon in use hit, with the game time.
    pub stabbed: Vec<(EntityId, i64)>,
    pub sheared: bool,
    pub climbing: bool,
    /// The path a melee goal computed in `canUse` for its `start`.
    pub goal_path: Option<path::Path>,
    /// Index into the `minecraft:*_variant` registry (pigs, cows, chickens); 0 = default.
    pub variant: i32,
    /// Index into the `minecraft:{pig,cow,chicken}_sound_variant` registry (`classic` by
    /// default, see [`kinds::classic_sound_variant`]).
    pub sound_variant: u8,
    pub xp_reward: i32,
    /// The last block position (`lastPos`).
    pub last_pos: BlockPos,
    /// `activeEffects` with their attribute modifiers.
    pub effects: crate::effect::ActiveEffects,
    /// `getAbsorptionAmount`.
    pub absorption: f32,
    /// The attribute values without effect modifiers while modifiers are active; `attrs`
    /// holds the modified values then.
    pub base_attrs: Option<Box<Attrs>>,
    /// `ItemBasedSteering`: boosting, the ticks boosted and the boost length
    /// (`DATA_BOOST_TIME`).
    pub boosting: bool,
    pub boost_time: i32,
    pub boost_total: i32,
    /// `getCustomName`, encoded as the `custom_name` component (network NBT).
    pub custom_name: Option<Box<[u8]>>,
    /// `TamableAnimal`: the owner's UUID, tame, ordered to sit, sitting pose.
    pub owner: Option<u128>,
    pub tame: bool,
    pub order_to_sit: bool,
    pub in_sitting_pose: bool,
    /// `loveCause`: the player who fed it.
    pub love_cause: Option<u128>,
    /// `forcedAge` and `forcedAgeTimer` (babies fed to grow).
    pub forced_age: i32,
    pub forced_age_timer: i32,
    /// A leash read from NBT, attached once its holder is there.
    pub pending_leash: Option<LeashRef>,
    /// The equipment slots and their drop chances.
    pub equipment: equipment::Equipment,
    /// `canPickUpLoot`.
    pub can_pick_up_loot: bool,
    /// `isLeftHanded`.
    pub left_handed: bool,
    /// The amount of the `random_spawn_bonus` follow range modifier `Mob.finalizeSpawn` added
    /// (folded into `attrs.follow_range`; 0 without one), for the saved `attributes`.
    pub spawn_bonus: f64,
    /// `PathfinderMob.restrictTo`: the home position and radius (`-1` = none).
    pub restrict_center: BlockPos,
    pub restrict_radius: i32,
    /// The brain of brain AI mobs (`Brain`), `None` for goal AI mobs.
    pub brain: Option<Box<brain::Brain>>,
    /// The state of a family kind.
    pub ext: fam::Ext,
    /// `Zombie.canBreakDoors` (and the other door breakers).
    pub can_break_doors: bool,
    /// `NeutralMob`: the game time the anger ends (`-1` = none) and whom it is angry at.
    pub anger_end: i64,
    pub anger_target: Option<u128>,
    /// `discardFriction` (long jumps of brain mobs).
    pub discard_friction: bool,
    /// `moveDist` and `nextStep`: when the next step makes a vibration.
    pub move_dist: f32,
    pub next_step: f32,
    /// `flyDist` and `nextFlap` (chickens and parrots flap when the flight passes it).
    pub fly_dist: f32,
    pub next_flap: f32,
    /// `crystalSoundIntensity` and `lastCrystalSoundPlayTick` (the amethyst chime of steps).
    pub crystal_intensity: f32,
    pub last_crystal_tick: i32,
    /// The state of bosses and the other kinds with their own machinery.
    pub boss: boss::Ext,
    /// The last world tick the mob counts as active for `performance.activation-range` (in
    /// range of a player, immune or woken up; see [`activation`]). Not saved.
    pub active_until: u64,
    /// `Entity.boardingCooldown`: ticks before the mob can get on a vehicle by itself again
    /// (60 after it got off). Not saved.
    pub boarding_cooldown: i32,
    /// `FollowOwnerGoal` runs: its `start` set the water path cost to 0 (`stop` restores it).
    pub follow_water_free: bool,
}

/// What holds a leash in entity NBT (`leash`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeashRef {
    Entity(u128),
    Knot(BlockPos),
}

/// `LivingEntity`'s constructor yaw: `random.nextFloat() * 360.0F` (26.4; radians before).
const CONSTRUCTOR_YAW_SCALE: f32 = 360.0;

/// The yaw (and head yaw) `LivingEntity`'s constructor gives a mob created with `seed`: a
/// mob placed with `snapTo(pos, yRot, xRot)` keeps it as its head yaw.
pub fn constructor_y_rot(seed: i64) -> f32 {
    LegacyRandom::new(seed).next_float() * CONSTRUCTOR_YAW_SCALE
}

impl MobData {
    /// A fresh mob of `kind` (`EntityType.create` without `finalizeSpawn`).
    pub fn new(kind: Kind, seed: i64) -> MobData {
        let attrs = Attrs::of(kind.type_id());
        #[allow(clippy::cast_possible_truncation, reason = "Java's primitive cast")]
        let health = attrs.max_health as f32;
        let mut mob = MobData {
            kind,
            constructor_y_rot: 0.0,
            random: LegacyRandom::new(seed),
            attrs,
            health,
            tick_count: 0,
            hurt_time: 0,
            damage_cooldown: 0,
            invulnerable_time: 0,
            last_hurt: 0.0,
            death_time: 0,
            dead: false,
            removed: false,
            despawned: false,
            killed: false,
            no_action_time: 0,
            fall_distance: 0.0,
            fire_ticks: 0,
            extinguish_sound_cooldown: 0,
            air: 300,
            ticks_frozen: 0,
            in_powder_snow: false,
            was_in_powder_snow: false,
            y_body_rot: 0.0,
            speed: 0.0,
            xxa: 0.0,
            yya: 0.0,
            zza: 0.0,
            jumping: false,
            no_jump_delay: 0,
            horizontal_collision: false,
            vertical_collision: false,
            supporting: None,
            ground_no_blocks: false,
            fluids: FluidContact::default(),
            stuck_speed: Vec3::ZERO,
            last_damage: None,
            last_damage_cause: None,
            last_hurt_by_player: None,
            last_hurt_by_player_time: 0,
            last_hurt_by_mob: None,
            last_hurt_by_mob_time: 0,
            last_hurt_mob: None,
            persistent: false,
            no_ai: false,
            silent: false,
            location: None,
            ambient_sound_time: 0,
            target: None,
            aggressive: false,
            goals: goals::GoalSelector::default(),
            targets: goals::GoalSelector::default(),
            nav: nav::Navigation::new(attrs.follow_range),
            move_ctl: nav::MoveControl::default(),
            look: nav::LookControl::default(),
            jump: false,
            body: nav::BodyRotation::default(),
            seen: Vec::new(),
            unseen: Vec::new(),
            age: 0,
            in_love: 0,
            baby: false,
            age_locked: false,
            age_lock_timer: 0,
            using_item: -1,
            last_known_pos: None,
            known_speed: Vec3::ZERO,
            stabbed: Vec::new(),
            sheared: false,
            climbing: false,
            goal_path: None,
            // Chickens, cows and pigs start as the temperate variant (registry index 1).
            variant: i32::from(matches!(kind, Kind::Chicken | Kind::Cow | Kind::Pig)),
            sound_variant: kinds::classic_sound_variant(kind),
            xp_reward: 0,
            effects: crate::effect::ActiveEffects::default(),
            absorption: 0.0,
            base_attrs: None,
            last_pos: BlockPos::new(i32::MIN, i32::MIN, i32::MIN),
            boosting: false,
            boost_time: 0,
            boost_total: 0,
            custom_name: None,
            owner: None,
            tame: false,
            order_to_sit: false,
            in_sitting_pose: false,
            love_cause: None,
            forced_age: 0,
            forced_age_timer: 0,
            pending_leash: None,
            equipment: equipment::Equipment::default(),
            can_pick_up_loot: false,
            left_handed: false,
            spawn_bonus: 0.0,
            restrict_center: BlockPos::new(0, 0, 0),
            restrict_radius: -1,
            brain: None,
            ext: fam::classic::new_ext(kind).unwrap_or_default(),
            can_break_doors: false,
            anger_end: -1,
            anger_target: None,
            discard_friction: false,
            move_dist: 0.0,
            next_step: 1.0,
            fly_dist: 0.0,
            next_flap: 1.0,
            crystal_intensity: 0.0,
            last_crystal_tick: 0,
            boss: boss::new_ext(kind),
            active_until: 0,
            boarding_cooldown: 0,
            follow_water_free: false,
        };
        // `Mob.ambientSoundTime` starts at 0; only playing a sound resets it to `-interval`.
        // `LivingEntity`'s constructor turns the entity to a random yaw (`setYRot(random.nextFloat()
        // * 360)`); spawning sets the real rotation afterwards, but the draw stays, and the
        // cubes' move control keeps a direction from it.
        let y_rot = mob.random.next_float() * CONSTRUCTOR_YAW_SCALE;
        mob.constructor_y_rot = y_rot;
        // The draws of field initializers (`eggTime`, `idleAnimationTimeout`).
        match kind {
            Kind::Chicken => {
                let egg_time = mob.random.next_int_bounded(6000) + 6000;
                fam::classic::chicken_mut(&mut mob).egg_time = egg_time;
            }
            Kind::Rabbit => {
                let _ = mob.random.next_int_bounded(40);
            }
            // `Guardian`: `clientSideTailAnimation = random.nextFloat()`.
            Kind::Guardian | Kind::ElderGuardian => {
                let _ = mob.random.next_float();
            }
            _ => {}
        }
        kinds::register_goals(&mut mob);
        // The `FloatGoal` constructor: `getNavigation().setCanFloat(true)`.
        if mob
            .goals
            .slots
            .iter()
            .any(|s| matches!(s.goal, goals::Goal::Float))
        {
            mob.nav.can_float = true;
        }
        fam::undead::cubes::construct_move_yaw(&mut mob, y_rot);
        mob
    }

    /// `getMaxHealth`.
    pub fn max_health(&self) -> f32 {
        #[allow(clippy::cast_possible_truncation, reason = "Java's primitive cast")]
        let m = self.attrs.max_health as f32;
        m
    }

    /// `isDeadOrDying`.
    pub fn is_dead_or_dying(&self) -> bool {
        self.health <= 0.0
    }

    /// `hasRestriction`.
    pub fn has_restriction(&self) -> bool {
        self.restrict_radius != -1
    }

    /// `isWithinRestriction(pos)`.
    pub fn is_within_restriction(&self, pos: BlockPos) -> bool {
        if self.restrict_radius == -1 {
            return true;
        }
        let r = f64::from(self.restrict_radius);
        self.restrict_center.dist_sqr(pos) < r * r
    }

    /// `isWithinHome(Vec3)`: measured from the center of the home block.
    pub fn is_within_restriction_at(&self, p: Vec3) -> bool {
        if self.restrict_radius == -1 {
            return true;
        }
        let c = self.restrict_center;
        let dx = f64::from(c.x) + 0.5 - p.x;
        let dy = f64::from(c.y) + 0.5 - p.y;
        let dz = f64::from(c.z) + 0.5 - p.z;
        dx * dx + dy * dy + dz * dz < f64::from(self.restrict_radius * self.restrict_radius)
    }

    /// `getSoundSource`: the kind's, but `HOSTILE` for the killer bunny (`Rabbit`).
    pub fn sound_source(&self) -> soulshale_protocol::packets::play::clientbound::SoundSource {
        if self.kind == Kind::Rabbit && self.variant == fam::companion::rabbit::EVIL {
            return soulshale_protocol::packets::play::clientbound::SoundSource::Hostile;
        }
        self.kind.sound_source()
    }

    /// `isAlive`.
    pub fn is_alive(&self) -> bool {
        !self.removed && self.health > 0.0
    }

    /// `isOnFire` on the server: burning ticks left.
    pub fn is_on_fire(&self) -> bool {
        self.fire_ticks > 0
    }

    /// `getLastDamageSource`: forgotten 40 ticks after the hit.
    pub fn last_damage_source(&self, game_time: i64) -> Option<DamageKind> {
        self.last_damage
            .filter(|&(_, at)| game_time - at <= 40)
            .map(|(k, _)| k)
    }
}

/// The parts of the time of day and the weather mobs react to, for one world tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Environment {
    /// `Level.getSkyDarken()`.
    pub sky_darken: i32,
    /// `EnvironmentAttributes.MONSTERS_BURN`.
    pub monsters_burn: bool,
    /// `isThundering`.
    pub thundering: bool,
    /// `isRaining`.
    pub raining: bool,
    /// The dimension has sky light.
    pub has_sky_light: bool,
    /// `DimensionType.hasFixedTime`.
    pub has_fixed_time: bool,
    /// `monster_spawn_block_light_limit` of the dimension type.
    pub monster_block_light_limit: i32,
    /// `monster_spawn_light_level` of the dimension type as an inclusive range.
    pub monster_light_test: (i32, i32),
    /// `DimensionType.ambientLight`.
    pub ambient_light: f32,
    /// `DimensionType.hasCeiling`.
    pub has_ceiling: bool,
    /// `EnvironmentAttributes.SURFACE_SLIME_SPAWN_CHANCE` (the moon's brightness / 2 in the
    /// overworld).
    pub surface_slime_chance: f32,
    /// The world seed (slime chunks).
    pub world_seed: i64,
    /// The days of the overworld clock (`Timelines.OVERWORLD_DAY` period count).
    pub day_count: i64,
    /// `getSeaLevel`.
    pub sea_level: i32,
    /// The time of the overworld day (ticks into the `minecraft:overworld` clock's day): the
    /// universal timelines (the villager schedules) follow it in every dimension.
    pub day_time: i64,
    /// `EnvironmentAttributes.BEES_STAY_IN_HIVE`.
    pub bees_stay_in_hive: bool,
    /// `EnvironmentAttributes.CREAKING_ACTIVE`.
    pub creaking_active: bool,
    /// `EnvironmentAttributes.TURTLE_EGG_HATCH_CHANCE`.
    pub turtle_egg_hatch_chance: f32,
    /// `EnvironmentAttributes.CAT_WAKING_UP_GIFT_CHANCE`.
    pub cat_waking_up_gift_chance: f32,
    /// `EnvironmentAttributes.SUN_ANGLE` in degrees (the `day` timeline in the overworld, 0
    /// elsewhere).
    pub sun_angle: f32,
    /// `EnvironmentAttributes.EYEBLOSSOM_OPEN`: `None` where no timeline sets it (eyeblossoms
    /// keep their state).
    pub eyeblossom_open: Option<bool>,
    /// `EnvironmentAttributes.NETHER_PORTAL_SPAWNS_PIGLINS` (the overworld's dimension type).
    pub nether_portal_spawns_piglins: bool,
    /// `EnvironmentAttributes.CAN_PILLAGER_PATROL_SPAWN` (false in the `early_game`).
    pub can_pillager_patrol_spawn: bool,
    /// The attributes a biome changes ([`soulshale_gamedata::environment::EnvironmentAttributes::positional`]):
    /// the others have the dimension values above at every position.
    pub positional_attributes: u64,
    /// The attributes a biome, a timeline or the weather changes: the others have the
    /// dimension type's constant value everywhere.
    pub varying_attributes: u64,
}

impl Default for Environment {
    fn default() -> Self {
        Environment {
            sky_darken: 0,
            monsters_burn: true,
            thundering: false,
            raining: false,
            has_sky_light: true,
            has_fixed_time: false,
            monster_block_light_limit: 0,
            monster_light_test: (0, 7),
            ambient_light: 0.0,
            has_ceiling: false,
            surface_slime_chance: 0.0,
            day_count: 0,
            world_seed: 0,
            sea_level: 63,
            day_time: 6000,
            bees_stay_in_hive: false,
            creaking_active: false,
            turtle_egg_hatch_chance: 0.002,
            cat_waking_up_gift_chance: 0.0,
            sun_angle: 0.0,
            eyeblossom_open: None,
            nether_portal_spawns_piglins: false,
            can_pillager_patrol_spawn: true,
            positional_attributes: 0,
            varying_attributes: 0,
        }
    }
}

/// `Level.getSeaLevel`: the sea level of the level's generator (63 without one).
pub fn sea_level(level: &crate::level::Level) -> i32 {
    level.climate().map_or(63, |c| c.sea_level)
}

impl Environment {
    /// `updateSkyBrightness` and this tick's dimension values (`getDimensionValue`) of the
    /// attributes the simulation reads, from the installed attribute layers at `inputs`
    /// (unchanged without data): sky darkness, the day timeline's flags and chances, the
    /// weather, and which attributes a biome changes.
    pub fn set_attributes(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        inputs: &crate::level::attributes::LevelEnvironment,
    ) {
        use soulshale_gamedata::environment::attr;
        let (raining, thundering) = inputs.weather.map_or((false, false), |(rain, thunder)| {
            (f64::from(rain) > 0.2, f64::from(thunder) > 0.9)
        });
        self.raining = raining;
        self.thundering = thundering;
        let Some(data) = game_data else {
            return;
        };
        let a = &data.environment;
        inputs.with_sample(None, |at| {
            // `(int)(15.0F - getDimensionValue(SKY_LIGHT_LEVEL))`.
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Java's float to int cast of a value in 0..=15"
            )]
            let sky_darken = (15.0 - a.float_value(attr::SKY_LIGHT_LEVEL, at)) as i32;
            self.sky_darken = sky_darken;
            self.monsters_burn = a.bool_value(attr::MONSTERS_BURN, at);
            self.bees_stay_in_hive = a.bool_value(attr::BEES_STAY_IN_HIVE, at);
            self.creaking_active = a.bool_value(attr::CREAKING_ACTIVE, at);
            self.eyeblossom_open = a.tri_state_value(attr::EYEBLOSSOM_OPEN, at);
            self.nether_portal_spawns_piglins = a.bool_value(attr::NETHER_PORTAL_SPAWNS_PIGLIN, at);
            self.can_pillager_patrol_spawn = a.bool_value(attr::CAN_PILLAGER_PATROL_SPAWN, at);
            self.turtle_egg_hatch_chance = a.float_value(attr::TURTLE_EGG_HATCH_CHANCE, at);
            self.cat_waking_up_gift_chance = a.float_value(attr::CAT_WAKING_UP_GIFT_CHANCE, at);
            self.sun_angle = a.float_value(attr::SUN_ANGLE, at);
            self.surface_slime_chance = a.float_value(attr::SURFACE_SLIME_SPAWN_CHANCE, at);
            self.positional_attributes = a.positional();
            self.varying_attributes = a.positional() | a.time_based();
        });
    }

    /// `Level.isBrightOutside`: never in a dimension with a fixed time.
    pub fn is_bright_outside(&self) -> bool {
        !self.has_fixed_time && self.sky_darken < 4
    }

    /// `Level.isDarkOutside`: false with a fixed time like `isBrightOutside`.
    pub fn is_dark_outside(&self) -> bool {
        !self.has_fixed_time && self.sky_darken >= 4
    }
}

/// Performance knobs of the entity tick (rules of `performance.*`). The default is Vanilla.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MobSettings {
    /// Path finding nodes all mobs of a world may visit per tick; `0` = unlimited (Vanilla).
    pub path_nodes_per_tick: u32,
    /// Path searches run in the parallel path phase after the entities' tick
    /// ([`nav::PathQueue`]); off by default (Vanilla).
    pub parallel_pathfinding: bool,
    /// The activation range (`performance.activation-range.*`); off by default (Vanilla).
    pub activation: activation::ActivationSettings,
    /// Entities a mob pushes per tick; `None` = all (Vanilla).
    pub max_entity_collisions: Option<u32>,
    /// Ticks an arrow stays stuck in a block (Vanilla 1200).
    pub arrow_despawn_ticks: i32,
    /// Distance to the nearest player beyond which a mob despawns at once; `None` = its
    /// category's (Vanilla).
    pub hard_despawn_range: Option<f64>,
    /// Distance to the nearest player beyond which an idle mob may despawn (Vanilla 32).
    pub soft_despawn_range: f64,
    /// Primed TNT ticked per world tick; `None` = all (Vanilla).
    pub max_tnt_per_tick: Option<u32>,
    /// Factor on the scan interval of brain sensors (Vanilla 1).
    pub sensor_interval_scale: u8,
    /// Ticks between the checks whether a villager is trapped and skips its AI; `None` = off
    /// (Vanilla).
    pub villager_lobotomy: Option<u16>,
}

impl Default for MobSettings {
    fn default() -> Self {
        MobSettings {
            path_nodes_per_tick: 0,
            parallel_pathfinding: false,
            activation: activation::ActivationSettings::default(),
            max_entity_collisions: None,
            arrow_despawn_ticks: 1200,
            hard_despawn_range: None,
            soft_despawn_range: 32.0,
            max_tnt_per_tick: None,
            sensor_interval_scale: 1,
            villager_lobotomy: None,
        }
    }
}

/// The mob state of a world besides the entities: search buffers, queued world changes and
/// this tick's environment.
#[derive(Debug, Default)]
pub struct MobContext {
    /// The places of a hurt player's entity store and data while its hurt lends the world
    /// to the plugins' events ([`crate::survival::player::lend_player`]), kept between hurts.
    pub lend_spares: Option<crate::survival::player::LendSpares>,
    /// This tick's team collision rules (`pushEntities`); `None` while no team has one.
    pub team_push: Option<crate::scoreboard::TeamPush>,
    pub finder: path::PathFinder,
    /// The path searches queued for the parallel path phase.
    pub paths: nav::PathQueue,
    pub boxes: Vec<Aabb>,
    /// The shapes of `Entity.collide`, reused between moves.
    pub colliders: Vec<physics::Collider>,
    /// `movementThisTick` of the mob that ticks: the moves of `Entity.move`, for the blocks
    /// on their way (`applyEffectsFromBlocks`).
    pub movements: Vec<crate::survival::inside::Movement>,
    pub actions: Vec<WorldAction>,
    /// Mobs whose first `aiStep` created their movement speed instance: the tracking sends it.
    pub speed_instances: Vec<EntityId>,
    pub env: Environment,
    pub settings: MobSettings,
    /// Path nodes left this tick (`u64::MAX` = unlimited).
    pub path_budget: u64,
    pub ids: Vec<EntityId>,
    /// The world has at least one player.
    pub has_players: bool,
    /// Entities to remove after the tick (`discard` of other entities).
    pub discarded: Vec<EntityId>,
    /// Why entities of `discarded` go, where it is not `DISCARD` (`remove_cause`, as plugins
    /// see it).
    pub discard_causes: soulshale_base::hash::FxHashMap<EntityId, u32>,
    /// The boss bars of entities (the wither's), by entity; see
    /// [`boss::wither::sweep_boss_bars`].
    pub boss_bars: soulshale_base::hash::FxHashMap<EntityId, crate::boss_bar::BossBar>,
    /// The End fight as the dragon and the crystals see it; `None` outside the End.
    pub dragon_fight: Option<boss::dragon::FightView>,
    /// What the dragon and the crystals report to the fight, handled after each tick.
    pub dragon_events: Vec<boss::dragon::DragonEvent>,
    /// Menus players opened at entities (chest boats, container minecarts), opened once the
    /// entities are back in the level.
    pub menus: Vec<crate::menu::container::MenuRequest>,
    /// End gateways that took an entity this tick: they start their cooldown after the
    /// entities' tick ([`crate::block::portal::trigger_gateway_cooldown`]).
    pub gateways: Vec<BlockPos>,
    /// What the entities' tick asks of the world: chunk tickets, gateway exits to load, ender
    /// pearl owners to bring over.
    pub travel: Vec<crate::portal::TravelRequest>,
    /// The ticking mob skips its goal and target selectors and its brain this tick (dynamic
    /// activation, [`activation::Decision::Throttled`]).
    pub ai_throttled: bool,
    /// The range of `Sensor`'s targeting conditions: static in Vanilla, set to the follow
    /// range of the last mob whose sensor ticked (`updateTargetingConditionRanges`), so a
    /// brain tests visibility with that mob's range until its own sensors tick. Kept per
    /// world: Vanilla also carries it from one dimension's tick into the next. `None` = 16.
    pub sensor_range: Option<f64>,
}

impl MobContext {
    /// Despawns the entities the tick discarded.
    pub fn despawn_removed(&mut self, ents: &mut crate::entities::Entities) {
        for d in std::mem::take(&mut self.discarded) {
            let cause = self
                .discard_causes
                .remove(&d)
                .unwrap_or(crate::gameplay_actions::remove_cause::DISCARD);
            ents.despawn_for(d, cause);
        }
    }

    /// `ServerLevel.sendParticles(particle, x, y, z, count, xDist, yDist, zDist, speed)`.
    pub fn send_particles(
        &mut self,
        particle: crate::level::particles::Particle,
        pos: Vec3,
        count: i32,
        dist: Vec3,
        speed: f64,
    ) {
        let packet = crate::level::particles::packet(particle, pos, count, dist, speed);
        self.actions.push(WorldAction::Particles(Box::new(packet)));
    }

    /// Resets the per-tick state.
    pub fn begin_tick(&mut self, env: Environment, settings: MobSettings, has_players: bool) {
        self.env = env;
        self.settings = settings;
        self.has_players = has_players;
        self.path_budget = if settings.path_nodes_per_tick == 0 {
            u64::MAX
        } else {
            let base = u64::from(settings.path_nodes_per_tick);
            base + self.paths.take_carry().min(base)
        };
    }
}

/// `Mth.DEG_TO_RAD` (`(float) (Math.PI / 180.0)`): Vanilla turns float degrees into radians
/// with a float multiplication before `Mth.sin`/`Mth.cos`.
pub const DEG_TO_RAD: f32 = 0.017_453_292;

/// `Entity.calculateViewVector(xRot, yRot)` with Vanilla's table sine.
pub fn view_vector(x_rot: f32, y_rot: f32) -> Vec3 {
    use soulshale_base::math::{cos, sin};
    let f = x_rot * DEG_TO_RAD;
    let f1 = -y_rot * DEG_TO_RAD;
    let (f2, f3) = (cos(f64::from(f1)), sin(f64::from(f1)));
    let (f4, f5) = (cos(f64::from(f)), sin(f64::from(f)));
    Vec3::new(f64::from(f3 * f4), f64::from(-f5), f64::from(f2 * f4))
}

/// `getViewYRot(1.0F)`: a mob looks along its head (`LivingEntity.yHeadRot`); a player
/// along its body, which `Player.aiStep` copies into its head, and any other entity too.
pub fn view_y_rot(ents: &Entities, id: EntityId, rot: Rotation) -> f32 {
    if ents.mob(id).is_some() {
        rot.y_head_rot
    } else {
        rot.y_rot
    }
}

/// `-((float) Mth.atan2(x, z)) * Mth.RAD_TO_DEG`: the yaw of a direction as the flying mobs
/// compute it, a float product.
pub fn direction_yaw(x: f64, z: f64) -> f32 {
    #[allow(clippy::cast_possible_truncation, reason = "Java's primitive cast")]
    let a = soulshale_base::math::atan2(x, z) as f32;
    -a * (180.0 / std::f32::consts::PI)
}

/// `Mth.atan2(y, x) * Mth.RAD_TO_DEG` (the float `57.295776F` widened to double), as every
/// Vanilla entity rotation computes it.
pub fn atan2_deg(y: f64, x: f64) -> f64 {
    soulshale_base::math::atan2(y, x) * f64::from(57.295_776_f32)
}

fn fluid_ids(names: [&str; 2]) -> [u16; 2] {
    names.map(|n| soulshale_data::registry::FLUID.id(n).unwrap_or(u16::MAX))
}

/// Whether a block holds water (`FluidTags.WATER`).
pub fn is_water(state: BlockState) -> bool {
    static IDS: std::sync::OnceLock<[u16; 2]> = std::sync::OnceLock::new();
    let f = state.fluid_state();
    !f.is_empty()
        && IDS
            .get_or_init(|| fluid_ids(["minecraft:water", "minecraft:flowing_water"]))
            .contains(&f.info().fluid)
}

/// Whether a block holds lava (`FluidTags.LAVA`).
pub fn is_lava(state: BlockState) -> bool {
    static IDS: std::sync::OnceLock<[u16; 2]> = std::sync::OnceLock::new();
    let f = state.fluid_state();
    !f.is_empty()
        && IDS
            .get_or_init(|| fluid_ids(["minecraft:lava", "minecraft:flowing_lava"]))
            .contains(&f.info().fluid)
}

/// `getEyeHeight` of a mob: the type's eye height, scaled for babies; a sleeper's is that of
/// `SLEEPING_DIMENSIONS` (not scaled).
pub fn eye_height(mob: &MobData) -> f64 {
    if mob.kind == Kind::Villager && fam::village::villager::is_sleeping(mob) {
        return f64::from(0.2_f32);
    }
    let eye = unscaled_eye_height(mob);
    // The `minecraft:scale` attribute scales the eye height with the dimensions.
    let scale = crate::effect::attribute_map::scale_of(&mob.effects.modifiers);
    if scale == 1.0 {
        return eye;
    }
    #[allow(clippy::cast_possible_truncation, reason = "Java's primitive cast")]
    f64::from(eye as f32 * scale as f32)
}

fn unscaled_eye_height(mob: &MobData) -> f64 {
    if let Some(eye) = fam::mount::camel::eye_height(mob) {
        return f64::from(eye);
    }
    if mob.baby
        && let Some((_, _, eye)) = kinds::baby_dimensions(mob.kind)
    {
        return f64::from(eye);
    }
    let info = mob.kind.type_id().info();
    let scale = fam::size_scale(mob).unwrap_or(if mob.baby { 0.5 } else { 1.0 });
    f64::from(info.eye_height * scale)
}

/// Adds a mob to the entities (`addFreshEntity` without `finalizeSpawn`).
pub fn spawn(
    entities: &mut Entities,
    network_ids: &NetworkIds,
    uuid: u128,
    pos: Vec3,
    rot: Rotation,
    mut mob: MobData,
) -> EntityId {
    fam::created(&mut mob, entities.game_time, entities.day_time);
    // The dragon's eight parts take the ids after its own.
    let network_id = if mob.kind == Kind::EnderDragon {
        network_ids.next_block(9)
    } else {
        network_ids.next()
    };
    let mut new = NewEntity::new(mob.kind.type_id(), network_id, uuid, pos);
    new.rot = rot;
    let dims = kinds::mob_dimensions(&mob);
    let decor = mob.kind.family() == Family::Decor;
    let id = entities.spawn_mob(new, mob);
    if let Some(mut e) = entities.store.get_mut(id)
        && e.as_ref().dims() != dims
    {
        e.set_dims(dims);
    }
    if decor {
        crate::decoration::stand::after_spawn(entities, id);
    }
    id
}

/// What one mob tick works on.
pub struct Tick<'a, 'e> {
    pub level: &'a Level,
    pub ents: &'a mut Entities,
    pub env: &'a mut Env<'e>,
    pub cx: &'a mut MobContext,
    pub id: EntityId,
}

impl std::fmt::Debug for Tick<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tick")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// `Mob.getControllingPassenger` for mob riders: the first passenger of a mob with AI when it
/// is a mob that can control vehicles (not in `#non_controlling_rider`). Player controllers
/// (saddled horses, pigs, striders) are not mobs and never steer through the AI.
pub fn controlling_mob_passenger(
    data: Option<&soulshale_gamedata::GameData>,
    ents: &Entities,
    vehicle: EntityId,
) -> Option<EntityId> {
    let &first = ents.passengers_of(vehicle).first()?;
    if ents.mob(vehicle)?.no_ai {
        return None;
    }
    let rider = ents.mob(first)?;
    let passive = crate::tags::entity_known(
        data,
        rider.kind.type_id(),
        soulshale_data::tags::entity_type::NON_CONTROLLING_RIDER,
    )
    .unwrap_or(matches!(
        rider.kind,
        Kind::Slime | Kind::MagmaCube | Kind::SulfurCube
    ));
    (!passive).then_some(first)
}

/// `hasControllingPassenger`: a player steers `vehicle` or a mob rider does.
pub fn has_controlling_passenger(
    data: Option<&soulshale_gamedata::GameData>,
    ents: &Entities,
    vehicle: EntityId,
) -> bool {
    ents.passengers_of(vehicle)
        .first()
        .is_some_and(|&p| crate::riding::controls(ents, p, vehicle))
        || controlling_mob_passenger(data, ents, vehicle).is_some()
}

/// `getControlledVehicle() instanceof Mob`: the mob vehicle `id` steers.
pub fn controlled_mob_vehicle(
    data: Option<&soulshale_gamedata::GameData>,
    ents: &Entities,
    id: EntityId,
) -> Option<EntityId> {
    let vehicle = ents.vehicle_of(id)?;
    (controlling_mob_passenger(data, ents, vehicle) == Some(id)).then_some(vehicle)
}

/// `getRootVehicle`: the lowest vehicle under `id`, or `id` itself.
pub fn root_vehicle(ents: &Entities, id: EntityId) -> EntityId {
    let mut root = id;
    while let Some(v) = ents.vehicle_of(root) {
        root = v;
    }
    root
}

/// The end of the [`controlled_mob_vehicle`] chain from `id` (`getNavigation` recurses).
pub fn nav_owner(
    data: Option<&soulshale_gamedata::GameData>,
    ents: &Entities,
    id: EntityId,
) -> EntityId {
    let mut owner = id;
    while let Some(v) = controlled_mob_vehicle(data, ents, owner) {
        if v == id {
            break;
        }
        owner = v;
    }
    owner
}

/// Another living entity as a mob sees it.
#[derive(Clone, Copy, Debug)]
pub struct Other {
    pub pos: Vec3,
    pub eye_y: f64,
    pub aabb: Aabb,
    /// `getBbHeight()`.
    pub height: f32,
    pub is_player: bool,
}

/// `getMaxLocalRawBrightness(pos)` with the sky darkened by the time of day and the weather.
pub fn max_local_raw_brightness(level: &Level, env: &Environment, pos: BlockPos) -> i32 {
    let (sky, block) = level.light(pos);
    (sky - env.sky_darken).max(block)
}

/// `LevelReader.getLightLevelDependentMagicValue(pos)`.
pub fn light_magic_value(level: &Level, env: &Environment, pos: BlockPos) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "Java's primitive cast")]
    let v = max_local_raw_brightness(level, env, pos) as f32 / 15.0;
    let curved = v / (4.0 - 3.0 * v);
    env.ambient_light + (1.0 - env.ambient_light) * curved
}

/// `canSeeSky(pos)`: the sky light at `pos` is at full strength (it passes glass and leaves,
/// unlike the motion blocking heightmap).
pub fn can_see_sky(level: &Level, pos: BlockPos) -> bool {
    level.light(pos).0 >= 15
}

/// One mob tick (`ServerLevel.tickNonPassenger`: `tickCount++`, then `Mob.tick`), with the
/// despawn check before it. `level.entities` is empty during the call; the entities are in `ents`.
pub fn tick(
    level: &Level,
    ents: &mut Entities,
    env: &mut Env<'_>,
    cx: &mut MobContext,
    id: EntityId,
) {
    let mut t = Tick {
        level,
        ents,
        env,
        cx,
        id,
    };
    if !t.exists() {
        return;
    }
    living::check_despawn(&mut t);
    if t.mob_ref().removed || crate::plugin_state::entity::frozen_stand(&mut t) {
        return;
    }
    nav::take_moved_path(&mut t);
    // `commonTick`.
    let m = t.mob();
    if m.invulnerable_time > 0 {
        m.invulnerable_time -= 1;
    }
    m.tick_count += 1;
    // `Entity.rideTick` of a passenger: no motion of its own before the tick, and
    // `LivingEntity.rideTick` resets the fall distance after it.
    let passenger = t.ents.vehicle_of(id).is_some();
    if passenger {
        t.set_velocity(Vec3::ZERO);
    }
    living::tick(&mut t);
    if passenger && t.exists() && t.ents.vehicle_of(id).is_some() {
        t.mob().fall_distance = 0.0;
        // `AbstractSkeleton.rideTick`: a skeleton steering a `PathfinderMob` turns its body
        // with it.
        let kind = t.mob_ref().kind;
        let skeleton = kind == Kind::Skeleton || fam::undead::skeletons::is_skeleton(kind);
        if skeleton
            && let Some(body) = controlled_mob_vehicle(t.level.game_data(), t.ents, id)
                .and_then(|v| t.ents.mob(v))
                .filter(|v| is_pathfinder_mob(v.kind))
                .map(|v| v.y_body_rot)
        {
            t.mob().y_body_rot = body;
        }
    }
}

/// Whether mobs of `kind` are `PathfinderMob`s (every mob but the ghast, the slimes and
/// cubes, the phantom, the bat and the ender dragon).
pub fn is_pathfinder_mob(kind: Kind) -> bool {
    !matches!(
        kind,
        Kind::Ghast
            | Kind::Slime
            | Kind::MagmaCube
            | Kind::SulfurCube
            | Kind::Phantom
            | Kind::Bat
            | Kind::EnderDragon
    )
}

/// The tick of an inactive mob that thinks (`performance.activation-range`, the goal
/// selector throttle): [`activation::age`], then the goal and target selectors choose and tick
/// their goals. Navigation and movement wait for the mob's next full tick. Mobs with a brain
/// only age.
pub fn think(
    level: &Level,
    ents: &mut Entities,
    env: &mut Env<'_>,
    cx: &mut MobContext,
    id: EntityId,
) {
    let mut t = Tick {
        level,
        ents,
        env,
        cx,
        id,
    };
    if !t.exists() || t.mob_ref().removed {
        return;
    }
    activation::age(t.mob());
    let m = t.mob();
    if m.no_ai || m.brain.is_some() || !m.is_alive() {
        return;
    }
    m.seen.clear();
    m.unseen.clear();
    goals::tick_selector(&mut t, goals::Which::Targets);
    if !t.exists() || t.mob_ref().removed {
        return;
    }
    goals::tick_selector(&mut t, goals::Which::Goals);
}

#[cfg(test)]
mod size_tests {
    /// The record every mob carries must not grow unnoticed: state of one kind or family goes
    /// into `MobData::ext` (see [`super::MobData`]). Raise the limit only for state every mob
    /// needs.
    #[test]
    fn mob_data_size() {
        let size = std::mem::size_of::<super::MobData>();
        assert!(
            size <= LIMIT,
            "MobData grew to {size} bytes (limit {LIMIT})"
        );
    }

    const LIMIT: usize = 1856;
}

#[cfg(feature = "embedding")]
pub use spawn::retire;
