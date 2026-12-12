//! Server-wide state that worlds can read and change through narrow methods (architecture 4.7).

use soulshale_game::player::chat::ChatSettings;
use soulshale_game::player::play::GameDataCell;
use soulshale_world::entity::NetworkIds;

use std::sync::{Arc, OnceLock, Weak};

use crate::access::Access;
use crate::clock::Clock;
use crate::player_list::PlayerList;
use crate::server::ServerHandle;
use crate::world::{ServerWorld, WorldId};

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
    /// A handle to the server for work on other worlds and `/stop`; set once the server runs.
    pub handle: OnceLock<ServerHandle>,
    /// The operator tools of `/soulshale`: maintenance mode, restarts, backups, pregeneration.
    pub(crate) operator: crate::operator::OperatorState,
    /// This value itself, for work handed to other worlds.
    pub(crate) this: Weak<Global>,
}

/// Who is online and may join, and how they chat. Owner: login and the player handling.
#[derive(Debug)]
pub struct Roster {
    /// Online players.
    pub players: PlayerList,
    /// Operators and whitelist.
    pub access: Access,
    /// Network entity ids of all worlds.
    pub network_ids: Arc<NetworkIds>,
    /// Secure chat and spam settings.
    pub chat: ChatSettings,
    /// Network ids of the chat types.
    pub chat_types: ChatTypes,
    /// `online-mode`.
    pub(crate) online_mode: bool,
    /// `force-gamemode`.
    pub(crate) force_game_mode: bool,
}

/// The game state all worlds share. Owner: the level and world handling.
#[derive(Debug)]
pub struct WorldState {
    /// Game time, clocks, game rules, weather and the survival registries.
    pub(crate) level: crate::level::LevelState,
    /// The dimensions; a world's index here is its [`WorldId`].
    pub dimensions: crate::dimensions::Dimensions,
    /// The world seed (`/seed`).
    pub(crate) seed: i64,
    /// Entries of data-driven registries commands refer to (timelines, world clocks,
    /// enchantments).
    pub(crate) registries: std::collections::BTreeMap<String, Vec<String>>,
    /// `storage.extra-data`: where the Nether's and End's own spawn is kept.
    pub(crate) extra_data: soulshale_config::ExtraData,
    /// Tool rules, loot tables and item data of the block and item handlers: this server's
    /// current game data (replaced by reloads), [`WorldState::game`].
    pub(crate) game_data: GameSlot,
    /// `ClientboundUpdateRecipesPacket` of the loaded recipes, encoded once.
    pub(crate) recipes_packet: std::sync::RwLock<Arc<soulshale_protocol::SharedPacket>>,
    /// `StructureTemplateManager`: the structure templates of `generated/` and the data packs.
    pub(crate) templates: Arc<soulshale_worldgen::template::StructureTemplateManager>,
    /// `spawn-protection` radius in blocks.
    pub(crate) spawn_protection: std::sync::atomic::AtomicI32,
    /// `allow-flight`: nobody is kicked for floating too long.
    pub(crate) allow_flight: bool,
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

/// The server clock and the tick rate. Owner: the tick loop.
#[derive(Debug)]
pub struct Ticking {
    /// The monotonic server clock.
    pub clock: Clock,
    /// `/tick`'s state; the server loop reads it once per tick.
    pub(crate) tick_rate: std::sync::Mutex<crate::tick_rate::TickRateManager>,
    /// The durations of the last ticks (`/tick query`, `/soulshale tps`).
    pub(crate) tick_times: std::sync::Mutex<crate::tick_rate::TickTimes>,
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

impl WorldState {
    /// The current game data (loot tables, recipes, tags), replaced by `/reload`.
    pub(crate) fn game(&self) -> Arc<soulshale_game::player::play::GameData> {
        Arc::clone(
            &self
                .game_data
                .data
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Replaces the game data after a reload (and installs it for the game crate).
    pub(crate) fn set_game(&self, game: Arc<soulshale_game::player::play::GameData>) {
        self.game_data.cell.install(Arc::clone(&game));
        *self
            .game_data
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = game;
    }

    /// The cell the game crate reads this server's game data from; its threads bind it.
    pub fn game_cell(&self) -> &Arc<GameDataCell> {
        &self.game_data.cell
    }
}

impl Ticking {
    /// The tick rate state, locked for one read or change.
    pub(crate) fn tick_rate(&self) -> std::sync::MutexGuard<'_, crate::tick_rate::TickRateManager> {
        self.tick_rate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

    /// Runs `task` on another world between its ticks (cross-world command effects). Dropped
    /// before the server runs; `false` when it was dropped (also for an unknown world or a
    /// stopped server).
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

/// Network ids of the chat types in the `minecraft:chat_type` registry the clients received.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChatTypes {
    /// `minecraft:chat`.
    pub chat: i32,
    /// `minecraft:say_command`.
    pub say_command: i32,
    /// `minecraft:msg_command_incoming`.
    pub msg_incoming: i32,
    /// `minecraft:msg_command_outgoing`.
    pub msg_outgoing: i32,
    /// `minecraft:emote_command`.
    pub emote_command: i32,
    /// `minecraft:team_msg_command_incoming`.
    pub team_msg_incoming: i32,
    /// `minecraft:team_msg_command_outgoing`.
    pub team_msg_outgoing: i32,
    /// The raw chat type the server adds outside the `vanilla` profile
    /// ([`RAW_CHAT_TYPE`](soulshale_protocol::chat::RAW_CHAT_TYPE)), for plugin-formatted chat
    /// lines.
    pub raw: Option<i32>,
}

/// A server's game data: as [`Global::game`] hands it out and as the game crate reads it.
#[derive(Debug)]
pub(crate) struct GameSlot {
    data: std::sync::RwLock<Arc<soulshale_game::player::play::GameData>>,
    cell: Arc<GameDataCell>,
}

impl GameSlot {
    /// The game data of a server that starts on this thread: the standalone server reads it
    /// through the process's cell, the parity harness's servers (several in one process) each
    /// through their own. Binds the cell to this thread.
    pub(crate) fn new(game: Arc<soulshale_game::player::play::GameData>, harness: bool) -> Self {
        let cell = if harness {
            GameDataCell::new()
        } else {
            Arc::clone(GameDataCell::process())
        };
        cell.install(Arc::clone(&game));
        soulshale_game::player::play::set_thread_game_data(Arc::clone(&cell));
        Self {
            data: std::sync::RwLock::new(game),
            cell,
        }
    }
}
