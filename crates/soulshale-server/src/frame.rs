//! The server frame's own state next to [`Global`](crate::global::Global): what needs the
//! running server itself and therefore cannot live in the shared parts. Owner: [`Server`]
//! (it creates the frame and sets the handle once it runs); worlds and the plugin services hold
//! it as an `Arc` next to their `Arc<Global>`.
//!
//! [`Server`]: crate::server::Server

use std::sync::OnceLock;

use crate::server::ServerHandle;
use crate::world::{ServerWorld, WorldId};

/// The server's handle and its operator tools.
#[derive(Debug)]
pub struct Frame {
    /// A handle to the server for work on other worlds and `/stop`; set once the server runs.
    pub handle: OnceLock<ServerHandle>,
    /// The operator tools of `/soulshale`: maintenance mode, restarts, backups, pregeneration.
    pub(crate) operator: crate::operator::OperatorState,
}

impl Frame {
    /// A frame with the operator tools' state and no handle yet.
    pub(crate) fn new(operator: crate::operator::OperatorState) -> Self {
        Self {
            handle: OnceLock::new(),
            operator,
        }
    }

    /// Runs `task` on another world between its ticks (cross-world effects). Dropped before the
    /// server runs; `false` when it was dropped (also for an unknown world or a stopped
    /// server).
    pub fn run_in_world(
        &self,
        world: WorldId,
        task: impl FnOnce(&mut ServerWorld) + Send + 'static,
    ) -> bool {
        self.handle
            .get()
            .is_some_and(|handle| handle.run_in_world(world, task))
    }

    /// Asks the server to stop after the current tick (`/stop`).
    pub fn stop(&self) {
        if let Some(handle) = self.handle.get() {
            handle.stop();
        }
    }
}
