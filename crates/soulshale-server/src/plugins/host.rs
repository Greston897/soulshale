//! What the plugin host needs from the server beyond the plugin API.

use soulshale_plugin_host::{ServerHost, WorldTask};

use super::{BACKGROUND_PRIORITY, Services, chunk_state};

impl ServerHost for Services {
    /// Plugin code: on the plugin threads, see [`crate::compute::Scheduler::spawn_plugin`].
    fn spawn_background(&self, job: Box<dyn FnOnce() + Send>) {
        self.compute.spawn_plugin(BACKGROUND_PRIORITY, job);
    }

    fn shutdown(&self, reason: &str) {
        log::error!("Stopping the server: {reason}");
        if let Some(frame) = self.frame.upgrade() {
            frame.stop();
        }
    }

    fn run_on_world(&self, world: u32, task: WorldTask) -> bool {
        self.batches.run(&self.global, &self.frame, world, task)
    }

    fn plugin_disabled(&self, plugin: &str) {
        if let (Some(global), Some(frame)) = (self.global.upgrade(), self.frame.upgrade()) {
            chunk_state::plugin_disabled(&global, &frame, plugin);
            crate::client_views::plugin_disabled(&global, plugin);
            super::permission_grants::plugin_disabled(&global, &frame, plugin);
            super::structures::plugin_disabled(self, plugin);
            if global.systems.packs.plugin_recipes.remove_namespace(plugin) {
                crate::plugin_recipes::changed(&global, &frame);
            }
        }
    }

    fn request_chunk(
        &self,
        r: soulshale_plugin_host::ChunkRequest<'_>,
    ) -> Result<(), soulshale_abi::Status> {
        let global = self
            .global
            .upgrade()
            .ok_or(soulshale_abi::status::WRONG_PHASE)?;
        let frame = self
            .frame
            .upgrade()
            .ok_or(soulshale_abi::status::WRONG_PHASE)?;
        let at = (r.x, r.z);
        super::chunk_requests::queue(&global, &frame, r.world, r.plugin, at, r.generate, r.token)
    }

    fn is_operator(&self, player: u128) -> bool {
        self.global
            .upgrade()
            .is_some_and(|g| g.roster.access.op_level(player).is_some())
    }

    fn player_world(&self, player: u128) -> Option<u32> {
        let global = self.global.upgrade()?;
        let players = global.roster.players.snapshot();
        players
            .iter()
            .find(|p| p.uuid.0 == player)
            .map(|p| u32::from(p.world.0))
    }
}
