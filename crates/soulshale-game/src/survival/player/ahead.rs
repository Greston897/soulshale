//! What a player's tick asks of the blocks, worked out ahead on any thread.
//!
//! The players' ticks read the level but never write it while they run: the world lends them
//! its blocks, border and block entities shared, and what the ticks change of the world is
//! applied after the last player ticked. So every player of the phase sees the blocks as they
//! were when the phase started, and the pure block questions of its tick (the walk through the
//! blocks, the fluids it touches, its server-side step, whether its pose fits) can be answered
//! ahead, in parallel, for the state the player starts its tick in.
//!
//! The tick takes an answer only for exactly the same question (bit-equal inputs) against the
//! same blocks ([`BlockAccess::stamp`]) and asks the blocks itself otherwise, so the outcome
//! is the same with any number of threads.

use soulshale_base::{Aabb, Vec3};
use soulshale_world::entity::{Dimensions, EntityFlags, EntityRef};

use super::blocks::{self, BlockAccess, BlockFacts, FluidContact, InsideAhead};
use super::client_travel::{server_collide, server_step_delta};
use crate::player::PlayerData;

/// The bits of a box: answers are kept for exactly the same box.
fn box_bits(b: &Aabb) -> [u64; 6] {
    [
        b.min_x.to_bits(),
        b.min_y.to_bits(),
        b.min_z.to_bits(),
        b.max_x.to_bits(),
        b.max_y.to_bits(),
        b.max_z.to_bits(),
    ]
}

/// The bits of a vector.
fn vec_bits(v: Vec3) -> [u64; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

/// The box `Player.canPlayerFitWithinBlocksAndEntitiesWhen` tests for a pose of the size
/// `dims` at `pos`.
pub(super) fn pose_box(pos: Vec3, dims: Dimensions) -> Aabb {
    dims.bounding_box(pos).inflate(-1.0e-7, -1.0e-7, -1.0e-7)
}

/// The question of the server's own step ([`super::client_travel::server_step`]).
#[derive(Debug, Default)]
struct StepKey {
    aabb: [u64; 6],
    delta: [u64; 3],
    on_ground: bool,
    solid: Vec<[u64; 6]>,
}

/// One player's answers, kept by its row in the players' table.
#[derive(Debug, Default)]
pub struct PlayerAhead {
    /// The walk through the blocks (`applyEffectsFromBlocks`).
    pub inside: InsideAhead,
    /// The blocks the answers below hold for; `None` = no answers.
    stamp: Option<u64>,
    /// `updateFluidHeightAndDoFluidPushing`'s contact: the box and eye it is for.
    fluids: Option<([u64; 6], [u64; 3], FluidContact)>,
    /// The collision of the server's step and its result.
    step: Option<(StepKey, Vec3)>,
    /// `noCollision` of the desired pose's box.
    fits: Option<([u64; 6], bool)>,
}

/// What [`PlayerAhead::work_out`] reads of the world besides the player.
#[derive(Clone, Copy)]
pub struct AheadWorld<'a> {
    pub blocks: &'a (dyn BlockAccess + Sync),
    pub facts: &'a BlockFacts,
    pub border: Option<&'a crate::level::border::WorldBorder>,
}

impl std::fmt::Debug for AheadWorld<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AheadWorld").finish_non_exhaustive()
    }
}

impl PlayerAhead {
    /// Works out the answers of the tick of the player `entity` for the state it is in now,
    /// read-only: the walk of its movements, its fluid contact, its server-side step against
    /// the `solid` entity boxes in its way ([`super::client_travel::server_step_solids`]) and
    /// whether its desired pose fits.
    pub fn work_out(
        &mut self,
        world: AheadWorld<'_>,
        entity: &EntityRef<'_>,
        player: &PlayerData,
        solid: &[Aabb],
    ) {
        let AheadWorld {
            blocks,
            facts,
            border,
        } = world;
        let (pos, aabb, flags) = (entity.pos(), entity.aabb(), entity.flags());
        blocks::inside_blocks_ahead(
            blocks,
            facts,
            entity.dims(),
            player.survival.fall_distance > 2.5,
            &player.connection.movement.path,
            pos,
            &mut self.inside,
        );
        self.stamp = blocks.stamp();
        if self.stamp.is_none() {
            return;
        }
        let eye = Vec3::new(
            pos.x,
            pos.y + super::player_eye(entity.pose(), player),
            pos.z,
        );
        let contact = blocks::fluid_contact(blocks, facts, aabb, eye);
        self.fluids = Some((box_bits(&aabb), vec_bits(eye), contact));
        let stuck = player.connection.movement.stuck;
        let stuck = (stuck.length_sqr() > 1.0e-7).then_some(stuck);
        let delta = server_step_delta(entity.velocity(), stuck);
        let on_ground = flags.contains(EntityFlags::ON_GROUND);
        let (mut key, _) = self.step.take().unwrap_or_default();
        key.aabb = box_bits(&aabb);
        key.delta = vec_bits(delta);
        key.on_ground = on_ground;
        key.solid.clear();
        key.solid.extend(solid.iter().map(box_bits));
        let movement = server_collide(blocks, border, aabb, delta, on_ground, solid);
        self.step = Some((key, movement));
        let survival = &player.survival;
        let pose =
            crate::elytra::desired_pose(flags, survival.spin_attack.is_some(), survival.flying);
        let scale = crate::effect::attribute_map::scale_of(&survival.effects.modifiers);
        let pose_box = pose_box(pos, crate::player::scaled_dimensions(pose, scale));
        let fits = crate::mob::physics::no_collision(
            &super::MoveBlocks(blocks, border),
            &pose_box,
            &mut Vec::new(),
        );
        self.fits = Some((box_bits(&pose_box), fits));
    }

    /// Whether the answers hold for `blocks`.
    fn holds(&self, blocks: &dyn BlockAccess) -> bool {
        self.stamp.is_some() && self.stamp == blocks.stamp()
    }

    /// The fluid contact of the box `aabb` with the eye at `eye`, if worked out for them.
    pub fn fluids(&self, blocks: &dyn BlockAccess, aabb: Aabb, eye: Vec3) -> Option<FluidContact> {
        let (b, e, contact) = self.fluids.as_ref()?;
        (*b == box_bits(&aabb) && *e == vec_bits(eye) && self.holds(blocks)).then_some(*contact)
    }

    /// The movement of the server's step of `aabb` by `delta`, if worked out for exactly it.
    pub fn step(
        &self,
        blocks: &dyn BlockAccess,
        aabb: Aabb,
        delta: Vec3,
        on_ground: bool,
        solid: &[Aabb],
    ) -> Option<Vec3> {
        let (key, movement) = self.step.as_ref()?;
        (key.aabb == box_bits(&aabb)
            && key.delta == vec_bits(delta)
            && key.on_ground == on_ground
            && key.solid.len() == solid.len()
            && key.solid.iter().zip(solid).all(|(k, b)| *k == box_bits(b))
            && self.holds(blocks))
        .then_some(*movement)
    }

    /// `noCollision` of the pose box `aabb` ([`pose_box`]), if worked out for it.
    pub fn fits(&self, blocks: &dyn BlockAccess, aabb: &Aabb) -> Option<bool> {
        let (b, fits) = self.fits.as_ref()?;
        (*b == box_bits(aabb) && self.holds(blocks)).then_some(*fits)
    }
}
