//! `soulshale fork` (#717): test copies of worlds ([`crate::operator::fork`]). `fork <world>
//! [<name>] [creative]` copies a world into a new extra world in the background and reports
//! its progress; `tp` brings the sender there, `list` shows the forks with buttons, `reset` and
//! `delete` ask for `confirm` and only ever act on forks.

use soulshale_platform::time::{Duration, SystemTime};
use std::sync::Arc;

use soulshale_command::Parsed;
use soulshale_command::error::CommandError;
use soulshale_game::commands::{CommandId, SoulshaleOp};
use soulshale_protocol::text::style;
use soulshale_protocol::text::{ClickEvent, Component};

use super::admin_cmd::{age_text, on_server, reply};
use super::soulshale_cmd::{err, name, short, t, value};
use super::source::CommandSource;
use crate::global::Global;
use crate::operator::fork::{self, ForkInfo};
use crate::server::fork::{Report, Step};

const CMD: &str = "/soulshale fork";

/// Runs a `soulshale fork` subcommand.
pub(super) fn run(
    op: SoulshaleOp,
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
) -> Result<i32, CommandError> {
    let fork_name = || {
        parsed
            .args
            .string("name")
            .cloned()
            .ok_or_else(|| err("fork.name", "Name the fork"))
    };
    match op {
        SoulshaleOp::Fork | SoulshaleOp::ForkCreative => {
            let world = super::execute::dimension(&global.parts(), &parsed.args, "world")?;
            let name = parsed.args.string("name").cloned().unwrap_or_else(|| {
                let dims = &global.world.dimensions;
                let base = dims
                    .folder(world)
                    .unwrap_or_else(|| short(dims.name_or_overworld(world)));
                format!("{base}-test")
            });
            let creative = op == SoulshaleOp::ForkCreative;
            on_server(frame, source, move |server, source| {
                server.fork_world(world, name, creative, &reporter(source));
            })
        }
        SoulshaleOp::ForkTp => teleport(&fork_name()?, source, global, frame),
        SoulshaleOp::ForkReset | SoulshaleOp::ForkDelete => {
            let name = fork_name()?;
            let reset = op == SoulshaleOp::ForkReset;
            on_server(frame, source, move |server, source| {
                match server.fork_status(&name) {
                    Ok(info) => reply(source, confirm_prompt(&info, reset)),
                    Err(e) => reply(source, failed(&e)),
                }
            })
        }
        SoulshaleOp::ForkResetConfirm => {
            let name = fork_name()?;
            on_server(frame, source, move |server, source| {
                server.reset_fork(&name, &reporter(source));
            })
        }
        SoulshaleOp::ForkDeleteConfirm => {
            let name = fork_name()?;
            on_server(frame, source, move |server, source| {
                server.delete_fork(&name, reporter(source));
            })
        }
        _ => Ok(list(source, global, frame)),
    }
}

/// The names of the forks, for the suggestions.
pub(crate) fn names(frame: &std::sync::Arc<crate::frame::Frame>) -> Vec<String> {
    fork::list(frame.operator.dir())
        .into_iter()
        .map(|f| f.name)
        .collect()
}

fn failed(error: &str) -> Component {
    style::error(t("fork.failed", "Fork: %s", vec![value(error)]))
}

/// Sends the steps of a fork operation to `source`.
fn reporter(source: &CommandSource) -> Report {
    let source = source.clone();
    Arc::new(move |step| reply(&source, step_line(step)))
}

fn step_line(step: Step) -> Component {
    match step {
        Step::Saving { source } => style::text(t(
            "fork.saving",
            "Forking %s: saving it, then copying in the background...",
            vec![name(source)],
        )),
        Step::Copying { done, total } => {
            let percent = (done.saturating_mul(100))
                .checked_div(total)
                .unwrap_or(100)
                .min(100);
            style::text(t(
                "fork.copying",
                "Copying: %s (%s of %s)",
                vec![
                    value(format!("{percent} %")),
                    value(crate::diagnostics::bytes(done)),
                    value(crate::diagnostics::bytes(total)),
                ],
            ))
        }
        Step::Ready {
            name: fork,
            bytes,
            took,
            reset,
        } => {
            let (key, fallback) = if reset {
                (
                    "fork.reset.done",
                    "Fork %s is a fresh copy again (%s in %s)",
                )
            } else {
                ("fork.done", "Fork %s is ready (%s in %s)")
            };
            style::success(t(
                key,
                fallback,
                vec![
                    name(fork.clone()),
                    value(crate::diagnostics::bytes(bytes)),
                    value(seconds(took)),
                ],
            ))
            .append(Component::text(" "))
            .append(tp_button(&fork))
        }
        Step::Deleted { name: fork } => {
            style::success(t("fork.deleted", "Deleted the fork %s", vec![name(fork)]))
        }
        Step::Failed { error } => failed(&error),
    }
}

fn seconds(took: Duration) -> String {
    format!("{:.1} s", took.as_secs_f64())
}

fn tp_button(fork: &str) -> Component {
    style::button(
        Component::text("Teleport"),
        Component::text(format!("Go to the fork {fork}")),
        ClickEvent::RunCommand(format!("{CMD} tp {fork}")),
    )
}

/// What `reset` or `delete` would do, with a button that confirms it.
fn confirm_prompt(info: &ForkInfo, reset: bool) -> Component {
    let (key, fallback, action, what) = if reset {
        (
            "fork.reset.ask",
            "Reset the fork %s? Everything changed in it is lost; it becomes a fresh copy of %s.",
            "reset",
            "Copy the source again",
        )
    } else {
        (
            "fork.delete.ask",
            "Delete the fork %s (a copy of %s)? Its folder is removed for good.",
            "delete",
            "Delete the fork",
        )
    };
    style::warning(t(
        key,
        fallback,
        vec![name(info.name.clone()), name(info.source.clone())],
    ))
    .append(Component::text(" "))
    .append(style::button(
        Component::text("Confirm"),
        Component::text(what),
        ClickEvent::RunCommand(format!("{CMD} {action} {} confirm", info.name)),
    ))
}

/// `soulshale fork tp <name>`: the sending player to the fork's spawn.
fn teleport(
    fork: &str,
    source: &CommandSource,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
) -> Result<i32, CommandError> {
    let uuid = source
        .uuid()
        .ok_or_else(|| err("fork.players", "Only players can go to a fork"))?;
    let info = ForkInfo::read(&frame.operator.dir().join(fork), fork)
        .filter(|_| crate::worlds::dimension_key(fork).is_ok() && !fork.contains(':'))
        .ok_or_else(|| err("fork.missing", "There is no such fork"))?;
    let target = crate::worlds::dimension_key(&info.name)
        .ok()
        .and_then(|key| global.world.dimensions.world(&key))
        .filter(|&w| global.world.dimensions.is_loaded(w))
        .ok_or_else(|| err("fork.loading", "The fork is not loaded (yet)"))?;
    let (Some(global_arc), from) = (global.arc(), source.world) else {
        return Err(super::soulshale_cmd::not_running());
    };
    let answer = source.clone();
    frame.run_in_world(target, move |w| {
        let (pos, yaw) = w.players.level.spawn;
        let travel = Arc::clone(&global_arc);
        let frame = Arc::clone(w.frame());
        w.frame().run_in_world(from, move |pw| {
            pw.teleport_to_world(
                &travel,
                &frame,
                uuid,
                target,
                pos,
                Some((yaw, 0.0)),
                Some(soulshale_abi::events::teleport_cause::COMMAND),
            );
        });
        let mut line = style::success(t(
            "fork.tp",
            "Teleporting to the fork %s: your inventory comes along, the world is a copy",
            vec![name(info.name.clone())],
        ));
        if info.creative {
            line = line.append(Component::text(" ")).append(style::text(t(
                "fork.tp.creative",
                "(creative here; your game mode comes back when you leave)",
                vec![],
            )));
        }
        reply(&answer, line);
    });
    Ok(1)
}

/// `soulshale fork [list]`: the forks with their source, age and buttons.
fn list(
    source: &CommandSource,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
) -> i32 {
    let forks = fork::list(frame.operator.dir());
    reply(
        source,
        style::header(t(
            "fork.list",
            "Forks: %s",
            vec![value(forks.len().to_string())],
        )),
    );
    if forks.is_empty() {
        reply(
            source,
            style::text(t(
                "fork.list.none",
                "No forks. %s <world> [<name>] copies a world into one",
                vec![super::soulshale_cmd::arg(style::suggest(
                    style::colored(CMD, style::COMMAND),
                    CMD,
                ))],
            )),
        );
    }
    if frame.operator.forks.busy() {
        reply(
            source,
            style::text(t("fork.busy", "A fork is being copied or deleted", vec![])),
        );
    }
    for info in &forks {
        let loaded = crate::worlds::dimension_key(&info.name)
            .ok()
            .and_then(|key| global.world.dimensions.world(&key))
            .is_some_and(|w| global.world.dimensions.is_loaded(w));
        let created = SystemTime::UNIX_EPOCH + Duration::from_secs(info.created);
        let mut line = style::name(info.name.clone())
            .append(style::colored(" of ", style::DECOR))
            .append(style::value(short(&info.source).to_owned()))
            .append(style::colored(
                format!(", {}", age_text(created)),
                style::DECOR,
            ));
        if info.creative {
            line = line.append(style::colored(", creative", style::DECOR));
        }
        if !loaded {
            line = line.append(style::colored(", not loaded", style::DECOR));
        }
        if loaded {
            line = line
                .append(Component::text(" "))
                .append(tp_button(&info.name));
        }
        for (action, what) in [
            ("reset", "Copy the source again"),
            ("delete", "Delete the fork"),
        ] {
            line = line.append(Component::text(" ")).append(style::button(
                Component::text(capitalized(action)),
                Component::text(what),
                ClickEvent::RunCommand(format!("{CMD} {action} {}", info.name)),
            ));
        }
        reply(source, style::item(line));
    }
    i32::try_from(forks.len()).unwrap_or(i32::MAX)
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
        .unwrap_or_default()
}
