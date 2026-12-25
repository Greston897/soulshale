//! The first steps of a start: the configuration with the hardware budget, and the compute pool.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

/// The allocator's hooks of the builder ([`ServerBuilder::memory_release`],
/// [`ServerBuilder::thread_memory_release`], [`ServerBuilder::allocator_memory`]).
#[derive(Clone, Copy)]
pub(super) struct MemoryHooks {
    pub(super) release: Option<fn()>,
    pub(super) thread_release: Option<fn()>,
    pub(super) allocator: Option<fn() -> crate::budget::AllocatorMemory>,
    pub(super) worker_heap: Option<fn()>,
}

/// Loads the configuration and the hardware budget, and checks the EULA. `harness` loads with
/// [`Config::load_harness`] (the parity harness pins its profile in the file); every real
/// server loads with [`Config::load`], whose mode is `performance`, hard-wired into the server.
pub(super) fn load_config(
    dir: &std::path::Path,
    plugins: Option<bool>,
    network: bool,
    configure: Option<fn(&mut Config)>,
    harness: bool,
) -> Result<(Config, Arc<Budget>, crate::hardware::Hardware), StartError> {
    log::info!("Loading properties");
    let mut config = if harness {
        Config::load_harness(dir)?
    } else {
        Config::load(dir)?
    };
    crate::embedded_config(&mut config);
    if let Some(on) = plugins {
        config.server.plugins.enabled = on;
    }
    if harness {
        if config.profile == Profile::Vanilla {
            log::info!("Using profile {}", config.profile);
        } else {
            log::info!(
                "Using profile {}: {}. Set profile = \"vanilla\" for the most exact Vanilla \
                 behaviour.",
                config.profile,
                config.profile.summary()
            );
        }
    } else {
        log::info!(
            "Using the mode {} (hard-wired into the server): {}. Tune its settings in \
             soulshale.toml.",
            config.profile,
            config.profile.summary()
        );
    }
    let (budget, hardware) = crate::hardware::Hardware::setup(dir, &mut config, network);
    if let Some(configure) = configure {
        configure(&mut config);
    }
    if let VanillaOr::Value(distance) = config
        .world_rules("minecraft:overworld")
        .distances
        .simulation_distance
    {
        log::info!(
            "Simulation distance {distance} (performance.distances.simulation-distance); \
             set it to \"vanilla\" to use simulation-distance={} of server.properties",
            config.properties.simulation_distance
        );
    }
    if !crate::embedded() && !crate::eula::check(dir).map_err(|e| StartError::io(dir, &e))? {
        return Err(StartError::Eula(crate::eula::file(dir)));
    }
    Ok((config, budget, hardware))
}

/// Installs the allocator's hooks and fills the `scheduler` slot; also the number of compute
/// workers.
pub(super) fn start_compute(
    scheduler: Slot<dyn Scheduler>,
    memory: MemoryHooks,
    config: &Config,
    budget: &Arc<Budget>,
    dir: &std::path::Path,
) -> Result<(Compute, usize), StartError> {
    // One worker per core at a lower OS priority: the tick threads take a core whenever they
    // need one, generation gets every core they leave.
    if let Some(release) = memory.release {
        budget.set_memory_release(release);
    }
    budget.set_thread_memory_release(memory.thread_release.unwrap_or(|| {}));
    if let Some(heap) = memory.worker_heap {
        budget.set_worker_heap(heap);
    }
    if let Some(allocator) = memory.allocator {
        budget.set_allocator_memory(allocator);
    }
    log::debug!("Hardware budget: {}", budget.describe());
    let workers = match config.server.threads.compute {
        0 => budget.default_workers(),
        n => usize::from(n),
    };
    let (scheduler, origin) = if let Some(filled) = scheduler.take() {
        filled
    } else {
        // Tick helpers for the parallel tick phases: one per core besides the tick
        // thread, at the tick threads' priority (the workers run below it).
        let phase_threads = match config.server.threads.tick_phases {
            0 => budget.limits().default_workers(),
            n => usize::from(n),
        };
        let pool =
            ComputePool::with_budget(workers, phase_threads.saturating_sub(1), Arc::clone(budget))
                .map_err(|e| StartError::io(dir, &e))?;
        (Box::new(pool) as Box<dyn Scheduler>, Origin::BuiltIn)
    };
    log_slot(
        &format!("scheduler ({} compute workers)", scheduler.workers()),
        &origin,
    );
    let compute = Compute::new(Arc::from(scheduler))
        .with_phase_threads(usize::from(config.server.threads.tick_phases));
    Ok((compute, workers))
}

pub(super) fn install_hook() {
    if !crate::embedded() {
        crash::install_hook();
    }
}
pub(super) fn raise_limit(config: &Config) {
    if !crate::embedded() {
        crate::open_files::raise(config.properties.max_players);
    }
}

/// The running server takes over pool shutdown only after assembly succeeds.
pub(super) struct Starting(pub(super) Option<Compute>);
impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(compute) = self.0.take() {
            compute.scheduler().shutdown();
        }
    }
}

/// Logs what fills the slot `name`: the built-in implementation only at debug level.
pub(super) fn log_slot(name: &str, origin: &Origin) {
    let level = if *origin == Origin::BuiltIn {
        log::Level::Debug
    } else {
        log::Level::Info
    };
    log::log!(level, "Slot {name}: {origin}");
}

/// `StructureTemplateManager`: one cache for world generation, structure blocks and
/// commands, like Vanilla's.
pub(super) fn templates(
    env: StartEnv<'_>,
    packs: Option<&LoadedPacks>,
) -> Arc<soulshale_worldgen::template::StructureTemplateManager> {
    let templates = Arc::new(
        soulshale_worldgen::template::StructureTemplateManager::for_world(
            packs.map(|p| p.roots().to_vec()).unwrap_or_default(),
            env.level_dir.join("generated"),
        ),
    );
    // Compact templates: 1/128 of a memory limit (8 MiB at 1 GiB), 4 to 16 MiB.
    templates.set_cache_limit(env.budget.cache_bytes(1.0 / 128.0, 4 << 20, 16 << 20));
    templates
}

/// Makes the [`Executors`].
pub(super) fn executors(compute: &Compute, budget: &Arc<Budget>) -> Executors {
    let executor = Arc::new(crate::world_setup::ComputeExecutor::new(
        compute.clone(),
        Arc::clone(budget),
        false,
    ));
    let plugin_executor = Arc::new(crate::world_setup::ComputeExecutor::new(
        compute.clone(),
        Arc::clone(budget),
        true,
    ));
    (executor, plugin_executor)
}
