//! Saving: snapshots of changed chunks are encoded on the pool and submitted to the store.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{Priority, RecordKey, StoreOp, Token};
use soulshale_chunk::{ChunkStatus, ProtoChunk};

use super::{Chunks, Done, MAX_LEVEL, NOT_URGENT, Snapshot, job_priority, system};

impl Chunks {
    /// What is not on disk yet: chunks changed since the last save round started, chunks of
    /// the running round still to capture (`None`: no round runs), and bytes of saves waiting
    /// for the disk.
    pub fn save_state(&self) -> (usize, Option<usize>, usize) {
        (
            self.changed.len(),
            self.round.as_ref().map(|r| r.pending.len()),
            self.slots.store.backlog(),
        )
    }

    /// Reports the chunks handed to storage with changed blocks (`on`): those since the last
    /// call; `None` on the first call and while it is off. Off it costs nothing.
    pub fn track_saved(&mut self, on: bool) -> Option<Vec<ChunkPos>> {
        match (&mut self.saved, on) {
            (Some(saved), true) => Some(std::mem::take(saved)),
            (None, true) => {
                self.saved = Some(Vec::new());
                None
            }
            (_, false) => {
                self.saved = None;
                None
            }
        }
    }

    /// Encodes snapshots on the pool in jobs of about 1 ms; each job submits its records.
    pub(super) fn save_chunks(&mut self, chunks: &[Snapshot], round: bool) {
        if chunks.is_empty() {
            return;
        }
        // Snapshots of one chunk may be encoded in any order: they share what was submitted.
        let mut submitted = Vec::with_capacity(chunks.len());
        if let Some(saved) = &mut self.saved {
            saved.extend(chunks.iter().filter(|s| s.blocks).map(|s| s.chunk.pos));
        }
        for snapshot in chunks {
            let shared = self
                .encoding
                .get(&snapshot.chunk.pos)
                .map_or_else(Arc::default, |(_, s)| Arc::clone(s));
            self.encoding.insert(
                snapshot.chunk.pos,
                (Arc::clone(&snapshot.chunk), Arc::clone(&shared)),
            );
            submitted.push(shared);
            if !round {
                self.unloaded_encoding_bytes += snapshot.chunk.chunk.heap_bytes();
            }
        }
        // Saving is due anyway; above the limit it goes first, so memory stays bounded.
        let urgent =
            !round && self.unloaded_encoding_bytes > self.settings.save.max_unsaved_unloaded;
        let per_job = self.slots.codec.chunks_per_job().max(1);
        let dimension = self.settings.save.dimension;
        let priority = if urgent {
            job_priority(0, 0, 0)
        } else {
            job_priority(MAX_LEVEL + 1 + NOT_URGENT, MAX_LEVEL + 1, 0)
        };
        for (batch, submitted) in chunks.chunks(per_job).zip(submitted.chunks(per_job)) {
            let batch = batch.to_vec();
            let submitted = submitted.to_vec();
            let order = Arc::clone(&self.submit_order);
            let codec = Arc::clone(&self.slots.codec);
            let store = Arc::clone(&self.slots.store);
            let tx = self.done_tx.clone();
            let inbox = self.inbox_tx.clone();
            let token = Token(self.tokens.fetch_add(1, Ordering::Relaxed) + 1);
            self.encode_jobs += 1;
            self.round_jobs += usize::from(round);
            self.slots.executor.spawn(
                priority,
                Box::new(move || {
                    let seq = token.0;
                    let newer = |written: &AtomicU64| written.load(Ordering::Relaxed) > seq;
                    let mut ops = Vec::with_capacity(batch.len());
                    let mut errors = Vec::new();
                    let mut failed = Vec::new();
                    for (snapshot, written) in batch.iter().zip(&submitted) {
                        let chunk = &snapshot.chunk;
                        let mut retry = Snapshot {
                            chunk: Arc::clone(chunk),
                            blocks: false,
                            entities: false,
                            poi: false,
                        };
                        if snapshot.blocks && !newer(&written.blocks) {
                            match codec.encode(chunk) {
                                Ok((meta, bytes)) => ops.push((
                                    &written.blocks,
                                    StoreOp::Put {
                                        key: RecordKey::chunk(dimension, chunk.pos),
                                        meta,
                                        bytes,
                                    },
                                )),
                                Err(e) => {
                                    retry.blocks = true;
                                    errors.push((chunk.pos, e));
                                }
                            }
                        }
                        if snapshot.entities && !newer(&written.entities) {
                            let key = RecordKey::entities(dimension, chunk.pos);
                            if chunk.entities.is_empty() {
                                // `EntityStorage.storeEntities`: no entities, no record.
                                ops.push((&written.entities, StoreOp::Delete(key)));
                            } else {
                                match codec.encode_entities(chunk) {
                                    Ok((meta, bytes)) => ops.push((
                                        &written.entities,
                                        StoreOp::Put { key, meta, bytes },
                                    )),
                                    Err(e) => {
                                        retry.entities = true;
                                        errors.push((chunk.pos, e));
                                    }
                                }
                            }
                        }
                        if snapshot.poi && !newer(&written.poi) {
                            let key = RecordKey::poi(dimension, chunk.pos);
                            if chunk.poi.is_none() {
                                ops.push((&written.poi, StoreOp::Delete(key)));
                            } else {
                                match codec.encode_poi(chunk) {
                                    Ok((meta, bytes)) => {
                                        ops.push((&written.poi, StoreOp::Put { key, meta, bytes }));
                                    }
                                    Err(e) => {
                                        retry.poi = true;
                                        errors.push((chunk.pos, e));
                                    }
                                }
                            }
                        }
                        if retry.blocks || retry.entities || retry.poi {
                            failed.push(retry);
                        }
                    }
                    if !ops.is_empty() {
                        // A newer snapshot's job may have run first (it went first above the
                        // limit, or ran on another worker): its records stay.
                        let _order = order.lock().unwrap_or_else(PoisonError::into_inner);
                        let ops: Vec<StoreOp> = ops
                            .into_iter()
                            .filter(|(written, _)| !newer(written))
                            .map(|(written, op)| {
                                written.store(seq, Ordering::Relaxed);
                                op
                            })
                            .collect();
                        if !ops.is_empty() {
                            store.submit(token, ops, Priority::Background, inbox);
                        }
                    }
                    tx.send(Done::Encoded {
                        round,
                        chunks: batch,
                        errors,
                        failed,
                    });
                }),
            );
        }
    }

    /// Keeps what an encode job could not turn into records: the stored record stays the last
    /// good one, so the change must not be forgotten. A loaded chunk is marked unsaved again; the
    /// snapshot of an unloaded one stays the version loads take and is saved again with the
    /// next save round.
    pub(super) fn keep_failed(&mut self, failed: Vec<Snapshot>, system: &mut system::ChunkSystem) {
        for snapshot in failed {
            let pos = snapshot.chunk.pos;
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                if snapshot.blocks {
                    holder.touch(pos, &mut self.changed);
                }
                if snapshot.entities {
                    holder.touch_entities(pos, &mut self.changed);
                }
                if snapshot.poi {
                    holder.touch_poi(pos, &mut self.changed);
                }
                continue;
            }
            if system.keep_failed(&snapshot, self) {
                continue;
            }
            self.encoding
                .entry(pos)
                .or_insert_with(|| (Arc::clone(&snapshot.chunk), Arc::default()));
            self.unsaved_unloaded.push(snapshot);
        }
    }

    /// Takes the snapshot of a changed chunk for saving; `None` if it is unchanged or a job
    /// works on it (it is then saved in the next round).
    pub(super) fn capture(
        &mut self,
        pos: ChunkPos,
        system: &mut system::ChunkSystem,
    ) -> Option<Snapshot> {
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            let mut requeue = false;
            let snapshot = system.capture(pos, &mut requeue);
            if requeue {
                self.changed.push(pos);
            }
            return snapshot;
        };
        if !holder.unsaved() {
            return None;
        }
        let chunk = holder.chunk.as_mut()?;
        // Storage sees packed blocks only.
        if chunk.chunk.is_dense() {
            Arc::make_mut(chunk).chunk.pack_blocks();
        }
        let blocks = std::mem::take(&mut holder.dirty);
        let entities = std::mem::take(&mut holder.entities_dirty)
            && (holder.entities_stored || !chunk.entities.is_empty());
        if entities {
            holder.entities_stored = !chunk.entities.is_empty();
        }
        let poi = std::mem::take(&mut holder.poi_dirty);
        if blocks {
            let chunk = Arc::make_mut(chunk);
            chunk.inhabited_time = chunk
                .inhabited_time
                .saturating_add(std::mem::take(&mut holder.inhabited));
            chunk.block_ticks = self.block_ticks.pack(pos, self.game_time);
            chunk.fluid_ticks = self.fluid_ticks.pack(pos, self.game_time);
            chunk.last_update = self.game_time;
        }
        Some(Snapshot {
            chunk: Arc::clone(chunk),
            blocks,
            entities,
            poi,
        })
    }
}

/// A loaded chunk lit again is saved with its stored status ([`Holder::relit_from`]) until it
/// reaches it again, like Vanilla, which keeps the status and only lights it again.
pub(super) fn keep_stored_status(chunk: &mut Arc<ProtoChunk>, relit_from: Option<ChunkStatus>) {
    if let Some(stored) = relit_from
        && stored > chunk.status
    {
        Arc::make_mut(chunk).status = stored;
    }
}
