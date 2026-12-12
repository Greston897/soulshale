//! Trimming barely visited chunks (`/soulshale trim`, `soulshale trim`): chunks players only
//! passed by are removed to save disk space; they are generated again, the same, when someone
//! comes back.
//!
//! - [`rules`] judges a chunk by its records: time players spent near it (`InhabitedTime`),
//!   block entities and entities players made or used, unknown data.
//! - [`Protected`] keeps the chunks around places of players (respawn points, last positions,
//!   death locations, lit portals, lodestones), the world spawn and players online.
//! - [`run::scan`] makes a [`Plan`] without changing anything; [`run::apply`] trims region by
//!   region: it reads the chunks again, judges them again, writes them to the undo store
//!   ([`trash`]) durably, removes them where the world did not save them meanwhile
//!   ([`watch`]) and compacts the region files ([`ChunkStore::compact`]); [`run::undo`] puts
//!   them back where no chunk was generated since.
//!
//! [`ChunkStore::compact`]: soulshale_chunk::store::ChunkStore::compact

pub mod rules;
pub mod run;
pub mod trash;
pub mod watch;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_nbt::Tag;

pub use rules::Rules;
pub use run::{Guard, Offline, Target};
pub use watch::{Watch, WatchedStore};

/// The folder of the undo stores, in the server folder.
pub const DIR: &str = "trim";

/// Why a chunk is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Keep {
    /// Players spent more time near it than the limit.
    Inhabited,
    /// A block entity players made or used (signs, containers with items, ...).
    BlockEntity,
    /// An entity players made, named, tamed, leashed or left (items, frames, boats, ...).
    Entity,
    /// Near a place of players: a respawn point, last position or death location, a lit
    /// portal, a lodestone.
    Protected,
    /// Near the world spawn.
    Spawn,
    /// A player is near it, or it is loaded.
    Player,
    /// It holds data this server does not know (plugins, mods, a newer version).
    UnknownData,
    /// A record of it could not be read.
    Unreadable,
}

impl Keep {
    /// Every reason, in the order shown.
    pub const ALL: [Keep; 8] = [
        Keep::Inhabited,
        Keep::BlockEntity,
        Keep::Entity,
        Keep::Protected,
        Keep::Spawn,
        Keep::Player,
        Keep::UnknownData,
        Keep::Unreadable,
    ];

    /// The key in plans.
    pub fn key(self) -> &'static str {
        match self {
            Keep::Inhabited => "inhabited",
            Keep::BlockEntity => "block_entity",
            Keep::Entity => "entity",
            Keep::Protected => "protected",
            Keep::Spawn => "spawn",
            Keep::Player => "player",
            Keep::UnknownData => "unknown_data",
            Keep::Unreadable => "unreadable",
        }
    }

    /// What it means, for operators.
    pub fn text(self) -> &'static str {
        match self {
            Keep::Inhabited => "players spent time there",
            Keep::BlockEntity => "blocks players placed or used (signs, filled containers, ...)",
            Keep::Entity => "entities of players (items, frames, boats, named or tamed mobs, ...)",
            Keep::Protected => "near respawn points, last positions, deaths, portals, lodestones",
            Keep::Spawn => "near the world spawn",
            Keep::Player => "a player is near or the chunk is loaded",
            Keep::UnknownData => "data of plugins or mods",
            Keep::Unreadable => "unreadable records (left alone)",
        }
    }

    fn from_key(key: &str) -> Option<Keep> {
        Keep::ALL.into_iter().find(|k| k.key() == key)
    }
}

/// What a trim keeps besides the [`Rules`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The rules for each chunk.
    pub rules: Rules,
    /// Chunks around places of players that stay (Chebyshev radius in chunks).
    pub protect_radius: i32,
    /// Chunks around the world spawn that stay.
    pub spawn_radius: i32,
}

/// The chunks that stay whatever they hold, with the reason.
#[derive(Clone, Debug, Default)]
pub struct Protected {
    chunks: FxHashMap<ChunkPos, Keep>,
}

impl Protected {
    /// Keeps the square of `radius` chunks around `center`.
    pub fn add(&mut self, center: ChunkPos, radius: i32, why: Keep) {
        let radius = radius.clamp(0, 64);
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                let pos = ChunkPos::new(center.x.saturating_add(dx), center.z.saturating_add(dz));
                self.chunks.entry(pos).or_insert(why);
            }
        }
    }

    /// Keeps the chunk of block `pos` and `radius` around it.
    pub fn add_block(&mut self, pos: [i32; 3], radius: i32, why: Keep) {
        self.add(ChunkPos::new(pos[0] >> 4, pos[2] >> 4), radius, why);
    }

    /// Why `pos` stays, if it does.
    pub fn get(&self, pos: ChunkPos) -> Option<Keep> {
        self.chunks.get(&pos).copied()
    }

    /// Protected chunks.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Whether nothing is protected.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }
}

fn floor_block(v: f64) -> i32 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "clamped to the world's coordinates first"
    )]
    let block = v.floor().clamp(-3.0e7, 3.0e7) as i32;
    block
}

/// A position compound or list of a player file: `{dimension, pos: [I; x, y, z]}`.
fn place(tag: Option<&Tag>) -> Option<(String, [i32; 3])> {
    let c = tag?.as_compound()?;
    let dimension = c.get("dimension").and_then(Tag::as_str)?.to_owned();
    match c.get("pos") {
        Some(Tag::IntArray(p)) if p.len() == 3 => Some((dimension, [p[0], p[1], p[2]])),
        _ => None,
    }
}

/// Protects the places of every player file of the world in `level_dir` in `dimension`: the
/// last position, the respawn point (bed, anchor) and the last death location.
pub fn protect_players(level_dir: &Path, dimension: &str, radius: i32, out: &mut Protected) {
    let dir = level_dir.join("players").join("data");
    let Ok(entries) = soulshale_platform::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "dat") {
            continue;
        }
        let Ok(Some(root)) = crate::files::read_gzip_nbt_or_old(&path) else {
            log::warn!(
                "Trim: cannot read {}; its places are not known",
                path.display()
            );
            continue;
        };
        let player_dimension = root
            .get("Dimension")
            .and_then(Tag::as_str)
            .unwrap_or("minecraft:overworld");
        if player_dimension == dimension
            && let Some(Tag::List(pos)) = root.get("Pos")
            && let [x, y, z] = &pos.0[..]
        {
            let block = |t: &Tag| match t {
                Tag::Double(v) => floor_block(*v),
                _ => 0,
            };
            out.add_block([block(x), block(y), block(z)], radius, Keep::Protected);
        }
        let mut places = vec![
            place(root.get("respawn")),
            place(root.get("LastDeathLocation")),
        ];
        // Before 1.21.5 the respawn point had tags of its own.
        if let (Some(x), Some(y), Some(z)) = (
            root.get("SpawnX").and_then(Tag::as_i64),
            root.get("SpawnY").and_then(Tag::as_i64),
            root.get("SpawnZ").and_then(Tag::as_i64),
        ) {
            let d = root
                .get("SpawnDimension")
                .and_then(Tag::as_str)
                .unwrap_or("minecraft:overworld");
            let int = |v: i64| i32::try_from(v).unwrap_or(0);
            places.push(Some((d.to_owned(), [int(x), int(y), int(z)])));
        }
        for (d, pos) in places.into_iter().flatten() {
            if d == dimension {
                out.add_block(pos, radius, Keep::Protected);
            }
        }
    }
}

/// Bytes of the region, entities and POI files of a dimension.
pub fn stored_bytes(dimension_dir: &Path) -> u64 {
    ["region", "entities", "poi"]
        .iter()
        .map(|folder| {
            soulshale_platform::fs::read_dir(dimension_dir.join(folder)).map_or(0, |entries| {
                entries
                    .filter_map(Result::ok)
                    .filter_map(|e| e.metadata().ok())
                    .filter(soulshale_platform::fs::Metadata::is_file)
                    .map(|m| m.len())
                    .sum::<u64>()
            })
        })
        .sum()
}

/// How a trim goes on: stopped and paused from outside, progress for status lines.
#[derive(Debug, Default)]
pub struct Control {
    /// Ends the scan or trim after the region in progress.
    pub stop: AtomicBool,
    /// Holds it after the region in progress.
    pub paused: AtomicBool,
    /// Regions done and in total.
    pub regions_done: AtomicU64,
    /// Regions in total.
    pub regions_total: AtomicU64,
    /// Chunks looked at.
    pub chunks_seen: AtomicU64,
    /// Chunks removed.
    pub removed: AtomicU64,
    /// Bytes the region files shrank by.
    pub freed: AtomicU64,
}

impl Control {
    /// Whether it should end.
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// The chunks of one region a trim removes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionPlan {
    /// Region x and z.
    pub region: (i32, i32),
    /// Its chunks to remove.
    pub chunks: Vec<ChunkPos>,
    /// Bytes of their records.
    pub bytes: u64,
}

/// What a scan found: the chunks to remove by region, and what it kept and why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The dimension.
    pub dimension: String,
    /// Chunks looked at.
    pub scanned: u64,
    /// Chunks kept by reason.
    pub kept: Vec<(Keep, u64)>,
    /// The regions with chunks to remove.
    pub regions: Vec<RegionPlan>,
}

impl Plan {
    /// Chunks to remove.
    pub fn chunks(&self) -> u64 {
        self.regions.iter().map(|r| r.chunks.len() as u64).sum()
    }

    /// Bytes of their records (what the files shrink by, about).
    pub fn bytes(&self) -> u64 {
        self.regions.iter().map(|r| r.bytes).sum()
    }

    /// The regions with the most chunks to remove, most first.
    pub fn biggest(&self, n: usize) -> Vec<&RegionPlan> {
        let mut list: Vec<&RegionPlan> = self.regions.iter().collect();
        list.sort_by_key(|r| std::cmp::Reverse(r.chunks.len()));
        list.truncate(n);
        list
    }

    /// As JSON for `run.json`.
    pub fn to_json(&self) -> serde_json::Value {
        let kept: serde_json::Map<String, serde_json::Value> = self
            .kept
            .iter()
            .map(|(k, n)| (k.key().to_owned(), (*n).into()))
            .collect();
        let regions: Vec<serde_json::Value> = self
            .regions
            .iter()
            .map(|r| {
                let chunks: Vec<[i32; 2]> = r.chunks.iter().map(|c| [c.x, c.z]).collect();
                serde_json::json!({
                    "x": r.region.0,
                    "z": r.region.1,
                    "bytes": r.bytes,
                    "chunks": chunks,
                })
            })
            .collect();
        serde_json::json!({
            "dimension": self.dimension,
            "scanned": self.scanned,
            "kept": kept,
            "regions": regions,
        })
    }

    /// From [`Plan::to_json`].
    ///
    /// # Errors
    /// When the JSON is no plan.
    pub fn from_json(value: &serde_json::Value) -> io::Result<Plan> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a trim plan");
        let int = |v: &serde_json::Value| {
            v.as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(bad)
        };
        let mut plan = Plan {
            dimension: value
                .get("dimension")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(bad)?
                .to_owned(),
            scanned: value
                .get("scanned")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            ..Plan::default()
        };
        if let Some(kept) = value.get("kept").and_then(serde_json::Value::as_object) {
            for (key, n) in kept {
                if let (Some(k), Some(n)) = (Keep::from_key(key), n.as_u64()) {
                    plan.kept.push((k, n));
                }
            }
            plan.kept.sort_unstable();
        }
        for r in value
            .get("regions")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(bad)?
        {
            let mut chunks = Vec::new();
            for c in r
                .get("chunks")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(bad)?
            {
                let pair = c.as_array().ok_or_else(bad)?;
                let (Some(x), Some(z)) = (pair.first(), pair.get(1)) else {
                    return Err(bad());
                };
                chunks.push(ChunkPos::new(int(x)?, int(z)?));
            }
            plan.regions.push(RegionPlan {
                region: (
                    int(r.get("x").ok_or_else(bad)?)?,
                    int(r.get("z").ok_or_else(bad)?)?,
                ),
                chunks,
                bytes: r
                    .get("bytes")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            });
        }
        Ok(plan)
    }
}
