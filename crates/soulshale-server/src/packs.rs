//! The server's data packs (`MinecraftServer.packRepository`): which packs are selected at
//! start (`configurePackRepository`) and the asynchronous `reloadResources` of `/reload` and
//! `/datapack`: packs are opened and loaded on a worker thread, and the results swapped in at
//! the next global pre-phase. Dynamic registries keep what was loaded at start, like Vanilla.

use soulshale_plugin_host::lockcheck::{CheckedMutex, CheckedMutexGuard};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};

use soulshale_datapack::repository::{self, DataPackConfig, Pack, PackRepository};
use soulshale_datapack::{LoadedPacks, OpenedPack};
use soulshale_protocol::packets::common::RegistryTags;
use soulshale_protocol::text::Component;
use soulshale_storage::level_dat::LevelData;

use crate::commands::CommandSource;
use crate::commands::functions::{self, FunctionLibrary};
use crate::global::Global;
use crate::systems::RegistryTags as TagMap;

fn lock<T>(m: &CheckedMutex<T>) -> CheckedMutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The pack repository and what reloads need.
#[derive(Debug)]
pub(crate) struct DataPacks {
    repository: CheckedMutex<PackRepository>,
    /// `WorldData.enabledFeatures`: fixed when the server starts.
    pub(crate) features: Vec<String>,
    /// Where zip packs are extracted.
    cache: PathBuf,
    /// What was loaded at start; reloads keep its registries. `None` without the Vanilla pack.
    loaded: Option<Arc<LoadedPacks>>,
    /// Lets one reload load at a time, so they are applied in order.
    reloading: CheckedMutex<()>,
    /// Counts reloads, so a failed one restores the selection only if no other followed.
    generation: AtomicU64,
    /// Counts the reloads applied: the loaded packs changed (session recordings start anew).
    applied: AtomicU64,
    /// Reloads load on the calling thread (the parity harness, whose ticks must not depend on
    /// how fast a worker loads); they are still applied at the next global pre-phase.
    synchronous: bool,
    /// The recipes plugins added (`soulshale.recipes`), loaded with the packs' recipes.
    pub(crate) plugin_recipes: crate::plugin_recipes::PluginRecipes,
}

/// The packs selected at start.
pub(crate) struct Selected {
    pub(crate) packs: DataPacks,
    /// `level.dat`'s new `DataPacks`.
    pub(crate) config: DataPackConfig,
    /// The selected packs, opened, in load order.
    pub(crate) opened: Vec<OpenedPack>,
}

/// Selects the packs at start (`Main.loadOrCreateConfig` and
/// `MinecraftServer.configurePackRepository`): `level.dat`'s `DataPacks` and
/// `enabled_features`, or `initial-enabled-packs`/`initial-disabled-packs` for a new world.
/// `plugin_packs` are the plugin packages that are data packs too
/// ([`soulshale_plugin_host::PluginHost::data_packs`]).
pub(crate) fn select(
    vanilla: Option<PathBuf>,
    level_dir: &Path,
    cache: &Path,
    initial: (&str, &str),
    plugin_packs: Vec<(String, PathBuf)>,
) -> Selected {
    let defaults = || -> Vec<String> {
        repository::DEFAULT_FEATURES
            .iter()
            .map(|f| (*f).to_owned())
            .collect()
    };
    let (config, features, init) = if let Some(level) = LevelData::read(level_dir).ok().flatten() {
        let config = level
            .data_packs()
            .map_or_else(DataPackConfig::vanilla, |(enabled, disabled)| {
                DataPackConfig { enabled, disabled }
            });
        let features = level.enabled_features().map_or_else(defaults, |f| {
            f.into_iter()
                .filter(|f| repository::FEATURE_FLAGS.contains(&f.as_str()))
                .collect()
        });
        (config, features, false)
    } else {
        // `Splitter.on(',').trimResults()`.
        let split = |s: &str| s.split(',').map(|p| p.trim().to_owned()).collect();
        let config = DataPackConfig {
            enabled: split(initial.0),
            disabled: split(initial.1),
        };
        (config, defaults(), true)
    };
    let mut repo = PackRepository::new(vanilla, level_dir.join("datapacks"));
    repo.set_plugin_packs(plugin_packs);
    let (config, features) = repository::configure(&mut repo, &config, &features, init);
    let cache = cache.join("datapacks");
    let opened = open(&repo.packs(repo.selected()), &cache);
    Selected {
        packs: DataPacks {
            repository: CheckedMutex::new("packs.repository", repo),
            features,
            cache,
            loaded: None,
            reloading: CheckedMutex::new("packs.reloading", ()),
            generation: AtomicU64::new(0),
            applied: AtomicU64::new(0),
            synchronous: false,
            plugin_recipes: crate::plugin_recipes::PluginRecipes::default(),
        },
        config,
        opened,
    }
}

/// Opens `packs`; a pack that cannot be opened is left out (logged).
fn open(packs: &[Pack], cache: &Path) -> Vec<OpenedPack> {
    packs
        .iter()
        .filter_map(|pack| match pack.open(cache) {
            Ok(opened) => Some(opened),
            Err(e) => {
                log::error!("Failed to open data pack {}: {e}", pack.id);
                None
            }
        })
        .collect()
}

/// The tags of all registries of `packs` (`GameSystems::set_tags`), shared with `packs`.
pub(crate) fn registry_tags(packs: &LoadedPacks) -> Arc<TagMap> {
    packs.all_tags()
}

/// What a reload loaded, ready to be swapped in.
struct Reloaded {
    /// The pack directories of the structure templates.
    template_roots: Vec<std::path::PathBuf>,
    tags: Option<(Arc<TagMap>, Vec<RegistryTags>)>,
    functions: FunctionLibrary,
    /// Loot tables, predicates, item modifiers, recipes and the item and block data read
    /// from tags.
    game: Option<Arc<soulshale_game::player::play::GameData>>,
    advancements: Arc<soulshale_game::advancements::Advancements>,
    advancement_roots: Vec<std::path::PathBuf>,
}

impl DataPacks {
    /// The packs as loaded at start; `synchronous` reloads load on the calling thread.
    pub(crate) fn with_loaded(
        self,
        loaded: Option<Arc<LoadedPacks>>,
        synchronous: bool,
    ) -> DataPacks {
        DataPacks {
            loaded,
            synchronous,
            ..self
        }
    }

    /// Held while a reload or a rebuild of the plugin recipes loads, so they apply in order.
    pub(crate) fn serial(&self) -> CheckedMutexGuard<'_, ()> {
        lock(&self.reloading)
    }

    /// Whether reloads load on the calling thread (tests).
    pub(crate) fn is_synchronous(&self) -> bool {
        self.synchronous
    }

    /// The folders of the selected packs, in load order.
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        let packs = {
            let repo = self.repository();
            repo.packs(repo.selected())
        };
        open(&packs, &self.cache)
            .into_iter()
            .flat_map(|p| p.layers)
            .collect()
    }

    /// How many reloads were applied since the start.
    pub(crate) fn applied(&self) -> u64 {
        self.applied.load(Ordering::Acquire)
    }

    /// The selected packs in load order: id and, for a pack of the world's `datapacks`
    /// folder, its folder or zip file.
    pub(crate) fn selected_sources(&self) -> Vec<(String, Option<PathBuf>)> {
        let repo = self.repository();
        repo.selected_packs()
            .into_iter()
            .map(|p| {
                let file = (p.source == repository::PackSource::World).then(|| p.path().to_owned());
                (p.id.clone(), file)
            })
            .collect()
    }

    /// The packs as loaded at start (`None` without the Vanilla pack).
    pub(crate) fn loaded(&self) -> Option<&Arc<LoadedPacks>> {
        self.loaded.as_ref()
    }

    /// The repository, locked for one command.
    pub(crate) fn repository(&self) -> CheckedMutexGuard<'_, PackRepository> {
        lock(&self.repository)
    }

    /// Sets the selection and `level.dat`'s `DataPacks`; returns the previous selection.
    fn select(&self, global: &Global, ids: &[String]) -> Vec<String> {
        let (previous, config) = {
            let mut repo = self.repository();
            let previous = repo.selected().to_vec();
            repo.set_selected(ids);
            (previous, repo.config(true))
        };
        global.world.level.set_data_configuration(&config, None);
        previous
    }

    /// Loads `packs` (off the tick thread): opens them, loads the tags of the existing
    /// registries and the functions.
    fn load(
        &self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
        packs: &[Pack],
    ) -> Result<Reloaded, String> {
        let opened = open(packs, &self.cache);
        let (tags, game) = match &self.loaded {
            Some(loaded) => {
                let reloaded = loaded.reload(&opened).map_err(|e| e.to_string())?;
                for warning in &reloaded.warnings {
                    log::warn!("{warning}");
                }
                let game =
                    crate::blocks::game_data_with(Some(&reloaded), self.plugin_recipes.snapshot());
                (
                    Some((
                        registry_tags(&reloaded),
                        soulshale_net::network_tags(&reloaded),
                    )),
                    Some(Arc::new(game)),
                )
            }
            None => (None, None),
        };
        // `ReloadableServerRegistries` first: the functions parse against the new advancements,
        // then (`ReloadableServerResources`) against the new loot data.
        let advancements = Arc::new(crate::commands::load_advancements(
            &opened,
            &global.systems.game.plugin_advancements(),
        ));
        log::info!("Loaded {} advancements", advancements.len());
        let functions = functions::load(
            global,
            frame,
            &opened,
            game.clone(),
            tags.as_ref().map(|(tags, _)| Arc::clone(tags)),
            Some(Arc::clone(&advancements)),
        );
        let roots: Vec<std::path::PathBuf> = opened
            .iter()
            .flat_map(|p| p.layers.iter().cloned())
            .collect();
        Ok(Reloaded {
            advancement_roots: roots.clone(),
            template_roots: roots,
            tags,
            functions,
            game,
            advancements,
        })
    }

    /// The end of `reloadResources` on the server thread: the new tags and functions
    /// (`#minecraft:load` runs next tick); players and joining clients get the tags.
    fn apply(
        &self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
        reloaded: Reloaded,
        network: Option<&soulshale_net::Network>,
    ) {
        if let Some((tags, network_tags)) = reloaded.tags {
            global.systems.game.set_tags(tags);
            // `PlayerList.reloadResources`.
            global.roster.players.broadcast(
                &soulshale_protocol::packets::play::clientbound::UpdateTags {
                    registries: network_tags.clone(),
                },
                None,
            );
            if let Some(network) = network {
                network.set_tags(
                    &soulshale_protocol::packets::configuration::clientbound::UpdateTags {
                        registries: network_tags,
                    },
                );
            }
        }
        global.systems.game.set_functions(reloaded.functions);
        // `StructureTemplateManager.onResourceManagerReload`.
        global.world.templates.reload(reloaded.template_roots);
        if let Some(game) = reloaded.game {
            // `PlayerList.reloadResources`: the recipes go to every player.
            let packet = soulshale_protocol::SharedPacket::of(&game.recipes.update_packet());
            global.world.set_game(game);
            *global
                .world
                .recipes_packet
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::clone(&packet);
            global.roster.players.broadcast_shared(&packet, None);
            crate::plugin_recipes::send_recipe_books(global, frame);
        }
        // `ServerAdvancementManager` reload; `PlayerAdvancements.reload` per online player.
        global
            .systems
            .game
            .set_advancements(reloaded.advancements, reloaded.advancement_roots);
        crate::progress::reload_advancements(global, frame);
        self.applied.fetch_add(1, Ordering::AcqRel);
    }
}

/// `ReloadCommand.reloadPacks` (`MinecraftServer.reloadResources`): selects `ids` at once (so
/// the next commands see the selection, as after Vanilla's blocking reload), loads them on a
/// worker thread and swaps the results in at the next global pre-phase. A failure restores
/// the previous selection, unless another reload followed, and is reported to `source` with
/// `commands.reload.failure`. After the swap plugins get `RESOURCES_RELOADED` with `cause`
/// (`soulshale_abi::events::reload_cause`).
pub(crate) fn reload(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    ids: &[String],
    source: &CommandSource,
    cause: u32,
) {
    let Some(global) = global.arc() else {
        return;
    };
    let packs = global.systems.packs.repository().packs(ids);
    let previous = global.systems.packs.select(&global, ids);
    let generation = global
        .systems
        .packs
        .generation
        .fetch_add(1, Ordering::AcqRel)
        .wrapping_add(1);
    let failed = move |global: &Global, source: &CommandSource, e: &dyn std::fmt::Display| {
        log::warn!("Failed to execute reload: {e}");
        if global.systems.packs.generation.load(Ordering::Acquire) == generation {
            global.systems.packs.select(global, &previous);
        }
        source.send_failure(
            global,
            Component::translatable("commands.reload.failure", vec![]),
        );
    };
    let worker = Arc::clone(&global);
    let frame = Arc::clone(frame);
    let worker_source = source.clone();
    let worker_failed = failed.clone();
    let work = move || {
        let global = worker;
        // Reloads load one at a time, so their results are applied in order.
        let _serial = lock(&global.systems.packs.reloading);
        match global.systems.packs.load(&global, &frame, &packs) {
            Ok(reloaded) => {
                if let Some(handle) = frame.handle.get() {
                    let applied = Arc::clone(&global);
                    handle.run_global(move |server| {
                        let frame = Arc::clone(server.frame());
                        applied
                            .systems
                            .packs
                            .apply(&applied, &frame, reloaded, server.network());
                        server.release_memory_soon();
                        applied.plugin.plugins.resources_reloaded(cause);
                    });
                }
            }
            Err(e) => worker_failed(&global, &worker_source, &e),
        }
    };
    if global.systems.packs.synchronous {
        work();
        return;
    }
    let spawned = soulshale_platform::thread::named("Reload".to_owned()).spawn(work);
    if let Err(e) = spawned {
        failed(&global, source, &e);
    }
}
