//! Which world owns what, for the owner checks of the plugin ABI.

use soulshale_abi::WorldHandle;
use soulshale_plugin_host::api::{Owned, Subject};

use super::{LevelView, PluginWorld, ReadWorld};
use crate::PluginFrame;

/// Whether a world (its handle, its entities) owns `subject`: today a world owns its blocks
/// and entities; a handle of an earlier load of the world is not its own.
fn owns(world: &impl ReadWorld, handle: WorldHandle, subject: &Subject) -> bool {
    match *subject {
        Subject::World(h) | Subject::Block(h, _) => {
            h.index == handle.index && h.generation == handle.generation
        }
        Subject::Entity(uuid) => world
            .entities()
            .is_ok_and(|e| e.store.by_uuid(uuid.to_u128()).is_some()),
        Subject::Any => true,
    }
}

/// The current handle of the world with index `index`; `None` for no such world.
pub(super) fn handle_of(global: &dyn PluginFrame, index: u32) -> Option<WorldHandle> {
    let id = soulshale_server_state::WorldId(u16::try_from(index).ok()?);
    Some(WorldHandle {
        index,
        generation: global.parts().world.dimensions.generation(id)?,
    })
}

/// The world of a handle when it is current (its world was not unloaded since).
pub(super) fn world_of(
    global: &dyn PluginFrame,
    handle: WorldHandle,
) -> Option<soulshale_server_state::WorldId> {
    let id = soulshale_server_state::WorldId(u16::try_from(handle.index).ok()?);
    (global.parts().world.dimensions.generation(id)? == handle.generation).then_some(id)
}

impl Owned for PluginWorld<'_> {
    fn handle(&self) -> WorldHandle {
        handle_of(self.1, self.world_id()).unwrap_or(WorldHandle {
            index: self.world_id(),
            generation: 0,
        })
    }

    fn owns(&self, subject: &Subject) -> bool {
        owns(self, self.handle(), subject)
    }
}

impl Owned for LevelView<'_> {
    fn handle(&self) -> WorldHandle {
        WorldHandle {
            index: self.world_id(),
            generation: self.generation,
        }
    }

    fn missing_write(&self) -> soulshale_plugin_host::api::Error {
        // A read-only view: writes it does not answer belong to the world's own turn.
        soulshale_plugin_host::api::Error::wrong_owner()
    }

    fn owns(&self, subject: &Subject) -> bool {
        // The acting player lent with its inventory (an event without its level) is its own.
        matches!(*subject, Subject::Entity(uuid) if self.player_inventory(uuid.to_u128()).is_some())
            || owns(self, self.handle(), subject)
    }
}

impl soulshale_plugin_host::api::WorldHandles for super::Services {
    fn current_handle(&self, index: u32) -> Option<WorldHandle> {
        handle_of(&*self.frame.upgrade()?, index)
    }
}
