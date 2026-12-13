//! The native backend: Linux, macOS and Windows, through std and the system's C library.

pub(crate) mod dylib;
mod env;
mod fault;
mod fs;
mod http;
mod limits;
pub(crate) mod net;
mod process;
mod random;
mod stack;
mod thread;
mod time;

/// The native backend.
#[derive(Clone, Copy, Debug)]
pub struct Native;

/// Native processes have no host that takes status events ([`crate::embed::host_event`]).
pub(crate) fn host_event(_json: &str) -> bool {
    false
}
