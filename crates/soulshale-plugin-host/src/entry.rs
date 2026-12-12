//! A plugin library's entry: its plugin info.

use std::path::Path;

use soulshale_abi::{self as abi, Status, plugin_flag};

use crate::loader::{self, Manifest};

/// What the host keeps of a plugin's info.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    /// [`plugin_flag`] bits.
    pub(crate) flags: u32,
    load: abi::LoadFn,
    pub(crate) enable: abi::LifecycleFn,
    pub(crate) disable: abi::LifecycleFn,
    pub(crate) save_state: Option<abi::SaveStateFn>,
    pub(crate) restore_state: Option<abi::RestoreStateFn>,
}

impl Entry {
    /// Calls the plugin's `load` with the host's root table.
    ///
    /// # Safety
    /// `load` must be the validated entry of a plugin with the id `plugin`.
    pub(crate) unsafe fn load(&self, plugin: abi::PluginId) -> Status {
        // SAFETY: guaranteed by the caller; the root table is static.
        unsafe { (self.load)(&raw const crate::api::root::ROOT, plugin) }
    }

    /// The entry of a child plugin (`hosting.add_child`): its hosting plugin runs its
    /// lifecycle, so the host's calls do nothing.
    pub(crate) fn child(flags: u32) -> Entry {
        Entry {
            flags: flags & plugin_flag::REGION_SAFE,
            load: child_load,
            enable: child_lifecycle,
            disable: child_lifecycle,
            save_state: None,
            restore_state: None,
        }
    }

    /// Whether the plugin runs `enable` and `disable` on the exclusive owner (every world).
    pub(crate) fn exclusive_lifecycle(&self) -> bool {
        self.flags & plugin_flag::EXCLUSIVE_LIFECYCLE != 0
    }

    /// Whether the host calls the plugin on one thread at a time: unless its manifest or its
    /// info ([`plugin_flag::CONCURRENT`]) says it may be called concurrently.
    pub(crate) fn serialized(&self, manifest: &Manifest) -> bool {
        manifest.threading == loader::Threading::Serialized
            && self.flags & plugin_flag::CONCURRENT == 0
    }

    /// Whether the plugin's log messages name their source themselves
    /// ([`plugin_flag::NAMED_LOG`]).
    pub(crate) fn named_log(&self) -> bool {
        self.flags & plugin_flag::NAMED_LOG != 0
    }

    /// Whether the plugin's handlers may run in the zones of a tiled entity phase
    /// ([`plugin_flag::REGION_SAFE`]).
    pub(crate) fn region_safe(&self) -> bool {
        self.flags & plugin_flag::REGION_SAFE != 0
    }
}

extern "C" fn child_load(_root: *const abi::HostRoot, _plugin: abi::PluginId) -> Status {
    abi::status::OK
}

extern "C" fn child_lifecycle(_ctx: abi::Ctx) -> Status {
    abi::status::OK
}

/// Loads a plugin library. On Windows the DLLs it imports come only from the application
/// directory and the system directories, never from the working directory or `PATH`.
fn load_library(library: &Path) -> Result<libloading::Library, libloading::Error> {
    #[cfg(windows)]
    {
        use libloading::os::windows;
        // SAFETY: loading a library runs its initialisers: plugins are trusted code
        // (architecture 6.5). The library is never unloaded, so everything it hands out stays
        // valid.
        let lib = unsafe {
            windows::Library::load_with_flags(library, windows::LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)
        };
        lib.map(Into::into)
    }
    #[cfg(not(windows))]
    {
        // SAFETY: loading a library runs its initialisers: plugins are trusted code
        // (architecture 6.5). The library is never unloaded, so everything it hands out stays
        // valid.
        unsafe { libloading::Library::new(library) }
    }
}

/// Opens a library and reads and validates its plugin info.
pub(crate) fn open(
    library: &Path,
    manifest: &Manifest,
    data_version: i32,
) -> Result<Entry, String> {
    let lib =
        load_library(library).map_err(|e| format!("cannot load {}: {e}", library.display()))?;
    // SAFETY: the symbol has an entry type of the ABI by contract; checked by its results below.
    let entry: abi::EntryFn = unsafe {
        *lib.get::<abi::EntryFn>(abi::ENTRY_SYMBOL.as_bytes())
            .map_err(|_| format!("{} exports no {}", library.display(), abi::ENTRY_SYMBOL))?
    };
    // SAFETY: the entry returns a pointer to static plugin info, or null.
    let info = unsafe { entry() };
    if info.is_null() {
        return Err("the plugin returned no plugin info".into());
    }
    // SAFETY: non-null and static; every version of the record starts with its size and the
    // ABI version.
    let (size, major, minor) =
        unsafe { ((*info).size as usize, (*info).abi_major, (*info).abi_minor) };
    loader::check_abi(major, minor)?;
    check_size::<abi::PluginInfo>(size)?;
    // SAFETY: non-null, static and at least as large as this version's record.
    let info = unsafe { *info };
    loader::validate(
        &loader::Built {
            abi: (info.abi_major, info.abi_minor),
            panic_strategy: info.panic_strategy,
            target: info.target,
            data_version: info.data_version,
        },
        manifest,
        data_version,
    )?;
    let entry = Entry {
        flags: info.flags,
        load: info.load,
        enable: info.enable,
        disable: info.disable,
        save_state: info.save_state,
        restore_state: info.restore_state,
    };
    std::mem::forget(lib);
    Ok(entry)
}

fn check_size<T>(size: usize) -> Result<(), String> {
    if size < size_of::<T>() {
        return Err(format!(
            "the plugin info has {size} bytes, expected {}",
            size_of::<T>()
        ));
    }
    Ok(())
}
