//! Worlds lent to plugin callbacks of the global owner (`enable`, global tasks): between ticks
//! no world ticks, so the server thread may borrow every world. In parallel mode each world
//! thread hands its world over and waits until it gets it back.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use soulshale_abi::{Status, status};
use soulshale_plugin_host::{GlobalWorlds, WorldCreator};

use super::{ParallelWorld, Server, ServerMsg, WorldMsg, Worlds};
use crate::global::Global;
use crate::plugins::PluginWorld;
use crate::world::{ServerWorld, WorldId};

/// A world a world thread lent to the server thread: the world itself moves over, and dropping
/// the value sends it back to its thread, which waits for it.
pub(super) struct LentWorld {
    /// `None` only while it is dropped.
    world: Option<Box<ServerWorld>>,
    id: WorldId,
    back: Sender<Box<ServerWorld>>,
}

impl LentWorld {
    fn world(&mut self) -> Option<&mut ServerWorld> {
        self.world.as_deref_mut()
    }
}

impl Drop for LentWorld {
    fn drop(&mut self) {
        if let Some(world) = self.world.take() {
            // The thread waits for it; it is gone only when that thread is.
            let _ = self.back.send(world);
        }
    }
}

/// Lends `world` until the server thread drops the [`LentWorld`] sent through `reply`, then
/// returns it. Runs on the world's thread between its messages. `None` only if the lent world
/// was never dropped (leaked), so the world is gone.
pub(super) fn lend(
    world: Box<ServerWorld>,
    reply: Sender<LentWorld>,
    idle: impl FnOnce(),
) -> Option<Box<ServerWorld>> {
    let (back, wait) = mpsc::channel();
    let lent = LentWorld {
        id: world.id(),
        world: Some(world),
        back,
    };
    match reply.send(lent) {
        Ok(()) => {
            // The server counts replies until every sender is gone.
            drop(reply);
            idle();
        }
        // Not sent: dropping it sends the world straight back.
        Err(unsent) => drop(unsent),
    }
    wait.recv().ok()
}

/// The worlds of a server for one batch of global callbacks.
pub(crate) struct LentWorlds<'a> {
    server: &'a mut Server,
    global: Arc<Global>,
    /// Parallel mode: the worlds the threads lent, by world index.
    lent: Vec<Option<LentWorld>>,
    lent_all: bool,
}

impl<'a> LentWorlds<'a> {
    pub(crate) fn new(server: &'a mut Server) -> LentWorlds<'a> {
        let global = Arc::clone(&server.global);
        LentWorlds {
            server,
            global,
            lent: Vec::new(),
            lent_all: false,
        }
    }

    /// Asks the threads of `ids` (all when `None`) for their worlds and waits for them.
    fn borrow_threads(&mut self, only: Option<WorldId>) {
        let Worlds::Parallel(slots) = &self.server.worlds else {
            return;
        };
        let (reply, replies) = mpsc::channel();
        for (index, slot) in slots.iter().enumerate() {
            let Some(ParallelWorld::Thread(thread)) = slot else {
                continue;
            };
            if only.is_some_and(|id| id.index() != index) {
                continue;
            }
            let _ = thread.sender.send(WorldMsg::Lend(reply.clone()));
        }
        drop(reply);
        // Ends when every thread replied or dropped its message (a stopped thread).
        for lent in replies {
            let index = lent.id.index();
            if self.lent.len() <= index {
                self.lent.resize_with(index + 1, || None);
            }
            if let Some(slot) = self.lent.get_mut(index) {
                *slot = Some(lent);
            }
        }
    }

    /// Opens an extra world now; its `WORLD_LOAD` event waits for the next global phase (the
    /// plugin that opens it is in a call).
    fn open_now(&mut self, creator: &WorldCreator<'_>, create: bool) -> Result<u32, Status> {
        let spec = crate::worlds::WorldSpec::from_creator(creator)?;
        let key = crate::worlds::dimension_key(&spec.name).map_err(|_| status::INVALID_ARGUMENT)?;
        if !create {
            let dir = &self.server.dir;
            let folder = crate::worlds::world_folder(
                dir,
                &self.server.config.properties.level_name,
                &spec.name,
                &key,
            );
            let saved =
                crate::worlds::saved_world(&folder.path, &key, spec.environment).map_err(|e| {
                    log::warn!("Cannot load the world {}: {e}", spec.name);
                    status::INVALID_ARGUMENT
                })?;
            if saved.is_none() {
                return Err(status::NOT_FOUND);
            }
        }
        let was_loaded = self
            .global
            .world
            .dimensions
            .world(&key)
            .is_some_and(|w| self.global.world.dimensions.is_loaded(w));
        let id = self
            .server
            .open_world_unannounced(&spec, create)
            .map_err(|e| {
                log::error!("Cannot load the world {}: {e}", spec.name);
                status::ERROR
            })?;
        if !was_loaded {
            let _ = self
                .server
                .sender
                .send(ServerMsg::Global(Box::new(move |server| {
                    server.announce_world(id);
                })));
            if self.lent_all {
                self.borrow_threads(Some(id));
            }
        }
        Ok(u32::from(id.0))
    }
}

impl LentWorlds<'_> {
    /// The overworld and the levels of the other worlds by world index (`None` at the
    /// overworld's), once the threads lent them ([`GlobalWorlds::lend`]); `None` in sequential
    /// mode or without an overworld.
    pub(super) fn overworld_and_others(
        &mut self,
    ) -> Option<(&mut ServerWorld, crate::commands::OtherLevels<'_>)> {
        let Worlds::Parallel(slots) = &mut self.server.worlds else {
            return None;
        };
        let (first, rest) = slots.split_first_mut()?;
        let mut lent = self.lent.iter_mut();
        let first_lent = lent.next();
        let overworld = match first.as_mut()? {
            ParallelWorld::Local(world) => Some(world.as_mut()),
            ParallelWorld::Thread(_) => first_lent
                .and_then(Option::as_mut)
                .and_then(LentWorld::world),
        }?;
        let mut others = Vec::with_capacity(rest.len() + 1);
        others.push(None);
        for slot in rest {
            let lent_slot = lent.next();
            let level = match slot.as_mut() {
                Some(ParallelWorld::Local(world)) => Some(world.level_mut()),
                Some(ParallelWorld::Thread(_)) => lent_slot
                    .and_then(Option::as_mut)
                    .and_then(LentWorld::world)
                    .map(ServerWorld::level_mut),
                None => None,
            };
            others.push(level);
        }
        Some((overworld, others))
    }
}

impl GlobalWorlds for LentWorlds<'_> {
    fn lend(&mut self) {
        if !self.lent_all {
            self.lent_all = true;
            self.borrow_threads(None);
        }
    }

    fn with_world(
        &mut self,
        world: u32,
        f: &mut dyn FnMut(&mut dyn soulshale_plugin_host::api::World) -> Status,
    ) -> Status {
        let Ok(index) = usize::try_from(world) else {
            return status::NOT_FOUND;
        };
        let world = match &mut self.server.worlds {
            Worlds::Sequential(worlds) => worlds.get_mut(index).and_then(Option::as_mut),
            Worlds::Parallel(slots) => match slots.get_mut(index).and_then(Option::as_mut) {
                Some(ParallelWorld::Local(world)) => Some(world.as_mut()),
                Some(ParallelWorld::Thread(_)) => self
                    .lent
                    .get_mut(index)
                    .and_then(Option::as_mut)
                    .and_then(LentWorld::world),
                None => None,
            },
        };
        match world {
            Some(world) => {
                let frame = Arc::clone(&self.server.frame);
                f(&mut PluginWorld(world, &*frame))
            }
            None => status::NOT_FOUND,
        }
    }

    fn open_world(&mut self, creator: &WorldCreator<'_>, create: bool) -> Result<u32, Status> {
        self.open_now(creator, create)
    }

    fn entity_world(&mut self, entity: u128) -> Option<u32> {
        (0..self.global.world.dimensions.len()).find_map(|index| {
            let world = u32::try_from(index).ok()?;
            let mut found = false;
            self.with_world(world, &mut |w| {
                found = w.owns(&soulshale_plugin_host::api::Subject::Entity(
                    soulshale_abi::Uuid::from_u128(entity),
                ));
                status::OK
            });
            found.then_some(world)
        })
    }
}
