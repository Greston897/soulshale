//! `soulshale mode`: the mode of the server, read-only. The mode is `performance`,
//! hard-wired into the server: it cannot be changed in `soulshale.toml`, with
//! `SOULSHALE_PROFILE` or in game. Every setting of the mode stays in `soulshale.toml` and can
//! be changed there or with `/soulshale config`. The command exists so the answer says so
//! (also for the old `/soulshale mode <profile>` syntax).

use soulshale_command::error::CommandError;
use soulshale_command::{Arg as ErrArg, Parsed};
use soulshale_command_exec::syntax::{CommandId, SoulshaleOp};
use soulshale_config::{Config, Profile, SOULSHALE_FILE};
use soulshale_protocol::text::style;
use soulshale_protocol::text::{Component, HoverEvent};

use super::soulshale_cmd::{name, not_running, t, value};
use super::source::CommandSource;
use crate::server::Server;

/// Runs a `soulshale mode` subcommand.
pub(super) fn run(
    op: SoulshaleOp,
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    frame: &std::sync::Arc<crate::frame::Frame>,
) -> Result<i32, CommandError> {
    let handle = frame.handle.get().ok_or_else(not_running)?;
    if op == SoulshaleOp::ModeSet {
        let typed = profile_word(&parsed.input).unwrap_or("").to_owned();
        if !typed.is_empty() && Profile::parse_or_retired(&typed).is_none() {
            return Err(CommandError::new(
                "%s",
                vec![ErrArg::Component(Box::new(t(
                    "mode.unknown",
                    "Unknown mode %s; one of vanilla, balanced, spigot, performance, crowd",
                    vec![name(typed)],
                )))],
            ));
        }
        // The mode cannot be changed any more: it is hard-wired into the server. The answer
        // says so; the file is not touched.
    }
    let source = source.clone();
    handle.run_global(move |s: &mut Server| {
        for line in list(s.config()) {
            source.send_system(&source.global(), line);
        }
    });
    Ok(1)
}

/// The profile typed after `mode` on the command line (`soulshale mode performance`): the
/// mode names are literals of the syntax, so they are not in the argument list.
fn profile_word(input: &str) -> Option<&str> {
    let mut words = input
        .split_whitespace()
        .skip_while(|word| !word.eq_ignore_ascii_case("mode"));
    words.next()?;
    words.next()
}

/// `mode`: the mode of the server and that it cannot be changed any more.
fn list(config: &Config) -> Vec<Component> {
    let mut lines = vec![style::header(Component::text(format!(
        "{SOULSHALE_FILE}: mode {}",
        config.profile.name()
    )))];
    lines.push(style::text(t(
        "mode.hard_wired",
        "The mode is %s — hard-wired into the server, it cannot be changed. Every setting of \
         the mode stays in soulshale.toml.",
        vec![value(config.profile.name())],
    )));
    let summary = style::text(Component::text(config.profile.summary())).hover(
        HoverEvent::ShowText(Component::text(format!(
            "{}\n{}\nThe mode is hard-wired into the server: every setting of it stays in \
             soulshale.toml and can be changed there.",
            config.profile.name(),
            config.profile.summary()
        ))),
    );
    lines.push(style::item(summary));
    lines
}
