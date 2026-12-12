//! Player data files: `<world>/players/data/<uuid>.dat` (26.x layout), gzip-compressed named NBT in Vanilla's
//! layout, so worlds stay interchangeable with Vanilla.
//!
//! The server writes what it keeps of a player from its live state; fields it does not handle
//! are kept from the existing file when it is saved again.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_nbt::{Compound, List, Tag};

use crate::files;
use crate::writer::FileWriter;

/// The persisted state of one player.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerData {
    /// `Pos`.
    pub pos: [f64; 3],
    /// `Rotation`: yaw, pitch.
    pub rotation: [f32; 2],
    /// `OnGround`.
    pub on_ground: bool,
    /// `Dimension`, e.g. `minecraft:overworld`.
    pub dimension: String,
    /// `playerGameType`.
    pub game_mode: i32,
    /// Fields of the file this server does not handle yet.
    pub other: Compound,
}

impl Default for PlayerData {
    fn default() -> Self {
        PlayerData {
            pos: [0.0; 3],
            rotation: [0.0; 2],
            on_ground: false,
            dimension: "minecraft:overworld".to_owned(),
            game_mode: 0,
            other: Compound::new(),
        }
    }
}

/// The JSON files Vanilla keeps per player next to the data files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonFile {
    /// `players/stats/<uuid>.json` (`ServerStatsCounter`).
    Stats,
    /// `players/advancements/<uuid>.json` (`PlayerAdvancements`).
    Advancements,
}

impl JsonFile {
    fn dir(self) -> &'static str {
        match self {
            JsonFile::Stats => "stats",
            JsonFile::Advancements => "advancements",
        }
    }
}

/// Player data files of one world. With a [`FileWriter`], [`update`](Self::update) writes in
/// the background; a load of a player with queued writes waits for them.
#[derive(Clone, Debug)]
pub struct PlayerDataStore {
    dir: PathBuf,
    writer: Option<FileWriter>,
    /// Queued writes per player.
    pending: Arc<Mutex<FxHashMap<u128, u32>>>,
    /// Players whose join has read or is about to read their data ([`joining`](Self::joining)):
    /// [`merge_offline`](Self::merge_offline) refuses them.
    joining: Arc<Mutex<FxHashSet<u128>>>,
    /// The play times and names of the online players ([`joined`](Self::joined)), written
    /// with each change of their files.
    online: Arc<Mutex<FxHashMap<u128, (PlayTimes, String)>>>,
    /// Whose keys the play times are written in.
    keys: PlayTimeKeys,
}

/// Marks a player as joining until dropped ([`PlayerDataStore::joining`]).
#[derive(Debug)]
pub struct Joining {
    set: Arc<Mutex<FxHashSet<u128>>>,
    uuid: u128,
}

impl Drop for Joining {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.uuid);
    }
}

impl PlayerDataStore {
    /// The store in `<level_dir>/players/data`; writes run on the calling thread.
    pub fn new(level_dir: &Path) -> PlayerDataStore {
        PlayerDataStore {
            dir: level_dir.join("players").join("data"),
            writer: None,
            pending: Arc::default(),
            joining: Arc::default(),
            online: Arc::default(),
            keys: PlayTimeKeys::default(),
        }
    }

    /// Writes the play times in `keys` from now on.
    #[must_use]
    pub fn with_play_time_keys(mut self, keys: PlayTimeKeys) -> PlayerDataStore {
        self.keys = keys;
        self
    }

    /// Writes through `writer` from now on.
    #[must_use]
    pub fn with_writer(mut self, writer: FileWriter) -> PlayerDataStore {
        self.writer = Some(writer);
        self
    }

    fn path(&self, uuid: u128) -> PathBuf {
        self.dir.join(format!("{}.dat", uuid_string(uuid)))
    }

    /// Loads a player's data (from `<uuid>.dat_old` if `<uuid>.dat` is missing or damaged,
    /// like Vanilla). `Ok(None)` if the player has none; a damaged file is an error.
    pub fn load(&self, uuid: u128) -> io::Result<Option<PlayerData>> {
        let queued = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&uuid);
        if queued && let Some(writer) = &self.writer {
            writer.flush();
        }
        Ok(files::read_gzip_nbt_or_old(&self.path(uuid))?.map(PlayerData::from_nbt))
    }

    /// Saves a player's data like Vanilla: atomically, the previous file kept as
    /// `<uuid>.dat_old`.
    pub fn save(&self, uuid: u128, data: &PlayerData) -> io::Result<()> {
        files::write_gzip_nbt(&self.path(uuid), &data.to_nbt(), true)
    }

    /// Changes a player's file: reads it (keeping the fields this server does not handle),
    /// applies `change` and writes it, in the background when the store has a writer.
    pub fn update(&self, uuid: u128, change: impl FnOnce(&mut PlayerData) + Send + 'static) {
        let online = self.lock_online().get(&uuid).cloned();
        let keys = self.keys;
        let change = move |data: &mut PlayerData| {
            change(data);
            if let Some((times, name)) = online {
                data.write_play_times(keys, &times, &name, now_millis());
            }
        };
        let Some(writer) = &self.writer else {
            self.apply(uuid, change);
            return;
        };
        *self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(uuid)
            .or_default() += 1;
        let store = PlayerDataStore {
            writer: None,
            ..self.clone()
        };
        writer.submit(move || {
            store.apply(uuid, change);
            let mut pending = store.pending.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(n) = pending.get_mut(&uuid) {
                *n -= 1;
                if *n == 0 {
                    pending.remove(&uuid);
                }
            }
        });
    }

    fn lock_online(&self) -> std::sync::MutexGuard<'_, FxHashMap<u128, (PlayTimes, String)>> {
        self.online.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A player joins with its saved data: from now until [`left`](Self::left) every change
    /// of its file writes its play times (in the store's [`PlayTimeKeys`]) with it.
    pub fn joined(&self, uuid: u128, saved: Option<&PlayerData>, name: &str) {
        let times = PlayTimes::at_join(saved, now_millis());
        self.lock_online().insert(uuid, (times, name.to_owned()));
    }

    /// A player left (after its last save was queued).
    pub fn left(&self, uuid: u128) {
        self.lock_online().remove(&uuid);
    }

    /// When a player played: an online one's times of its join (seen now), else what its
    /// file says; `Ok(None)` for a player that never played.
    pub fn play_times(&self, uuid: u128) -> io::Result<Option<PlayTimes>> {
        if let Some((times, _)) = self.lock_online().get(&uuid) {
            return Ok(Some(PlayTimes {
                last_seen: now_millis(),
                ..*times
            }));
        }
        Ok(self.load(uuid)?.as_ref().map(PlayTimes::saved))
    }

    /// The players with a data file (`<uuid>.dat`, or only `<uuid>.dat_old`), from the folder
    /// listing alone; none when the folder does not exist yet.
    pub fn known(&self) -> io::Result<Vec<u128>> {
        let entries = match soulshale_platform::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(stem) = name
                .strip_suffix(".dat")
                .or_else(|| name.strip_suffix(".dat_old"))
            else {
                continue;
            };
            if stem.len() == 36
                && let Ok(uuid) = u128::from_str_radix(&stem.replace('-', ""), 16)
                && uuid_string(uuid) == stem
            {
                out.push(uuid);
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// A player's data as its file holds it, in the current format (upgraded like
    /// [`load`](Self::load)); `Ok(None)` if the player has none.
    pub fn load_nbt(&self, uuid: u128) -> io::Result<Option<Compound>> {
        Ok(self.load(uuid)?.map(|data| data.to_nbt()))
    }

    /// Marks a player as joining while the guard lives: from before its data is read until it
    /// is online, so [`merge_offline`](Self::merge_offline) cannot write data the join no
    /// longer reads.
    pub fn joining(&self, uuid: u128) -> Joining {
        self.joining
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(uuid);
        Joining {
            set: Arc::clone(&self.joining),
            uuid,
        }
    }

    /// Changes the data of an offline player (an editor of offline inventories): the
    /// top-level keys of `root` (in the current format) replace those of the file, the
    /// others stay. Queued like [`update`](Self::update). Refused (`false`) while the player
    /// joins or `online()` says it is online: then its live state is the truth.
    pub fn merge_offline(
        &self,
        uuid: u128,
        mut root: Compound,
        online: impl FnOnce() -> bool,
    ) -> bool {
        let joining = self.joining.lock().unwrap_or_else(PoisonError::into_inner);
        if joining.contains(&uuid) || online() {
            return false;
        }
        // What is written is in the current format whatever the caller says.
        root.remove("DataVersion");
        self.update(uuid, move |data| {
            let mut merged = data.to_nbt();
            for (key, tag) in root.iter() {
                merged.insert(key, tag.clone());
            }
            *data = PlayerData::from_nbt(merged);
        });
        drop(joining);
        true
    }

    fn json_path(&self, kind: JsonFile, uuid: u128) -> PathBuf {
        let players = self.dir.parent().unwrap_or(&self.dir);
        players
            .join(kind.dir())
            .join(format!("{}.json", uuid_string(uuid)))
    }

    /// Reads a player's JSON file, after its queued writes; `Ok(None)` if it has none.
    pub fn load_json(&self, kind: JsonFile, uuid: u128) -> io::Result<Option<String>> {
        let queued = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&uuid);
        if queued && let Some(writer) = &self.writer {
            writer.flush();
        }
        let path = self.json_path(kind, uuid);
        let bytes = match files::read_limited(&path, files::MAX_FILE) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // The game starts a damaged file anew and saves over it: keep a copy first.
        if serde_json::from_slice::<serde_json::Value>(&bytes).is_err() {
            files::keep_damaged(&path, &bytes);
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Writes a player's JSON file, in the background when the store has a writer.
    pub fn save_json(&self, kind: JsonFile, uuid: u128, text: String) {
        let path = self.json_path(kind, uuid);
        let write = move || {
            if let Err(e) = files::write_atomic(&path, text.as_bytes(), false) {
                log::error!("Couldn't save {}: {e}", path.display());
            }
        };
        let Some(writer) = &self.writer else {
            write();
            return;
        };
        *self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(uuid)
            .or_default() += 1;
        let pending = Arc::clone(&self.pending);
        writer.submit(move || {
            write();
            let mut pending = pending.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(n) = pending.get_mut(&uuid) {
                *n -= 1;
                if *n == 0 {
                    pending.remove(&uuid);
                }
            }
        });
    }

    fn apply(&self, uuid: u128, change: impl FnOnce(&mut PlayerData)) {
        let path = self.path(uuid);
        let mut data = match files::read_gzip_nbt_or_old(&path) {
            Ok(root) => root.map(PlayerData::from_nbt).unwrap_or_default(),
            Err(e) => {
                // A change must not replace a file that could not be read with empty data.
                log::error!(
                    "Player data {} cannot be read, the change is not saved: {e}",
                    path.display()
                );
                return;
            }
        };
        change(&mut data);
        if let Err(e) = self.save(uuid, &data) {
            log::error!("Failed to save player data {}: {e}", path.display());
        }
    }
}

/// UUID in Java's `UUID.toString()` form.
pub fn uuid_string(v: u128) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        v >> 96,
        (v >> 80) & 0xffff,
        (v >> 64) & 0xffff,
        (v >> 48) & 0xffff,
        v & 0xffff_ffff_ffff
    )
}

fn number(tag: Option<&Tag>) -> Option<f64> {
    match tag? {
        Tag::Double(v) => Some(*v),
        Tag::Float(v) => Some(f64::from(*v)),
        _ => None,
    }
}

impl PlayerData {
    fn from_nbt(mut root: Compound) -> PlayerData {
        if crate::datafix::is_old(crate::datafix::data_version(&root)) {
            crate::datafix::upgrade_player(&mut root);
        }
        let list = |root: &mut Compound, name: &str| match root.remove(name) {
            Some(Tag::List(List(items))) => items,
            _ => Vec::new(),
        };
        let pos_list = list(&mut root, "Pos");
        let mut pos = [0.0; 3];
        // `Entity.load` clamps the position to the world's limits.
        for ((slot, tag), limit) in
            pos.iter_mut()
                .zip(&pos_list)
                .zip([3.000_051_2E7, 2.0E7, 3.000_051_2E7])
        {
            *slot = number(Some(tag))
                .filter(|v| v.is_finite())
                .unwrap_or(0.0)
                .clamp(-limit, limit);
        }
        let rot_list = list(&mut root, "Rotation");
        let mut rotation = [0.0f32; 2];
        for (slot, tag) in rotation.iter_mut().zip(&rot_list) {
            *slot = match tag {
                Tag::Float(v) if v.is_finite() => *v,
                _ => 0.0,
            };
        }
        let on_ground = root
            .remove("OnGround")
            .and_then(|t| t.as_i64())
            .is_some_and(|v| v != 0);
        let dimension = root
            .remove("Dimension")
            .and_then(|t| t.as_str().map(str::to_owned))
            .unwrap_or_else(|| "minecraft:overworld".to_owned());
        let game_mode = root
            .remove("playerGameType")
            .and_then(|t| t.as_i64())
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(-1);
        PlayerData {
            pos,
            rotation,
            on_ground,
            dimension,
            game_mode,
            other: root,
        }
    }

    fn to_nbt(&self) -> Compound {
        let mut root = self.other.clone();
        // `NbtUtils.addCurrentDataVersion`: what the server writes is in the current format.
        root.insert("DataVersion", soulshale_data::version::DATA_VERSION);
        root.insert(
            "Pos",
            List(self.pos.iter().map(|&v| Tag::Double(v)).collect()),
        );
        root.insert(
            "Rotation",
            List(self.rotation.iter().map(|&v| Tag::Float(v)).collect()),
        );
        root.insert("OnGround", self.on_ground);
        root.insert("Dimension", self.dimension.as_str());
        root.insert("playerGameType", self.game_mode);
        root
    }
}

/// When a player played, in milliseconds since the Unix epoch (0: unknown). Vanilla keeps none
/// of it; Bukkit servers keep it in the player's file as `bukkit.firstPlayed`, `lastPlayed`
/// and Paper's `Paper.LastLogin`, `LastSeen`; this server writes the keys [`PlayTimeKeys`]
/// says and reads all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayTimes {
    /// The server had data of the player before its current (or last) join.
    pub played_before: bool,
    /// The first join.
    pub first_played: i64,
    /// The last save of the player's data before the current join (offline: the last one).
    pub last_played: i64,
    /// The current (or last) join.
    pub last_login: i64,
    /// The last time the player was seen online (offline: when it left).
    pub last_seen: i64,
}

/// Whose keys of a player's file hold its play times (`storage.extra-data`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayTimeKeys {
    /// Soulshale's own compound `soulshale`: the file holds nothing Vanilla does not write
    /// besides it.
    Own,
    /// Spigot's compound `bukkit`.
    Spigot,
    /// Spigot's `bukkit` and Paper's `Paper`.
    #[default]
    Paper,
}

/// Bukkit's compound in a player's file.
const BUKKIT: &str = "bukkit";
/// Paper's compound in a player's file.
const PAPER: &str = "Paper";
/// Soulshale's own compound in a player's file.
const OWN: &str = "soulshale";

fn long_in(root: &Compound, compound: &str, key: &str) -> i64 {
    root.get(compound)
        .and_then(Tag::as_compound)
        .and_then(|c| c.get(key))
        .and_then(Tag::as_i64)
        .unwrap_or(0)
}

/// The time now in milliseconds since the Unix epoch (`System.currentTimeMillis`).
pub fn now_millis() -> i64 {
    soulshale_platform::time::wall()
        .duration_since(soulshale_platform::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl PlayTimes {
    /// What a player's saved data says (an offline player), from all keys that may hold it
    /// (a world played with other [`PlayTimeKeys`] before): the earliest first join, the latest
    /// of the others; `last_seen` is at least `last_played` as Paper's.
    pub fn saved(data: &PlayerData) -> PlayTimes {
        let other = &data.other;
        let first = |a: i64, b: i64| match (a, b) {
            (0, x) | (x, 0) => x,
            (a, b) => a.min(b),
        };
        let last_played =
            long_in(other, BUKKIT, "lastPlayed").max(long_in(other, OWN, "last_played"));
        PlayTimes {
            played_before: true,
            first_played: first(
                long_in(other, BUKKIT, "firstPlayed"),
                long_in(other, OWN, "first_played"),
            ),
            last_played,
            last_login: long_in(other, PAPER, "LastLogin").max(long_in(other, OWN, "last_login")),
            last_seen: long_in(other, PAPER, "LastSeen")
                .max(long_in(other, OWN, "last_seen"))
                .max(last_played),
        }
    }

    /// The times of a player joining `now` with its saved data: a new player (or one whose
    /// file has no first join) plays first now.
    pub fn at_join(saved: Option<&PlayerData>, now: i64) -> PlayTimes {
        let mut times = saved.map(PlayTimes::saved).unwrap_or_default();
        if times.first_played == 0 {
            times.first_played = now;
        }
        times.last_login = now;
        times.last_seen = now;
        times
    }
}

impl PlayerData {
    /// Writes the play times of an online player saved `now` into `keys`: Spigot's and
    /// Paper's as they do (`CraftPlayer.setExtraData`), keeping the other keys of their
    /// compounds. Compounds of the other [`PlayTimeKeys`] stay as they are.
    fn write_play_times(&mut self, keys: PlayTimeKeys, times: &PlayTimes, name: &str, now: i64) {
        let mut update = |key: &str, fill: &dyn Fn(&mut Compound)| {
            let mut compound = match self.other.remove(key) {
                Some(Tag::Compound(c)) => c,
                _ => Compound::new(),
            };
            fill(&mut compound);
            self.other.insert(key, Tag::Compound(compound));
        };
        if keys == PlayTimeKeys::Own {
            update(OWN, &|own| {
                own.insert("first_played", times.first_played);
                own.insert("last_played", now);
                own.insert("last_login", times.last_login);
                own.insert("last_seen", now);
                own.insert("last_known_name", name);
            });
            return;
        }
        update(BUKKIT, &|bukkit| {
            bukkit.insert("firstPlayed", times.first_played);
            bukkit.insert("lastPlayed", now);
            bukkit.insert("lastKnownName", name);
        });
        if keys == PlayTimeKeys::Paper {
            update(PAPER, &|paper| {
                paper.insert("LastLogin", times.last_login);
                paper.insert("LastSeen", now);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_times_in_bukkit_keys() {
        let mut data = PlayerData::default();
        let mut bukkit = Compound::new();
        bukkit.insert("newExp", 5);
        bukkit.insert("firstPlayed", 100_i64);
        data.other.insert("bukkit", Tag::Compound(bukkit));
        let times = PlayTimes::at_join(Some(&data), 500);
        assert!(times.played_before);
        assert_eq!((times.first_played, times.last_login), (100, 500));
        data.write_play_times(PlayTimeKeys::Paper, &times, "Steve", 900);
        let data = PlayerData::from_nbt(data.to_nbt());
        let saved = PlayTimes::saved(&data);
        assert_eq!(
            (
                saved.first_played,
                saved.last_played,
                saved.last_login,
                saved.last_seen
            ),
            (100, 900, 500, 900)
        );
        let bukkit = data.other.get("bukkit").and_then(Tag::as_compound).unwrap();
        assert_eq!(bukkit.get("newExp").and_then(Tag::as_i64), Some(5));
        assert_eq!(
            bukkit.get("lastKnownName").and_then(Tag::as_str),
            Some("Steve")
        );
        let new = PlayTimes::at_join(None, 700);
        assert!(!new.played_before);
        assert_eq!(new.first_played, 700);
    }

    /// Own keys leave a Vanilla file without Bukkit's and Paper's compounds; times kept in
    /// Paper's keys before are still read and the earliest first join wins.
    #[test]
    fn play_times_in_own_keys() {
        let mut data = PlayerData::default();
        let mut bukkit = Compound::new();
        bukkit.insert("firstPlayed", 100_i64);
        bukkit.insert("lastPlayed", 300_i64);
        data.other.insert("bukkit", Tag::Compound(bukkit));
        let times = PlayTimes::at_join(Some(&data), 500);
        data.write_play_times(PlayTimeKeys::Own, &times, "Steve", 900);
        let data = PlayerData::from_nbt(data.to_nbt());
        let saved = PlayTimes::saved(&data);
        assert_eq!(
            (
                saved.first_played,
                saved.last_played,
                saved.last_login,
                saved.last_seen
            ),
            (100, 900, 500, 900)
        );
        assert!(data.other.get("Paper").is_none());
        let bukkit = data.other.get("bukkit").and_then(Tag::as_compound).unwrap();
        assert_eq!(bukkit.get("lastPlayed").and_then(Tag::as_i64), Some(300));
        let mut fresh = PlayerData::default();
        fresh.write_play_times(
            PlayTimeKeys::Own,
            &PlayTimes::at_join(None, 700),
            "Alex",
            800,
        );
        assert_eq!(
            fresh.other.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            vec!["soulshale"],
            "nothing but the own compound"
        );
        let mut spigot = PlayerData::default();
        spigot.write_play_times(
            PlayTimeKeys::Spigot,
            &PlayTimes::at_join(None, 700),
            "Alex",
            800,
        );
        assert_eq!(
            spigot.other.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            vec!["bukkit"]
        );
    }

    #[test]
    fn json_files_next_to_the_data() {
        let dir = std::env::temp_dir().join(format!("soulshale-players-{}", std::process::id()));
        let store = PlayerDataStore::new(&dir).with_writer(FileWriter::start().unwrap());
        assert_eq!(store.load_json(JsonFile::Stats, 7).unwrap(), None);
        store.save_json(JsonFile::Stats, 7, "{}".to_owned());
        assert_eq!(
            store.load_json(JsonFile::Stats, 7).unwrap().as_deref(),
            Some("{}")
        );
        store.save_json(JsonFile::Advancements, 7, "[]".to_owned());
        assert_eq!(
            store
                .load_json(JsonFile::Advancements, 7)
                .unwrap()
                .as_deref(),
            Some("[]")
        );
        let file = dir
            .join("players/advancements")
            .join(format!("{}.json", uuid_string(7)));
        assert!(file.is_file());
        soulshale_platform::fs::remove_dir_all(&dir).ok();
    }
}
