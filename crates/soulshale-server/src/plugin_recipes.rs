//! Recipes plugins add at runtime (`soulshale.recipes`): kept as recipe file JSON and loaded
//! by the same recipe manager as the data packs' recipes. A change rebuilds the recipes on a
//! worker thread (changes that come meanwhile are built together); the new game data is
//! swapped in at the next global pre-phase, and every player gets the recipes and the recipe
//! book again, as after `/reload`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use soulshale_game::recipe::Recipes;

use crate::global::Global;

/// The plugin recipes and the state of their rebuild.
#[derive(Debug, Default)]
pub(crate) struct PluginRecipes {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    /// Recipe file JSON by recipe id (`<plugin-id>:<name>`).
    recipes: BTreeMap<String, Value>,
    /// The data packs' recipes plugins removed (`removeRecipe`).
    removed: std::collections::BTreeSet<String>,
    /// A plugin removed every data pack recipe (`clearRecipes`).
    cleared: bool,
    /// A change waits for the rebuild.
    dirty: bool,
    /// A builder runs.
    building: bool,
}

impl PluginRecipes {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every plugin recipe, for a load of the recipes.
    pub(crate) fn snapshot(&self) -> Vec<(String, Value)> {
        self.lock().extra()
    }

    /// Whether a plugin added a recipe of this id.
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.lock().recipes.contains_key(id)
    }

    /// Adds a recipe; false when one of this id exists.
    pub(crate) fn insert(&self, id: String, json: Value) -> bool {
        let mut inner = self.lock();
        if inner.recipes.contains_key(&id) {
            return false;
        }
        inner.recipes.insert(id, json);
        true
    }

    /// Removes a recipe; false when there is none of this id.
    pub(crate) fn remove(&self, id: &str) -> bool {
        self.lock().recipes.remove(id).is_some()
    }

    /// Removes every recipe of a namespace (a plugin that was disabled); whether there were any.
    pub(crate) fn remove_namespace(&self, namespace: &str) -> bool {
        let prefix = format!("{namespace}:");
        let mut inner = self.lock();
        let before = inner.recipes.len();
        inner.recipes.retain(|id, _| !id.starts_with(&prefix));
        inner.recipes.len() != before
    }

    /// Marks a change; true when the caller starts the builder (none runs yet).
    fn start(&self) -> bool {
        let mut inner = self.lock();
        inner.dirty = true;
        !std::mem::replace(&mut inner.building, true)
    }

    /// The recipes to build when a change waits; `None` ends the builder.
    fn next(&self) -> Option<Vec<(String, Value)>> {
        let mut inner = self.lock();
        if !std::mem::take(&mut inner.dirty) {
            inner.building = false;
            return None;
        }
        Some(inner.extra())
    }

    /// Removes a data pack recipe until the server stops; false when it was removed before.
    pub(crate) fn remove_data_pack(&self, id: &str) -> bool {
        self.lock().removed.insert(id.to_owned())
    }

    /// Removes every recipe, the data packs' and the plugins' (`clearRecipes`).
    pub(crate) fn clear(&self) {
        let mut inner = self.lock();
        inner.recipes.clear();
        inner.removed.clear();
        inner.cleared = true;
    }
}

impl Inner {
    /// What a load of the recipes adds to the packs': the removals as `null` (`*` for all),
    /// then the plugin recipes.
    fn extra(&self) -> Vec<(String, Value)> {
        let cleared = self.cleared.then(|| ("*".to_owned(), Value::Null));
        cleared
            .into_iter()
            .chain(self.removed.iter().map(|id| (id.clone(), Value::Null)))
            .chain(
                self.recipes
                    .iter()
                    .map(|(id, json)| (id.clone(), json.clone())),
            )
            .collect()
    }
}

/// The plugin recipes changed: rebuilds the recipes off the tick and swaps them in.
pub(crate) fn changed(global: &Global, frame: &std::sync::Arc<crate::frame::Frame>) {
    if !global.systems.packs.plugin_recipes.start() {
        return;
    }
    let Some(global) = global.arc() else {
        return;
    };
    let synchronous = global.systems.packs.is_synchronous();
    let frame = Arc::clone(frame);
    let work = move || {
        while let Some(extra) = global.systems.packs.plugin_recipes.next() {
            // Reloads and rebuilds load one at a time, so they are applied in order.
            let _serial = global.systems.packs.serial();
            let roots = global.systems.packs.roots();
            let tags = Arc::clone(&global.world.game().item_tags);
            let recipes = Recipes::load_with(
                &roots,
                &|tag| tags.get(tag).cloned().unwrap_or_default(),
                &extra,
            );
            let recipes = Arc::new(recipes);
            match frame.handle.get() {
                Some(handle) => {
                    let applied = Arc::clone(&global);
                    handle.run_global(move |server| apply(&applied, server.frame(), recipes));
                }
                None => apply(&global, &frame, recipes),
            }
        }
    };
    if synchronous {
        work();
        return;
    }
    if let Err(e) = soulshale_platform::thread::named("Plugin recipes".to_owned()).spawn(work) {
        log::warn!("Could not rebuild the plugin recipes: {e}");
    }
}

/// Installs new recipes into the current game data and tells every player.
fn apply(global: &Global, frame: &std::sync::Arc<crate::frame::Frame>, recipes: Arc<Recipes>) {
    let game = global.world.game().with_recipes(recipes);
    let packet = soulshale_protocol::SharedPacket::of(&game.recipes.update_packet());
    global.world.set_game(Arc::new(game));
    *global
        .world
        .recipes_packet
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Arc::clone(&packet);
    global.roster.players.broadcast_shared(&packet, None);
    send_recipe_books(global, frame);
}

/// `ServerRecipeBook.sendInitialRecipeBook` for every player: the recipe book of the current
/// recipes (their displays change with the recipes).
pub(crate) fn send_recipe_books(global: &Global, frame: &std::sync::Arc<crate::frame::Frame>) {
    for index in global.world.dimensions.worlds().map(|w| w.0) {
        frame.run_in_world(crate::world::WorldId(index), |w| {
            let Some(data) = soulshale_game::player::play::game_data() else {
                return;
            };
            let entities = w.entities_mut();
            let ids: Vec<_> = entities.all_players().map(|(id, _)| id).collect();
            for id in ids {
                if let Some(p) = entities.player(id) {
                    let (settings, book) = p.recipe_book.initial(&data.recipes.book);
                    p.connection.sink.send(&settings);
                    p.connection.sink.send(&book);
                }
            }
        });
    }
}
