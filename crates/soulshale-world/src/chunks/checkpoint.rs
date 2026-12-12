//! Checkpoints, captures for readers, save rounds and memory release.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

impl Chunks {
    /// A consistent copy of a full chunk as it is now, for a checkpoint of a session recording
    /// (#392): shares the chunk (no copy on this thread) and leaves its save state alone;
    /// [`CheckpointChunk::into_chunk`] completes it on another thread. `None` if the chunk is
    /// not full or a job works on it.
    pub fn checkpoint(&self, pos: ChunkPos) -> Option<CheckpointChunk> {
        let holder = self.holders.get(&pos)?;
        let chunk = holder.chunk.as_ref()?;
        Some(CheckpointChunk {
            chunk: Arc::clone(chunk),
            block_ticks: self.block_ticks.pack(pos, self.game_time),
            fluid_ticks: self.fluid_ticks.pack(pos, self.game_time),
            inhabited_time: chunk.inhabited_time.saturating_add(holder.inhabited),
            last_update: self.game_time,
        })
    }

    /// A chunk for a reader on another thread (plugins' map renderers): a full chunk is shared
    /// as [`Chunks::checkpoint`] shares it; any other is read from the store later (its last
    /// save).
    pub fn capture_for_reader(&self, pos: ChunkPos) -> ChunkCapture {
        match self.checkpoint(pos) {
            Some(live) => ChunkCapture::Live(live),
            None => ChunkCapture::Stored {
                store: Arc::clone(&self.slots.store),
                codec: Arc::clone(&self.slots.codec),
                dimension: self.settings.save.dimension,
                pos,
            },
        }
    }

    /// Starts a save round (autosave, `/save-all`): every chunk changed so far is captured by
    /// [`Chunks::autosave_step`] from the remaining time of the next ticks. A round that is
    /// still running takes the new changes over. `then` runs once the round is committed.
    pub fn start_save_round(&mut self, then: Option<SavedCallback>) {
        let round = self.round.get_or_insert_with(SaveRound::default);
        round.pending.extend(self.changed.drain(..));
        round.waiters.extend(then);
        // A chunk loaded again took the kept snapshot and is saved from its holder.
        let mut retry = std::mem::take(&mut self.unsaved_unloaded);
        retry.retain(|s| {
            let pos = s.chunk.pos;
            !self.holders.contains_key(&pos)
                && self
                    .system
                    .as_ref()
                    .is_none_or(|system| system.status(pos).is_none())
        });
        self.save_chunks(&retry, false);
    }

    /// Whether a save round is running.
    pub fn save_round_running(&self) -> bool {
        self.round.is_some()
    }

    /// Runs after the world tick, before the post-tick phase: captures chunks of the running
    /// save round for at most `budget` (the tick's remaining time, capped by the tick budget),
    /// but at least the minimum per tick; seals and commits the round once every chunk is
    /// captured and submitted. Saves of unloaded chunks are committed every commit interval.
    pub fn autosave_step(&mut self, budget: Duration) {
        self.with_system(|system, world| world.autosave_step_with(budget, system));
    }

    fn autosave_step_with(&mut self, budget: Duration, system: &mut system::ChunkSystem) {
        if self.round.is_some() && self.slots.store.backlog() <= self.settings.save.max_backlog {
            let started = soulshale_platform::time::now();
            let budget = budget.min(self.settings.save.tick_budget);
            let min = self.settings.save.min_chunks_per_tick;
            let per_job = self.slots.codec.chunks_per_job().max(1);
            let mut batch = Vec::with_capacity(per_job);
            let (mut captured, mut visited) = (0usize, 0usize);
            while let Some(pos) = self.round.as_mut().and_then(|r| r.pending.pop_front()) {
                visited += 1;
                if let Some(chunk) = self.capture(pos, system) {
                    batch.push(chunk);
                    captured += 1;
                    // Jobs are queued as they fill, so the budget covers queueing them too.
                    if batch.len() >= per_job {
                        self.save_chunks(&std::mem::take(&mut batch), true);
                    }
                }
                if captured >= min && visited.is_multiple_of(8) && started.elapsed() >= budget {
                    break;
                }
            }
            self.save_chunks(&batch, true);
        }
        let sealed =
            self.round.as_ref().is_some_and(|r| r.pending.is_empty()) && self.round_jobs == 0;
        if sealed {
            let waiters = self.round.take().map(|r| r.waiters).unwrap_or_default();
            self.commit(waiters);
        } else if self.round.is_none()
            && self.uncommitted
            && !self.committing
            && self.tick.saturating_sub(self.last_commit) >= self.settings.save.commit_interval
        {
            self.commit(Vec::new());
        }
    }

    /// Commits everything submitted so far; `waiters` run when it is done.
    pub(super) fn commit(&mut self, waiters: Vec<SavedCallback>) {
        self.commits += 1;
        let round = self.commits;
        self.committing = true;
        self.uncommitted = false;
        self.last_commit = self.tick;
        self.commit_waiters
            .extend(waiters.into_iter().map(|then| (round, then)));
        self.slots.store.commit(round, self.inbox_tx.clone());
    }

    /// Frees what can be built again: the generator's tables ([`ChunkGenerator::release_memory`],
    /// not with `keep_generator`) and the spare room of the chunk tables. For a server without players; the next
    /// generation step builds the generator again ([`Chunks::prepare_generator`] does it
    /// ahead).
    pub fn release_memory(&mut self, keep_generator: bool) {
        if !keep_generator {
            self.slots.generator.release_memory();
        }
        self.slots.store.release_memory();
        self.slots.light.release_memory();
        self.levels.shrink_to_fit();
        self.generation.shrink_to_fit();
        self.block_ticks.shrink_to_fit();
        self.fluid_ticks.shrink_to_fit();
        self.holders.map_mut().shrink_to_fit();
        self.tickets.shrink_to_fit();
        self.generation_tickets.shrink_to_fit();
        if let Some(system) = &mut self.system {
            system.shrink_to_fit();
        }
        self.changed.shrink_to_fit();
        self.unload_candidates.shrink_to_fit();
        self.light_changes.shrink_to_fit();
        self.block_changes.shrink_to_fit();
        self.level_changes.shrink_to_fit();
    }

    /// Runs [`ChunkGenerator::prepare`] as a background job.
    pub fn prepare_generator(&self) {
        let generator = Arc::clone(&self.slots.generator);
        self.slots
            .executor
            .spawn(0, Box::new(move || generator.prepare()));
    }

    /// Runs `then` once the running save round is committed, at once if none runs.
    pub fn when_saved(&mut self, then: SavedCallback) {
        match &mut self.round {
            Some(round) => round.waiters.push(then),
            None => then(),
        }
    }

    /// Saves every changed chunk. With `flush` everything is captured now, written and
    /// committed before this returns (shutdown, `save-all flush`); otherwise a save round
    /// starts and runs from the remaining time of the next ticks.
    pub fn save_all(&mut self, flush: bool) {
        self.start_save_round(None);
        if !flush {
            return;
        }
        // Jobs that write chunks finish first, so no changed chunk is busy.
        self.wait_until(|_, system| system.in_flight == 0 && system.relighting.is_empty());
        // Relights applied while waiting changed chunks too.
        self.start_save_round(None);
        let pending: Vec<ChunkPos> = self
            .round
            .as_mut()
            .map(|r| r.pending.drain(..).collect())
            .unwrap_or_default();
        let mut captured = Vec::with_capacity(pending.len());
        self.with_system(|system, world| {
            for pos in pending {
                captured.extend(world.capture(pos, system));
            }
        });
        self.save_chunks(&captured, true);
        // Every encode job submits its records first, so the commit covers them.
        self.wait_until(|chunks, _| chunks.encode_jobs == 0);
        let waiters = self.round.take().map(|r| r.waiters).unwrap_or_default();
        self.commit(waiters);
        let round = self.commits;
        let (tx, rx) = mpsc::channel();
        self.commit_waiters.push((
            round,
            Box::new(move || {
                let _ = tx.send(());
            }),
        ));
        self.wait_until(|_, _| rx.try_recv().is_ok());
    }

    /// Applies results until `done` holds (blocking; flush and shutdown only).
    pub(super) fn wait_until(&mut self, mut done: impl FnMut(&Self, &system::ChunkSystem) -> bool) {
        self.slots.executor.blocked(true);
        self.with_system(|system, world| {
            loop {
                world.drain_done(system);
                if done(world, system) {
                    break;
                }
                match world
                    .done_rx
                    .get_mut()
                    .unwrap_or_else(PoisonError::into_inner)
                    .recv_timeout(Duration::from_millis(1))
                {
                    Ok(job) => world.apply_done(job, system),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        self.slots.executor.blocked(false);
    }

    // --- Chunk and block access ----------------------------------------------------------
}
