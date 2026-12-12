//! The server's part of `/soulshale fork` (#717, [`crate::operator::fork`]): the source is
//! saved in its normal save round (no stall), copied on a thread of its own into
//! `<name>.fork-tmp/`, which then replaces `<name>/` and opens as an extra world. Forks found
//! in the server folder load at the start.

use soulshale_platform::time::{Duration, Instant};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use soulshale_storage::level_dat::{GeneratorRecord, LevelData, Spawn};

use super::Server;
use crate::dimensions::Environment;
use crate::operator::fork::{self, ForkInfo, Progress, Reserved};
use crate::world::WorldId;

/// How often a running copy reports its progress.
const PROGRESS_EVERY: Duration = Duration::from_secs(5);
/// Threads copying files at once.
const COPY_THREADS: usize = 4;

/// A step of a fork operation, for the sender's feedback.
#[derive(Debug)]
pub(crate) enum Step {
    /// The source world is being saved.
    Saving { source: String },
    /// The files are being copied: bytes done and in total.
    Copying { done: u64, total: u64 },
    /// The fork is (re)made and loads: its name, its size, how long it took.
    Ready {
        name: String,
        bytes: u64,
        took: Duration,
        reset: bool,
    },
    /// The fork is deleted.
    Deleted { name: String },
    /// It failed.
    Failed { error: String },
}

/// Where the feedback of a fork operation goes.
pub(crate) type Report = Arc<dyn Fn(Step) + Send + Sync>;

/// What a fork is copied from.
struct SourcePlace {
    /// The source's dimension folder (chunks, entities, POI, its saved data).
    dimension_dir: PathBuf,
    /// The source's world folder (`level.dat`, the own format's `soulshale/`).
    world_dir: PathBuf,
    kind: String,
    generator: Option<serde_json::Value>,
    seed: i64,
    generate_structures: bool,
    spawn: Option<Spawn>,
    record: Option<GeneratorRecord>,
}

/// A copy to make: the fork, where from, and where it ends up.
struct Job {
    info: ForkInfo,
    source: SourcePlace,
    started: Instant,
    reset: bool,
}

impl Server {
    /// The world names a fork may never have or replace.
    fn fork_reserved(&self) -> Reserved<'_> {
        Reserved {
            level_name: &self.config.properties.level_name,
            extra_worlds: self
                .config
                .extra_worlds
                .iter()
                .map(|w| w.name.as_str())
                .collect(),
        }
    }

    /// Whether the extra world `world` is a fork (backups may leave it out).
    pub(crate) fn is_fork(&self, world: WorldId) -> bool {
        self.global
            .world.dimensions
            .folder(world)
            .is_some_and(|f| self.dir.join(f).join(fork::MARKER).is_file())
    }

    /// The fork `name`, if it is one that `reset` and `delete` may act on.
    pub(crate) fn fork_status(&self, name: &str) -> Result<ForkInfo, String> {
        fork::check_fork(&self.dir, &self.fork_reserved(), name).map(|(_, info)| info)
    }

    /// Opens the extra worlds of `[extra-worlds]`, then the forks found in the server folder
    /// (at the start).
    pub(super) fn open_extra_worlds(&mut self) {
        for world in &self.config.extra_worlds.clone() {
            let opened = crate::worlds::WorldSpec::from_config(world)
                .and_then(|spec| self.open_world(&spec, true).map_err(|e| e.to_string()));
            if let Err(e) = opened {
                log::error!("Cannot load the extra world {:?}: {e}", world.name);
            }
        }
        for info in fork::list(&self.dir) {
            if self
                .fork_reserved()
                .extra_worlds
                .contains(&info.name.as_str())
            {
                continue;
            }
            match self.open_fork(&info, false) {
                Ok(_) => {}
                Err(e) => log::error!("Cannot load the fork {}: {e}", info.name),
            }
        }
    }

    fn open_fork(&mut self, info: &ForkInfo, background: bool) -> Result<WorldId, String> {
        let spec = crate::worlds::WorldSpec {
            name: info.name.clone(),
            environment: info.environment,
            generator: "normal".to_owned(),
            seed: None,
            generate_structures: true,
            dimension_type: None,
            spawn: None,
            base: String::new(),
        };
        let opened = if background {
            self.open_world_in_background(&spec, false)
        } else {
            self.open_world(&spec, false)
        };
        let id = opened.map_err(|e| e.to_string())?;
        if let Ok(key) = crate::worlds::dimension_key(&info.name) {
            self.global.operator.forks.set_creative(&key, info.creative);
        }
        Ok(id)
    }

    /// `fork <world> [<name>] [creative]`: copies the loaded world `source` into the new fork
    /// `name` and opens it.
    pub(crate) fn fork_world(
        &mut self,
        source: WorldId,
        name: String,
        creative: bool,
        report: &Report,
    ) {
        let forks = &self.global.operator.forks;
        if !forks.begin() {
            report(Step::Failed {
                error: "another fork is being copied or deleted".to_owned(),
            });
            return;
        }
        let job = fork::check_new(&self.dir, &self.fork_reserved(), &name)
            .and_then(|_| self.source_place(source))
            .map(|(key, environment, place)| Job {
                info: ForkInfo {
                    name,
                    source: key,
                    environment,
                    created: fork::now(),
                    creative,
                },
                source: place,
                started: soulshale_platform::time::now(),
                reset: false,
            });
        match job {
            Ok(job) => self.copy_fork(source, job, report),
            Err(error) => {
                self.global.operator.forks.end();
                report(Step::Failed { error });
            }
        }
    }

    /// `fork reset <name>`: unloads the fork (fails with players in it) and copies its source
    /// again.
    pub(crate) fn reset_fork(&mut self, name: &str, report: &Report) {
        if !self.global.operator.forks.begin() {
            report(Step::Failed {
                error: "another fork is being copied or deleted".to_owned(),
            });
            return;
        }
        let job = self.prepare_reset(name);
        match job {
            Ok((source, job)) => self.copy_fork(source, job, report),
            Err(error) => {
                self.global.operator.forks.end();
                report(Step::Failed { error });
            }
        }
    }

    fn prepare_reset(&mut self, name: &str) -> Result<(WorldId, Job), String> {
        let (_, old) = fork::check_fork(&self.dir, &self.fork_reserved(), name)?;
        let source = self
            .global
            .world.dimensions
            .world(&old.source)
            .filter(|&w| self.global.world.dimensions.is_loaded(w))
            .ok_or_else(|| format!("its source {} is not loaded", old.source))?;
        let (key, environment, place) = self.source_place(source)?;
        self.unload_fork(name)?;
        let job = Job {
            info: ForkInfo {
                source: key,
                environment,
                created: fork::now(),
                ..old
            },
            source: place,
            started: soulshale_platform::time::now(),
            reset: true,
        };
        Ok((source, job))
    }

    /// `fork delete <name> confirm`: unloads the fork (fails with players in it) and deletes
    /// its folder on a thread of its own.
    pub(crate) fn delete_fork(&mut self, name: &str, report: Report) {
        let forks = &self.global.operator.forks;
        if !forks.begin() {
            report(Step::Failed {
                error: "another fork is being copied or deleted".to_owned(),
            });
            return;
        }
        let checked = fork::check_fork(&self.dir, &self.fork_reserved(), name)
            .and_then(|(dir, _)| self.unload_fork(name).map(|()| dir));
        let dir = match checked {
            Ok(dir) => dir,
            Err(error) => {
                self.global.operator.forks.end();
                report(Step::Failed { error });
                return;
            }
        };
        let global = Arc::clone(&self.global);
        let name = name.to_owned();
        let spawned =
            soulshale_platform::thread::named(format!("Delete fork {name}")).spawn(move || {
                match soulshale_platform::fs::remove_dir_all(&dir) {
                    Ok(()) => {
                        log::info!("Deleted the fork {name}");
                        report(Step::Deleted { name });
                    }
                    Err(e) => report(Step::Failed {
                        error: format!("cannot delete {}: {e}", dir.display()),
                    }),
                }
                global.operator.forks.end();
            });
        if let Err(e) = spawned {
            self.global.operator.forks.end();
            log::error!("Cannot start the thread deleting a fork: {e}");
        }
    }

    /// Unloads the fork `name` if it is loaded, without saving it.
    fn unload_fork(&mut self, name: &str) -> Result<(), String> {
        let key = crate::worlds::dimension_key(name)?;
        let dims = &self.global.world.dimensions;
        if let Some(id) = dims.world(&key).filter(|&w| dims.is_loaded(w)) {
            self.unload_world(id, false)?;
        }
        if self.preparing.contains_key(&key) {
            return Err(format!("{name} is still loading"));
        }
        self.global.operator.forks.set_creative(&key, false);
        Ok(())
    }

    /// The source's key, environment and files.
    fn source_place(&self, world: WorldId) -> Result<(String, Environment, SourcePlace), String> {
        let dims = &self.global.world.dimensions;
        if !dims.is_loaded(world) {
            return Err("the world is not loaded".to_owned());
        }
        let key = dims.name_or_overworld(world).to_owned();
        let kind = dims.kind(world).unwrap_or("minecraft:overworld").to_owned();
        let environment = Environment::of_kind(&kind).unwrap_or(Environment::Normal);
        let level_name = &self.config.properties.level_name;
        let (world_dir, dimension_dir, world_gen) = match dims.folder(world) {
            None => (
                self.layout.world_dir(&self.dir, level_name, &key),
                self.layout.dimension_dir(&self.dir, level_name, &key),
                self.world_gen.clone(),
            ),
            Some(folder) => {
                let place = crate::worlds::world_folder(&self.dir, level_name, folder, &key);
                let saved = crate::worlds::saved_world(&place.path, &key, environment)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("{folder} has no saved world settings"))?;
                (
                    place.path.clone(),
                    place.dimension_dir(&saved.files),
                    saved.world_gen,
                )
            }
        };
        let level =
            LevelData::read(&world_dir).map_err(|e| format!("{}: {e}", world_dir.display()))?;
        let own_spawn = dims.folder(world).is_some();
        let spawn = level
            .as_ref()
            .and_then(|l| l.spawn.clone())
            .filter(|s| own_spawn || s.dimension == key);
        let record = level.as_ref().and_then(|l| l.generator(&key));
        let place = SourcePlace {
            dimension_dir,
            world_dir,
            kind,
            generator: world_gen.generator_json(&key),
            seed: dims.seed(world).unwrap_or(world_gen.seed),
            generate_structures: world_gen.generate_structures,
            spawn,
            record,
        };
        Ok((key, environment, place))
    }

    /// Saves the source in its save round, then copies it on a thread of its own and opens
    /// the fork on the server thread. Holds the fork lock until it is done.
    fn copy_fork(&mut self, source: WorldId, job: Job, report: &Report) {
        let (saved, wait) = mpsc::channel::<()>();
        report(Step::Saving {
            source: job.info.source.clone(),
        });
        // After `/save-off` nothing is written: the copy takes what is on disk.
        let skip_chunks = !self.global.world.level.auto_save.load(Ordering::Relaxed);
        // A paused server runs no save rounds: the source is written now instead.
        let flush = self.paused();
        self.run_in_world(
            source,
            Box::new(move |w| {
                w.save(flush, skip_chunks);
                w.when_saved(Box::new(move || {
                    let _ = saved.send(());
                }));
            }),
        );
        let writer = self.global.world.level.writer().clone();
        let handle = self.handle();
        let dir = self.dir.clone();
        let global = Arc::clone(&self.global);
        let name = job.info.name.clone();
        let thread_report = Arc::clone(report);
        let spawned = soulshale_platform::thread::named(format!("Fork {name}")).spawn(move || {
            // A crashed world drops the sender: the copy takes what is on disk.
            let _ = wait.recv();
            writer.flush();
            let copied = copy_files(&dir, &job, &thread_report);
            handle.run_global(move |server| {
                server.finish_fork(&job, copied, &thread_report);
            });
        });
        if let Err(e) = spawned {
            global.operator.forks.end();
            report(Step::Failed {
                error: format!("cannot start the copy: {e}"),
            });
        }
    }

    /// Replaces the fork's folder by the copy and opens it.
    fn finish_fork(&mut self, job: &Job, copied: Result<u64, String>, report: &Report) {
        let name = job.info.name.clone();
        let result = copied.and_then(|bytes| {
            let tmp = fork::tmp_dir(&self.dir, &name);
            let dir = self.dir.join(&name);
            if job.reset {
                // Still the checked fork: removed only now, so a failed copy keeps it.
                fork::check_fork(&self.dir, &self.fork_reserved(), &name)?;
                soulshale_platform::fs::remove_dir_all(&dir)
                    .map_err(|e| format!("cannot remove the old fork: {e}"))?;
            } else if dir.symlink_metadata().is_ok() {
                let _ = soulshale_platform::fs::remove_dir_all(&tmp);
                return Err(format!("{name}/ was created meanwhile"));
            }
            soulshale_platform::fs::rename(&tmp, &dir)
                .map_err(|e| format!("cannot move the copy: {e}"))?;
            self.open_fork(&job.info, true)?;
            Ok(bytes)
        });
        self.global.operator.forks.end();
        match result {
            Ok(bytes) => {
                let took = job.started.elapsed();
                log::info!(
                    "Forked {} into {name} ({}, {:.1}s)",
                    job.info.source,
                    crate::diagnostics::bytes(bytes),
                    took.as_secs_f64()
                );
                report(Step::Ready {
                    name,
                    bytes,
                    took,
                    reset: job.reset,
                });
            }
            Err(error) => {
                log::error!("Forking {} into {name} failed: {error}", job.info.source);
                // A failed reset keeps the fork as it was.
                if job.reset && self.dir.join(&name).is_dir() {
                    let _ = self.open_fork(&job.info, true);
                }
                report(Step::Failed { error });
            }
        }
    }
}

/// Copies the source of `job` into the fork's temporary folder with its world settings,
/// `level.dat` and marker, reporting the progress; the bytes copied.
fn copy_files(server_dir: &Path, job: &Job, report: &Report) -> Result<u64, String> {
    let tmp = fork::tmp_dir(server_dir, &job.info.name);
    if tmp.symlink_metadata().is_ok() {
        soulshale_platform::fs::remove_dir_all(&tmp)
            .map_err(|e| format!("cannot remove the old {}: {e}", tmp.display()))?;
    }
    let key = crate::worlds::dimension_key(&job.info.name)?;
    let progress = Progress::default();
    let stop = AtomicBool::new(false);
    let source = &job.source;
    let (progress, stop, tmp_ref, key_ref) = (&progress, &stop, &tmp, &key);
    let copied = std::thread::scope(|scope| {
        let (done, finished) = mpsc::channel::<std::io::Result<()>>();
        scope.spawn(move || {
            let (tmp, key) = (tmp_ref, key_ref);
            let target = soulshale_storage::dimension_dir(tmp, key);
            let mut result =
                fork::copy_tree(&source.dimension_dir, &target, COPY_THREADS, progress, stop);
            // The own format's marker and id tables.
            let own = source.world_dir.join("soulshale");
            if result.is_ok() && own.is_dir() {
                result = fork::copy_tree(&own, &tmp.join("soulshale"), 1, progress, stop);
            }
            let _ = done.send(result);
        });
        loop {
            match finished.recv_timeout(PROGRESS_EVERY) {
                Ok(result) => break result,
                Err(mpsc::RecvTimeoutError::Timeout) => report(Step::Copying {
                    done: progress.done.load(Ordering::Relaxed),
                    total: progress.total.load(Ordering::Relaxed),
                }),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(std::io::Error::other("the copy stopped"));
                }
            }
        }
    });
    let written = copied.map_err(|e| e.to_string()).and_then(|()| {
        crate::world_setup::WorldGen::create_single(
            &tmp,
            (&key, &source.kind),
            source.generator.as_ref(),
            source.seed,
            source.generate_structures,
        )
        .map_err(|e| e.to_string())?;
        let mut level = LevelData::new(&job.info.name);
        level.spawn = source.spawn.clone().map(|s| Spawn {
            dimension: key.clone(),
            ..s
        });
        if let Some(record) = &source.record {
            level.set_generator(&key, record);
        }
        level.write(&tmp).map_err(|e| e.to_string())?;
        job.info.write(&tmp).map_err(|e| e.to_string())
    });
    if let Err(e) = written {
        let _ = soulshale_platform::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    Ok(progress.done.load(Ordering::Relaxed))
}
