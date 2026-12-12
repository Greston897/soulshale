//! Applying finished jobs: loads, generation steps, cold packing and relights.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

impl Chunks {
    pub(super) fn drain_done(&mut self) -> bool {
        let mut any = false;
        while let Ok(done) = self
            .done_rx
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .try_recv()
        {
            any = true;
            match done {
                Done::Loaded(pos, Ok(Some(chunk)), entities)
                    if self.between_ticks
                        && chunk.value.status == ChunkStatus::Full
                        && chunk.value.light_on
                        && !chunk.value.biome_retrogen =>
                {
                    // The job is done; the chunk stays busy until it goes live.
                    self.in_flight -= 1;
                    self.loaded_between_ticks.push((pos, chunk, entities));
                    self.due_new.push(pos);
                }
                done => self.apply_done(done),
            }
        }
        while let Ok(completion) = self
            .inbox
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .try_recv()
        {
            any = true;
            self.apply_completion(completion);
        }
        any
    }

    /// Installs a result of the store.
    pub(super) fn apply_completion(&mut self, completion: Completion) {
        match completion {
            Completion::Op {
                token,
                index,
                result,
            } => {
                let Some(load) = self.loads.get_mut(&token) else {
                    // A save.
                    if let StoreResult::Failed(e) = result {
                        log::error!("Couldn't save a chunk in {}: {e}", self.info.dimension);
                    }
                    return;
                };
                match index {
                    0 => load.chunk = Some(result),
                    1 => load.entities = Some(result),
                    _ => load.poi = Some(result),
                }
                if load.chunk.is_none() || load.entities.is_none() || load.poi.is_none() {
                    return;
                }
                let Some(PendingLoad {
                    pos,
                    chunk: Some(chunk),
                    entities: Some(entities),
                    poi: Some(poi),
                }) = self.loads.remove(&token)
                else {
                    return;
                };
                if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                    holder.loading = None;
                }
                if matches!(chunk, StoreResult::Cancelled)
                    || matches!(entities, StoreResult::Cancelled)
                    || matches!(poi, StoreResult::Cancelled)
                {
                    self.waste.loads_cancelled += 1;
                    self.in_flight -= 1;
                    if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                        holder.busy = false;
                    }
                    self.wake(pos);
                    return;
                }
                let needs_decode = matches!(chunk, StoreResult::Record(..))
                    || matches!(entities, StoreResult::Record(..))
                    || matches!(poi, StoreResult::Record(..));
                if !needs_decode {
                    let chunk = load_result(chunk).map(|_| None);
                    let entities = load_result(entities).map(|_| None);
                    let poi = load_result(poi).map(|_| None);
                    self.apply_done(Done::Loaded(pos, chunk, (entities, poi)));
                    return;
                }
                let codec = Arc::clone(&self.slots.codec);
                let tx = self.done_tx.clone();
                let priority = self.holders.get(&pos).map_or(
                    job_priority(MAX_LEVEL + NOT_URGENT, MAX_LEVEL, 0),
                    |h| {
                        let reach = ChunkStatus::Empty.reach();
                        job_priority(urgency(h.level, reach, h.urgent), h.level, h.rank)
                    },
                );
                self.slots.executor.spawn(
                    priority,
                    Box::new(move || {
                        let chunk = load_result(chunk).and_then(|record| {
                            guard::decode(pos, || {
                                record
                                    .map(|(meta, bytes)| {
                                        codec
                                            .decode(pos, &meta, &bytes)
                                            .map(|chunk| chunk.map(Box::new))
                                    })
                                    .transpose()
                            })
                        });
                        let entities = load_result(entities).and_then(|record| {
                            guard::decode(pos, || {
                                record
                                    .map(|(meta, bytes)| codec.decode_entities(pos, &meta, &bytes))
                                    .transpose()
                            })
                        });
                        let poi = load_result(poi).and_then(|record| {
                            guard::decode(pos, || {
                                record
                                    .map(|(meta, bytes)| codec.decode_poi(pos, &meta, &bytes))
                                    .transpose()
                            })
                        });
                        tx.send(Done::Loaded(pos, chunk, (entities, poi)));
                    }),
                );
            }
            Completion::Commit { round, result } => {
                self.committing = false;
                if let Err(e) = result {
                    log::error!(
                        "Couldn't commit saved chunks of {}: {e}",
                        self.info.dimension
                    );
                }
                let mut index = 0;
                while index < self.commit_waiters.len() {
                    if self.commit_waiters[index].0 <= round {
                        let (_, then) = self.commit_waiters.swap_remove(index);
                        then();
                    } else {
                        index += 1;
                    }
                }
            }
        }
    }

    /// A finished load: the chunk (or a new one) goes into its holder with its stored entities.
    /// What the codec upgraded from an older version is marked unsaved, so the next save
    /// writes it once in the current version (Vanilla saves every upgraded record).
    pub(super) fn apply_loaded(
        &mut self,
        pos: ChunkPos,
        result: io::Result<Option<Decoded<Box<ProtoChunk>>>>,
        (entities, poi): LoadedRecords,
    ) {
        if let Err(e) = &result
            && let Some(&old) = TooOldRecord::of(e)
        {
            self.refuse(pos, old);
            return;
        }
        let mut upgraded = false;
        let mut chunk = match result {
            Ok(Some(chunk)) => {
                upgraded = chunk.upgraded;
                *chunk.value
            }
            Ok(None) => self.slots.generator.new_chunk(pos),
            Err(e) => {
                log::error!(
                    "Couldn't load chunk {}, {} in {}: {e}; generating it again",
                    pos.x,
                    pos.z,
                    self.info.dimension
                );
                self.slots.generator.new_chunk(pos)
            }
        };
        let mut entities_upgraded = false;
        let entities_stored = match entities {
            Ok(Some(entities)) => {
                entities_upgraded = entities.upgraded;
                chunk.entities = entities.value;
                true
            }
            Ok(None) => false,
            Err(e) => {
                log::error!(
                    "Couldn't load the entities of chunk {}, {} in {}: {e}",
                    pos.x,
                    pos.z,
                    self.info.dimension
                );
                false
            }
        };
        let mut poi_upgraded = false;
        match poi {
            Ok(poi) => {
                let poi = poi.unwrap_or_default();
                poi_upgraded = poi.upgraded;
                chunk.poi = poi.value;
            }
            Err(e) => log::error!(
                "Couldn't load the POI of chunk {}, {} in {}: {e}",
                pos.x,
                pos.z,
                self.info.dimension
            ),
        }
        let mut dirty = upgraded || chunk.status == ChunkStatus::Empty;
        // Stored light that is not trusted is computed again (Vanilla: `isLightOn`): the
        // chunk runs the light steps again, the holder keeps its stored status.
        let mut relit_from = None;
        let retrogen = chunk.biome_retrogen;
        // So does a chunk whose biomes per block wait for the noise biomes around it (stored
        // before 26.4): the light step, which has them, zooms its biomes.
        if chunk.status > ChunkStatus::Features && (!chunk.light_on || chunk.biome_retrogen) {
            relit_from = Some(chunk.status);
            chunk.status = ChunkStatus::Features;
            dirty = true;
        }
        let lit = chunk.status >= ChunkStatus::InitializeLight;
        if lit && self.info.has_sky_light {
            chunk.chunk.light_mut().reset_sky_sources();
        }
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.chunk = Slot::Live(Arc::new(chunk));
            holder.sync_full(pos, &mut self.ready);
            holder.busy = false;
            holder.entities_stored = entities_stored;
            holder.relit_from = relit_from;
            holder.retrogen = retrogen;
            if dirty {
                holder.touch(pos, &mut self.changed);
            }
            if entities_upgraded {
                holder.touch_entities(pos, &mut self.changed);
            }
            if poi_upgraded {
                holder.touch_poi(pos, &mut self.changed);
            }
            if lit {
                self.restore_kept_light(pos);
            }
            self.promote(pos);
            self.wake(pos);
        }
    }

    /// A stored chunk too old to upgrade: it is never generated again and never saved over its
    /// record (its entities and POI records are not taken either). The holder keeps an empty
    /// placeholder that takes no step ([`Holder::refused`]), so the chunk stays unloaded for
    /// players and the chunks next to it that still need generating wait, like they do while
    /// the generator failed.
    #[cold]
    fn refuse(&mut self, pos: ChunkPos, old: TooOldRecord) {
        if self.refused.insert(pos) {
            log::error!(
                "Chunk {}, {} of the world {} ({}) was last saved by a Minecraft version older \
                 than 1.20 (data version {}); this server upgrades chunks from 1.20 on. The \
                 chunk stays unloaded and is neither generated again nor saved. Stop the \
                 server, open the world once with Vanilla {} (`java -jar server.jar \
                 --forceUpgrade`) and start again.",
                pos.x,
                pos.z,
                self.info.dir.display(),
                self.info.dimension,
                old.data_version,
                soulshale_data::version::VERSION_ID
            );
        }
        let chunk = self.slots.generator.new_chunk(pos);
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.chunk = Slot::Live(Arc::new(chunk));
            holder.sync_full(pos, &mut self.ready);
            holder.busy = false;
            holder.refused = true;
            self.wake(pos);
        }
    }

    /// A job of `pos` finished: counted as done for nothing when no ticket needs the chunk any
    /// more.
    fn count_unneeded(&mut self, pos: ChunkPos) {
        if self.holders.get(&pos).is_none_or(|h| h.level > MAX_LEVEL) {
            self.waste.done_unneeded += 1;
        }
    }

    pub(super) fn apply_done(&mut self, done: Done) {
        match done {
            Done::Loaded(pos, result, entities) => {
                self.in_flight -= 1;
                self.count_unneeded(pos);
                self.apply_loaded(pos, result, entities);
            }
            Done::Stepped {
                status,
                targets,
                written,
                relight,
                patches,
            } => {
                self.in_flight -= 1;
                self.patch_finished(patches);
                for mut target in targets {
                    target.status = status;
                    let pos = target.pos;
                    self.count_unneeded(pos);
                    self.put_back(pos, Arc::new(target));
                    if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                        holder.busy = false;
                        holder.unneeded = None;
                    }
                    self.wake(pos);
                }
                for mut chunk in written {
                    let pos = chunk.pos;
                    if chunk.status >= ChunkStatus::InitializeLight {
                        self.keep_light(&mut chunk);
                    }
                    self.put_back(pos, chunk);
                    if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                        holder.busy = false;
                    }
                    self.wake(pos);
                }
                for (pos, blocks) in relight {
                    self.relight.entry(pos).or_default().extend(blocks);
                }
            }
            Done::Lit {
                targets,
                neighbours,
            } => {
                self.in_flight -= 1;
                for target in &targets {
                    let pos = target.pos;
                    self.count_unneeded(pos);
                    if let Some(holder) = self.holders.map_mut().get_mut(&pos)
                        && let Some(current) = holder.chunk.as_mut()
                    {
                        let current = Arc::make_mut(current);
                        let light = current.chunk.light_mut();
                        light.merge_max(target.chunk.light());
                        // The chunk keeps the layers the step found from the whole area
                        // around it.
                        light.adopt_layers(target.chunk.light(), true);
                        current.chunk.adopt_packed_blocks(&target.chunk);
                        current.light_on = true;
                        if current.biome_retrogen && !target.biome_retrogen {
                            for (index, section) in target.chunk.biome_sections().iter().enumerate()
                            {
                                *current.chunk.biomes_mut(index) = section.biomes().clone();
                            }
                            current.biome_retrogen = false;
                            current.noise_biomes.clone_from(&target.noise_biomes);
                        }
                        current.status = ChunkStatus::Light;
                        holder.sync_full(pos, &mut self.ready);
                        holder.busy = false;
                        holder.touch(pos, &mut self.changed);
                    }
                    self.wake(pos);
                }
                for neighbour in &neighbours {
                    self.merge_light(neighbour);
                }
                self.dead.other.push(Box::new(targets));
                for neighbour in neighbours {
                    self.dead.chunk(neighbour);
                }
            }
            Done::Skipped { target, written } => {
                self.in_flight -= 1;
                self.waste.steps_skipped += 1;
                for pos in std::iter::once(target).chain(written) {
                    if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                        holder.busy = false;
                        if pos == target {
                            holder.unneeded = None;
                        }
                    }
                    self.wake(pos);
                }
            }
            Done::Relit {
                changes,
                read,
                light,
                took,
            } => {
                self.relighting.clear();
                self.relights.time += took;
                self.apply_relit(changes, read, light);
                self.start_relights();
            }
            Done::Encoded {
                round,
                chunks,
                errors,
                failed,
            } => {
                self.encode_jobs -= 1;
                self.round_jobs -= usize::from(round);
                self.uncommitted = true;
                for (pos, e) in errors {
                    log::error!(
                        "Couldn't save chunk {}, {} in {}, it is kept in memory and saved again later: {e}",
                        pos.x,
                        pos.z,
                        self.info.dimension
                    );
                }
                for Snapshot { chunk, .. } in chunks {
                    if !round {
                        self.unloaded_encoding_bytes = self
                            .unloaded_encoding_bytes
                            .saturating_sub(chunk.chunk.heap_bytes());
                    }
                    if self
                        .encoding
                        .get(&chunk.pos)
                        .is_some_and(|(encoding, _)| Arc::ptr_eq(encoding, &chunk))
                    {
                        self.encoding.remove(&chunk.pos);
                    }
                    self.dead.chunk(chunk);
                }
                self.keep_failed(failed);
            }
            Done::Packed { chunk, packing } => self.apply_packed(chunk, packing),
        }
    }

    // --- Cold chunks (#298) --------------------------------------------------------------

    /// Whether a chunk is cold: full and accessible, but neither its holder nor its simulation
    /// level lets it tick (the border rings, everything outside the simulation distance).
    pub(super) fn is_cold(&self, pos: ChunkPos, holder: &Holder) -> bool {
        holder.is_full()
            && holder.level <= FULL_LEVEL
            && (holder.level > BLOCK_TICKING_LEVEL
                || self.simulation.level(pos) > BLOCK_TICKING_LEVEL)
    }

    /// The chunks whose simulation level stopped letting them tick since the last tick.
    pub(super) fn note_cooled(&mut self) {
        if self.settings.cold_chunks.is_none() {
            return;
        }
        let mut cooled = Vec::new();
        self.simulation.take_cooled(&mut cooled);
        for pos in cooled {
            self.note_cold(pos);
        }
    }

    /// A chunk may have become cold, or was unpacked: it is packed once it stayed cold for
    /// `cold-after` ticks.
    pub(super) fn note_cold(&mut self, pos: ChunkPos) {
        if self.settings.cold_chunks.is_none() {
            return;
        }
        let Some(holder) = self.holders.get(&pos) else {
            return;
        };
        if holder.chunk.is_cold() || !self.is_cold(pos, holder) {
            return;
        }
        let tick = self.tick;
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.warm_since = tick;
        }
        self.cold_queue
            .push_back((tick + self.settings.cold_after, pos));
    }

    /// Makes the chunks read since they were packed live again, and starts the jobs that pack
    /// the chunks cold for long enough.
    pub(super) fn run_cold(&mut self) {
        let mut thawed = Vec::new();
        self.thaw_log.take(&mut thawed);
        for pos in thawed {
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                holder.chunk.settle();
            }
            self.note_cold(pos);
        }
        let Some(codec) = self.settings.cold_chunks else {
            self.cold_queue.clear();
            return;
        };
        while let Some(&(due, pos)) = self.cold_queue.front() {
            if due > self.tick {
                break;
            }
            self.cold_queue.pop_front();
            let Some(holder) = self.holders.get(&pos) else {
                continue;
            };
            if holder.packing
                || holder.warm_since + self.settings.cold_after > self.tick
                || !self.is_cold(pos, holder)
            {
                continue;
            }
            let Some(chunk) = holder.chunk.live().filter(|_| !holder.chunk.is_cold()) else {
                continue;
            };
            if holder.busy || Arc::strong_count(chunk) > 1 {
                // A job or a save holds it: try again in a second.
                self.cold_queue.push_back((self.tick + 20, pos));
                continue;
            }
            let chunk = Arc::clone(chunk);
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                holder.packing = true;
            }
            let tx = self.done_tx.clone();
            self.slots.executor.spawn(
                job_priority(MAX_LEVEL + 1, MAX_LEVEL + 1, 0),
                Box::new(move || {
                    let packing = chunk.chunk.pack_cold(codec);
                    tx.send(Done::Packed { chunk, packing });
                }),
            );
        }
    }

    /// Packs a chunk with what its job made, if it is still cold and unchanged.
    pub(super) fn apply_packed(&mut self, chunk: Arc<ProtoChunk>, packing: Option<ColdPacking>) {
        let pos = chunk.pos;
        let Some(holder) = self.holders.get(&pos) else {
            return;
        };
        let cold = self.is_cold(pos, holder) && !holder.busy;
        let log = self.thaw_log.clone();
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        holder.packing = false;
        let Some(packing) = packing.filter(|_| cold) else {
            return;
        };
        if !holder.chunk.freeze(chunk, packing, &log) {
            // Changed or shared meanwhile: it is packed again later.
            self.cold_queue
                .push_back((self.tick + self.settings.cold_after, pos));
        }
    }

    /// Puts a chunk a job wrote back into its holder.
    pub(super) fn put_back(&mut self, pos: ChunkPos, chunk: Arc<ProtoChunk>) {
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            if let Slot::Live(old) = std::mem::replace(&mut holder.chunk, Slot::Live(chunk)) {
                self.dead.chunk(old);
            }
            holder.sync_full(pos, &mut self.ready);
            holder.touch(pos, &mut self.changed);
        }
    }

    /// Applies a light update, except where the light of a chunk it writes changed since the
    /// update read it (initial light of a neighbour arrived) or a job writes it now: the changes
    /// whose light reaches such a chunk are queued again. `read` is sorted by position (the
    /// job's [`Neighbours`]).
    ///
    /// The light of a changed block reaches at most the chunks next to its own, so changed
    /// chunks whose 3 × 3 areas share no chunk are independent: each group of overlapping areas
    /// computes the same light in a job of its own as together with the others, and is applied
    /// or queued again on its own.
    pub(super) fn apply_relit(
        &mut self,
        changes: Vec<(ChunkPos, Vec<BlockPos>)>,
        read: Vec<Arc<ProtoChunk>>,
        mut light: Vec<(ChunkPos, ChunkLight)>,
    ) {
        let mut groups = RelightGroups::new(changes.iter().map(|(center, _)| *center));
        let mut conflict = vec![false; changes.len()];
        // A written chunk outside every area (not expected): nothing can be applied alone.
        let mut stray = false;
        for (pos, _) in &light {
            let before = read
                .binary_search_by_key(pos, |chunk| chunk.pos)
                .ok()
                .map(|index| &read[index]);
            let now = self
                .holders
                .get(pos)
                .filter(|holder| !holder.busy)
                .and_then(|holder| holder.chunk.as_ref());
            let unchanged = match (now, before) {
                (Some(now), Some(before)) => {
                    Arc::ptr_eq(now, before) || now.chunk.light() == before.chunk.light()
                }
                // Unloaded meanwhile: nothing to write.
                (None, _) => !self.holders.contains_key(pos),
                (Some(_), None) => false,
            };
            if !unchanged {
                match groups.of(*pos) {
                    Some(group) => conflict[group] = true,
                    None => stray = true,
                }
            }
        }
        // The snapshots share the chunks with the holders: gone before the light is written,
        // `Arc::make_mut` below copies no chunk that only the holder holds.
        drop(read);
        let discarded = |groups: &mut RelightGroups, center: ChunkPos| {
            stray || groups.of(center).is_some_and(|group| conflict[group])
        };
        self.relights.computed += changes.len() as u64;
        for (center, blocks) in changes {
            if discarded(&mut groups, center) {
                self.relights.discarded += 1;
                self.relight.entry(center).or_default().extend(blocks);
            }
        }
        light.retain(|(pos, _)| !discarded(&mut groups, *pos));
        // The sections next to changed borders in the chunks around (`aroundAndAtBlockPos`).
        let mut around: FxHashMap<ChunkPos, LightChange> = FxHashMap::default();
        for (pos, light) in light {
            let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
                continue;
            };
            let Some(current) = holder.chunk.as_mut() else {
                continue;
            };
            let mut change = LightChange::between(current.chunk.light(), &light);
            let mut own = LightChange::default();
            change.affected(current.chunk.light(), &light, |dx, dz, sky, index| {
                let target = if dx == 0 && dz == 0 {
                    &mut own
                } else {
                    around
                        .entry(ChunkPos::new(pos.x + dx, pos.z + dz))
                        .or_default()
                };
                if sky {
                    target.sky.set(index);
                } else {
                    target.block.set(index);
                }
            });
            change.add(&own);
            if change.is_empty() {
                // Only the sky light sources' state or the kept layers changed: no light
                // update to send; new layers go out with the chunk's next packet and save.
                let layers = !current.chunk.light().same_layers(&light);
                if *current.chunk.light() != light {
                    *Arc::make_mut(current).chunk.light_mut() = light;
                }
                if layers {
                    let full = current.status == ChunkStatus::Full;
                    holder.touch(pos, &mut self.changed);
                    if full {
                        note_light(&mut self.light_changes, &mut self.light_stamp, pos, &change);
                    }
                }
                continue;
            }
            let current = Arc::make_mut(current);
            *current.chunk.light_mut() = light;
            let full = current.status == ChunkStatus::Full;
            holder.touch(pos, &mut self.changed);
            if full {
                note_light(&mut self.light_changes, &mut self.light_stamp, pos, &change);
            }
        }
        for (pos, change) in around {
            let full = self
                .holders
                .get(&pos)
                .and_then(|holder| holder.chunk.as_ref())
                .is_some_and(|chunk| chunk.status == ChunkStatus::Full);
            if full {
                note_light(&mut self.light_changes, &mut self.light_stamp, pos, &change);
            }
        }
    }

    pub(super) fn merge_light(&mut self, from: &ProtoChunk) {
        let pos = from.pos;
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        let Some(current) = holder.chunk.as_mut() else {
            return;
        };
        let light = Arc::make_mut(current).chunk.light_mut();
        light.merge_max(from.chunk.light());
        // Layers the blocks of the chunk lit next to it added (a copy from before the
        // neighbour's own light step keeps the layers it started with).
        if from.light_on {
            light.adopt_layers(from.chunk.light(), false);
        }
        let full = current.status == ChunkStatus::Full;
        holder.touch(pos, &mut self.changed);
        if full {
            note_light(
                &mut self.light_changes,
                &mut self.light_stamp,
                pos,
                &LightChange::ALL,
            );
        }
    }

    /// A chunk at `InitializeLight` or later that a neighbour's features wrote blocks into
    /// keeps the light merged into it meanwhile; the blocks whose change can change light
    /// (found by the job, [`light_changes`]) get their light updated like any block change.
    pub(super) fn keep_light(&self, chunk: &mut Arc<ProtoChunk>) {
        if let Some(old) = self
            .holders
            .get(&chunk.pos)
            .and_then(|holder| holder.chunk.as_ref())
        {
            Arc::make_mut(chunk)
                .chunk
                .light_mut()
                .clone_from(old.chunk.light());
        }
    }
}

/// The changed chunks of a light update grouped by overlapping 3 × 3 areas: two changed chunks
/// at most 2 apart share a chunk their light can reach, and are in one group.
struct RelightGroups {
    /// Union-find over the changed chunks, by index.
    parent: Vec<usize>,
    /// A changed chunk whose area holds a chunk, by chunk.
    owner: FxHashMap<ChunkPos, usize>,
}

impl RelightGroups {
    fn new(centers: impl Iterator<Item = ChunkPos>) -> Self {
        let mut groups = RelightGroups {
            parent: Vec::new(),
            owner: FxHashMap::default(),
        };
        for (index, center) in centers.enumerate() {
            groups.parent.push(index);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let pos = ChunkPos::new(center.x + dx, center.z + dz);
                    match groups.owner.get(&pos) {
                        Some(&other) => groups.join(index, other),
                        None => {
                            groups.owner.insert(pos, index);
                        }
                    }
                }
            }
        }
        groups
    }

    fn root(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            let next = self.parent[self.parent[index]];
            self.parent[index] = next;
            index = next;
        }
        index
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.parent[a] = b;
    }

    /// The group (its root index) of the area holding `pos`.
    fn of(&mut self, pos: ChunkPos) -> Option<usize> {
        let owner = *self.owner.get(&pos)?;
        Some(self.root(owner))
    }
}

/// A store result of a load: the record, `None` if it is missing.
fn load_result(result: StoreResult) -> io::Result<Option<(RecordMeta, Arc<[u8]>)>> {
    match result {
        StoreResult::Record(meta, bytes) => Ok(Some((meta, bytes))),
        StoreResult::Missing => Ok(None),
        StoreResult::Failed(e) => Err(e),
        StoreResult::Meta(_) | StoreResult::Done | StoreResult::Cancelled => {
            Err(io::Error::other("unexpected store result for a load"))
        }
    }
}
