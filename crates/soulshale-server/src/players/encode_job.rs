//! The encode job of [`super::FanOut`]: the tracker's messages are encoded into frames once
//! and the frames are appended to the viewers' batches away from the world thread. The world
//! thread only resolves the packets that read the entity store and queues the finished
//! batches at the job's join, so the packets leave in the same order as they are made.

use soulshale_base::slot_map::SlotKey;
use soulshale_game::entities::Entities;
use soulshale_game::player::encode::encode_update_pure;
use soulshale_protocol::SharedPacket;
use soulshale_protocol::compress::Codec;
use soulshale_protocol::tap::BatchMark;
use soulshale_world::entity::EntityId;
use soulshale_world::tracking::{Message, TrackerOutput};

use super::riders::Encoding;
use std::sync::Arc;

/// The frames of one tick and the viewers' batches, built by the encode job and queued to
/// the sinks at its join ([`super::FanOut`]).
#[derive(Debug, Default)]
pub(super) struct EncodeState {
    /// Frames of this tick, built once for the viewers' compression threshold.
    pub(super) arena: Vec<u8>,
    pub(super) codec: Codec,
    /// Runs: arena range and the index of the message whose viewers receive it; past the
    /// messages, the index into [`EncodeState::riders`].
    pub(super) runs: Vec<(u32, u32, u32)>,
    /// The viewers of the vehicle passengers that went apart from a passenger's spawn
    /// ([`super::riders::KnownVehicles::split`]).
    pub(super) riders: Vec<Vec<EntityId>>,
    /// Generation and viewer slot by entity index (generation 0 = no viewer): one load per
    /// viewer of a message.
    pub(super) slot_of: Vec<(u32, u32)>,
    /// Batches per job, by viewer slot.
    pub(super) batches: Vec<Vec<Vec<u8>>>,
    /// Size of each batch at the last tick, by job and viewer slot: its capacity this tick.
    pub(super) last_sizes: Vec<Vec<usize>>,
}

/// What the world thread resolved ahead for one message ([`super::FanOut::prepare`]).
#[derive(Debug)]
pub(super) struct MsgPrep {
    /// The message's packets, or whose kind the job encodes without the entity store.
    pub(super) packets: PrepPackets,
    /// The vehicle's passengers split off a spawn: their viewers and their packet
    /// ([`super::riders::KnownVehicles::split`]), one more run right after the spawn's.
    pub(super) riders: Option<(Vec<EntityId>, Arc<SharedPacket>)>,
}

/// The message packets of [`MsgPrep`] ([`super::FanOut::prepare`]).
#[derive(Debug)]
pub(super) enum PrepPackets {
    /// The job encodes the message with [`encode_update_pure`].
    Pure,
    /// The world thread resolved the packets (they read the entity store); `None` skips the
    /// message.
    Ready(Option<Vec<Arc<SharedPacket>>>),
}

/// What the encode job delivers to its join ([`super::FanOut::finish_encode`]).
#[derive(Debug)]
pub(super) struct JobResult {
    pub(super) state: EncodeState,
    /// The number of (run, viewer) pairs: 0 sends nothing.
    pub(super) pairs: usize,
    /// The number of jobs of the batches ([`EncodeState::fill_batches`]).
    pub(super) jobs: usize,
    /// The batch mark of the packet listeners.
    pub(super) mark: BatchMark,
}

impl EncodeState {
    /// The viewer slot of each player of this world by entity index ([`EncodeState::fill_batches`]).
    pub(super) fn fill_slots(&mut self, entities: &Entities) {
        self.slot_of.fill((0, u32::MAX));
        for (slot, (id, _)) in entities.all_players().enumerate() {
            let index = id.raw().index() as usize;
            if self.slot_of.len() <= index {
                self.slot_of.resize(index + 1, (0, u32::MAX));
            }
            self.slot_of[index] = (
                id.raw().generation(),
                u32::try_from(slot).unwrap_or(u32::MAX),
            );
        }
    }

    /// Encodes the messages once into runs in the arena ([`super::FanOut`]): returns the
    /// number of (run, viewer) pairs. `prepared` resolves the packets that read the entity
    /// store ([`super::FanOut::prepare`]); the rest the job encodes itself.
    pub(super) fn encode_runs(
        &mut self,
        prepared: &mut [MsgPrep],
        updates: &TrackerOutput,
        enc: &mut Encoding<'_>,
    ) -> usize {
        let messages = updates.messages();
        // Encode once into runs.
        self.arena.clear();
        self.runs.clear();
        self.riders.clear();
        let mut pairs = 0usize;
        let mut last: Option<Message> = None;
        for (index, (message, prep)) in messages.iter().zip(prepared.iter_mut()).enumerate() {
            let packets = match &mut prep.packets {
                PrepPackets::Pure => encode_update_pure(message),
                PrepPackets::Ready(packets) => packets.take(),
            };
            let Some(packets) = packets else {
                continue;
            };
            let start = self.arena.len();
            for packet in &packets {
                enc.frame(packet, &mut self.codec, &mut self.arena);
            }
            let end = self.arena.len();
            let (Ok(start32), Ok(end32), Ok(index32)) = (
                u32::try_from(start),
                u32::try_from(end),
                u32::try_from(index),
            ) else {
                break;
            };
            let viewers = updates.viewers_of(message);
            // `PosRot` + `HeadRot` and the like share one viewer list: one copy per viewer.
            if let (Some(prev), Some(run)) = (last, self.runs.last_mut())
                && prev.same_viewers(message)
                && run.1 == start32
            {
                run.1 = end32;
            } else {
                self.runs.push((start32, end32, index32));
                pairs += viewers.len();
                last = Some(*message);
            }
            // The vehicle's passengers right after the spawn, to the viewers that know it.
            if let Some((keep, packet)) = prep.riders.take() {
                let start = self.arena.len();
                enc.frame(&packet, &mut self.codec, &mut self.arena);
                let (Ok(start32), Ok(end32), Ok(rider32)) = (
                    u32::try_from(start),
                    u32::try_from(self.arena.len()),
                    u32::try_from(messages.len() + self.riders.len()),
                ) else {
                    break;
                };
                pairs += keep.len();
                self.riders.push(keep);
                self.runs.push((start32, end32, rider32));
                last = None;
            }
        }
        pairs
    }

    /// Appends each run to the batches of its viewers, one batch per job and viewer, in jobs
    /// over ranges of runs with about the same number of pairs ([`super::FanOut`]): returns
    /// the number of jobs. The encode job fills them on its own thread (`workers` 1).
    pub(super) fn fill_batches(
        &mut self,
        updates: &TrackerOutput,
        workers: usize,
        viewers_n: usize,
        pairs: usize,
    ) -> usize {
        let messages = updates.messages();
        let slot_of = &self.slot_of;
        let slot = |viewer: &EntityId| -> usize {
            match slot_of.get(viewer.raw().index() as usize) {
                Some(&(generation, s)) if generation == viewer.raw().generation() => s as usize,
                _ => usize::MAX,
            }
        };
        let runs = &self.runs;
        let arena = &self.arena;
        let riders = &self.riders;
        let viewers_of = |run: &(u32, u32, u32)| match messages.get(run.2 as usize) {
            Some(message) => updates.viewers_of(message),
            None => riders
                .get((run.2 as usize).wrapping_sub(messages.len()))
                .map_or(&[][..], Vec::as_slice),
        };

        // Jobs over ranges of runs with about the same number of pairs.
        let jobs = workers
            .min(pairs.div_ceil(super::FAN_OUT_PAIRS_PER_JOB))
            .max(1);
        let per_job = pairs.div_ceil(jobs);
        let mut ranges = Vec::with_capacity(jobs);
        let (mut first, mut acc) = (0, 0);
        for (i, run) in runs.iter().enumerate() {
            acc += viewers_of(run).len();
            if acc >= per_job {
                ranges.push(first..i + 1);
                first = i + 1;
                acc = 0;
            }
        }
        if first < runs.len() {
            ranges.push(first..runs.len());
        }
        let jobs = ranges.len();
        self.batches
            .resize_with(jobs.max(self.batches.len()), Vec::new);
        self.last_sizes
            .resize_with(jobs.max(self.last_sizes.len()), Vec::new);
        for (batches, sizes) in self.batches.iter_mut().zip(&mut self.last_sizes) {
            batches.resize_with(viewers_n, Vec::new);
            sizes.resize(viewers_n, 0);
        }
        for ((batches, sizes), range) in self
            .batches
            .iter_mut()
            .zip(&self.last_sizes)
            .zip(ranges.iter().cloned())
        {
            for run in &runs[range] {
                let bytes = &arena[run.0 as usize..run.1 as usize];
                for viewer in viewers_of(run) {
                    let s = slot(viewer);
                    if let Some(batch) = batches.get_mut(s) {
                        if batch.capacity() == 0 {
                            let hint = sizes.get(s).copied().unwrap_or(0);
                            batch.reserve(hint + hint / 4);
                        }
                        batch.extend_from_slice(bytes);
                    }
                }
            }
        }
        jobs
    }
}
