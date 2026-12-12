//! Scanning, trimming and undoing on a dimension's store. The same code runs on a live world
//! (its [`Guard`] asks the world thread which chunks are free) and on a stopped server
//! ([`Offline`]). Everything runs on the calling thread with background IO priority.
//!
//! A trim of a region: claim its chunks ([`Watch::claim`]), read them, judge them again,
//! write the ones to remove into the undo store and sync it, remove them where the world did
//! not write them meanwhile, compact the region files. A crash at any point leaves each chunk
//! either in the world or in the undo store; a resumed run redoes the region it was in.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_chunk::slots::ChunkCodec;
use soulshale_chunk::store::{
    ChunkStore, Completion, CompletionTarget, DimensionId, Priority, RecordKey, StoreOp,
    StoreResult, Stream, Token,
};

use super::rules::{self, Rules};
use super::trash::{self, Entry, RunDir};
use super::{Control, Keep, Plan, Protected, RegionPlan, Settings, Watch};

/// A dimension to trim.
pub struct Target {
    /// Its store, wrapped in a [`super::WatchedStore`].
    pub store: Arc<dyn ChunkStore>,
    /// The watch of that store.
    pub watch: Arc<Watch>,
    /// Its chunk codec.
    pub codec: Arc<dyn ChunkCodec>,
    /// Its id in the store.
    pub dimension: DimensionId,
    /// Its key, e.g. `minecraft:overworld`.
    pub name: String,
    /// Its folder.
    pub dir: PathBuf,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("name", &self.name)
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// What runs on the owner of the chunks: gets the positions that may change, returns those
/// it changed.
pub type Change = Box<dyn FnOnce(Vec<ChunkPos>) -> Vec<ChunkPos> + Send>;

/// The owner of a dimension's chunks.
pub trait Guard {
    /// Blocks while the trim is paused (or the server busy); `false`: end now.
    fn proceed(&self, control: &Control) -> bool {
        loop {
            if control.stopped() {
                return false;
            }
            if !control.paused.load(Ordering::Relaxed) {
                return true;
            }
            soulshale_platform::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Runs `change` with those of `candidates` that may change now (not loaded, no player
    /// near); `None` if the owner is gone.
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Vec<ChunkPos>>;
}

/// The guard of a stopped server: every chunk may change.
#[derive(Clone, Copy, Debug, Default)]
pub struct Offline;

impl Guard for Offline {
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Vec<ChunkPos>> {
        Some(change(candidates))
    }
}

/// The regions of a dimension that have a file in `folder` (`region`, `entities`, `poi`).
fn region_files(dir: &Path, folder: &str) -> Vec<(i32, i32)> {
    let Ok(entries) = soulshale_platform::fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut out: Vec<(i32, i32)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let rest = name
                .strip_suffix(".mca")
                .or_else(|| name.strip_suffix(".vwr"))?
                .strip_prefix("r.")?;
            let (x, z) = rest.split_once('.')?;
            Some((x.parse().ok()?, z.parse().ok()?))
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn ops(store: &dyn ChunkStore, ops: Vec<StoreOp>) -> Vec<StoreResult> {
    crate::blocking::run_with(store, ops, Priority::Background)
}

/// The chunks of a region that have a record in `stream`.
fn present(target: &Target, stream: Stream, region: (i32, i32)) -> io::Result<Vec<ChunkPos>> {
    let positions: Vec<ChunkPos> = (0..32 * 32)
        .map(|i| ChunkPos::new(region.0 * 32 + i % 32, region.1 * 32 + i / 32))
        .collect();
    let keys = positions.iter().map(|&pos| {
        StoreOp::Meta(RecordKey {
            dimension: target.dimension,
            pos,
            stream,
        })
    });
    let mut out = Vec::new();
    for (pos, result) in positions.iter().zip(ops(&*target.store, keys.collect())) {
        match result {
            StoreResult::Meta(_) | StoreResult::Record(..) => out.push(*pos),
            StoreResult::Failed(e) => return Err(e),
            _ => {}
        }
    }
    Ok(out)
}

/// The records of `positions` in the three streams.
fn read_streams(target: &Target, positions: &[ChunkPos]) -> Vec<[StoreResult; 3]> {
    let d = target.dimension;
    let list = positions
        .iter()
        .flat_map(|&p| {
            [
                StoreOp::Get(RecordKey::chunk(d, p)),
                StoreOp::Get(RecordKey::entities(d, p)),
                StoreOp::Get(RecordKey::poi(d, p)),
            ]
        })
        .collect();
    let mut results = ops(&*target.store, list).into_iter();
    let mut out = Vec::with_capacity(positions.len());
    while let (Some(a), Some(b), Some(c)) = (results.next(), results.next(), results.next()) {
        out.push([a, b, c]);
    }
    out
}

/// Whether a stored chunk may be trimmed.
fn judge_one(
    target: &Target,
    rules: Rules,
    protected: &Protected,
    pos: ChunkPos,
    records: &[StoreResult; 3],
) -> Result<(), Keep> {
    if let Some(why) = protected.get(pos) {
        return Err(why);
    }
    let StoreResult::Record(meta, bytes) = &records[0] else {
        return Err(Keep::Unreadable);
    };
    let chunk = target
        .codec
        .decode(pos, meta, bytes)
        .map_err(|_| Keep::Unreadable)?
        .value;
    let entities = match &records[1] {
        StoreResult::Record(meta, bytes) => {
            target
                .codec
                .decode_entities(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?
                .value
        }
        StoreResult::Missing => Vec::new(),
        _ => return Err(Keep::Unreadable),
    };
    if matches!(records[2], StoreResult::Failed(_)) {
        return Err(Keep::Unreadable);
    }
    rules::judge(&rules, &chunk, &entities)
}

fn record_len(result: &StoreResult) -> u64 {
    match result {
        StoreResult::Record(_, bytes) => bytes.len() as u64,
        _ => 0,
    }
}

/// Protects the chunks around lit portals and lodestones of the dimension's POI records.
/// `false` when it was stopped.
///
/// # Errors
/// When the store cannot be read.
pub fn protect_poi(
    target: &Target,
    radius: i32,
    protected: &mut Protected,
    control: &Control,
    guard: &dyn Guard,
) -> io::Result<bool> {
    for region in region_files(&target.dir, "poi") {
        if !guard.proceed(control) {
            return Ok(false);
        }
        let positions = present(target, Stream::Poi, region)?;
        let gets = positions
            .iter()
            .map(|&p| StoreOp::Get(RecordKey::poi(target.dimension, p)))
            .collect();
        for (&pos, result) in positions.iter().zip(ops(&*target.store, gets)) {
            let StoreResult::Record(meta, bytes) = result else {
                continue;
            };
            match target
                .codec
                .decode_poi(pos, &meta, &bytes)
                .map(|poi| poi.value)
            {
                Ok(Some(poi)) => {
                    for place in rules::player_places(&poi) {
                        protected.add_block(place, radius, Keep::Protected);
                    }
                }
                Ok(None) => {}
                Err(_) => protected.add(pos, 0, Keep::Unreadable),
            }
        }
    }
    Ok(true)
}

/// Finds the chunks to trim without changing anything; `None` when it was stopped.
///
/// # Errors
/// When the store cannot be read.
pub fn scan(
    target: &Target,
    settings: &Settings,
    protected: &Protected,
    control: &Control,
    guard: &dyn Guard,
) -> io::Result<Option<Plan>> {
    let regions = region_files(&target.dir, "region");
    control
        .regions_total
        .store(regions.len() as u64, Ordering::Relaxed);
    control.regions_done.store(0, Ordering::Relaxed);
    let mut kept: FxHashMap<Keep, u64> = FxHashMap::default();
    let mut plan = Plan {
        dimension: target.name.clone(),
        ..Plan::default()
    };
    for region in regions {
        if !guard.proceed(control) {
            return Ok(None);
        }
        let positions = present(target, Stream::Chunk, region)?;
        let mut found = RegionPlan {
            region,
            chunks: Vec::new(),
            bytes: 0,
        };
        for (&pos, records) in positions.iter().zip(read_streams(target, &positions)) {
            if matches!(records[0], StoreResult::Missing) {
                continue;
            }
            plan.scanned += 1;
            control.chunks_seen.fetch_add(1, Ordering::Relaxed);
            match judge_one(target, settings.rules, protected, pos, &records) {
                Ok(()) => {
                    found.chunks.push(pos);
                    found.bytes += records.iter().map(record_len).sum::<u64>();
                }
                Err(why) => *kept.entry(why).or_default() += 1,
            }
        }
        if !found.chunks.is_empty() {
            plan.regions.push(found);
        }
        control.regions_done.fetch_add(1, Ordering::Relaxed);
    }
    plan.kept = Keep::ALL
        .into_iter()
        .filter_map(|k| kept.get(&k).map(|&n| (k, n)))
        .collect();
    Ok(Some(plan))
}

/// Waits for `n` results of a batch; returns how many failed.
fn wait(inbox: &Receiver<Completion>, n: usize) -> usize {
    let mut got = 0;
    let mut failed = 0;
    while got < n {
        match inbox.recv() {
            Ok(Completion::Op { result, .. }) => {
                got += 1;
                if let StoreResult::Failed(e) = result {
                    if failed == 0 {
                        log::warn!("Trim: a record could not be changed: {e}");
                    }
                    failed += 1;
                }
            }
            Ok(Completion::Commit { .. }) => {}
            Err(_) => return failed + (n - got),
        }
    }
    failed
}

/// What [`apply`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Chunks removed.
    pub removed: u64,
    /// Bytes the region files shrank by.
    pub freed: u64,
    /// Whether it ended before the last region (stopped, or the world is gone).
    pub stopped: bool,
}

/// Trims the regions of `plan` from index `from` on; `done(i)` after region `i - 1`.
///
/// # Errors
/// When the store cannot be read or the undo store cannot be written; nothing of the region
/// in progress was removed then.
#[allow(
    clippy::too_many_arguments,
    reason = "one call site per caller, plain inputs"
)]
pub fn apply(
    target: &Target,
    settings: &Settings,
    protected: &Protected,
    plan: &Plan,
    run: &RunDir,
    from: usize,
    control: &Control,
    guard: &dyn Guard,
    done: &mut dyn FnMut(usize, Applied),
) -> io::Result<Applied> {
    let mut total = Applied::default();
    control
        .regions_total
        .store(plan.regions.len() as u64, Ordering::Relaxed);
    control.regions_done.store(from as u64, Ordering::Relaxed);
    for (index, region) in plan.regions.iter().enumerate().skip(from) {
        if !guard.proceed(control) {
            total.stopped = true;
            return Ok(total);
        }
        target.watch.claim(&region.chunks);
        let result = trim_region(target, settings.rules, protected, region, run, guard);
        target.watch.release(&region.chunks);
        let Some((removed, freed)) = result? else {
            total.stopped = true;
            return Ok(total);
        };
        total.removed += removed;
        total.freed += freed;
        control.removed.fetch_add(removed, Ordering::Relaxed);
        control.freed.fetch_add(freed, Ordering::Relaxed);
        control.regions_done.fetch_add(1, Ordering::Relaxed);
        done(index + 1, total);
    }
    Ok(total)
}

/// Trims the claimed chunks of one region: removed chunks and bytes freed; `None` if the
/// owner is gone.
fn trim_region(
    target: &Target,
    rules: Rules,
    protected: &Protected,
    region: &RegionPlan,
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<(u64, u64)>> {
    let mut entries = Vec::new();
    let mut candidates = Vec::new();
    for (&pos, records) in region
        .chunks
        .iter()
        .zip(read_streams(target, &region.chunks))
    {
        if records.iter().any(|r| matches!(r, StoreResult::Failed(_))) {
            continue;
        }
        if !matches!(records[0], StoreResult::Record(..))
            || judge_one(target, rules, protected, pos, &records).is_err()
        {
            continue;
        }
        candidates.push(pos);
        for (stream, record) in [Stream::Chunk, Stream::Entities, Stream::Poi]
            .into_iter()
            .zip(records)
        {
            if let StoreResult::Record(meta, bytes) = record {
                entries.push(Entry {
                    stream,
                    pos,
                    meta,
                    bytes,
                });
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Some((0, 0)));
    }
    // Durable before anything is removed.
    run.write_batch(region.region, &entries)?;
    let (to, inbox) = CompletionTarget::channel();
    let watch = Arc::clone(&target.watch);
    let d = target.dimension;
    let change: Change = Box::new(move |free| {
        watch.change_untouched(
            &free,
            &mut |pos| {
                vec![
                    StoreOp::Delete(RecordKey::chunk(d, pos)),
                    StoreOp::Delete(RecordKey::entities(d, pos)),
                    StoreOp::Delete(RecordKey::poi(d, pos)),
                ]
            },
            Token(0),
            to,
        )
    });
    let Some(removed) = guard.on_owner(candidates, change) else {
        return Ok(None);
    };
    wait(&inbox, removed.len() * 3);
    let mut freed = 0;
    if !removed.is_empty() {
        for stream in [Stream::Chunk, Stream::Entities, Stream::Poi] {
            match target.store.compact(stream, region.region) {
                Ok(Some((before, after))) => freed += before.saturating_sub(after),
                Ok(None) => {}
                Err(e) => log::warn!(
                    "Trim: region {} {} of {} was not compacted: {e}",
                    region.region.0,
                    region.region.1,
                    target.name
                ),
            }
        }
    }
    Ok(Some((removed.len() as u64, freed)))
}

/// What [`undo`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Undone {
    /// Chunks put back.
    pub restored: u64,
    /// Chunks left as they are: generated again (or never removed), loaded or near players.
    pub present: u64,
    /// Undo files that are damaged and were skipped.
    pub damaged: u64,
    /// Whether it ended early.
    pub stopped: bool,
}

/// Puts the chunks of `run` back where the world holds none now.
///
/// # Errors
/// When the run cannot be read or the store fails.
pub fn undo(
    target: &Target,
    run: &RunDir,
    control: &Control,
    guard: &dyn Guard,
) -> io::Result<Undone> {
    let mut total = Undone::default();
    let files = run.batches()?;
    control
        .regions_total
        .store(files.len() as u64, Ordering::Relaxed);
    control.regions_done.store(0, Ordering::Relaxed);
    for file in files {
        if !guard.proceed(control) {
            total.stopped = true;
            break;
        }
        let entries = match trash::read_batch(&file) {
            Ok(entries) => entries,
            Err(e) => {
                log::error!("Trim undo: {e}; its chunks cannot be put back");
                total.damaged += 1;
                continue;
            }
        };
        let mut by_pos: FxHashMap<ChunkPos, Vec<Entry>> = FxHashMap::default();
        for entry in entries {
            by_pos.entry(entry.pos).or_default().push(entry);
        }
        let mut positions: Vec<ChunkPos> = by_pos.keys().copied().collect();
        positions.sort_unstable();
        target.watch.claim(&positions);
        let result = restore(target, &positions, by_pos, guard);
        target.watch.release(&positions);
        let Some(restored) = result? else {
            total.stopped = true;
            break;
        };
        total.restored += restored;
        total.present += positions.len() as u64 - restored;
        control.removed.fetch_add(restored, Ordering::Relaxed);
        control.regions_done.fetch_add(1, Ordering::Relaxed);
    }
    crate::blocking::commit(&*target.store)?;
    Ok(total)
}

/// Puts back the claimed chunks of one undo file that are missing; `None` if the owner is
/// gone.
fn restore(
    target: &Target,
    positions: &[ChunkPos],
    by_pos: FxHashMap<ChunkPos, Vec<Entry>>,
    guard: &dyn Guard,
) -> io::Result<Option<u64>> {
    let d = target.dimension;
    let metas = positions
        .iter()
        .map(|&p| StoreOp::Meta(RecordKey::chunk(d, p)))
        .collect();
    let mut missing = Vec::new();
    for (&pos, result) in positions.iter().zip(ops(&*target.store, metas)) {
        match result {
            StoreResult::Missing => missing.push(pos),
            StoreResult::Failed(e) => return Err(e),
            _ => {}
        }
    }
    let counts: FxHashMap<ChunkPos, usize> = by_pos.iter().map(|(p, e)| (*p, e.len())).collect();
    let (to, inbox) = CompletionTarget::channel();
    let watch = Arc::clone(&target.watch);
    let change: Change = Box::new(move |free| {
        watch.change_untouched(
            &free,
            &mut |pos| {
                by_pos.get(&pos).map_or_else(Vec::new, |entries| {
                    entries
                        .iter()
                        .map(|e| StoreOp::Put {
                            key: RecordKey {
                                dimension: d,
                                pos,
                                stream: e.stream,
                            },
                            meta: e.meta,
                            bytes: Arc::clone(&e.bytes),
                        })
                        .collect()
                })
            },
            Token(0),
            to,
        )
    });
    let Some(restored) = guard.on_owner(missing, change) else {
        return Ok(None);
    };
    let n = restored
        .iter()
        .map(|p| counts.get(p).copied().unwrap_or(0))
        .sum();
    let failed = wait(&inbox, n);
    if failed > 0 {
        return Err(io::Error::other(format!(
            "{failed} records could not be put back"
        )));
    }
    Ok(Some(restored.len() as u64))
}

/// A run's plan, settings and progress (`run.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunState {
    /// The plan.
    pub plan: Plan,
    /// The settings it was planned with.
    pub settings: Settings,
    /// The world format of the records in its undo store.
    pub format: String,
    /// `running`, `paused`, `done`, `cancelled` or `undone`.
    pub state: String,
    /// The index of the next region to trim.
    pub next: usize,
    /// Chunks removed so far.
    pub removed: u64,
    /// Bytes freed so far.
    pub freed: u64,
}

impl RunState {
    /// Writes it to the run's `run.json`.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn save(&self, run: &RunDir) -> io::Result<()> {
        let mut value = self.plan.to_json();
        value["format"] = self.format.clone().into();
        value["state"] = self.state.clone().into();
        value["next"] = self.next.into();
        value["removed"] = self.removed.into();
        value["freed"] = self.freed.into();
        value["max_inhabited_ticks"] = self.settings.rules.max_inhabited_ticks.into();
        value["protect_radius"] = self.settings.protect_radius.into();
        value["spawn_radius"] = self.settings.spawn_radius.into();
        run.write_meta(&value)
    }

    /// Reads a run's `run.json`.
    ///
    /// # Errors
    /// When it is missing or no run.
    pub fn load(run: &RunDir) -> io::Result<RunState> {
        let value = run.read_meta()?;
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let int = |key: &str| value.get(key).and_then(serde_json::Value::as_i64);
        let count = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        let radius = |key: &str| int(key).and_then(|v| i32::try_from(v).ok()).unwrap_or(64);
        Ok(RunState {
            plan: Plan::from_json(&value)?,
            settings: Settings {
                rules: Rules {
                    max_inhabited_ticks: int("max_inhabited_ticks").unwrap_or(0),
                },
                protect_radius: radius("protect_radius"),
                spawn_radius: radius("spawn_radius"),
            },
            format: text("format"),
            state: text("state"),
            next: usize::try_from(count("next")).unwrap_or(usize::MAX),
            removed: count("removed"),
            freed: count("freed"),
        })
    }
}

#[cfg(test)]
mod tests;
