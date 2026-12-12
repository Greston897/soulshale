use std::sync::Mutex;

use soulshale_chunk::store::RecordMeta;
use soulshale_nbt::{Compound, List};

use super::*;
use crate::service::{IoPool, RegionStore, StoreSettings};
use crate::trim::WatchedStore;
use crate::{AnvilCodec, Compression, WorldFormat, blocking};

const RULES: Settings = Settings {
    rules: Rules {
        max_inhabited_ticks: 200,
    },
    protect_radius: 1,
    spawn_radius: 2,
};

/// The chunk and entities records of a chunk.
type Records = (Arc<[u8]>, Option<Arc<[u8]>>);

struct World {
    dir: PathBuf,
    pool: IoPool,
    target: Target,
    /// The records written, by chunk: chunk and entities.
    records: FxHashMap<ChunkPos, Records>,
}

impl World {
    fn open(dir: &Path, format: WorldFormat) -> (IoPool, Target) {
        let golden = crate::chunk_nbt::tests::golden();
        let codec = AnvilCodec {
            codec: crate::chunk_nbt::tests::codec(&golden),
            compression: Compression::Deflate,
        };
        let pool = IoPool::new(2).unwrap();
        let store = RegionStore::new(
            dir.to_owned(),
            format,
            StoreSettings::default(),
            pool.clone(),
        );
        let (store, watch) = WatchedStore::wrap(Arc::new(store));
        let target = Target {
            store,
            watch,
            codec: Arc::new(codec),
            dimension: DimensionId(0),
            name: "minecraft:overworld".to_owned(),
            dir: dir.to_owned(),
        };
        (pool, target)
    }

    /// Two regions of chunks; every third one players stayed near; (3, 1) holds a named mob.
    fn new(name: &str) -> World {
        let dir =
            std::env::temp_dir().join(format!("soulshale-trim-{name}-{}", std::process::id()));
        let _ = soulshale_platform::fs::remove_dir_all(&dir);
        let (pool, target) = World::open(&dir, WorldFormat::Anvil);
        let golden = crate::chunk_nbt::tests::golden();
        let codec = AnvilCodec {
            codec: crate::chunk_nbt::tests::codec(&golden),
            compression: Compression::Deflate,
        };
        let mut records = FxHashMap::default();
        let mut ops = Vec::new();
        for (i, pos) in positions().into_iter().enumerate() {
            let mut root = golden[1].2.clone();
            root.insert("xPos", pos.x);
            root.insert("zPos", pos.z);
            root.insert("InhabitedTime", if i % 3 == 0 { 100_000_i64 } else { 40 });
            for key in ["block_entities", "block_ticks", "fluid_ticks"] {
                root.insert(key, List::new());
            }
            let (meta, chunk) = codec.write_root(&root, 12).unwrap();
            ops.push(StoreOp::Put {
                key: RecordKey::chunk(DimensionId(0), pos),
                meta,
                bytes: Arc::clone(&chunk),
            });
            let mut entities = None;
            if pos == ChunkPos::new(3, 1) {
                let mut mob = Compound::new();
                mob.insert("id", "minecraft:cow");
                mob.insert("Health", 10.0_f32);
                mob.insert("CustomName", "Bessie");
                let mut nbt = Vec::new();
                soulshale_nbt::write::write_network_compound(&mob, &mut nbt).unwrap();
                let root = crate::chunk_nbt::write_entities(pos, &[Arc::from(nbt)]).unwrap();
                let (meta, bytes) = codec.write_root(&root, RecordMeta::STATUS_UNKNOWN).unwrap();
                ops.push(StoreOp::Put {
                    key: RecordKey::entities(DimensionId(0), pos),
                    meta,
                    bytes: Arc::clone(&bytes),
                });
                entities = Some(bytes);
            }
            records.insert(pos, (chunk, entities));
        }
        blocking::run(&*target.store, ops);
        blocking::commit(&*target.store).unwrap();
        World {
            dir,
            pool,
            target,
            records,
        }
    }

    fn chunk(&self, pos: ChunkPos) -> Option<Arc<[u8]>> {
        let mut got = blocking::get(
            &*self.target.store,
            &[RecordKey::chunk(DimensionId(0), pos)],
        );
        got.pop().unwrap().unwrap()
    }

    fn trash(&self) -> PathBuf {
        self.dir.join("trash")
    }

    /// Every chunk is in the world with its bytes or in the undo store.
    fn check_nothing_lost(&self) {
        let mut trashed: FxHashMap<ChunkPos, Arc<[u8]>> = FxHashMap::default();
        for run in RunDir::list(&self.trash(), "minecraft:overworld") {
            for file in run.batches().unwrap() {
                for e in trash::read_batch(&file).unwrap() {
                    if e.stream == Stream::Chunk {
                        trashed.insert(e.pos, e.bytes);
                    }
                }
            }
        }
        for (pos, (bytes, _)) in &self.records {
            match self.chunk(*pos) {
                Some(now) => assert_eq!(&now, bytes, "{pos:?} changed"),
                None => assert_eq!(trashed.get(pos), Some(bytes), "{pos:?} lost"),
            }
        }
    }

    fn plan(&self, protected: &Protected) -> Plan {
        scan(
            &self.target,
            &RULES,
            protected,
            &Control::default(),
            &Offline,
        )
        .unwrap()
        .unwrap()
    }

    fn start(&self, plan: &Plan) -> RunDir {
        let run = RunDir::create(&self.trash(), "minecraft:overworld").unwrap();
        state(plan).save(&run).unwrap();
        run
    }

    fn apply(
        &self,
        protected: &Protected,
        run: &RunDir,
        from: usize,
        guard: &dyn Guard,
    ) -> Applied {
        let plan = RunState::load(run).unwrap().plan;
        let control = Control::default();
        apply(
            &self.target,
            &RULES,
            protected,
            &plan,
            run,
            from,
            &control,
            guard,
            &mut |next, done| {
                let mut s = RunState::load(run).unwrap();
                s.next = next;
                s.removed = done.removed;
                s.save(run).unwrap();
            },
        )
        .unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.pool.shutdown();
        let _ = soulshale_platform::fs::remove_dir_all(&self.dir);
    }
}

fn positions() -> Vec<ChunkPos> {
    let mut out = Vec::new();
    for x in [0, 1, 2, 3, 33, 34, 35] {
        for z in 0..3 {
            out.push(ChunkPos::new(x, z));
        }
    }
    out
}

fn state(plan: &Plan) -> RunState {
    RunState {
        plan: plan.clone(),
        settings: RULES,
        format: "anvil".to_owned(),
        state: "running".to_owned(),
        next: 0,
        removed: 0,
        freed: 0,
    }
}

/// Every third chunk was inhabited, one holds a named mob, one is protected: the rest is
/// planned, removed, compacted away and put back by undo exactly as it was.
#[test]
fn trim_and_undo_round_trip() {
    let world = World::new("round-trip");
    let mut protected = Protected::default();
    protected.add(ChunkPos::new(34, 1), 0, Keep::Protected);
    let plan = world.plan(&protected);
    let mut planned: Vec<ChunkPos> = plan.regions.iter().flat_map(|r| r.chunks.clone()).collect();
    planned.sort_unstable();
    let mut expected: Vec<ChunkPos> = positions()
        .into_iter()
        .enumerate()
        .filter(|&(i, pos)| i % 3 != 0 && pos != ChunkPos::new(3, 1) && pos != ChunkPos::new(34, 1))
        .map(|(_, p)| p)
        .collect();
    expected.sort_unstable();
    assert_eq!(planned, expected);
    assert_eq!(plan.scanned, positions().len() as u64);
    assert!(plan.kept.contains(&(Keep::Inhabited, 7)), "{:?}", plan.kept);
    assert!(plan.kept.contains(&(Keep::Entity, 1)), "{:?}", plan.kept);
    assert!(plan.kept.contains(&(Keep::Protected, 1)), "{:?}", plan.kept);
    assert_eq!(Plan::from_json(&plan.to_json()).unwrap(), plan);

    let before = crate::trim::stored_bytes(&world.dir);
    let run = world.start(&plan);
    let applied = world.apply(&protected, &run, 0, &Offline);
    assert_eq!(applied.removed, expected.len() as u64);
    assert!(!applied.stopped);
    for pos in &expected {
        assert_eq!(world.chunk(*pos), None, "{pos:?}");
    }
    let after = crate::trim::stored_bytes(&world.dir);
    assert!(after < before, "{before} -> {after}");
    assert_eq!(applied.freed, before - after);
    world.check_nothing_lost();

    // A chunk generated again meanwhile stays as it is.
    let regenerated = expected[0];
    blocking::put(
        &*world.target.store,
        vec![(
            RecordKey::chunk(DimensionId(0), regenerated),
            world.records[&expected[1]].0.clone(),
        )],
    );
    let undone = undo(&world.target, &run, &Control::default(), &Offline).unwrap();
    assert_eq!(undone.restored, expected.len() as u64 - 1);
    assert_eq!(undone.present, 1);
    for (pos, (bytes, _)) in &world.records {
        if *pos != regenerated {
            assert_eq!(world.chunk(*pos).as_ref(), Some(bytes), "{pos:?}");
        }
    }
}

/// Stops on the owner after half of a region's chunks were removed and before the rest, as a
/// crash there would: nothing is lost, a resumed run finishes, undo brings back everything.
struct CrashGuard {
    region: Mutex<usize>,
    crash_at: usize,
}

impl Guard for CrashGuard {
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Vec<ChunkPos>> {
        let mut region = self.region.lock().unwrap();
        *region += 1;
        if *region < self.crash_at {
            return Some(change(candidates));
        }
        let half = candidates[..candidates.len() / 2].to_vec();
        let _ = change(half);
        None
    }
}

#[test]
fn killed_during_a_trim() {
    let world = World::new("crash");
    let protected = Protected::default();
    let plan = world.plan(&protected);
    assert_eq!(plan.regions.len(), 2);
    for crash_at in [1, 2] {
        let run = world.start(&plan);
        let guard = CrashGuard {
            region: Mutex::new(0),
            crash_at,
        };
        let applied = world.apply(&protected, &run, 0, &guard);
        assert!(applied.stopped);
        world.check_nothing_lost();
        // The run goes on where its progress says.
        let next = RunState::load(&run).unwrap().next;
        assert_eq!(next, crash_at - 1);
        world.apply(&protected, &run, next, &Offline);
        world.check_nothing_lost();
        for runs in RunDir::list(&world.trash(), "minecraft:overworld")
            .iter()
            .rev()
        {
            undo(&world.target, runs, &Control::default(), &Offline).unwrap();
        }
        for (pos, (bytes, _)) in &world.records {
            assert_eq!(world.chunk(*pos).as_ref(), Some(bytes), "{pos:?}");
        }
        for run in RunDir::list(&world.trash(), "minecraft:overworld") {
            run.remove().unwrap();
        }
    }
}

/// The world saves a chunk while the trim works on its region: that chunk stays with the
/// new bytes.
struct SavingGuard {
    store: Arc<dyn ChunkStore>,
    saved: Arc<[u8]>,
}

impl Guard for SavingGuard {
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Vec<ChunkPos>> {
        let first = candidates[0];
        blocking::put(
            &*self.store,
            vec![(
                RecordKey::chunk(DimensionId(0), first),
                Arc::clone(&self.saved),
            )],
        );
        Some(change(candidates))
    }
}

#[test]
fn chunks_saved_meanwhile_stay() {
    let world = World::new("saved");
    let protected = Protected::default();
    let plan = world.plan(&protected);
    let run = world.start(&plan);
    let saved = world.records[&ChunkPos::new(0, 0)].0.clone();
    let guard = SavingGuard {
        store: Arc::clone(&world.target.store),
        saved: Arc::clone(&saved),
    };
    let applied = world.apply(&protected, &run, 0, &guard);
    let firsts: Vec<ChunkPos> = plan.regions.iter().map(|r| r.chunks[0]).collect();
    assert_eq!(applied.removed, plan.chunks() - firsts.len() as u64);
    for pos in firsts {
        assert_eq!(world.chunk(pos), Some(Arc::clone(&saved)), "{pos:?}");
    }
}

/// Compaction keeps every record of a file and its format readable; the own format too.
#[test]
fn compaction_keeps_the_records() {
    let dir = std::env::temp_dir().join(format!("soulshale-trim-compact-{}", std::process::id()));
    let _ = soulshale_platform::fs::remove_dir_all(&dir);
    for format in [WorldFormat::Anvil, WorldFormat::Soulshale] {
        let (pool, target) = World::open(&dir.join(format.name()), format);
        let records: Vec<(RecordKey, Arc<[u8]>)> = (0..64_u8)
            .map(|i| {
                let mut bytes = vec![i; 5000 + usize::from(i) * 37];
                bytes[0] = Compression::None.id();
                let pos = ChunkPos::new(i32::from(i % 32), i32::from(i / 32));
                (RecordKey::chunk(DimensionId(0), pos), Arc::from(bytes))
            })
            .collect();
        blocking::put(&*target.store, records.clone());
        let deleted: Vec<StoreOp> = records
            .iter()
            .step_by(2)
            .map(|(k, _)| StoreOp::Delete(*k))
            .collect();
        blocking::run(&*target.store, deleted);
        blocking::commit(&*target.store).unwrap();
        let (before, after) = target
            .store
            .compact(Stream::Chunk, (0, 0))
            .unwrap()
            .unwrap();
        assert!(after < before, "{format:?}: {before} -> {after}");
        let keys: Vec<RecordKey> = records.iter().map(|(k, _)| *k).collect();
        for (i, (got, (_, bytes))) in blocking::get(&*target.store, &keys)
            .into_iter()
            .zip(&records)
            .enumerate()
        {
            let got = got.unwrap();
            if i % 2 == 0 {
                assert_eq!(got, None);
            } else {
                assert_eq!(got.as_ref(), Some(bytes), "{format:?} {i}");
            }
        }
        // Writes go on into the new file; a store opened later sees them.
        blocking::put(&*target.store, vec![records[0].clone()]);
        blocking::commit(&*target.store).unwrap();
        pool.shutdown();
        let (pool, target) = World::open(&dir.join(format.name()), format);
        let got = blocking::get(&*target.store, &[records[0].0, records[1].0]);
        assert_eq!(got[0].as_ref().unwrap().as_ref(), Some(&records[0].1));
        assert_eq!(got[1].as_ref().unwrap().as_ref(), Some(&records[1].1));
        // A file that holds nothing goes.
        let all: Vec<StoreOp> = records.iter().map(|(k, _)| StoreOp::Delete(*k)).collect();
        blocking::run(&*target.store, all);
        let (_, after) = target
            .store
            .compact(Stream::Chunk, (0, 0))
            .unwrap()
            .unwrap();
        assert_eq!(after, 0);
        assert!(
            !dir.join(format.name())
                .join("region")
                .join(format!("r.0.0.{}", format.extension()))
                .exists()
        );
        pool.shutdown();
    }
    let _ = soulshale_platform::fs::remove_dir_all(&dir);
}
