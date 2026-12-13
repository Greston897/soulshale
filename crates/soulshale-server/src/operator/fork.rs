//! Forks of worlds (`/soulshale fork`, #717): a copy of a running world as an extra world of
//! its own, to try builds, redstone or plugins, and removed again afterwards.
//!
//! A fork is an extra world folder `<name>/` in the server folder with the marker file
//! [`MARKER`] (its source, when it was made, whether visitors play in creative). Only folders
//! with that marker are forks: only they can be reset or deleted with the command, and
//! backups leave them out (`backup.skip-forks`). The copy reads the source's files and never
//! writes into the source world. Region files change in place, so each one is copied while
//! no chunk is written into it ([`soulshale_storage::region::gate`]); the copy uses
//! `copy_file_range`, which shares the data blocks (a reflink) on file systems with
//! copy-on-write (Btrfs, XFS, ZFS) and copies in the kernel elsewhere.
//!
//! Visitors of a creative fork play in creative there; the game mode they had before is kept
//! in [`VISITORS_FILE`] and given back when they arrive in or join another world.

use soulshale_platform::time::SystemTime;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use soulshale_config::GameMode;

use crate::dimensions::Environment;
use crate::global::Global;
use crate::world::WorldId;

/// The marker file of a fork, in its folder.
pub(crate) const MARKER: &str = "soulshale-fork.json";
/// The game modes visitors of creative forks had before, in the server folder.
pub(crate) const VISITORS_FILE: &str = "soulshale-forks.json";
/// The folder a fork is copied into before it replaces `<name>/`: `<name>.fork-tmp`.
const TMP_SUFFIX: &str = ".fork-tmp";

/// What the marker of a fork says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForkInfo {
    /// The fork's folder and world name.
    pub(crate) name: String,
    /// The dimension key of the world it was copied from.
    pub(crate) source: String,
    /// Its environment (the source's dimension type).
    pub(crate) environment: Environment,
    /// When it was copied (Unix seconds).
    pub(crate) created: u64,
    /// Visitors play in creative.
    pub(crate) creative: bool,
}

impl ForkInfo {
    /// Writes the marker into the fork's folder `dir`.
    pub(crate) fn write(&self, dir: &Path) -> io::Result<()> {
        let value = serde_json::json!({
            "source": self.source,
            "environment": self.environment.name(),
            "created": self.created,
            "creative": self.creative,
        });
        let text = serde_json::to_string_pretty(&value).map_err(io::Error::other)?;
        soulshale_platform::fs::write(dir.join(MARKER), text)
    }

    /// The marker of the folder `dir` (named `name`); `None` if it is no fork.
    pub(crate) fn read(dir: &Path, name: &str) -> Option<ForkInfo> {
        let text = soulshale_platform::fs::read_to_string(dir.join(MARKER)).ok()?;
        let value: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(ForkInfo {
            name: name.to_owned(),
            source: value.get("source")?.as_str()?.to_owned(),
            environment: value
                .get("environment")
                .and_then(serde_json::Value::as_str)
                .and_then(Environment::parse)
                .unwrap_or(Environment::Normal),
            created: value
                .get("created")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            creative: value
                .get("creative")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        })
    }
}

/// Unix seconds now.
pub(crate) fn now() -> u64 {
    soulshale_platform::time::wall()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The forks in the server folder `dir`, by name.
pub(crate) fn list(dir: &Path) -> Vec<ForkInfo> {
    let Ok(entries) = soulshale_platform::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut forks: Vec<ForkInfo> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (!name.ends_with(TMP_SUFFIX))
                .then(|| ForkInfo::read(&e.path(), &name))
                .flatten()
        })
        .collect();
    forks.sort_by(|a, b| a.name.cmp(&b.name));
    forks
}

/// The temporary folder a fork `name` is copied into.
pub(crate) fn tmp_dir(server_dir: &Path, name: &str) -> PathBuf {
    server_dir.join(format!("{name}{TMP_SUFFIX}"))
}

/// The names a world folder of the server may not have for a fork: the default world's
/// folders (`level`, Spigot's `level_nether`/`level_the_end`) and the configured extra worlds.
pub(crate) struct Reserved<'a> {
    pub(crate) level_name: &'a str,
    pub(crate) extra_worlds: Vec<&'a str>,
}

impl Reserved<'_> {
    fn contains(&self, name: &str) -> bool {
        let level = self.level_name;
        let same = |a: &str| a.eq_ignore_ascii_case(name);
        same(level)
            || same(&format!("{level}_nether"))
            || same(&format!("{level}_the_end"))
            || name
                .to_ascii_lowercase()
                .starts_with(&format!("{}_", level.to_ascii_lowercase()))
            || self.extra_worlds.iter().any(|w| same(w))
    }
}

/// Checks the name of a new fork: a plain world name (no namespace) that is no world of the
/// server's configuration and no folder yet. Returns its folder.
pub(crate) fn check_new(
    server_dir: &Path,
    reserved: &Reserved<'_>,
    name: &str,
) -> Result<PathBuf, String> {
    if name.contains(':') {
        return Err(format!("{name} is no plain world name"));
    }
    crate::worlds::dimension_key(name)?;
    if name.ends_with(TMP_SUFFIX) {
        return Err(format!("{name} ends with {TMP_SUFFIX}"));
    }
    if reserved.contains(name) {
        return Err(format!("{name} is a world of the server, not a fork"));
    }
    let dir = server_dir.join(name);
    if dir.symlink_metadata().is_ok() {
        return Err(format!("{name}/ exists already"));
    }
    Ok(dir)
}

/// Checks that the folder `name` may be reset or deleted as a fork: a valid plain name, no
/// world of the server's configuration, a real folder (no link) directly in the server folder,
/// with the fork marker. Returns its folder and marker.
pub(crate) fn check_fork(
    server_dir: &Path,
    reserved: &Reserved<'_>,
    name: &str,
) -> Result<(PathBuf, ForkInfo), String> {
    if name.contains(':') || crate::worlds::dimension_key(name).is_err() {
        return Err(format!("{name} is no fork"));
    }
    if reserved.contains(name) {
        return Err(format!("{name} is a world of the server, not a fork"));
    }
    let dir = server_dir.join(name);
    let meta = dir
        .symlink_metadata()
        .map_err(|_| format!("there is no fork {name}"))?;
    if !meta.is_dir() {
        return Err(format!("{name} is no fork"));
    }
    let info = ForkInfo::read(&dir, name).ok_or_else(|| format!("{name} is no fork"))?;
    Ok((dir, info))
}

/// Progress of a copy, shared with whoever reports it.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    pub(crate) done: AtomicU64,
    pub(crate) total: AtomicU64,
    pub(crate) files: AtomicU64,
}

/// The files below `dir` that belong to a copy (not `session.lock`, temp files), with their
/// sizes, relative to `dir`.
fn files_below(dir: &Path, rel: &Path, out: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    let entries = match soulshale_platform::fs::read_dir(dir.join(rel)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound && rel.as_os_str().is_empty() => {
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        let path = rel.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files_below(dir, &path, out)?;
        } else if kind.is_file() && text != "session.lock" && !text.ends_with(".tmp") {
            out.push((path, entry.metadata().map_or(0, |m| m.len())));
        }
    }
    Ok(())
}

/// Whether a file changes in place (region files): it is copied under the region gate.
fn in_place(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mca") || e.eq_ignore_ascii_case("vwr"))
}

/// Copies the folder `from` into `to` (which must not be inside `from`) with `threads`
/// threads, counting into `progress`; never writes below `from`. Region files are copied
/// while no chunk is written into them. Stops early (with an error) once `stop` is set.
pub(crate) fn copy_tree(
    from: &Path,
    to: &Path,
    threads: usize,
    progress: &Progress,
    stop: &AtomicBool,
) -> io::Result<()> {
    let source = soulshale_platform::fs::canonicalize(from)?;
    soulshale_platform::fs::create_dir_all(to)?;
    let target = soulshale_platform::fs::canonicalize(to)?;
    if target.starts_with(&source) || source.starts_with(&target) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the copy and its source overlap",
        ));
    }
    let mut files = Vec::new();
    files_below(&source, Path::new(""), &mut files)?;
    progress
        .total
        .fetch_add(files.iter().map(|(_, len)| len).sum(), Ordering::Relaxed);
    // The biggest files first, so the threads finish together.
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed: Mutex<Option<io::Error>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, files.len().max(1)) {
            scope.spawn(|| {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let Some((rel, len)) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        return;
                    };
                    if let Err(e) = copy_file(&source, &target, rel) {
                        stop.store(true, Ordering::Relaxed);
                        let mut failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
                        failed.get_or_insert(io::Error::new(
                            e.kind(),
                            format!("{}: {e}", rel.display()),
                        ));
                        return;
                    }
                    progress.done.fetch_add(*len, Ordering::Relaxed);
                    progress.files.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
        return Err(e);
    }
    if stop.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
    }
    Ok(())
}

/// Copies the file `rel` of `source` to `target`; a file gone since it was listed is skipped.
fn copy_file(source: &Path, target: &Path, rel: &Path) -> io::Result<()> {
    let to = target.join(rel);
    if let Some(parent) = to.parent() {
        soulshale_platform::fs::create_dir_all(parent)?;
    }
    let from = source.join(rel);
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let copied = if in_place(&name) {
        let _gate = soulshale_storage::region::gate(&name);
        soulshale_platform::fs::copy(&from, &to)
    } else {
        soulshale_platform::fs::copy(&from, &to)
    };
    match copied {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The forks' state shared by the server and the worlds: the running copy and the game modes
/// of the visitors of creative forks.
#[derive(Debug, Default)]
pub(crate) struct Forks {
    /// A fork is being copied, reset or deleted.
    busy: AtomicBool,
    /// The keys of the loaded creative forks.
    creative: Mutex<Vec<String>>,
    /// Whether any creative fork is loaded or any visitor waits for its game mode: arrivals
    /// and joins only test this while nobody uses creative forks.
    active: AtomicBool,
    /// The game mode each visitor of a creative fork had before.
    visitors: Mutex<HashMap<u128, GameMode>>,
}

impl Forks {
    /// Reads the visitors' game modes of the server folder `dir`.
    pub(crate) fn load(dir: &Path) -> Forks {
        let forks = Forks::default();
        let Ok(text) = soulshale_platform::fs::read_to_string(dir.join(VISITORS_FILE)) else {
            return forks;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            log::warn!("Ignoring the unreadable {VISITORS_FILE}");
            return forks;
        };
        let mut visitors = HashMap::new();
        if let Some(map) = value.get("visitors").and_then(|v| v.as_object()) {
            for (uuid, mode) in map {
                let uuid = u128::from_str_radix(&uuid.replace('-', ""), 16);
                let mode = mode.as_str().and_then(game_mode_by_name);
                if let (Ok(uuid), Some(mode)) = (uuid, mode) {
                    visitors.insert(uuid, mode);
                }
            }
        }
        forks.active.store(!visitors.is_empty(), Ordering::Relaxed);
        *forks
            .visitors
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = visitors;
        forks
    }

    /// Takes the fork lock; `false` while another fork operation runs.
    pub(crate) fn begin(&self) -> bool {
        !self.busy.swap(true, Ordering::AcqRel)
    }

    /// Releases the fork lock.
    pub(crate) fn end(&self) {
        self.busy.store(false, Ordering::Release);
    }

    /// Whether a fork operation runs.
    pub(crate) fn busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// Marks the fork `key` as loaded creative fork, or not.
    pub(crate) fn set_creative(&self, key: &str, creative: bool) {
        let mut list = self.creative.lock().unwrap_or_else(PoisonError::into_inner);
        list.retain(|k| k != key);
        if creative {
            list.push(key.to_owned());
        }
        let visitors = !self
            .visitors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty();
        self.active
            .store(!list.is_empty() || visitors, Ordering::Relaxed);
    }

    fn is_creative(&self, key: &str) -> bool {
        self.creative
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|k| k == key)
    }

    /// The game mode of the player `uuid` in the world with the key `to`, who had `mode`
    /// before: creative in a creative fork (the mode before is kept), the kept mode back
    /// elsewhere. `None`: no change. Writes the visitors' file into `dir` when they change.
    pub(crate) fn mode_in(
        &self,
        dir: &Path,
        to: &str,
        uuid: u128,
        mode: GameMode,
    ) -> Option<GameMode> {
        if !self.active.load(Ordering::Relaxed) {
            return None;
        }
        let creative = self.is_creative(to);
        let mut visitors = self.visitors.lock().unwrap_or_else(PoisonError::into_inner);
        let new = if creative {
            if let std::collections::hash_map::Entry::Vacant(e) = visitors.entry(uuid) {
                e.insert(mode);
                save_visitors(dir, &visitors);
            }
            GameMode::Creative
        } else {
            let before = visitors.remove(&uuid)?;
            save_visitors(dir, &visitors);
            before
        };
        (new != mode).then_some(new)
    }
}

/// [`Forks::mode_in`] for the world `to` of the server.
pub(crate) fn visitor_mode(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    to: WorldId,
    uuid: u128,
    mode: GameMode,
) -> Option<GameMode> {
    let forks = &frame.operator.forks;
    if !forks.active.load(Ordering::Relaxed) {
        return None;
    }
    let key = global.world.dimensions.name_or_overworld(to);
    forks.mode_in(frame.operator.dir(), key, uuid, mode)
}

fn save_visitors(dir: &Path, visitors: &HashMap<u128, GameMode>) {
    let path = dir.join(VISITORS_FILE);
    if visitors.is_empty() {
        let _ = soulshale_platform::fs::remove_file(&path);
        return;
    }
    let map: serde_json::Map<String, serde_json::Value> = visitors
        .iter()
        .map(|(uuid, mode)| {
            (
                crate::player_list::Uuid(*uuid).to_string(),
                serde_json::Value::from(soulshale_game::player::join::game_mode_name(*mode)),
            )
        })
        .collect();
    let text =
        serde_json::to_string_pretty(&serde_json::json!({ "visitors": map })).unwrap_or_default();
    let tmp = dir.join(format!("{VISITORS_FILE}.tmp"));
    if let Err(e) = soulshale_platform::fs::write(&tmp, text)
        .and_then(|()| soulshale_platform::fs::rename(&tmp, &path))
    {
        log::warn!("Cannot write {}: {e}", path.display());
    }
}

fn game_mode_by_name(name: &str) -> Option<GameMode> {
    match name {
        "survival" => Some(GameMode::Survival),
        "creative" => Some(GameMode::Creative),
        "adventure" => Some(GameMode::Adventure),
        "spectator" => Some(GameMode::Spectator),
        _ => None,
    }
}

#[cfg(test)]
#[path = "fork_tests.rs"]
mod tests;
