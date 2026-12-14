//! Survival gameplay: health, damage, hunger, air, fire, death, experience, world clocks,
//! weather and game rules (Vanilla 26.3).
//!
//! The per-player logic works on the entity's core columns and its [`PlayerData`]; what it sends
//! to other players goes into an [`Effect`] list that the world flushes after the player loop
//! (viewers are looked up through the section index, so a broadcast never scans all players).
//!
//! [`PlayerData`]: crate::player::PlayerData

pub(crate) mod blocks;
pub(crate) mod clock;
pub(crate) mod combat;
pub(crate) mod damage;
pub(crate) mod food;
pub(crate) mod inside;
pub(crate) mod player;
pub(crate) mod respawn;
pub(crate) mod rules;
pub(crate) mod shoulder;
pub(crate) mod sleep;
pub(crate) mod weather;

pub use blocks::{BlockAccess, BlockFacts};
pub use clock::{Clock, Clocks, MoveResult, TimeMarker, TimelineInfo};
pub use combat::{CombatEntry, CombatTracker, FallLocation, SourceNames, fall_location};
pub use damage::{DamageSource, DamageType, DamageTypes, DeathMessageType, Effects, Scaling, tag};
pub use food::MAX_FOOD;
pub use player::client_travel::server_step_solids;
pub use player::velocity::dying_velocity;
pub use player::{
    AheadWorld, Env, LendSpares, MAX_AIR, PlayerAhead, PlayerHurt, PlayerLend, PlayerTime,
    RespawnConfig, Survival, TickResult, apply_moves, base_tick_after_portal, do_tick_ai,
    do_tick_base, do_tick_end, event_world, forget_last_hurt_by_mob, kill_credit, lend_player,
    start_swing, tick_entity, with_player,
};
pub use respawn::{find_respawn_and_use_spawn_block, find_spawn, spawn_pos_in_chunk};
pub use rules::{Difficulty, GameRules, RULES, Rule, RuleType};
pub use sleep::{
    plugin_sleep, run_block_uses, skip_night, stop_sleep_in_bed, tick_players,
    update_sleeping_player_list,
};
pub use weather::event::{
    IMMEDIATE_RESPAWN, LIMITED_CRAFTING, RAIN_LEVEL_CHANGE, START_RAINING, STOP_RAINING,
    THUNDER_LEVEL_CHANGE,
};
pub use weather::{
    LevelWeather, RAIN_DELAY, RAIN_DURATION, THUNDER_DURATION, WeatherData, WeatherPacket,
    sample as weather_sample,
};

use std::sync::Arc;

use soulshale_base::Vec3;
use soulshale_protocol::SharedPacket;
use soulshale_protocol::packets::play::clientbound::{Sound, SoundEntity, SoundEvent, SoundSource};
use soulshale_protocol::text::Component;
use soulshale_world::entity::EntityId;

/// Something a world sends to other players after its player loop.
#[derive(Clone, Debug)]
pub enum Effect {
    /// To the players that track `entity`, and to `entity` itself when `with_self` is set
    /// (`sendToTrackingPlayersAndSelf`).
    Tracking {
        entity: EntityId,
        with_self: bool,
        packet: Arc<SharedPacket>,
    },
    /// [`Effect::Tracking`] of an entity that leaves the world before the delivery (the break
    /// particles of a thrown item right before its discard): to the players that track it at
    /// `pos`.
    TrackingAt {
        entity: EntityId,
        pos: Vec3,
        packet: Arc<SharedPacket>,
    },
    /// To the players of this world within `range` blocks of `pos`, except `except`
    /// (`PlayerList.broadcast`).
    Nearby {
        pos: Vec3,
        range: f64,
        except: Option<EntityId>,
        packet: Arc<SharedPacket>,
    },
    /// A system message to every player of the server.
    Broadcast(Component),
    /// `ServerPlayer.die`'s scoreboard part: the death message for the players the victim's
    /// team allows, the death count and the kill scores of the killer (`getKillCredit`).
    Died {
        victim: EntityId,
        killer: Option<EntityId>,
        /// The killer's type when the killer may be gone before the effect is delivered (a
        /// creeper that exploded): `ENTITY_KILLED_BY`.
        killer_kind: Option<soulshale_data::entity::EntityTypeId>,
        message: Option<Component>,
    },
    /// To one player.
    To {
        player: EntityId,
        packet: Arc<SharedPacket>,
    },
    /// A new item entity (a dropped stack): its UUID, position, motion, yaw, pickup delay and
    /// the state of its own random. `dropper` is the entity that drops it on its own (its
    /// UUID and type; Bukkit's `EntityDropItemEvent`), `None` for other drops.
    DropItem {
        dropper: Option<(u128, soulshale_data::entity::EntityTypeId)>,
        uuid: u128,
        random: i64,
        pos: Vec3,
        velocity: Vec3,
        y_rot: f32,
        pickup_delay: i16,
        stack: crate::item::ItemStack,
    },
    /// Experience orbs (`ExperienceOrb.award`) and why they drop (Paper's spawn reason, source
    /// and trigger).
    Experience {
        pos: Vec3,
        amount: i32,
        cause: crate::plugin_state::more::OrbCause,
    },
    /// A mob an effect releases (`EntityType.create(level, TRIGGERED)` + `addFreshEntity`):
    /// silverfish of Infested, slimes of Oozing. Kinds the mob system does not simulate yet
    /// are skipped.
    SpawnMob {
        kind: soulshale_data::entity::EntityTypeId,
        pos: Vec3,
        y_rot: f32,
        velocity: Vec3,
    },
    /// `gameEvent(event, pos, context)`: posted to the world's vibration listeners once the
    /// world handles its effects.
    GameEvent {
        event: u16,
        pos: Vec3,
        context: crate::level::game_event::GameEventContext,
    },
    /// The player with this UUID died: with `ender_pearls_vanish_on_death` its ender pearls in
    /// the other worlds vanish (the pearls of its own world see it themselves).
    PearlsVanish(u128),
    /// An entity from a player's shoulder back in the world (`respawnEntityOnShoulder`): its
    /// NBT, the position and the player that becomes its owner.
    RespawnShoulder {
        tag: Box<soulshale_nbt::Compound>,
        pos: Vec3,
        owner: u128,
    },
    /// The plugins' pose change of a mob that died (`setPose(DYING)` at the end of `die`),
    /// told after its drops entered the world as on Paper.
    DyingPose(EntityId),
    /// The statistic events of a player's death (`awardStat(DEATHS)` in `ServerPlayer.die`),
    /// fired after its drops entered the world as on Paper.
    DeathStats(EntityId),
    /// Bukkit's `PlayerVelocityEvent` of a player a hit brought to death (or to its totem),
    /// fired after the death's drops and statistics, where Paper's tracker sends the motion:
    /// the velocity the event shows.
    DyingVelocity { player: EntityId, velocity: Vec3 },
}

/// Queues `gameEvent(event, pos, Context.of(source))`.
pub fn game_event(out: &mut Vec<Effect>, event: u16, pos: Vec3, source: Option<EntityId>) {
    out.push(Effect::GameEvent {
        event,
        pos,
        context: crate::level::game_event::GameEventContext::of(source),
    });
}

/// The seed of a sound (`Level.soundSeedGenerator`, a random of its own that Vanilla never
/// seeds): sounds draw nothing from the level's or an entity's random.
pub fn sound_seed(seeds: &crate::seeds::Seeds) -> i64 {
    seeds.sound_seed()
}

/// The registry id of a sound event, `0` if unknown.
pub fn sound_event(name: &str) -> SoundEvent {
    SoundEvent(
        soulshale_data::registry::SOUND_EVENT
            .id(name)
            .map_or(0, i32::from),
    )
}

/// `Level.playSound(except, x, y, z, sound, source, volume, pitch)`: heard within 16 blocks, or
/// `16 * volume` for louder sounds.
#[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
pub fn play_sound(
    out: &mut Vec<Effect>,
    except: Option<EntityId>,
    pos: Vec3,
    sound: &str,
    source: SoundSource,
    volume: f32,
    pitch: f32,
    seed: i64,
) {
    play_sound_event(
        out,
        except,
        pos,
        sound_event(sound),
        source,
        volume,
        pitch,
        seed,
    );
}

/// `Level.playSound(except, sourceEntity, sound, source, volume, pitch)`: a sound that follows
/// the entity on the client (`ClientboundSoundEntityPacket`), heard around the entity's position
/// like [`play_sound`].
#[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
pub fn play_entity_sound(
    seeds: &crate::seeds::Seeds,
    out: &mut Vec<Effect>,
    ents: &crate::entities::Entities,
    except: Option<EntityId>,
    entity: EntityId,
    sound: &str,
    source: SoundSource,
    volume: f32,
    pitch: f32,
) {
    let Some((pos, entity_id)) = ents.store.get(entity).map(|e| (e.pos(), e.network_id().0)) else {
        return;
    };
    let packet = SharedPacket::of(&SoundEntity {
        sound: sound_event(sound),
        source,
        entity_id,
        volume,
        pitch,
        seed: sound_seed(seeds),
    });
    out.push(Effect::Nearby {
        pos,
        range: f64::from(if volume > 1.0 { 16.0 * volume } else { 16.0 }),
        except,
        packet,
    });
}

/// [`play_sound`] of a sound event id.
#[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
pub fn play_sound_event(
    out: &mut Vec<Effect>,
    except: Option<EntityId>,
    pos: Vec3,
    sound: SoundEvent,
    source: SoundSource,
    volume: f32,
    pitch: f32,
    seed: i64,
) {
    let packet = SharedPacket::of(&Sound::at(
        sound, source, pos.x, pos.y, pos.z, volume, pitch, seed,
    ));
    out.push(Effect::Nearby {
        pos,
        range: f64::from(if volume > 1.0 { 16.0 * volume } else { 16.0 }),
        except,
        packet,
    });
}
