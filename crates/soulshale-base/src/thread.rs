//! Threads of the server: their stack and their scheduling priority.

/// Sets the calling thread's nice value (Linux; elsewhere nothing happens). Raising it needs no
/// rights; lowering it below the current value usually does and fails then.
///
/// # Errors
/// When the system does not allow it (a sandbox or seccomp filter, or a lower value without
/// the right to).
pub fn set_nice(nice: i32) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain syscalls on the calling thread.
        unsafe {
            let tid = libc::syscall(libc::SYS_gettid);
            let tid = libc::id_t::try_from(tid).map_err(std::io::Error::other)?;
            if libc::setpriority(libc::PRIO_PROCESS, tid, nice) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = nice;
    Ok(())
}

/// Moves the calling thread to the idle scheduling class (Linux `SCHED_IDLE`; elsewhere
/// nothing happens): it runs only when no thread of a normal class wants the core, and a
/// waking normal thread takes the core from it at once. Needs no rights.
///
/// # Errors
/// When the system does not allow it (a sandbox or seccomp filter).
pub fn set_idle_class() -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // Zeroed instead of a struct literal: musl's `sched_param` has more fields than glibc's.
        // SAFETY: `sched_param` is plain integers; all zeroes is a valid value (priority 0).
        let param: libc::sched_param = unsafe { std::mem::zeroed() };
        // SAFETY: a plain syscall on the calling thread (pid 0) with a valid parameter.
        if unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &raw const param) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The calling thread's nice value (0 where it cannot be read).
pub fn nice() -> i32 {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain syscalls on the calling thread; `errno` is cleared first because -1 is
        // also a valid result.
        unsafe {
            let tid = libc::syscall(libc::SYS_gettid);
            let Ok(tid) = libc::id_t::try_from(tid) else {
                return 0;
            };
            *libc::__errno_location() = 0;
            let nice = libc::getpriority(libc::PRIO_PROCESS, tid);
            if *libc::__errno_location() == 0 {
                return nice;
            }
        }
    }
    0
}

/// Stack size of every thread the server starts. Plugin code runs on many of them (handlers,
/// tasks, generators), a JVM's too: HotSpot takes the stack bounds of a thread when it first
/// calls into Java and, on Windows, writes a fixed zone below the stack pointer at each entry,
/// so a thread needs room for that on top of its own work. Deep recursions (functions,
/// redstone, generation) run on them as well. Only touched pages take memory: the reservation
/// costs address space alone, which 32-bit systems have little of.
pub const STACK: usize = if cfg!(target_pointer_width = "64") {
    16 << 20
} else {
    4 << 20
};

/// A builder for a thread named `name` with the stack of [`STACK`], on every system the same:
/// the server starts its threads only through it (clippy.toml disallows the others).
#[expect(
    clippy::disallowed_methods,
    reason = "the one place that builds threads"
)]
pub fn named(name: String) -> std::thread::Builder {
    std::thread::Builder::new().name(name).stack_size(STACK)
}

/// The name the system knows the calling thread by (Linux: a JVM names its threads there, at
/// most 15 bytes), for threads the server did not start; `None` elsewhere and for threads
/// without one.
pub fn os_name() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        nix::sys::prctl::get_name()
            .ok()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}
