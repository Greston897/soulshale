//! `soulshale trim`: removing barely visited chunks ([`crate::operator::trim`]). `start` scans
//! and shows the plan, `confirm` trims, `status` shows the progress with buttons to pause,
//! continue and cancel and the trims that can be undone; `undo` and `purge` act on the undo
//! store.

use std::sync::atomic::Ordering;

use soulshale_command::Parsed;
use soulshale_command::error::CommandError;
use soulshale_game::commands::{CommandId, SoulshaleOp};
use soulshale_protocol::text::style;
use soulshale_protocol::text::{ClickEvent, Component};

use super::admin_cmd::{on_server, reply};
use super::soulshale_cmd::{short, t, value, world_arg};
use super::source::CommandSource;
use crate::global::Global;
use crate::operator::trim::{self, Kind};

/// Trims of the undo store `status` lists.
const STORED_SHOWN: usize = 5;

/// Runs a `soulshale trim` subcommand.
pub(super) fn run(
    op: SoulshaleOp,
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
) -> Result<i32, CommandError> {
    let given = world_arg(parsed, global)?;
    let world = given.unwrap_or(source.world);
    let trims = &frame.operator.trim;
    let none = || style::text(t("trim.none", "No trim is running", vec![]));
    match op {
        SoulshaleOp::TrimStart => {
            let seconds = parsed
                .args
                .int("seconds")
                .and_then(|s| u32::try_from(*s).ok());
            on_server(frame, source, move |server, source| {
                reply(
                    source,
                    trim::start_scan(server, world, seconds, source.clone()),
                );
            })
        }
        SoulshaleOp::TrimConfirm => {
            // Without a world: the only one with a plan, else the sender's.
            let planned = trims.planned();
            let world = match (given, planned.as_slice()) {
                (None, [only]) => *only,
                _ => world,
            };
            on_server(frame, source, move |server, source| {
                reply(source, trim::confirm(server, world, source.clone()));
            })
        }
        SoulshaleOp::TrimUndo => on_server(frame, source, move |server, source| {
            reply(source, trim::undo(server, world, source.clone()));
        }),
        SoulshaleOp::TrimPurge => on_server(frame, source, move |server, source| {
            reply(source, trim::purge(server, given, source.clone()));
        }),
        SoulshaleOp::TrimPause | SoulshaleOp::TrimResume => {
            let pause = op == SoulshaleOp::TrimPause;
            let n = trims.set_paused(given, pause);
            let line = match (n, pause) {
                (0, _) => none(),
                (_, true) => style::success(t(
                    "trim.paused",
                    "Paused %s trims",
                    vec![value(n.to_string())],
                )),
                (_, false) => style::success(t(
                    "trim.resumed",
                    "Continued %s trims",
                    vec![value(n.to_string())],
                )),
            };
            reply(source, line);
            Ok(i32::try_from(n).unwrap_or(i32::MAX))
        }
        SoulshaleOp::TrimCancel => {
            let n = trims.cancel(given);
            let line = if n == 0 {
                none()
            } else {
                style::success(t(
                    "trim.cancelling",
                    "Cancelling %s trims after the region in progress; removed chunks stay in \
                     the undo store",
                    vec![value(n.to_string())],
                ))
            };
            reply(source, line);
            Ok(i32::try_from(n).unwrap_or(i32::MAX))
        }
        _ => on_server(frame, source, |server, source| {
            for line in status_lines(server) {
                reply(source, line);
            }
        }),
    }
}

fn button(label: &str, command: String) -> Component {
    style::button(
        Component::text(label),
        Component::text(command.clone()),
        ClickEvent::RunCommand(command),
    )
}

/// The running jobs with their buttons, the plans waiting for `confirm` and the newest trims
/// of the undo store.
fn status_lines(server: &crate::server::Server) -> Vec<Component> {
    let global = server.global();
    let trims = &server.frame().operator.trim;
    let mut lines = vec![style::header(t("trim", "Trim", vec![]))];
    let jobs = trims.list();
    if jobs.is_empty() {
        lines.push(style::text(t("trim.none", "No trim is running", vec![])));
    }
    for job in &jobs {
        lines.push(style::item(trim::progress_line(job)));
        if job.kind != Kind::Scan {
            let toggle = if job.control.paused.load(Ordering::Relaxed) {
                button(
                    "Continue",
                    format!("/soulshale trim continue {}", job.dimension),
                )
            } else {
                button("Pause", format!("/soulshale trim pause {}", job.dimension))
            };
            lines.push(
                Component::text("   ")
                    .append(toggle)
                    .append(Component::text(" "))
                    .append(button(
                        "Cancel",
                        format!("/soulshale trim cancel {}", job.dimension),
                    )),
            );
        }
    }
    for world in trims.planned() {
        let dimension = global.world.dimensions.name_or_overworld(world);
        lines.push(style::item(
            style::colored(format!("{} waits for ", short(dimension)), style::TEXT).append(button(
                "Confirm",
                format!("/soulshale trim confirm {dimension}"),
            )),
        ));
    }
    let stored = trim::stored(server);
    if !stored.is_empty() {
        lines.push(style::text(t("trim.stored", "Undo store:", vec![])));
    }
    for (dimension, id, state, size) in stored.into_iter().take(STORED_SHOWN) {
        let mut line = style::colored(
            format!(
                "{} {id}: {}, {} chunks removed, {} freed, undo store {}",
                short(&dimension),
                state.state,
                style::number(state.removed),
                crate::diagnostics::bytes(state.freed),
                crate::diagnostics::bytes(size),
            ),
            style::TEXT,
        );
        if state.state != "undone" {
            line = line
                .append(Component::text(" "))
                .append(button("Undo", format!("/soulshale trim undo {dimension}")));
        }
        lines.push(style::item(line));
    }
    lines
}
