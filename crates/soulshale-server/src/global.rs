//! Server-wide state that worlds can read and change through narrow methods (architecture 4.7).

use std::sync::{Arc, OnceLock, Weak};

pub use soulshale_server_state::parts::{ChatTypes, GameSlot, Roster, Ticking, WorldState};

/// Server-wide state shared with all worlds: named parts, each with one owner that changes
/// it, and the server frame's own fields. Everything else reads the parts.
#[derive(Debug)]
pub struct Global {
    /// Online players, operators, chat settings. Owner: login and the player handling.
    pub roster: Roster,
    /// Game time, game rules, dimensions, game data. Owner: the level and world handling.
    pub world: WorldState,
    /// Scoreboard, functions, tags, data packs, the command tree. Owner: data packs and
    /// command execution.
    pub systems: Systems,
    /// The server clock and `/tick`'s state. Owner: the tick loop.
    pub ticking: Ticking,
    /// Uptime, CPU samples, profiler, session recordings. Owner: diagnostics.
    pub diagnostics: ServerDiagnostics,
    /// The plugins and what they hold. Owner: the plugin bridge.
    pub plugin: PluginParts,
    /// Connections, frontends, server list data and console texts. Owner: the network layer.
    pub edge: Edge,
    /// The program around the server ([`crate::ServerBuilder::host`]).
    pub(crate) host: crate::Host,
    /// This value itself, for work handed to other worlds.
    pub(crate) this: Weak<Global>,
}

/// The data-driven game systems and the command tree. Owner: data packs and command execution.
#[derive(Debug)]
pub struct Systems {
    /// Scoreboard, command storage, functions and tags.
    pub(crate) game: crate::systems::GameSystems,
    /// The data pack repository.
    pub(crate) packs: crate::packs::DataPacks,
    /// The command tree; replaced (append-only) when plugins add commands after the start.
    pub(crate) commands: std::sync::RwLock<Arc<crate::commands::CommandDispatcher>>,
}

/// What the server reports about itself. Owner: diagnostics.
#[derive(Debug)]
pub struct ServerDiagnostics {
    /// Uptime, CPU samples and the profiler of `/soulshale`.
    pub(crate) stats: crate::diagnostics::Diagnostics,
    /// `debug.session-recording`: the running session of every world.
    pub(crate) session: crate::session_recording::Recorder,
    /// A count of the own commands run that may change what a session replay compares
    /// ([`soulshale_game::commands::SoulshaleOp::changes_replay`]), for session recordings.
    pub(crate) own_interventions: std::sync::atomic::AtomicU64,
    /// The replay viewer's guard of its viewers (`debug.replay-library`), in front of the
    /// plugins' hooks.
    pub(crate) replay_guard: Option<Arc<crate::replay_guard::Guard>>,
}

/// The plugins and what they hold. Owner: the plugin bridge.
#[derive(Debug)]
pub struct PluginParts {
    /// The plugins.
    pub(crate) plugins: soulshale_plugin_host::PluginHost,
    /// The packet tap the network layer asks about every packet (the plugins' packet
    /// listeners).
    pub(crate) packet_tap: Arc<soulshale_protocol::tap::PacketTap>,
    /// The item stacks plugins hold (`soulshale.items`).
    pub(crate) item_stacks: Arc<crate::plugins::Stacks>,
    /// What only some clients see (`soulshale.client`), per viewer.
    pub(crate) client_views: crate::client_views::ClientViews,
    /// A plugin asked for chunks since the last tick (a chunk ticket or request): an empty
    /// server does not pause while plugins pregenerate, and a paused one resumes.
    pub(crate) plugin_chunk_work: std::sync::atomic::AtomicBool,
}

/// Connections, frontends and what the server tells clients and the console about itself.
/// Owner: the network layer.
#[derive(Debug)]
pub struct Edge {
    /// The Bedrock frontend's forms and players; set once it runs.
    pub(crate) bedrock: OnceLock<soulshale_bedrock::Forms>,
    /// The open connections by number (plugins talk to a connection in any state); set once
    /// the network runs.
    pub(crate) connections: OnceLock<soulshale_net::Connections>,
    /// The built-in voice chat (`voice.enabled`); unset while it is off.
    pub(crate) voice: OnceLock<crate::voice::VoiceState>,
    /// The server's version as `soulshale --version` shows it (`/version`, Query).
    pub(crate) version: String,
    /// A message of the day a plugin set, for the server list to take over.
    pub(crate) motd: std::sync::Mutex<Option<soulshale_protocol::text::Component>>,
    /// `server_data` with the server list's MOTD and icon, sent to joining players
    /// (`ServerPlayer.sendServerStatus`).
    pub(crate) server_data: std::sync::RwLock<Arc<soulshale_protocol::SharedPacket>>,
    /// The server icon (a 64x64 PNG) of `server_data`.
    pub(crate) server_icon: Option<Vec<u8>>,
    /// Vanilla's English translations, for texts of the console and RCON.
    pub(crate) language: Arc<soulshale_protocol::text::Language>,
    /// `broadcast-console-to-ops`.
    pub(crate) broadcast_console_to_ops: bool,
    /// `broadcast-rcon-to-ops`.
    pub(crate) broadcast_rcon_to_ops: bool,
}

impl Systems {
    /// The current command tree.
    pub(crate) fn commands(&self) -> Arc<crate::commands::CommandDispatcher> {
        Arc::clone(
            &self
                .commands
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

impl Edge {
    /// `Component.getString` in English, as the console and RCON show texts.
    pub(crate) fn english(&self, text: &soulshale_protocol::text::Component) -> String {
        text.to_string_in(&|key| self.language.get(key).map(str::to_owned))
    }

    /// [`Self::english`] with colours as `§` codes, for the server console (the logger shows
    /// them as terminal colours or strips them).
    pub(crate) fn console_text(&self, text: &soulshale_protocol::text::Component) -> String {
        text.to_legacy_in(&|key| self.language.get(key).map(str::to_owned))
    }
}

impl Global {
    /// A shared reference to this value (for tasks on other worlds).
    pub fn arc(&self) -> Option<Arc<Global>> {
        self.this.upgrade()
    }
}
