//! The program that embeds the server and shows it in a user interface of its own: the web
//! shell's page gets the server's status events through its host.

/// Hands one status event (one JSON object) to the host that runs the process. Returns
/// `false` where the target's host takes none (native processes, plain WASI): there an
/// embedder registers its callback on the server instead.
pub fn host_event(json: &str) -> bool {
    crate::backend::host_event(json)
}

/// The size of the process's linear memory in bytes (WASI), which only grows: what runs into
/// the memory limit the host set. `None` on native targets.
pub fn memory_size() -> Option<u64> {
    crate::backend::memory_size()
}
