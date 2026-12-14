//! Explosion requests and the world actions mob ticks hand back to the level.

use super::{boss, nbt};
use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::BlockState;
use soulshale_world::entity::EntityId;

/// Explosion parameters (`Level.explode`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExplosionRequest {
    pub source: Option<EntityId>,
    /// The entity responsible (`getIndirectSourceEntity`); `None`: the source itself.
    pub indirect: Option<EntityId>,
    pub pos: Vec3,
    pub radius: f32,
    /// `ExplosionInteraction.MOB`: blocks only break with `mobGriefing`.
    pub mob: bool,
    /// The source's `getBlockExplosionResistance` (the wither's skulls, primed TNT minecarts).
    pub resistance: crate::level::explosion::BlockResistance,
    /// `fire`: blown up positions may catch fire (ghast fireballs with `mobGriefing`).
    pub fire: bool,
}

/// A wind charge burst (`AbstractWindCharge.explode`): a knockback-only explosion that
/// triggers blocks instead of breaking them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindBurst {
    /// The exploding charge.
    pub source: Option<EntityId>,
    pub pos: Vec3,
    pub radius: f32,
    /// The knockback multiplier of the damage calculator.
    pub knockback: f64,
    /// The burst sound.
    pub sound: &'static str,
}

impl ExplosionRequest {
    /// `Level.explode` with the block interaction of the rules (`ExplosionInteraction.MOB` or
    /// `TNT`).
    pub fn run(&self, level: &mut crate::level::Level, rules: &crate::survival::rules::GameRules) {
        use crate::level::explosion::BlockInteraction;
        use crate::survival::rules::Rule;
        let decay = if self.mob {
            Rule::MOB_EXPLOSION_DROP_DECAY
        } else {
            Rule::TNT_EXPLOSION_DROP_DECAY
        };
        let interaction = if self.mob && !rules.bool(Rule::MOB_GRIEFING) {
            BlockInteraction::Keep
        } else if rules.bool(decay) {
            BlockInteraction::DestroyWithDecay
        } else {
            BlockInteraction::Destroy
        };
        // `getIndirectSourceEntity`: a living source caused it itself.
        level.explode_with(
            self.source,
            self.indirect.or(self.source),
            self.pos,
            self.radius,
            interaction,
            crate::level::explosion::ExplosionStyle {
                resistance: self.resistance,
                fire: self.fire,
                ..Default::default()
            },
        );
    }
}

/// A change of the world a mob tick causes; applied right after that entity's tick (see
/// `docs/architecture/world-access.md`). Reads of the same tick that must see it go through
/// [`Tick::block`].
#[derive(Clone, Debug, PartialEq)]
pub enum WorldAction {
    Explode(ExplosionRequest),
    /// `addFreshEntity` of an area effect cloud at the position (after an explosion queued
    /// before it: `Creeper.spawnLingeringCloud`).
    SpawnCloud(Vec3, Box<crate::effect::cloud::CloudData>),
    /// `setBlock(pos, state, flags)`.
    SetBlock(BlockPos, BlockState, u32),
    /// `destroyBlock(pos, drop)`.
    DestroyBlock(BlockPos, bool),
    /// `setBlockAndUpdate(pos, Block.updateFromNeighbourShapes(state, level, pos))` (an
    /// enderman putting its block down).
    PlaceShaped(BlockPos, BlockState),
    /// `CopperGolemStatueBlockEntity.createStatue`: the statue keeps the golem's custom name
    /// (network NBT) as its `custom_name` component.
    StatueName(BlockPos, Option<Box<[u8]>>),
    /// `levelEvent(event, pos, data)`.
    LevelEvent(i32, BlockPos, i32),
    /// `convertCommon`'s team: the converted mob (UUID `to`) joins the team of the mob it was
    /// (`from`), which leaves it (`leave`); without `leave` (an evoker's vexes) `from` stays.
    ConvertTeam {
        from: u128,
        to: u128,
        leave: bool,
    },
    /// `globalLevelEvent(event, pos, data)` (the `global_sound_events` rule decides who hears
    /// it).
    GlobalLevelEvent(i32, BlockPos, i32),
    /// `DoorBlock.setOpen(mob, level, state, pos, open)`.
    SetDoorOpen(BlockPos, bool, Option<EntityId>),
    /// A wind charge burst.
    WindBurst(WindBurst),
    /// `explode(source, damageSource(source, indirect), pos, radius, interaction)` with
    /// `ExplosionInteraction.BLOCK` (`blocks`) or `NONE`.
    ExplodeWith {
        source: Option<EntityId>,
        indirect: Option<EntityId>,
        pos: Vec3,
        radius: f32,
        blocks: bool,
    },
    /// Game events, listener moves and sculk catalyst charges.
    Level(boss::warden::LevelAction),
    /// `entityInside` of the block at the position for the entity (`applyEffectsFromBlocks`).
    EntityInside(BlockPos, EntityId),
    /// `stepOn` of the block at the position for the entity standing on it.
    StepOn(BlockPos, EntityId),
    /// `Entity.sendBubbleColumnParticles` at the top of the bubble column at the position.
    BubbleColumnParticles(BlockPos),
    /// `triggerOnDeathMobEffects` of a dead player (with the `max_entity_cramming` rule).
    PlayerDeathEffects(EntityId, i32),
    /// `onProjectileHit` of the block at the position, hit by the projectile at the point
    /// with the speed.
    ProjectileHitBlock(BlockPos, Vec3, EntityId, f64),
    /// A hopper minecart takes in an item (`MinecartHopper.tryConsumeItems`).
    HopperMinecart(EntityId, Vec3),
    /// A chest minecart or chest boat that still had its loot table was destroyed.
    DestroyLootVehicle(Box<crate::minecart::LootVehicleDrop>),
    /// A spawner minecart ticks its spawner (`MinecartSpawner.tick`).
    SpawnerMinecart(EntityId),
    /// `updateNeighbourForOutputSignal(pos, AIR)`: comparators re-read an item frame.
    OutputSignal(BlockPos),
    /// A command block minecart runs its command (`BaseCommandBlock.performCommand`).
    MinecartCommand(EntityId),
    /// A burning mob in a water or powder snow cauldron takes a level of it.
    BurningInCauldron(BlockPos),
    /// `BellBlock.attemptToRing(entity, level, pos, null)`.
    RingBell(BlockPos, Option<EntityId>),
    /// `BoneMealItem.growCrop` on the block (a villager's bone meal).
    BoneMeal(BlockPos),
    /// `ServerLevel.sendParticles`.
    Particles(Box<crate::level::particles::LevelParticles>),
    /// `BeehiveBlockEntity.addOccupant`: the bee, saved as `data` when it entered (its tick
    /// discards it), moves into the hive at `hive`; `flower` is its saved flower.
    EnterHive {
        hive: BlockPos,
        bee: EntityId,
        data: Box<soulshale_nbt::Compound>,
        flower: Option<BlockPos>,
    },
    /// `CreakingHeartBlockEntity.creakingHurt` of the heart at the position.
    CreakingHurt(BlockPos),
    /// `BlockAttachedEntity.move` of an item frame or painting a shulker pushed: it breaks.
    BreakDecoration(EntityId),
    /// `container.startOpen(user)` (`true`) or `stopOpen(user)` of a block container by a mob.
    ContainerOpen(crate::block::container::ContainerRef, bool, EntityId),
    /// `setItem` of the given slots of a block container by a mob, then `setChanged`.
    ContainerSlots(
        crate::block::container::ContainerRef,
        Vec<(usize, crate::item::ItemStack)>,
    ),
    /// `TurtleEggBlock.destroyEgg` of an entity stepping (randomness 100) or falling (3) on
    /// turtle eggs; `can_destroy` is `canDestroyEgg`.
    TrampleTurtleEgg {
        pos: BlockPos,
        can_destroy: bool,
        randomness: i32,
    },
    /// `FarmlandBlock.turnToBaseBlock(entity, …)`: the entity trampled the farmland; a player
    /// with its known movement when it landed (the motion its push up keeps).
    TrampleFarmland(BlockPos, EntityId, Option<Vec3>),
    /// `destroyBlock(pos, drop, breaker)` (ravagers in crops).
    DestroyBlockBy(BlockPos, bool, EntityId),
    /// `PiglinAi.angerNearbyPiglins(player, true)` of a chest vehicle the player opened or
    /// broke: queued like the block containers' ([`crate::level::LevelOutput::piglin_anger`]).
    PiglinAnger(EntityId),
    /// A world effect of an enchantment (`replace_block`, `run_function`, `explode`, ...).
    Enchant(Box<crate::enchant::world::EnchantAction>),
    /// The rest of `ThrownEnderpearl.onHit` (the owner's teleport) of the pearl whose entity
    /// hit queued an explosion before it (an end crystal's): it runs after that explosion, as
    /// Vanilla's explodes inside the hit (`crate::mob::fam::wildlife::ender_pearl::land_after`).
    PearlLanding(EntityId),
}

impl WorldAction {
    /// Runs an explosion ([`WorldAction::Explode`], [`WorldAction::ExplodeWith`]) with the
    /// block interaction of the rules; returns `false` for every other action. The entities
    /// it hurts wait in the level's `explosion_hurts` for the caller.
    pub fn explode(
        &self,
        level: &mut crate::level::Level,
        rules: &crate::survival::rules::GameRules,
    ) -> bool {
        use crate::level::explosion::BlockInteraction;
        use crate::survival::rules::Rule;
        match *self {
            WorldAction::Explode(ref e) => e.run(level, rules),
            WorldAction::ExplodeWith {
                source,
                indirect,
                pos,
                radius,
                blocks,
            } => {
                // `ExplosionInteraction.BLOCK` decays with `blockExplosionDropDecay`.
                let interaction = if !blocks {
                    BlockInteraction::Keep
                } else if rules.bool(Rule::BLOCK_EXPLOSION_DROP_DECAY) {
                    BlockInteraction::DestroyWithDecay
                } else {
                    BlockInteraction::Destroy
                };
                level.explode(source, indirect, pos, radius, interaction);
            }
            _ => return false,
        }
        true
    }

    /// Applies the actions that need nothing but the level; returns `false` for the others.
    pub fn apply_to_level(&self, level: &mut crate::level::Level) -> bool {
        match *self {
            WorldAction::SetBlock(pos, block, flags) => {
                level.set_block(pos, block, flags);
            }
            WorldAction::DestroyBlock(pos, drop) => {
                level.destroy_block(pos, drop, None);
            }
            WorldAction::PlaceShaped(pos, state) => {
                let state =
                    soulshale_worldgen::behaviour::update_from_neighbour_shapes(level, state, pos);
                level.set_block(pos, state, 3);
            }
            WorldAction::StatueName(pos, ref name) => set_statue_name(level, pos, name.as_deref()),
            WorldAction::LevelEvent(event, pos, data) => {
                level.level_event(None, event, pos, data);
            }
            WorldAction::GlobalLevelEvent(event, pos, data) => {
                level.global_level_event(event, pos, data);
            }
            WorldAction::EntityInside(pos, id) => {
                if level.entities.store.contains(id) {
                    level.entity_inside(pos, id);
                }
            }
            WorldAction::StepOn(pos, id) => {
                if level.entities.store.contains(id) {
                    crate::block::contact::step_on(level, pos, id);
                }
            }
            WorldAction::SpawnCloud(pos, ref data) => {
                let seeds = level.seeds.clone();
                level.with_spawn_world(|ents, level, ids| {
                    crate::effect::cloud::spawn_cloud(
                        &seeds,
                        ents,
                        level,
                        ids,
                        pos,
                        (**data).clone(),
                    );
                });
            }
            WorldAction::PlayerDeathEffects(player, cramming) => {
                crate::effect::living::player_death_effects(level, player, cramming);
            }
            WorldAction::BubbleColumnParticles(pos) => {
                crate::level::particles::bubble_column_particles(level, pos);
            }
            WorldAction::TrampleFarmland(pos, id, known) => {
                crate::block::contact::trample_farmland(level, pos, Some(id), known);
            }
            WorldAction::DestroyBlockBy(pos, drop, id) => {
                level.destroy_block(pos, drop, Some(id));
            }
            WorldAction::PiglinAnger(player) => {
                level.output().piglin_anger.push((player, true));
            }
            WorldAction::Enchant(ref a) => {
                crate::enchant::world::apply(level, a);
            }
            WorldAction::ProjectileHitBlock(pos, at, id, speed) => {
                crate::block::projectile_hit::projectile_hit_block(level, pos, at, id, speed);
            }
            WorldAction::HopperMinecart(id, pos) => crate::minecart::hopper_suck(level, id, pos),
            WorldAction::SpawnerMinecart(id) => crate::block::spawner::tick_minecart(level, id),
            WorldAction::DestroyLootVehicle(ref drop) => {
                crate::minecart::destroy_with_loot(level, (**drop).clone());
            }
            WorldAction::OutputSignal(pos) => {
                level.update_neighbour_for_output_signal(pos, soulshale_data::block::ids::AIR);
            }
            WorldAction::MinecartCommand(id) => {
                crate::block::technical::command_block::perform_command(
                    level,
                    crate::block::technical::command_block::Owner::Minecart(id),
                );
            }
            WorldAction::BurningInCauldron(pos) => {
                crate::block::cauldron::burning_inside(level, pos);
            }
            WorldAction::RingBell(pos, entity) => {
                crate::block::bell::attempt_to_ring(level, entity, pos, None);
            }
            WorldAction::EnterHive {
                hive,
                bee,
                ref data,
                flower,
            } => crate::block::beehive::add_occupant(level, hive, bee, data, flower),
            WorldAction::CreakingHurt(pos) => {
                crate::block::creaking_heart::creaking_hurt(level, pos);
            }
            WorldAction::BreakDecoration(id) => crate::decoration::break_in_level(level, id),
            WorldAction::ContainerOpen(c, open, by) => container_open(level, c, open, by),
            WorldAction::ContainerSlots(c, ref slots) => {
                for (slot, stack) in slots {
                    c.set(level, *slot, stack.clone());
                }
                c.set_changed(level);
            }
            WorldAction::BoneMeal(pos) => {
                let mut meal =
                    crate::item::ItemStack::new(soulshale_data::item::ids::BONE_MEAL.0, 1);
                crate::block::bonemeal::grow_crop(level, pos, &mut meal);
            }
            WorldAction::TrampleTurtleEgg {
                pos,
                can_destroy,
                randomness,
            } => crate::block::eggs::trample_turtle_egg(level, pos, can_destroy, randomness),
            WorldAction::SetDoorOpen(pos, open, source) => {
                crate::block::redstone::set_door_open(level, pos, open, source);
            }
            WorldAction::Particles(ref p) => level.send_particles_packet((**p).clone()),
            WorldAction::WindBurst(b) => wind_burst(level, b),
            WorldAction::Explode(_)
            | WorldAction::ExplodeWith { .. }
            | WorldAction::Level(_)
            | WorldAction::PearlLanding(_)
            | WorldAction::ConvertTeam { .. } => {
                return false;
            }
        }
        true
    }
}

/// [`WorldAction::StatueName`]: names the copper golem statue at `pos`.
fn set_statue_name(level: &mut crate::level::Level, pos: BlockPos, name: Option<&[u8]>) {
    if let Some(crate::level::block_entity::BlockEntity::CopperGolemStatue(c)) =
        level.block_entity_mut(pos)
    {
        let mut components = c.take().map(|b| *b).unwrap_or_default();
        components.remove("minecraft:custom_name");
        if let Some(tag) = name.and_then(nbt::component_tag) {
            components.insert("minecraft:custom_name", tag);
        }
        *c = (!components.is_empty()).then(|| Box::new(components));
        level.block_entity_changed(pos);
    }
}

/// [`WorldAction::ContainerOpen`]: opens or closes the halves of a block container.
fn container_open(
    level: &mut crate::level::Level,
    c: crate::block::container::ContainerRef,
    open: bool,
    by: EntityId,
) {
    let halves = match c {
        crate::block::container::ContainerRef::Block(p) => [Some(p), None],
        crate::block::container::ContainerRef::Double(a, b) => [Some(a), Some(b)],
        crate::block::container::ContainerRef::Entity(_)
        | crate::block::container::ContainerRef::Composter(..) => [None, None],
    };
    for p in halves.into_iter().flatten() {
        if open {
            crate::block::container::start_open(level, p, false, Some(by));
        } else {
            crate::block::container::stop_open(level, p, false, Some(by));
        }
    }
}

/// [`WorldAction::WindBurst`]: the knockback-only explosion of a wind charge.
fn wind_burst(level: &mut crate::level::Level, b: WindBurst) {
    // `ExplosionInteraction.TRIGGER` without damage (`damagesEntities` off).
    level.explode_with(
        b.source,
        None,
        b.pos,
        b.radius,
        crate::level::explosion::BlockInteraction::TriggerBlock,
        crate::level::explosion::ExplosionStyle {
            damages_entities: false,
            knockback: b.knockback,
            wind_sound: Some(b.sound),
            resistance: crate::level::explosion::BlockResistance::WindCharge,
            fire: false,
            bad_respawn_point: false,
            damage: None,
        },
    );
}
