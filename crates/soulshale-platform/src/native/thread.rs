use std::io;
use std::num::NonZeroUsize;
use std::time::Duration;

use super::Native;
use crate::thread::{STACK, ThreadClass, Threads};

impl Threads for Native {
    const CLASSES: bool = cfg!(target_os = "linux");

    #[expect(
        clippy::disallowed_methods,
        reason = "the one place that builds threads"
    )]
    #[inline]
    fn builder(name: String) -> std::thread::Builder {
        std::thread::Builder::new().name(name).stack_size(STACK)
    }

    #[inline]
    fn set_class(class: ThreadClass) -> io::Result<()> {
        match class {
            ThreadClass::Nice(nice) => set_nice(nice),
            ThreadClass::Idle => set_idle(),
        }
    }

    #[inline]
    fn nice() -> i32 {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: plain syscalls on the calling thread; `errno` is cleared first because -1
            // is also a valid result.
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

    #[inline]
    fn cores() -> Option<NonZeroUsize> {
        std::thread::available_parallelism().ok()
    }

    #[inline]
    fn sleep(duration: Duration) {
        std::thread::sleep(duration);
    }

    fn os_name() -> Option<String> {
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
}

/// Sets the calling thread's nice value (Linux; elsewhere nothing happens).
fn set_nice(nice: i32) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain syscalls on the calling thread.
        unsafe {
            let tid = libc::syscall(libc::SYS_gettid);
            let tid = libc::id_t::try_from(tid).map_err(io::Error::other)?;
            if libc::setpriority(libc::PRIO_PROCESS, tid, nice) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = nice;
    Ok(())
}

/// Moves the calling thread to the idle scheduling class (Linux `SCHED_IDLE`; elsewhere
/// nothing happens).
fn set_idle() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // Zeroed instead of a struct literal: musl's `sched_param` has more fields than glibc's.
        // SAFETY: `sched_param` is plain integers; all zeroes is a valid value (priority 0). A
        // plain syscall on the calling thread (pid 0) with that parameter.
        let set = unsafe {
            let param: libc::sched_param = std::mem::zeroed();
            libc::sched_setscheduler(0, libc::SCHED_IDLE, &raw const param)
        };
        if set != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
