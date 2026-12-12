//! Figures for Soulshale's own commands (#250), read only when a command asks: the process
//! (memory and CPU from `/proc`) and what each world holds (chunks, entities, block entities
//! and their memory). The ticks keep nothing for them beyond the tick history of
//! [`TickTimes`](crate::tick_rate::TickTimes) and the profiler's flag.
#![allow(
    clippy::cast_precision_loss,
    reason = "statistics, timings and test data: counts and durations stay far below 2^52 and the target ranges"
)]

use soulshale_base::jcast;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_data::entity::EntityTypeId;

use crate::profiler::Profiler;
use crate::profiler::lag::LagReport;
use crate::world::ServerWorld;

/// Server-wide state of the diagnostics (in [`Global`](crate::global::Global)).
#[derive(Debug)]
pub(crate) struct Diagnostics {
    /// `/soulshale profile` and `/soulshale lag`.
    pub(crate) profiler: Profiler,
    /// The report of the last `/soulshale lag`, for its pages.
    pub(crate) lag: Mutex<Option<Arc<LagReport>>>,
    /// When the server started.
    pub(crate) started: Instant,
    /// The CPU time of the process at the last `/soulshale status`.
    cpu: Mutex<Option<(Instant, f64)>>,
}

impl Diagnostics {
    pub(crate) fn new() -> Self {
        Diagnostics {
            profiler: Profiler::default(),
            lag: Mutex::new(None),
            started: Instant::now(),
            cpu: Mutex::new(None),
        }
    }

    /// The CPU use of the process in percent of one core since the last call (at most the
    /// last minute is not tracked: the first call covers the time since the start), and the
    /// time it covers.
    pub(crate) fn cpu_percent(&self, cpu_seconds: f64) -> (f64, Duration) {
        let now = Instant::now();
        let mut last = self
            .cpu
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (since, before) = last.unwrap_or((self.started, 0.0));
        *last = Some((now, cpu_seconds));
        let wall = now.saturating_duration_since(since);
        let percent = if wall.as_secs_f64() > 0.0 {
            (cpu_seconds - before).max(0.0) * 100.0 / wall.as_secs_f64()
        } else {
            0.0
        };
        (percent, wall)
    }
}

/// What the operating system tells about the process.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ProcessStats {
    /// Resident memory in bytes (the working set on Windows).
    pub(crate) rss: Option<u64>,
    /// Resident memory the process holds itself in bytes (Linux: `RssAnon` + `RssShmem`): the
    /// resident memory without the pages of the program and library files, which the system
    /// drops and reads again when memory runs short instead of counting them against a limit.
    pub(crate) owned: Option<u64>,
    /// Peak resident memory in bytes.
    pub(crate) peak: Option<u64>,
    /// Threads of the process.
    pub(crate) threads: Option<u64>,
    /// User and system CPU time in seconds.
    pub(crate) cpu_seconds: Option<f64>,
}

/// Reads the process figures: `/proc` on Linux, `proc_pidinfo` and `getrusage` on macOS,
/// `GetProcessMemoryInfo` and `GetProcessTimes` on Windows; `None` what can't be read.
pub(crate) fn process() -> ProcessStats {
    platform_process()
}

/// Resident memory in transparent huge pages in bytes (Linux: `AnonHugePages`); `None` where
/// the system does not tell. Walks the process's page tables, only on demand.
pub(crate) fn huge_pages() -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    rollup
        .lines()
        .find_map(|line| line.strip_prefix("AnonHugePages:"))
        .and_then(|kib| kib.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        .map(|kib| kib << 10)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn platform_process() -> ProcessStats {
    let mut stats = std::fs::read_to_string("/proc/self/status")
        .map(|s| parse_status(&s))
        .unwrap_or_default();
    let ticks = clock_ticks_per_second();
    stats.cpu_seconds = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|s| parse_stat_ticks(&s))
        .filter(|_| ticks > 0)
        .map(|t| t as f64 / jcast::l2d(ticks));
    stats
}

#[cfg(target_os = "macos")]
fn platform_process() -> ProcessStats {
    // SAFETY: both are plain C structs for which all zero bytes are valid.
    let (mut task, mut usage): (libc::proc_taskinfo, libc::rusage) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_taskinfo>()).unwrap_or(0);
    // SAFETY: `task` is a writable buffer of `size` bytes for the `PROC_PIDTASKINFO` record.
    let read = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            (&raw mut task).cast(),
            size,
        )
    };
    let task = (size > 0 && read == size).then_some(task);
    // SAFETY: `usage` is a valid, writable rusage.
    let usage =
        (unsafe { libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) } == 0).then_some(usage);
    let seconds = |t: libc::timeval| t.tv_sec as f64 + f64::from(t.tv_usec) / 1e6;
    ProcessStats {
        rss: task.map(|t| t.pti_resident_size).filter(|&r| r > 0),
        owned: None,
        // `ru_maxrss` is in bytes on macOS.
        peak: usage
            .and_then(|u| u64::try_from(u.ru_maxrss).ok())
            .filter(|&p| p > 0),
        threads: task.and_then(|t| u64::try_from(t.pti_threadnum).ok()),
        cpu_seconds: usage.map(|u| seconds(u.ru_utime) + seconds(u.ru_stime)),
    }
}

#[cfg(windows)]
fn platform_process() -> ProcessStats {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).unwrap_or(0);
    // SAFETY: a plain C struct for which all zero bytes are valid.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = size;
    // SAFETY: the pseudo handle of the own process needs no closing; `counters` is writable
    // and `size` bytes long.
    let memory = (unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, size) }
        != 0)
        .then_some(counters);
    let empty = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (empty, empty, empty, empty);
    // SAFETY: all four are valid, writable FILETIMEs.
    let times = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    } != 0;
    // FILETIME counts 100-nanosecond units.
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    ProcessStats {
        rss: memory.map(|m| m.WorkingSetSize as u64).filter(|&r| r > 0),
        owned: None,
        peak: memory
            .map(|m| m.PeakWorkingSetSize as u64)
            .filter(|&p| p > 0),
        threads: None,
        cpu_seconds: times.then(|| {
            Duration::from_nanos((ticks(kernel) + ticks(user)).saturating_mul(100)).as_secs_f64()
        }),
    }
}

/// `sysconf(_SC_CLK_TCK)`: the unit of the CPU times in `/proc/self/stat`.
#[cfg(all(unix, not(target_os = "macos")))]
#[allow(
    clippy::useless_conversion,
    reason = "`c_long` is `i32` on 32-bit targets"
)]
fn clock_ticks_per_second() -> i64 {
    nix::unistd::sysconf(nix::unistd::SysconfVar::CLK_TCK)
        .ok()
        .flatten()
        .map_or(0, i64::from)
}

#[cfg(not(any(unix, windows)))]
fn clock_ticks_per_second() -> i64 {
    0
}

/// `VmRSS`, `VmHWM` and `Threads` of `/proc/self/status`.
#[cfg(not(any(target_os = "macos", windows)))]
fn parse_status(text: &str) -> ProcessStats {
    let mut stats = ProcessStats::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let number = || value.split_whitespace().next()?.parse::<u64>().ok();
        match key {
            "VmRSS" => stats.rss = number().map(|kib| kib * 1024),
            "RssAnon" | "RssShmem" => {
                stats.owned = number().map(|kib| stats.owned.unwrap_or(0) + kib * 1024);
            }
            "VmHWM" => stats.peak = number().map(|kib| kib * 1024),
            "Threads" => stats.threads = number(),
            _ => {}
        }
    }
    stats
}

/// `utime + stime` (clock ticks) of `/proc/self/stat`: fields 14 and 15, counted after the
/// command name in parentheses (which may hold spaces).
#[cfg(not(any(target_os = "macos", windows)))]
fn parse_stat_ticks(text: &str) -> Option<u64> {
    let rest = text.get(text.rfind(')')? + 1..)?;
    let mut fields = rest.split_whitespace().skip(11);
    let user = fields.next()?.parse::<u64>().ok()?;
    let system = fields.next()?.parse::<u64>().ok()?;
    Some(user + system)
}

/// What a command wants to know of each world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Detail {
    /// Counts only.
    Counts,
    /// Counts and memory.
    Memory,
    /// Counts and the chunks with the most entities and block entities.
    Chunks,
    /// Counts, entities by type and the chunks with the most entities (of one type).
    Entities(Option<EntityTypeId>),
}

/// The memory a world's data takes, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WorldMemory {
    pub(crate) chunks: usize,
    pub(crate) entities: usize,
    pub(crate) block_entities: usize,
    /// The chunk packets cached for sending.
    pub(crate) packets: usize,
    /// What the chunks carry for storage besides blocks, light and heightmaps.
    pub(crate) chunk_stored: usize,
    /// What chunks being generated keep between their steps (the generator's state, noise
    /// biomes).
    pub(crate) generation_state: usize,
    /// The chunk copies the generation jobs running now work on, and how many jobs run.
    pub(crate) generation: usize,
    pub(crate) generation_jobs: usize,
    /// The world generator's tables are in memory.
    pub(crate) generator: bool,
}

/// One chunk of a top list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChunkCount {
    pub(crate) pos: ChunkPos,
    pub(crate) entities: usize,
    pub(crate) block_entities: usize,
    /// The most frequent entity types in the chunk.
    pub(crate) types: Vec<(EntityTypeId, usize)>,
}

/// What a world reports of itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct WorldSnapshot {
    pub(crate) dimension: String,
    pub(crate) chunks: usize,
    pub(crate) full_chunks: usize,
    pub(crate) entities: usize,
    pub(crate) block_entities: usize,
    pub(crate) ticking_block_entities: usize,
    pub(crate) players: usize,
    pub(crate) memory: Option<WorldMemory>,
    pub(crate) top_chunks: Vec<ChunkCount>,
    /// Entities by type, most first.
    pub(crate) types: Vec<(EntityTypeId, usize)>,
}

/// Entries of the top lists.
pub(crate) const TOP: usize = 10;

/// The figures of a world (on its thread, between its ticks).
pub(crate) fn snapshot(world: &ServerWorld, detail: Detail) -> WorldSnapshot {
    let level = world.level();
    let entities = &level.entities;
    let store = &entities.store;
    let mut snapshot = WorldSnapshot {
        dimension: world.dimension().to_owned(),
        chunks: level.chunks.loaded(),
        full_chunks: level.chunks.full(),
        entities: store.len(),
        block_entities: level.block_entities.len(),
        ticking_block_entities: level.block_entities.ticking(),
        players: entities.player_count(),
        ..WorldSnapshot::default()
    };
    let kinds = store.columns().kind.iter().zip(&store.columns().pos);
    match detail {
        Detail::Counts => {}
        Detail::Memory => {
            let (generation_jobs, generation) = level.chunks.generator_jobs();
            let (chunk_stored, generation_state) = level.chunks.carried_memory_bytes();
            snapshot.memory = Some(WorldMemory {
                chunks: level.chunks.memory_bytes(),
                entities: entity_bytes(entities),
                block_entities: level.block_entities.memory_bytes(),
                packets: world.chunk_packet_bytes(),
                chunk_stored,
                generation_state,
                generation,
                generation_jobs,
                generator: level.chunks.generator_in_memory(),
            });
        }
        Detail::Chunks | Detail::Entities(_) => {
            let only = match detail {
                Detail::Entities(only) => only,
                _ => None,
            };
            let mut types: FxHashMap<EntityTypeId, usize> = FxHashMap::default();
            let mut chunks: FxHashMap<ChunkPos, (usize, usize)> = FxHashMap::default();
            for (kind, pos) in kinds.clone() {
                *types.entry(*kind).or_default() += 1;
                if only.is_none_or(|o| o == *kind) {
                    let chunk = ChunkPos::new(
                        jcast::d2i(pos.x.floor()) >> 4,
                        jcast::d2i(pos.z.floor()) >> 4,
                    );
                    chunks.entry(chunk).or_default().0 += 1;
                }
            }
            if detail == Detail::Chunks {
                for (chunk, count) in level.block_entities.per_chunk() {
                    chunks.entry(chunk).or_default().1 += count;
                }
            }
            snapshot.types = top(types.into_iter().collect(), usize::MAX);
            let mut list: Vec<(ChunkPos, (usize, usize))> = chunks.into_iter().collect();
            list.sort_by(|a, b| {
                (b.1.0 + b.1.1)
                    .cmp(&(a.1.0 + a.1.1))
                    .then(a.0.x.cmp(&b.0.x))
                    .then(a.0.z.cmp(&b.0.z))
            });
            list.truncate(TOP);
            snapshot.top_chunks = list
                .into_iter()
                .map(|(pos, (entities, block_entities))| {
                    let mut in_chunk: FxHashMap<EntityTypeId, usize> = FxHashMap::default();
                    for (kind, p) in kinds.clone() {
                        if jcast::d2i(p.x.floor()) >> 4 == pos.x
                            && jcast::d2i(p.z.floor()) >> 4 == pos.z
                        {
                            *in_chunk.entry(*kind).or_default() += 1;
                        }
                    }
                    ChunkCount {
                        pos,
                        entities,
                        block_entities,
                        types: top(in_chunk.into_iter().collect(), 3),
                    }
                })
                .collect();
        }
    }
    snapshot
}

/// Sorted by count (most first, then by id), at most `n`.
fn top(mut list: Vec<(EntityTypeId, usize)>, n: usize) -> Vec<(EntityTypeId, usize)> {
    list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    list.truncate(n);
    list
}

/// The bytes of the entities' columns and kind data (heap data behind them not counted).
fn entity_bytes(entities: &soulshale_game::entities::Entities) -> usize {
    fn vec<T>(v: &[T]) -> usize {
        std::mem::size_of_val(v)
    }
    fn dense<T>(d: &soulshale_world::entity::Dense<T>) -> usize {
        d.len() * size_of::<T>()
    }
    let c = entities.store.columns();
    let columns = vec(&c.id)
        + vec(&c.network_id)
        + vec(&c.uuid)
        + vec(&c.kind)
        + vec(&c.kind_row)
        + vec(&c.pos)
        + vec(&c.old_pos)
        + vec(&c.velocity)
        + vec(&c.rot)
        + vec(&c.dims)
        + vec(&c.aabb)
        + vec(&c.flags)
        + vec(&c.pose)
        + vec(&c.section)
        + vec(&c.tick_seq);
    let p = entities.kinds();
    let kinds = p.players.len() * size_of::<soulshale_game::player::PlayerData>()
        + dense(&p.items)
        + dense(&p.falling_blocks)
        + dense(&p.mobs)
        + dense(&p.arrows)
        + dense(&p.primed_tnts)
        + dense(&p.clouds)
        + dense(&p.experience_orbs)
        + dense(&p.specials);
    columns + kinds
}

/// Bytes as `12.3 MiB`.
pub(crate) fn bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS.get(unit).copied().unwrap_or("B"))
    }
}

/// A duration as `2d 3h 4m 5s` (leading zero units left out).
pub(crate) fn uptime(d: Duration) -> String {
    let s = d.as_secs();
    let (days, hours, minutes, seconds) = (s / 86_400, s / 3600 % 24, s / 60 % 60, s % 60);
    if days > 0 {
        format!("{days}d {hours}h {minutes}m {seconds}s")
    } else if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(any(target_os = "macos", windows)))]
    fn reads_proc_status_and_stat() {
        let status = "Name:\tsoulshale\nVmHWM:\t  2048 kB\nVmRSS:\t  1024 kB\nRssAnon:\t  600 kB\n\
                      RssFile:\t  400 kB\nRssShmem:\t  24 kB\nThreads:\t17\n";
        let s = parse_status(status);
        assert_eq!(s.rss, Some(1024 * 1024));
        assert_eq!(s.owned, Some(624 * 1024));
        assert_eq!(s.peak, Some(2048 * 1024));
        assert_eq!(s.threads, Some(17));
        let stat = "42 (my server) S 1 42 42 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 17 0";
        assert_eq!(parse_stat_ticks(stat), Some(300));
        assert_eq!(parse_stat_ticks("garbage"), None);
    }

    /// The live process answers on Linux, macOS and Windows (#565).
    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn reads_the_live_process() {
        let p = process();
        assert!(p.rss.is_some_and(|r| r > 0), "{p:?}");
        assert!(p.peak.is_some_and(|r| r > 0), "{p:?}");
        assert!(p.cpu_seconds.is_some(), "{p:?}");
    }

    #[test]
    fn formats_bytes_and_uptime() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
        assert_eq!(uptime(Duration::from_secs(59)), "59s");
        assert_eq!(uptime(Duration::from_secs(3 * 3600 + 61)), "3h 1m 1s");
        assert_eq!(uptime(Duration::from_secs(90_061)), "1d 1h 1m 1s");
    }

    #[test]
    fn cpu_percent_covers_the_time_since_the_last_call() {
        let d = Diagnostics::new();
        let (_, first) = d.cpu_percent(0.0);
        let (percent, second) = d.cpu_percent(0.0);
        assert!(second <= first + Duration::from_secs(1));
        assert!(percent.abs() < f64::EPSILON);
    }

    #[test]
    fn top_sorts_by_count_then_id() {
        let a = EntityTypeId(1);
        let b = EntityTypeId(2);
        let c = EntityTypeId(3);
        assert_eq!(top(vec![(c, 1), (b, 5), (a, 5)], 2), vec![(a, 5), (b, 5)]);
    }
}
