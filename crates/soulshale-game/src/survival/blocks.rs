//! What survival needs to know about blocks: tags, fluids, suffocation and the blocks an entity
//! touches (Vanilla's `EntityFluidInteraction`, `Entity.isInWall`, `checkInsideBlocks`).

use soulshale_base::{Aabb, BlockPos, Direction, Vec3};
use soulshale_data::block::property::{AGE, EXTENDED, LIT, THICKNESS, VERTICAL_DIRECTION};
use soulshale_data::block::values::DripstoneThickness;
use soulshale_data::block::{BlockId, BlockState, flags};
use soulshale_data::fluid::FluidState;

/// Block state access of a world. `None` outside loaded chunks.
pub trait BlockAccess {
    /// The block state at `pos`.
    fn block_state(&self, pos: BlockPos) -> Option<BlockState>;
    /// A number that stays the same while every block state reads the same
    /// ([`soulshale_world::chunks::Chunks::change_epoch`]); `None` when that cannot be told.
    fn stamp(&self) -> Option<u64> {
        None
    }
    /// The collision boxes (relative to `pos`) of the moving piston at `pos`, from its block
    /// entity; none without one or without access to block entities. Returns their cell grid
    /// (see [`crate::block::piston::collision_grid`]).
    fn moving_piston_boxes(
        &self,
        _pos: BlockPos,
        _out: &mut Vec<[f64; 6]>,
    ) -> Option<&'static soulshale_data::block::CollisionGrid> {
        None
    }
    /// [`BlockAccess::block_state`] of every position in the box from `min` to `max`
    /// (inclusive) in X, then Z, then Y order (Y varies fastest).
    fn block_states_in(&self, min: BlockPos, max: BlockPos, f: &mut dyn FnMut(Option<BlockState>)) {
        for x in min.x..=max.x {
            for z in min.z..=max.z {
                for y in min.y..=max.y {
                    f(self.block_state(BlockPos::new(x, y, z)));
                }
            }
        }
    }
}

/// Per-block facts from the data packs' block tags and special blocks.
#[derive(Clone, Debug, Default)]
pub struct BlockFacts {
    causes_suffocation: Vec<bool>,
    climbable: Vec<bool>,
    trapdoor: Vec<bool>,
    /// `minecraft:fluid` registry ids of water (still and flowing).
    water: [u16; 2],
    /// `minecraft:fluid` registry ids of lava (still and flowing).
    lava: [u16; 2],
}

/// Blocks with own behaviour.
mod special {
    use soulshale_data::block::{BlockId, ids};

    pub const FIRE: BlockId = ids::FIRE;
    pub const SOUL_FIRE: BlockId = ids::SOUL_FIRE;
    pub const MAGMA_BLOCK: BlockId = ids::MAGMA_BLOCK;
    pub const BUBBLE_COLUMN: BlockId = ids::BUBBLE_COLUMN;
    pub const HAY_BLOCK: BlockId = ids::HAY_BLOCK;
    pub const SLIME_BLOCK: BlockId = ids::SLIME_BLOCK;
    pub const HONEY_BLOCK: BlockId = ids::HONEY_BLOCK;
    pub const POINTED_DRIPSTONE: BlockId = ids::POINTED_DRIPSTONE;
    /// Blocks whose `isSuffocating` is `always`.
    pub const ALWAYS_SUFFOCATING: [BlockId; 4] =
        [ids::FARMLAND, ids::SOUL_SAND, ids::DIRT_PATH, ids::MUD];
}

/// Blocks whose `isSuffocating` is `never` though they are in `#causes_suffocation` with a
/// full cube: glass (plain, stained and tinted), leaves, mangrove roots, copper grates and the
/// moving piston.
pub fn never_suffocating(block: BlockId) -> bool {
    let name = block.info().name;
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    matches!(
        name,
        "glass" | "tinted_glass" | "mangrove_roots" | "moving_piston"
    ) || name.ends_with("_stained_glass")
        || name.ends_with("_leaves")
        || name.ends_with("copper_grate")
}

/// `Block.getBounceRestitution`: slime blocks, beds and shelf mushrooms bounce entities that
/// land on them.
pub fn bounce_restitution(block: BlockId) -> f32 {
    use soulshale_data::block::BlockKind;
    if block == special::SLIME_BLOCK {
        1.0
    } else if matches!(
        block.info().kind,
        BlockKind::BedBlock | BlockKind::ShelfMushroomBlock
    ) {
        0.75
    } else {
        0.0
    }
}

/// How a block reacts to an entity landing on it (`Block.fallOn`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Landing {
    /// `causeFallDamage(fallDistance, multiplier, fall)`.
    Fall(f32),
    /// Slime: no damage unless the entity suppresses the bounce (sneaks).
    Slime,
    /// Honey: damage times 0.2 and the slide sound.
    Honey,
    /// A pointed dripstone tip pointing up: `causeFallDamage(fallDistance + 2.5, 2.0, stalagmite)`.
    Stalagmite,
    /// Beds and shelf mushrooms (`fallDistanceReduction` 0.5): half the fall distance.
    Bed,
    /// Farmland: living entities may trample it (`FarmlandBlock.fallOn`), then a normal fall.
    Farmland,
    /// Powder snow: no damage, only the fall sound of falls from 4 blocks.
    PowderSnow,
}

/// [`BlockFacts::without_tags`], built once: water and lava for the entities that need no
/// block tags (experience orbs, arrows, primed TNT).
pub fn fluid_facts() -> &'static BlockFacts {
    static FACTS: std::sync::OnceLock<BlockFacts> = std::sync::OnceLock::new();
    FACTS.get_or_init(BlockFacts::without_tags)
}

impl BlockFacts {
    /// Facts from the ids of three block tags and the fluid registry ids of water and lava.
    pub fn new(
        causes_suffocation: &[u32],
        climbable: &[u32],
        trapdoors: &[u32],
        water: [u16; 2],
        lava: [u16; 2],
    ) -> BlockFacts {
        let set = |ids: &[u32]| {
            let mut v = vec![false; soulshale_data::block::BLOCK_COUNT];
            for &id in ids {
                if let Some(slot) = usize::try_from(id).ok().and_then(|i| v.get_mut(i)) {
                    *slot = true;
                }
            }
            v
        };
        BlockFacts {
            causes_suffocation: set(causes_suffocation),
            climbable: set(climbable),
            trapdoor: set(trapdoors),
            water,
            lava,
        }
    }

    /// Facts without tags, for servers without data packs: water and lava by Vanilla's ids.
    pub fn without_tags() -> BlockFacts {
        let fluid = |name: &str| soulshale_data::registry::FLUID.id(name).unwrap_or(u16::MAX);
        BlockFacts::new(
            &[],
            &[],
            &[],
            [fluid("minecraft:water"), fluid("minecraft:flowing_water")],
            [fluid("minecraft:lava"), fluid("minecraft:flowing_lava")],
        )
    }

    /// [`without_tags`](Self::without_tags), built once: enough for what only needs water and
    /// lava (`EntityFluidInteraction` of entities outside the mob tick).
    pub fn fluids_only() -> &'static BlockFacts {
        static FACTS: std::sync::OnceLock<BlockFacts> = std::sync::OnceLock::new();
        FACTS.get_or_init(BlockFacts::without_tags)
    }

    fn has(v: &[bool], block: BlockId) -> bool {
        v.get(usize::from(block.0)).copied().unwrap_or(false)
    }

    /// `#minecraft:climbable`.
    pub fn is_climbable(&self, block: BlockId) -> bool {
        Self::has(&self.climbable, block)
    }

    /// Entity.isStateClimbable for movement sounds and vibrations.
    pub(crate) fn step_climbable(&self, block: BlockId) -> bool {
        self.is_climbable(block) || block == soulshale_data::block::ids::POWDER_SNOW
    }

    /// `#minecraft:trapdoors`.
    pub fn is_trapdoor(&self, block: BlockId) -> bool {
        Self::has(&self.trapdoor, block)
    }

    /// Whether a fluid state is water (`FluidTags.WATER`).
    pub fn is_water(&self, fluid: FluidState) -> bool {
        !fluid.is_empty() && self.water.contains(&fluid.info().fluid)
    }

    /// Whether a fluid state is lava (`FluidTags.LAVA`).
    pub fn is_lava(&self, fluid: FluidState) -> bool {
        !fluid.is_empty() && self.lava.contains(&fluid.info().fluid)
    }

    /// `BlockState.isSuffocating`: in `#causes_suffocation` with a full collision cube, or one
    /// of the always suffocating blocks; a piston only while retracted.
    pub fn is_suffocating(&self, state: BlockState) -> bool {
        let block = state.block();
        if special::ALWAYS_SUFFOCATING.contains(&block) {
            return true;
        }
        if block == soulshale_data::block::ids::PISTON
            || block == soulshale_data::block::ids::STICKY_PISTON
        {
            return state.get(EXTENDED) == Some(false);
        }
        Self::has(&self.causes_suffocation, block)
            && state.has(flags::COLLISION_FULL_BLOCK)
            && !never_suffocating(block)
    }

    /// `Block.fallOn` of a block.
    pub fn landing(&self, state: BlockState) -> Landing {
        let block = state.block();
        if block == special::HAY_BLOCK {
            Landing::Fall(0.2)
        } else if block == special::SLIME_BLOCK {
            Landing::Slime
        } else if block == special::HONEY_BLOCK {
            Landing::Honey
        } else if (block == special::POINTED_DRIPSTONE
            || block == soulshale_data::block::ids::ICICLE)
            && state.get(VERTICAL_DIRECTION) == Some(Direction::Up)
            && state.get(THICKNESS) == Some(DripstoneThickness::Tip)
        {
            Landing::Stalagmite
        } else if block == soulshale_data::block::ids::FARMLAND {
            Landing::Farmland
        } else if block == soulshale_data::block::ids::POWDER_SNOW {
            Landing::PowderSnow
        } else if bounce_restitution(block) > 0.0 && block != special::SLIME_BLOCK {
            Landing::Bed
        } else {
            Landing::Fall(1.0)
        }
    }

    /// `MagmaBlock.stepOn` hurts.
    pub fn is_hot_floor(&self, state: BlockState) -> bool {
        state.block() == special::MAGMA_BLOCK
    }

    /// The fire damage of a fire block (`BaseFireBlock.fireDamage`).
    pub fn fire_damage(&self, state: BlockState) -> Option<f32> {
        match state.block() {
            special::FIRE => Some(1.0),
            special::SOUL_FIRE => Some(2.0),
            _ => None,
        }
    }

    /// `Blocks.BUBBLE_COLUMN`.
    pub fn is_bubble_column(&self, state: BlockState) -> bool {
        state.block() == special::BUBBLE_COLUMN
    }
}

/// `FluidState.getHeight`: full when the same fluid is above, else its own height.
pub(super) fn fluid_height(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    pos: BlockPos,
    fluid: FluidState,
) -> f32 {
    let above = blocks
        .block_state(BlockPos::new(pos.x, pos.y.saturating_add(1), pos.z))
        .map_or(FluidState::EMPTY, BlockState::fluid_state);
    let same = (facts.is_water(fluid) && facts.is_water(above))
        || (facts.is_lava(fluid) && facts.is_lava(above));
    if same { 1.0 } else { fluid.info().own_height }
}

/// `FluidState.getHeightForCamera`: a source under a sturdy bottom face counts as full.
fn fluid_height_for_camera(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    pos: BlockPos,
    fluid: FluidState,
) -> f32 {
    if fluid.info().source {
        let above = blocks.block_state(BlockPos::new(pos.x, pos.y.saturating_add(1), pos.z));
        // Bit 0 of `sturdy_full` is the down face.
        if above.is_some_and(|s| s.misc().sturdy_full & 1 != 0) {
            return 1.0;
        }
    }
    fluid_height(blocks, facts, pos, fluid)
}

/// The result of `EntityFluidInteraction.update` for water and lava.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FluidContact {
    /// Height of the water above the box bottom (`getFluidHeight(WATER)`).
    pub water_height: f64,
    pub lava_height: f64,
    pub eye_in_water: bool,
    pub eye_in_lava: bool,
}

impl FluidContact {
    /// `isInFluid(WATER)`.
    pub fn in_water(&self) -> bool {
        self.water_height > 0.0
    }

    /// `isInFluid(LAVA)`.
    pub fn in_lava(&self) -> bool {
        self.lava_height > 0.0
    }

    /// Whether `EntityFluidInteraction` keeps a fluid tracker after this update: the entity
    /// touches a fluid or has its eyes in one (the tracker survives the next update too).
    pub fn tracked(&self) -> bool {
        self.in_water() || self.in_lava() || self.eye_in_water || self.eye_in_lava
    }
}

fn floor(v: f64) -> i32 {
    soulshale_base::math::floor(v)
}

/// `Mth.ceil`.
fn ceil(v: f64) -> i32 {
    let f = floor(v);
    if f64::from(f) < v {
        f.saturating_add(1)
    } else {
        f
    }
}

/// `EntityFluidInteraction.update` for an entity with bounding box `aabb` and eyes at
/// `eye`. Unloaded chunks around the box mean no contact.
pub fn fluid_contact(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    aabb: Aabb,
    eye: Vec3,
) -> FluidContact {
    fluid_contact_in(blocks, facts, aabb.min_y, interaction_box(aabb), eye)
}

/// `Entity.getFluidInteractionBox` of an entity without a vehicle: its box shrunk by 0.001.
pub fn interaction_box(aabb: Aabb) -> Aabb {
    aabb.inflate(-0.001, -0.001, -0.001)
}

/// [`fluid_contact`] in the fluid interaction box `b` of an entity whose bounding box starts
/// at `min_y` (the fluid heights are measured from there).
pub fn fluid_contact_in(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    min_y: f64,
    b: Aabb,
    eye: Vec3,
) -> FluidContact {
    let mut out = FluidContact::default();
    let (x0, y0, z0) = (floor(b.min_x), floor(b.min_y), floor(b.min_z));
    let (x1, y1, z1) = (
        ceil(b.max_x).saturating_sub(1),
        ceil(b.max_y).saturating_sub(1),
        ceil(b.max_z).saturating_sub(1),
    );
    let (eye_x, eye_z) = (floor(eye.x), floor(eye.z));
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let pos = BlockPos::new(x, y, z);
                let Some(state) = blocks.block_state(pos) else {
                    return FluidContact::default();
                };
                let fluid = state.fluid_state();
                if fluid.is_empty() {
                    continue;
                }
                let water = facts.is_water(fluid);
                let lava = facts.is_lava(fluid);
                if !water && !lava {
                    continue;
                }
                let bottom = f64::from(y);
                let top = bottom + f64::from(fluid_height(blocks, facts, pos, fluid));
                if top < b.min_y {
                    continue;
                }
                let eyes = x == eye_x
                    && z == eye_z
                    && eye.y >= bottom
                    && eye.y
                        <= bottom + f64::from(fluid_height_for_camera(blocks, facts, pos, fluid));
                let height = top - min_y;
                if water {
                    out.water_height = out.water_height.max(height);
                    out.eye_in_water |= eyes;
                } else {
                    out.lava_height = out.lava_height.max(height);
                    out.eye_in_lava |= eyes;
                }
            }
        }
    }
    out
}

/// The block cells a box touches (`BlockPos.betweenClosed` of its floored corners).
fn cells(aabb: Aabb) -> impl Iterator<Item = BlockPos> {
    let (x0, y0, z0) = (floor(aabb.min_x), floor(aabb.min_y), floor(aabb.min_z));
    let (x1, y1, z1) = (floor(aabb.max_x), floor(aabb.max_y), floor(aabb.max_z));
    (x0..=x1).flat_map(move |x| {
        (y0..=y1).flat_map(move |y| (z0..=z1).map(move |z| BlockPos::new(x, y, z)))
    })
}

/// Whether one of the collision boxes of `state` at `pos` intersects `aabb`.
fn collides(state: BlockState, pos: BlockPos, aabb: &Aabb) -> bool {
    let (px, py, pz) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    state.collision_shape().iter().any(|b| {
        let shape = Aabb {
            min_x: px + b[0],
            min_y: py + b[1],
            min_z: pz + b[2],
            max_x: px + b[3],
            max_y: py + b[4],
            max_z: pz + b[5],
        };
        shape.intersects(aabb)
    })
}

/// `Entity.isInWall` for an entity of `width` with eyes at `eye`.
pub fn is_in_wall(blocks: &dyn BlockAccess, facts: &BlockFacts, eye: Vec3, width: f32) -> bool {
    let half = f64::from(width * 0.8) / 2.0;
    let eye_box = Aabb {
        min_x: eye.x - half,
        min_y: eye.y - 5.0e-7,
        min_z: eye.z - half,
        max_x: eye.x + half,
        max_y: eye.y + 5.0e-7,
        max_z: eye.z + half,
    };
    cells(eye_box).any(|pos| {
        blocks.block_state(pos).is_some_and(|state| {
            !state.is_air() && facts.is_suffocating(state) && collides(state, pos, &eye_box)
        })
    })
}

/// The effects one step of the way collected (`InsideBlockEffectApplier.StepBasedCollector`).
/// They apply in this order: `FREEZE`, `CLEAR_FREEZE`, `FIRE_IGNITE` and the fire damage,
/// `LAVA_IGNITE` and `lavaHurt`, what runs before `EXTINGUISH` (melting powder snow, the
/// cauldron), `EXTINGUISH`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StepEffects {
    /// `FREEZE` (powder snow).
    pub freeze: bool,
    /// `CLEAR_FREEZE` (fire, lava cauldrons).
    pub clear_freeze: bool,
    /// `FIRE_IGNITE` with the highest fire damage of the fire blocks touched
    /// (`BaseFireBlock.entityInside`).
    pub fire: Option<f32>,
    /// Number of fire blocks touched.
    pub fire_blocks: u8,
    /// The first fire block touched (Bukkit's `EntityCombustByBlockEvent`).
    pub fire_pos: Option<BlockPos>,
    /// `LAVA_IGNITE`: number of lava fluid blocks and lava cauldrons touched.
    pub lava_blocks: u8,
    /// The first lava block or lava cauldron touched.
    pub lava_pos: Option<BlockPos>,
    /// The first powder snow block touched: a burning entity melts it before the fire goes
    /// out (`runBefore(EXTINGUISH)`).
    pub melt_snow: Option<BlockPos>,
    /// The first water or powder snow cauldron touched: a burning entity takes a level of
    /// it before the fire goes out (`LayeredCauldronBlock.entityInside`).
    pub cauldron: Option<BlockPos>,
    /// `EXTINGUISH` (water, powder snow, filled cauldrons).
    pub extinguish: bool,
}

/// What an entity touches on its way (the effects of `checkInsideBlocks`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Inside {
    /// `CactusBlock.entityInside`.
    pub cactus: bool,
    /// `SweetBerryBushBlock.entityInside`: a bush touched, and whether one of them is grown
    /// (`age != 0`, it hurts entities that move).
    pub berry_bush: Option<bool>,
    /// `CampfireBlock.entityInside`: the damage of the first lit campfire (soul campfires
    /// hurt twice as much).
    pub campfire: Option<f32>,
    /// `WitherRoseBlock.entityInside`.
    pub wither_rose: bool,
    /// `EyeblossomBlock.entityInside`: an eyeblossom that attracts bees (`Bee.attractsBees`).
    pub eyeblossom: bool,
    /// `PowderSnowBlock.entityInside`: the first powder snow block touched.
    pub powder_snow: Option<BlockPos>,
    /// `WebBlock.entityInside`.
    pub cobweb: bool,
    /// `visitedFluidDuringMovement` of water (26.4): the fall distance multiplier becomes 0.
    pub water_visited: bool,
    steps: [StepEffects; Inside::STEPS],
    step_count: u8,
}

impl Inside {
    /// Steps with effects kept apart; the effects of later ones join the last.
    const STEPS: usize = 4;

    /// The collected effects, step by step in the order they apply.
    pub fn steps(&self) -> &[StepEffects] {
        &self.steps[..usize::from(self.step_count)]
    }

    /// Fire or lava touched on the way.
    pub fn burns(&self) -> bool {
        self.steps()
            .iter()
            .any(|s| s.fire.is_some() || s.lava_blocks > 0)
    }

    /// `flushStep`: the effects of a finished step.
    fn flush(&mut self, step: StepEffects) {
        if step == StepEffects::default() {
            return;
        }
        let count = usize::from(self.step_count);
        if count < Inside::STEPS {
            self.steps[count] = step;
            self.step_count += 1;
            return;
        }
        let last = &mut self.steps[Inside::STEPS - 1];
        last.freeze |= step.freeze;
        last.clear_freeze |= step.clear_freeze;
        last.fire = match (last.fire, step.fire) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        last.fire_blocks = last.fire_blocks.saturating_add(step.fire_blocks);
        last.lava_blocks = last.lava_blocks.saturating_add(step.lava_blocks);
        last.fire_pos = last.fire_pos.or(step.fire_pos);
        last.lava_pos = last.lava_pos.or(step.lava_pos);
        last.melt_snow = last.melt_snow.or(step.melt_snow);
        last.cauldron = last.cauldron.or(step.cauldron);
        last.extinguish |= step.extinguish;
    }
}

/// [`inside_blocks`] worked out ahead: what it gives and every cell of the walk (the blocks
/// `each` sees are those `in_block`; [`inside_of_cells`] collects them again).
pub type InsideAhead = super::inside::WalkAhead<(Inside, Vec<super::inside::Cell>)>;

/// [`inside_blocks`] of `movements` finished at `pos` ([`super::inside::finish`]) into `out`,
/// read-only and on any thread; [`super::inside::WalkAhead::get`] hands it to the tick.
pub fn inside_blocks_ahead(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    dims: soulshale_world::entity::Dimensions,
    fast_fall: bool,
    movements: &[super::inside::Movement],
    pos: soulshale_base::Vec3,
    out: &mut InsideAhead,
) {
    if let Some((path, (inside, cells))) = out.start(blocks, dims, fast_fall, movements, pos) {
        cells.clear();
        walk_cells(blocks, facts, dims, fast_fall, path, cells);
        *inside = inside_of_cells(facts, cells, None, |_| {});
    }
}

/// The blocks an entity of the size `dims` is inside on the movements of a tick
/// ([`super::inside`]), each block once; `each` sees every block whose `entityInside` runs.
pub fn inside_blocks(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    dims: soulshale_world::entity::Dimensions,
    fast_fall: bool,
    movements: &[super::inside::Movement],
    mut each: impl FnMut(&super::inside::Cell),
) -> Inside {
    let walker = super::inside::Walker {
        blocks,
        facts: Some(facts),
        dims,
        fast_fall,
    };
    let mut fold = Fold::default();
    walker.walk(movements, |cell| {
        fold.cell(facts, cell, true, &mut each);
        true
    });
    fold.finish()
}

/// Whether the block of `state` has an `entityInside` of its own that [`inside_blocks`] works
/// out rather than a `Level` behaviour: fire, cactus, cobwebs, sweet berry bushes, powder
/// snow, honey, bubble columns, wither roses, campfires, eyeblossoms and crops. Paper's
/// `EntityInsideBlockEvent` of these fires in [`inside_blocks_vetoed`], of the others in
/// `Level::entity_inside`.
pub fn acts_inside(state: BlockState) -> bool {
    use soulshale_block::{Class, class_of_block};
    use soulshale_data::block::BlockKind as K;
    matches!(
        state.block().info().kind,
        K::FireBlock
            | K::SoulFireBlock
            | K::CactusBlock
            | K::WebBlock
            | K::SweetBerryBushBlock
            | K::PowderSnowBlock
            | K::HoneyBlock
            | K::BubbleColumnBlock
            | K::WitherRoseBlock
            | K::CampfireBlock
            | K::EyeblossomBlock
    ) || matches!(
        class_of_block(state.block()),
        Class::Crop | Class::PitcherCrop
    )
}

/// [`inside_blocks`] behind Paper's `EntityInsideBlockEvent`: the way is walked first, then
/// `veto` decides, in the order the entity meets them, about every block of [`acts_inside`]
/// (`false`: cancelled), and only then are the effects collected. A cancelled block adds no
/// effect and is not passed to `each`; its fluid still acts. Blocks `veto` changes count from
/// the next walk on. Unlike Vanilla, where some blocks act at once, every decision of the
/// way comes before its effects.
pub fn inside_blocks_vetoed(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    dims: soulshale_world::entity::Dimensions,
    fast_fall: bool,
    movements: &[super::inside::Movement],
    veto: &mut dyn FnMut(&super::inside::Cell) -> bool,
    each: impl FnMut(&super::inside::Cell),
) -> Inside {
    let mut cells = Vec::new();
    walk_cells(blocks, facts, dims, fast_fall, movements, &mut cells);
    inside_of_cells(facts, &cells, Some(veto), each)
}

/// The walk of a tick for an entity of the size `dims` and its fall (`fast_fall`): the one
/// worked out `ahead` where it stands for this walk ([`super::inside::WalkAhead::get`]), else
/// walked now; behind `veto` where it is set ([`inside_blocks_vetoed`]).
pub fn inside_walk(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    (dims, fast_fall): (soulshale_world::entity::Dimensions, bool),
    movements: &[super::inside::Movement],
    ahead: Option<&(Inside, Vec<super::inside::Cell>)>,
    mut veto: Option<impl FnMut(&super::inside::Cell) -> bool>,
    mut each: impl FnMut(&super::inside::Cell),
) -> Inside {
    let veto = veto
        .as_mut()
        .map(|v| v as &mut dyn FnMut(&super::inside::Cell) -> bool);
    match (ahead, veto) {
        (Some((inside, cells)), None) => {
            cells.iter().filter(|c| c.in_block).for_each(&mut each);
            *inside
        }
        (Some((_, cells)), veto) => inside_of_cells(facts, cells, veto, each),
        (None, Some(veto)) => {
            inside_blocks_vetoed(blocks, facts, dims, fast_fall, movements, veto, each)
        }
        (None, None) => inside_blocks(blocks, facts, dims, fast_fall, movements, each),
    }
}

/// Every cell of the walk of `movements` ([`super::inside::Walker::walk`]) into `out`.
fn walk_cells(
    blocks: &dyn BlockAccess,
    facts: &BlockFacts,
    dims: soulshale_world::entity::Dimensions,
    fast_fall: bool,
    movements: &[super::inside::Movement],
    out: &mut Vec<super::inside::Cell>,
) {
    let walker = super::inside::Walker {
        blocks,
        facts: Some(facts),
        dims,
        fast_fall,
    };
    walker.walk(movements, |cell| {
        out.push(*cell);
        true
    });
}

/// The effects of the cells of a walk ([`InsideAhead`]); with a `veto`, it decides about
/// every block of [`acts_inside`] first ([`inside_blocks_vetoed`]).
pub fn inside_of_cells(
    facts: &BlockFacts,
    cells: &[super::inside::Cell],
    veto: Option<&mut dyn FnMut(&super::inside::Cell) -> bool>,
    mut each: impl FnMut(&super::inside::Cell),
) -> Inside {
    let mut fold = Fold::default();
    match veto {
        None => {
            for cell in cells {
                fold.cell(facts, cell, true, &mut each);
            }
        }
        Some(veto) => {
            let allowed: Vec<bool> = cells
                .iter()
                .map(|c| !(c.in_block && acts_inside(c.state)) || veto(c))
                .collect();
            for (cell, ok) in cells.iter().zip(allowed) {
                fold.cell(facts, cell, ok, &mut each);
            }
        }
    }
    fold.finish()
}

/// [`Inside`] being collected over the cells of a walk.
#[derive(Default)]
struct Fold {
    out: Inside,
    step: StepEffects,
    /// `advanceStep`: effects of one step apply together.
    last_step: Option<i32>,
}

impl Fold {
    /// The effects of `cell`; those of its block only if `block_acts`.
    fn cell(
        &mut self,
        facts: &BlockFacts,
        cell: &super::inside::Cell,
        block_acts: bool,
        each: &mut impl FnMut(&super::inside::Cell),
    ) {
        if self.last_step != Some(cell.step) {
            self.last_step = Some(cell.step);
            self.out.flush(std::mem::take(&mut self.step));
        }
        if cell.in_block && block_acts {
            self.block(facts, cell);
            each(cell);
        }
        if cell.in_fluid {
            let step = &mut self.step;
            let fluid = cell.state.fluid_state();
            if facts.is_lava(fluid) {
                // `LavaFluid.entityInside`.
                step.clear_freeze = true;
                step.lava_blocks = step.lava_blocks.saturating_add(1);
                step.lava_pos.get_or_insert(cell.pos);
            } else if facts.is_water(fluid) {
                step.extinguish = true;
                self.out.water_visited = true;
            }
        }
    }

    /// `entityInside` of the block of `cell`.
    fn block(&mut self, facts: &BlockFacts, cell: &super::inside::Cell) {
        let (out, step) = (&mut self.out, &mut self.step);
        let (state, pos) = (cell.state, cell.pos);
        let block = state.block();
        if block == soulshale_data::block::ids::LAVA_CAULDRON {
            // `LavaCauldronBlock.entityInside`: `LAVA_IGNITE` and `lavaHurt`.
            step.clear_freeze = true;
            step.lava_blocks = step.lava_blocks.saturating_add(1);
            step.lava_pos.get_or_insert(pos);
        } else if block == soulshale_data::block::ids::WATER_CAULDRON
            || block == soulshale_data::block::ids::POWDER_SNOW_CAULDRON
        {
            step.extinguish = true;
            step.cauldron.get_or_insert(pos);
        }
        match block.info().kind {
            soulshale_data::block::BlockKind::CactusBlock => out.cactus = true,
            soulshale_data::block::BlockKind::SweetBerryBushBlock => {
                let grown = state.get(AGE).unwrap_or(0) != 0;
                out.berry_bush = Some(out.berry_bush.unwrap_or(false) || grown);
            }
            soulshale_data::block::BlockKind::CampfireBlock if state.flag(LIT) => {
                let damage = if block == soulshale_data::block::ids::SOUL_CAMPFIRE {
                    2.0
                } else {
                    1.0
                };
                out.campfire.get_or_insert(damage);
            }
            soulshale_data::block::BlockKind::WitherRoseBlock => out.wither_rose = true,
            soulshale_data::block::BlockKind::EyeblossomBlock => {
                out.eyeblossom |= crate::mob::fam::wildlife::bee::attracts_bees(state);
            }
            soulshale_data::block::BlockKind::PowderSnowBlock => {
                out.powder_snow.get_or_insert(pos);
                step.melt_snow.get_or_insert(pos);
                step.freeze = true;
                step.extinguish = true;
            }
            soulshale_data::block::BlockKind::WebBlock => out.cobweb = true,
            _ => {}
        }
        if let Some(damage) = facts.fire_damage(state) {
            step.clear_freeze = true;
            step.fire = Some(step.fire.map_or(damage, |d| d.max(damage)));
            step.fire_blocks = step.fire_blocks.saturating_add(1);
            step.fire_pos.get_or_insert(pos);
        }
    }

    /// The collected effects.
    fn finish(mut self) -> Inside {
        self.out.flush(self.step);
        self.out
    }
}

/// The first portal block of each kind an entity's box touches on its way (`entityInside` of
/// the portal blocks): nether portals and End gateways fill their block, End portals only the
/// slab between 6 and 12 pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InsidePortals {
    pub nether: Option<BlockPos>,
    pub end: Option<BlockPos>,
    pub gateway: Option<BlockPos>,
}

/// The box [`inside_portals`] reads the blocks of.
fn portal_box(swept: Aabb) -> Aabb {
    Aabb {
        min_x: swept.min_x + 1.0e-5,
        min_y: swept.min_y + 1.0e-5,
        min_z: swept.min_z + 1.0e-5,
        max_x: swept.max_x - 1.0e-5,
        max_y: swept.max_y - 1.0e-5,
        max_z: swept.max_z - 1.0e-5,
    }
}

/// The box of blocks (min and max, inclusive) [`inside_portals`] reads for `swept`.
pub fn portal_cells(swept: Aabb) -> (BlockPos, BlockPos) {
    let b = portal_box(swept);
    (
        BlockPos::new(floor(b.min_x), floor(b.min_y), floor(b.min_z)),
        BlockPos::new(floor(b.max_x), floor(b.max_y), floor(b.max_z)),
    )
}

/// Whether a portal block ([`inside_portals`]) may be in the sections of `swept`'s blocks
/// by their palettes; `false` only if none can be there.
pub fn portal_may_be_in(chunks: &soulshale_world::chunks::ChunkView<'_>, swept: Aabb) -> bool {
    use soulshale_data::block::ids;
    let b = portal_box(swept);
    let (x0, y0, z0) = (
        floor(b.min_x) >> 4,
        floor(b.min_y) >> 4,
        floor(b.min_z) >> 4,
    );
    let (x1, y1, z1) = (
        floor(b.max_x) >> 4,
        floor(b.max_y) >> 4,
        floor(b.max_z) >> 4,
    );
    let portal = |s: u16| {
        let block = BlockState(s).block();
        block == ids::NETHER_PORTAL || block == ids::END_GATEWAY || block == ids::END_PORTAL
    };
    (x0..=x1).any(|cx| {
        (z0..=z1).any(|cz| {
            (y0..=y1).any(|sy| {
                // Outside full chunks and the build height the reads give (void) air.
                chunks
                    .section_may_contain(soulshale_base::ChunkPos::new(cx, cz), sy, portal)
                    .unwrap_or(false)
            })
        })
    })
}

/// The box an entity covered on its way this tick: its box `now` and the one it had (`last`).
pub fn swept_box(now: Aabb, last: Option<Aabb>) -> Aabb {
    let Some(last) = last else {
        return now;
    };
    Aabb {
        min_x: now.min_x.min(last.min_x),
        min_y: now.min_y.min(last.min_y),
        min_z: now.min_z.min(last.min_z),
        max_x: now.max_x.max(last.max_x),
        max_y: now.max_y.max(last.max_y),
        max_z: now.max_z.max(last.max_z),
    }
}

/// The portal blocks inside `swept`, the box an entity covered on its way this tick.
pub fn inside_portals(blocks: &dyn BlockAccess, swept: Aabb) -> InsidePortals {
    use soulshale_data::block::ids;
    let b = portal_box(swept);
    let mut out = InsidePortals::default();
    for pos in cells(b) {
        let Some(state) = blocks.block_state(pos) else {
            continue;
        };
        let block = state.block();
        if block == ids::NETHER_PORTAL {
            out.nether.get_or_insert(pos);
        } else if block == ids::END_GATEWAY {
            out.gateway.get_or_insert(pos);
        } else if block == ids::END_PORTAL {
            let y = f64::from(pos.y);
            if b.min_y < y + 0.75 && b.max_y > y + 0.375 {
                out.end.get_or_insert(pos);
            }
        }
    }
    out
}
