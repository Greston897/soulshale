//! Trimming barely visited chunks (`/soulshale trim`): chunks players only passed by are
//! removed to save disk space ([`soulshale_storage::trim`]).
//!
//! `start` scans a world on a thread of its own and shows what it would remove, what it keeps
//! and why; nothing changes before `confirm`. A confirmed trim runs on its own thread region by
//! region at background IO priority, waits while the ticks are slow, and changes only chunks
//! the world thread reports as not loaded with no player near. Every removed chunk is written
//! to the undo store (`trim/` in the server folder) first; `undo` puts the chunks back,
//! `purge` and `trim.keep-days` delete the undo store. The first trim of a world waits for a
//! named backup when backups are set up. A trim survives restarts in its `run.json` and goes
//! on with the next start; one runs per world.

mod work;

pub(crate) use work::free_space;

use soulshale_platform::time::{Duration, Instant};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use soulshale_base::hash::FxHashMap;
use soulshale_protocol::text::{Arg, ClickEvent, Component, style};
use soulshale_storage::trim::run::{self as trim_run, RunState};
use soulshale_storage::trim::trash::RunDir;
use soulshale_storage::trim::{self, Control, Plan, Settings, Watch};

use super::lock;
use crate::commands::{CommandSource, SourceKind};
use crate::global::Global;
use crate::server::Server;
use crate::world::WorldId;

/// How long a scan's plan waits for `confirm`.
pub(crate) const CONFIRM_WINDOW: Duration = Duration::from_mins(30);

/// Server ticks between two progress reports (log and starter).
const REPORT_TICKS: u64 = 600;

/// Server ticks between two deletions of expired undo stores (a day).
const EXPIRE_TICKS: u64 = 20 * 60 * 60 * 24;

/// The name of the backup made before the first trim of a world.
const BACKUP_LABEL: &str = "pre-trim";

/// What a job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Looks at the chunks and makes a plan.
    Scan,
    /// Removes the planned chunks.
    Trim,
    /// Puts the chunks of a trim back.
    Undo,
}

/// A scan, trim or undo of one world on its own thread.
pub(crate) struct Job {
    pub(crate) world: WorldId,
    pub(crate) dimension: String,
    pub(crate) kind: Kind,
    pub(crate) control: Control,
    pub(crate) cancelled: AtomicBool,
    /// Chunks of the plan of a trim.
    pub(crate) chunks: u64,
    /// The trim waits for the backup before it.
    pub(crate) backup: AtomicBool,
    source: Option<CommandSource>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("dimension", &self.dimension)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// A scan's plan waiting for `confirm`.
#[derive(Debug)]
struct Planned {
    plan: Plan,
    settings: Settings,
    at: Instant,
}

/// The trims of the server.
#[derive(Debug, Default)]
pub(crate) struct Trims {
    /// The watch of each world's store.
    watches: Mutex<FxHashMap<WorldId, Arc<Watch>>>,
    jobs: Mutex<Vec<Arc<Job>>>,
    plans: Mutex<FxHashMap<WorldId, Planned>>,
    /// The server stops: jobs end after their region.
    stopping: AtomicBool,
}

impl Trims {
    /// Keeps the watch of a world's store.
    pub(crate) fn register(&self, world: WorldId, watch: Arc<Watch>) {
        lock(&self.watches).insert(world, watch);
    }

    fn watch(&self, world: WorldId) -> Option<Arc<Watch>> {
        lock(&self.watches).get(&world).cloned()
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    /// The running jobs.
    pub(crate) fn list(&self) -> Vec<Arc<Job>> {
        lock(&self.jobs).clone()
    }

    /// The job of a world.
    pub(crate) fn of(&self, world: WorldId) -> Option<Arc<Job>> {
        lock(&self.jobs).iter().find(|j| j.world == world).cloned()
    }

    /// Worlds with a plan waiting for `confirm`.
    pub(crate) fn planned(&self) -> Vec<WorldId> {
        let mut plans = lock(&self.plans);
        plans.retain(|_, p| p.at.elapsed() < CONFIRM_WINDOW);
        plans.keys().copied().collect()
    }

    /// Pauses or continues the jobs of `world` (all: `None`); how many changed.
    pub(crate) fn set_paused(&self, world: Option<WorldId>, paused: bool) -> usize {
        self.list()
            .iter()
            .filter(|j| world.is_none_or(|w| w == j.world) && j.kind != Kind::Scan)
            .filter(|j| j.control.paused.swap(paused, Ordering::Relaxed) != paused)
            .count()
    }

    /// Cancels the jobs of `world` (all: `None`) after their region, and forgets its plans;
    /// how many.
    pub(crate) fn cancel(&self, world: Option<WorldId>) -> usize {
        let mut plans = lock(&self.plans);
        let before = plans.len();
        plans.retain(|w, _| world.is_some_and(|world| world != *w));
        let dropped = before - plans.len();
        drop(plans);
        dropped
            + self
                .list()
                .iter()
                .filter(|j| world.is_none_or(|w| w == j.world))
                .filter(|j| !j.cancelled.swap(true, Ordering::Relaxed))
                .inspect(|j| j.control.stop.store(true, Ordering::Relaxed))
                .count()
    }

    fn remove(&self, job: &Arc<Job>) {
        lock(&self.jobs).retain(|j| !Arc::ptr_eq(j, job));
    }
}

/// A text of the trim commands: key `soulshale.command.trim.<key>`, English fallback.
pub(crate) fn t(key: &str, fallback: &str, args: Vec<Arg>) -> Component {
    Component::translatable_args(format!("soulshale.command.trim.{key}"), args).fallback(fallback)
}

fn value(text: impl Into<String>) -> Arg {
    Arg::Component(Box::new(style::value(text)))
}

fn short(dimension: &str) -> &str {
    dimension.strip_prefix("minecraft:").unwrap_or(dimension)
}

/// Sends a line to who asked (unless it is the console) and to the log.
fn tell(global: &Global, source: Option<&CommandSource>, line: Component) {
    log::info!("{}", global.edge.console_text(&line));
    if let Some(source) = source
        && !matches!(source.kind, SourceKind::Console)
    {
        source.send_system(&global.parts(), line);
    }
}

/// The server folder paths of the trims.
fn folders(server: &Server) -> work::Folders {
    let dir = server.frame().operator.dir();
    work::Folders {
        root: dir.join(trim::DIR),
        level_dir: dir.join(&server.config().properties.level_name),
    }
}

/// Why a world cannot be trimmed: a plugin generator, which may not generate the same chunks
/// again.
fn refuse(server: &Server, world: WorldId) -> Option<Component> {
    let dimension = server.global().world.dimensions.name_or_overworld(world);
    let record = server.global().world.level.generator(dimension)?;
    (!record.generator.is_empty()).then(|| {
        style::error(t(
            "plugin_generator",
            "%s is generated by %s, which may not generate removed chunks the same way again; \
             it is not trimmed",
            vec![value(short(dimension)), value(record.generator)],
        ))
    })
}

/// Starts a job's thread; `false` if it could not start.
fn spawn(
    global: &Arc<Global>,
    frame: &std::sync::Arc<crate::frame::Frame>,
    job: &Arc<Job>,
    work: impl FnOnce(&Arc<Global>, &Arc<crate::frame::Frame>, &Arc<Job>) + Send + 'static,
) -> bool {
    let trims = &frame.operator.trim;
    let (g, f, j) = (Arc::clone(global), Arc::clone(frame), Arc::clone(job));
    let spawned = soulshale_platform::thread::named(format!("Trim {}", short(&job.dimension)))
        .spawn(move || {
            work(&g, &f, &j);
            f.operator.trim.remove(&j);
        });
    match spawned {
        Ok(handle) => {
            *lock(&job.thread) = Some(handle);
            true
        }
        Err(e) => {
            log::error!("Cannot start the trim thread: {e}");
            trims.remove(job);
            false
        }
    }
}

/// A new job, on the list unless the world runs one already.
fn new_job(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    world: WorldId,
    kind: Kind,
    chunks: u64,
    source: Option<CommandSource>,
) -> Option<Arc<Job>> {
    let trims = &frame.operator.trim;
    let mut jobs = lock(&trims.jobs);
    if jobs.iter().any(|j| j.world == world) {
        return None;
    }
    let job = Arc::new(Job {
        world,
        dimension: global.world.dimensions.name_or_overworld(world).to_owned(),
        kind,
        control: Control::default(),
        cancelled: AtomicBool::new(false),
        chunks,
        backup: AtomicBool::new(false),
        source,
        thread: Mutex::new(None),
    });
    jobs.push(Arc::clone(&job));
    Some(job)
}

fn busy() -> Component {
    style::error(t(
        "busy",
        "A trim, scan or undo of this world is running; wait for it or cancel it",
        vec![],
    ))
}

/// `trim start`: scans `world` in the background and shows the plan to `source`.
pub(crate) fn start_scan(
    server: &Server,
    world: WorldId,
    seconds: Option<u32>,
    source: CommandSource,
) -> Component {
    if let Some(refused) = refuse(server, world) {
        return refused;
    }
    let global = Arc::clone(server.global_arc());
    let Some(job) = new_job(&global, server.frame(), world, Kind::Scan, 0, Some(source)) else {
        return busy();
    };
    let settings = work::settings(&server.config().server.trim, seconds);
    let folders = folders(server);
    let started = spawn(&global, server.frame(), &job, move |global, frame, job| {
        let source = job.source.as_ref();
        let guard = work::Online {
            global: Arc::clone(global),
            frame: Arc::clone(frame),
            world: job.world,
        };
        let Some(found) = work::target(global, frame, job.world) else {
            tell(global, source, gone());
            return;
        };
        let result = work::protections(
            global,
            &folders,
            (&found.0, &found.1),
            &settings,
            &job.control,
            &guard,
        )
        .and_then(|p| match p {
            Some(p) => work::scan(&found.0, &settings, &p, &job.control, &guard),
            None => Ok(None),
        });
        match result {
            Ok(Some(plan)) => {
                for line in preview(&plan, &settings) {
                    tell(global, source, line);
                }
                lock(&frame.operator.trim.plans).insert(
                    job.world,
                    Planned {
                        plan,
                        settings,
                        at: soulshale_platform::time::now(),
                    },
                );
            }
            Ok(None) => tell(
                global,
                source,
                style::text(t("scan.cancelled", "The scan was cancelled", vec![])),
            ),
            Err(e) => tell(global, source, failed(&e)),
        }
    });
    if !started {
        return style::error(t(
            "thread",
            "Could not start the work in the background",
            vec![],
        ));
    }
    style::text(t(
        "scanning",
        "Looking at the chunks of %s; the result follows here. Nothing is changed",
        vec![value(short(&job.dimension))],
    ))
}

fn gone() -> Component {
    style::error(t("gone", "The world is not loaded", vec![]))
}

fn failed(e: &std::io::Error) -> Component {
    style::error(t(
        "failed",
        "The trim stopped: %s",
        vec![value(e.to_string())],
    ))
}

/// An area of `chunks` in km² or m².
fn area(chunks: u64) -> String {
    let m2 = chunks.saturating_mul(256);
    if m2 >= 1_000_000 {
        #[allow(clippy::cast_precision_loss, reason = "an approximate area")]
        let km2 = m2 as f64 / 1e6;
        format!("{km2:.2} km²")
    } else {
        format!("{} m²", style::number(m2))
    }
}

/// What `start` shows: chunks, area and disk space to free, what stays and why, the biggest
/// areas (click: teleport), the button to confirm.
fn preview(plan: &Plan, settings: &Settings) -> Vec<Component> {
    let dimension = short(&plan.dimension).to_owned();
    let chunks = plan.chunks();
    let kept: u64 = plan.kept.iter().map(|(_, n)| n).sum();
    let mut lines = vec![
        style::header(t("preview", "Trim of %s", vec![value(dimension.clone())])),
        style::hover(
            style::field(
                t("preview.chunks", "Chunks to remove", vec![]),
                style::value(format!(
                    "{} of {}",
                    style::number(chunks),
                    style::number(plan.scanned)
                )),
            ),
            Component::text(format!(
                "Players spent at most {} seconds near them, and they hold nothing of players",
                settings.rules.max_inhabited_ticks / 20
            )),
        ),
        style::field(
            t("preview.area", "Area", vec![]),
            style::value(area(chunks)),
        ),
        style::hover(
            style::field(
                t("preview.disk", "Disk space freed", vec![]),
                style::value(format!("about {}", crate::diagnostics::bytes(plan.bytes()))),
            ),
            Component::text("The undo store takes about as much until it expires or is purged"),
        ),
        style::field(
            t("preview.kept", "Kept", vec![]),
            style::value(style::number(kept)),
        ),
    ];
    for (why, n) in &plan.kept {
        lines.push(style::item(style::colored(
            format!("{}: {}", why.text(), style::number(*n)),
            style::TEXT,
        )));
    }
    let biggest = plan.biggest(5);
    if !biggest.is_empty() {
        lines.push(style::text(t(
            "preview.biggest",
            "Biggest areas (click to look):",
            vec![],
        )));
    }
    for region in biggest {
        let (x, z) = (region.region.0 * 512 + 256, region.region.1 * 512 + 256);
        let command = format!("/execute in {} run tp @s {x} ~ {z}", plan.dimension);
        lines.push(style::item(style::run(
            style::value(format!("{x} {z}")),
            &command,
            Component::text(format!(
                "{} chunks to remove; teleports you there",
                region.chunks.len()
            )),
        )));
    }
    if chunks == 0 {
        lines.push(style::text(t("preview.nothing", "Nothing to trim", vec![])));
        return lines;
    }
    let confirm = format!("/soulshale trim confirm {}", plan.dimension);
    lines.push(
        style::button(
            t("preview.confirm", "Trim", vec![]),
            Component::text(confirm.clone()),
            ClickEvent::RunCommand(confirm.clone()),
        )
        .append(style::colored(
            format!(
                " or {confirm} within 30 minutes; removed chunks can be put back with /soulshale \
                 trim undo"
            ),
            style::TEXT,
        )),
    );
    lines
}

/// `trim confirm`: starts the trim of the plan `world` has (after the backup of a first trim).
pub(crate) fn confirm(server: &mut Server, world: WorldId, source: CommandSource) -> Component {
    let frame = std::sync::Arc::clone(server.frame());
    if let Some(refused) = refuse(server, world) {
        return refused;
    }
    let global = Arc::clone(server.global_arc());
    let trims = &frame.operator.trim;
    if trims.of(world).is_some() {
        return busy();
    }
    let planned = lock(&trims.plans)
        .remove(&world)
        .filter(|p| p.at.elapsed() < CONFIRM_WINDOW);
    let Some(planned) = planned else {
        return style::error(t(
            "unconfirmed",
            "Nothing to confirm for this world: run /soulshale trim start first",
            vec![],
        ));
    };
    if planned.plan.chunks() == 0 {
        return style::text(t("preview.nothing", "Nothing to trim", vec![]));
    }
    let folders = folders(server);
    let needed = planned.plan.bytes().saturating_add(work::HEADROOM);
    if let Some(free) = work::free_space(&folders.root)
        && free < needed
    {
        return style::error(t(
            "disk",
            "Not enough free disk space for the undo store: %s needed, %s free",
            vec![
                value(crate::diagnostics::bytes(needed)),
                value(crate::diagnostics::bytes(free)),
            ],
        ));
    }
    let first = RunDir::list(&folders.root, &planned.plan.dimension).is_empty();
    let rules = &server.config().server;
    let backup = first && rules.trim.backup_first && rules.backup.interval.get().is_some();
    let chunks = planned.plan.chunks();
    let Some(job) = new_job(
        &global,
        server.frame(),
        world,
        Kind::Trim,
        chunks,
        Some(source),
    ) else {
        return busy();
    };
    let begin = move |global: &Arc<Global>, frame: &Arc<crate::frame::Frame>, job: &Arc<Job>| {
        run_trim(global, frame, job, &folders, Start::New(planned));
    };
    if !backup {
        return started(spawn(&global, server.frame(), &job, begin), &job);
    }
    job.backup.store(true, Ordering::Relaxed);
    let waiter_global = Arc::clone(&global);
    let (waiter_job, waiter_frame) = (Arc::clone(&job), Arc::clone(&frame));
    frame.operator.backups.wait(Box::new(move |result| {
        waiter_job.backup.store(false, Ordering::Relaxed);
        match &result.archive {
            Ok(_) if !waiter_job.cancelled.load(Ordering::Relaxed) => {
                spawn(&waiter_global, &waiter_frame, &waiter_job, begin);
            }
            Ok(_) => waiter_frame.operator.trim.remove(&waiter_job),
            Err(e) => {
                waiter_frame.operator.trim.remove(&waiter_job);
                tell(
                    &waiter_global,
                    waiter_job.source.as_ref(),
                    style::error(t(
                        "backup_failed",
                        "The backup before the trim failed (%s); nothing was trimmed",
                        vec![value(e.clone())],
                    )),
                );
            }
        }
    }));
    if !server.backup_running() && !server.start_backup(Some(BACKUP_LABEL.to_owned())) {
        frame.operator.trim.remove(&job);
        return style::error(t(
            "backup_refused",
            "The backup before the first trim could not start; nothing was trimmed",
            vec![],
        ));
    }
    style::success(t(
        "backup",
        "Making the backup %s first; the trim of %s chunks starts once it is written",
        vec![value(BACKUP_LABEL), value(style::number(chunks))],
    ))
}

fn started(ok: bool, job: &Job) -> Component {
    if !ok {
        return style::error(t(
            "thread",
            "Could not start the work in the background",
            vec![],
        ));
    }
    style::hover(
        style::success(t(
            "started",
            "Trimming %s chunks of %s",
            vec![
                value(style::number(job.chunks)),
                value(short(&job.dimension)),
            ],
        )),
        Component::text("Progress every 30 seconds; /soulshale trim status shows it at any time"),
    )
}

/// What a trim thread starts from.
enum Start {
    /// A confirmed plan.
    New(Planned),
    /// An unfinished run.
    Resume(RunDir),
}

/// A trim on its thread: the run (new or resumed), the protections, the regions.
fn run_trim(
    global: &Arc<Global>,
    frame: &std::sync::Arc<crate::frame::Frame>,
    job: &Arc<Job>,
    folders: &work::Folders,
    start: Start,
) {
    let source = job.source.as_ref();
    let guard = work::Online {
        global: Arc::clone(global),
        frame: Arc::clone(frame),
        world: job.world,
    };
    let Some(found) = work::target(global, frame, job.world) else {
        tell(global, source, gone());
        return;
    };
    let run = match start {
        Start::New(planned) => {
            let created = RunDir::create(&folders.root, &job.dimension).and_then(|run| {
                RunState {
                    plan: planned.plan,
                    settings: planned.settings,
                    format: work::format_of(&found.0.dir).to_owned(),
                    state: "running".to_owned(),
                    next: 0,
                    removed: 0,
                    freed: 0,
                }
                .save(&run)
                .map(|()| run)
            });
            match created {
                Ok(run) => run,
                Err(e) => {
                    tell(global, source, failed(&e));
                    return;
                }
            }
        }
        Start::Resume(run) => run,
    };
    let result = RunState::load(&run).and_then(|state| {
        let protected = work::protections(
            global,
            folders,
            (&found.0, &found.1),
            &state.settings,
            &job.control,
            &guard,
        )?;
        match protected {
            Some(p) => {
                work::trim(&found.0, &p, &run, (&job.control, &job.cancelled), &guard).map(Some)
            }
            None => Ok(None),
        }
    });
    let line = match result {
        Ok(Some(state)) if state.state == "done" => style::success(t(
            "finished",
            "Trim of %s finished: %s chunks removed, %s freed; /soulshale trim undo puts them back",
            vec![
                value(short(&job.dimension)),
                value(style::number(state.removed)),
                value(crate::diagnostics::bytes(state.freed)),
            ],
        )),
        Ok(Some(state)) if state.state == "cancelled" => style::warning(t(
            "cancelled",
            "Trim of %s cancelled after %s chunks; /soulshale trim undo puts them back",
            vec![
                value(short(&job.dimension)),
                value(style::number(state.removed)),
            ],
        )),
        Ok(_) if frame.operator.trim.stopping() => return,
        Ok(_) => style::warning(t(
            "interrupted",
            "Trim of %s interrupted; it goes on with the next start",
            vec![value(short(&job.dimension))],
        )),
        Err(e) => failed(&e),
    };
    tell(global, source, line);
}

/// `trim undo`: puts back the chunks of the newest trim of `world` that was not undone.
pub(crate) fn undo(server: &Server, world: WorldId, source: CommandSource) -> Component {
    let frame = std::sync::Arc::clone(server.frame());
    let global = Arc::clone(server.global_arc());
    if frame.operator.trim.of(world).is_some() {
        return busy();
    }
    let folders = folders(server);
    let dimension = global.world.dimensions.name_or_overworld(world).to_owned();
    let run = RunDir::list(&folders.root, &dimension)
        .into_iter()
        .rev()
        .find(|run| RunState::load(run).is_ok_and(|s| s.state != "undone"));
    let Some(run) = run else {
        return style::error(t("undo.none", "No trim of this world to undo", vec![]));
    };
    let Some(job) = new_job(&global, server.frame(), world, Kind::Undo, 0, Some(source)) else {
        return busy();
    };
    let id = run.id();
    let ok = spawn(&global, server.frame(), &job, move |global, frame, job| {
        let source = job.source.as_ref();
        let guard = work::Online {
            global: Arc::clone(global),
            frame: Arc::clone(frame),
            world: job.world,
        };
        let Some((target, _)) = work::target(global, frame, job.world) else {
            tell(global, source, gone());
            return;
        };
        let line = match undo_run(&target, &run, job, &guard) {
            Ok(done) if done.stopped => style::warning(t(
                "undo.stopped",
                "Undo stopped after %s chunks; /soulshale trim undo goes on",
                vec![value(style::number(done.restored))],
            )),
            Ok(done) => {
                let mut line = style::success(t(
                    "undo.finished",
                    "Put back %s chunks of %s",
                    vec![
                        value(style::number(done.restored)),
                        value(short(&job.dimension)),
                    ],
                ));
                if done.present > 0 || done.damaged > 0 {
                    line = style::hover(
                        line,
                        Component::text(format!(
                            "{} chunks were generated again meanwhile, are loaded or have players \
                         near and stay as they are; {} undo files are damaged",
                            done.present, done.damaged
                        )),
                    );
                }
                line
            }
            Err(e) => failed(&e),
        };
        tell(global, source, line);
    });
    if !ok {
        return style::error(t(
            "thread",
            "Could not start the work in the background",
            vec![],
        ));
    }
    style::text(t(
        "undo.started",
        "Putting back the chunks of trim %s of %s",
        vec![value(id), value(short(&dimension))],
    ))
}

fn undo_run(
    target: &trim::Target,
    run: &RunDir,
    job: &Job,
    guard: &work::Online,
) -> std::io::Result<trim_run::Undone> {
    let mut state = RunState::load(run)?;
    let format = work::format_of(&target.dir);
    if !state.format.is_empty() && state.format != format {
        return Err(std::io::Error::other(format!(
            "the world was converted to the {format} format since the trim; its chunks were \
             stored in the {} format",
            state.format
        )));
    }
    let done = trim_run::undo(target, run, &job.control, guard)?;
    if !done.stopped {
        state.state = String::from("undone");
        state.save(run)?;
    }
    Ok(done)
}

/// `trim purge`: deletes the undo stores of `world` (all: `None`).
pub(crate) fn purge(server: &Server, world: Option<WorldId>, source: CommandSource) -> Component {
    let frame = std::sync::Arc::clone(server.frame());
    let global = Arc::clone(server.global_arc());
    let worlds: Vec<WorldId> = match world {
        Some(w) => vec![w],
        None => global.world.dimensions.worlds().collect(),
    };
    if worlds.iter().any(|w| frame.operator.trim.of(*w).is_some()) {
        return busy();
    }
    let root = folders(server).root;
    let dimensions: Vec<String> = worlds
        .iter()
        .map(|w| global.world.dimensions.name_or_overworld(*w).to_owned())
        .collect();
    let task = move || {
        let (mut runs, mut bytes) = (0, 0);
        for dimension in &dimensions {
            for run in RunDir::list(&root, dimension) {
                let size = run.size();
                match run.remove() {
                    Ok(()) => {
                        runs += 1;
                        bytes += size;
                    }
                    Err(e) => log::warn!("Cannot delete {}: {e}", run.path.display()),
                }
            }
        }
        let line = style::success(t(
            "purged",
            "Deleted the undo stores of %s trims (%s); they cannot be undone any more",
            vec![
                value(runs.to_string()),
                value(crate::diagnostics::bytes(bytes)),
            ],
        ));
        tell(&global, Some(&source), line);
    };
    if soulshale_platform::thread::named("Trim purge".into())
        .spawn(task)
        .is_err()
    {
        return style::error(t(
            "thread",
            "Could not start the work in the background",
            vec![],
        ));
    }
    style::text(t("purging", "Deleting undo stores", vec![]))
}

/// Deletes the undo stores older than `trim.keep-days` of finished trims, on a thread.
fn expire(root: PathBuf, dimensions: Vec<String>, keep_days: u32) {
    if keep_days == 0 {
        return;
    }
    let cutoff = soulshale_platform::time::wall()
        .duration_since(soulshale_platform::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .saturating_sub(u64::from(keep_days) * 86_400);
    let task = move || {
        for dimension in &dimensions {
            for run in RunDir::list(&root, dimension) {
                let finished = RunState::load(&run).map_or(true, |s| {
                    matches!(s.state.as_str(), "done" | "cancelled" | "undone")
                });
                if finished && run.created() < cutoff {
                    match run.remove() {
                        Ok(()) => {
                            log::info!(
                                "Deleted the expired trim undo store {}",
                                run.path.display()
                            );
                        }
                        Err(e) => log::warn!("Cannot delete {}: {e}", run.path.display()),
                    }
                }
            }
        }
    };
    let _ = soulshale_platform::thread::named("Trim expiry".into()).spawn(task);
}

/// At the start: goes on with the unfinished trims and deletes expired undo stores.
pub(crate) fn resume(server: &mut Server) {
    let global = Arc::clone(server.global_arc());
    let folders = folders(server);
    let dimensions: Vec<String> = global
        .world
        .dimensions
        .worlds()
        .map(|w| global.world.dimensions.name_or_overworld(w).to_owned())
        .collect();
    expire(
        folders.root.clone(),
        dimensions,
        server.config().server.trim.keep_days,
    );
    for world in global.world.dimensions.worlds().collect::<Vec<_>>() {
        let dimension = global.world.dimensions.name_or_overworld(world).to_owned();
        for run in RunDir::list(&folders.root, &dimension) {
            let Ok(state) = RunState::load(&run) else {
                continue;
            };
            if !matches!(state.state.as_str(), "running" | "paused") {
                continue;
            }
            if refuse(server, world).is_some() {
                continue;
            }
            let Some(job) = new_job(
                &global,
                server.frame(),
                world,
                Kind::Trim,
                state.plan.chunks(),
                None,
            ) else {
                break;
            };
            job.control
                .paused
                .store(state.state == "paused", Ordering::Relaxed);
            log::info!(
                "Going on with the trim of {dimension} from the last run ({} of {} regions done)",
                state.next,
                state.plan.regions.len()
            );
            let folders = folders.clone();
            spawn(&global, server.frame(), &job, move |global, frame, job| {
                run_trim(global, frame, job, &folders, Start::Resume(run));
            });
            break;
        }
    }
}

/// When the server stops: every job ends after its region; waits up to a minute for them.
pub(crate) fn stop(frame: &std::sync::Arc<crate::frame::Frame>) {
    let trims = &frame.operator.trim;
    trims.stopping.store(true, Ordering::Relaxed);
    let jobs = trims.list();
    for job in &jobs {
        job.control.stop.store(true, Ordering::Relaxed);
    }
    let until = soulshale_platform::time::now() + Duration::from_secs(60);
    for job in jobs {
        let handle = lock(&job.thread).take();
        let Some(handle) = handle else {
            continue;
        };
        while !handle.is_finished() && soulshale_platform::time::now() < until {
            soulshale_platform::thread::sleep(Duration::from_millis(20));
        }
        if handle.is_finished() {
            let _ = handle.join();
        } else {
            log::warn!("The trim of {} did not end in time", job.dimension);
        }
    }
}

/// Once per tick on the server: progress of running trims every 30 seconds; expired undo
/// stores once a day.
pub(crate) fn tick(server: &Server, tick: u64) {
    let frame = std::sync::Arc::clone(server.frame());
    if tick > 0 && tick.is_multiple_of(EXPIRE_TICKS) {
        let global = server.global();
        let dimensions = global
            .world
            .dimensions
            .worlds()
            .map(|w| global.world.dimensions.name_or_overworld(w).to_owned())
            .collect();
        expire(
            folders(server).root,
            dimensions,
            server.config().server.trim.keep_days,
        );
    }
    if !tick.is_multiple_of(REPORT_TICKS) {
        return;
    }
    let global = server.global();
    for job in frame.operator.trim.list() {
        if job.kind == Kind::Scan || job.control.paused.load(Ordering::Relaxed) {
            continue;
        }
        let line = progress_line(&job);
        log::info!("{}", global.edge.console_text(&line));
        if let Some(source) = &job.source
            && let SourceKind::Player { uuid, .. } = &source.kind
            && global
                .roster
                .players
                .connection(crate::player_list::Uuid(*uuid))
                .is_some()
        {
            source.send_system(&global.parts(), line);
        }
    }
}

/// `Trimming overworld: 40.0% (12/30 regions, 1,234 chunks removed, 20 MiB freed)`.
pub(crate) fn progress_line(job: &Job) -> Component {
    let c = &job.control;
    let done = c.regions_done.load(Ordering::Relaxed);
    let total = c.regions_total.load(Ordering::Relaxed).max(1);
    let permille = done.min(total).saturating_mul(1000) / total;
    let what = match job.kind {
        Kind::Scan => "Scanning",
        Kind::Trim if job.backup.load(Ordering::Relaxed) => {
            "Waiting for the backup before trimming"
        }
        Kind::Trim => "Trimming",
        Kind::Undo => "Undoing the trim of",
    };
    let details = match job.kind {
        Kind::Scan => format!(
            " ({done}/{total} regions, {} chunks looked at)",
            style::number(c.chunks_seen.load(Ordering::Relaxed))
        ),
        Kind::Trim => format!(
            " ({done}/{total} regions, {} of {} chunks removed, {} freed)",
            style::number(c.removed.load(Ordering::Relaxed)),
            style::number(job.chunks),
            crate::diagnostics::bytes(c.freed.load(Ordering::Relaxed)),
        ),
        Kind::Undo => format!(
            " ({done}/{total} files, {} chunks put back)",
            style::number(c.removed.load(Ordering::Relaxed))
        ),
    };
    let mut line = style::colored(format!("{what} "), style::TEXT)
        .append(style::name(short(&job.dimension)))
        .append(style::colored(": ", style::TEXT))
        .append(style::value(format!(
            "{}.{}%",
            permille / 10,
            permille % 10
        )))
        .append(style::colored(details, style::TEXT));
    if c.paused.load(Ordering::Relaxed) {
        line = line.append(style::colored(" paused", style::WARNING));
    }
    line
}

/// The trims of the server's undo stores, newest first, for `status`: world, id, state,
/// removed chunks, freed bytes, undo store size.
pub(crate) fn stored(server: &Server) -> Vec<(String, String, RunState, u64)> {
    let global = server.global();
    let root = folders(server).root;
    let mut out = Vec::new();
    for world in global.world.dimensions.worlds() {
        let dimension = global.world.dimensions.name_or_overworld(world);
        for run in RunDir::list(&root, dimension) {
            if let Ok(state) = RunState::load(&run) {
                out.push((dimension.to_owned(), run.id(), state, run.size()));
            }
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}
