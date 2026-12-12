//! The work of a trim on its own thread: the world's store and facts from the world thread,
//! the protected chunks, then the scan, trim or undo of [`soulshale_storage::trim::run`] with
//! a guard that asks the world thread which chunks are free.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use soulshale_base::ChunkPos;
use soulshale_storage::trim::run::{self as trim_run, Change, RunState};
use soulshale_storage::trim::trash::RunDir;
use soulshale_storage::trim::{self, Control, Guard, Keep, Plan, Protected, Settings, Target};
use soulshale_world::chunks::ChunkCapture;

use crate::global::Global;
use crate::world::{ServerWorld, WorldId};

/// What the world thread tells a trim besides its store.
pub(super) struct Facts {
    /// The world's view distance in chunks.
    pub(super) view_distance: i32,
    /// The chunks of the players in it now.
    pub(super) players: Vec<ChunkPos>,
}

/// Chunks of a player in `w`.
fn player_chunks(w: &ServerWorld) -> Vec<ChunkPos> {
    let entities = &w.level().entities;
    entities
        .all_players()
        .filter_map(|(id, _)| {
            let pos = entities.store.get(id)?.pos();
            Some(ChunkPos::new(
                soulshale_base::math::floor(pos.x) >> 4,
                soulshale_base::math::floor(pos.z) >> 4,
            ))
        })
        .collect()
}

/// The world's store, codec and facts, from the world thread; `None` if the world is gone.
pub(super) fn target(global: &Global, world: WorldId) -> Option<(Target, Facts)> {
    let watch = global.operator.trim.watch(world)?;
    let name = global.dimensions.name_or_overworld(world).to_owned();
    let (tx, rx) = mpsc::channel();
    let queued = global.run_in_world(world, move |w| {
        // A chunk far outside the world is never in memory: its capture names the store.
        let far = ChunkPos::new(i32::MAX / 2, i32::MAX / 2);
        if let ChunkCapture::Stored {
            store,
            codec,
            dimension,
            ..
        } = w.chunks().capture_for_reader(far)
        {
            let facts = Facts {
                view_distance: w.chunks().settings().view_distance,
                players: player_chunks(w),
            };
            let target = Target {
                store,
                watch,
                codec,
                dimension,
                name,
                dir: w.data.dir().to_owned(),
            };
            let _ = tx.send((target, facts));
        }
    });
    if !queued {
        return None;
    }
    rx.recv_timeout(Duration::from_secs(60)).ok()
}

/// Asks the world thread which chunks may change: not in memory, no player within the view
/// distance and two chunks.
pub(super) struct Online {
    pub(super) global: Arc<Global>,
    pub(super) world: WorldId,
}

/// Whether the last ticks left room: their average below 70 % of the tick time.
fn ticks_have_room(global: &Global) -> bool {
    let budget_ms = 1000.0 / f64::from(global.tick_rate().tick_rate()).max(0.1);
    global
        .tick_times
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .window(20)
        .is_none_or(|w| w.mean < budget_ms * 0.7)
}

impl Guard for Online {
    fn proceed(&self, control: &Control) -> bool {
        loop {
            if control.stopped() {
                return false;
            }
            if !control.paused.load(Ordering::Relaxed) && ticks_have_room(&self.global) {
                return true;
            }
            soulshale_platform::thread::sleep(Duration::from_millis(100));
        }
    }

    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Vec<ChunkPos>> {
        let (tx, rx) = mpsc::channel();
        let queued = self.global.run_in_world(self.world, move |w| {
            let margin = w.chunks().settings().view_distance + 2;
            let players = player_chunks(w);
            let free: Vec<ChunkPos> = candidates
                .into_iter()
                .filter(|&pos| {
                    w.chunks().holder_level(pos).is_none()
                        && players
                            .iter()
                            .all(|p| (p.x - pos.x).abs() > margin || (p.z - pos.z).abs() > margin)
                })
                .collect();
            let _ = tx.send(change(free));
        });
        if !queued {
            return None;
        }
        let jobs = &self.global.operator.trim;
        loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(changed) => return Some(changed),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                // The server stops: the world may not run tasks any more. What the task
                // removes later is in the undo store already.
                Err(mpsc::RecvTimeoutError::Timeout) if jobs.stopping() => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

/// What a trim needs from the server folder.
#[derive(Clone, Debug)]
pub(super) struct Folders {
    /// The undo stores (`trim/`).
    pub(super) root: PathBuf,
    /// The default world's folder (player files, `level.dat`).
    pub(super) level_dir: PathBuf,
}

/// The chunks that stay whatever they hold; `None` if it was stopped.
pub(super) fn protections(
    global: &Global,
    folders: &Folders,
    (target, facts): (&Target, &Facts),
    settings: &Settings,
    control: &Control,
    guard: &dyn Guard,
) -> io::Result<Option<Protected>> {
    let mut protected = Protected::default();
    trim::protect_players(
        &folders.level_dir,
        &target.name,
        settings.protect_radius,
        &mut protected,
    );
    let spawn = match target.name.as_str() {
        "minecraft:overworld" => {
            let spawn = global.systems.spawn();
            Some([
                soulshale_base::math::floor(spawn.x),
                0,
                soulshale_base::math::floor(spawn.z),
            ])
        }
        "minecraft:the_end" => Some([0, 0, 0]),
        name => soulshale_storage::level_dat::LevelData::read(&folders.level_dir)
            .ok()
            .flatten()
            .and_then(|level| level.spawn)
            .filter(|s| s.dimension == name)
            .map(|s| s.pos),
    };
    if let Some(spawn) = spawn {
        protected.add_block(spawn, settings.spawn_radius, Keep::Spawn);
    }
    for &pos in &facts.players {
        protected.add(pos, facts.view_distance + 2, Keep::Player);
    }
    if !trim_run::protect_poi(
        target,
        settings.protect_radius,
        &mut protected,
        control,
        guard,
    )? {
        return Ok(None);
    }
    Ok(Some(protected))
}

/// Whether the region folder of a dimension holds Anvil files: the format of its undo store.
pub(super) fn format_of(dir: &Path) -> &'static str {
    if crate::operator::pregen::is_anvil(&dir.join("region")) {
        "anvil"
    } else {
        "soulshale"
    }
}

/// Bytes free on the disk of `path`; `None` where the system does not tell.
#[cfg(unix)]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let mut existing = path;
    while !existing.exists() {
        existing = existing.parent()?;
    }
    let stat = nix::sys::statvfs::statvfs(existing).ok()?;
    #[allow(
        clippy::useless_conversion,
        reason = "the field types differ between systems"
    )]
    Some(u64::from(stat.blocks_available()).saturating_mul(u64::from(stat.fragment_size())))
}

/// Bytes free on the disk of `path`; `None` where the system does not tell.
#[cfg(not(unix))]
pub(crate) fn free_space(_path: &Path) -> Option<u64> {
    None
}

/// Space a trim needs besides the undo store: one region file is copied while it is
/// compacted.
pub(super) const HEADROOM: u64 = 256 << 20;

/// Runs a confirmed trim to its end (or until it is stopped), saving its progress after each
/// region; the run's state at the end.
pub(super) fn trim(
    target: &Target,
    protected: &Protected,
    run: &RunDir,
    (control, cancelled): (&Control, &AtomicBool),
    guard: &dyn Guard,
) -> io::Result<RunState> {
    let mut state = RunState::load(run)?;
    let from = state.next;
    let (removed, freed) = (state.removed, state.freed);
    control.removed.store(removed, Ordering::Relaxed);
    control.freed.store(freed, Ordering::Relaxed);
    let settings = state.settings;
    let plan = state.plan.clone();
    let mut save_error = None;
    let applied = trim_run::apply(
        target,
        &settings,
        protected,
        &plan,
        run,
        from,
        control,
        guard,
        &mut |next, done| {
            state.next = next;
            state.removed = removed + done.removed;
            state.freed = freed + done.freed;
            if let Err(e) = state.save(run) {
                save_error.get_or_insert(e);
            }
        },
    );
    if let Some(e) = save_error {
        log::warn!(
            "Trim: cannot save the progress of {}: {e}",
            run.path.display()
        );
    }
    let applied = applied?;
    state.state = String::from(if !applied.stopped {
        "done"
    } else if cancelled.load(Ordering::Relaxed) {
        "cancelled"
    } else if control.paused.load(Ordering::Relaxed) {
        "paused"
    } else {
        // The server stops (or the world unloaded): it goes on with the next start.
        "running"
    });
    state.save(run)?;
    Ok(state)
}

/// The settings of a trim from the configuration, with an operator's own limit.
pub(super) fn settings(rules: &soulshale_config::TrimRules, seconds: Option<u32>) -> Settings {
    let int = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
    Settings {
        rules: trim::Rules {
            max_inhabited_ticks: i64::from(seconds.unwrap_or(rules.max_inhabited_seconds)) * 20,
        },
        protect_radius: int(rules.protect_radius),
        spawn_radius: int(rules.spawn_radius),
    }
}

/// The plan of a world's scan.
pub(super) fn scan(
    target: &Target,
    settings: &Settings,
    protected: &Protected,
    control: &Control,
    guard: &dyn Guard,
) -> io::Result<Option<Plan>> {
    trim_run::scan(target, settings, protected, control, guard)
}
