//! The Soulshale server binary: a thin CLI over `soulshale-server`.

mod alloc;
#[cfg(unix)]
mod control;
mod cpu;
mod handover;
mod health;
mod license;
mod logfile;
mod logger;
mod runtime;
#[cfg(unix)]
mod sleep;
mod terminal;
mod unclean;
mod update;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_server::{Ended, ServerBuilder, ServerHandle, StartError};

const USAGE: &str = "\
Usage: soulshale [command] [options]

Commands:
  run              Start the server (default)
  health           Send a status ping to the local server; exit code 0 if it answers
  convert          Convert the world into another format while the server is stopped
  export <target>  Write a copy of the world in another format into <target>
                   (default: a Vanilla (Anvil) copy of an own-format world)
  backup list      List the backups (backup.directory of soulshale.toml)
  backup restore <backup> [--to <folder>]
                   Restore a backup (latest, its time stamp or its name): into
                   <folder>, or in place of the worlds while the server is stopped
                   (the worlds are kept as the backup before-restore first)
  backup export <backup> [--to <file>]
                   Write an incremental backup as one zip archive (default:
                   <backup folder>/exports/<backup>.zip)
  trim [--confirm] [--world <dimension>] [--inhabited <seconds>]
                   Show which barely visited chunks a trim would remove (players spent
                   at most trim.max-inhabited-seconds near them and left nothing);
                   with --confirm remove them while the server is stopped. Removed
                   chunks go to the undo store trim/ first
  trim undo [--world <dimension>]
                   Put back the chunks of the newest trim
  trim purge [--world <dimension>]
                   Delete the undo stores (the trims cannot be undone afterwards)
  upgrade-world    Rewrite every chunk of an own-format world written by an older
                   Minecraft version in this version (otherwise chunks are upgraded
                   when they are saved)
  version          Print the version
  license          Print the licence (LICENSE) and notices (NOTICE); with --third-party
                   the licences of the third-party software in the program

Options of run, health, convert, export, backup, trim and upgrade-world:
  --dir <path>   Server folder with config files and worlds (default: current folder)

Options of convert:
  --to <format>  soulshale or anvil (default: storage.world-format of soulshale.toml).
                 The new files are verified before the old ones are moved into
                 world-format-backup/ (storage.keep-converted-files) or deleted.
                 An interrupted conversion is resumed by running it again

Options of export:
  --to <format>  anvil (default) or soulshale

Options of health:
  --port <port>  Port to ping (default: SOULSHALE_SERVER_PORT, else server-port of
                 server.properties, else 25565)

Environment:
  SOULSHALE_LOG=<level>   error, warn, info (default), debug or trace
  SOULSHALE_COLOR=<mode>  auto (default), always or never: console colours
                          (NO_COLOR also turns them off)
  SOULSHALE_<KEY>=<value> Overrides a key of soulshale.toml or server.properties
                          (e.g. SOULSHALE_SERVER_PORT, SOULSHALE_MOTD)";

fn main() -> ExitCode {
    // What a previous program of this process handed over across `exec`.
    #[cfg(unix)]
    // SAFETY: the first thing `main` does: no other thread runs, and nothing owns an inherited
    // descriptor yet. `run` drops it before the first thread starts.
    let Some(inheritance) = (unsafe { soulshale_platform::process::inherit::Inheritance::new() })
    else {
        return ExitCode::FAILURE;
    };
    // The sleeping listener of `performance.sleep` touches nothing else.
    #[cfg(unix)]
    let inheritance = match sleep::sleeping(inheritance) {
        Ok(code) => return code,
        Err(inheritance) => inheritance,
    };
    let mut args = std::env::args().skip(1);
    let command = args.next();
    match command.as_deref() {
        #[cfg(unix)]
        None | Some("run") => run(args, inheritance),
        #[cfg(not(unix))]
        None | Some("run") => run(args),
        Some("health") => health::run(args, USAGE),
        Some("convert") => convert(args),
        Some("export") => export(args),
        Some("upgrade-world") => upgrade_world(args),
        Some("backup") => backup(args),
        Some("trim") => trim(args),
        // For the server it updates to: whether this program can take its players over.
        Some("handover-format") => {
            println!("{}", soulshale_net::handover::FORMAT);
            ExitCode::SUCCESS
        }
        Some("version" | "--version" | "-V") => {
            println!("{}\n{}", version(), about());
            ExitCode::SUCCESS
        }
        Some("license" | "--license") => match args.next().as_deref() {
            None => {
                license::print(false);
                ExitCode::SUCCESS
            }
            Some("--third-party") => {
                license::print(true);
                ExitCode::SUCCESS
            }
            Some(other) => {
                eprintln!("Invalid option {other:?}\n\n{USAGE}");
                ExitCode::FAILURE
            }
        },
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("Unknown command {other:?}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// What the previous program of this process handed over: players, the update note (unless
/// this process has its own), the sleeping listener's sockets and the control socket. Drops
/// the inheritance: the first thread starts after this.
#[cfg(unix)]
fn take_over(
    inheritance: soulshale_platform::process::inherit::Inheritance,
    update_note: Option<String>,
) -> TakenOver {
    let taken = TakenOver {
        handed: soulshale_net::handover::Package::inherited(&inheritance),
        update_note: update_note.or_else(|| update::take_note(&inheritance)),
        woken: sleep::woken(&inheritance),
        control_inherited: control::inherited(&inheritance),
    };
    drop(inheritance);
    taken
}

/// See [`take_over`].
#[cfg(unix)]
struct TakenOver {
    handed: Option<Result<soulshale_net::handover::Package, String>>,
    update_note: Option<String>,
    woken: Option<(soulshale_server::Inherited, &'static str)>,
    control_inherited: control::Inherited,
}

/// Warns when the server runs as root.
#[cfg(unix)]
fn warn_if_root() {
    if nix::unistd::geteuid().is_root() {
        log::warn!(
            "Running as root: a flaw in the server or a plugin would get full control of the \
             machine. Start it as an unprivileged user."
        );
    }
}

/// The server folder of `run` (`--dir`); `None` after an invalid option.
fn run_dir(mut args: impl Iterator<Item = String>) -> Option<PathBuf> {
    let mut dir = PathBuf::from(".");
    while let Some(arg) = args.next() {
        if let ("--dir", Some(path)) = (arg.as_str(), args.next()) {
            dir = PathBuf::from(path);
        } else {
            eprintln!("Invalid option {arg:?}\n\n{USAGE}");
            return None;
        }
    }
    Some(dir)
}

fn run(
    args: impl Iterator<Item = String>,
    #[cfg(unix)] inheritance: soulshale_platform::process::inherit::Inheritance,
) -> ExitCode {
    let Some(dir) = run_dir(args) else {
        return ExitCode::FAILURE;
    };
    // A waiting update (`<program>.new`) replaces the program before anything else.
    let update_note = match update::on_start() {
        update::Start::Exit(code) => return code,
        update::Start::Run(note) => note,
    };
    // The CPU build first, then the plugin runtime: with plugins, the static build gives way to
    // `soulshale-gnu`. In this order the process that logs is the one that decided.
    let baseline = cpu::dispatch(update_note.as_deref());
    let runtime = runtime::dispatch(&dir, &version(), update_note.as_deref());
    let plugins = runtime.plugins();
    let host = soulshale_server::Host::this_program();
    let program = host.program.clone();
    #[cfg(unix)]
    let TakenOver {
        handed,
        update_note,
        woken,
        control_inherited,
    } = take_over(inheritance, update_note);
    #[cfg(not(unix))]
    let (handed, update_note): (Option<Result<soulshale_net::handover::Package, String>>, _) =
        (None, update_note.or_else(update::take_note));
    logger::init();
    let config = start_logging(&dir);
    #[cfg(not(unix))]
    let _ = config;
    #[cfg(unix)]
    let control = control::start(
        control_inherited,
        control_socket(config.as_ref(), &dir).as_deref(),
    );
    #[cfg(unix)]
    let woke = woken.is_some();
    license::write_missing(&dir);
    runtime.log();
    update::log_note(update_note);
    #[cfg(unix)]
    let mut inherited = woken.map(|(inherited, why)| {
        log::info!("Waking up from sleep: {why}");
        inherited
    });
    match baseline {
        Some(why) => log::info!("CPU build: {} ({why})", cpu::level()),
        None => log::info!("CPU build: {}", cpu::level()),
    }
    #[cfg(unix)]
    warn_if_root();
    let running = unclean::Running::start(&dir, handed.is_some());

    let mut handed = match handed {
        Some(Ok(package)) => Some(package),
        Some(Err(e)) => {
            log::error!("The players of the previous server process are lost: {e}");
            None
        }
        None => None,
    };
    let early_console = terminal::read_early();
    // Ctrl-C and SIGTERM are handled from the start on: during the start they stop the server
    // as soon as it can save, like Vanilla's shutdown hook.
    let signals = Signals::install();
    let server_signals = Arc::clone(&signals);
    #[cfg(unix)]
    let server_control = control.clone();
    // The tick loop runs on a thread named like Vanilla's, so log lines show "Server thread".
    let server_thread =
        soulshale_platform::thread::named("Server thread".to_owned()).spawn(move || {
            let signals = server_signals;
            let server = loop {
                let mut builder = ServerBuilder::new(dir.clone());
                builder.version(version()).host(host.clone());
                if !plugins {
                    builder.plugins(false);
                }
                #[cfg(unix)]
                {
                    builder.sleep(true);
                    if let Some(inherited) = inherited.take() {
                        builder.inherit(inherited);
                    }
                }
                builder.memory_release(alloc::release_memory);
                #[cfg(any(alloc = "jemalloc", alloc = "mimalloc"))]
                builder.thread_memory_release(alloc::release_thread_memory);
                #[cfg(alloc = "jemalloc")]
                builder.allocator_memory(alloc::memory);
                if let Some(package) = handed.take() {
                    builder.adopt(package);
                }
                match builder.start() {
                    Ok(mut server) => {
                        server.check_updates();
                        break server;
                    }
                    Err(e @ StartError::Eula(_)) => {
                        log::error!("{e}");
                        if signals.stop_requested() || !terminal::accept_eula(&dir) {
                            return None;
                        }
                    }
                    Err(e) => {
                        log::error!("Failed to start the server: {e}");
                        return None;
                    }
                }
            };
            let handle = server.handle();
            signals.running(&handle);
            #[cfg(unix)]
            if let Some(control) = &server_control {
                control.running(&handle, woke);
            }
            terminal::spawn_console(handle, early_console);
            Some(server.run_or_sleep())
        });
    let exit_code = match server_thread.map(std::thread::JoinHandle::join) {
        Ok(Ok(Some(Ended::KeepPlayers(code, package)))) => {
            terminal::finish();
            handover::exec(package, program.as_deref());
            Some(code)
        }
        Ok(Ok(Some(Ended::Exit(code)))) => Some(code),
        #[cfg(unix)]
        Ok(Ok(Some(Ended::Sleep(handover)))) if !signals.stop_requested() => {
            terminal::finish();
            let control = control.as_ref().map(|c| c.sleep());
            running.ended();
            log::logger().flush();
            return sleep::enter(handover, control);
        }
        Ok(Ok(Some(Ended::Sleep(_)))) => Some(0),
        Ok(Ok(None)) => None,
        Ok(Err(_)) => {
            log::error!("The server thread crashed");
            None
        }
        Err(e) => {
            log::error!("Cannot start the server thread: {e}");
            None
        }
    };
    terminal::finish();
    #[cfg(unix)]
    if let Some(control) = &control {
        control.stopped();
    }
    running.ended();
    log::logger().flush();
    if let Some(code) = exit_code {
        // 0, or `restart.exit-code` after `/soulshale restart`.
        ExitCode::from(code)
    } else {
        terminal::hold_window();
        ExitCode::FAILURE
    }
}

/// Starts what the configuration asks of the log: `log-ips=false` leaves IP addresses out,
/// `logging.file` writes `logs/latest.log`. The configuration, if it is valid.
fn start_logging(dir: &Path) -> Option<soulshale_config::Config> {
    // An invalid configuration is reported by the server start; the file stays on then.
    let config = soulshale_config::Config::peek(dir).ok();
    if config.as_ref().is_some_and(|c| !c.properties.log_ips) {
        logger::hide_ips();
    }
    if config.as_ref().is_none_or(|c| c.server.logging.file) {
        logger::start_file(dir);
        // A fatal crash (also a Windows access violation or stack overflow) ends the process
        // before the writer gets its line: the crash handler appends it itself.
        soulshale_plugin_host::crash::log_fatal_to(&dir.join("logs").join("latest.log"));
    }
    config
}

/// The path of the control socket (`admin.control-socket`), if one is set.
#[cfg(unix)]
fn control_socket(config: Option<&soulshale_config::Config>, dir: &Path) -> Option<PathBuf> {
    let path = &config?.server.admin.control_socket;
    (!path.is_empty()).then(|| dir.join(path))
}

/// Ctrl-C and SIGTERM, installed before the server starts.
#[derive(Default)]
struct Signals {
    /// A stop was asked for before the server ran.
    requested: AtomicBool,
    /// The running server.
    handle: Mutex<Option<ServerHandle>>,
}

impl Signals {
    fn install() -> Arc<Signals> {
        let signals = Arc::new(Signals::default());
        let handler = Arc::clone(&signals);
        if let Err(e) = ctrlc::set_handler(move || handler.signal()) {
            log::warn!("Cannot handle Ctrl-C and SIGTERM: {e}");
        }
        signals
    }

    /// A signal: stops the running server; during the start the server stops right after it
    /// (a world half created is never left behind), and a second signal ends the process.
    fn signal(&self) {
        let handle = self.handle.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(handle) = handle.as_ref() {
            // A server going to sleep stops instead.
            self.requested.store(true, Ordering::SeqCst);
            handle.stop();
        } else if self.requested.swap(true, Ordering::SeqCst) {
            log::warn!("Stopping without saving");
            log::logger().flush();
            std::process::exit(130);
        } else {
            log::info!("Stopping once the start finished (signal again to stop at once)");
        }
    }

    fn stop_requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// The server runs: signals stop it from now on, and one during the start stops it now.
    fn running(&self, server: &ServerHandle) {
        let mut handle = self.handle.lock().unwrap_or_else(PoisonError::into_inner);
        *handle = Some(server.clone());
        if self.stop_requested() {
            server.stop();
        }
    }
}

/// `Soulshale <version> (Minecraft <id>, <commit>)`.
fn version() -> String {
    format!(
        "Soulshale {} (Minecraft {}, {})",
        env!("CARGO_PKG_VERSION"),
        soulshale_data::version::VERSION_ID,
        env!("SOULSHALE_COMMIT")
    )
}

/// The author, website and licence line of `soulshale --version`.
fn about() -> String {
    format!(
        "by {}, {}, licensed under {}",
        env!("CARGO_PKG_AUTHORS"),
        env!("CARGO_PKG_HOMEPAGE"),
        env!("CARGO_PKG_LICENSE")
    )
}

/// `soulshale convert [--to <format>] [--dir <path>]`.
fn convert(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut dir = PathBuf::from(".");
    let mut to = None;
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next().as_deref()) {
            ("--dir", Some(path)) => dir = PathBuf::from(path),
            ("--to", Some("soulshale" | "vanillite")) => {
                to = Some(soulshale_storage::WorldFormat::Soulshale);
            }
            ("--to", Some("anvil")) => to = Some(soulshale_storage::WorldFormat::Anvil),
            _ => {
                eprintln!("Invalid option {arg:?}\n\n{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    logger::init();
    match soulshale_server::convert_world(&dir, to) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("Conversion failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `soulshale upgrade-world [--dir <path>]`.
fn upgrade_world(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut dir = PathBuf::from(".");
    while let Some(arg) = args.next() {
        if let ("--dir", Some(path)) = (arg.as_str(), args.next()) {
            dir = PathBuf::from(path);
        } else {
            eprintln!("Invalid option {arg:?}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    }
    logger::init();
    match soulshale_server::upgrade_world(&dir) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("Upgrade failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `soulshale backup list | restore <backup> [--to <folder>] | export <backup> [--to <file>]`
/// with `[--dir <path>]`.
fn backup(mut args: impl Iterator<Item = String>) -> ExitCode {
    let action = args.next();
    let mut dir = PathBuf::from(".");
    let mut backup = None;
    let mut to = None;
    while let Some(arg) = args.next() {
        let target = match arg.as_str() {
            "--dir" => &mut dir,
            "--to" => to.insert(PathBuf::new()),
            _ if backup.is_none() && !arg.starts_with("--") => {
                backup = Some(arg);
                continue;
            }
            _ => {
                eprintln!("Invalid option {arg:?}\n\n{USAGE}");
                return ExitCode::FAILURE;
            }
        };
        let Some(value) = args.next() else {
            eprintln!("{arg} needs a path\n\n{USAGE}");
            return ExitCode::FAILURE;
        };
        *target = PathBuf::from(value);
    }
    logger::init();
    let result = match (action.as_deref(), backup.as_deref()) {
        (Some("list"), None) => soulshale_server::backup_list(&dir).map(|list| {
            if list.is_empty() {
                println!("No backups");
            }
            for b in list {
                println!(
                    "{:<40} {:>12} bytes  {}",
                    b.display(),
                    b.size,
                    b.path.display()
                );
            }
        }),
        (Some("restore"), Some(backup)) => {
            soulshale_server::backup_restore(&dir, backup, to.as_deref()).map(|stats| {
                if let Some(saved) = &stats.saved {
                    log::info!("The replaced worlds are kept as {}", saved.display());
                }
                log::info!(
                    "Restored {backup}: {} files ({} bytes)",
                    stats.files,
                    stats.bytes
                );
            })
        }
        (Some("export"), Some(backup)) => soulshale_server::backup_export(&dir, backup, to)
            .map(|(out, len)| log::info!("Exported {backup} to {} ({len} bytes)", out.display())),
        _ => {
            eprintln!("backup needs list, restore <backup> or export <backup>\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("Backup {}: {e}", action.unwrap_or_default());
            ExitCode::FAILURE
        }
    }
}

/// `soulshale trim [undo | purge] [--confirm] [--world <dimension>] [--inhabited <seconds>]
/// [--dir <path>]`.
fn trim(args: impl Iterator<Item = String>) -> ExitCode {
    let mut args = args.peekable();
    let action = match args.peek().map(String::as_str) {
        Some("undo" | "purge") => args.next(),
        _ => None,
    };
    let mut dir = PathBuf::from(".");
    let mut world = None;
    let mut seconds = None;
    let mut confirm = false;
    while let Some(arg) = args.next() {
        if arg == "--confirm" {
            confirm = true;
            continue;
        }
        let value = args.next();
        match (arg.as_str(), value) {
            ("--dir", Some(path)) => dir = PathBuf::from(path),
            ("--world", Some(name)) => world = Some(name),
            ("--inhabited", Some(n)) if n.parse::<u32>().is_ok_and(|n| n <= 3600) => {
                seconds = n.parse().ok();
            }
            _ => {
                eprintln!("Invalid option {arg:?}\n\n{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    let action = match action.as_deref() {
        Some("undo") => soulshale_server::TrimAction::Undo,
        Some("purge") => soulshale_server::TrimAction::Purge,
        _ => soulshale_server::TrimAction::Trim { confirm, seconds },
    };
    logger::init();
    match soulshale_server::trim_world(&dir, world.as_deref(), action) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("Trim failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `soulshale export <target> [--to <format>] [--dir <path>]`.
fn export(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut dir = PathBuf::from(".");
    let mut target = None;
    let mut to = soulshale_storage::WorldFormat::Anvil;
    while let Some(arg) = args.next() {
        match (arg.as_str(), target.is_none()) {
            ("--dir", _) => {
                let Some(path) = args.next() else {
                    eprintln!("--dir needs a folder\n\n{USAGE}");
                    return ExitCode::FAILURE;
                };
                dir = PathBuf::from(path);
            }
            ("--to", _) => match args.next().as_deref() {
                Some("anvil") => to = soulshale_storage::WorldFormat::Anvil,
                Some("soulshale" | "vanillite") => to = soulshale_storage::WorldFormat::Soulshale,
                _ => {
                    eprintln!("--to needs anvil or soulshale\n\n{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            (_, true) if !arg.starts_with("--") => target = Some(PathBuf::from(arg)),
            _ => {
                eprintln!("Invalid option {arg:?}\n\n{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(target) = target else {
        eprintln!("export needs a target folder\n\n{USAGE}");
        return ExitCode::FAILURE;
    };
    logger::init();
    match soulshale_server::export_world(&dir, &target, to) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("Export failed: {e}");
            ExitCode::FAILURE
        }
    }
}
