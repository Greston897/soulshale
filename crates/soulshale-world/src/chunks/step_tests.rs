//! Tests of the chunk scheduler: the job steps a chunk skips (#798) and the log of chunks
//! that may have become ready to be sent.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, LightEngine, Neighbours, NullCodec, NullStore, ProtoChunk,
    WorldInfo,
};

use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor};

/// Empty chunks, every step a no-op.
pub(super) struct Blank(pub(super) WorldInfo);

impl ChunkGenerator for Blank {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(&self, _: ChunkStatus, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {}
}

pub(super) struct NoLight;

impl LightEngine for NoLight {
    fn initialize_light(&self, _: &mut [ProtoChunk]) {}
    fn light_chunks(&self, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {}
    fn relight(&self, _: &[BlockPos], _: &Neighbours<'_>) -> Vec<(ChunkPos, ChunkLight)> {
        Vec::new()
    }
}

/// A pool that runs only as many jobs per tick as the test lets it.
#[derive(Default)]
struct Slow(Mutex<VecDeque<Box<dyn FnOnce() + Send>>>);

impl Executor for Slow {
    fn spawn(&self, _: u32, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push_back(job);
    }
}

impl Slow {
    fn run(&self, jobs: usize) {
        for _ in 0..jobs {
            let Some(job) = self.0.lock().unwrap().pop_front() else {
                return;
            };
            job();
        }
    }
}

/// Each light step lights one cell of every chunk around its target, a different cell per
/// target: a neighbour lit later changes the levels of a full chunk.
struct Glow;

impl LightEngine for Glow {
    fn initialize_light(&self, _: &mut [ProtoChunk]) {}
    fn light_chunks(&self, targets: &mut [ProtoChunk], area: &mut Neighbours<'_>) {
        for target in targets.iter() {
            let (x, z) = (target.pos.x.rem_euclid(16), target.pos.z.rem_euclid(16));
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let pos = ChunkPos::new(target.pos.x + dx, target.pos.z + dz);
                    if let Some(chunk) = area.get_mut(pos) {
                        chunk.chunk.light_mut().block_mut()[1].set(
                            x.cast_unsigned(),
                            0,
                            z.cast_unsigned(),
                            15,
                        );
                    }
                }
            }
        }
    }
    fn relight(&self, _: &[BlockPos], _: &Neighbours<'_>) -> Vec<(ChunkPos, ChunkLight)> {
        Vec::new()
    }
}

/// An empty world (view distance 6) on a slow pool.
fn world() -> (Chunks, Arc<Slow>) {
    world_lit_by(Arc::new(NoLight))
}

fn world_lit_by(light: Arc<dyn LightEngine>) -> (Chunks, Arc<Slow>) {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: std::env::temp_dir(),
        min_y: 0,
        height: 16,
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: 0,
    };
    let pool = Arc::new(Slow::default());
    let slots = ChunkSlots {
        store: Arc::new(NullStore),
        codec: Arc::new(NullCodec),
        generator: Arc::new(Blank(info.clone())),
        light,
        executor: pool.clone(),
    };
    let settings = ChunkSettings {
        view_distance: 6,
        simulation_distance: 6,
        max_jobs: 4,
        vanilla_feature_order: false,
        ..ChunkSettings::default()
    };
    (Chunks::new(info, settings, slots), pool)
}

/// A job step a chunk no longer needs after its level rose is skipped if it did not start.
#[test]
fn steps_beyond_the_new_requirement_are_skipped() {
    let (mut chunks, pool) = world();
    let pos = ChunkPos::new(30, 0);
    let ticket = chunks.add_ticket(pos, 33);
    let ring = ChunkStatus::around_full(1);
    let mut held = None;
    for _ in 0..20_000 {
        pool.run(3);
        chunks.tick();
        if let Some(holder) = chunks.system.as_ref().and_then(|s| s.protos.get(&pos))
            && holder.busy
            && holder.planned > ring
            && holder.unneeded.is_some()
        {
            held = holder.planned;
            break;
        }
    }
    let step = held.expect("a held step");
    // Only the ring around the full chunk next to it from now on.
    chunks.add_ticket(ChunkPos::new(pos.x + 1, pos.z), 33);
    chunks.remove_ticket(ticket);
    chunks.tick();
    let holder = chunks
        .system
        .as_ref()
        .and_then(|s| s.protos.get(&pos))
        .expect("kept");
    assert_eq!(super::required_status(holder.level), ring);
    let unneeded = holder.unneeded.as_ref().expect("in flight");
    assert!(unneeded.load(std::sync::atomic::Ordering::Relaxed));
    pool.run(usize::MAX);
    chunks.tick();
    let status = chunks.system.as_ref().and_then(|s| s.status(pos));
    assert!(status < Some(step), "{status:?} {step:?}");
}

/// Every chunk that becomes ready to be sent (its 3 x 3 area full) or full is in the next
/// [`Chunks::take_ready_changes`], while tickets come and go, chunks unload and load again and
/// jobs finish between ticks and in ticks: a chunk the log missed would never be sent to a
/// player waiting for it.
#[test]
fn every_chunk_that_becomes_ready_is_logged() {
    let (mut chunks, pool) = world();
    let area: Vec<ChunkPos> = (-12..=40)
        .flat_map(|x| (-12..=12).map(move |z| ChunkPos::new(x, z)))
        .collect();
    let readiness = |chunks: &Chunks| -> Vec<(bool, bool)> {
        area.iter()
            .map(|&p| (chunks.is_ready_to_send(p), chunks.is_loaded_full(p)))
            .collect()
    };
    let mut before = readiness(&chunks);
    let mut changes = crate::chunks::ReadyChanges::default();
    let mut ticket = chunks.add_ticket(ChunkPos::new(0, 0), 30);
    let mut became = 0;
    for step in 0_i32..6000 {
        if step % 1000 == 999 {
            // The player moves on: the old area unloads after the delay, later the first ones
            // load again.
            chunks.remove_ticket(ticket);
            ticket = chunks.add_ticket(ChunkPos::new((step / 1000 % 4) * 9, 0), 30);
        }
        pool.run(usize::try_from(step % 7 * 8).unwrap_or(1));
        if step % 3 == 0 {
            chunks.pump();
        } else {
            chunks.tick();
        }
        chunks.take_ready_changes(&mut changes);
        let now = readiness(&chunks);
        for ((pos, was), is) in area.iter().zip(&before).zip(&now) {
            for (was, is) in [(was.0, is.0), (was.1, is.1)] {
                if is && !was {
                    became += 1;
                    assert!(
                        changes.all()
                            || changes
                                .chunks()
                                .binary_search_by_key(&(pos.x, pos.z), |p| (p.x, p.z))
                                .is_ok(),
                        "{pos:?} became ready at step {step} unlogged"
                    );
                }
            }
        }
        before = now;
    }
    assert!(became > 300, "the scenario made chunks ready: {became}");
}

/// A neighbour's light step that changes no level of a full chunk is no light update: a
/// chunk sent before its neighbours were lit (`fast-view-fill`) must not get a light update
/// of all its sections for every neighbour lit after it.
#[test]
fn neighbour_light_that_changes_nothing_is_no_light_update() {
    let (mut chunks, pool) = world();
    let _ticket = chunks.add_ticket(ChunkPos::new(0, 0), 30);
    let mut changes = Vec::new();
    for step in 0_i32..3000 {
        // Few jobs per tick: chunks become full while the ones around are still being lit.
        pool.run(usize::try_from(step % 5 * 4).unwrap_or(1));
        chunks.tick();
        chunks.take_light_changes(&mut changes);
    }
    assert!(
        chunks.is_ready_to_send(ChunkPos::new(0, 0)),
        "the area loaded"
    );
    assert!(
        changes.is_empty(),
        "light changes without a changed level: {:?}",
        changes.iter().take(8).collect::<Vec<_>>()
    );
}

/// Once no light step of a full chunk's neighbours is still to come
/// ([`Chunks::neighbours_lit`]), no neighbour's light step changes the chunk any more: the
/// light updates held back until then are the last ones of the chunk's neighbours (a client
/// that got the chunk early, with `fast-view-fill`, gets one light update instead of one per
/// neighbour lit after it).
#[test]
fn neighbour_light_ends_once_neighbours_are_lit() {
    let (mut chunks, pool) = world_lit_by(Arc::new(Glow));
    let _ticket = chunks.add_ticket(ChunkPos::new(0, 0), 30);
    let area: Vec<ChunkPos> = (-12..=12)
        .flat_map(|x| (-12..=12).map(move |z| ChunkPos::new(x, z)))
        .collect();
    let mut settled = std::collections::HashSet::new();
    let mut changes = Vec::new();
    let mut noted = 0;
    for step in 0_i32..3000 {
        // Few jobs per tick: chunks become full while the ones around are still being lit.
        pool.run(usize::try_from(step % 5 * 4).unwrap_or(1));
        chunks.tick();
        chunks.take_light_changes(&mut changes);
        for (pos, _) in changes.drain(..) {
            noted += 1;
            assert!(
                !settled.contains(&pos),
                "{pos:?} got a neighbour's light after its neighbours were lit (step {step})"
            );
        }
        settled.extend(
            area.iter()
                .copied()
                .filter(|&p| chunks.is_loaded_full(p) && chunks.neighbours_lit(p)),
        );
    }
    assert!(
        chunks.is_ready_to_send(ChunkPos::new(0, 0)),
        "the area loaded"
    );
    assert!(noted > 0, "neighbours' light steps changed full chunks");
    // Ticket level 30: the 7 x 7 chunks around the ticket are full.
    assert_eq!(settled.len(), 49, "chunks whose neighbours were lit");
}
