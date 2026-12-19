//! TNT (`TntBlock`) and the primed TNT entity (`PrimedTnt`).
//!
//! A TNT block primes when it receives a signal (on placement or a neighbour update) or when an
//! explosion hits it; priming replaces it with a `tnt` entity that falls with gravity 0.04 and
//! drag 0.98 and explodes with power 4 when its fuse (80 ticks) runs out.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use std::cell::RefCell;

use crate::hooks::codes::tnt_cause;
use soulshale_base::math::{floor, lerp};
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_data::entity::ids as entity_ids;
use soulshale_world::entity::{EntityFlags, EntityId, NewEntity};
use soulshale_worldgen::behaviour::{Class, StateExt, class_of_block};

use super::{BlockBehaviour, falling, sound_id};
use crate::entities::PrimedTntData;
use crate::level::explosion::BlockInteraction;
use crate::level::{Level, SOUND_BLOCKS};

/// `PrimedTnt.DEFAULT_FUSE_TIME`.
pub const DEFAULT_FUSE: i32 = 80;
/// `PrimedTnt.DEFAULT_EXPLOSION_POWER`.
pub const DEFAULT_POWER: f32 = 4.0;
/// `getDefaultGravity()`.
const GRAVITY: f64 = 0.04;

/// Fills the TNT behaviours of `block`.
pub(super) fn fill(block: BlockId, b: &mut BlockBehaviour) {
    if block == ids::TNT {
        b.on_place = Some(on_place);
        b.neighbor_changed = Some(neighbor_changed);
        b.use_item_on = Some(use_item_on);
    }
}

/// `TntBlock.useItemOn`: flint and steel or a fire charge primes the TNT (adventure players
/// need `can_break`).
fn use_item_on(
    level: &mut Level,
    _state: BlockState,
    pos: BlockPos,
    ctx: &super::UseContext,
    stack: &mut crate::item::ItemStack,
) -> super::ItemInteraction {
    use super::{Interaction, ItemInteraction};
    use soulshale_data::item::ids as items;
    let id = crate::item::item_id(stack);
    if id != items::FLINT_AND_STEEL && id != items::FIRE_CHARGE {
        return ItemInteraction::TryWithEmptyHand;
    }
    let allowed = ctx.may_build
        || crate::player::play::game_data().is_some_and(|data| {
            crate::player::play::adventure_allows(
                &data,
                Some(level),
                stack.component(soulshale_protocol::components::ids::CAN_BREAK),
                pos,
            )
        });
    if !level.settings.tnt_explodes {
        // `sendOverlayMessage(block.minecraft.tnt.disabled)`.
        if let Some(p) = level.entities.player(ctx.player) {
            p.connection.sink.send(
                &soulshale_protocol::packets::play::clientbound::SystemChat {
                    content: soulshale_protocol::text::Component::translatable(
                        "block.minecraft.tnt.disabled",
                        Vec::new(),
                    ),
                    overlay: true,
                },
            );
        }
        return ItemInteraction::Done(Interaction::Pass);
    }
    let allowed = allowed && may_prime(level, pos, tnt_cause::PLAYER, Some(ctx.player), None);
    if allowed {
        prime(level, pos, Some(ctx.player));
        level.set_block(pos, BlockState::AIR, crate::level::update::ALL_IMMEDIATE);
        // 26.4: the item's own use sound after the block is gone.
        if id == items::FLINT_AND_STEEL {
            let pitch =
                soulshale_base::random::RandomSource::next_float(level.random()) * 0.4 + 0.8;
            let sound = super::sound_id("item.flintandsteel.use");
            level.play_block_sound(None, pos, sound, crate::level::SOUND_PLAYERS, 1.0, pitch);
        } else {
            crate::player::play::item_use::play_fire_charge_sound(level, pos);
        }
        if id == items::FLINT_AND_STEEL {
            if !ctx.infinite {
                super::hurt_used_item(level, stack, 1, ctx.player, ctx.hand_slot(), ctx.infinite);
            }
        } else {
            stack.shrink(1);
        }
        let used = crate::stats::Stat::of(crate::stats::StatType::Used, id.0);
        level.award_stat(ctx.player, used, 1);
    }
    ItemInteraction::Done(Interaction::Success)
}

/// `TntBlock.onPlace`: a TNT block placed next to a signal primes at once.
fn on_place(level: &mut Level, state: BlockState, pos: BlockPos, old: BlockState, _moved: bool) {
    if old.block() != state.block()
        && level.has_neighbor_signal(pos)
        && may_prime(level, pos, tnt_cause::REDSTONE, None, None)
        && prime(level, pos, None)
    {
        level.remove_block(pos, false);
    }
}

/// `TntBlock.neighborChanged`.
fn neighbor_changed(
    level: &mut Level,
    _state: BlockState,
    pos: BlockPos,
    _source: BlockId,
    _moved: bool,
) {
    if level.has_neighbor_signal(pos)
        && may_prime(level, pos, tnt_cause::REDSTONE, None, None)
        && prime(level, pos, None)
    {
        level.remove_block(pos, false);
    }
}

/// Whether plugins let the TNT at `pos` prime (`TNT_PRIME`, Bukkit's `TNTPrimeEvent`): `cause`
/// from `tnt_cause`, `entity` and `block` what primed it. `true` when no plugin listens.
pub fn may_prime(
    level: &Level,
    pos: BlockPos,
    cause: u32,
    entity: Option<EntityId>,
    block: Option<BlockPos>,
) -> bool {
    super::hook_events::passes(level, crate::hooks::EventKind::TntPrime, |base| {
        let from = block.unwrap_or(pos);
        crate::hooks::Event {
            pos,
            cause,
            entity: super::hook_events::uuid(level, entity),
            flags: u32::from(block.is_some()),
            from: crate::hooks::Place {
                pos: [f64::from(from.x), f64::from(from.y), f64::from(from.z)],
                ..crate::hooks::Place::default()
            },
            ..base
        }
    })
}

/// `TntBlock.prime(level, pos, source, itemStack)`: a primed TNT entity at the block with the
/// priming sound. The caller removes the block. Fire (`FireBlock`), flint and steel and burning
/// projectiles call this too.
pub fn prime(level: &mut Level, pos: BlockPos, source: Option<EntityId>) -> bool {
    if !level.settings.tnt_explodes {
        return false;
    }
    let at = Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    );
    spawn_primed(level, at, source, None);
    level.play_sound(
        None,
        at.x,
        at.y,
        at.z,
        sound_id("entity.tnt.primed"),
        SOUND_BLOCKS,
        1.0,
        1.0,
    );
    level.game_event_at(source, crate::level::game_event::events().prime_fuse, pos);
    true
}

/// `TntBlock.wasExploded`: TNT hit by an explosion primes with a short random fuse.
pub fn was_exploded(level: &mut Level, pos: BlockPos, source: Option<EntityId>) {
    if !level.settings.tnt_explodes || !may_prime(level, pos, tnt_cause::EXPLOSION, source, None) {
        return;
    }
    let at = Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    );
    spawn_primed(level, at, source, Some(short_fuse));
}

/// `PrimedTnt.getRandomShortFuse(getFuse(), level.getRandom())` of a fresh TNT entity.
fn short_fuse(level: &mut Level) -> i32 {
    let fuse = DEFAULT_FUSE;
    level.random().next_int_bounded((fuse / 4).max(1)) + fuse / 8
}

/// `new PrimedTnt(level, x, y, z, owner)` and `addFreshEntity`: the constructor draws the
/// launch direction from the level random; `fuse` then replaces the default fuse.
pub(crate) fn spawn_primed(
    level: &mut Level,
    at: Vec3,
    owner: Option<EntityId>,
    fuse: Option<fn(&mut Level) -> i32>,
) -> EntityId {
    // The entity takes its own random (not drawn from at creation).
    let _ = level.new_entity_random();
    let rot = level.random().next_double() * f64::from(std::f32::consts::TAU);
    let velocity = Vec3::new(
        -soulshale_base::jmath::sin(rot) * 0.02,
        f64::from(0.2_f32),
        -soulshale_base::jmath::cos(rot) * 0.02,
    );
    let fuse = fuse.map_or(DEFAULT_FUSE, |f| f(level));
    let network_id = level.network_ids().next();
    let mut new = NewEntity::new(entity_ids::TNT, network_id, insecure_uuid(), at);
    new.velocity = velocity;
    let id = level.entities.spawn_primed_tnt(
        new,
        PrimedTntData {
            fuse,
            state: ids::TNT.default_state(),
            owner,
            explosion_power: DEFAULT_POWER,
            fall_distance: 0.0,
            fluid_tracked: false,
            stuck: Vec3::ZERO,
            used_portal: false,
            tick_count: 0,
        },
    );
    let parent = owner
        .and_then(|o| level.entities.store.get(o))
        .map_or(0, |e| e.uuid());
    level.spawned(id, crate::hooks::codes::spawn_reason::DEFAULT, parent);
    id
}

/// `Mth.createInsecureUUID(entity.random)`: entities draw their UUID from their own random,
/// not the level's, so spawning one does not shift the level random.
pub fn insecure_uuid() -> u128 {
    if let Some(uuid) = crate::mob::parity_uuid() {
        return uuid;
    }
    thread_local! {
        static RANDOM: RefCell<LegacyRandom> = RefCell::new(LegacyRandom::new(seed()));
    }
    /// `RandomSupport.generateUniqueSeed`: a process-wide uniquifier mixed with the time, so
    /// two threads never share a sequence.
    fn seed() -> i64 {
        static UNIQUIFIER: std::sync::atomic::AtomicI64 =
            std::sync::atomic::AtomicI64::new(8_682_522_807_148_012);
        let unique = UNIQUIFIER
            .update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |u| u.wrapping_mul(1_181_783_497_276_652_981),
            )
            .wrapping_mul(1_181_783_497_276_652_981);
        let nanos = soulshale_platform::time::wall()
            .duration_since(soulshale_platform::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        unique ^ nanos as i64 ^ 0x5DEE_CE66
    }
    RANDOM.with_borrow_mut(|random| {
        let most = random.next_long() as u64;
        let least = random.next_long() as u64;
        let most = (most & !0xF000) | 0x4000;
        let least = (least & !0xC000_0000_0000_0000) | 0x8000_0000_0000_0000;
        (u128::from(most) << 64) | u128::from(least)
    })
}

/// The state a piston moves for a pushed block (`PistonBaseBlock.moveBlocks` puts the state it
/// read before the move into the moving block entity, even when the block is gone by then).
/// With the `tnt-duplication`, `carpet-duplication` or `rail-duplication` rule off, a TNT,
/// carpet or rail block that left its position while the structure moved (primed, or popped
/// off because its support became a moving piston) moves as air, so the moving piston does not
/// bring back a copy of it.
///
/// `cached` is the state read before the move (`toPushShapes.get(i)`), `current` the state read
/// at the same position in the move loop.
pub fn piston_moved_state(level: &Level, cached: BlockState, current: BlockState) -> BlockState {
    if cached.block() == current.block() {
        return cached;
    }
    let exploits = &level.settings.exploits;
    let allowed = match class_of_block(cached.block()) {
        _ if cached.is(ids::TNT) => exploits.tnt_duplication,
        Class::Carpet | Class::MossyCarpet => exploits.carpet_duplication,
        Class::Rail | Class::PoweredRail | Class::DetectorRail => exploits.rail_duplication,
        _ => true,
    };
    if allowed { cached } else { BlockState::AIR }
}

/// The blocks on the way of a primed TNT's move (`PrimedTnt.tick` in `applyEffectsFromBlocks`):
/// cobweb and powder snow make it stuck, honey blocks and bubble columns move it. Returns
/// whether the way went through water (`visitedFluidDuringMovement`).
#[inline]
fn inside_way(
    level: &mut Level,
    id: EntityId,
    dims: soulshale_world::entity::Dimensions,
    way: crate::survival::inside::Movement,
) -> bool {
    // `makeStuckInBlock` of cobweb and powder snow on the way; the honey blocks touched.
    let mut stuck = None;
    let mut honey = [None; 4];
    let mut water_visited = false;
    crate::survival::inside::Walker {
        blocks: &level.view(),
        facts: Some(crate::survival::blocks::fluid_facts()),
        dims,
        fast_fall: false,
    }
    .walk(&[way], |cell| {
        // `visitedFluidDuringMovement`.
        if cell.in_fluid
            && crate::survival::blocks::fluid_facts().is_water(cell.state.fluid_state())
        {
            water_visited = true;
        }
        if cell.in_block
            && let Some(m) = falling::stuck_multiplier(cell.state.block())
        {
            stuck = Some(m);
        }
        if cell.in_block
            && cell.state.is(ids::HONEY_BLOCK)
            && let Some(slot) = honey.iter_mut().find(|h| h.is_none())
        {
            *slot = Some(cell.pos);
        }
        true
    });
    if let Some(m) = stuck
        && let Some(d) = level.entities.primed_tnt_mut(id)
    {
        d.fall_distance = 0.0;
        d.stuck = m;
    }
    // `HoneyBlock.entityInside`: the slide down the side, with its effects.
    for block in honey.into_iter().flatten() {
        let Some(e) = level.entities.store.get(id) else {
            break;
        };
        let (p, ground, width) = (
            e.pos(),
            e.flags().contains(EntityFlags::ON_GROUND),
            e.dims().width,
        );
        let mut v = e.velocity();
        if super::contact::honey_slide(block, p, ground, width, &mut v) {
            if let Some(mut e) = level.entities.store.get_mut(id) {
                e.set_velocity(v);
            }
            if let Some(d) = level.entities.primed_tnt_mut(id) {
                d.fall_distance = 0.0;
            }
            super::contact::honey_slide_effects(level, id);
        }
    }
    // `BubbleColumnBlock.entityInside`.
    let mut pushed = level.entities.store.get(id).map(|e| e.velocity());
    if let Some(v) = pushed.as_mut()
        && super::bubble::along(level, dims, &[way], v)
        && let Some(d) = level.entities.primed_tnt_mut(id)
    {
        d.fall_distance = 0.0;
    }
    if let Some(v) = pushed
        && let Some(mut e) = level.entities.store.get_mut(id)
    {
        e.set_velocity(v);
    }
    water_visited
}

/// `PrimedTnt.tick`.
pub fn tick_entity(level: &mut Level, id: EntityId) {
    let Some(data) = level.entities.primed_tnt(id).copied() else {
        return;
    };
    let Some(entity) = level.entities.store.get(id) else {
        return;
    };
    let (pos, aabb, flags) = (entity.pos(), entity.aabb(), entity.flags());
    let mut velocity = entity.velocity();
    // `applyGravity`.
    let gravity = if flags.contains(EntityFlags::NO_GRAVITY) {
        0.0
    } else {
        GRAVITY
    };
    // `PrimedTnt.tick` of a TNT at rest: its gravity step collides to nothing, its fall
    // distance is zero and the way it stands still on reacts the same (`stepOn`,
    // `entityInside` of the blocks around: a pressure plate under it stays pressed, the
    // fluids at its place still push). The support under it keeps a collision: when the
    // block goes, the full path pulls the TNT down again.
    // `performance.explosions.resting-fast-path` off re-checks the collision and the way of
    // every tick like Vanilla.
    if level.settings.explosions.resting_fast_path
        && velocity == Vec3::ZERO
        && flags.contains(EntityFlags::ON_GROUND)
        && !flags.contains(EntityFlags::HAS_IMPULSE)
        && data.stuck.length_sqr() <= 1.0e-7
        && !data.fluid_tracked
        && resting_fast_tick(level, id, pos, aabb, velocity, gravity, data)
    {
        return;
    }
    // Added as a vector: a -0.0 of x or z becomes 0.0 like in Java.
    if gravity != 0.0 {
        velocity = velocity + Vec3::new(0.0, -gravity, 0.0);
    }
    // The fluids of the last `updateFluidInteraction`: their fall distance multiplier.
    let contact = crate::survival::blocks::fluid_contact(
        &level.view(),
        crate::survival::blocks::fluid_facts(),
        aabb,
        pos,
    );
    let (in_water, in_lava) = (contact.in_water(), contact.in_lava());
    // `Entity.move`: a stuck entity makes the slowed move and stands still.
    let (delta, current) = if data.stuck.length_sqr() > 1.0e-7 {
        if let Some(d) = level.entities.primed_tnt_mut(id) {
            d.stuck = Vec3::ZERO;
        }
        (
            velocity.multiply(data.stuck.x, data.stuck.y, data.stuck.z),
            Vec3::ZERO,
        )
    } else {
        (velocity, velocity)
    };
    let moved = move_self(level, id, pos, aabb, delta, current, gravity);
    let Some(entity) = level.entities.store.get(id) else {
        return;
    };
    let (new_pos, dims) = (entity.pos(), entity.dims());
    let on_ground = entity.flags().contains(EntityFlags::ON_GROUND);
    // `applyEffectsFromBlocks`: `getOnPosLegacy()` and its state before `stepOn`.
    let on = BlockPos::new(
        floor(new_pos.x),
        floor(new_pos.y - f64::from(0.2_f32)),
        floor(new_pos.z),
    );
    let on_state = level.block(on);
    // `stepOn` of the block below, then the blocks on the way.
    if on_ground && level.entities.store.contains(id) {
        super::contact::non_living_step_on(level, on, id);
    }
    // `applyEffectsFromBlocks`: the blocks on the way of the move react.
    let way = if new_pos == pos {
        crate::survival::inside::Movement::still(pos)
    } else {
        crate::survival::inside::Movement {
            from: pos,
            to: new_pos,
            original: Some(delta),
        }
    };
    super::plate::entity_inside_along(level, id, dims, &[way], None);
    let water_visited = inside_way(level, id, dims, way);
    // 26.4 `updateFallDistanceAndCheckFallDamage`: the height moved times the fluids' fall
    // distance multiplier (water touched ends the fall, lava halves it), then the landing.
    let Some(d) = level.entities.primed_tnt_mut(id) else {
        return;
    };
    let mut fall_distance = d.fall_distance;
    if moved.movement_y < 0.0 {
        fall_distance -= moved.movement_y;
    }
    if water_visited || in_water {
        fall_distance = 0.0;
    } else if in_lava {
        fall_distance *= 0.5;
    }
    let landed = on_ground && fall_distance > 0.0;
    d.fall_distance = if on_ground { 0.0 } else { fall_distance };
    if landed {
        super::contact::non_living_land_on(
            level,
            id,
            new_pos,
            on_state,
            crate::level::SOUND_NEUTRAL,
        );
    }
    let Some(entity) = level.entities.store.get(id) else {
        return;
    };
    let on_ground = entity.flags().contains(EntityFlags::ON_GROUND);
    // `getAirDrag()`, then the ground friction.
    let drag = f64::from(0.98_f32);
    let mut velocity = entity.velocity() * drag;
    if on_ground {
        velocity = velocity.multiply(0.7, -0.5, 0.7);
    }
    let fuse = (data.fuse - 1).max(0);
    if let Some(d) = level.entities.primed_tnt_mut(id) {
        d.fuse = fuse;
        d.tick_count = d.tick_count.saturating_add(1);
    }
    if fuse > 0 {
        // `updateFluidInteraction`: water resets the fall distance, flowing water and lava push.
        velocity = push_by_fluids(level, id, velocity);
    }
    if let Some(mut entity) = level.entities.store.get_mut(id) {
        entity.set_velocity(velocity);
        // `setFuse` changes synched data every tick.
        entity.mark_data_dirty();
        entity.set_flags(
            EntityFlags::PRECISE_POSITION,
            moved.horizontal || moved.vertical,
        );
    }
    // `performance.explosions.tick-budget-ms`: the blast waits for the budget of a later
    // tick; the fuse stays at zero and retries. That the client shows a fuse at zero while
    // the TNT waits is the deviation the setting documents.
    if fuse <= 0 && level.explosion_budget_room() {
        // Paper's `isIncendiary` a plugin set (Vanilla's TNT sets no fire).
        let fire = level.entities.incendiary(id).unwrap_or(false);
        // Vanilla discards the TNT before `explode`; it leaves the store only afterwards so the
        // plugins' prime and explode events name it (an explosion never touches its source).
        let started = soulshale_platform::time::now();
        explode(level, id, new_pos, data, fire);
        level.charge_explosion(started.elapsed());
        level
            .entities
            .despawn_for(id, crate::gameplay_actions::remove_cause::EXPLODE);
    }
}

/// The resting fast path of `tick_entity` (`performance.explosions.resting-fast-path`): `true`
/// when the tick of the TNT at rest ran without the collision and the way of the full path.
/// The guard in `tick_entity` already checked its velocity, flags, stuck and fluids.
fn resting_fast_tick(
    level: &mut Level,
    id: EntityId,
    pos: Vec3,
    aabb: Aabb,
    velocity: Vec3,
    gravity: f64,
    data: PrimedTntData,
) -> bool {
    let on = BlockPos::new(
        floor(pos.x),
        floor(pos.y - f64::from(0.2_f32)),
        floor(pos.z),
    );
    let on_state = level.block(on);
    // The support under it: a cell of the collision shape reaches the bottom of its box over
    // its footprint. When the block goes (or only a corner held it), the full path pulls the
    // TNT down again.
    let (ox, oy, oz) = (f64::from(on.x), f64::from(on.y), f64::from(on.z));
    let supported = on_state.collision_shape().iter().any(|b| {
        b[4] + oy >= aabb.min_y - 1.0e-3
            && b[0] + ox < aabb.max_x
            && b[3] + ox > aabb.min_x
            && b[2] + oz < aabb.max_z
            && b[5] + oz > aabb.min_z
    });
    if !supported {
        return false;
    }
    let Some(entity) = level.entities.store.get(id) else {
        return true;
    };
    let dims = entity.dims();
    if level.entities.store.contains(id) {
        super::contact::non_living_step_on(level, on, id);
    }
    let still = crate::survival::inside::Movement::still(pos);
    super::plate::entity_inside_along(level, id, dims, &[still], None);
    let fuse = (data.fuse - 1).max(0);
    let Some(d) = level.entities.primed_tnt_mut(id) else {
        return true;
    };
    d.fuse = fuse;
    d.tick_count = d.tick_count.saturating_add(1);
    // The tail of the full path on a motion the collisions stop, bit for bit: `move_self`
    // writes the y of a gravity pull as `(0.0 - current.y) * 1.0 * 0.0` (+0.0) and keeps the
    // signed zeros of the velocity without a pull, then the air drag and the ground friction
    // multiply. The `-0.5` of the friction makes the y of a resting TNT the `-0.0` the
    // clients read in its motion.
    let settled = if gravity == 0.0 {
        velocity
    } else {
        Vec3::new(velocity.x, 0.0, velocity.z)
    };
    let mut rest = (settled * f64::from(0.98_f32)).multiply(0.7, -0.5, 0.7);
    if fuse > 0 {
        // `updateFluidInteraction`: water resets the fall distance, flowing water and lava
        // push. A fluid that starts touching the TNT here flags the next tick for the full
        // path again.
        rest = push_by_fluids(level, id, rest);
    }
    if let Some(mut entity) = level.entities.store.get_mut(id) {
        entity.set_velocity(rest);
        // `setFuse` changes synched data every tick.
        entity.mark_data_dirty();
        // The gravity step the full path collides reports a vertical move (`Moved.vertical`)
        // even when it moves nothing.
        entity.set_flags(EntityFlags::PRECISE_POSITION, gravity != 0.0);
    }
    // `performance.explosions.tick-budget-ms`: the blast waits for the budget of a later
    // tick; the fuse stays at zero and retries. That the client shows a fuse at zero while
    // the TNT waits is the deviation the setting documents.
    if fuse <= 0 && level.explosion_budget_room() {
        // Paper's `isIncendiary` a plugin set (Vanilla's TNT sets no fire).
        let fire = level.entities.incendiary(id).unwrap_or(false);
        let started = soulshale_platform::time::now();
        explode(level, id, pos, data, fire);
        level.charge_explosion(started.elapsed());
        level
            .entities
            .despawn_for(id, crate::gameplay_actions::remove_cause::EXPLODE);
    }
    true
}

/// The `max-tnt-per-tick` wait of one primed TNT: its fuse keeps ticking and the blast still
/// runs within the explosion budget while it waits — only the movement and the block reactions
/// wait for a later tick. The blast runs at the place the TNT waits at.
pub fn waiting_tick(level: &mut Level, id: EntityId) {
    let Some(data) = level.entities.primed_tnt(id).copied() else {
        return;
    };
    let fuse = (data.fuse - 1).max(0);
    let Some(d) = level.entities.primed_tnt_mut(id) else {
        return;
    };
    d.fuse = fuse;
    d.tick_count = d.tick_count.saturating_add(1);
    if let Some(mut entity) = level.entities.store.get_mut(id) {
        // `setFuse` changes synched data every tick.
        entity.mark_data_dirty();
    }
    let Some(pos) = level.entities.store.get(id).map(|e| e.pos()) else {
        return;
    };
    if fuse <= 0 && level.explosion_budget_room() {
        let fire = level.entities.incendiary(id).unwrap_or(false);
        let started = soulshale_platform::time::now();
        explode(level, id, pos, data, fire);
        level.charge_explosion(started.elapsed());
        level
            .entities
            .despawn_for(id, crate::gameplay_actions::remove_cause::EXPLODE);
    }
}

/// `Entity.updateFluidInteraction` of a primed TNT at its current place: in water its fall
/// distance resets; the currents of water and lava push `velocity`.
fn push_by_fluids(level: &mut Level, id: EntityId, velocity: Vec3) -> Vec3 {
    let Some(entity) = level.entities.store.get(id) else {
        return velocity;
    };
    let aabb = entity.aabb();
    let eye = entity.pos() + Vec3::new(0.0, f64::from(0.15_f32), 0.0);
    let (contact, currents) = crate::mob::living::fluid_currents(
        level,
        crate::survival::blocks::BlockFacts::fluids_only(),
        aabb,
        eye,
    );
    let mut was_tracked = false;
    if let Some(d) = level.entities.primed_tnt_mut(id) {
        if contact.in_water() {
            d.fall_distance = 0.0;
        }
        was_tracked = d.fluid_tracked;
        d.fluid_tracked = contact.tracked();
    }
    let scale = crate::experience_orb::lava_current_scale(level);
    let fluids = (contact.in_water(), contact.in_lava());
    currents.apply(velocity, fluids, was_tracked, scale)
}

/// `PrimedTnt.explode`: power 4 at a sixteenth of its height, breaking blocks like TNT
/// (`ExplosionInteraction.TNT`), if the `tnt_explodes` rule allows.
fn explode(level: &mut Level, id: EntityId, pos: Vec3, data: PrimedTntData, fire: bool) {
    if !level.settings.tnt_explodes {
        return;
    }
    let interaction = if level.settings.tnt_explosion_drop_decay {
        BlockInteraction::DestroyWithDecay
    } else {
        BlockInteraction::Destroy
    };
    let height = f64::from(entity_ids::TNT.info().height);
    let center = Vec3::new(pos.x, pos.y + height * 0.0625, pos.z);
    // Bukkit's `ExplosionPrimeEvent`: cancelled, the TNT goes without exploding.
    let Some((power, fire)) =
        crate::gameplay_actions::explosion_prime(&level.entities, id, data.explosion_power, fire)
    else {
        return;
    };
    // `USED_PORTAL_DAMAGE_CALCULATOR` after a portal.
    let style = crate::level::explosion::ExplosionStyle {
        fire,
        resistance: if data.used_portal {
            crate::level::explosion::BlockResistance::UsedPortal
        } else {
            crate::level::explosion::BlockResistance::Default
        },
        ..Default::default()
    };
    level.explode_with(Some(id), data.owner, center, power, interaction, style);
}

/// The collisions of one move.
#[derive(Clone, Copy, Debug)]
struct Moved {
    horizontal: bool,
    vertical: bool,
    /// The height the move went (`to.y - from.y` of the recorded move, 26.4).
    movement_y: f64,
}

/// `Entity.move(MoverType.SELF, delta)` for an entity without step-up, movement emission or
/// fall damage: the collision, the ground flag, the bounce of beds and slime blocks
/// (`restituteMovementAfterCollisions`) and the block speed factor.
fn move_self(
    level: &mut Level,
    id: EntityId,
    pos: Vec3,
    aabb: Aabb,
    delta: Vec3,
    current: Vec3,
    gravity: f64,
) -> Moved {
    let solid = falling::solid_boxes(level, id, aabb, delta);
    let movement = falling::collide(&level.view(), aabb, delta, &solid);
    let movement_length = movement.length_sqr();
    let mut new_pos = pos;
    if movement_length > 1.0e-7 || delta.length_sqr() - movement_length < 1.0e-7 {
        new_pos = pos + movement;
    }
    let x_collision = !mth_equal(delta.x, movement.x);
    let z_collision = !mth_equal(delta.z, movement.z);
    let horizontal = x_collision || z_collision;
    let moved_vertically = delta.y.abs() > 0.0;
    let vertical = moved_vertically && delta.y != movement.y;
    let below = vertical && delta.y < 0.0;
    // `getOnPosLegacy()`.
    let effect_pos = BlockPos::new(
        floor(new_pos.x),
        floor(new_pos.y - f64::from(0.2_f32)),
        floor(new_pos.z),
    );
    let effect_state = level.block(effect_pos);
    let mut velocity = current;
    let mut bounced = false;
    if (moved_vertically && vertical) || horizontal {
        // `restituteMovementAfterCollisions` with the entity's bounciness of 0.
        if x_collision {
            velocity.x = -current.x * 0.0;
        }
        if z_collision {
            velocity.z = -current.z * 0.0;
        }
        if vertical {
            let mut restitution = 0.0;
            if below {
                restitution = if -current.y > gravity
                    && !super::block_tags().suppresses_bounce.contains(effect_state)
                {
                    block_bounciness(effect_state.block())
                } else {
                    0.0
                };
            }
            bounced = restitution > 0.0;
            velocity.y = if restitution > 0.0 {
                let portion = movement.y / current.y;
                let compensation = portion * gravity;
                let drag = lerp(portion, 1.0, f64::from(0.98_f32));
                (compensation - current.y) * drag * restitution
            } else {
                (0.0 - current.y) * 1.0 * restitution
            };
        }
    }
    // `getBlockSpeedFactor()`.
    let here = level.block(BlockPos::containing(new_pos.x, new_pos.y, new_pos.z));
    let mut speed = here.block().info().speed_factor;
    if speed == 1.0 && !here.is(ids::WATER) && !here.is(ids::BUBBLE_COLUMN) {
        let below_pos = BlockPos::new(
            floor(new_pos.x),
            floor(new_pos.y - f64::from(0.500_001_f32)),
            floor(new_pos.z),
        );
        speed = level.block(below_pos).block().info().speed_factor;
    }
    let speed = f64::from(speed);
    velocity = velocity.multiply(speed, 1.0, speed);
    if let Some(mut entity) = level.entities.store.get_mut(id) {
        entity.set_pos(new_pos);
        if moved_vertically {
            entity.set_flags(EntityFlags::ON_GROUND, below);
        }
        entity.set_velocity(velocity);
    }
    if bounced {
        level.game_event(
            crate::level::game_event::events().bounce,
            new_pos,
            crate::level::game_event::GameEventContext::of(Some(id)),
        );
    }
    Moved {
        horizontal,
        vertical,
        movement_y: new_pos.y - pos.y,
    }
}

/// `getBlockBounciness(block)` of a non-living entity: the block's bounce restitution times
/// 0.8 (slime blocks 1.0, beds and shelf mushrooms 0.75).
pub(crate) fn block_bounciness(block: BlockId) -> f64 {
    let restitution: f32 = if block == ids::SLIME_BLOCK {
        1.0
    } else if block == ids::SHELF_MUSHROOM
        || (class_of_block(block) == Class::AbstractBed && block != ids::STRAW_BED)
    {
        0.75
    } else {
        0.0
    };
    f64::from(restitution * 0.8)
}

/// `Mth.equal(a, b)`: `|b - a| < 1.0E-5F`.
fn mth_equal(a: f64, b: f64) -> bool {
    (b - a).abs() < f64::from(1.0e-5_f32)
}
