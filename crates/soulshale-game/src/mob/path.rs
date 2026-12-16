//! Path finding like Vanilla's `PathFinder` with the `WalkNodeEvaluator`: A* over block
//! nodes with path type costs, jumping up one block, falling down to the ground and diagonal
//! moves.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_base::hash::FxHashMap;
use soulshale_base::math::floor;
use soulshale_base::random::LegacyRandom;
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_data::block::BlockState;

use super::physics::Blocks;

mod block_types;
mod swim_fly;
mod walk;
pub use block_types::*;
pub use swim_fly::*;

/// `PathType` with its default malus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PathType {
    Blocked,
    Open,
    Walkable,
    WalkableDoor,
    DropDown,
    PowderSnow,
    OnTopOfPowderSnow,
    Fence,
    Lava,
    Water,
    WaterBorder,
    Rail,
    UnpassableRail,
    FireInNeighbor,
    Fire,
    DamagingInNeighbor,
    Damaging,
    DoorOpen,
    DoorWoodClosed,
    DoorIronClosed,
    Breach,
    Leaves,
    Sticky,
    AvoidInAir,
    DamageCautious,
    OnTopOfDropDown,
    BigMobsCloseToDanger,
}

impl PathType {
    /// `getMalus()`: the default cost.
    pub fn malus(self) -> f32 {
        use PathType::{
            BigMobsCloseToDanger, Blocked, Breach, Damaging, DamagingInNeighbor, DoorIronClosed,
            DoorWoodClosed, Fence, Fire, FireInNeighbor, Lava, Leaves, PowderSnow, Sticky,
            UnpassableRail, Water, WaterBorder,
        };
        match self {
            Blocked | PowderSnow | Fence | Lava | UnpassableRail | Damaging | DoorWoodClosed
            | DoorIronClosed | Leaves => -1.0,
            Water | WaterBorder | FireInNeighbor | DamagingInNeighbor | Sticky => 8.0,
            Fire => 16.0,
            Breach | BigMobsCloseToDanger => 4.0,
            _ => 0.0,
        }
    }

    fn from_u8(v: u8) -> PathType {
        // Only values written by `state_type` are stored.
        use PathType::{
            AvoidInAir, BigMobsCloseToDanger, Blocked, Breach, DamageCautious, Damaging,
            DamagingInNeighbor, DoorIronClosed, DoorOpen, DoorWoodClosed, DropDown, Fence, Fire,
            FireInNeighbor, Lava, Leaves, OnTopOfDropDown, OnTopOfPowderSnow, Open, PowderSnow,
            Rail, Sticky, UnpassableRail, Walkable, WalkableDoor, Water, WaterBorder,
        };
        const ALL: [PathType; 27] = [
            Blocked,
            Open,
            Walkable,
            WalkableDoor,
            DropDown,
            PowderSnow,
            OnTopOfPowderSnow,
            Fence,
            Lava,
            Water,
            WaterBorder,
            Rail,
            UnpassableRail,
            FireInNeighbor,
            Fire,
            DamagingInNeighbor,
            Damaging,
            DoorOpen,
            DoorWoodClosed,
            DoorIronClosed,
            Breach,
            Leaves,
            Sticky,
            AvoidInAir,
            DamageCautious,
            OnTopOfDropDown,
            BigMobsCloseToDanger,
        ];
        ALL.get(usize::from(v)).copied().unwrap_or(Blocked)
    }
}

/// The node evaluator of a search (`NodeEvaluator` subclasses).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Evaluator {
    /// `WalkNodeEvaluator`.
    #[default]
    Walk,
    /// `SwimNodeEvaluator(allowBreaching)`.
    Swim { breaching: bool },
    /// `FlyNodeEvaluator`.
    Fly,
    /// `AmphibiousNodeEvaluator(prefersShallowSwimming)`; `frog` is the frog's evaluator
    /// (`#frog_prefer_jump_to` blocks count as open, the start in water is the box bottom).
    Amphibious { prefers_shallow: bool, frog: bool },
}

/// What the path finder needs to know about the mob.
#[derive(Clone, Copy, Debug)]
pub struct PathMob {
    /// The node evaluator.
    pub evaluator: Evaluator,
    /// `canWalkOverFences`.
    pub can_walk_over_fences: bool,
    /// `canStandOnFluid(lava)` (striders).
    pub stands_on_lava: bool,
    /// `level.getSeaLevel()` (shallow swimming).
    pub sea_level: i32,
    pub pos: Vec3,
    pub aabb: Aabb,
    pub width: f32,
    pub height: f32,
    pub on_ground: bool,
    pub max_up_step: f32,
    pub max_fall_distance: i32,
    /// `isInFloatableFluid` (water).
    pub in_water: bool,
    pub can_float: bool,
    pub can_open_doors: bool,
    pub can_pass_doors: bool,
    /// The creaking heart a creaking keeps near (`Creaking.HomeNodeEvaluator`): blocks more
    /// than 32 blocks from it are blocked unless the mob is even farther.
    pub home: Option<BlockPos>,
    /// The warden's path finder: the step cost between nodes ignores Y
    /// (`Node.distanceToXZ` in its `PathFinder.distance`).
    pub xz_distance: bool,
}

/// The malus overrides a mob kind sets: `(type, cost)`.
pub type MalusTable = [(PathType, f32)];

impl PathMob {
    fn block_pos(&self) -> BlockPos {
        BlockPos::containing(self.pos.x, self.pos.y, self.pos.z)
    }

    /// A walking mob with the defaults of `Mob` (tests and simple callers).
    pub fn walking(pos: Vec3, aabb: Aabb, width: f32, height: f32) -> PathMob {
        PathMob {
            evaluator: Evaluator::Walk,
            can_walk_over_fences: false,
            stands_on_lava: false,
            sea_level: 63,
            pos,
            aabb,
            width,
            height,
            on_ground: true,
            max_up_step: 0.6,
            max_fall_distance: 3,
            in_water: false,
            can_float: false,
            can_open_doors: false,
            can_pass_doors: true,
            home: None,
            xz_distance: false,
        }
    }

    fn amphibious(&self) -> bool {
        matches!(self.evaluator, Evaluator::Amphibious { .. })
    }
}

/// `Mob.getPathfindingMalus`.
pub fn malus_of(table: &MalusTable, t: PathType) -> f32 {
    table
        .iter()
        .find(|(k, _)| *k == t)
        .map_or_else(|| t.malus(), |&(_, v)| v)
}

/// A node of a computed path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathNode {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub kind: PathType,
}

impl PathNode {
    /// The node's block position.
    pub fn pos(&self) -> BlockPos {
        BlockPos::new(self.x, self.y, self.z)
    }
}

/// `Path`: the nodes, the next node to walk to and the target.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub nodes: Vec<PathNode>,
    pub next: usize,
    pub target: BlockPos,
    pub dist_to_target: f32,
    pub reached: bool,
}

impl Path {
    /// `isDone`.
    pub fn is_done(&self) -> bool {
        self.next >= self.nodes.len()
    }

    /// `getEntityPosAtNode`.
    pub fn entity_pos_at(&self, width: f32, index: usize) -> Vec3 {
        let Some(n) = self.nodes.get(index) else {
            return Vec3::ZERO;
        };
        // `(int)(width + 1.0F) * 0.5`.
        let half = f64::from((width + 1.0) as i32) * 0.5;
        Vec3::new(f64::from(n.x) + half, f64::from(n.y), f64::from(n.z) + half)
    }

    /// `getNextEntityPos`.
    pub fn next_entity_pos(&self, width: f32) -> Vec3 {
        self.entity_pos_at(width, self.next)
    }

    /// `getEndNode`.
    pub fn end(&self) -> Option<&PathNode> {
        self.nodes.last()
    }

    /// `sameAs`: the same nodes.
    pub fn same_nodes(&self, other: &Path) -> bool {
        self.nodes == other.nodes
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    x: i32,
    y: i32,
    z: i32,
    heap_idx: i32,
    g: f32,
    h: f32,
    f: f32,
    came_from: u32,
    closed: bool,
    walked: f32,
    cost_malus: f32,
    kind: PathType,
}

const NONE: u32 = u32::MAX;

impl Node {
    fn new(x: i32, y: i32, z: i32) -> Node {
        Node {
            x,
            y,
            z,
            heap_idx: -1,
            g: 0.0,
            h: 0.0,
            f: 0.0,
            came_from: NONE,
            closed: false,
            walked: 0.0,
            cost_malus: 0.0,
            kind: PathType::Blocked,
        }
    }

    fn distance_to(&self, x: i32, y: i32, z: i32) -> f32 {
        // `float xd = to.x - this.x`: int to float conversions.
        let (dx, dy, dz) = (
            (x - self.x) as f32,
            (y - self.y) as f32,
            (z - self.z) as f32,
        );
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    fn distance_to_xz(&self, x: i32, z: i32) -> f32 {
        let (dx, dz) = ((x - self.x) as f32, (z - self.z) as f32);
        (dx * dx + dz * dz).sqrt()
    }

    fn manhattan(&self, x: i32, y: i32, z: i32) -> f32 {
        ((x - self.x).abs() + (y - self.y).abs() + (z - self.z).abs()) as f32
    }
}

fn key(x: i32, y: i32, z: i32) -> i64 {
    BlockPos::new(x, y, z).as_long()
}

/// The reusable state of a path search (`PathFinder` + `WalkNodeEvaluator`). One per world;
/// a search leaves nothing behind but its result.
#[derive(Debug, Default)]
pub struct PathFinder {
    nodes: Vec<Node>,
    index: NodeIndex,
    heap: Vec<u32>,
    types: FxHashMap<i64, PathType>,
    collisions: CollisionCache,
    boxes: Vec<Aabb>,
    /// The block states the running search has read.
    states: StateCache,
    /// Facts of positions kept across searches while the world's blocks stay the same.
    world: WorldCache,
    /// Nodes visited by searches since the last [`Self::take_visited`] (for budgets).
    visited: u64,
}

/// The nodes of a search by position (`PathFinder.nodes`): open addressing with a stamp per
/// slot, so a new search starts without clearing the table.
#[derive(Debug, Default)]
struct NodeIndex {
    /// Position key, stamp of the search that wrote it, node.
    slots: Vec<(i64, u32, u32)>,
    stamp: u32,
    len: usize,
}

impl NodeIndex {
    /// Starts a search: all entries are forgotten.
    fn begin(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        self.len = 0;
        if self.slots.is_empty() || self.stamp == 0 {
            self.slots.clear();
            self.slots.resize(4096, (0, 0, NONE));
            self.stamp = 1;
        }
    }

    #[inline]
    fn slot(key: i64, mask: usize) -> usize {
        let hash = ((key as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize;
        hash & mask
    }

    /// The node at `key`; `value` is entered (and returned) if there is none.
    #[inline]
    fn get_or_insert(&mut self, key: i64, value: u32) -> u32 {
        if self.len * 2 >= self.slots.len() {
            self.grow();
        }
        let mask = self.slots.len() - 1;
        let mut i = Self::slot(key, mask);
        loop {
            let slot = &mut self.slots[i];
            if slot.1 != self.stamp {
                *slot = (key, self.stamp, value);
                self.len += 1;
                return value;
            }
            if slot.0 == key {
                return slot.2;
            }
            i = (i + 1) & mask;
        }
    }

    /// Doubles the table, keeping the entries of the running search.
    #[cold]
    fn grow(&mut self) {
        let old = std::mem::take(&mut self.slots);
        self.slots = vec![(0, 0, NONE); (old.len() * 2).max(4096)];
        let mask = self.slots.len() - 1;
        for entry in old.into_iter().filter(|e| e.1 == self.stamp) {
            let mut i = Self::slot(entry.0, mask);
            while self.slots[i].1 == self.stamp {
                i = (i + 1) & mask;
            }
            self.slots[i] = entry;
        }
    }
}

/// The block states one search has read, by position. A search asks for most blocks many
/// times (every walkable block looks at its 26 neighbours); the world does not change while
/// it runs. Vanilla's `PathTypeCache` plays this part.
#[derive(Debug, Default)]
struct StateCache {
    slots: Vec<std::cell::Cell<StateSlot>>,
    /// `getPathTypeStatic` by position: a walking search asks for most positions several
    /// times (each node checks the blocks of the mob's whole box, and every result looks at
    /// up to 24 neighbours).
    statics: Vec<std::cell::Cell<StaticSlot>>,
    /// `getCachedPathType` (the type of the mob's whole box) by position, in place of a map.
    mob_types: Vec<std::cell::Cell<StaticSlot>>,
    /// The running search; slots of earlier searches do not count.
    stamp: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct StateSlot {
    pos: BlockPos,
    stamp: u32,
    state: u16,
}

#[derive(Clone, Copy, Debug, Default)]
struct StaticSlot {
    pos: BlockPos,
    stamp: u32,
    kind: u8,
}

impl StateCache {
    /// Slots, a power of two (`PathTypeCache.SIZE`).
    const SIZE: usize = 4096;

    #[inline]
    fn slot(pos: BlockPos) -> usize {
        ((pos.as_long() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 52) as usize
    }

    /// [`path_type_static`] once per position and search.
    #[inline]
    fn path_type_static(
        &self,
        blocks: &dyn Blocks,
        min_y: i32,
        x: i32,
        y: i32,
        z: i32,
    ) -> PathType {
        let pos = BlockPos::new(x, y, z);
        let slot = &self.statics[Self::slot(pos)];
        let cached = slot.get();
        if cached.stamp == self.stamp && cached.pos == pos {
            return PathType::from_u8(cached.kind);
        }
        let kind = path_type_static(blocks, min_y, x, y, z);
        slot.set(StaticSlot {
            pos,
            stamp: self.stamp,
            kind: kind as u8,
        });
        kind
    }

    /// Starts a search: everything cached so far is forgotten.
    fn begin(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        if self.slots.is_empty() || self.stamp == 0 {
            self.slots.clear();
            self.slots.resize_with(Self::SIZE, Default::default);
            self.statics.clear();
            self.statics.resize_with(Self::SIZE, Default::default);
            self.mob_types.clear();
            self.mob_types.resize_with(Self::SIZE, Default::default);
            self.stamp = 1;
        }
    }
}

/// One entry of [`CollisionCache`].
#[derive(Clone, Copy, Debug, Default)]
struct CollisionSlot {
    key: [u64; 6],
    stamp: u32,
    hit: bool,
}

/// Direct-mapped cache of `WalkNodeEvaluator.hasCollisions` for one search, stamped so a new
/// search starts without clearing the table.
#[derive(Debug, Default)]
struct CollisionCache {
    slots: Vec<CollisionSlot>,
    stamp: u32,
}

impl CollisionCache {
    const SIZE: usize = 256;

    fn begin(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 || self.slots.is_empty() {
            self.slots.clear();
            self.slots.resize_with(Self::SIZE, Default::default);
            self.stamp = 1;
        }
    }

    #[inline]
    fn slot(k: [u64; 6]) -> usize {
        let mut h = k[0];
        h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k[1];
        h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k[2];
        h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k[3];
        h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k[4];
        h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ k[5];
        (h.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize & (Self::SIZE - 1)
    }

    #[inline]
    fn get(&self, k: [u64; 6]) -> Option<bool> {
        let s = self.slots[Self::slot(k)];
        (s.stamp == self.stamp && s.key == k).then_some(s.hit)
    }

    #[inline]
    fn insert(&mut self, k: [u64; 6], hit: bool) {
        let i = Self::slot(k);
        self.slots[i] = CollisionSlot {
            key: k,
            stamp: self.stamp,
            hit,
        };
    }
}

/// Facts of positions that depend only on the world's blocks (`getPathTypeStatic` and what
/// `getFloorLevel` reads), kept across searches as long as the 3×3 chunks around each section
/// keep the same block epoch ([`Blocks::block_epoch`], [`Blocks::chunk_block_epoch`]). Unrelated
/// block edits leave all other sections intact, and the open-addressing table avoids conflict
/// eviction within [`WorldCache::SECTIONS`] sections while keeping the backing store at 1 MiB.
#[derive(Debug, Default)]
struct WorldCache {
    /// The world table id and minimum y; changing either clears the section table.
    world: Option<(u64, i32)>,
    /// Last seen global block epoch (`Blocks::block_epoch().1`).
    epoch: u64,
    /// Monotonic verification tag (`>= 1`) bumped whenever `epoch` changes.
    tag: u64,
    /// Per position of an assigned section: the static path type + 1 in the low byte, the
    /// floor facts ([`PathFinder::floor_facts`]) in the high byte; 0 = not computed.
    cells: Vec<u16>,
    /// Open addressing table: section key and section number + 1 (0 = empty slot).
    table: Vec<(i64, u32)>,
    /// Per section number: `chunk_block_epoch` of the 3×3 chunks around `(sx, sz)`.
    epochs: Vec<[u64; 9]>,
    /// Per section number: last `tag` at which `epochs[idx]` matched the world.
    verified: Vec<u64>,
    /// Per section number: whether a block in it may alarm [`check_neighbour_blocks`]
    /// (0 = not known yet, 1 = none can, 2 = one may).
    alarms: Vec<u8>,
    /// Sections assigned in `table`.
    used: u32,
    /// Lookups that could not be inserted because all [`Self::SECTIONS`] slots were full.
    overflow: u32,
}

impl WorldCache {
    /// Sections kept at most (2 bytes per position: 1 MiB).
    const SECTIONS: usize = 128;
    /// Slots of the section table, a power of two well above [`Self::SECTIONS`].
    const TABLE: usize = 512;
    /// Clear the table between searches once this many misses hit a full cache (e.g. players
    /// moved to a new area).
    const OVERFLOW_RESET: u32 = 8;

    /// Starts a search over blocks with block epoch `key`: whether the cache applies.
    fn begin(&mut self, key: Option<(u64, u64)>, min_y: i32) -> bool {
        let Some((id, epoch)) = key else {
            return false;
        };
        let world = Some((id, min_y));
        if self.cells.is_empty() {
            // Zeroed memory: pages of sections never used stay untouched.
            self.cells = vec![0; Self::SECTIONS * 4096];
            self.table = vec![(0, 0); Self::TABLE];
            self.epochs = vec![[0; 9]; Self::SECTIONS];
            self.verified = vec![0; Self::SECTIONS];
            self.alarms = vec![0; Self::SECTIONS];
            self.world = world;
            self.epoch = epoch;
            self.tag = 1;
            return true;
        }
        if self.world != world || self.overflow >= Self::OVERFLOW_RESET {
            self.world = world;
            self.epoch = epoch;
            if self.used > 0 {
                self.table.fill((0, 0));
                self.used = 0;
            }
            self.overflow = 0;
            self.tag = 1;
        } else if self.epoch != epoch {
            self.epoch = epoch;
            self.tag = self.tag.wrapping_add(1);
            if self.tag == 0 {
                self.tag = 1;
                self.verified.fill(0);
            }
        }
        true
    }
}

/// [`WorldCache`] during one search.
struct WorldView<'a> {
    cells: &'a [std::cell::Cell<u16>],
    table: &'a [std::cell::Cell<(i64, u32)>],
    epochs: &'a [std::cell::Cell<[u64; 9]>],
    verified: &'a [std::cell::Cell<u64>],
    alarms: &'a [std::cell::Cell<u8>],
    used: std::cell::Cell<u32>,
    overflow: std::cell::Cell<u32>,
    tag: u64,
    /// The section found last: key and number + 1.
    last: std::cell::Cell<(i64, u32)>,
    /// Last 3×3 chunk block epoch snapshot read during this search.
    last_chunk: std::cell::Cell<Option<(i32, i32, [u64; 9])>>,
}

impl WorldView<'_> {
    /// The cell of position (`x`, `y`, `z`); `None` once all sections are assigned.
    #[inline]
    fn cell(&self, blocks: &dyn Blocks, x: i32, y: i32, z: i32) -> Option<&std::cell::Cell<u16>> {
        let number = self.find_cached(blocks, x >> 4, y >> 4, z >> 4)?;
        let offset = (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize;
        self.cells.get((number as usize - 1) * 4096 + offset)
    }

    /// Whether no block within one block of (`x`, `y`, `z`) can alarm
    /// [`check_neighbour_blocks`], by the palettes of the sections there.
    fn calm_around(&self, blocks: &dyn Blocks, x: i32, y: i32, z: i32) -> bool {
        for sx in (x - 1) >> 4..=(x + 1) >> 4 {
            for sy in (y - 1) >> 4..=(y + 1) >> 4 {
                for sz in (z - 1) >> 4..=(z + 1) >> 4 {
                    let Some(number) = self.find_cached(blocks, sx, sy, sz) else {
                        return false;
                    };
                    let flag = &self.alarms[number as usize - 1];
                    let mut alarms = flag.get();
                    if alarms == 0 {
                        alarms = if blocks.section_may_contain(sx, sy, sz, &alarms_neighbours) {
                            2
                        } else {
                            1
                        };
                        flag.set(alarms);
                    }
                    if alarms != 1 {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn read_neighborhood(&self, blocks: &dyn Blocks, sx: i32, sz: i32) -> Option<[u64; 9]> {
        if let Some((cx, cz, cached)) = self.last_chunk.get()
            && cx == sx
            && cz == sz
        {
            return Some(cached);
        }
        let mut out = [0u64; 9];
        let mut i = 0;
        for dz in -1..=1 {
            for dx in -1..=1 {
                out[i] = blocks.chunk_block_epoch(sx + dx, sz + dz)?;
                i += 1;
            }
        }
        self.last_chunk.set(Some((sx, sz, out)));
        Some(out)
    }

    /// [`Self::find`] after a look at the section found last.
    #[inline]
    fn find_cached(&self, blocks: &dyn Blocks, sx: i32, sy: i32, sz: i32) -> Option<u32> {
        let key = BlockPos::new(sx, sy, sz).as_long();
        let last = self.last.get();
        if last.1 != 0 && last.0 == key {
            Some(last.1)
        } else {
            self.find(blocks, key, sx, sz)
        }
    }

    /// The number + 1 of the section with `key`, verified against its 3×3 chunk block epochs
    /// when the global block epoch moved on, or assigned (and cleared) if it has none yet.
    #[inline(never)]
    fn find(&self, blocks: &dyn Blocks, key: i64, sx: i32, sz: i32) -> Option<u32> {
        let mask = self.table.len() - 1;
        let mut i = ((key as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as usize & mask;
        loop {
            let (k, number) = self.table[i].get();
            if number == 0 {
                let used = self.used.get();
                if used as usize >= WorldCache::SECTIONS {
                    self.overflow.set(self.overflow.get().saturating_add(1));
                    return None;
                }
                let cur = self.read_neighborhood(blocks, sx, sz)?;
                let idx = used as usize;
                self.used.set(used + 1);
                let number = used + 1;
                self.table[i].set((key, number));
                self.epochs[idx].set(cur);
                self.verified[idx].set(self.tag);
                for c in &self.cells[idx * 4096..][..4096] {
                    c.set(0);
                }
                self.alarms[idx].set(0);
                self.last.set((key, number));
                return Some(number);
            }
            if k == key {
                let idx = number as usize - 1;
                if self.verified[idx].get() != self.tag {
                    let cur = self.read_neighborhood(blocks, sx, sz)?;
                    if cur != self.epochs[idx].get() {
                        self.epochs[idx].set(cur);
                        for c in &self.cells[idx * 4096..][..4096] {
                            c.set(0);
                        }
                        self.alarms[idx].set(0);
                    }
                    self.verified[idx].set(self.tag);
                }
                self.last.set((key, number));
                return Some(number);
            }
            i = (i + 1) & mask;
        }
    }
}

/// The blocks of a search: `inner` read once per position.
struct SearchBlocks<'a> {
    inner: &'a dyn Blocks,
    cache: &'a StateCache,
}

impl Blocks for SearchBlocks<'_> {
    #[inline]
    fn state(&self, pos: BlockPos) -> BlockState {
        let slot = &self.cache.slots[StateCache::slot(pos)];
        let cached = slot.get();
        if cached.stamp == self.cache.stamp && cached.pos == pos {
            return BlockState(cached.state);
        }
        let state = self.inner.state(pos);
        slot.set(StateSlot {
            pos,
            stamp: self.cache.stamp,
            state: state.0,
        });
        state
    }

    #[inline]
    fn border(&self) -> Option<&crate::level::border::WorldBorder> {
        self.inner.border()
    }

    #[inline]
    fn read_epoch(&self) -> Option<(u64, u64)> {
        self.inner.read_epoch()
    }

    #[inline]
    fn block_epoch(&self) -> Option<(u64, u64)> {
        self.inner.block_epoch()
    }

    #[inline]
    fn chunk_block_epoch(&self, x: i32, z: i32) -> Option<u64> {
        self.inner.chunk_block_epoch(x, z)
    }

    #[inline]
    fn fluid_shapes(&self) -> Option<&crate::level::fluid_shapes::FluidShapes> {
        self.inner.fluid_shapes()
    }

    #[inline]
    fn section_may_contain(
        &self,
        x: i32,
        y: i32,
        z: i32,
        test: &dyn Fn(BlockState) -> bool,
    ) -> bool {
        self.inner.section_may_contain(x, y, z, test)
    }
}

/// One target of a search (`Target`).
#[derive(Clone, Copy, Debug)]
struct Target {
    x: i32,
    y: i32,
    z: i32,
    pos: BlockPos,
    best_h: f32,
    best: u32,
    reached: bool,
}

/// The parameters of one search besides the mob.
#[derive(Clone, Copy, Debug)]
pub struct Search<'a> {
    pub max_path_length: f32,
    pub reach_range: i32,
    pub max_visited_nodes: i32,
    pub malus: &'a MalusTable,
    pub min_y: i32,
}

struct Eval<'a> {
    blocks: &'a dyn Blocks,
    /// The search's cache of [`path_type_static`] (none in tests).
    statics: Option<&'a StateCache>,
    /// The facts kept across searches (none without a read epoch).
    world: Option<&'a WorldView<'a>>,
    mob: &'a PathMob,
    search: Search<'a>,
    entity_width: i32,
    entity_height: i32,
    entity_depth: i32,
}

impl PathFinder {
    /// A search state.
    pub fn new() -> PathFinder {
        PathFinder::default()
    }

    /// Nodes visited since the last call.
    pub fn take_visited(&mut self) -> u64 {
        std::mem::take(&mut self.visited)
    }

    fn node(&mut self, x: i32, y: i32, z: i32) -> u32 {
        let next = u32::try_from(self.nodes.len()).unwrap_or(NONE);
        let i = self.index.get_or_insert(key(x, y, z), next);
        if i == next {
            self.nodes.push(Node::new(x, y, z));
        }
        i
    }

    fn n(&self, i: u32) -> &Node {
        &self.nodes[i as usize]
    }

    fn nm(&mut self, i: u32) -> &mut Node {
        &mut self.nodes[i as usize]
    }

    // --- Binary heap (`BinaryHeap`) -------------------------------------------------------

    fn heap_insert(&mut self, i: u32) {
        let idx = self.heap.len();
        self.heap.push(i);
        self.nm(i).heap_idx = i32::try_from(idx).unwrap_or(-1);
        self.up_heap(idx);
    }

    fn heap_pop(&mut self) -> u32 {
        let popped = self.heap[0];
        let last = self.heap.pop().unwrap_or(popped);
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.nm(last).heap_idx = 0;
            self.down_heap(0);
        }
        self.nm(popped).heap_idx = -1;
        popped
    }

    fn change_cost(&mut self, i: u32, cost: f32) {
        let old = self.n(i).f;
        self.nm(i).f = cost;
        let idx = self.n(i).heap_idx as usize;
        if cost < old {
            self.up_heap(idx);
        } else {
            self.down_heap(idx);
        }
    }

    #[allow(
        clippy::neg_cmp_op_on_partial_ord,
        reason = "Java's negated comparison, which lets NaN through like Vanilla"
    )]
    fn up_heap(&mut self, mut idx: usize) {
        let node = self.heap[idx];
        let cost = self.n(node).f;
        while idx > 0 {
            let parent_idx = (idx - 1) >> 1;
            let parent = self.heap[parent_idx];
            if !(cost < self.n(parent).f) {
                break;
            }
            self.heap[idx] = parent;
            self.nm(parent).heap_idx = idx as i32;
            idx = parent_idx;
        }
        self.heap[idx] = node;
        self.nm(node).heap_idx = idx as i32;
    }

    #[allow(
        clippy::neg_cmp_op_on_partial_ord,
        reason = "Java's negated comparison, which lets NaN through like Vanilla"
    )]
    fn down_heap(&mut self, mut idx: usize) {
        let node = self.heap[idx];
        let cost = self.n(node).f;
        let size = self.heap.len();
        loop {
            let left = 1 + (idx << 1);
            let right = left + 1;
            if left >= size {
                break;
            }
            let left_node = self.heap[left];
            let left_cost = self.n(left_node).f;
            let (right_node, right_cost) = if right >= size {
                (NONE, f32::INFINITY)
            } else {
                let r = self.heap[right];
                (r, self.n(r).f)
            };
            if left_cost < right_cost {
                if !(left_cost < cost) {
                    break;
                }
                self.heap[idx] = left_node;
                self.nm(left_node).heap_idx = idx as i32;
                idx = left;
            } else {
                if !(right_cost < cost) {
                    break;
                }
                self.heap[idx] = right_node;
                self.nm(right_node).heap_idx = idx as i32;
                idx = right;
            }
        }
        self.heap[idx] = node;
        self.nm(node).heap_idx = idx as i32;
    }

    // --- Search (`PathFinder.findPath`) ---------------------------------------------------

    /// `PathFinder.findPath` to the nearest of `targets`: `None` without a start node.
    /// `random` is the mob's random (the flying start node candidates of small mobs).
    ///
    /// `blocks` is read once per position, so it must be a read without side effects (the
    /// level's read view, as Vanilla's `PathNavigationRegion`), never the tick view.
    pub fn find_path(
        &mut self,
        blocks: &dyn Blocks,
        mob: &PathMob,
        targets: &[BlockPos],
        search: Search<'_>,
        random: &mut LegacyRandom,
    ) -> Option<Path> {
        let mut states = std::mem::take(&mut self.states);
        states.begin();
        let cached = SearchBlocks {
            inner: blocks,
            cache: &states,
        };
        let mut world = std::mem::take(&mut self.world);
        let path = if world.begin(blocks.block_epoch(), search.min_y) {
            let view = WorldView {
                cells: std::cell::Cell::from_mut(&mut world.cells[..]).as_slice_of_cells(),
                table: std::cell::Cell::from_mut(&mut world.table[..]).as_slice_of_cells(),
                epochs: std::cell::Cell::from_mut(&mut world.epochs[..]).as_slice_of_cells(),
                verified: std::cell::Cell::from_mut(&mut world.verified[..]).as_slice_of_cells(),
                alarms: std::cell::Cell::from_mut(&mut world.alarms[..]).as_slice_of_cells(),
                used: std::cell::Cell::new(world.used),
                overflow: std::cell::Cell::new(world.overflow),
                tag: world.tag,
                last: std::cell::Cell::new((0, 0)),
                last_chunk: std::cell::Cell::new(None),
            };
            let path = self.find_path_in(
                &cached,
                Some(&states),
                Some(&view),
                mob,
                targets,
                search,
                random,
            );
            world.used = view.used.get();
            world.overflow = view.overflow.get();
            path
        } else {
            self.find_path_in(&cached, Some(&states), None, mob, targets, search, random)
        };
        self.world = world;
        self.states = states;
        path
    }

    #[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
    fn find_path_in(
        &mut self,
        blocks: &dyn Blocks,
        statics: Option<&StateCache>,
        world: Option<&WorldView<'_>>,
        mob: &PathMob,
        targets: &[BlockPos],
        search: Search<'_>,
        random: &mut LegacyRandom,
    ) -> Option<Path> {
        self.nodes.clear();
        self.index.begin();
        self.heap.clear();
        if !self.types.is_empty() {
            self.types.clear();
        }
        self.collisions.begin();
        let w = floor(f64::from(mob.width) + 1.0);
        let h = floor(f64::from(mob.height) + 1.0);
        let eval = Eval {
            blocks,
            statics,
            world,
            mob,
            search,
            entity_width: w,
            entity_height: h,
            entity_depth: w,
        };
        let from = match mob.evaluator {
            Evaluator::Walk => self.start(&eval),
            Evaluator::Swim { .. } => {
                let b = mob.aabb;
                Some(self.node(floor(b.min_x), floor(b.min_y + 0.5), floor(b.min_z)))
            }
            Evaluator::Fly => Some(self.fly_start(&eval, random)),
            Evaluator::Amphibious { frog, .. } => {
                if mob.in_water {
                    let b = mob.aabb;
                    let y = if frog {
                        floor(b.min_y)
                    } else {
                        floor(b.min_y + 0.5)
                    };
                    Some(self.start_node(&eval, floor(b.min_x), y, floor(b.min_z)))
                } else {
                    self.start(&eval)
                }
            }
        }?;
        let mut tgts: Vec<Target> = targets
            .iter()
            .map(|&pos| Target {
                x: pos.x,
                y: pos.y,
                z: pos.z,
                pos,
                best_h: f32::MAX,
                best: NONE,
                reached: false,
            })
            .collect();
        let path = self.search(&eval, from, &mut tgts);
        Some(path)
    }

    fn best_h(&self, node: u32, targets: &mut [Target]) -> f32 {
        let mut best = f32::MAX;
        for t in targets.iter_mut() {
            let h = self.n(node).distance_to(t.x, t.y, t.z);
            if h < t.best_h {
                t.best_h = h;
                t.best = node;
            }
            best = best.min(h);
        }
        best
    }

    fn search(&mut self, eval: &Eval<'_>, from: u32, targets: &mut [Target]) -> Path {
        let max_len = eval.search.max_path_length;
        let h = self.best_h(from, targets);
        {
            let f = self.nm(from);
            f.g = 0.0;
            f.h = h;
            f.f = h;
        }
        self.heap.clear();
        self.heap_insert(from);
        let mut count = 0;
        let mut any_reached = false;
        let mut neighbors = [NONE; 32];
        let (fx, fy, fz) = {
            let f = self.n(from);
            (f.x, f.y, f.z)
        };
        while !self.heap.is_empty() {
            count += 1;
            if count >= eval.search.max_visited_nodes {
                break;
            }
            let current = self.heap_pop();
            self.nm(current).closed = true;
            self.visited += 1;
            let range = eval.search.reach_range;
            let range = range as f32;
            for t in targets.iter_mut() {
                if self.n(current).manhattan(t.x, t.y, t.z) <= range {
                    t.reached = true;
                    any_reached = true;
                }
            }
            if any_reached {
                break;
            }
            if self.n(current).distance_to(fx, fy, fz) >= max_len {
                continue;
            }
            let count_n = self.neighbors(eval, &mut neighbors, current);
            for &neighbor in neighbors.iter().take(count_n) {
                let (cx, cy, cz) = {
                    let c = self.n(current);
                    (c.x, c.y, c.z)
                };
                // `PathFinder.distance(current, neighbor)`.
                let distance = if eval.mob.xz_distance {
                    self.n(current)
                        .distance_to_xz(self.n(neighbor).x, self.n(neighbor).z)
                } else {
                    self.n(neighbor).distance_to(cx, cy, cz)
                };
                let walked = self.n(current).walked + distance;
                self.nm(neighbor).walked = walked;
                let tentative = self.n(current).g + distance + self.n(neighbor).cost_malus;
                let in_open = self.n(neighbor).heap_idx >= 0;
                if walked < max_len && (!in_open || tentative < self.n(neighbor).g) {
                    let h = self.best_h(neighbor, targets) * 1.5;
                    {
                        let n = self.nm(neighbor);
                        n.came_from = current;
                        n.g = tentative;
                        n.h = h;
                    }
                    if in_open {
                        let g = self.n(neighbor).g;
                        self.change_cost(neighbor, g + h);
                    } else {
                        let n = self.nm(neighbor);
                        n.f = n.g + n.h;
                        self.heap_insert(neighbor);
                    }
                }
            }
        }
        let mut best: Option<Path> = None;
        for t in targets.iter() {
            if any_reached && !t.reached {
                continue;
            }
            let path = self.reconstruct(t.best, t.pos, any_reached);
            let better = match &best {
                None => true,
                Some(b) if any_reached => path.nodes.len() < b.nodes.len(),
                Some(b) => {
                    path.dist_to_target < b.dist_to_target
                        || (path.dist_to_target == b.dist_to_target
                            && path.nodes.len() < b.nodes.len())
                }
            };
            if better {
                best = Some(path);
            }
        }
        best.unwrap_or(Path {
            nodes: Vec::new(),
            next: 0,
            target: BlockPos::ZERO,
            dist_to_target: f32::MAX,
            reached: false,
        })
    }

    fn reconstruct(&self, closest: u32, target: BlockPos, reached: bool) -> Path {
        let mut nodes = Vec::new();
        let mut i = closest;
        while i != NONE {
            let n = self.n(i);
            nodes.push(PathNode {
                x: n.x,
                y: n.y,
                z: n.z,
                kind: n.kind,
            });
            i = n.came_from;
        }
        nodes.reverse();
        let dist = nodes.last().map_or(f32::MAX, |n| {
            ((target.x - n.x).abs() + (target.y - n.y).abs() + (target.z - n.z).abs()) as f32
        });
        Path {
            nodes,
            next: 0,
            target,
            dist_to_target: dist,
            reached,
        }
    }

    // --- Node evaluators -------------------------------------------------------------------

    /// `getPathfindingMalus` with the amphibious evaluator's overrides (`prepare` sets water
    /// to 0, walkable to 6 and the water border to 4).
    fn malus(eval: &Eval<'_>, t: PathType) -> f32 {
        if eval.mob.amphibious() {
            match t {
                PathType::Water => return 0.0,
                PathType::Walkable => return 6.0,
                PathType::WaterBorder => return 4.0,
                _ => {}
            }
        }
        malus_of(eval.search.malus, t)
    }
}

#[cfg(test)]
mod tests;
