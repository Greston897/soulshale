//! Crash attribution.
//!
//! Around every call into a plugin the host records the plugin in a per-thread slot. The
//! watchdog lists the slots of hanging threads; a fatal signal (segfault, abort) appends the
//! plugins active at that moment to `plugins/.crashed`, a watchdog kill the plugins active on
//! the threads that run a tick (the hanging ones; [`tick_enter`]). The server
//! always starts again: a plugin listed there with the same build (same SHA-256) loads again,
//! unless it crashed the server at the last two runs in a row within a short time (a crash
//! loop); then one start goes without it (see [`review`]).

use crate::lockcheck::CheckedMutex;
use soulshale_abi as abi;
use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::fmt::Write as _;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::{OnceLock, PoisonError};

/// The crash file in the plugin folder.
pub(crate) const CRASH_FILE: &str = ".crashed";

/// What a crash records about a plugin: its id and a ready line for the crash file.
#[derive(Debug)]
pub(crate) struct Tag {
    pub(crate) id: String,
    /// `<id>\t<sha256>\n`, written as is from a signal handler.
    line: Box<[u8]>,
}

impl Tag {
    /// A tag for a plugin; leaked, plugins are never unloaded.
    pub(crate) fn new(id: &str, sha256: &str) -> &'static Tag {
        Box::leak(Box::new(Tag {
            id: id.to_owned(),
            line: format!("{id}\t{sha256}\n").into_bytes().into_boxed_slice(),
        }))
    }
}

/// The plugin a thread is in right now.
#[derive(Debug)]
struct Slot {
    thread: String,
    plugin: AtomicPtr<Tag>,
    /// Ticks (or world tasks) the thread runs right now; written by the thread only.
    ticking: AtomicU32,
}

static SLOTS: CheckedMutex<Vec<&'static Slot>> = CheckedMutex::new("crash.slots", Vec::new());

thread_local! {
    static SLOT: Cell<Option<&'static Slot>> = const { Cell::new(None) };
}

fn slot() -> &'static Slot {
    SLOT.with(|cell| {
        if let Some(slot) = cell.get() {
            return slot;
        }
        let thread = std::thread::current();
        let slot: &'static Slot = Box::leak(Box::new(Slot {
            thread: thread.name().unwrap_or("unnamed").to_owned(),
            plugin: AtomicPtr::new(ptr::null_mut()),
            ticking: AtomicU32::new(0),
        }));
        SLOTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(slot);
        cell.set(Some(slot));
        slot
    })
}

/// Marks this thread as inside `tag` until dropped.
#[derive(Debug)]
pub(crate) struct Entered {
    slot: &'static Slot,
    previous: *mut Tag,
    /// The length of [`ENTERED`] before this call.
    depth: usize,
}

impl Drop for Entered {
    fn drop(&mut self) {
        self.slot.plugin.store(self.previous, Ordering::Release);
        ENTERED.with_borrow_mut(|tags| tags.truncate(self.depth));
    }
}

thread_local! {
    /// The plugins whose calls are running on this thread, outermost first.
    static ENTERED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// Whether this thread runs a call into a plugin right now (a callback of any plugin).
pub(crate) fn in_plugin_call() -> bool {
    ENTERED.with_borrow(|tags| !tags.is_empty())
}

/// Why a call into a plugin was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Refused {
    /// The thread is inside the plugin already (directly or through other plugins) and the
    /// call may not nest.
    Reentered,
    /// [`abi::limits::MAX_CALL_DEPTH`] calls are nested already.
    TooDeep,
    /// The serialized plugin runs on a thread that waits, directly or through other threads,
    /// for a plugin this thread is in: waiting would deadlock (never returned by [`enter`]).
    Deadlock,
}

/// Enters a plugin on this thread. Refused when the thread is inside it already (a host
/// function of the plugin led back into it, also through other plugins: A, B, A) unless
/// `nested` allows that ([`abi::subscribe_flag::NESTED`]), and beyond
/// [`abi::limits::MAX_CALL_DEPTH`] nested calls.
pub(crate) fn enter(tag: &'static Tag, nested: bool) -> Result<Entered, Refused> {
    let slot = slot();
    let tag = ptr::from_ref(tag).cast_mut();
    let depth = ENTERED.with_borrow_mut(|tags| {
        if !nested && tags.contains(&tag.addr()) {
            return Err(Refused::Reentered);
        }
        let depth = tags.len();
        if u32::try_from(depth).map_or(true, |d| d >= abi::limits::MAX_CALL_DEPTH) {
            return Err(Refused::TooDeep);
        }
        tags.push(tag.expose_provenance());
        Ok(depth)
    })?;
    let previous = slot.plugin.swap(tag, Ordering::AcqRel);
    Ok(Entered {
        slot,
        previous,
        depth,
    })
}

/// The ids of the plugins whose calls are running on this thread, outermost first.
pub(crate) fn current_chain() -> Vec<String> {
    ENTERED.with_borrow(|tags| {
        tags.iter()
            .map(|&addr| {
                // SAFETY: entries are exposed addresses of leaked tags, never freed.
                let tag = unsafe { &*ptr::with_exposed_provenance::<Tag>(addr) };
                tag.id.clone()
            })
            .collect()
    })
}

/// The plugin the current thread is in, if any.
pub fn current_plugin() -> Option<String> {
    let slot = SLOT.with(Cell::get)?;
    // SAFETY: tags are leaked and never freed.
    unsafe { slot.plugin.load(Ordering::Acquire).as_ref() }.map(|t| t.id.clone())
}

/// Threads that are inside a plugin right now: `(thread name, plugin id)`. For watchdog and
/// crash reports.
pub fn active_plugins() -> Vec<(String, String)> {
    SLOTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(|slot| {
            // SAFETY: tags are leaked and never freed.
            let tag = unsafe { slot.plugin.load(Ordering::Acquire).as_ref() }?;
            Some((slot.thread.clone(), tag.id.clone()))
        })
        .collect()
}

/// The crash file of the running host, as a C string for the signal handler.
static CRASH_PATH: OnceLock<CString> = OnceLock::new();
/// The log file a fatal crash writes its line to, as a C string for the signal handler.
#[cfg(unix)]
static LOG_PATH: OnceLock<CString> = OnceLock::new();

/// Remembers where crashes are recorded and installs the fatal crash handlers (once).
pub(crate) fn install(plugins_dir: &Path) {
    let path = plugins_dir.join(CRASH_FILE);
    if let Ok(c) = CString::new(path.to_string_lossy().into_owned()) {
        let _ = CRASH_PATH.set(c);
    }
    #[cfg(windows)]
    let _ = exceptions::CRASH_PATH.set(exceptions::wide(&path));
    install_handlers();
}

/// A fatal crash (segfault, abort, a Windows access violation or stack overflow) also writes
/// its line to `log_file` (`logs/latest.log`): the log writer's thread does not get to it any
/// more. Installs the fatal crash handlers (once), also without plugins.
pub fn log_fatal_to(log_file: &Path) {
    #[cfg(unix)]
    if let Ok(c) = CString::new(log_file.to_string_lossy().into_owned()) {
        let _ = LOG_PATH.set(c);
    }
    #[cfg(windows)]
    let _ = exceptions::LOG_PATH.set(exceptions::wide(log_file));
    install_handlers();
}

#[cfg(windows)]
mod stack_growth;

fn install_handlers() {
    #[cfg(unix)]
    signals::install();
    #[cfg(windows)]
    {
        exceptions::install();
        stack_growth::install();
    }
}

/// The line of a fatal crash, built without the heap inside a signal or exception handler.
#[cfg(any(unix, windows))]
struct FatalLine {
    buf: [u8; 640],
    len: usize,
}

#[cfg(any(unix, windows))]
impl FatalLine {
    /// `[hh:mm:ss] [<thread>/ERROR]: Fatal <what> in thread <thread>`, then the plugin the
    /// thread was in and where that is recorded, ending with a line break. `secs` are the
    /// seconds since 1970 (UTC, as the log's times).
    fn new(secs: u64, what: &[u8], thread: &[u8], tag: Option<&Tag>) -> Self {
        let mut line = FatalLine {
            buf: [0; 640],
            len: 0,
        };
        line.push(b"[");
        line.number((secs / 3600) % 24);
        line.push(b":");
        line.number((secs / 60) % 60);
        line.push(b":");
        line.number(secs % 60);
        line.push(b"] [");
        line.push(thread);
        line.push(b"/ERROR]: Fatal ");
        line.push(what);
        line.push(b" in thread \"");
        line.push(thread);
        line.push(b"\"");
        if let Some(tag) = tag {
            line.push(b" during a call into plugin ");
            line.push(tag.id.as_bytes());
            line.push(b" (recorded in ");
            line.push(CRASH_PATH.get().map_or(&b".crashed"[..], |p| p.as_bytes()));
            line.push(b"; the crash report of a Java plugin is hs_err_pid<pid>.log in logs/ or the server folder)");
        }
        line.push(b"\n");
        line
    }

    fn push(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(self.buf.len().saturating_sub(self.len));
        if let (Some(to), Some(from)) = (self.buf.get_mut(self.len..self.len + n), bytes.get(..n)) {
            to.copy_from_slice(from);
            self.len += n;
        }
    }

    /// Two decimal digits.
    fn number(&mut self, value: u64) {
        let digits = [b'0' + (value / 10 % 10) as u8, b'0' + (value % 10) as u8];
        self.push(&digits);
    }

    fn bytes(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or_default()
    }
}

/// This thread starts a tick or a world task the watchdog watches (its heartbeat).
pub fn tick_enter() {
    let slot = slot();
    slot.ticking.store(
        slot.ticking.load(Ordering::Relaxed).saturating_add(1),
        Ordering::Relaxed,
    );
}

/// This thread ended a unit of work it started with [`tick_enter`].
pub fn tick_leave() {
    let slot = slot();
    slot.ticking.store(
        slot.ticking.load(Ordering::Relaxed).saturating_sub(1),
        Ordering::Relaxed,
    );
}

/// Records the plugins active right now on threads that run a tick in the crash file
/// (watchdog kill): a plugin busy on another thread (an async task) did not hang the tick.
/// Returns their ids.
pub fn record_crash() -> Vec<String> {
    let mut ids = Vec::new();
    let mut text = String::new();
    let slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    for slot in slots
        .iter()
        .filter(|s| s.ticking.load(Ordering::Relaxed) > 0)
    {
        // SAFETY: tags are leaked and never freed.
        if let Some(tag) = unsafe { slot.plugin.load(Ordering::Acquire).as_ref() } {
            text.push_str(&String::from_utf8_lossy(&tag.line));
            ids.push(tag.id.clone());
        }
    }
    if let (false, Some(path)) = (text.is_empty(), CRASH_PATH.get()) {
        let path = Path::new(path.to_str().unwrap_or_default());
        let mut old = soulshale_platform::fs::read_to_string(path).unwrap_or_default();
        old.push_str(&text);
        let _ = soulshale_platform::fs::write(path, old);
    }
    ids
}

/// How soon after a start the next one must follow for crashes in a plugin at both runs to
/// count as a crash loop.
pub(crate) const LOOP_WINDOW_SECS: u64 = 10 * 60;

/// What the crash file says about a plugin at this start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Crashed {
    /// It crashed the server at the last run; it loads again (`streak` runs in a row).
    Retry { id: String, streak: u32 },
    /// It crashed the server at the last runs in a row (a crash loop) or
    /// `plugins.skip-crashed` is on: this start goes without it.
    Skip { id: String, persistent: bool },
}

/// Reads the crash file, decides for every installed plugin `(id, sha256)` that crashed the
/// server at the last run and rewrites the file for this start. Never refuses a start: a
/// plugin is skipped only in a crash loop (or with `skip_crashed`), and once.
pub(crate) fn review(
    plugins_dir: &Path,
    installed: &[(&str, &str)],
    now: u64,
    skip_crashed: bool,
) -> Vec<Crashed> {
    let path = plugins_dir.join(CRASH_FILE);
    let text = soulshale_platform::fs::read_to_string(&path).unwrap_or_default();
    let (verdicts, kept) = decide(&text, installed, now, skip_crashed);
    if kept.is_empty() {
        let _ = soulshale_platform::fs::remove_file(&path);
    } else {
        let _ = soulshale_platform::fs::write(&path, kept);
    }
    verdicts
}

/// [`review`] on the text of the crash file: the verdicts and the new text.
///
/// Lines are `<id>\t<sha256>` for a crash (appended by the signal handler and the watchdog) and
/// `<id>\t<sha256>\t<streak>\t<unix seconds>` for a plugin that loaded again at that start
/// after `streak` crashes in a row (or was skipped with `skip_crashed`).
fn decide(
    text: &str,
    installed: &[(&str, &str)],
    now: u64,
    skip_crashed: bool,
) -> (Vec<Crashed>, String) {
    let mut crashes: Vec<(&str, &str)> = Vec::new();
    let mut records: Vec<(&str, &str, u32, u64)> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[..] {
            [id, sha] if !crashes.contains(&(id, sha)) => crashes.push((id, sha)),
            [id, sha, streak, at] => {
                if let (Ok(streak), Ok(at)) = (streak.parse(), at.parse()) {
                    records.push((id, sha, streak, at));
                }
            }
            _ => {}
        }
    }
    let mut verdicts = Vec::new();
    let mut kept = String::new();
    for &(id, sha) in installed {
        let record = records.iter().find(|r| r.0 == id && r.1 == sha);
        let fresh = crashes.contains(&(id, sha));
        if skip_crashed && (fresh || record.is_some()) {
            let streak = record.map_or(1, |r| r.2);
            let _ = writeln!(kept, "{id}\t{sha}\t{streak}\t{now}");
            verdicts.push(Crashed::Skip {
                id: id.to_owned(),
                persistent: true,
            });
            continue;
        }
        if !fresh {
            // The last run did not crash in it: the streak ends.
            continue;
        }
        let streak = match record {
            Some(&(_, _, streak, at)) if now.saturating_sub(at) <= LOOP_WINDOW_SECS => {
                streak.saturating_add(1)
            }
            _ => 1,
        };
        if streak >= 2 {
            // Skipped once; without a record it is loaded again at the next start.
            verdicts.push(Crashed::Skip {
                id: id.to_owned(),
                persistent: false,
            });
        } else {
            let _ = writeln!(kept, "{id}\t{sha}\t{streak}\t{now}");
            verdicts.push(Crashed::Retry {
                id: id.to_owned(),
                streak,
            });
        }
    }
    (verdicts, kept)
}

#[cfg(unix)]
mod signals {
    //! Fatal signal handlers: append the active plugin to the crash file, then hand the signal
    //! to the previous handler (Rust's stack overflow handler or the default action).

    use std::sync::Once;
    use std::sync::atomic::Ordering;

    const SIGNALS: [libc::c_int; 5] = [
        libc::SIGSEGV,
        libc::SIGBUS,
        libc::SIGILL,
        libc::SIGFPE,
        libc::SIGABRT,
    ];

    static mut PREVIOUS: [Option<libc::sigaction>; 5] = [None; 5];
    static INSTALL: Once = Once::new();

    pub(super) fn install() {
        INSTALL.call_once(|| {
            for (i, &signal) in SIGNALS.iter().enumerate() {
                // SAFETY: plain sigaction calls with zero-initialised structs; `PREVIOUS` is
                // only written here, once, before any handler can run.
                unsafe {
                    let mut action: libc::sigaction = std::mem::zeroed();
                    action.sa_sigaction = handler as *const () as libc::sighandler_t;
                    action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
                    libc::sigemptyset(&raw mut action.sa_mask);
                    let mut previous: libc::sigaction = std::mem::zeroed();
                    if libc::sigaction(signal, &raw const action, &raw mut previous) == 0 {
                        (*std::ptr::addr_of_mut!(PREVIOUS))[i] = Some(previous);
                    }
                }
            }
        });
    }

    /// Writes `parts` to stderr (async-signal-safe).
    fn say(parts: &[&[u8]]) {
        for part in parts {
            // SAFETY: a valid buffer; a failed write is ignored.
            unsafe { libc::write(libc::STDERR_FILENO, part.as_ptr().cast(), part.len()) };
        }
    }

    /// Appends `bytes` to the file `path` (async-signal-safe).
    fn append(path: &std::ffi::CStr, bytes: &[u8]) {
        // SAFETY: valid C string and buffer; the descriptor is closed again.
        unsafe {
            let fd = libc::open(
                path.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND,
                0o644,
            );
            if fd >= 0 {
                libc::write(fd, bytes.as_ptr().cast(), bytes.len());
                libc::close(fd);
            }
        }
    }

    fn name(signal: libc::c_int) -> &'static [u8] {
        match signal {
            libc::SIGSEGV => b"SIGSEGV",
            libc::SIGBUS => b"SIGBUS",
            libc::SIGILL => b"SIGILL",
            libc::SIGFPE => b"SIGFPE",
            libc::SIGABRT => b"SIGABRT",
            _ => b"signal",
        }
    }

    /// Seconds since 1970 (async-signal-safe).
    fn now() -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid, writable timespec.
        if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &raw mut ts) } == 0 {
            u64::try_from(ts.tv_sec).unwrap_or(0)
        } else {
            0
        }
    }

    extern "C" fn handler(signal: libc::c_int, _: *mut libc::siginfo_t, _: *mut libc::c_void) {
        // Only async-signal-safe work: reads of a thread-local pointer, clock_gettime, open,
        // write, close and sigaction.
        let slot = super::SLOT.with(std::cell::Cell::get);
        // SAFETY: tags are leaked and never freed.
        let tag = slot.and_then(|slot| unsafe { slot.plugin.load(Ordering::Acquire).as_ref() });
        // One line on the console and in the log before the process dies, naming the thread
        // and the plugin; a JVM crash report (hs_err_pid<pid>.log) is in the server folder.
        let thread = slot.map_or(&b"unknown"[..], |slot| slot.thread.as_bytes());
        let line = super::FatalLine::new(now(), name(signal), thread, tag);
        say(&[b"\n", line.bytes()]);
        if let Some(path) = super::LOG_PATH.get() {
            append(path, line.bytes());
        }
        if let Some(tag) = tag
            && let Some(path) = super::CRASH_PATH.get()
        {
            append(path, &tag.line);
        }
        let index = SIGNALS.iter().position(|&s| s == signal);
        // SAFETY: `PREVIOUS` is written once before handlers are installed. Restoring the
        // previous action and returning re-raises the fault (or lets `abort` finish) under it.
        unsafe {
            match index.and_then(|i| (*std::ptr::addr_of!(PREVIOUS))[i]) {
                Some(previous) => {
                    libc::sigaction(signal, &raw const previous, std::ptr::null_mut());
                }
                None => {
                    libc::signal(signal, libc::SIG_DFL);
                }
            }
        }
    }
}

#[cfg(windows)]
mod exceptions {
    //! Fatal exceptions on Windows, where a crash has no signal: the line of the crash goes to
    //! the console and the log, the plugin the thread was in to the crash file, and the
    //! exception goes on to the next handler (Rust's stack overflow message, the JVM's crash
    //! report). A vectored handler sees faults in the server's own code (a Rust stack overflow,
    //! an access violation) first, which no one handles; faults elsewhere may be the JVM's own
    //! (implicit null checks, safepoint polls) and count only once nothing handled them, in the
    //! unhandled exception filter. Nothing here allocates.

    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Once, OnceLock};

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HMODULE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_ALWAYS, WriteFile,
    };
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
        LPTOP_LEVEL_EXCEPTION_FILTER, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW,
    };
    use windows_sys::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// The crash file, a NUL-terminated wide string.
    pub(super) static CRASH_PATH: OnceLock<Vec<u16>> = OnceLock::new();
    /// The log file, a NUL-terminated wide string.
    pub(super) static LOG_PATH: OnceLock<Vec<u16>> = OnceLock::new();
    /// The address range of the module the server's code is in.
    static OWN: OnceLock<(usize, usize)> = OnceLock::new();
    /// The unhandled exception filter before this one.
    static PREVIOUS: AtomicUsize = AtomicUsize::new(0);
    /// Whether the line of the crash is written (a fault reaches both handlers).
    static WRITTEN: AtomicBool = AtomicBool::new(false);
    static INSTALL: Once = Once::new();

    /// A path as a NUL-terminated wide string.
    pub(super) fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(super) fn install() {
        INSTALL.call_once(|| {
            let mut module: HMODULE = std::ptr::null_mut();
            // SAFETY: the address of a function of this module; `module` is writable. The
            // reference count stays unchanged, the module is never unloaded.
            let found = unsafe {
                GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                        | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                    (install as *const ()).cast::<u16>(),
                    &raw mut module,
                )
            } != 0;
            let mut info = MODULEINFO {
                lpBaseOfDll: std::ptr::null_mut(),
                SizeOfImage: 0,
                EntryPoint: std::ptr::null_mut(),
            };
            let size = u32::try_from(size_of::<MODULEINFO>()).unwrap_or(0);
            let known = found
                // SAFETY: the pseudo handle of the own process, a module of it and a writable
                // record of `size` bytes.
                && unsafe { GetModuleInformation(GetCurrentProcess(), module, &raw mut info, size) }
                    != 0;
            if known {
                let base = info.lpBaseOfDll as usize;
                let _ = OWN.set((base, base.saturating_add(info.SizeOfImage as usize)));
            }
            // SAFETY: handlers that stay valid for the life of the process.
            unsafe {
                AddVectoredExceptionHandler(1, Some(vectored));
                let previous: LPTOP_LEVEL_EXCEPTION_FILTER =
                    SetUnhandledExceptionFilter(Some(unhandled));
                PREVIOUS.store(previous.map_or(0, |f| f as usize), Ordering::Release);
            }
        });
    }

    /// The name of a fatal exception code; `None` for the codes the vectored handler leaves
    /// alone (not a fault: a Rust panic, a breakpoint, a debugger's message).
    fn fault(code: u32) -> Option<&'static [u8]> {
        Some(match code {
            0xC000_0005 => b"access violation (0xC0000005)",
            0xC000_00FD => b"stack overflow (0xC00000FD)",
            0xC000_001D => b"illegal instruction (0xC000001D)",
            0xC000_0096 => b"privileged instruction (0xC0000096)",
            0xC000_0094 => b"integer division by zero (0xC0000094)",
            0xC000_0006 => b"in-page error (0xC0000006)",
            0xC000_008C => b"array bounds exceeded (0xC000008C)",
            0x8000_0002 => b"datatype misalignment (0x80000002)",
            _ => return None,
        })
    }

    /// `code` in hex for an exception without a name.
    fn hex(code: u32, out: &mut [u8; 22]) -> &[u8] {
        out[..12].copy_from_slice(b"exception 0x");
        for (i, slot) in out[12..20].iter_mut().enumerate() {
            let digit = ((code >> ((7 - i) * 4)) & 0xF) as u8;
            *slot = if digit < 10 {
                b'0' + digit
            } else {
                b'A' + digit - 10
            };
        }
        &out[..20]
    }

    /// Seconds since 1970.
    fn now() -> u64 {
        let mut time = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: a writable FILETIME.
        unsafe { GetSystemTimeAsFileTime(&raw mut time) };
        let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        // 100-nanosecond units since 1601.
        (ticks / 10_000_000).saturating_sub(11_644_473_600)
    }

    /// Appends `bytes` to the file `path` (NUL-terminated); the log writer's handle shares it.
    fn append(path: &[u16], bytes: &[u8]) {
        let len = u32::try_from(bytes.len()).unwrap_or(0);
        // SAFETY: a NUL-terminated path and a valid buffer; the handle is closed again.
        unsafe {
            let file = CreateFileW(
                path.as_ptr(),
                FILE_APPEND_DATA,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            );
            if file != INVALID_HANDLE_VALUE {
                WriteFile(
                    file,
                    bytes.as_ptr(),
                    len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                CloseHandle(file);
            }
        }
    }

    /// Writes the line of the crash once: console, log, crash file.
    fn record(what: &[u8]) {
        if WRITTEN.swap(true, Ordering::AcqRel) {
            return;
        }
        let slot = super::SLOT.try_with(std::cell::Cell::get).ok().flatten();
        // SAFETY: tags are leaked and never freed.
        let tag = slot.and_then(|slot| unsafe { slot.plugin.load(Ordering::Acquire).as_ref() });
        let thread = slot.map_or(&b"unknown"[..], |slot| slot.thread.as_bytes());
        let line = super::FatalLine::new(now(), what, thread, tag);
        // SAFETY: the standard error handle of the process (maybe none); a valid buffer.
        unsafe {
            let err = GetStdHandle(STD_ERROR_HANDLE);
            if !err.is_null() && err != INVALID_HANDLE_VALUE {
                let bytes = line.bytes();
                let len = u32::try_from(bytes.len()).unwrap_or(0);
                WriteFile(
                    err,
                    bytes.as_ptr(),
                    len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            }
        }
        if let Some(path) = LOG_PATH.get() {
            append(path, line.bytes());
        }
        if let Some(tag) = tag
            && let Some(path) = CRASH_PATH.get()
        {
            append(path, &tag.line);
        }
    }

    /// The code and address of an exception.
    ///
    /// # Safety
    /// `info` is the record the system passes to an exception handler.
    unsafe fn exception(info: *const EXCEPTION_POINTERS) -> Option<(u32, usize)> {
        // SAFETY: guaranteed by the caller.
        let record = unsafe { info.as_ref()?.ExceptionRecord.as_ref()? };
        Some((
            record.ExceptionCode.cast_unsigned(),
            record.ExceptionAddress as usize,
        ))
    }

    unsafe extern "system" fn vectored(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system's record.
        if let Some((code, address)) = unsafe { exception(info) }
            && let Some(what) = fault(code)
            && OWN
                .get()
                .is_some_and(|&(start, end)| (start..end).contains(&address))
        {
            record(what);
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    unsafe extern "system" fn unhandled(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system's record.
        if let Some((code, _)) = unsafe { exception(info) } {
            let mut buffer = [0; 22];
            record(fault(code).unwrap_or_else(|| hex(code, &mut buffer)));
        }
        let previous = PREVIOUS.load(Ordering::Acquire);
        if previous == 0 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: the filter that was installed before this one, still loaded.
        let previous: unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32 =
            unsafe { std::mem::transmute(previous) };
        // SAFETY: the system's record, passed on.
        unsafe { previous(info) }
    }
}

#[cfg(test)]
mod tests {
    use super::{Crashed, LOOP_WINDOW_SECS, decide};

    const INSTALLED: [(&str, &str); 2] = [("a", "1"), ("b", "2")];

    fn retry(id: &str, streak: u32) -> Crashed {
        Crashed::Retry {
            id: id.into(),
            streak,
        }
    }

    #[test]
    fn a_crash_retries_and_a_quick_second_one_skips_once() {
        let (v, text) = decide("a\t1\na\t1\nc\t3\n", &INSTALLED, 100, false);
        assert_eq!(v, [retry("a", 1)]);
        assert_eq!(text, "a\t1\t1\t100\n");
        let (v, text) = decide(&format!("{text}a\t1\n"), &INSTALLED, 200, false);
        assert_eq!(
            v,
            [Crashed::Skip {
                id: "a".into(),
                persistent: false
            }]
        );
        assert_eq!(text, "");
        // The next start loads it again.
        assert_eq!(
            decide(&text, &INSTALLED, 300, false),
            (Vec::new(), String::new())
        );
    }

    #[test]
    fn slow_crashes_other_builds_and_clean_runs_reset_the_streak() {
        let late = 100 + LOOP_WINDOW_SECS + 1;
        let (v, _) = decide("a\t1\t1\t100\na\t1\n", &INSTALLED, late, false);
        assert_eq!(v, [retry("a", 1)]);
        let (v, _) = decide("a\t0\t1\t100\na\t1\n", &INSTALLED, 200, false);
        assert_eq!(v, [retry("a", 1)]);
        assert_eq!(
            decide("a\t1\t1\t100\n", &INSTALLED, 200, false),
            (Vec::new(), String::new())
        );
    }

    #[test]
    fn skip_crashed_skips_until_the_library_changes() {
        let skip = |id: &str| Crashed::Skip {
            id: id.into(),
            persistent: true,
        };
        let (v, text) = decide("b\t2\n", &INSTALLED, 100, true);
        assert_eq!(v, [skip("b")]);
        let (v, text) = decide(&text, &INSTALLED, 5000, true);
        assert_eq!(v, [skip("b")]);
        assert_eq!(text, "b\t2\t1\t5000\n");
        assert_eq!(
            decide(&text, &[("b", "new")], 6000, true),
            (Vec::new(), String::new())
        );
    }
}
