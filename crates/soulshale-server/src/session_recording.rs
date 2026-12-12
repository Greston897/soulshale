//! Session recording (`debug.session-recording`): for `cargo xtask parity replay` and the
//! replay viewer (`debug.replay-library`).
//!
//! A session runs from the first player that joins the overworld until the last one has left
//! (test bots do not start or keep a session, but are recorded while one runs) or it reaches
//! `debug.session-max-minutes`; then the next one starts at once. At its start
//! the world is saved and the overworld's chunk, entity and POI files are copied; then every
//! tick the serverbound play packets each player's connection handled are written, in the
//! format of the parity scenarios' `packet` action. `cargo xtask parity replay` turns a session
//! into a scenario on the copied world and compares Vanilla and Soulshale tick by tick.
//!
//! `<dir>/<start time>/`:
//! - `world/`: `region/`, `entities/` and `poi/` of the overworld at the start (Anvil); of a
//!   world in the own format they are copied into `world-own/` first and converted to Anvil
//!   in the background (verified like `ss world-format`), then the folder is renamed to `world/`;
//! - `complete`: an empty file written once the session ended and nothing writes into the
//!   folder any more (it can be uploaded or moved);
//! - `level/datapacks/`: a copy of each data pack of the world's `datapacks/` folder that is
//!   enabled at the start, named `<nnn>-<file name>` in load order (so a replay that enables
//!   them as new packs, sorted by name, loads them in the same order). A reload that changes
//!   the loaded packs (`/reload`, `/datapack enable|disable`) ends the session; the next one
//!   starts at once with a copy of the new packs, so every session replays on exactly the
//!   packs it ran with;
//! - `meta.json`: `format`, `minecraft` (the version the packets are of), `soulshale` (the
//!   server's version), `seed`, `day_time`, `game_time`, `weather`, `difficulty`,
//!   `datapacks` (the enabled packs in load order: `id`, and for a pack of the world's folder
//!   `copy`, its name in `level/datapacks/`, and `sha256` of its content, or `error` when it
//!   could not be copied); written
//!   again every minute, on a mark and at the end with `ticks` (so far), `ended`, `marked`,
//!   `marks` (`[{"tick":t,"note":"..."}]`, `/soulshale session mark [<note>]`; the note is
//!   not in the packets), `activity` (counts of what the Java players did, and its `score`, to pick
//!   busy sessions first; idle ticks and Bedrock players add nothing) and
//!   `bedrock_players` (their anonymous ids), `server` (the settings of `server.properties`
//!   and `soulshale.toml` that change the simulation: `profile`, `spawn_protection`,
//!   `allow_flight`, ...) and `settings` (at the start: `view_distance`, `simulation_distance`,
//!   `spawn`, `border`, the game `rules` that are not at their default, `packs`, `features`,
//!   whether the server has `operators`; a checkpoint's `state.json` has its own);
//! - `packets.jsonl`, one entry per line, `tick` counting from 0 at the snapshot:
//!   - `{"tick":0,"join":"p0","pos":[x,y,z],"rot":[yaw,pitch],"game_mode":"survival",
//!     "food":20,"inventory":[[slot,"minecraft:stone",64],...],"edition":"java"}` (Vanilla
//!     `Inventory` slots; item components are not kept; `edition` is `bedrock` for a player of
//!     the Bedrock frontend or with a Floodgate UUID; `op`: an operator, exempt from spawn
//!     protection);
//!   - `{"tick":3,"player":"p0","packet":"use_item_on","data":"<hex body>"}`, with
//!     `"target"` for packets that name an entity (`attack`, `interact`, `player_command`,
//!     `pick_item_from_entity`, `spectator_action`): the anonymous id of a recorded player,
//!     `uuid:<hex>` of another entity or `none`; their entity id (or UUID) in `data` is zeroed;
//!   - `{"tick":5,"player":"p0","command":"fill ~ ~ ~ ~2 ~ ~2 stone"}`: a command the player
//!     ran (without the slash), only of the game commands in [`COMMANDS`] (no chat text, no
//!     administration) and only of players with at least the game master level (the replay
//!     runs them as the player's bot at that level, in the replay world), with the names of online players replaced by their anonymous ids
//!     (`none` for players that are not recorded);
//!   - `{"tick":9,"leave":"p0"}` (left the server or the overworld);
//!   - `{"tick":7,"untracked":"command spawn","kind":"command","player":"p0"}`: something
//!     that may have changed the world or a player outside what the session keeps happened in
//!     or right before that tick, so a replay cannot follow it from there; `kind` says what
//!     ([`Untracked`]): `command`, a command that is not kept ([`untracked_effect`]: plugin
//!     commands and Vanilla commands outside [`COMMANDS`]; kept commands of a player below the
//!     game master level are not, they fail) with its root, or `console <root>`, `rcon <root>`
//!     or `server <root>` (the server's own, e.g. the replay viewer's) for commands of the
//!     server; `own`, an own `soulshale` subcommand that may change it
//!     (`SoulshaleOp::changes_replay`, counted when it runs, whoever ran it); `plugin`, plugin
//!     calls that may change a world (`[write]` functions, the `[global]` and `[host]`
//!     functions that change something, generators and populators) or events whose handlers
//!     changed whether they are cancelled, a field of their record, the items or the command
//!     text they return (`PluginHost::interventions`). Packets plugin listeners cancel or
//!     replace need no entry: the session records serverbound packets as the server got them.
//!     A replay compares nothing from such an entry to the next checkpoint and counts those
//!     ticks as not comparable;
//! - `checkpoints/<tick>/` (`debug.session-checkpoint-minutes`): every few minutes, and as soon
//!   as possible after an `untracked` entry (at most one per [`RESUME_GAP`] ticks), the
//!   state before that tick's packets, from which the replay starts a segment of its own:
//!   `world/` (`region/`, `entities/`, `poi/` in Anvil) with the full chunks within the view
//!   distance of the recorded players, their block entities, entities and POI, and
//!   `state.json` (`tick`, `day_time`, `game_time`, `weather`, `difficulty`, `players`: per
//!   recorded player its anonymous `name` and the fields of its join entry, and what it cost:
//!   `chunks`, `bytes`, `capture_ms` on the world thread, `write_ms` in the background). The
//!   world thread only takes shared references to the chunks; the background thread encodes
//!   and writes them into `checkpoints/<tick>.tmp/` and renames that when done. Chunks outside
//!   it come from the session's `world/` in the replay.
//!
//! Bedrock players are recorded like Java players (the frontend's translated packets),
//! but their inputs are not a Java client's: `cargo xtask parity replay` leaves them out
//! ([`bedrock_players`] also finds them in recordings without `edition`).
//!
//! Players get anonymous ids in join order (`p0`, `p1`, ..., a new one per join); names,
//! addresses and UUIDs are not written. Left out: chat and other commands, signs, books, plugin
//! messages, cookies, and what the replay harness plays itself (keep-alives, pongs, chunk
//! batch acknowledgements, teleport confirmations, `player_loaded`). `client_tick_end` stays: two
//! moves in one server tick are valid only with the client's tick end between them.

mod copy;

use copy::{copy_dir, copy_packs, is_own_format, to_anvil};
use std::fmt::Write as _;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};

use soulshale_chunk::slots::WorldInfo;
use soulshale_game::entities::Entities;
use soulshale_game::player::PlayerData;
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_storage::Compression;
use soulshale_storage::upgrade::Upgrades;
use soulshale_world::entity::EntityId;

/// What a session snapshot records of the world besides its chunks.
pub(crate) struct SessionStart {
    pub(crate) seed: i64,
    pub(crate) day_time: i64,
    pub(crate) game_time: i64,
    pub(crate) weather: &'static str,
    pub(crate) difficulty: &'static str,
    /// What else changes the simulation now ([`settings`]), a JSON object.
    pub(crate) settings: String,
    /// The enabled data packs in load order: id and, for one of the world's folder, its
    /// folder or zip file.
    pub(crate) packs: Vec<(String, Option<PathBuf>)>,
    /// The reloads applied so far (see `DataPacks::applied`).
    pub(crate) packs_applied: u64,
}

/// The session recording of one world.
#[derive(Default)]
pub(crate) struct SessionRecording {
    /// Folder of the sessions; `None` records nothing.
    dir: Option<PathBuf>,
    session: Option<Session>,
    /// The conversion of the last own-format snapshot to Anvil.
    converting: Option<std::thread::JoinHandle<()>>,
    /// Ticks between two checkpoints; 0 writes none.
    checkpoint_ticks: u64,
    /// Ticks after which a session ends and the next one starts; 0: no limit.
    max_ticks: u64,
    /// The server's settings that change the simulation ([`server_settings`]), a JSON object.
    server: String,
    /// The thread writing the last checkpoint.
    checkpointing: Option<std::thread::JoinHandle<()>>,
}

impl Drop for SessionRecording {
    fn drop(&mut self) {
        // A session still running when the server stops ends here.
        let running = self.session.take().map(|mut session| {
            let _ = session.out.flush();
            session.write_meta(true);
            session.dir
        });
        // A snapshot taken just before the server stops is still converted.
        if let Some(converting) = self.converting.take() {
            let _ = converting.join();
        }
        if let Some(checkpointing) = self.checkpointing.take() {
            let _ = checkpointing.join();
        }
        if let Some(dir) = running {
            mark_complete(&dir);
        }
    }
}

/// File put into a session's folder once nothing writes into it any more (the snapshot is
/// converted, the last checkpoint written): it can be uploaded or moved.
pub(crate) const COMPLETE: &str = "complete";

fn mark_complete(dir: &Path) {
    if let Err(e) = soulshale_platform::fs::write(dir.join(COMPLETE), b"") {
        log::warn!("Session {}: {e}", dir.display());
    }
}

struct Session {
    dir: PathBuf,
    out: BufWriter<soulshale_platform::fs::File>,
    /// Ticks since the snapshot.
    tick: u64,
    /// Recorded players: entity, network id, anonymous id.
    players: Vec<(EntityId, i32, String)>,
    /// The anonymous ids of the recorded Bedrock players.
    bedrock: Vec<String>,
    joins: u32,
    /// `meta.json` without its closing brace and what is written again.
    meta_head: String,
    marks: Vec<(u64, String)>,
    activity: Activity,
    /// The last recorded position of each anonymous player.
    positions: Vec<(String, [f64; 3])>,
    /// The last tick in which a player moved.
    moved_tick: Option<u64>,
    /// The plugins' intervention count at the end of the last tick.
    interventions: Option<u64>,
    /// The own commands' intervention count at the end of the last tick.
    own_interventions: Option<u64>,
    /// The last `untracked` entry written (no repeats within a tick).
    untracked: Option<String>,
    /// The first tick after an untracked change that has no checkpoint yet: a checkpoint
    /// is written there (at most one per [`RESUME_GAP`] ticks) so the replay compares again.
    resume: Option<u64>,
    /// The tick of the last checkpoint.
    checkpointed: Option<u64>,
    /// The tick of the last `untracked` entry.
    last_untracked: Option<u64>,
    /// The anonymous ids of the recorded players that were operators when they joined.
    operators: Vec<String>,
    /// The reloads applied when it started: another count ends it.
    packs_applied: u64,
}

/// What the players of a session did: busy sessions can be picked first.
#[derive(Default)]
struct Activity {
    /// Digging and other `player_action`s.
    digging: u64,
    /// `use_item_on`: placing and using blocks.
    block_uses: u64,
    /// `use_item`.
    item_uses: u64,
    /// `attack` and `interact`.
    entities: u64,
    /// Container clicks, held slot, creative slots, recipes, ...
    inventory: u64,
    /// Recorded commands.
    commands: u64,
    /// Ticks in which a player moved (changed position).
    moving_ticks: u64,
}

impl Activity {
    /// One point per action, one per second of movement.
    fn score(&self) -> u64 {
        self.digging
            + self.block_uses
            + self.item_uses
            + self.entities
            + self.inventory
            + self.commands
            + self.moving_ticks / 20
    }

    /// Counts a recorded packet.
    fn count(&mut self, packet: &str) {
        match packet {
            "player_action" => self.digging += 1,
            "use_item_on" => self.block_uses += 1,
            "use_item" => self.item_uses += 1,
            "attack" | "interact" => self.entities += 1,
            "container_click"
            | "container_button_click"
            | "container_slot_state_changed"
            | "set_carried_item"
            | "set_creative_mode_slot"
            | "place_recipe"
            | "pick_item_from_block"
            | "pick_item_from_entity"
            | "select_trade"
            | "rename_item"
            | "set_beacon"
            | "select_bundle_item" => self.inventory += 1,
            _ => {}
        }
    }
}

/// The state of the session recording for `/soulshale session`.
pub(crate) struct RecordingState {
    /// Whether recording is on.
    pub(crate) on: bool,
    /// The running session: its folder name (start time, UTC), ticks and marks.
    pub(crate) session: Option<(String, u64, usize)>,
}

/// Packets the replay leaves out: private text, plugin data, and the client's part of the
/// protocol the harness plays itself.
const LEFT_OUT: &[&str] = &[
    "chat",
    "chat_ack",
    "chat_command",
    "chat_command_signed",
    "chat_session_update",
    "command_suggestion",
    "custom_payload",
    "custom_click_action",
    "cookie_response",
    "sign_update",
    "edit_book",
    "teleport_to_entity",
    "block_entity_tag_query",
    "entity_tag_query",
    "keep_alive",
    "pong",
    "ping_request",
    "chunk_batch_received",
    "accept_teleportation",
    "player_loaded",
    "configuration_acknowledged",
    "resource_pack",
    "seen_advancements",
    "unhandled",
];

/// Command roots a session keeps: game commands without chat text that name no offline
/// player. `execute` is kept when everything it runs is one of them.
/// Marks one session keeps.
const MAX_MARKS: usize = 100;
/// The fewest ticks between two checkpoints written after untracked changes.
const RESUME_GAP: u64 = 20;
/// Characters of a mark's note.
const MAX_MARK_NOTE: usize = 256;

/// What an `untracked` entry of a session is (its `kind`): a replay counts the ticks it cannot
/// compare by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Untracked {
    /// A command outside the recording: of the server, a plugin's, or a Vanilla command a
    /// session does not keep (`command`).
    Command,
    /// An own `soulshale` subcommand that changes the world, a player or the settings (`own`).
    Own,
    /// A plugin's change of a world, a player or an event (`plugin`).
    Plugin,
}

impl Untracked {
    /// Every kind.
    pub const ALL: [Untracked; 3] = [Untracked::Command, Untracked::Own, Untracked::Plugin];

    /// Its name in the recording.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Untracked::Command => "command",
            Untracked::Own => "own",
            Untracked::Plugin => "plugin",
        }
    }

    /// The kind of a recording's `untracked` entry; one without `kind` (older recordings) is
    /// guessed from its text.
    #[must_use]
    pub fn of_entry(kind: Option<&str>, what: &str) -> Untracked {
        if let Some(k) = Untracked::ALL.into_iter().find(|k| Some(k.name()) == kind) {
            return k;
        }
        if what == "plugin" {
            Untracked::Plugin
        } else if what.split_whitespace().nth(1).is_some_and(|r| {
            let r = r.rsplit(':').next().unwrap_or(r);
            r == "soulshale" || r == "soul"
        }) {
            Untracked::Own
        } else {
            Untracked::Command
        }
    }
}

/// What `/soulshale session mark` did.
pub(crate) enum Mark {
    /// Marked at this tick.
    Marked(u64),
    /// No session is being recorded.
    NoSession,
    /// Too many marks, or one less than a second ago.
    Limited,
}

/// Whether a session keeps `command`: its root and everything `execute` runs are in
/// [`COMMANDS`].
pub(crate) fn kept_command(command: &str) -> bool {
    let command = command.trim().trim_start_matches('/');
    let words: Vec<&str> = command.split_whitespace().collect();
    let kept = |root: Option<&&str>| root.is_some_and(|r| COMMANDS.contains(r));
    kept(words.first())
        && words
            .iter()
            .enumerate()
            .all(|(i, word)| *word != "run" || words[0] != "execute" || kept(words.get(i + 1)))
}

/// Whether `command` (of a player, the console or RCON) may change the world or a player in a
/// way the replay compares: every command except those of [`WITHOUT_EFFECT`] (messages, lists,
/// measurements, administration whose effects are recorded as leaves) and `soulshale`, whose
/// subcommands are marked when they run (`SoulshaleOp::changes_replay`).
pub(crate) fn untracked_effect(command: &str) -> bool {
    let mut words = command
        .trim()
        .trim_start_matches('/')
        .split_whitespace()
        .map(str::to_ascii_lowercase);
    let Some(root) = words.next() else {
        return false;
    };
    let root = root.rsplit(':').next().unwrap_or(&root);
    !WITHOUT_EFFECT.contains(&root) && !matches!(root, "soulshale" | "soul")
}

/// Commands that change nothing a replay compares: chat, lists, saving, administration whose
/// effect is a leave (`kick`, `ban`), measurements and the plugin layer's information.
const WITHOUT_EFFECT: &[&str] = &[
    "?",
    "about",
    "ban",
    "ban-ip",
    "banlist",
    "debug",
    "deop",
    "help",
    "icanhasbukkit",
    "jfr",
    "kick",
    "list",
    "locate",
    "me",
    "msg",
    "mspt",
    "op",
    "pardon",
    "pardon-ip",
    "perf",
    "pl",
    "plugins",
    "save-all",
    "save-off",
    "save-on",
    "say",
    "seed",
    "stop",
    "teammsg",
    "tell",
    "tellraw",
    "title",
    "tm",
    "tps",
    "ver",
    "version",
    "w",
    "whitelist",
];

const COMMANDS: &[&str] = &[
    "advancement",
    "attribute",
    "clear",
    "clone",
    "damage",
    "difficulty",
    "effect",
    "enchant",
    "execute",
    "experience",
    "fill",
    "fillbiome",
    "gamemode",
    "gamerule",
    "give",
    "item",
    "kill",
    "loot",
    "particle",
    "place",
    "playsound",
    "recipe",
    "ride",
    "rotate",
    "setblock",
    "setworldspawn",
    "spawnpoint",
    "spreadplayers",
    "stopsound",
    "summon",
    "teleport",
    "time",
    "tp",
    "weather",
    "worldborder",
    "xp",
];

/// Packets whose body starts with the VarInt id of an entity.
const ENTITY_TARGET: &[&str] = &[
    "attack",
    "interact",
    "player_command",
    "pick_item_from_entity",
];

/// Whether a player keeps a session running (test bots do not).
fn counts(player: &PlayerData) -> bool {
    !player.connection.chunks.is_memory_connection()
}

/// Whether a player plays Bedrock Edition: a remote virtual connection of the Bedrock
/// frontend, or a Floodgate-style UUID (`00000000-0000-0000-<XUID>`, Bedrock players behind
/// a proxy).
fn is_bedrock(uuid: u128, player: &PlayerData) -> bool {
    (player.connection.is_virtual && !player.connection.chunks.is_memory_connection())
        || (uuid >> 64 == 0 && uuid != 0)
}

/// Moves a player sends before its move packets tell its edition ([`bedrock_players`]).
const EDITION_MOVES: u32 = 200;

/// The anonymous ids of the Bedrock players of a session's `packets.jsonl` text: those
/// whose join says `"edition":"bedrock"`, and those whose moves show the Bedrock frontend (a
/// recording without `edition`, or a Bedrock player the server could not tell): at least
/// [`EDITION_MOVES`] `move_player_pos_rot` and no `move_player_pos` or
/// `move_player_status_only` (the frontend sends `move_player_pos_rot` every tick, or
/// `move_player_rot` while riding), where a Java client sends `move_player_pos` while it walks
/// without turning and at least every second while it stands.
pub fn bedrock_players(packets: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // Per player: `move_player_pos_rot`s, whether a Java client's move came.
    let mut moves: Vec<(String, u32, bool)> = Vec::new();
    for line in packets.lines() {
        let join = line.contains("\"join\"");
        if !join && !line.contains("\"packet\":\"move_player_") {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if join {
            if let Some(name) = entry["join"].as_str()
                && entry["edition"].as_str() == Some("bedrock")
                && !out.iter().any(|n| n == name)
            {
                out.push(name.to_owned());
            }
            continue;
        }
        let (Some(player), Some(packet)) = (entry["player"].as_str(), entry["packet"].as_str())
        else {
            continue;
        };
        let i = if let Some(i) = moves.iter().position(|m| m.0 == player) {
            i
        } else {
            moves.push((player.to_owned(), 0, false));
            moves.len() - 1
        };
        match packet {
            "move_player_pos_rot" => moves[i].1 += 1,
            "move_player_pos" | "move_player_status_only" => moves[i].2 = true,
            _ => {}
        }
    }
    for (name, rotated, other) in moves {
        if !other && rotated >= EDITION_MOVES && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

impl SessionRecording {
    /// Records sessions into `dir`, or nothing; a checkpoint every `checkpoint_minutes` (0:
    /// none), sessions of at most `max_minutes` (0: no limit).
    pub(crate) fn new(
        dir: Option<PathBuf>,
        checkpoint_minutes: u32,
        max_minutes: u32,
        config: &soulshale_config::Config,
    ) -> SessionRecording {
        SessionRecording {
            dir,
            session: None,
            converting: None,
            checkpoint_ticks: u64::from(checkpoint_minutes) * 1200,
            max_ticks: u64::from(max_minutes) * 1200,
            server: server_settings(config),
            checkpointing: None,
        }
    }

    /// Whether a checkpoint is due before this tick's packets: the recorded players, or `None`.
    /// One whose predecessor is still being written is left out.
    /// After an untracked change one is due as soon as possible (`resume`), whatever the
    /// regular interval: the replay compares again from there.
    pub(crate) fn checkpoint_due(&mut self) -> Option<Vec<EntityId>> {
        let session = self.session.as_mut()?;
        let regular = self.checkpoint_ticks != 0
            && session.tick != 0
            && session.tick.is_multiple_of(self.checkpoint_ticks);
        let resume = session.resume.is_some_and(|t| session.tick >= t)
            && session
                .checkpointed
                .is_none_or(|last| session.tick >= last + RESUME_GAP);
        if !(regular || resume) || session.players.is_empty() {
            return None;
        }
        if self
            .checkpointing
            .as_ref()
            .is_some_and(|t| !t.is_finished())
        {
            if regular {
                log::warn!(
                    "Session checkpoint at tick {} left out: the last one is still being written",
                    session.tick
                );
            }
            return None;
        }
        if let Some(done) = self.checkpointing.take() {
            let _ = done.join();
        }
        // A change noted for this tick (a command before it) may come after the checkpoint.
        session.resume = session
            .last_untracked
            .filter(|&t| t >= session.tick)
            .map(|t| t + 1);
        session.checkpointed = Some(session.tick);
        Some(session.players.iter().map(|p| p.0).collect())
    }

    /// Writes a checkpoint of the running session from `chunks` (taken now on the world
    /// thread, which took `capture` for it) in the background.
    pub(crate) fn checkpoint(
        &mut self,
        info: &WorldInfo,
        start: &SessionStart,
        chunks: Vec<soulshale_world::chunks::CheckpointChunk>,
        entities: &Entities,
        capture: std::time::Duration,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let _ = session.out.flush();
        let tick = session.tick;
        let mut players = String::new();
        for (id, player) in entities.all_players() {
            let (Some(entity), Some(anonymous)) = (
                entities.store.get(id),
                session.players.iter().find(|p| p.0 == id).map(|p| &p.2),
            ) else {
                continue;
            };
            let op = session.operators.contains(anonymous);
            let _ = write!(
                players,
                "{}{{\"name\":\"{anonymous}\",\"op\":{op},{}}}",
                if players.is_empty() { "" } else { "," },
                player_fields(
                    entity.pos(),
                    entity.rot(),
                    player,
                    session.bedrock.contains(anonymous)
                )
            );
        }
        let head = format!(
            "{{\"tick\":{tick},\"day_time\":{},\"game_time\":{},\"weather\":\"{}\",\
             \"difficulty\":\"{}\",\"settings\":{},\"players\":[{players}]",
            start.day_time, start.game_time, start.weather, start.difficulty, start.settings
        );
        let root = session.dir.join("checkpoints");
        let codec = soulshale_storage::AnvilCodec::new(info, Compression::Deflate);
        let thread =
            soulshale_platform::thread::named("session-checkpoint".to_owned()).spawn(move || {
                let started = soulshale_platform::time::now();
                let tmp = root.join(format!("{tick}.tmp"));
                match write_checkpoint(&codec, chunks, &tmp.join("world")) {
                    Ok((count, bytes)) => {
                        let write_ms = started.elapsed().as_secs_f64() * 1000.0;
                        let capture_ms = capture.as_secs_f64() * 1000.0;
                        let state = format!(
                            "{head},\"chunks\":{count},\"bytes\":{bytes},\
                             \"capture_ms\":{capture_ms:.2},\"write_ms\":{write_ms:.1}}}\n"
                        );
                        let done = soulshale_platform::fs::write(tmp.join("state.json"), state)
                            .and_then(|()| {
                                soulshale_platform::fs::rename(&tmp, root.join(tick.to_string()))
                            });
                        match done {
                            Ok(()) => log::info!(
                                "Session checkpoint at tick {tick}: {count} chunks, {} KiB, \
                                 {capture_ms:.2} ms on the world thread, {write_ms:.0} ms in \
                                 the background",
                                bytes / 1024
                            ),
                            Err(e) => log::warn!("Session checkpoint at tick {tick}: {e}"),
                        }
                    }
                    Err(e) => {
                        log::warn!("Session checkpoint at tick {tick} not written: {e}");
                        let _ = soulshale_platform::fs::remove_dir_all(&tmp);
                    }
                }
            });
        match thread {
            Ok(t) => self.checkpointing = Some(t),
            Err(e) => log::warn!("Session checkpoint at tick {tick}: {e}"),
        }
    }

    /// Marks the ended session in `dir` [`COMPLETE`] once its snapshot conversion and last
    /// checkpoint are written, on a thread of its own.
    fn finish(&mut self, dir: PathBuf) {
        let converting = self.converting.take();
        let checkpointing = self.checkpointing.take();
        let shown = dir.display().to_string();
        let spawned =
            soulshale_platform::thread::named("session-finish".to_owned()).spawn(move || {
                for thread in [converting, checkpointing].into_iter().flatten() {
                    let _ = thread.join();
                }
                mark_complete(&dir);
            });
        if let Err(e) = spawned {
            log::warn!("Session {shown}: {e}");
        }
    }

    /// Whether a session starts now: recording is on, none runs and a player is in the world.
    pub(crate) fn wants_start(&self, entities: &Entities) -> bool {
        self.dir.is_some()
            && self.session.is_none()
            && entities.all_players().any(|(_, p)| counts(p))
    }

    /// Starts a session on the saved world `info` (the caller saved it with flush): copies its
    /// chunk files and writes the metadata. A failure turns recording off.
    pub(crate) fn start(&mut self, info: &WorldInfo, start: &SessionStart) {
        let Some(root) = self.dir.clone() else {
            return;
        };
        let started = soulshale_platform::time::now();
        match Session::create(&root, info, start, &self.server) {
            Ok((session, converting)) => {
                if converting.is_some() {
                    self.converting = converting;
                }
                log::info!(
                    "Session recording started in {} (world copied in {:.1} s)",
                    session.dir.display(),
                    started.elapsed().as_secs_f64()
                );
                self.session = Some(session);
            }
            Err(e) => {
                log::error!("Session recording is off: {e}");
                self.dir = None;
            }
        }
    }

    /// Before the packets of a tick: the players that joined or left since the last tick.
    pub(crate) fn begin_tick(&mut self, entities: &mut Entities, global: &crate::global::Global) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.leaves(entities);
        let (store, parts) = entities.split_parts();
        for (id, player) in parts.iter_mut().flat_map(|p| p.players.iter_mut()) {
            if session.players.iter().any(|p| p.0 == id) {
                continue;
            }
            let Some(entity) = store.get(id) else {
                continue;
            };
            let anonymous = format!("p{}", session.joins);
            session.joins += 1;
            let bedrock = is_bedrock(entity.uuid(), player);
            // Operators are exempt from spawn protection (`isUnderSpawnProtection`).
            let op = global.access.op_level(entity.uuid()).is_some();
            let line = format!(
                "{{\"tick\":{},\"join\":\"{anonymous}\",{},\"op\":{op}}}",
                session.tick,
                player_fields(entity.pos(), entity.rot(), player, bedrock)
            );
            session.write(&line);
            if bedrock {
                session.bedrock.push(anonymous.clone());
            }
            if op {
                session.operators.push(anonymous.clone());
            }
            session.players.push((id, entity.network_id().0, anonymous));
            player.connection.recorded = Some(Vec::new());
        }
    }

    /// The packets `player` handled this tick.
    pub(crate) fn packets(
        &mut self,
        id: EntityId,
        player: &mut PlayerData,
        entities: &Entities,
        global: &crate::global::Global,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(packets) = player.connection.recorded.as_mut() else {
            return;
        };
        let Some(anonymous) = session
            .players
            .iter()
            .find(|p| p.0 == id)
            .map(|p| p.2.clone())
        else {
            return;
        };
        // What Bedrock players do does not make a session worth replaying against Java.
        let java = !session.bedrock.contains(&anonymous);
        for packet in packets.drain(..) {
            let command = match &packet {
                ServerboundPlay::ChatCommand(p) => Some(p.command.as_str()),
                ServerboundPlay::ChatCommandSigned(p) => Some(p.command.as_str()),
                _ => None,
            };
            if let Some(command) = command {
                // Only what the player may run itself: a replay runs it at that level.
                let level = entities
                    .store
                    .get(id)
                    .map_or(0, |e| crate::commands::permission_level(global, e.uuid()));
                let permitted = level >= soulshale_game::commands::level::GAMEMASTERS;
                if !(permitted && kept_command(command)) {
                    // A kept command below the game master level fails.
                    if !kept_command(command) && untracked_effect(command) {
                        session.untracked(
                            Untracked::Command,
                            &format!("command {}", root(command)),
                            Some(&anonymous),
                        );
                    }
                    continue;
                }
                if let Some(command) = session.anonymous_command(command, entities) {
                    if java {
                        session.activity.commands += 1;
                    }
                    let line = format!(
                        "{{\"tick\":{},\"player\":\"{anonymous}\",\"command\":{}}}",
                        session.tick,
                        serde_json::Value::String(command)
                    );
                    session.write(&line);
                }
                continue;
            }
            let name = packet.name();
            let name = name.strip_prefix("minecraft:").unwrap_or(name);
            if LEFT_OUT.contains(&name) {
                continue;
            }
            let bytes = packet.encode_body();
            let mut r = soulshale_protocol::codec::Reader::new(&bytes);
            if r.varint().is_err() {
                continue;
            }
            let mut body = r.take_rest().to_vec();
            if java {
                session.activity.count(name);
            }
            if java
                && matches!(
                    name,
                    "move_player_pos" | "move_player_pos_rot" | "move_vehicle"
                )
            {
                session.moved(&anonymous, &body);
            }
            let mut target = None;
            if ENTITY_TARGET.contains(&name) {
                let mut r = soulshale_protocol::codec::Reader::new(&body);
                let Ok(network_id) = r.varint() else {
                    continue;
                };
                let rest = r.take_rest().to_vec();
                target = Some(session.reference_by_network_id(network_id, entities));
                body = std::iter::once(0).chain(rest).collect();
            } else if name == "spectator_action" {
                let Some(uuid) = body.get(..16).and_then(|b| <[u8; 16]>::try_from(b).ok()) else {
                    continue;
                };
                target = Some(session.reference_by_uuid(u128::from_be_bytes(uuid), entities));
                body = vec![0; 16];
            }
            let mut line = format!(
                "{{\"tick\":{},\"player\":\"{anonymous}\",\"packet\":\"{name}\",\"data\":\"",
                session.tick
            );
            for b in &body {
                let _ = write!(line, "{b:02x}");
            }
            line.push('"');
            if let Some(t) = target {
                let _ = write!(line, ",\"target\":\"{t}\"");
            }
            line.push('}');
            session.write(&line);
        }
    }

    /// A command of the server (`kind`: `console`, `rcon`, `server`) that runs before the next
    /// tick: an `untracked` entry when it may change what a replay compares.
    pub(crate) fn server_command(&mut self, kind: &str, command: &str) {
        if let Some(session) = &mut self.session
            && untracked_effect(command)
        {
            session.untracked(
                Untracked::Command,
                &format!("{kind} {}", root(command)),
                None,
            );
        }
    }

    /// `/soulshale session`: whether recording is on and the running session.
    pub(crate) fn state(&self) -> RecordingState {
        RecordingState {
            on: self.dir.is_some(),
            session: self.session.as_ref().map(|s| {
                let name = s
                    .dir
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                (name, s.tick, s.marks.len())
            }),
        }
    }

    /// `/soulshale session mark [<note>]`: marks the running session for checking at its
    /// current tick. At most [`MAX_MARKS`] marks of [`MAX_MARK_NOTE`] characters, one per
    /// second; `meta.json` gets the first one at once, the others with its next regular write.
    pub(crate) fn mark(&mut self, note: &str) -> Mark {
        let Some(session) = self.session.as_mut() else {
            return Mark::NoSession;
        };
        let recent = session
            .marks
            .last()
            .is_some_and(|(tick, _)| session.tick < tick + 20);
        if session.marks.len() >= MAX_MARKS || recent {
            return Mark::Limited;
        }
        let first = session.marks.is_empty();
        session
            .marks
            .push((session.tick, note.chars().take(MAX_MARK_NOTE).collect()));
        if first {
            let _ = session.out.flush();
            session.write_meta(false);
        }
        log::info!(
            "Session {} marked at tick {}",
            session.dir.display(),
            session.tick
        );
        Mark::Marked(session.tick)
    }

    /// Before a session starts: a running one ends when the loaded data packs changed since
    /// it started (`applied`, see `DataPacks::applied`).
    pub(crate) fn packs_applied(&mut self, applied: u64) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.packs_applied != applied)
        {
            self.end("the data packs changed");
        }
    }

    /// Ends the running session.
    fn end(&mut self, why: &str) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        let _ = session.out.flush();
        session.write_meta(true);
        log::info!(
            "Session recording ended after {} ticks ({why}): {}",
            session.tick,
            session.dir.display()
        );
        self.finish(session.dir);
    }

    /// After the tick's packets: the players that left; the session ends without players.
    pub(crate) fn end_tick(&mut self, entities: &Entities, global: &crate::global::Global) {
        let Some(session) = &mut self.session else {
            return;
        };
        let interventions = global.plugins.interventions();
        if session
            .interventions
            .replace(interventions)
            .is_some_and(|last| last != interventions)
        {
            session.untracked(Untracked::Plugin, "plugin", None);
        }
        let own = global
            .own_interventions
            .load(std::sync::atomic::Ordering::Relaxed);
        if session
            .own_interventions
            .replace(own)
            .is_some_and(|last| last != own)
        {
            session.untracked(Untracked::Own, "own command", None);
        }
        session.leaves(entities);
        if session.moved_tick == Some(session.tick) {
            session.activity.moving_ticks += 1;
        }
        session.tick += 1;
        let running = entities.all_players().any(|(_, p)| counts(p));
        if !running {
            self.end("no players");
        } else if self.max_ticks != 0 && session.tick >= self.max_ticks {
            // The next tick starts a new session with the players still online.
            self.end("the length limit was reached");
        } else if session.tick.is_multiple_of(200) {
            let _ = session.out.flush();
            if session.tick.is_multiple_of(1200) {
                session.write_meta(false);
            }
        }
    }
}

impl Session {
    /// The session and, for a world in the own format, the thread converting its snapshot.
    fn create(
        root: &Path,
        info: &WorldInfo,
        start: &SessionStart,
        server: &str,
    ) -> Result<(Session, Option<std::thread::JoinHandle<()>>), String> {
        let world_dir = &info.dir;
        let dir = root.join(utc_name(soulshale_platform::time::wall()));
        // The tick waits for the copy only; a world in the own format is converted afterwards.
        let own_format = is_own_format(world_dir);
        let world = dir.join(if own_format { "world-own" } else { "world" });
        for folder in ["region", "entities", "poi"] {
            copy_dir(&world_dir.join(folder), &world.join(folder))
                .map_err(|e| format!("copying the world into {}: {e}", world.display()))?;
        }
        let converting = if own_format {
            let upgrades = match world_dir
                .ancestors()
                .find(|d| soulshale_storage::format::marker_path(d).is_file())
            {
                Some(level) => Upgrades::load(level).map_err(|e| e.to_string())?,
                None => Upgrades::none(),
            };
            let (info, target) = (info.clone(), dir.join("world"));
            let thread = soulshale_platform::thread::named("session-snapshot".to_owned())
                .spawn(move || to_anvil(&info, &world, &target, &upgrades))
                .map_err(|e| e.to_string())?;
            Some(thread)
        } else {
            None
        };
        let packs = copy_packs(&start.packs, &dir.join("level").join("datapacks"));
        let meta_head = format!(
            "{{\"format\":1,\"minecraft\":\"{}\",\"soulshale\":\"{}\",\"seed\":{},\
             \"day_time\":{},\"game_time\":{},\"weather\":\"{}\",\"difficulty\":\"{}\",\
             \"server\":{server},\"settings\":{},\"datapacks\":{packs}",
            soulshale_data::version::VERSION_ID,
            env!("CARGO_PKG_VERSION"),
            start.seed,
            start.day_time,
            start.game_time,
            start.weather,
            start.difficulty,
            start.settings
        );
        soulshale_platform::fs::write(dir.join("meta.json"), format!("{meta_head}}}\n"))
            .map_err(|e| e.to_string())?;
        let file = soulshale_platform::fs::File::create(dir.join("packets.jsonl"))
            .map_err(|e| e.to_string())?;
        let session = Session {
            dir,
            out: BufWriter::new(file),
            tick: 0,
            players: Vec::new(),
            bedrock: Vec::new(),
            joins: 0,
            meta_head,
            marks: Vec::new(),
            activity: Activity::default(),
            positions: Vec::new(),
            moved_tick: None,
            interventions: None,
            own_interventions: None,
            untracked: None,
            resume: None,
            checkpointed: None,
            last_untracked: None,
            operators: Vec::new(),
            packs_applied: start.packs_applied,
        };
        Ok((session, converting))
    }

    /// Writes `meta.json` with the ticks, marks and activity so far (replaced atomically).
    fn write_meta(&self, ended: bool) {
        let a = &self.activity;
        let mut meta = format!(
            "{},\"ticks\":{},\"ended\":{ended},\"marked\":{},\"marks\":[",
            self.meta_head,
            self.tick,
            !self.marks.is_empty()
        );
        for (i, (tick, note)) in self.marks.iter().enumerate() {
            let _ = write!(
                meta,
                "{}{{\"tick\":{tick},\"note\":{}}}",
                if i == 0 { "" } else { "," },
                serde_json::Value::String(note.clone())
            );
        }
        let _ = writeln!(
            meta,
            "],\"activity\":{{\"score\":{},\"digging\":{},\"block_uses\":{},\"item_uses\":{},\
             \"entities\":{},\"inventory\":{},\"commands\":{},\"moving_ticks\":{}}},\
             \"bedrock_players\":{}}}",
            a.score(),
            a.digging,
            a.block_uses,
            a.item_uses,
            a.entities,
            a.inventory,
            a.commands,
            a.moving_ticks,
            serde_json::Value::from(self.bedrock.clone())
        );
        let tmp = self.dir.join("meta.json.tmp");
        if let Err(e) = soulshale_platform::fs::write(&tmp, meta)
            .and_then(|()| soulshale_platform::fs::rename(&tmp, self.dir.join("meta.json")))
        {
            log::warn!("Cannot write {}/meta.json: {e}", self.dir.display());
        }
    }

    /// A move of `player` (body starting with its position): a tick with movement when the
    /// position changed (the client also repeats an unchanged one).
    fn moved(&mut self, player: &str, body: &[u8]) {
        let mut pos = [0.0; 3];
        for (i, p) in pos.iter_mut().enumerate() {
            let Some(b) = body
                .get(i * 8..i * 8 + 8)
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
            else {
                return;
            };
            *p = f64::from_be_bytes(b);
        }
        match self.positions.iter_mut().find(|p| p.0 == player) {
            Some((_, last)) => {
                let d = (0..3).map(|i| (pos[i] - last[i]).abs()).fold(0.0, f64::max);
                if d > 1.0e-3 {
                    *last = pos;
                    self.moved_tick = Some(self.tick);
                }
            }
            None => self.positions.push((player.to_owned(), pos)),
        }
    }

    /// Writes an `untracked` entry for this tick, unless the last one was the same.
    fn untracked(&mut self, kind: Untracked, what: &str, player: Option<&str>) {
        let mut line = format!(
            "{{\"tick\":{},\"untracked\":{},\"kind\":\"{}\"",
            self.tick,
            serde_json::Value::String(what.to_owned()),
            kind.name()
        );
        if let Some(p) = player {
            let _ = write!(line, ",\"player\":\"{p}\"");
        }
        line.push('}');
        self.resume.get_or_insert(self.tick + 1);
        self.last_untracked = Some(self.tick);
        if self.untracked.as_deref() != Some(line.as_str()) {
            self.write(&line);
            self.untracked = Some(line);
        }
    }

    fn write(&mut self, line: &str) {
        let _ = self
            .out
            .write_all(line.as_bytes())
            .and_then(|()| self.out.write_all(b"\n"));
    }

    /// Writes the leaves of recorded players that are no longer in the world.
    fn leaves(&mut self, entities: &Entities) {
        let tick = self.tick;
        let mut gone = Vec::new();
        self.players.retain(|(id, _, anonymous)| {
            let here = entities.all_players().any(|(p, _)| p == *id);
            if !here {
                gone.push(format!("{{\"tick\":{tick},\"leave\":\"{anonymous}\"}}"));
            }
            here
        });
        for line in gone {
            self.write(&line);
        }
    }

    /// `command` as a session keeps it ([`COMMANDS`], player names anonymous), or `None`.
    fn anonymous_command(&self, command: &str, entities: &Entities) -> Option<String> {
        let command = command.trim().trim_start_matches('/');
        if !kept_command(command) {
            return None;
        }
        let names: Vec<(&str, String)> = entities
            .all_players()
            .map(|(id, p)| {
                let anonymous = self
                    .players
                    .iter()
                    .find(|r| r.0 == id)
                    .map_or_else(|| "none".to_owned(), |r| r.2.clone());
                (p.profile.name.as_str(), anonymous)
            })
            .collect();
        let mut out = String::with_capacity(command.len());
        let mut rest = command;
        while !rest.is_empty() {
            let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let start = rest.chars().next().is_some_and(is_name);
            let len = rest
                .find(|c: char| is_name(c) != start)
                .unwrap_or(rest.len());
            let (part, tail) = rest.split_at(len);
            match names
                .iter()
                .find(|n| start && n.0.eq_ignore_ascii_case(part))
            {
                Some((_, anonymous)) => out.push_str(anonymous),
                None => out.push_str(part),
            }
            rest = tail;
        }
        Some(out)
    }

    /// The stable reference of the entity with `network_id`.
    fn reference_by_network_id(&self, network_id: i32, entities: &Entities) -> String {
        if let Some(p) = self.players.iter().find(|p| p.1 == network_id) {
            return p.2.clone();
        }
        entities
            .by_network_id(network_id)
            .and_then(|id| entities.store.get(id))
            .map_or_else(|| "none".to_owned(), |e| uuid_reference(e.uuid()))
    }

    /// The stable reference of the entity with `uuid`.
    fn reference_by_uuid(&self, uuid: u128, entities: &Entities) -> String {
        for (id, _, anonymous) in &self.players {
            if entities.store.get(*id).is_some_and(|e| e.uuid() == uuid) {
                return anonymous.clone();
            }
        }
        if entities.player_by_uuid(uuid).is_some() {
            // A player that is not recorded (another world): no UUID of a player is written.
            return "none".to_owned();
        }
        uuid_reference(uuid)
    }
}

/// The state of a player as a join entry and a checkpoint keep it: `"pos"`, `"rot"`,
/// `"game_mode"`, `"food"`, `"inventory"` and `"edition"` (`java` or `bedrock`).
fn player_fields(
    pos: soulshale_base::Vec3,
    rot: soulshale_world::entity::Rotation,
    player: &PlayerData,
    bedrock: bool,
) -> String {
    let mut inventory = String::new();
    for slot in 0..=soulshale_game::inventory::OFFHAND {
        let stack = player.inventory.get(slot);
        if !stack.is_empty() {
            let item = soulshale_data::item::ItemId(stack.item).name();
            let _ = write!(
                inventory,
                "{}[{slot},\"{item}\",{}]",
                if inventory.is_empty() { "" } else { "," },
                stack.count
            );
        }
    }
    format!(
        "\"pos\":[{},{},{}],\"rot\":[{},{}],\"game_mode\":\"{}\",\"food\":{},\
         \"inventory\":[{inventory}],\"edition\":\"{}\"",
        json_f64(pos.x),
        json_f64(pos.y),
        json_f64(pos.z),
        json_f64(f64::from(rot.y_rot)),
        json_f64(f64::from(rot.x_rot)),
        player.game_mode.name(),
        player.survival.food.food_level,
        if bedrock { "bedrock" } else { "java" },
    )
}

/// Encodes the checkpoint's chunks as Anvil into `world` (`region/`, `entities/`, `poi/`);
/// the number of chunks and the bytes written.
fn write_checkpoint(
    codec: &soulshale_storage::AnvilCodec,
    chunks: Vec<soulshale_world::chunks::CheckpointChunk>,
    world: &Path,
) -> std::io::Result<(usize, u64)> {
    use soulshale_chunk::store::ChunkCodec as _;
    use soulshale_storage::region::RegionFile;
    use std::collections::btree_map::{BTreeMap, Entry};
    let folders = ["region", "entities", "poi"];
    for folder in folders {
        soulshale_platform::fs::create_dir_all(world.join(folder))?;
    }
    let mut files: BTreeMap<(usize, i32, i32), RegionFile> = BTreeMap::new();
    let (mut count, mut bytes) = (0, 0u64);
    for chunk in chunks {
        // Dropped as soon as it is encoded: the world thread copies a chunk it changes only
        // while this holds it.
        let chunk = chunk.into_chunk();
        let records = [
            Some(codec.encode(&chunk)?),
            (!chunk.entities.is_empty())
                .then(|| codec.encode_entities(&chunk))
                .transpose()?,
            chunk
                .poi
                .is_some()
                .then(|| codec.encode_poi(&chunk))
                .transpose()?,
        ];
        let pos = chunk.pos;
        drop(chunk);
        for (stream, record) in records.into_iter().enumerate() {
            let Some((_, record)) = record else {
                continue;
            };
            let key = (stream, pos.x >> 5, pos.z >> 5);
            let file = match files.entry(key) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    let path = world
                        .join(folders[stream])
                        .join(format!("r.{}.{}.mca", key.1, key.2));
                    let file = RegionFile::open(&path, true)?.ok_or_else(|| {
                        std::io::Error::other(format!("cannot create {}", path.display()))
                    })?;
                    e.insert(file)
                }
            };
            file.write_record(pos, &record)?;
            bytes += record.len() as u64;
        }
        count += 1;
    }
    for file in files.values_mut() {
        file.sync()?;
    }
    Ok((count, bytes))
}

/// The settings of `server.properties` and `soulshale.toml` that change the simulation, as
/// `meta.json` keeps them in `server`: the profile (a replay compares Soulshale's `vanilla`
/// profile with Vanilla on the same inputs; the others deviate by design) and the properties
/// Vanilla also has.
fn server_settings(config: &soulshale_config::Config) -> String {
    let p = &config.properties;
    serde_json::json!({
        "profile": config.profile.name(),
        "spawn_protection": p.spawn_protection,
        "op_permission_level": p.op_permission_level,
        "allow_flight": p.allow_flight,
        "force_gamemode": p.force_gamemode,
        "hardcore": p.hardcore,
        "max_chained_neighbor_updates": p.max_chained_neighbor_updates,
        "entity_broadcast_range_percentage": p.entity_broadcast_range_percentage,
        "max_world_size": p.max_world_size,
        "player_idle_timeout": p.player_idle_timeout,
        "rate_limit": p.rate_limit,
    })
    .to_string()
}

/// The root of a command line in lower case, without a namespace (at most 32 characters).
fn root(command: &str) -> String {
    let word = command
        .trim()
        .trim_start_matches('/')
        .split_whitespace()
        .next()
        .unwrap_or("");
    word.rsplit(':')
        .next()
        .unwrap_or(word)
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '"' && *c != '\\')
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn uuid_reference(uuid: u128) -> String {
    format!("uuid:{uuid:032x}")
}

/// A float as JSON (non-finite values as 0).
fn json_f64(v: f64) -> String {
    if v.is_finite() {
        format!("{v:?}")
    } else {
        "0.0".to_owned()
    }
}

/// `YYYY-MM-DD_HH-MM-SS` in UTC.
pub(crate) fn utc_name(time: soulshale_platform::time::SystemTime) -> String {
    let secs = time
        .duration_since(soulshale_platform::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}-{:02}-{:02}",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}
