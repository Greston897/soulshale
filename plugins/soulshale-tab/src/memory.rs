//! The memory the `%memory-used%` and `%memory-max%` placeholders show: the server's control
//! group (cgroup v2: what a service manager or a container limits, without the inactive file
//! cache the kernel reclaims first), or without one the process's resident memory. The limit is
//! the lowest `memory.max` of the group and its parents, if any. Only Linux has these files;
//! elsewhere both are unknown and the placeholders show `0` and `unlimited`.

use std::path::{Path, PathBuf};

/// The root of the cgroup v2 hierarchy.
const CGROUP_ROOT: &str = "/sys/fs/cgroup";
/// A megabyte in bytes.
const MB: u64 = 1024 * 1024;

/// What the placeholders show, in megabytes: `(used, limit)`, the limit `None` when there is none.
pub(crate) fn megabytes() -> (u64, Option<u64>) {
    let (used, limit) = bytes();
    (used / MB, limit.map(|limit| limit / MB))
}

/// The used and the limit in bytes (both 0 when unknown).
fn bytes() -> (u64, Option<u64>) {
    if let Some(dir) = own_cgroup() {
        if let Some(current) = read_u64(&dir.join("memory.current")) {
            let inactive = std::fs::read_to_string(dir.join("memory.stat"))
                .ok()
                .and_then(|text| stat(&text, "inactive_file"))
                .unwrap_or(0);
            let limit = ancestors(&dir)
                .filter_map(|d| read_u64(&d.join("memory.max")))
                .min();
            return (current.saturating_sub(inactive), limit);
        }
    }
    // Without a group: the resident memory of the process.
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        })
        .map_or(0, |kib| kib * 1024);
    (rss, None)
}

/// The directory of the process's cgroup (v2, the `0::` line of `/proc/self/cgroup`) when it
/// has a memory controller.
fn own_cgroup() -> Option<PathBuf> {
    let text = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = text.lines().find_map(|line| line.strip_prefix("0::"))?;
    let dir = Path::new(CGROUP_ROOT).join(path.trim_start_matches('/'));
    dir.join("memory.current").is_file().then_some(dir)
}

/// The directory and its parents up to the root of the hierarchy.
fn ancestors(dir: &Path) -> impl Iterator<Item = &Path> {
    dir.ancestors().take_while(|d| d.starts_with(CGROUP_ROOT))
}

fn read_u64(path: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    // `max` is no limit.
    text.trim().parse().ok()
}

/// The value of `key` in a `key value` per line file (`memory.stat`).
fn stat(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        (parts.next()? == key)
            .then(|| parts.next()?.parse().ok())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_files_are_read_by_key() {
        let text = "anon 100\ninactive_file 42\nactive_file 7\n";
        assert_eq!(stat(text, "inactive_file"), Some(42));
        assert_eq!(stat(text, "missing"), None);
    }

    #[test]
    fn ancestors_stop_at_the_root() {
        let dir = Path::new("/sys/fs/cgroup/system.slice/app.service");
        let found: Vec<&Path> = ancestors(dir).collect();
        assert_eq!(found.last().copied(), Some(Path::new(CGROUP_ROOT)));
        assert_eq!(found.len(), 3);
    }
}
