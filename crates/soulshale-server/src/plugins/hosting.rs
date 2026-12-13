//! `soulshale.hosting` for plugins, the `[global]` part: what plugin hosts such as the
//! Open Bukkit Layer need from the server.

use soulshale_plugin_host::api::{Caller, Error, HostingGlobal, Result};

use std::sync::Arc;

use super::Services;

/// Most ids one `reserve_entity_ids` call reserves.
const MAX_RESERVED_IDS: u32 = 1 << 20;

impl HostingGlobal for Services {
    fn reserve_entity_ids(&self, _caller: &Caller<'_>, count: u32) -> Result<i32> {
        if count == 0 || count > MAX_RESERVED_IDS {
            return Err(Error::invalid("reserve 1 to 2^20 ids"));
        }
        let count = i32::try_from(count).map_err(|_| Error::invalid("too many ids"))?;
        Ok(self.live()?.roster.network_ids.next_block(count).0)
    }
}

/// Provides Mojang's server jar to plugins (`vanilla_server_jar`): the local copy the server
/// was started with, or one kept in `<server dir>/cache`.
pub(super) fn server_jar(
    dir: &std::path::Path,
    pack: &crate::net::VanillaPack,
) -> Option<soulshale_plugin_host::ServerJar> {
    let local = match pack {
        crate::net::VanillaPack::None => return None,
        crate::net::VanillaPack::Jar(jar) => Some(jar.clone()),
        crate::net::VanillaPack::Download => None,
    };
    let cache = dir.join("cache");
    Some(soulshale_plugin_host::ServerJar(Arc::new(move || {
        soulshale_datapack::vanilla::ensure_server_jar(&cache, local.as_deref())
            .map_err(|e| e.to_string())
    })))
}
