//! The replay viewer (`debug.replay-library`, `/soulshale replay`): plays a session
//! recording (`session_recording.rs`) again in a world of its own, so people can watch it.
//!
//! `load` copies the recording's world snapshot into the extra world `replay` (with the
//! recorded seed, so chunks outside the snapshot generate as on the recorded server) and
//! freezes the server's ticks; `play` lets them run. Every server tick then plays one recorded
//! tick the way `cargo xtask parity replay` does (`soulshale-test/src/session.rs`): the recorded players
//! join as in-process players (`p0`, `p1`, ... with default skins) at their tick with their
//! recorded state, accept the server's teleports and send their recorded packets, and their
//! commands run as `execute as <player> at <player> run ...`. The server computes everything
//! else itself (the `vanilla` profile of the viewer server), and what viewers see is what it
//! computed. A player that left the recording leaves the server.
//!
//! `pause` and `speed` are the server's `tick freeze` and `tick rate`; `seek` forward sprints
//! (`tick sprint`), back it loads the recording again and sprints from its start, then pauses.
//! The library holds one folder per recording (`<port>[-<world>]-<start>/` with `world/`, `meta.json`,
//! `packets.jsonl` and, optionally (from a tool that checked the recording against Vanilla), `info.json`: `source`, `start`, `players`,
//! `ticks`, `packets`, `verdict`, `divergence_tick`, `marked`).
//!
//! Bedrock players (`bedrock_players` of `meta.json`, or recognised by
//! [`crate::session_recording::bedrock_players`]) replay their recorded packets like the
//! others, but are shown as Bedrock players: a comparison with Java Vanilla leaves them out.
//!
//! Viewers watch in creative mode and cannot change anything (`replay_guard.rs`).
//! Their hotbar holds the control items (play/pause, slower, faster, back, forward, the
//! divergence, follow a player, the recordings, info), which the viewer sets again every
//! second with the state in their names and lore; the recordings menu lists the library with
//! a filter by source server and for divergent recordings.
#![allow(
    clippy::cast_possible_truncation,
    reason = "statistics, timings and test data: counts and durations stay far below 2^52 and the target ranges"
)]

use soulshale_base::jcast;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use soulshale_protocol::text::{Color, Component, NamedColor};

use super::Server;
use crate::world::WorldId;
use soulshale_game::item::ItemStack;

#[path = "replay/playback.rs"]
mod playback;
#[path = "replay/viewer_ui.rs"]
mod viewer_ui;

/// The folder (in the server folder) and name of the replay world.
const WORLD: &str = "replay";
const DIMENSION: &str = "minecraft:replay";
/// Recorded ticks the replay runs on after the last entry (`session::TAIL`).
const TAIL: u64 = 20;
/// The eye height of a standing player.
const EYE: f64 = 1.62;
/// Ticks `seek divergence` stops before the first divergence a check found (`info.json`).
const BEFORE_DIVERGENCE: u64 = 100;
/// Recordings `list` shows.
const LISTED: usize = 20;

/// The viewer of one server.
#[derive(Default)]
pub(crate) struct Viewer {
    state: State,
    /// What each viewer sees of the viewer, by UUID.
    viewers: HashMap<u128, ViewerUi>,
    /// The positions of the viewers in the replay world while it loads again (seek back).
    keep: Vec<(String, [f64; 3])>,
    /// A seek of the hotbar while playing: it plays on where it stops.
    resume: bool,
    /// The hotbars are set again next tick.
    dirty: bool,
}

/// One viewer's settings of the menus and the hotbar.
#[derive(Default)]
struct ViewerUi {
    /// The recordings page (from 1).
    page: usize,
    /// The source server the recordings menu shows (`None`: all).
    source: Option<String>,
    /// The recordings menu shows only recordings a check found divergent.
    divergent: bool,
    /// The recorded player the viewer follows.
    follow: Option<String>,
    /// The server tick of its last control click (one right click comes as two packets).
    last_use: u64,
    /// It may control the replay (the permission of `/soulshale replay`); others only watch,
    /// follow and read the info.
    control: bool,
}

// The control items of the hotbar, by slot.
const PLAY: &str = "minecraft:lime_dye";
const PAUSE: &str = "minecraft:orange_dye";
const SLOWER: &str = "minecraft:feather";
const FASTER: &str = "minecraft:sugar";
const BACK: &str = "minecraft:arrow";
const FORWARD: &str = "minecraft:spectral_arrow";
const DIVERGENCE: &str = "minecraft:nether_star";
const FOLLOW: &str = "minecraft:compass";
const LIBRARY_ITEM: &str = "minecraft:book";
const INFO: &str = "minecraft:clock";
const CONTROLS: [&str; 10] = [
    PLAY,
    PAUSE,
    SLOWER,
    FASTER,
    BACK,
    FORWARD,
    DIVERGENCE,
    FOLLOW,
    LIBRARY_ITEM,
    INFO,
];
/// The speeds of slower and faster.
const SPEEDS: [f32; 9] = [0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
/// Ticks of a seek with the hotbar, and with sneaking.
const STEP: u64 = 200;
const SNEAK_STEP: u64 = 1200;
/// Recordings on a page of the recordings menu (five rows; the sixth holds the buttons).
const PAGE_SLOTS: usize = 45;
const PREV_SLOT: usize = 45;
const SOURCE_SLOT: usize = 47;
const DIVERGENT_SLOT: usize = 48;
const PAGE_SLOT: usize = 49;
const STOP_SLOT: usize = 51;
const NEXT_SLOT: usize = 53;
const LOAD_SLOT: usize = 11;
const LOAD_DIVERGENCE_SLOT: usize = 15;
const BACK_SLOT: usize = 22;
const UNFOLLOW_SLOT: usize = 26;

/// Whether `item` (an item id) is one of the viewer's control items.
pub(crate) fn is_control_item(item: &str) -> bool {
    let bare = |s: &str| s.strip_prefix("minecraft:").unwrap_or(s).to_owned();
    CONTROLS.iter().any(|c| bare(c) == bare(item))
}

/// An item of the viewer's hotbar or menus: `name` and `lore` as shown (not italic).
fn item(id: &str, count: i32, name: Component, lore: Vec<Component>, glint: bool) -> ItemStack {
    use soulshale_nbt::{Compound, List, Tag};
    let mut components = Compound::new();
    components.insert("minecraft:custom_name", name.italic(false).to_nbt());
    if !lore.is_empty() {
        let lines = lore.into_iter().map(|l| l.italic(false).to_nbt()).collect();
        components.insert("minecraft:lore", Tag::List(List(lines)));
    }
    if glint {
        components.insert("minecraft:enchantment_glint_override", Tag::Byte(1));
    }
    let mut c = Compound::new();
    c.insert("id", Tag::String(id.to_owned()));
    c.insert("count", Tag::Int(count.clamp(1, 64)));
    c.insert("components", Tag::Compound(components));
    soulshale_game::item_nbt::stack_from_nbt(&c)
}

fn gray(s: impl Into<String>) -> Component {
    text(s, NamedColor::Gray)
}

/// The recorded tick `seek divergence` stops at for the divergence `d` (a scenario tick).
fn before_divergence(d: u64) -> u64 {
    // Scenario ticks count from 1 at the snapshot.
    d.saturating_sub(1).saturating_sub(BEFORE_DIVERGENCE)
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    /// The last replay's players leave its world; then it is unloaded and `next` loads.
    Clearing {
        world: WorldId,
        next: Option<(Recording, Option<u64>)>,
        ticks: u32,
    },
    /// The replay world opens; then the replay starts, paused (or sprints to `seek`).
    Opening {
        recording: Recording,
        world: WorldId,
        seek: Option<u64>,
    },
    Running(Replay),
}

struct Replay {
    recording: Recording,
    world: WorldId,
    /// The next recorded tick to play.
    tick: u64,
    /// The next entry to play.
    next: usize,
    bots: Vec<Bot>,
    /// `seek`: pause when the replay reaches this tick.
    pause_at: Option<u64>,
    ended: bool,
}

struct Bot {
    name: String,
    uuid: u128,
    /// `None` once the player left.
    tx: Option<Arc<soulshale_protocol::InboundSender>>,
    loaded: bool,
}

/// A recording of the library.
#[derive(Clone)]
struct Recording {
    id: String,
    dir: PathBuf,
    info: Info,
    meta: serde_json::Value,
    entries: Vec<Entry>,
}

/// What the library knows of a recording (`info.json`, else read from its files).
#[derive(Clone, Default)]
struct Info {
    source: String,
    start: String,
    players: usize,
    ticks: u64,
    packets: u64,
    verdict: Option<String>,
    /// The scenario tick of the first divergence (recorded tick + 1).
    divergence: Option<u64>,
    marked: bool,
    /// The anonymous ids of the Bedrock players.
    bedrock: Vec<String>,
}

#[derive(Clone)]
enum Entry {
    Join {
        tick: u64,
        name: String,
        pos: [f64; 3],
        rot: [f32; 2],
        game_mode: String,
        food: Option<i32>,
        inventory: Vec<(usize, String, i32)>,
    },
    Packet {
        tick: u64,
        player: String,
        packet: String,
        data: Vec<u8>,
        target: Option<String>,
    },
    Command {
        tick: u64,
        player: String,
        command: String,
    },
    Leave {
        tick: u64,
        name: String,
    },
}

impl Entry {
    fn tick(&self) -> u64 {
        match self {
            Entry::Join { tick, .. }
            | Entry::Packet { tick, .. }
            | Entry::Command { tick, .. }
            | Entry::Leave { tick, .. } => *tick,
        }
    }
}

/// A connection nobody reads: the replayed players' clients.
struct Discard;

impl soulshale_game::player::sink::PacketSink for Discard {
    fn send_body(&self, _: Vec<u8>) -> bool {
        true
    }
    fn send_shared(&self, _: &Arc<soulshale_protocol::SharedPacket>) -> bool {
        true
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

fn text(s: impl Into<String>, color: NamedColor) -> Component {
    Component::text(s).color(Color::Named(color))
}

fn line(parts: Vec<Component>) -> Component {
    let mut out = Component::text("");
    for p in parts {
        out = out.append(p);
    }
    out
}

/// `mm:ss` (or `h:mm:ss`) of a tick count.
fn clock(ticks: u64) -> String {
    let s = ticks / 20;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A tick of `seek`: ticks, `mm:ss` or `h:mm:ss`.
fn parse_time(s: &str) -> Option<u64> {
    if !s.contains(':') {
        return s.parse().ok();
    }
    let mut secs = 0u64;
    for part in s.split(':') {
        secs = secs.checked_mul(60)?.checked_add(part.parse().ok()?)?;
    }
    secs.checked_mul(20)
}

/// The short English help of `/soulshale replay`.
pub(crate) fn help() -> Vec<Component> {
    use soulshale_protocol::text::style;
    let rows = [
        ("list", "Recordings, newest first"),
        ("load <n|id>", "Load a recording"),
        ("play", "Play"),
        ("pause", "Pause the ticks"),
        ("speed <x>", "Speed, 0.05 to 50"),
        ("seek <time>", "Jump to a tick or mm:ss"),
        ("follow <player>", "Follow a player"),
        ("info", "The loaded recording"),
        ("stop", "End the replay"),
    ];
    let mut out = vec![
        style::header(Component::text("Replay viewer")),
        style::text(Component::text("Watch recorded sessions in creative mode;")),
        style::text(Component::text(
            "the hotbar and its menus control the replay.",
        )),
    ];
    for (usage, what) in rows {
        let (action, arguments) = usage.split_once(' ').unwrap_or((usage, ""));
        out.push(style::help_entry(
            &format!("/soulshale replay {action}"),
            arguments,
            Component::text(what),
            None,
        ));
    }
    out
}

impl Info {
    fn read(dir: &Path) -> Info {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // `<port>-<start>`, or `<port>-<world>-<start>` of a server whose worlds record apart.
        let (source, start) = match name.split_once('-') {
            Some((port, rest)) if port.chars().all(|c| c.is_ascii_digit()) => {
                match rest.split_once('-') {
                    Some((world, start)) if world.starts_with(|c: char| c.is_ascii_lowercase()) => {
                        (format!("{port}/{world}"), start.to_owned())
                    }
                    _ => (port.to_owned(), rest.to_owned()),
                }
            }
            _ => (String::new(), name.clone()),
        };
        let mut info = Info {
            source,
            start,
            ..Info::default()
        };
        let json: Option<serde_json::Value> =
            soulshale_platform::fs::read_to_string(dir.join("info.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
        if let Some(j) = json {
            match &j["source"] {
                serde_json::Value::String(s) => info.source.clone_from(s),
                serde_json::Value::Number(n) => info.source = n.to_string(),
                _ => {}
            }
            info.players = j["players"].as_u64().unwrap_or(0) as usize;
            info.ticks = j["ticks"].as_u64().unwrap_or(0);
            info.packets = j["packets"].as_u64().unwrap_or(0);
            info.verdict = j["verdict"].as_str().map(str::to_owned);
            info.divergence = j["divergence_tick"].as_u64();
            info.marked = j["marked"].as_bool().unwrap_or(false);
        } else {
            // Not indexed yet: counted from the packets.
            let text = soulshale_platform::fs::read_to_string(dir.join("packets.jsonl"))
                .unwrap_or_default();
            for l in text.lines() {
                if l.contains("\"join\"") {
                    info.players += 1;
                } else {
                    info.packets += 1;
                }
                if let Some(t) = l
                    .strip_prefix("{\"tick\":")
                    .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
                    .and_then(|t| t.parse::<u64>().ok())
                {
                    info.ticks = info.ticks.max(t);
                }
            }
        }
        if dir.join("marked").exists() || dir.join("keep").exists() {
            info.marked = true;
        }
        let meta: Option<serde_json::Value> =
            soulshale_platform::fs::read_to_string(dir.join("meta.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
        info.bedrock = meta
            .as_ref()
            .and_then(|m| m["bedrock_players"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_owned))
            .collect();
        info
    }
}

/// Length of a recording's start time (`2026-01-02_03-04-05`).
const START_LEN: usize = 19;

/// The recordings of the library, newest first.
fn library(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = soulshale_platform::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().join("packets.jsonl").is_file() && e.path().join("world").is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    // `<port>[-<world>]-<start>`: newest start first.
    out.sort_by(|a, b| {
        let start = |s: &str| {
            s.get(s.len().saturating_sub(START_LEN)..)
                .unwrap_or(s)
                .to_owned()
        };
        start(&b.0).cmp(&start(&a.0)).then(b.0.cmp(&a.0))
    });
    out
}

impl Recording {
    fn load(id: String, dir: PathBuf) -> Result<Recording, String> {
        let read = |name: &str| {
            soulshale_platform::fs::read_to_string(dir.join(name))
                .map_err(|e| format!("{name}: {e}"))
        };
        let meta: serde_json::Value =
            serde_json::from_str(&read("meta.json")?).map_err(|e| format!("meta.json: {e}"))?;
        let mut entries = Vec::new();
        let packets = read("packets.jsonl")?;
        for l in packets.lines() {
            // The last line of a recording that was cut may be incomplete.
            let Ok(e) = serde_json::from_str::<serde_json::Value>(l) else {
                continue;
            };
            let Some(tick) = e["tick"].as_u64() else {
                continue;
            };
            let s = |k: &str| e[k].as_str().map(str::to_owned);
            // A bot's name goes into the viewer's commands: only what a player name may be.
            if s("join").is_some_and(|n| {
                n.is_empty()
                    || n.len() > 16
                    || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }) {
                continue;
            }
            let entry = if let Some(name) = s("join") {
                let f = |v: &serde_json::Value, i: usize| v[i].as_f64().unwrap_or(0.0);
                Entry::Join {
                    tick,
                    name,
                    pos: [f(&e["pos"], 0), f(&e["pos"], 1), f(&e["pos"], 2)],
                    rot: [jcast::d2f(f(&e["rot"], 0)), jcast::d2f(f(&e["rot"], 1))],
                    game_mode: s("game_mode").unwrap_or_else(|| "survival".to_owned()),
                    food: e["food"].as_i64().and_then(|f| i32::try_from(f).ok()),
                    inventory: e["inventory"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|i| {
                            Some((
                                usize::try_from(i[0].as_u64()?).ok()?,
                                i[1].as_str()?.to_owned(),
                                i32::try_from(i[2].as_i64()?).ok()?,
                            ))
                        })
                        .collect(),
                }
            } else if let Some(name) = s("leave") {
                Entry::Leave { tick, name }
            } else if let (Some(player), Some(command)) = (s("player"), s("command")) {
                Entry::Command {
                    tick,
                    player,
                    command,
                }
            } else if let (Some(player), Some(packet), Some(data)) =
                (s("player"), s("packet"), s("data"))
            {
                let Some(data) = from_hex(&data) else {
                    continue;
                };
                Entry::Packet {
                    tick,
                    player,
                    packet,
                    data,
                    target: s("target"),
                }
            } else {
                continue;
            };
            entries.push(entry);
        }
        if !entries.iter().any(|e| matches!(e, Entry::Join { .. })) {
            return Err("no player joined in it".to_owned());
        }
        let mut info = Info::read(&dir);
        // Also the Bedrock players of a recording from before `bedrock_players`.
        info.bedrock = crate::session_recording::bedrock_players(&packets);
        Ok(Recording {
            id,
            dir,
            info,
            meta,
            entries,
        })
    }

    /// The last recorded tick the replay plays.
    fn end(&self) -> u64 {
        self.entries.last().map_or(0, Entry::tick) + TAIL
    }

    /// The recorded tick just before the first divergence, if a check found one.
    fn before_divergence(&self) -> Option<u64> {
        // Scenario ticks count from 1 at the snapshot.
        self.info.divergence.map(before_divergence)
    }
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The world of the replay: its folder holds the snapshot of `recording`, a fresh copy.
fn prepare_folder(
    server: &Server,
    recording: &Recording,
) -> Result<crate::worlds::WorldSpec, String> {
    let folder = server.dir.join(WORLD);
    if folder.exists() {
        soulshale_platform::fs::remove_dir_all(&folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    soulshale_platform::fs::create_dir_all(&folder)
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    let spec = crate::worlds::WorldSpec {
        name: WORLD.to_owned(),
        environment: crate::dimensions::Environment::Normal,
        generator: "normal".to_owned(),
        seed: recording.meta["seed"].as_i64(),
        generate_structures: true,
        dimension_type: None,
        spawn: None,
        base: String::new(),
    };
    let generator = spec.generator_json(server.factory.packs.as_deref(), &server.world_gen)?;
    crate::world_setup::WorldGen::create_single(
        &folder,
        (DIMENSION, spec.environment.kind()),
        generator.as_ref(),
        spec.seed.unwrap_or(0),
        true,
    )
    .map_err(|e| e.to_string())?;
    let target = soulshale_storage::dimension_dir(&folder, DIMENSION);
    for part in ["region", "entities", "poi"] {
        copy_dir(&recording.dir.join("world").join(part), &target.join(part))
            .map_err(|e| format!("copying the snapshot: {e}"))?;
    }
    Ok(spec)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    soulshale_platform::fs::create_dir_all(to)?;
    let entries = match soulshale_platform::fs::read_dir(from) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            soulshale_platform::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}
