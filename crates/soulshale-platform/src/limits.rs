//! What the system allows the process and what it holds: CPU and memory limits, the machine's
//! memory, the limit of open files, CPU time. The server's policy on top of them (the budget,
//! the hardware class) stays in the core; this only measures.

use std::time::Duration;

use crate::Current;

/// The limits and measurements of a backend. `None` (or a neutral value) where the target
/// does not know.
pub trait Limits {
    /// The memory limit the system sets the process in bytes, and where it comes from (a
    /// cgroup, a job object).
    fn memory_limit() -> Option<(u64, &'static str)>;
    /// The memory the process holds as its memory limit counts it, in bytes: with a cgroup
    /// limit what the cgroup holds besides droppable file pages. `None` without such a limit.
    fn limited_memory() -> Option<u64>;
    /// The smallest CPU quota in cores the system sets the process.
    fn cpu_quota() -> Option<f64>;
    /// The number of CPUs the process may run on (its affinity, the cpuset of its cgroup).
    fn allowed_cpus() -> Option<usize>;
    /// CPU time of the whole process.
    fn process_cpu() -> Duration;
    /// The machine's memory in bytes.
    fn total_memory() -> Option<u64>;
    /// The memory the machine has available now (free and droppable) in bytes.
    fn available_memory() -> Option<u64>;
    /// The resident memory of the process in bytes.
    fn resident_memory() -> Option<u64>;
    /// The CPU model's name.
    fn cpu_model() -> Option<String>;
    /// Share of the CPU time the hypervisor took since boot (0 on bare metal).
    fn steal_share() -> f64;
    /// Raises the soft limit of open files to the hard limit; returns the limit in force
    /// afterwards, if the system has one.
    fn raise_open_files() -> Option<u64>;
    /// Asks the system to drop the read-only file pages of the program and its libraries from
    /// memory; they are read from the files again on the next access.
    fn page_out_program();
    /// Whether the system backs all anonymous memory with transparent huge pages.
    fn huge_pages_always() -> bool;
    /// Turns transparent huge pages off (`true`) or back on for the whole process.
    fn set_huge_pages_off(off: bool);
}

/// See [`Limits::memory_limit`].
pub fn memory_limit() -> Option<(u64, &'static str)> {
    <Current as Limits>::memory_limit()
}

/// See [`Limits::limited_memory`].
pub fn limited_memory() -> Option<u64> {
    <Current as Limits>::limited_memory()
}

/// See [`Limits::cpu_quota`].
pub fn cpu_quota() -> Option<f64> {
    <Current as Limits>::cpu_quota()
}

/// See [`Limits::allowed_cpus`].
pub fn allowed_cpus() -> Option<usize> {
    <Current as Limits>::allowed_cpus()
}

/// See [`Limits::process_cpu`].
pub fn process_cpu() -> Duration {
    <Current as Limits>::process_cpu()
}

/// See [`Limits::total_memory`].
pub fn total_memory() -> Option<u64> {
    <Current as Limits>::total_memory()
}

/// See [`Limits::available_memory`].
pub fn available_memory() -> Option<u64> {
    <Current as Limits>::available_memory()
}

/// See [`Limits::resident_memory`].
pub fn resident_memory() -> Option<u64> {
    <Current as Limits>::resident_memory()
}

/// See [`Limits::cpu_model`].
pub fn cpu_model() -> Option<String> {
    <Current as Limits>::cpu_model()
}

/// See [`Limits::steal_share`].
pub fn steal_share() -> f64 {
    <Current as Limits>::steal_share()
}

/// See [`Limits::raise_open_files`].
pub fn raise_open_files() -> Option<u64> {
    <Current as Limits>::raise_open_files()
}

/// See [`Limits::page_out_program`].
pub fn page_out_program() {
    <Current as Limits>::page_out_program();
}

/// See [`Limits::huge_pages_always`].
pub fn huge_pages_always() -> bool {
    <Current as Limits>::huge_pages_always()
}

/// See [`Limits::set_huge_pages_off`].
pub fn set_huge_pages_off(off: bool) {
    <Current as Limits>::set_huge_pages_off(off);
}
