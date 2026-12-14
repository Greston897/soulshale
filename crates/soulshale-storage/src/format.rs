//! World formats (#25): Anvil (`.mca`, Vanilla's) and the own format (`.vwr`, the default for
//! new worlds), their detection, and the offline conversion and export between them.
//!
//! A world is in the own format when `<level>/soulshale/format` exists. Next to it,
//! `soulshale/ids-<data version>.txt.zst` keeps the block state, block, fluid and block entity
//! type names in id order of the data version the records were written with. A server of a
//! later version reads such worlds ([`crate::upgrade`]): it stamps its data version into the
//! marker and lists the older ones (`older-data-versions`) until [`upgrade_world`] rewrote every
//! chunk; their id tables stay. Worlds of a later version are refused. `level.dat`, players and
//! `data/` stay Vanilla files in both formats.
//!
//! A conversion never risks the original: the new files are written next to the old ones,
//! synced, opened again and every record is read back and compared with the source (decoded
//! chunks by their canonical encoding, entities and POI by their NBT bytes). Only then the
//! marker is written (to the own format) or removed (to Anvil), which is the commit point, and
//! the originals are moved into a backup folder or deleted.
//!
//! An in-place conversion keeps a journal, `soulshale/convert` (#167): the target format, one
//! line per verified file with the size and modification time its source had, and `committed`
//! once every file is verified. A conversion that stopped (killed, disk full, an unreadable
//! chunk) is resumed by running it again: verified files whose source did not change since are
//! kept, the others are converted again. A committed one is finished ([`finish_interrupted`])
//! before the world is opened. Dimension folders that are not among the converted dimensions
//! (those of a removed data pack) stop a conversion instead of being left behind.

use soulshale_base::jcast;
use soulshale_platform::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::WorldInfo;
use soulshale_chunk::store::{ChunkCodec, RecordMeta, Stream};
use soulshale_chunk::{
    BlockBiomes, BlockStates, ChunkStatus, LightNibbles, PalettedContainer, ProtoChunk, Section,
    Strategy,
};
use soulshale_data::version::DATA_VERSION;

use crate::compression::{Compression, zstd_compress, zstd_decompress};
use crate::own_codec::OwnCodec;
use crate::region::RecordRead;
use crate::service::OpenFile;
use crate::upgrade::{Upgrades, id_table_path, id_table_text};
use crate::{AnvilCodec, files};

mod light;

pub use light::{LightChunk, MakeLight, OfflineLight};

/// The format of a world's chunk, entity and POI files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorldFormat {
    /// Vanilla's region files (`r.<x>.<z>.mca`).
    Anvil,
    /// The own format (`r.<x>.<z>.vwr`, [`crate::vwr`]).
    Soulshale,
}

impl WorldFormat {
    /// The file extension of its region files.
    pub const fn extension(self) -> &'static str {
        match self {
            WorldFormat::Anvil => "mca",
            WorldFormat::Soulshale => "vwr",
        }
    }

    /// The name used in settings and commands.
    pub const fn name(self) -> &'static str {
        match self {
            WorldFormat::Anvil => "anvil",
            WorldFormat::Soulshale => "soulshale",
        }
    }

    fn other(self) -> Self {
        match self {
            WorldFormat::Anvil => WorldFormat::Soulshale,
            WorldFormat::Soulshale => WorldFormat::Anvil,
        }
    }
}

/// The folders of the streams inside a dimension folder.
const STREAMS: [(Stream, &str); 3] = [
    (Stream::Chunk, "region"),
    (Stream::Entities, "entities"),
    (Stream::Poi, "poi"),
];

/// `<level>/soulshale/convert`, the journal of an in-place conversion.
fn journal_path(level_dir: &Path) -> PathBuf {
    level_dir.join("soulshale").join("convert")
}

/// The journal of an in-place conversion.
struct Journal {
    to: WorldFormat,
    /// Every file is verified: the conversion only has to be finished.
    committed: bool,
    /// Verified target files (relative to the server folder) with the size and modification
    /// time of their source then.
    verified: std::collections::HashMap<PathBuf, (u64, u128)>,
}

fn read_journal(level_dir: &Path) -> io::Result<Option<Journal>> {
    let text = match fs::read_to_string(journal_path(level_dir)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut journal = Journal {
        to: WorldFormat::Soulshale,
        committed: false,
        verified: std::collections::HashMap::default(),
    };
    let mut to = None;
    for line in text.lines() {
        match line.split_once('\t') {
            _ if line == "committed" => journal.committed = true,
            _ if line.starts_with("to=") => {
                to = match &line[3..] {
                    "anvil" => Some(WorldFormat::Anvil),
                    // `vanillite`: journals written before the rename (#480).
                    "soulshale" | "vanillite" => Some(WorldFormat::Soulshale),
                    _ => None,
                };
            }
            Some((path, source)) => {
                // A torn last line (a crash while it was appended) is ignored.
                let mut parts = source.split('\t');
                if let (Some(Ok(len)), Some(Ok(modified)), None) = (
                    parts.next().map(str::parse::<u64>),
                    parts.next().map(str::parse::<u128>),
                    parts.next(),
                ) {
                    journal
                        .verified
                        .insert(PathBuf::from(path), (len, modified));
                }
            }
            None => {}
        }
    }
    let Some(to) = to else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: no target format", journal_path(level_dir).display()),
        ));
    };
    journal.to = to;
    Ok(Some(journal))
}

/// Appends a line to the journal and syncs it.
fn append_journal(file: &Mutex<fs::File>, line: &str) -> io::Result<()> {
    use std::io::Write;
    let file = file
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (&*file).write_all(format!("{line}\n").as_bytes())?;
    file.sync_data()
}

/// Size and modification time (ns since the epoch) of a file.
fn file_stamp(path: &Path) -> io::Result<(u64, u128)> {
    let meta = fs::metadata(path)?;
    let modified = meta
        .modified()?
        .duration_since(soulshale_platform::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok((meta.len(), modified))
}

/// What [`finish_interrupted`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupted {
    /// No interrupted conversion.
    None,
    /// A verified conversion into this format was finished now.
    Finished(WorldFormat),
    /// A conversion into this format stopped before every file was verified; the world is
    /// still in the other format and running the conversion again resumes it.
    Pending(WorldFormat),
}

/// Finishes an in-place conversion that stopped after every file was verified: the marker,
/// then the originals moved into `backup` (or deleted). Runs before a world is opened.
pub fn finish_interrupted(
    server_dir: &Path,
    level_dir: &Path,
    dimension_dirs: &[PathBuf],
    backup: Option<&Path>,
) -> io::Result<Interrupted> {
    adopt_legacy_dir(level_dir)?;
    let Some(journal) = read_journal(level_dir)? else {
        return Ok(Interrupted::None);
    };
    if !journal.committed {
        return Ok(Interrupted::Pending(journal.to));
    }
    log::info!(
        "Finishing the interrupted conversion of {} to the {} format",
        level_dir.display(),
        journal.to.name()
    );
    finish(server_dir, level_dir, dimension_dirs, journal.to, backup)?;
    Ok(Interrupted::Finished(journal.to))
}

/// The end of a verified conversion into `to`: the marker of the format, then the originals
/// out of the dimension folders, then the journal.
fn finish(
    server_dir: &Path,
    level_dir: &Path,
    dimension_dirs: &[PathBuf],
    to: WorldFormat,
    backup: Option<&Path>,
) -> io::Result<()> {
    match to {
        WorldFormat::Soulshale => mark_own_format(level_dir)?,
        WorldFormat::Anvil => {
            match fs::remove_file(marker_path(level_dir)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            sync_hint(level_dir, WorldFormat::Anvil)?;
        }
    }
    let from = to.other();
    for dir in dimension_dirs {
        for (_, folder) in STREAMS {
            let folder = dir.join(folder);
            let mut originals: Vec<PathBuf> = region_files(&folder, from)
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            if from == WorldFormat::Anvil
                && let Ok(entries) = fs::read_dir(&folder)
            {
                // External chunks (`c.<x>.<z>.mcc`).
                originals.extend(
                    entries
                        .filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| {
                            p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.starts_with("c.") && n.ends_with(".mcc"))
                        }),
                );
            }
            for path in originals {
                let result = match backup {
                    Some(backup) => {
                        let relative = path.strip_prefix(server_dir).unwrap_or(&path);
                        let moved = backup.join(relative);
                        moved
                            .parent()
                            .map_or(Ok(()), fs::create_dir_all)
                            .and_then(|()| fs::rename(&path, &moved))
                    }
                    None => fs::remove_file(&path),
                };
                if let Err(e) = result {
                    log::warn!("Couldn't remove the converted file {}: {e}", path.display());
                }
            }
        }
    }
    match fs::remove_file(journal_path(level_dir)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether the dimension folder `dir` is a world of its own (it has its own world settings):
/// one Paper 26 or Soulshale created there for a plugin (Multiverse), which is converted when
/// it is opened, not with the default world.
fn separate_world(dir: &Path) -> bool {
    crate::saved_data_path(dir, "minecraft:world_gen_settings").is_file()
}

/// The dimension folders of the worlds `level_dirs` that are [`separate_world`]s and not among
/// `dimensions`.
fn separate_worlds(level_dirs: &[PathBuf], dimensions: &[WorldInfo]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for level in level_dirs {
        let Ok(namespaces) = fs::read_dir(level.join("dimensions")) else {
            continue;
        };
        for namespace in namespaces.filter_map(Result::ok) {
            let Ok(paths) = fs::read_dir(namespace.path()) else {
                continue;
            };
            found.extend(
                paths
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|dir| separate_world(dir) && !dimensions.iter().any(|d| &d.dir == dir)),
            );
        }
    }
    found
}

/// Dimension folders of the worlds `level_dirs` (`<level>/dimensions/<namespace>/<path>/`)
/// with region files of `format` that are not among `dimensions`: dimensions of data packs that
/// are no longer enabled, which a conversion cannot leave behind in the old format (worlds of
/// their own there are not the default world's: [`separate_world`]).
fn unknown_dimensions(
    level_dirs: &[PathBuf],
    dimensions: &[WorldInfo],
    format: WorldFormat,
) -> io::Result<()> {
    let mut unknown = Vec::new();
    for level in level_dirs {
        let Ok(namespaces) = fs::read_dir(level.join("dimensions")) else {
            continue;
        };
        for namespace in namespaces.filter_map(Result::ok) {
            let Ok(paths) = fs::read_dir(namespace.path()) else {
                continue;
            };
            for dir in paths.filter_map(Result::ok).map(|e| e.path()) {
                if dir.is_dir()
                    && !dimensions.iter().any(|d| d.dir == dir)
                    && !separate_world(&dir)
                    && count_files(&dir, format) > 0
                {
                    unknown.push(dir.display().to_string());
                }
            }
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "the world has dimensions this server does not load ({}); it cannot be converted \
             without them",
            unknown.join(", ")
        ),
    ))
}

/// Renames the own format's folder of a world written before the project was renamed (#480),
/// `<level>/vanillite/`, to `<level>/soulshale/`.
fn adopt_legacy_dir(level_dir: &Path) -> io::Result<()> {
    let legacy = level_dir.join("vanillite");
    let own = level_dir.join("soulshale");
    if legacy.is_dir() && !own.exists() {
        fs::rename(&legacy, &own)?;
        log::info!("Migrated the legacy world data folder to {}", own.display());
    }
    Ok(())
}

/// `<level>/soulshale/format`.
pub fn marker_path(level_dir: &Path) -> PathBuf {
    level_dir.join("soulshale").join("format")
}

/// The contents of `soulshale/format`.
struct Marker {
    data_version: i32,
    older: Vec<i32>,
}

fn invalid_marker(level_dir: &Path, message: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: {message}", marker_path(level_dir).display()),
    )
}

/// The world's marker, `None` without one.
fn read_marker(level_dir: &Path) -> io::Result<Option<Marker>> {
    let text = match fs::read_to_string(marker_path(level_dir)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().trim_matches('"').to_owned())
    };
    if value("format").as_deref() != Some("vwr") {
        return Err(invalid_marker(level_dir, "unknown world format"));
    }
    let data_version = value("data-version")
        .and_then(|v| v.parse::<i32>().ok())
        .ok_or_else(|| invalid_marker(level_dir, "no data version"))?;
    let older = value("older-data-versions")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| {
            v.parse::<i32>()
                .map_err(|_| invalid_marker(level_dir, "invalid older data version"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    Ok(Some(Marker {
        data_version,
        older,
    }))
}

/// Writes the marker of this data version with the older data versions records may have.
fn write_marker(level_dir: &Path, older: &[i32]) -> io::Result<()> {
    write_marker_of(level_dir, DATA_VERSION, older)
}

/// Writes the marker of `data_version` with the older data versions records may have.
fn write_marker_of(level_dir: &Path, data_version: i32, older: &[i32]) -> io::Result<()> {
    let older = if older.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = older.iter().map(i32::to_string).collect();
        format!("older-data-versions = \"{}\"\n", list.join(","))
    };
    let text = format!("format = \"vwr\"\nversion = 1\ndata-version = {data_version}\n{older}");
    files::write_atomic(&marker_path(level_dir), text.as_bytes(), false)
}

/// The older data versions whose records an own-format world may still have.
pub fn older_data_versions(level_dir: &Path) -> io::Result<Vec<i32>> {
    let Some(marker) = read_marker(level_dir)? else {
        return Ok(Vec::new());
    };
    let mut older = marker.older;
    older.push(marker.data_version);
    older.retain(|&v| v != DATA_VERSION);
    older.sort_unstable();
    older.dedup();
    Ok(older)
}

/// The format of an existing world, `None` for a new one. An own-format world written by a
/// later data version is an error: its ids are unknown here, and loading would regenerate
/// every chunk.
pub fn detect(level_dir: &Path, dimension_dirs: &[PathBuf]) -> io::Result<Option<WorldFormat>> {
    adopt_legacy_dir(level_dir)?;
    if let Some(marker) = read_marker(level_dir)? {
        if marker.data_version > DATA_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "the world was written in the own format by data version {}, this server is \
                     {DATA_VERSION}: worlds cannot go back to an older Minecraft version; export \
                     it with the newer server (`soulshale export`)",
                    marker.data_version
                ),
            ));
        }
        return Ok(Some(WorldFormat::Soulshale));
    }
    if let Some(version) = lost_marker(level_dir, dimension_dirs)? {
        return Ok(Some(version));
    }
    let anvil = level_dir.join("level.dat").exists()
        || dimension_dirs
            .iter()
            .any(|dir| count_files(dir, WorldFormat::Anvil) > 0);
    Ok(anvil.then_some(WorldFormat::Anvil))
}

/// An own-format world whose `soulshale/format` marker was deleted (with or without its
/// folder): its `.vwr` files and no `.mca` file, and no conversion under way. Taken for
/// Anvil it would be generated anew over its own files, so the marker is written again, with
/// the newest id table that is left (else this version's) and a warning.
fn lost_marker(level_dir: &Path, dimension_dirs: &[PathBuf]) -> io::Result<Option<WorldFormat>> {
    let own = dimension_dirs
        .iter()
        .any(|dir| count_files(dir, WorldFormat::Soulshale) > 0);
    let anvil = dimension_dirs
        .iter()
        .any(|dir| count_files(dir, WorldFormat::Anvil) > 0);
    if !own || anvil || journal_path(level_dir).exists() {
        return Ok(None);
    }
    let tables: Vec<i32> = fs::read_dir(level_dir.join("soulshale"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.strip_prefix("ids-")?
                .strip_suffix(".txt.zst")?
                .parse::<i32>()
                .ok()
        })
        .filter(|&v| v <= DATA_VERSION)
        .collect();
    match tables.iter().max() {
        Some(&newest) if newest != DATA_VERSION => {
            let mut older = tables.clone();
            older.retain(|&v| v != newest);
            older.sort_unstable();
            write_marker_of(level_dir, newest, &older)?;
        }
        _ => mark_own_format(level_dir)?,
    }
    log::warn!(
        "{} is missing, but the world's chunks are in the own format (.vwr files): wrote it \
         again{}. Do not delete the folder {}.",
        marker_path(level_dir).display(),
        if tables.is_empty() {
            format!(
                ", assuming the chunks were saved by this version (data version {DATA_VERSION})"
            )
        } else {
            String::new()
        },
        level_dir.join("soulshale").display()
    );
    Ok(Some(WorldFormat::Soulshale))
}

/// Region files of `format` in a dimension folder.
pub fn count_files(dimension_dir: &Path, format: WorldFormat) -> usize {
    STREAMS
        .iter()
        .map(|(_, folder)| region_files(&dimension_dir.join(folder), format).len())
        .sum()
}

/// The region files `r.<x>.<z>.<ext>` of a folder with their region coordinates.
fn region_files(dir: &Path, format: WorldFormat) -> Vec<(PathBuf, (i32, i32))> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, (i32, i32))> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let mut parts = name.split('.');
            let (r, x, z, ext) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            (r == "r" && ext == format.extension() && parts.next().is_none())
                .then_some(())
                .and_then(|()| Some((entry.path(), (x.parse().ok()?, z.parse().ok()?))))
        })
        .collect();
    files.sort();
    files
}

/// Marks a world as an own-format world whose records all have this data version and writes
/// its id table.
pub fn mark_own_format(level_dir: &Path) -> io::Result<()> {
    write_id_table(level_dir)?;
    write_marker(level_dir, &[])?;
    sync_hint(level_dir, WorldFormat::Soulshale)
}

/// The plain-text note in the folder of an own-format world for whoever copies it into another
/// server (#723); Vanilla, Paper and Spigot ignore it.
pub const HINT_FILE: &str = "README-SOULSHALE.txt";

const HINT_TEXT: &str = "\
This world is stored in Soulshale's own world format (region files ending in .vwr).

Vanilla, Paper, Spigot and other servers cannot read these files: copied there as it is, the
world is generated anew. To open it in another server, first make a Vanilla (Anvil) copy:

    soulshale export <folder>

or convert this world in place with `soulshale convert --to anvil`.
More: https://docs.soulshale.org/guides/move-a-world

Soulshale writes this file itself and removes it when the world is stored in the Anvil format.
";

/// Writes [`HINT_FILE`] into an own-format world (only when its content differs, so backups see
/// no change) and removes it from an Anvil world.
pub fn sync_hint(level_dir: &Path, format: WorldFormat) -> io::Result<()> {
    let path = level_dir.join(HINT_FILE);
    match format {
        WorldFormat::Soulshale => {
            if fs::read(&path).is_ok_and(|old| old == HINT_TEXT.as_bytes()) {
                return Ok(());
            }
            fs::write(&path, HINT_TEXT)
        }
        WorldFormat::Anvil => match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// Before an own-format world of an older data version is written to: writes this version's id
/// table and stamps it into the marker, keeping the older versions its records may still have.
/// Returns the older data version the marker had.
pub fn stamp_current(level_dir: &Path) -> io::Result<Option<i32>> {
    let Some(marker) = read_marker(level_dir)? else {
        return Ok(None);
    };
    if marker.data_version == DATA_VERSION {
        return Ok(None);
    }
    let older = older_data_versions(level_dir)?;
    write_id_table(level_dir)?;
    write_marker(level_dir, &older)?;
    log::info!(
        "The world was written by data version {}, this server is {DATA_VERSION}: chunks are \
         upgraded when they are saved; `soulshale upgrade-world` rewrites all of them",
        marker.data_version
    );
    Ok(Some(marker.data_version))
}

/// `soulshale/ids-<data version>.txt.zst`: the names of the ids the records use, in id order.
fn write_id_table(level_dir: &Path) -> io::Result<()> {
    let path = id_table_path(level_dir, DATA_VERSION);
    if path.exists() {
        return Ok(());
    }
    files::write_atomic(
        &path,
        // A one-shot context: the per-thread one of `zstd_compress` would stay alive for the
        // server's lifetime. Level 3: level 19 took seconds of every new world's start (#325).
        &zstd::bulk::compress(id_table_text().as_bytes(), 3)?,
        false,
    )
}

/// Settings of a conversion or an export.
#[derive(Clone, Debug)]
pub struct ConvertSettings {
    /// Threads that convert files in parallel.
    pub threads: usize,
    /// Compression of chunks written to Anvil.
    pub anvil_compression: Compression,
    /// zstd level of records written in the own format.
    pub level: i32,
    /// Folder the original files are moved into after a verified conversion, keeping their
    /// path below the server folder; `None` deletes them.
    pub backup: Option<PathBuf>,
    /// Lights chunks whose stored light is not trusted when Anvil is converted to the own
    /// format ([`light`]); `None` keeps them as they are (lit when they load).
    pub light: Option<OfflineLight>,
}

/// What a conversion did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConvertStats {
    /// Region files converted.
    pub files: u64,
    /// Chunks converted.
    pub chunks: u64,
    /// Chunks lit during the conversion ([`ConvertSettings::light`]).
    pub lit: u64,
    /// Entity and POI records converted.
    pub records: u64,
    /// Bytes of the source files.
    pub bytes_in: u64,
    /// Bytes of the written files.
    pub bytes_out: u64,
}

impl ConvertStats {
    fn add(&mut self, other: ConvertStats) {
        self.files += other.files;
        self.chunks += other.chunks;
        self.lit += other.lit;
        self.records += other.records;
        self.bytes_in += other.bytes_in;
        self.bytes_out += other.bytes_out;
    }
}

/// One region file to convert.
struct Job {
    dimension: usize,
    stream: Stream,
    region: (i32, i32),
    source: PathBuf,
    target: PathBuf,
}

/// The codecs of one dimension.
struct Codecs {
    anvil: AnvilCodec,
    own: OwnCodec,
    /// The light of chunks converted from Anvil to the own format.
    light: Option<Box<LightChunk>>,
}

/// Converts the chunk, entity and POI files of a world in place into `to` (offline: the world
/// must not be running). `level_dir` holds the marker; `dimensions` are the dimensions with
/// their folders. On an error the original files are untouched and the new ones removed.
pub fn convert_world(
    server_dir: &Path,
    level_dir: &Path,
    dimensions: &[WorldInfo],
    to: WorldFormat,
    settings: &ConvertSettings,
) -> io::Result<ConvertStats> {
    let from = to.other();
    let dimension_dirs: Vec<PathBuf> = dimensions.iter().map(|d| d.dir.clone()).collect();
    match finish_interrupted(
        server_dir,
        level_dir,
        &dimension_dirs,
        settings.backup.as_deref(),
    )? {
        Interrupted::Finished(done) if done == to => return Ok(ConvertStats::default()),
        Interrupted::Pending(pending) if pending != to => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "an interrupted conversion to the {} format is unfinished; run it again to \
                     finish it",
                    pending.name()
                ),
            ));
        }
        _ => {}
    }
    unknown_dimensions(&[level_dir.to_path_buf()], dimensions, from)?;
    let journal = read_journal(level_dir)?;
    let verified = journal.map(|j| j.verified).unwrap_or_default();
    let relative = |path: &Path| path.strip_prefix(server_dir).unwrap_or(path).to_path_buf();
    let mut jobs = Vec::new();
    let mut resumed = 0;
    for (index, info) in dimensions.iter().enumerate() {
        for (stream, folder) in STREAMS {
            let dir = info.dir.join(folder);
            let mut kept = Vec::new();
            for (source, region) in region_files(&dir, from) {
                let target = source.with_extension(to.extension());
                // Verified by an interrupted run of this conversion, the source unchanged.
                if target.exists()
                    && verified
                        .get(&relative(&target))
                        .is_some_and(|stamp| file_stamp(&source).ok() == Some(*stamp))
                {
                    kept.push(target);
                    resumed += 1;
                    continue;
                }
                jobs.push(Job {
                    dimension: index,
                    stream,
                    region,
                    source,
                    target,
                });
            }
            // Other files of the target format in the folder are not part of the world:
            // without a marker `.vwr` files are leftovers of an interrupted conversion; `.mca`
            // files next to an own-format world may be Vanilla's (opened by mistake), so they
            // stop the conversion instead of being overwritten, unless the journal has them.
            for (path, _) in region_files(&dir, to) {
                if kept.contains(&path) {
                    continue;
                }
                if to == WorldFormat::Soulshale || verified.contains_key(&relative(&path)) {
                    fs::remove_file(&path)?;
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!(
                            "{} is not part of the own-format world; move it away first",
                            path.display()
                        ),
                    ));
                }
            }
        }
    }
    let started = soulshale_platform::time::now();
    log::info!(
        "Converting {} region files of {} from {} to {}{}",
        jobs.len(),
        level_dir.display(),
        from.name(),
        to.name(),
        if resumed > 0 {
            format!(" ({resumed} were converted before)")
        } else {
            String::new()
        }
    );
    let upgrades = match from {
        WorldFormat::Soulshale => Upgrades::load(level_dir)?,
        WorldFormat::Anvil => Upgrades::none(),
    };
    let journal_file = {
        let path = journal_path(level_dir);
        if !path.exists() {
            files::write_atomic(&path, format!("to={}\n", to.name()).as_bytes(), false)?;
        }
        Mutex::new(fs::OpenOptions::new().append(true).open(&path)?)
    };
    let journal = Some((&journal_file, server_dir));
    let stats = match run_jobs(&jobs, dimensions, from, to, settings, &upgrades, journal) {
        Ok(stats) => stats,
        Err(e) => {
            // Verified files stay for a resumed run; the failed and unfinished ones go.
            let verified = read_journal(level_dir)?
                .map(|j| j.verified)
                .unwrap_or_default();
            for job in &jobs {
                if !verified.contains_key(&relative(&job.target)) {
                    let _ = fs::remove_file(&job.target);
                }
            }
            return Err(io::Error::new(
                e.kind(),
                format!(
                    "{e}; the world stays in the {} format, running the conversion again \
                     resumes it",
                    from.name()
                ),
            ));
        }
    };
    // The commit point: every file is verified.
    append_journal(&journal_file, "committed")?;
    drop(journal_file);
    finish(
        server_dir,
        level_dir,
        &dimension_dirs,
        to,
        settings.backup.as_deref(),
    )?;
    log::info!(
        "Converted {} chunks{} and {} entity and POI records in {:.1} s: {:.1} MiB of {} \
         became {:.1} MiB of {}{}",
        stats.chunks,
        if stats.lit > 0 {
            format!(" ({} of them lit)", stats.lit)
        } else {
            String::new()
        },
        stats.records,
        started.elapsed().as_secs_f64(),
        mib(stats.bytes_in),
        from.name(),
        mib(stats.bytes_out),
        to.name(),
        settings.backup.as_ref().map_or(String::new(), |b| format!(
            "; the original files are in {}",
            b.display()
        ))
    );
    Ok(stats)
}

/// Writes a complete copy of a world in the format `to` into `target`, keeping the paths of
/// `level_dirs` below `server_dir` (the first holds the marker): `level.dat`, players, saved
/// data, data packs and every other file are copied, chunks, entities and POI converted and
/// verified, chunks of older data versions upgraded. The world is only read. To Anvil this is
/// the export of an own-format world for Vanilla; to the own format a converted copy of an
/// Anvil world.
pub fn export_world(
    server_dir: &Path,
    level_dirs: &[PathBuf],
    dimensions: &[WorldInfo],
    target: &Path,
    to: WorldFormat,
    settings: &ConvertSettings,
) -> io::Result<ConvertStats> {
    let from = to.other();
    let relative = |path: &Path| path.strip_prefix(server_dir).unwrap_or(path).to_path_buf();
    for level in level_dirs {
        let out = target.join(relative(level));
        if out.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} exists already", out.display()),
            ));
        }
    }
    unknown_dimensions(level_dirs, dimensions, from)?;
    // Worlds of their own in the default world's dimension folders stay out, as those in
    // folders beside it.
    let separate = separate_worlds(level_dirs, dimensions);
    for level in level_dirs {
        copy_tree(level, &target.join(relative(level)), from, &separate)?;
    }
    let mut jobs = Vec::new();
    for (index, info) in dimensions.iter().enumerate() {
        for (stream, folder) in STREAMS {
            let out = target.join(relative(&info.dir)).join(folder);
            for (source, region) in region_files(&info.dir.join(folder), from) {
                fs::create_dir_all(&out)?;
                let target = out.join(format!("r.{}.{}.{}", region.0, region.1, to.extension()));
                jobs.push(Job {
                    dimension: index,
                    stream,
                    region,
                    source,
                    target,
                });
            }
        }
    }
    let upgrades = match (from, level_dirs.first()) {
        (WorldFormat::Soulshale, Some(level)) => Upgrades::load(level)?,
        _ => Upgrades::none(),
    };
    let started = soulshale_platform::time::now();
    let stats = run_jobs(&jobs, dimensions, from, to, settings, &upgrades, None)?;
    if to == WorldFormat::Soulshale
        && let Some(level) = level_dirs.first()
    {
        mark_own_format(&target.join(relative(level)))?;
    }
    log::info!(
        "Wrote {} chunks and {} entity and POI records in the {} format to {} in {:.1} s",
        stats.chunks,
        stats.records,
        to.name(),
        target.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(stats)
}

/// Converts a copy of one dimension's own-format files in `dir` (`region/`, `entities/`,
/// `poi/`, e.g. a session recording's snapshot) to Anvil in place: every file is converted and
/// verified like in [`convert_world`], then its own-format copy is removed. `upgrades` are the
/// id tables of the world the files were copied from.
pub fn copy_to_anvil(
    info: &WorldInfo,
    dir: &Path,
    upgrades: &std::sync::Arc<Upgrades>,
    settings: &ConvertSettings,
) -> io::Result<ConvertStats> {
    let mut jobs = Vec::new();
    for (stream, folder) in STREAMS {
        for (source, region) in region_files(&dir.join(folder), WorldFormat::Soulshale) {
            jobs.push(Job {
                dimension: 0,
                stream,
                region,
                target: source.with_extension(WorldFormat::Anvil.extension()),
                source,
            });
        }
    }
    let stats = run_jobs(
        &jobs,
        std::slice::from_ref(info),
        WorldFormat::Soulshale,
        WorldFormat::Anvil,
        settings,
        upgrades,
        None,
    )?;
    for job in &jobs {
        fs::remove_file(&job.source)?;
    }
    Ok(stats)
}

/// Rewrites every chunk record of an own-format world in this data version (offline: the world
/// must not be running). Each region file is written next to the old one, verified and then
/// renamed over it (with `settings.backup` a copy of the old one is kept); records of not yet
/// rewritten files stay readable until the marker loses its older data versions at the end.
/// Entity and POI records are Vanilla NBT by name and keep their data version.
pub fn upgrade_world(
    server_dir: &Path,
    level_dir: &Path,
    dimensions: &[WorldInfo],
    settings: &ConvertSettings,
) -> io::Result<ConvertStats> {
    stamp_current(level_dir)?;
    let upgrades = Upgrades::load(level_dir)?;
    let mut jobs = Vec::new();
    for (index, info) in dimensions.iter().enumerate() {
        for (source, region) in region_files(&info.dir.join("region"), WorldFormat::Soulshale) {
            jobs.push(Job {
                dimension: index,
                stream: Stream::Chunk,
                region,
                target: source.with_extension("vwr.tmp"),
                source,
            });
        }
    }
    let started = soulshale_platform::time::now();
    log::info!(
        "Upgrading {} region files of {} to data version {DATA_VERSION}",
        jobs.len(),
        level_dir.display()
    );
    let stats = match run_jobs(
        &jobs,
        dimensions,
        WorldFormat::Soulshale,
        WorldFormat::Soulshale,
        settings,
        &upgrades,
        None,
    ) {
        Ok(stats) => stats,
        Err(e) => {
            for job in &jobs {
                let _ = fs::remove_file(&job.target);
            }
            return Err(e);
        }
    };
    for job in &jobs {
        if let Some(backup) = &settings.backup {
            let relative = job.source.strip_prefix(server_dir).unwrap_or(&job.source);
            let copy = backup.join(relative);
            copy.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::copy(&job.source, &copy)?;
        }
        fs::rename(&job.target, &job.source)?;
    }
    // The commit point: every record has this data version now.
    mark_own_format(level_dir)?;
    log::info!(
        "Upgraded {} chunks to data version {DATA_VERSION} in {:.1} s{}",
        stats.chunks,
        started.elapsed().as_secs_f64(),
        settings.backup.as_ref().map_or(String::new(), |b| format!(
            "; the old files are in {}",
            b.display()
        ))
    );
    Ok(stats)
}

/// Copies a folder without the region files of `format` (they are converted), the lock,
/// temporary files, the own format's `soulshale/` folder and the folders `skip`.
fn copy_tree(from: &Path, to: &Path, format: WorldFormat, skip: &[PathBuf]) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let region_file = match format {
            WorldFormat::Soulshale => name.ends_with(".vwr"),
            WorldFormat::Anvil => {
                (name.starts_with("r.") && name.ends_with(".mca"))
                    || (name.starts_with("c.") && name.ends_with(".mcc"))
            }
        };
        if region_file
            || name == "session.lock"
            || name == HINT_FILE
            || name.ends_with(".tmp")
            || (name == "soulshale" && path.join("format").exists())
            || skip.contains(&path)
        {
            continue;
        }
        if entry.file_type()?.is_dir() {
            copy_tree(&path, &to.join(&*name), format, skip)?;
        } else {
            fs::copy(&path, to.join(&*name))?;
        }
    }
    Ok(())
}

/// Converts every job on `settings.threads` threads, largest files first.
fn run_jobs(
    jobs: &[Job],
    dimensions: &[WorldInfo],
    from: WorldFormat,
    to: WorldFormat,
    settings: &ConvertSettings,
    upgrades: &std::sync::Arc<Upgrades>,
    journal: Option<(&Mutex<fs::File>, &Path)>,
) -> io::Result<ConvertStats> {
    let codecs: Vec<Codecs> = dimensions
        .iter()
        .map(|info| Codecs {
            anvil: AnvilCodec::new(info, settings.anvil_compression),
            own: OwnCodec::new(info, settings.level).with_upgrades(upgrades.clone()),
            light: settings
                .light
                .as_ref()
                .filter(|_| from == WorldFormat::Anvil && to == WorldFormat::Soulshale)
                .map(|light| (light.0)(info)),
        })
        .collect();
    let mut order: Vec<(u64, usize)> = jobs
        .iter()
        .enumerate()
        .map(|(i, job)| (fs::metadata(&job.source).map_or(0, |m| m.len()), i))
        .collect();
    order.sort_unstable_by(|a, b| b.cmp(a));
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let result: Mutex<io::Result<ConvertStats>> = Mutex::new(Ok(ConvertStats::default()));
    let failed = || result.lock().map_or(true, |r| r.is_err());
    std::thread::scope(|scope| {
        for _ in 0..settings.threads.clamp(1, jobs.len().max(1)) {
            scope.spawn(|| {
                while !failed() {
                    let Some(&(_, index)) = order.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        return;
                    };
                    let job = &jobs[index];
                    let outcome = convert_file(job, &codecs[job.dimension], from, to, settings)
                        .and_then(|stats| {
                            // The source as it was converted: a resumed run keeps the file
                            // only while the source is unchanged.
                            if let Some((file, server_dir)) = journal {
                                let (len, modified) = file_stamp(&job.source)?;
                                let target =
                                    job.target.strip_prefix(server_dir).unwrap_or(&job.target);
                                append_journal(
                                    file,
                                    &format!("{}\t{len}\t{modified}", target.display()),
                                )?;
                            }
                            Ok(stats)
                        })
                        .map_err(|e| {
                            io::Error::new(e.kind(), format!("{}: {e}", job.source.display()))
                        });
                    let mut result = result
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match (&mut *result, outcome) {
                        (Ok(total), Ok(stats)) => total.add(stats),
                        (Ok(_), Err(e)) => *result = Err(e),
                        (Err(_), _) => {}
                    }
                    drop(result);
                    let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if done.is_multiple_of(64) {
                        log::info!("Converted {done} of {} region files", jobs.len());
                    }
                }
            });
        }
    });
    result
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The slots of the 4 × 4 tile whose first slot is at `tx`, `tz`.
fn tile_slots(tx: usize, tz: usize) -> impl Iterator<Item = usize> {
    (0..16).map(move |i| tx + i % 4 + (tz + i / 4) * 32)
}

/// Writes a chunk into the converted file; `expected`: the digest its record must read back as.
fn write_chunk(
    codecs: &Codecs,
    to: WorldFormat,
    settings: &ConvertSettings,
    target: &mut OpenFile,
    chunk: &ProtoChunk,
    expected: &mut Option<u64>,
) -> io::Result<()> {
    let pos = chunk.pos;
    let at = |e: io::Error| io::Error::new(e.kind(), format!("chunk {}, {}: {e}", pos.x, pos.z));
    let (meta, raw) = codecs.own.encode_raw(chunk);
    *expected = Some(chunk_digest(&codecs.own, chunk));
    let (meta, stored) = match to {
        WorldFormat::Soulshale => (meta, zstd_compress(&raw, settings.level)?),
        WorldFormat::Anvil => {
            let (meta, stored) = codecs.anvil.encode(chunk).map_err(at)?;
            (meta, stored.to_vec())
        }
    };
    target.write(pos, meta, &stored).map_err(at)
}

/// Reads every record of a file, in 4 × 4 tile order.
fn read_all(
    file: &OpenFile,
    region: (i32, i32),
    mut each: impl FnMut(RecordRead) -> io::Result<()>,
) -> io::Result<()> {
    let mut out = Vec::with_capacity(16);
    for tile in 0..64 {
        let (tx, tz) = ((tile % 8) * 4, (tile / 8) * 4);
        let slots: Vec<usize> = tile_slots(tx, tz).collect();
        out.clear();
        file.read_many(region, &slots, &[], &mut out);
        for read in out.drain(..) {
            each(read)?;
        }
    }
    Ok(())
}

fn pos_of(region: (i32, i32), slot: usize) -> ChunkPos {
    ChunkPos::new(
        region.0 * 32 + jcast::len(slot & 31),
        region.1 * 32 + jcast::len(slot / 32),
    )
}

/// Decodes a chunk record of `format`.
fn decode_chunk(
    codecs: &Codecs,
    format: WorldFormat,
    pos: ChunkPos,
    meta: &RecordMeta,
    record: &[u8],
) -> io::Result<soulshale_chunk::ProtoChunk> {
    match format {
        WorldFormat::Anvil => codecs.anvil.decode(pos, meta, record),
        WorldFormat::Soulshale => codecs.own.decode(pos, meta, record),
    }
    .map(|chunk| chunk.value)
}

/// The NBT of an entity or POI record of `format`.
fn decode_nbt(format: WorldFormat, record: &[u8]) -> io::Result<Vec<u8>> {
    match format {
        WorldFormat::Anvil => {
            let (&id, data) = record
                .split_first()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty record"))?;
            Compression::from_id(id)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("compression {id}"))
                })?
                .decompress(data)
        }
        WorldFormat::Soulshale => zstd_decompress(record),
    }
}

fn hash(bytes: &[u8]) -> u64 {
    twox_hash::XxHash3_64::oneshot(bytes)
}

/// The digest of a chunk as the conversion verifies it: its own-format record in one form for
/// what both formats store alike. An Anvil record keeps what Vanilla's keeps: block and biome
/// containers with a compacted palette, no block light layers at level 0 (Vanilla's empty
/// `DataLayer`, read as 0 like a missing one), light arrays of one level everywhere as that
/// level (e.g. a sky light array the light engine filled with 15), post-processing marks
/// grouped by section and block entities of full chunks with `keepPacked` (#6658). Every block, biome, light level and mark still has to match.
fn chunk_digest(codec: &OwnCodec, chunk: &ProtoChunk) -> u64 {
    let mut chunk = chunk.clone();
    let c = &mut chunk.chunk;
    let mut blocks = [0; BlockStates::ENTRIES];
    let mut biomes = vec![0; BlockBiomes::ENTRIES];
    for index in 0..c.sections().len() {
        let section = &c.sections()[index];
        if section.blocks().single().is_some() && section.biomes().single().is_some() {
            continue;
        }
        section.blocks().copy_to(&mut blocks);
        section.biomes().copy_to(&mut biomes);
        *c.section_mut(index) = Section::from_containers(
            PalettedContainer::from_values(&blocks),
            PalettedContainer::from_values(&biomes),
        );
    }
    for sky in [true, false] {
        let light = c.light_mut();
        let layers = if sky {
            light.sky_mut()
        } else {
            light.block_mut()
        };
        for layer in layers {
            if let LightNibbles::Data(data) = layer
                && let Some(read) = crate::chunk_nbt::light_layer(&data[..], sky)
            {
                *layer = read;
            }
            if !sky && *layer == LightNibbles::Uniform(0) {
                *layer = LightNibbles::Absent;
            }
        }
    }
    chunk.post_processing.sort_by_key(|pos| pos.y >> 4);
    if chunk.status == ChunkStatus::Full {
        for entity in &mut chunk.block_entities {
            if let Some(nbt) = crate::chunk_nbt::marked_for_saving(&entity.nbt) {
                entity.nbt = nbt.into();
            }
        }
    }
    hash(&codec.encode_raw(&chunk).1)
}

/// Converts one region file and verifies the result.
fn convert_file(
    job: &Job,
    codecs: &Codecs,
    from: WorldFormat,
    to: WorldFormat,
    settings: &ConvertSettings,
) -> io::Result<ConvertStats> {
    let Some(source) = OpenFile::open(from, &job.source, false)? else {
        return Ok(ConvertStats::default());
    };
    let _ = fs::remove_file(&job.target);
    let mut target = OpenFile::open(to, &job.target, true)?
        .ok_or_else(|| io::Error::other("cannot create the file"))?;
    let mut stats = ConvertStats {
        files: 1,
        ..ConvertStats::default()
    };
    // Hash of the canonical form of every record written, by slot.
    let mut expected: Vec<Option<u64>> = vec![None; 1024];
    if job.stream == Stream::Chunk
        && let Some(light) = &codecs.light
    {
        let mut band = light::Band::new(codecs, &**light, &source, &job.source, job.region);
        for row in 0..8 {
            // A tile row and the rows next to it.
            let z = job.region.1 * 32 + row * 4;
            band.load_rows(z - 1, z + 5)?;
            for slot in (0..8).flat_map(|tile| tile_slots(tile * 4, jcast::index(row) * 4)) {
                let pos = pos_of(job.region, slot);
                if let Some(chunk) = band.take(pos) {
                    write_chunk(
                        codecs,
                        to,
                        settings,
                        &mut target,
                        &chunk,
                        &mut expected[slot],
                    )?;
                    stats.chunks += 1;
                }
            }
        }
        stats.lit = band.lit;
    } else {
        read_all(&source, job.region, |read| {
            let pos = pos_of(job.region, read.slot);
            let Some(record) = read.record? else {
                return Ok(());
            };
            let at =
                |e: io::Error| io::Error::new(e.kind(), format!("chunk {}, {}: {e}", pos.x, pos.z));
            if job.stream == Stream::Chunk {
                let chunk = decode_chunk(codecs, from, pos, &read.meta, &record).map_err(at)?;
                write_chunk(
                    codecs,
                    to,
                    settings,
                    &mut target,
                    &chunk,
                    &mut expected[read.slot],
                )?;
                stats.chunks += 1;
            } else {
                let nbt = decode_nbt(from, &record).map_err(at)?;
                expected[read.slot] = Some(hash(&nbt));
                let (meta, stored) = match to {
                    WorldFormat::Soulshale => (
                        RecordMeta {
                            raw_len: u32::try_from(nbt.len()).unwrap_or(u32::MAX),
                            ..RecordMeta::default()
                        },
                        zstd_compress(&nbt, settings.level)?,
                    ),
                    WorldFormat::Anvil => {
                        let mut stored = vec![settings.anvil_compression.id()];
                        stored.extend_from_slice(&settings.anvil_compression.compress(&nbt)?);
                        (RecordMeta::default(), stored)
                    }
                };
                target.write(pos, meta, &stored).map_err(at)?;
                stats.records += 1;
            }
            Ok(())
        })?;
    }
    target.commit(true)?;
    drop(target);
    drop(source);

    // Verify: every record read back from the new file decodes to what was written.
    let target = OpenFile::open(to, &job.target, false)?
        .ok_or_else(|| io::Error::other("the new file is gone"))?;
    let mut found = 0;
    read_all(&target, job.region, |read| {
        let pos = pos_of(job.region, read.slot);
        let Some(record) = read.record? else {
            return Ok(());
        };
        found += 1;
        let digest = if job.stream == Stream::Chunk {
            let chunk = decode_chunk(codecs, to, pos, &read.meta, &record)?;
            chunk_digest(&codecs.own, &chunk)
        } else {
            hash(&decode_nbt(to, &record)?)
        };
        if expected[read.slot] != Some(digest) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{}: chunk {}, {} differs after conversion",
                    job.target.display(),
                    pos.x,
                    pos.z
                ),
            ));
        }
        Ok(())
    })?;
    if found != expected.iter().flatten().count() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: records missing after conversion", job.target.display()),
        ));
    }
    stats.bytes_in = fs::metadata(&job.source)?.len();
    stats.bytes_out = fs::metadata(&job.target)?.len();
    Ok(stats)
}

/// Bytes in MiB for a log line.
#[allow(clippy::cast_precision_loss, reason = "a rounded size for a log line")]
fn mib(bytes: u64) -> f64 {
    bytes as f64 / 1048576.0
}

#[cfg(test)]
mod tests;
