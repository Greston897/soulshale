//! The survival state of a player and its logic: `LivingEntity`/`Player`/`ServerPlayer`'s
//! damage, death, regeneration, air, fire, fall damage, exhaustion and experience.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use crate::hook_events::Combuster;
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, Vec3};
use soulshale_config::GameMode;
use soulshale_nbt::{Compound, Tag};
use soulshale_protocol::SharedPacket;
use soulshale_protocol::packets::play::clientbound::{
    DamageEvent, EntityEvent, PlayerCombatKill, SetExperience, SetHealth, SoundSource,
};
use soulshale_protocol::text::Component;
use soulshale_world::entity::{EntityFlags, EntityId, EntityMut, Pose};

use super::blocks::{self, BlockAccess, BlockFacts, FluidContact, Landing};
use super::combat::{self, CombatEntry, CombatTracker, FallLocation, SourceNames};
use super::damage::{DamageKind, DamageSource, DamageTypes, tag};
use super::food::{FoodAction, FoodData, exhaustion};
use super::rules::{Difficulty, GameRules, Rule};
use super::{Effect, play_sound};
use crate::item::EquipmentSlot;
use crate::player::PlayerData;
use crate::scoreboard::CriteriaKind;
use crate::stats::custom;

use crate::advancements::tracking::reset_fall_distance;

/// `Math.round(damage * 10.0F)` of the damage statistics, for damage above 0 and below
/// `Float.MAX_VALUE / 10`.
pub fn damage_stat(damage: f32) -> Option<i32> {
    (damage > 0.0 && damage < 3.402_823_5e37).then(|| (damage * 10.0).round() as i32)
}

/// `Attributes.MAX_HEALTH` of players.
pub const MAX_HEALTH: f32 = 20.0;
/// `Entity.TOTAL_AIR_SUPPLY`.
pub const MAX_AIR: i32 = 300;
/// `Player.getFireImmuneTicks`.
const FIRE_IMMUNE_TICKS: i32 = 20;
/// The player data key of [`Survival::keep_inventory_override`] (not Vanilla's: Vanilla has no
/// such choice, and it ignores the key).
const KEEP_INVENTORY_TAG: &str = "soulshale:keep_inventory";
/// `Attributes.SAFE_FALL_DISTANCE`.
const SAFE_FALL_DISTANCE: f64 = 3.0;
/// `getEyeHeight()` of the player in `pose` with its `minecraft:scale`.
fn player_eye(pose: Pose, player: &PlayerData) -> f64 {
    let scale = crate::effect::attribute_map::scale_of(&player.survival.effects.modifiers);
    crate::player::eye_height(pose, scale)
}

/// Entity event ids (`EntityEvent`).
mod ahead;
pub use ahead::{AheadWorld, PlayerAhead};
mod air;
pub mod client_travel;
mod defaults;
mod freeze;
use client_travel::{handle_on_climbable, server_step, travel_motion};
pub(crate) use freeze::freeze_for_ticks;
use freeze::{player_can_freeze, tick_freezing};
mod lend;
pub(crate) use lend::event_world_if;
pub use lend::{
    LendSpares, PlayerLend, event_world, forget_last_hurt_by_mob, lend_player, regain, with_player,
};
use lend::{apply_item_damage, exhaust_now, fire_stats, item_damage, lend_world};
mod body;
use body::exhaustion_events;
use body::hurt_armor;
use body::update_swimming;
mod direct_death;
use direct_death::player_sound;
mod enchanted;
use enchanted::{immune_to_damage, protection, protection_preview};
mod hurt;
mod kept;
mod totem;
pub mod velocity;
use hurt::{HurtStage, HurtTail, is_invulnerable_to};
pub use hurt::{PlayerHurt, hurt, hurt_with, kill_credit, wants_attackers};
mod death;
use death::{DeathDrops, DeathStart, combat_packets, die_drops, die_end, die_start};
mod tick;
pub use tick::{
    TickResult, base_tick_after_portal, do_tick_ai, do_tick_base, do_tick_end, start_swing,
    tick_entity,
};
mod surroundings;
pub use surroundings::thunder_hit;
use surroundings::{apply_block_effects, enter_portals, update_fluids};
mod moves;
pub(crate) use moves::passenger_fall;
pub use moves::{apply_moves, shelf_mushroom_bounce};
use moves::{emits_movement, movement_emission};
mod travel;
pub use travel::lift_player;
use travel::{
    MoveBlocks, check_supporting, knockback_resistance, player_gravity,
    pos_below_affecting_movement, simulate_travel,
};

pub mod entity_event {
    pub const DEATH: i8 = 3;
    pub const POOF: i8 = 60;
    pub const DROWN_PARTICLES: i8 = 67;
    pub const HONEY_SLIDE: i8 = 54;
}

/// A player's `Abilities`: the flags its game mode sets (`GameType.updatePlayerAbilities`)
/// and the speeds only plugins change. `flying` lives in [`Survival::flying`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Abilities {
    pub invulnerable: bool,
    pub mayfly: bool,
    pub instabuild: bool,
    /// `mayBuild`.
    pub may_build: bool,
    /// `flyingSpeed`.
    pub flying_speed: f32,
    /// `walkingSpeed`.
    pub walking_speed: f32,
}

impl Default for Abilities {
    fn default() -> Self {
        Abilities {
            invulnerable: false,
            mayfly: false,
            instabuild: false,
            may_build: true,
            flying_speed: 0.05,
            walking_speed: 0.1,
        }
    }
}

impl Abilities {
    /// The default abilities of a game mode.
    pub fn of(mode: GameMode) -> Abilities {
        let mut a = Abilities::default();
        a.update_for(mode);
        a
    }

    /// `GameType.updatePlayerAbilities` without the flying state: the flags of `mode`, the
    /// speeds stay.
    pub fn update_for(&mut self, mode: GameMode) {
        let (invulnerable, mayfly, instabuild) = match mode {
            GameMode::Creative => (true, true, true),
            GameMode::Spectator => (true, true, false),
            GameMode::Survival | GameMode::Adventure => (false, false, false),
        };
        self.invulnerable = invulnerable;
        self.mayfly = mayfly;
        self.instabuild = instabuild;
        // `isBlockPlacingRestricted`.
        self.may_build = matches!(mode, GameMode::Survival | GameMode::Creative);
    }

    /// `Abilities.Packed.CODEC` over `out` (the saved compound keeps its unknown keys).
    pub fn save(&self, flying: bool, mut out: Compound) -> Compound {
        out.insert("invulnerable", Tag::Byte(i8::from(self.invulnerable)));
        out.insert("flying", Tag::Byte(i8::from(flying)));
        out.insert("mayfly", Tag::Byte(i8::from(self.mayfly)));
        out.insert("instabuild", Tag::Byte(i8::from(self.instabuild)));
        out.insert("mayBuild", Tag::Byte(i8::from(self.may_build)));
        out.insert("flySpeed", Tag::Float(self.flying_speed));
        out.insert("walkSpeed", Tag::Float(self.walking_speed));
        out
    }

    /// `Abilities.apply` of a saved `abilities` compound, with the flying state.
    pub fn load(tag: &Compound) -> (Abilities, bool) {
        let d = Abilities::default();
        let speed = |key: &str, default: f32| match tag.get(key) {
            Some(Tag::Float(v)) => *v,
            _ => default,
        };
        (
            Abilities {
                invulnerable: tag.get_bool_or("invulnerable", d.invulnerable),
                mayfly: tag.get_bool_or("mayfly", d.mayfly),
                instabuild: tag.get_bool_or("instabuild", d.instabuild),
                may_build: tag.get_bool_or("mayBuild", d.may_build),
                flying_speed: speed("flySpeed", d.flying_speed),
                walking_speed: speed("walkSpeed", d.walking_speed),
            },
            tag.get_bool_or("flying", false),
        )
    }
}

/// A player's own time (CraftBukkit's `timeOffset` and `relativeTime`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerTime {
    /// Added to the world's time, or to the start of its day when not relative.
    pub offset: i64,
    /// Runs on with the world's time.
    pub relative: bool,
}

impl PlayerTime {
    /// `getPlayerTime` over the ticks of the world's default clock: a fixed time counts from
    /// the start of the day (`clock - clock % 24000`, Java's remainder, so a negative clock
    /// rounds toward zero). The 24000 is the plugin API's fixed day, not the clock's timeline
    /// period (`ServerPlayer.getPlayerTime` of the plugin servers does the same).
    pub fn ticks(self, clock: i64) -> i64 {
        if self.relative {
            clock.wrapping_add(self.offset)
        } else {
            clock
                .wrapping_sub(clock.wrapping_rem(24_000))
                .wrapping_add(self.offset)
        }
    }

    /// `packet` with this time on the world's default clock `clock`: a fixed time stands still.
    pub fn apply(
        self,
        packet: &soulshale_protocol::packets::play::clientbound::SetTime,
        clock: Option<usize>,
    ) -> soulshale_protocol::packets::play::clientbound::SetTime {
        let mut out = packet.clone();
        for c in &mut out.clocks {
            if usize::try_from(c.clock).ok() == clock {
                c.total_ticks = self.ticks(c.total_ticks);
                if !self.relative {
                    c.rate = 0.0;
                }
            }
        }
        out
    }
}

/// Experience (`experienceLevel`, `experienceProgress`, `totalExperience`, `enchantmentSeed`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Experience {
    pub level: i32,
    pub progress: f32,
    pub total: i32,
    pub seed: i32,
    /// `lastSentExp = -1`: the client must get `set_experience` on the next sync even when
    /// the total did not change (level costs keep the total). Not saved.
    pub resend: bool,
}

impl Experience {
    /// `getXpNeededForNextLevel`.
    pub fn needed_for_next_level(&self) -> i32 {
        if self.level >= 30 {
            112 + (self.level - 30) * 9
        } else if self.level >= 15 {
            37 + (self.level - 15) * 5
        } else {
            7 + self.level * 2
        }
    }

    /// `giveExperienceLevels` (without the level-up sound).
    pub fn give_levels(&mut self, amount: i32) {
        if amount != 0 {
            self.resend = true;
        }
        self.level = self.level.saturating_add(amount);
        if self.level < 0 {
            self.level = 0;
            self.progress = 0.0;
            self.total = 0;
        }
    }

    /// `giveExperiencePoints`.
    pub fn give_points(&mut self, points: i32) {
        self.give_points_with(points, &mut |_| {});
    }

    /// `giveExperiencePoints` calling `level_up` with the new level of every level gained.
    pub fn give_points_with(&mut self, points: i32, level_up: &mut dyn FnMut(i32)) {
        if points != 0 {
            self.resend = true;
        }
        self.progress += points as f32 / self.needed_for_next_level() as f32;
        self.total = self.total.saturating_add(points).max(0);
        while self.progress < 0.0 {
            let remaining = self.progress * self.needed_for_next_level() as f32;
            if self.level > 0 {
                self.give_levels(-1);
                self.progress = 1.0 + remaining / self.needed_for_next_level() as f32;
            } else {
                self.give_levels(-1);
                self.progress = 0.0;
            }
        }
        while self.progress >= 1.0 {
            self.progress = (self.progress - 1.0) * self.needed_for_next_level() as f32;
            self.give_levels(1);
            level_up(self.level);
            self.progress /= self.needed_for_next_level() as f32;
        }
    }

    /// `onEnchantmentPerformed`: takes `cost` levels and sets the new enchantment seed.
    pub fn enchantment_performed(&mut self, cost: i32, seed: i32) {
        self.level = self.level.saturating_sub(cost);
        if self.level < 0 {
            self.level = 0;
            self.progress = 0.0;
            self.total = 0;
        }
        self.seed = seed;
        self.resend = true;
    }
}

/// The values last sent to the client (`lastSentHealth`, …).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sent {
    health: f32,
    food: i32,
    saturation_zero: bool,
    exp: i32,
    /// The active effects were sent (after joining or respawning).
    effects: bool,
}

impl Default for Sent {
    fn default() -> Self {
        Sent {
            health: -1.0e8,
            food: -99_999_999,
            saturation_zero: false,
            exp: -99_999_999,
            effects: false,
        }
    }
}

/// The survival state of a player.
#[derive(Clone, Debug, PartialEq)]
pub struct Survival {
    /// `DATA_HEALTH_ID`.
    pub health: f32,
    /// `DATA_PLAYER_ABSORPTION_ID`.
    pub absorption: f32,
    pub food: FoodData,
    /// `DATA_AIR_SUPPLY_ID`.
    pub air: i32,
    /// Paper's `maxAirTicks` a plugin set (`Bukkit.MaxAirSupply`), `None`: [`MAX_AIR`].
    pub max_air: Option<i32>,
    /// `remainingFireTicks`.
    pub fire_ticks: i32,
    pub(crate) extinguish_sound_cooldown: u8,
    pub fall_distance: f64,
    pub hurt_time: i32,
    /// `DATA_ARROW_COUNT_ID`, `removeArrowTime`.
    pub arrows: crate::mob::projectile::StuckArrows,
    /// `damageCooldownTime`.
    pub damage_cooldown: i32,
    /// `lastHurt`.
    pub last_hurt: f32,
    /// `invulnerableDuration` (20; plugins may change it, not saved).
    pub max_damage_cooldown: i32,
    pub death_time: i32,
    /// `isRemoved()`: `tickDeath` removed the dead player (once, until it respawns).
    pub removed: bool,
    /// The block boxes of the pose fit test (`updatePlayerPose`), kept between ticks.
    pub pose_scratch: Vec<soulshale_base::Aabb>,
    /// `skipDropExperience` (`wasExperienceConsumed`): a sculk catalyst took the experience
    /// reward (an armor stand the player broke next to one); the player drops no orbs and
    /// feeds no catalyst until it respawns.
    pub experience_consumed: bool,
    pub xp: Experience,
    /// `DATA_SCORE_ID`.
    pub score: i32,
    /// Paper's origin (`Paper.Origin`): where the player first joined while plugins were
    /// loaded; kept through respawns.
    pub origin: Option<Vec3>,
    /// `LastDeathLocation`: dimension and block position.
    pub last_death: Option<(String, BlockPos)>,
    /// `respawn` (`ServerPlayer.RespawnConfig`): where the player respawns.
    pub respawn: Option<RespawnConfig>,
    /// `SLEEPING_POS_ID`: the bed the player sleeps in.
    pub sleeping_pos: Option<BlockPos>,
    /// `sleepCounter` (`SleepTimer`): ticks asleep up to 100, then 100..110 after waking.
    pub sleep_timer: i32,
    /// A plugin's `Player.setSleepingIgnored` (Bukkit's `fauxSleeping`): counts as sleeping
    /// for the night skip while someone really sleeps. Not saved.
    pub sleeping_ignored: bool,
    /// Something woke the player (`stopSleeping` from damage or death); the sleep pass of the
    /// world tick gets it out of bed.
    pub wake: bool,
    pub combat: CombatTracker,
    /// `tickCount`.
    pub tick_count: i32,
    /// The entities on the player's shoulders.
    pub shoulders: super::shoulder::Shoulders,
    /// `lastClimbablePos`'s fall location.
    pub last_climbable: Option<FallLocation>,
    /// The fluids around the player after the last update.
    pub fluids: FluidContact,
    /// `touchedWhileMoving` of the water tracker: a move since the last fluid update passed
    /// water (`visitedFluidDuringMovement`), so the fall distance multiplier is zero.
    pub water_touched_while_moving: bool,
    /// Portal cooldown, the portal the player stands in and the end credits.
    pub portal: crate::portal::PortalState,
    /// The player's box at the end of the last tick, for portals touched on the way.
    last_box: Option<soulshale_base::Aabb>,
    /// `attackStrengthTicker`.
    pub attack_ticker: i32,
    /// `takeXpDelay`: ticks until the next experience orb can be taken.
    pub take_xp_delay: i32,
    /// `lastLevelUpTime`: the tick of the last level-up sound.
    pub last_level_up_time: i32,
    /// Bukkit's `oldLevel`: the level its `PlayerLevelChangeEvent` last saw (-1: none yet).
    pub old_level: i32,
    /// `activeEffects` with their attribute modifiers.
    pub effects: crate::effect::ActiveEffects,
    /// `wardenSpawnTracker`.
    pub warden_spawn_tracker: crate::block::sculk_shrieker::WardenSpawnTracker,
    /// The positions of the distance triggers.
    pub tracking: crate::advancements::tracking::Tracking,
    /// `moveDist` and `nextStep`: when the next step makes a sound and a vibration.
    pub move_dist: f32,
    pub next_step: f32,
    /// `crystalSoundIntensity` and `lastCrystalSoundPlayTick` (the amethyst chime of steps).
    pub crystal_intensity: f32,
    pub last_crystal_tick: i32,
    /// Game events of the player's moves (`STEP`, `SWIM`, `HIT_GROUND`) for the world to
    /// post: event, position and the affected block.
    pub game_events: Vec<(u16, Vec3, Option<soulshale_data::block::BlockState>)>,
    /// World changes of the player's contact with blocks (trampled farmland, redstone ore
    /// stepped on) for the world to apply.
    pub world_actions: Vec<crate::mob::WorldAction>,
    /// Frost Walker and Soul Speed (`lastPos`, active location-based effects).
    pub location: crate::enchant::location::LocationState,
    /// The equipment's and the location-based enchantments' attribute modifiers as last sent
    /// to the client (`collectEquipmentChanges`).
    pub equipment_modifiers: crate::effect::attribute::Modifiers,
    /// The attribute instances a command or plugin changed (`AttributeMap`): their base
    /// values and permanent modifiers, saved as `attributes`; the values live in the effects'
    /// modifiers.
    pub attributes: crate::mob::entity_nbt::NbtAttributes,
    /// The location-based modifiers changed: the attributes are synced again.
    pub equipment_dirty: bool,
    /// Whether the interaction ranges carry the creative mode modifiers as last sent; `None`
    /// before the player's first tick created their instances.
    pub creative_ranges: Option<bool>,
    /// The movement speed instance exists (created in the player's first `aiStep`).
    pub speed_instance: bool,
    /// The sprinting speed modifier as last sent, and the client's sprint toggles counted
    /// then (`setSprinting` removes and adds it, which syncs the movement speed).
    pub sprint_modifier: (bool, u32),
    /// The attribute changes of the player's effects this tick, for the tracking to send with
    /// its other dirty attributes (`sendDirtyEntityData`).
    pub attribute_updates: Vec<soulshale_protocol::packets::play::clientbound::UpdateAttributes>,
    /// `teleport_randomly` effects (diameter, directional particles) of a death protection
    /// used in a hurt, applied with the entities next ([`crate::player::chorus::
    /// apply_pending_teleports`]).
    pub pending_teleports: Vec<(f32, bool)>,
    /// `getTicksFrozen` and `isInPowderSnow`.
    pub ticks_frozen: i32,
    pub in_powder_snow: bool,
    /// The `ticks_frozen` clients last saw (`DATA_TICKS_FROZEN`).
    pub synced_ticks_frozen: i32,
    /// `lastHurtMob` with the tick it was hit (`lastHurtMobTimestamp`).
    pub last_hurt_mob: Option<(soulshale_world::entity::EntityId, i32)>,
    /// `swingState`: the ticks of the running swing and its duration.
    pub swing: Option<(i32, i32)>,
    /// `spawnExtraParticlesOnFall`: the next landing bursts block particles (mace smash).
    pub spawn_extra_particles_on_fall: bool,
    /// `lastHurtByMob` with the tick it hit (`lastHurtByMobTimestamp`).
    pub last_hurt_by_mob: Option<(soulshale_world::entity::EntityId, i32)>,
    /// The UUID of `lastHurtByMob` (its `EntityReference`): saved also while the mob is gone.
    pub last_hurt_by_mob_uuid: u128,
    /// `lastHurtByPlayer` with the ticks it is still remembered (`lastHurtByPlayerMemoryTime`).
    pub last_hurt_by_player: Option<(soulshale_world::entity::EntityId, i32)>,
    /// The display names of `lastHurtByMob` and `lastHurtByPlayer` (`getKillCredit` of the
    /// death message).
    pub last_hurt_by_names: (Option<Component>, Option<Component>),
    /// The item in use (`useItem`): its hand and the ticks it has been used.
    pub using_item: Option<crate::player::using::UsingItem>,
    /// `recentKineticEnemies`: the entities the spear in use hit, with the game time.
    pub stabbed: Vec<(soulshale_world::entity::EntityId, i64)>,
    /// A hit blocked by the item in use whose attacker reacts itself
    /// ([`DamageSource::own_blocked_by_item`]): whether it was fully blocked.
    pub blocked_by_item: Option<bool>,
    /// The player's own random (`Entity.random`).
    pub random: LegacyRandom,
    /// `cooldowns`.
    pub cooldowns: crate::player::cooldowns::ItemCooldowns,
    /// The map ids in the inventory at the last inventory tick.
    pub carried_maps: Vec<i32>,
    /// The item in the main hand at the last tick (`lastItemInMainHand`).
    pub last_main_hand_item: u16,
    /// `Abilities.flying`: the player flies (creative or spectator flight).
    pub flying: bool,
    /// The other `Abilities`.
    pub abilities: Abilities,
    /// A plugin's own time of the player (Bukkit's `setPlayerTime`; the server's player list
    /// sends it).
    pub own_time: Option<PlayerTime>,
    /// A plugin's own weather of the player (Bukkit's `setPlayerWeather`): downfall or clear.
    pub own_weather: Option<bool>,
    /// `raidOmenPosition` and what the omen effects see of villages and raids.
    pub raid_omen: crate::raid::PlayerOmen,
    /// The server moves the player itself (`canSimulateMovement` for a player no client
    /// moves: the parity scenarios' mock players), see [`simulate_travel`].
    pub simulate_movement: bool,
    /// `yBodyRot`: turned every tick towards the walk direction and the head (`tickHeadTurn`).
    pub y_body_rot: f32,
    /// `hurtDir`: where the camera last tilted from a hit ([`body::indicate_damage`]).
    pub hurt_dir: f32,
    /// `horizontalCollision` of the last server-side move.
    pub(crate) horizontal_collision: bool,
    /// `fallFlyTicks`: ticks gliding.
    pub fall_fly_ticks: i32,
    /// `Player.fishing`: the player's bobber.
    pub fishing: Option<EntityId>,
    /// `currentImpulseImpactPos`: the fall damage of the current impulse (a mace smash)
    /// counts from here.
    pub impulse_impact: Option<Vec3>,
    /// `currentImpulseContextResetGraceTime`.
    pub impulse_grace: i32,
    /// `autoSpinAttackTicks`, `autoSpinAttackDmg` and `autoSpinAttackItemStack` of a riptide.
    pub spin_attack: Option<crate::trident::SpinAttack>,
    /// How far `Player.travel` moves a player its client moves in this tick's `aiStep`
    /// ([`do_tick_ai`]): Vanilla pushes and touches the entities from there, then
    /// `tickPlayer` puts the player back where its client has it.
    pub server_step: Vec3,
    /// Height at Player.aiStep, before Player.tick updates the pose.
    touch_height: f32,
    /// The player stands where [`Self::server_step`] took it: from its travel in `aiStep` to
    /// the end of `ServerPlayer.doTick` (`tickPlayer` puts it back only then), so what happens
    /// to it meanwhile (a death and its drops) happens there.
    pub at_server_step: bool,
    /// `mainSupportingBlockPos` and `onGroundNoBlocks`: checked by every move that sets the
    /// ground state (the client's moves, the server's own vertical moves), read by
    /// `getOnPos` (step sounds, sprint particles, fall damage, friction).
    pub supporting: crate::mob::supporting::SupportingBlock,
    /// A plugin decided at the last death whether the inventory stays (else the game rule at
    /// the respawn decides, as in Vanilla).
    pub keep_inventory_override: Option<bool>,
    /// `Entity.lastKnownPosition`: where `computeSpeed` saw the player last.
    pub last_known_pos: Option<Vec3>,
    /// `Entity.lastKnownSpeed`: the movement between the starts of the last two base ticks
    /// (`hasMovedHorizontallyRecently`).
    pub known_speed: Vec3,
    first_tick: bool,
    sent: Sent,
    recorded: Recorded,
}

/// `ServerPlayer.lastRecorded*`: the values the built-in score criteria got last.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Recorded {
    health: f32,
    food: i32,
    air: i32,
    armor: i32,
    experience: i32,
    level: i32,
}

impl Default for Recorded {
    fn default() -> Self {
        Recorded {
            // Java's `Float.MIN_VALUE`.
            health: f32::from_bits(1),
            food: i32::MIN,
            air: i32::MIN,
            armor: i32::MIN,
            experience: i32::MIN,
            level: i32::MIN,
        }
    }
}

/// `ServerPlayer.RespawnConfig`: a respawn position (`LevelData.RespawnData`) and whether it
/// is kept without a bed or anchor there.
#[derive(Clone, Debug, PartialEq)]
pub struct RespawnConfig {
    /// `dimension`.
    pub dimension: String,
    /// `pos`.
    pub pos: BlockPos,
    /// `yaw`, wrapped to -180..180.
    pub yaw: f32,
    /// `pitch`, -90..90.
    pub pitch: f32,
    /// `forced`.
    pub forced: bool,
}

impl RespawnConfig {
    /// `RespawnConfig.CODEC`; `None` when a field is missing or out of range.
    pub fn load(data: &Compound) -> Option<RespawnConfig> {
        let (Some(Tag::String(dimension)), Some(Tag::IntArray(pos))) =
            (data.get("dimension"), data.get("pos"))
        else {
            return None;
        };
        let [x, y, z] = pos.as_slice() else {
            return None;
        };
        let yaw = float(data, "yaw").filter(|v| (-180.0..=180.0).contains(v))?;
        let pitch = float(data, "pitch").filter(|v| (-90.0..=90.0).contains(v))?;
        Some(RespawnConfig {
            dimension: dimension.clone(),
            pos: BlockPos::new(*x, *y, *z),
            yaw,
            pitch,
            forced: data.get_bool_or("forced", false),
        })
    }

    /// The saved compound.
    pub fn save(&self) -> Compound {
        let mut out = Compound::with_capacity(5);
        out.insert("dimension", Tag::String(self.dimension.clone()));
        out.insert(
            "pos",
            Tag::IntArray(vec![self.pos.x, self.pos.y, self.pos.z]),
        );
        out.insert("yaw", Tag::Float(self.yaw));
        out.insert("pitch", Tag::Float(self.pitch));
        if self.forced {
            out.insert("forced", Tag::Byte(1));
        }
        out
    }
}

/// What the survival logic reads and writes besides the player.
pub struct Env<'a> {
    /// The server's game data (loot tables, recipes, tags); `None` without data packs.
    pub data: Option<&'a soulshale_gamedata::GameData>,
    /// The level's seeds of new entities and sounds.
    pub seeds: &'a crate::seeds::Seeds,
    pub types: &'a DamageTypes,
    pub facts: &'a BlockFacts,
    pub blocks: &'a dyn BlockAccess,
    pub rules: &'a GameRules,
    pub difficulty: Difficulty,
    pub game_time: i64,
    /// The world's lowest block.
    pub min_y: i32,
    /// The world's void damage (Paper's settings).
    pub void_damage: crate::level::VoidDamage,
    /// `logicalHeight` of the world's dimension type.
    pub logical_height: i32,
    /// The world's dimension, e.g. `minecraft:overworld`.
    pub dimension: &'a str,
    /// `Level.isRainingAt`.
    pub raining_at: &'a dyn Fn(BlockPos) -> bool,
    /// The world border, where players take `outsideBorder` damage.
    pub border: Option<&'a crate::level::border::WorldBorder>,
    /// An End gateway at the position takes a player: `false` while it cools down, else it
    /// starts its cooldown (`TheEndGatewayBlockEntity.triggerCooldown`).
    pub enter_gateway: &'a mut dyn FnMut(BlockPos) -> bool,
    pub random: &'a mut LegacyRandom,
    pub out: &'a mut Vec<Effect>,
    /// Plugin hooks (damage).
    pub hooks: &'a dyn crate::hooks::GameHooks,
    /// What plugins may read during these hooks.
    pub hook_world: crate::hooks::HookWorld<'a>,
    /// The world lent to the players' ticks ([`with_player`]): the plugins' damage and death
    /// events of the ticking player borrow it back. `None`: they see [`Self::hook_world`].
    pub lend: Option<&'a mut PlayerLend<'a>>,
    /// `Player.getDisplayName` by name and UUID: the name in its team's format.
    pub display_name: &'a dyn Fn(&str, u128) -> Component,
    /// `Entity.getTeam` by score holder (a player's name, another entity's UUID string): its
    /// scoreboard team.
    pub entity_team: &'a dyn Fn(&str) -> Option<crate::scoreboard::TeamFacts>,
    /// What the players' ticks ask of the blocks, worked out ahead by player row
    /// ([`PlayerAhead::work_out`]); empty: none.
    pub ahead: &'a [PlayerAhead],
}

impl Env<'_> {
    /// This environment for a while with `lend` as its lent world ([`lend_player`]).
    pub fn with_lend<'b>(&'b mut self, lend: &'b mut PlayerLend<'b>) -> Env<'b> {
        Env {
            types: self.types,
            data: self.data,
            seeds: self.seeds,
            facts: self.facts,
            blocks: self.blocks,
            rules: self.rules,
            difficulty: self.difficulty,
            game_time: self.game_time,
            min_y: self.min_y,
            void_damage: self.void_damage,
            logical_height: self.logical_height,
            dimension: self.dimension,
            raining_at: self.raining_at,
            border: self.border,
            enter_gateway: &mut *self.enter_gateway,
            random: &mut *self.random,
            out: &mut *self.out,
            hooks: self.hooks,
            hook_world: self.hook_world,
            lend: Some(lend),
            display_name: self.display_name,
            entity_team: self.entity_team,
            ahead: self.ahead,
        }
    }
}

impl std::fmt::Debug for Env<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Env")
            .field("difficulty", &self.difficulty)
            .field("game_time", &self.game_time)
            .field("dimension", &self.dimension)
            .finish_non_exhaustive()
    }
}

/// One accepted client move (`handlePlayerPositionChange`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveRecord {
    /// Position before the move.
    pub from: Vec3,
    /// Position after the move.
    pub to: Vec3,
    /// On ground before the move.
    pub was_on_ground: bool,
    /// On ground as the client reports it now.
    pub on_ground: bool,
    /// The target is above the last good position.
    pub moved_upwards: bool,
    /// The move passed the collision checks; a rejected move ("moved wrongly", into a block)
    /// sent the player back to `from` (`to == from`).
    pub accepted: bool,
    /// `isSprinting` when the packet came (not after a later `STOP_SPRINTING` of the batch).
    pub sprinting: bool,
    /// The yaw before the packet turned the player: `jumpFromGround` comes before the move
    /// takes the packet's rotation, so a sprint jump pushes along the earlier look.
    pub y_rot: f32,
    /// The move consumed a stuck speed multiplier, stopping motion after the jump.
    pub stuck: bool,
    /// The server's collision move of the packet (`Entity.move(MoverType.PLAYER)`), also of a
    /// rejected one; `None` without one (no physics, no blocks or no movement check).
    pub collision: Option<MoveCollision>,
    /// `getKnownMovement` while the packet is handled: the client's movement before this move
    /// (`handlePlayerKnownMovement` comes after the fall check), the motion a teleport of the
    /// move's effects (farmland trampled by its landing) starts from.
    pub known_movement: Vec3,
}

/// `Entity.move(MoverType.PLAYER, delta)` of a move packet: where the collision took the
/// player, the collided movement and, for a move with a vertical part (only that sets the
/// ground state before the client's, `setOnGroundWithMovement`), `verticalCollisionBelow`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveCollision {
    /// The position after the collision move.
    pub to: Vec3,
    /// The collided movement.
    pub movement: Vec3,
    /// The move had a vertical part (`movedVertically`).
    pub vertical: bool,
    /// `verticalCollisionBelow`: the move landed on something.
    pub below: bool,
    /// The motion `Entity.move` collided (after `maybeBackOffFromEdge`).
    pub delta: Vec3,
}

pub(crate) fn block_pos(v: Vec3) -> BlockPos {
    BlockPos::new(
        soulshale_base::math::floor(v.x),
        soulshale_base::math::floor(v.y),
        soulshale_base::math::floor(v.z),
    )
}

fn float(data: &Compound, key: &str) -> Option<f32> {
    match data.get(key) {
        Some(Tag::Float(v)) if v.is_finite() => Some(*v),
        _ => None,
    }
}

fn int(data: &Compound, key: &str) -> Option<i32> {
    data.get(key)
        .and_then(Tag::as_i64)
        .and_then(|v| i32::try_from(v).ok())
}

impl Survival {
    /// Recover the box for item and orb pickup after the pose update.
    pub fn touch_box(&self, mut aabb: soulshale_base::Aabb) -> soulshale_base::Aabb {
        if self.touch_height > 0.0 {
            aabb.max_y = aabb.min_y + f64::from(self.touch_height);
        }
        let step = self.server_step;
        aabb.offset(step.x, step.y, step.z)
    }

    /// `isDeadOrDying`.
    pub fn is_dead_or_dying(&self) -> bool {
        self.health <= 0.0
    }

    /// `Player.setRemainingFireTicks`: an invulnerable player burns for one tick at most.
    pub fn set_fire_ticks(&mut self, ticks: i32) {
        self.fire_ticks = if self.abilities.invulnerable {
            ticks.min(1)
        } else {
            ticks
        };
    }

    /// `isHurt`.
    pub fn is_hurt(&self) -> bool {
        self.health > 0.0 && self.health < self.max_health()
    }

    /// `getMaxHealth`: the base maximum with the effect modifiers (Health Boost).
    pub fn max_health(&self) -> f32 {
        if self.effects.modifiers.is_empty() {
            return MAX_HEALTH;
        }
        self.effects.attribute(
            crate::effect::attribute::Attribute::MAX_HEALTH,
            f64::from(MAX_HEALTH),
        ) as f32
    }

    /// `getMaxAbsorption`.
    pub fn max_absorption(&self) -> f32 {
        self.effects
            .attribute(crate::effect::attribute::Attribute::MAX_ABSORPTION, 0.0) as f32
    }

    /// Reads the survival fields of a player data file.
    pub fn load(data: &Compound) -> Survival {
        let mut s = Survival {
            food: FoodData::load(data),
            ..Survival::default()
        };
        // The effects (with their modifiers) first: Health Boost raises the maximum.
        s.effects.load(data.get("active_effects"));
        s.effects.resend_all();
        s.load_attributes(data.get("attributes"));
        let max = s.max_health();
        s.health = float(data, "Health").unwrap_or(max).clamp(0.0, max);
        s.absorption = float(data, "AbsorptionAmount")
            .unwrap_or(0.0)
            .clamp(0.0, s.max_absorption());
        s.air = int(data, "Air").unwrap_or(MAX_AIR);
        s.max_air = air::load_max(data);
        s.fire_ticks = int(data, "Fire").unwrap_or(0);
        s.fall_distance = match data.get("fall_distance") {
            Some(Tag::Double(v)) if v.is_finite() => *v,
            _ => 0.0,
        };
        s.hurt_time = int(data, "HurtTime").unwrap_or(0);
        s.death_time = int(data, "DeathTime").unwrap_or(0);
        s.xp = Experience {
            level: int(data, "XpLevel").unwrap_or(0),
            progress: float(data, "XpP").unwrap_or(0.0),
            total: int(data, "XpTotal").unwrap_or(0),
            seed: int(data, "XpSeed").unwrap_or(0),
            resend: false,
        };
        s.score = int(data, "Score").unwrap_or(0);
        s.origin = crate::plugin_state::extra::load_origin(data);
        if let Some(Tag::Compound(abilities)) = data.get("abilities") {
            (s.abilities, s.flying) = Abilities::load(abilities);
            // `Player.readAdditionalSaveData`: the walking speed is the movement speed base.
            s.set_movement_speed_base(s.abilities.walking_speed);
        }
        s.warden_spawn_tracker = crate::block::sculk_shrieker::WardenSpawnTracker::load(
            data.get("warden_spawn_tracker"),
        );
        s.portal = crate::portal::PortalState::load(data);
        if let Some(Tag::IntArray(v)) = data.get("raid_omen_position")
            && let [x, y, z] = v.as_slice()
        {
            s.raid_omen.position = Some(BlockPos::new(*x, *y, *z));
        }
        s.tracking = crate::advancements::tracking::Tracking::load(data);
        s.spawn_extra_particles_on_fall = data.get_bool_or("spawn_extra_particles_on_fall", false);
        if let Some(Tag::Compound(loc)) = data.get("LastDeathLocation")
            && let (Some(Tag::String(dim)), Some(Tag::IntArray(pos))) =
                (loc.get("dimension"), loc.get("pos"))
            && let [x, y, z] = pos.as_slice()
        {
            s.last_death = Some((dim.clone(), BlockPos::new(*x, *y, *z)));
        }
        if let Some(Tag::Compound(respawn)) = data.get("respawn") {
            s.respawn = RespawnConfig::load(respawn);
        }
        // `readAdditionalSaveData`: a player saved asleep wakes at once (`stopSleeping` with
        // its bed's chunk not loaded yet), which resets the timer.
        s.sleep_timer = int(data, "SleepTimer").unwrap_or(0);
        if matches!(data.get("sleeping_pos"), Some(Tag::IntArray(p)) if p.len() == 3) {
            s.sleep_timer = 0;
        }
        s.shoulders = super::shoulder::Shoulders::load(data);
        if let Some(Tag::Byte(keep)) = data.get(KEEP_INVENTORY_TAG) {
            s.keep_inventory_override = Some(*keep != 0);
        }
        s
    }

    /// Reads the survival fields of a player data file over this live state (`Entity.load` of
    /// an online player, Paper's `Player.loadData`): what [`Survival::load`] reads replaces
    /// the live value, the rest (cooldowns, the item in use, what clients were last sent, ...)
    /// stays. The equipment's attribute modifiers count as not applied, as after a join.
    pub fn reload(&mut self, data: &Compound) {
        let l = Survival::load(data);
        self.food = l.food;
        self.effects = l.effects;
        self.attributes = l.attributes;
        self.equipment_modifiers = l.equipment_modifiers;
        self.equipment_dirty = true;
        self.health = l.health;
        self.absorption = l.absorption;
        self.air = l.air;
        self.max_air = l.max_air;
        self.fire_ticks = l.fire_ticks;
        self.fall_distance = l.fall_distance;
        self.hurt_time = l.hurt_time;
        self.death_time = l.death_time;
        self.xp = l.xp;
        self.score = l.score;
        self.origin = l.origin;
        self.abilities = l.abilities;
        self.flying = l.flying;
        self.warden_spawn_tracker = l.warden_spawn_tracker;
        self.portal = l.portal;
        self.raid_omen.position = l.raid_omen.position;
        self.tracking = l.tracking;
        self.spawn_extra_particles_on_fall = l.spawn_extra_particles_on_fall;
        self.last_death = l.last_death;
        self.respawn = l.respawn;
        self.sleep_timer = l.sleep_timer;
        self.shoulders = l.shoulders;
        self.keep_inventory_override = l.keep_inventory_override;
    }

    /// Writes the survival fields into a player data file (Vanilla's names and types).
    pub fn save(&self, out: &mut Compound) {
        out.insert("Health", Tag::Float(self.health));
        out.insert("AbsorptionAmount", Tag::Float(self.absorption));
        out.insert(
            "Air",
            Tag::Short(i16::try_from(self.air).unwrap_or(i16::MAX)),
        );
        air::save_max(self.max_air, out);
        out.insert(
            "Fire",
            Tag::Short(i16::try_from(self.fire_ticks).unwrap_or(i16::MAX)),
        );
        out.insert("fall_distance", Tag::Double(self.fall_distance));
        out.insert(
            "HurtTime",
            Tag::Short(i16::try_from(self.hurt_time).unwrap_or(0)),
        );
        out.insert(
            "DeathTime",
            Tag::Short(i16::try_from(self.death_time).unwrap_or(0)),
        );
        out.insert("XpLevel", Tag::Int(self.xp.level));
        out.insert("XpP", Tag::Float(self.xp.progress));
        out.insert("XpTotal", Tag::Int(self.xp.total));
        out.insert("XpSeed", Tag::Int(self.xp.seed));
        out.insert("Score", Tag::Int(self.score));
        crate::plugin_state::extra::save_origin(self.origin, out);
        out.insert(
            "warden_spawn_tracker",
            Tag::Compound(self.warden_spawn_tracker.save()),
        );
        match self.effects.save() {
            Some(list) => out.insert("active_effects", list),
            None => {
                out.remove("active_effects");
            }
        }
        out.insert("attributes", self.attributes.to_list());
        self.portal.save(out);
        self.tracking.save(out);
        self.food.save(out);
        out.insert(
            "spawn_extra_particles_on_fall",
            Tag::Byte(i8::from(self.spawn_extra_particles_on_fall)),
        );
        out.remove("raid_omen_position");
        if let Some(p) = self.raid_omen.position {
            out.insert("raid_omen_position", Tag::IntArray(vec![p.x, p.y, p.z]));
        }
        out.remove("LastDeathLocation");
        if let Some((dim, pos)) = &self.last_death {
            let mut loc = Compound::with_capacity(2);
            loc.insert("dimension", Tag::String(dim.clone()));
            loc.insert("pos", Tag::IntArray(vec![pos.x, pos.y, pos.z]));
            out.insert("LastDeathLocation", Tag::Compound(loc));
        }
        out.remove("respawn");
        if let Some(respawn) = &self.respawn {
            out.insert("respawn", Tag::Compound(respawn.save()));
        }
        out.insert(
            "SleepTimer",
            Tag::Short(i16::try_from(self.sleep_timer).unwrap_or(0)),
        );
        out.remove("sleeping_pos");
        if let Some(p) = self.sleeping_pos {
            out.insert("sleeping_pos", Tag::IntArray(vec![p.x, p.y, p.z]));
        }
        self.shoulders.save(out);
        // A player who leaves on the death screen respawns with the plugin's choice.
        out.remove(KEEP_INVENTORY_TAG);
        if let Some(keep) = self.keep_inventory_override {
            out.insert(KEEP_INVENTORY_TAG, Tag::Byte(i8::from(keep)));
        }
    }

    /// `restoreFrom` for a respawn after death: health, food and air start over; experience,
    /// score and the death location survive only as Vanilla keeps them.
    /// `keep_inventory` is the game rule or a spectator dying.
    #[must_use]
    pub fn respawned(&self, keep_inventory: bool) -> Survival {
        // `restoreFrom`: the portal state and the credits carry over.
        let mut s = Survival {
            last_death: self.last_death.clone(),
            respawn: self.respawn.clone(),
            warden_spawn_tracker: self.warden_spawn_tracker,
            portal: self.portal.clone(),
            shoulders: self.shoulders.clone(),
            tracking: self.tracking.respawned(),
            own_time: self.own_time,
            own_weather: self.own_weather,
            // Paper keeps `getLastDamage`; a new hit sets it before it counts.
            last_hurt: self.last_hurt,
            origin: self.origin,
            ..Survival::default()
        };
        if keep_inventory {
            s.xp = self.xp;
            s.score = self.score;
        }
        s.xp.seed = self.xp.seed;
        // `assignBaseValues`: the base values carry over, the permanent modifiers do not.
        s.attributes = self.attributes.clone();
        for a in &mut s.attributes.0 {
            a.modifiers.clear();
        }
        for (a, v) in self.effects.modifiers.bases() {
            s.effects.modifiers.set_base(a, v);
        }
        s.effects.modifiers.take_dirty();
        s.health = s.max_health();
        s
    }

    /// `GameType.updatePlayerAbilities`: the abilities and the flying state of `mode`.
    pub fn update_abilities(&mut self, mode: GameMode) {
        self.abilities.update_for(mode);
        match mode {
            GameMode::Spectator => self.flying = true,
            GameMode::Survival | GameMode::Adventure => self.flying = false,
            GameMode::Creative => {}
        }
    }

    /// `getAttribute(MOVEMENT_SPEED).setBaseValue(speed)` of a loaded player.
    fn set_movement_speed_base(&mut self, speed: f32) {
        use crate::effect::attribute::Attribute;
        use soulshale_data::entity::ids;
        let a = Attribute::MOVEMENT_SPEED;
        let base = a.sanitize(f64::from(speed));
        let default = base.to_bits() == a.base_of(ids::PLAYER).to_bits();
        if default {
            self.effects.modifiers.clear_base(a);
        } else {
            self.effects.modifiers.set_base(a, base);
        }
        match self.attributes.0.iter_mut().find(|e| e.attribute == a) {
            Some(e) => e.base = base,
            None if !default => self.attributes.entry(a, base).base = base,
            None => {}
        }
    }

    /// `AttributeMap.apply` of a player's `attributes` list: base values and permanent
    /// modifiers, kept for the save.
    fn load_attributes(&mut self, tag: Option<&Tag>) {
        use soulshale_data::entity::ids;
        for a in crate::mob::entity_nbt::read_attributes(ids::PLAYER, tag) {
            let base = a.attribute.sanitize(a.base);
            if base.to_bits() != a.attribute.base_of(ids::PLAYER).to_bits() {
                self.effects.modifiers.set_base(a.attribute, base);
            }
            for x in &a.modifiers {
                self.effects
                    .modifiers
                    .set(a.attribute, &x.id, x.amount, x.operation);
            }
            self.attributes.0.push(a);
        }
    }

    /// The player was moved without walking (teleport, portal): the blocks it touches next
    /// tick are only those at its new place.
    pub fn teleported(&mut self) {
        self.last_box = None;
    }

    /// `Player.giveExperiencePoints`: the score grows by the points too. Returns the volume of
    /// the level-up sound (`entity.player.levelup`) to play at the player, if one plays: every
    /// fifth level, at most once per 100 ticks.
    pub fn give_experience_points(&mut self, points: i32) -> Option<f32> {
        self.score = self.score.wrapping_add(points);
        let tick = self.tick_count;
        let last = &mut self.last_level_up_time;
        let mut volume = None;
        self.xp.give_points_with(points, &mut |level| {
            if level % 5 == 0 && (*last as f32) < tick as f32 - 100.0 {
                let v = if level > 30 { 1.0 } else { level as f32 / 30.0 };
                volume = Some(v * 0.75);
                *last = tick;
            }
        });
        volume
    }

    /// Forces the next [`sync`](Self::sync) to send health, food and experience
    /// (`resetSentInfo`).
    pub fn reset_sent(&mut self) {
        self.sent = Sent::default();
    }

    /// Forces the next [`sync`](Self::sync) to send the experience (`lastSentExp = -1`).
    pub fn resend_experience(&mut self) {
        self.xp.resend = true;
    }

    /// `Entity.firstTick`: the player has not ticked yet.
    pub fn first_tick(&self) -> bool {
        self.first_tick
    }

    /// `doTick`'s `updateScoreForCriteria`: the built-in criteria whose values changed since
    /// the last call, with the new values (`Mth.ceil` of health with absorption, food, air,
    /// armour, total experience and level). `equipment`: the modifiers of equipment that
    /// changed since [`Self::equipment_modifiers`] took it in (`detectEquipmentUpdates` runs
    /// before in `LivingEntity.tick`).
    pub fn changed_criteria(
        &mut self,
        equipment: Option<&crate::effect::attribute::Modifiers>,
    ) -> Vec<(CriteriaKind, i32)> {
        let mut out = Vec::new();
        let r = &mut self.recorded;
        let health = self.health + self.absorption;
        if health != r.health {
            r.health = health;
            // `Mth.ceil`: the float's ceiling as an int, saturating like Java's cast.
            out.push((CriteriaKind::Health, health.ceil() as i32));
        }
        // `getArmorValue`: `Mth.floor` of the armour attribute with the equipment's modifiers.
        let base =
            crate::effect::attribute::Attribute::ARMOR.base_of(soulshale_data::entity::ids::PLAYER);
        let armor = self
            .effects
            .modifiers
            .value_with(
                equipment.unwrap_or(&self.equipment_modifiers),
                crate::effect::attribute::Attribute::ARMOR,
                base,
            )
            .floor() as i32;
        for (kind, value, last) in [
            (CriteriaKind::Food, self.food.food_level, &mut r.food),
            (CriteriaKind::Air, self.air, &mut r.air),
            (CriteriaKind::Armor, armor, &mut r.armor),
        ] {
            if value != *last {
                *last = value;
                out.push((kind, value));
            }
        }
        self.changed_experience_criteria(&mut out);
        out
    }

    /// The experience part of [`Self::changed_criteria`]: total experience and level. Also
    /// after the experience orbs the player touched (`touch` runs before it in `doTick`).
    pub fn changed_experience_criteria(&mut self, out: &mut Vec<(CriteriaKind, i32)>) {
        let r = &mut self.recorded;
        for (kind, value, last) in [
            (CriteriaKind::Experience, self.xp.total, &mut r.experience),
            (CriteriaKind::Level, self.xp.level, &mut r.level),
        ] {
            if value != *last {
                *last = value;
                out.push((kind, value));
            }
        }
    }

    /// `doTick`'s packets: `set_health` and `set_experience` when they changed.
    pub fn sync(&mut self, sink: &dyn crate::player::PacketSink) {
        let saturation_zero = self.food.saturation == 0.0;
        if self.health != self.sent.health
            || self.sent.food != self.food.food_level
            || saturation_zero != self.sent.saturation_zero
        {
            sink.send(&SetHealth {
                health: self.health,
                food: self.food.food_level,
                saturation: self.food.saturation,
            });
            self.sent.health = self.health;
            self.sent.food = self.food.food_level;
            self.sent.saturation_zero = saturation_zero;
        }
        self.sync_experience(sink);
    }

    /// `doTick`'s `set_experience` when the total experience changed or a change forced it.
    pub fn sync_experience(&mut self, sink: &dyn crate::player::PacketSink) {
        if std::mem::take(&mut self.xp.resend) || self.xp.total != self.sent.exp {
            self.sent.exp = self.xp.total;
            sink.send(&SetExperience {
                progress: self.xp.progress,
                level: self.xp.level,
                total: self.xp.total,
            });
        }
    }
}

/// `setHealth`: clamped to `[0, max]`; marks the entity data dirty when it changed.
fn set_health(entity: &mut EntityMut<'_>, s: &mut Survival, health: f32) {
    let health = health.clamp(0.0, s.max_health());
    if health != s.health {
        s.health = health;
        entity.mark_data_dirty();
    }
}

/// `setAirSupply`, with Bukkit's `EntityAirChangeEvent` on a change (the world lent with it,
/// [`event_world`]).
fn set_air(entity: &mut EntityMut<'_>, player: &mut PlayerData, env: &mut Env<'_>, air: i32) {
    use crate::gameplay_actions::{Action, action, kind_of};
    if air == player.survival.air {
        return;
    }
    let uuid = entity.as_ref().uuid();
    let kind = kind_of(action::AIR_CHANGE);
    let air = event_world_if(env, entity, player, kind, Some(air), |hooks, world| {
        let f = Action::new(action::AIR_CHANGE, uuid, "minecraft:player")
            .value(i64::from(air))
            .fire(hooks, world);
        (!f.cancelled).then(|| i32::try_from(f.value).unwrap_or(air))
    });
    if let Some(air) = air {
        player.survival.air = air;
        entity.mark_data_dirty();
    }
}

/// `heal`.
pub fn heal(entity: &mut EntityMut<'_>, player: &mut PlayerData, amount: f32) {
    let s = &mut player.survival;
    if s.health > 0.0 {
        let health = s.health + amount;
        set_health(entity, s, health);
    }
}

/// `causeFoodExhaustion` with Bukkit's reason (`gameplay_events::exhaustion_reason`).
pub fn cause_food_exhaustion(player: &mut PlayerData, amount: f32, reason: u32) {
    if !player.survival.abilities.invulnerable {
        player.survival.food.exhaust(reason, amount);
    }
}

#[cfg(test)]
mod tests;
