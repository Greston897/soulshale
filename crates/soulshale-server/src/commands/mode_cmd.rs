//! `soulshale mode [<profile>]`: the modes (profiles) of `soulshale.toml`, chosen in game and in
//! the console. `mode` lists every mode with what it does and marks the current one; `mode
//! <profile>` selects another one: the file keeps its comments, order and own keys, every rule
//! without an explicit value switches to the new mode's value, and the server reloads at once -
//! the answer says what changed now and what needs a restart. An environment variable
//! (`SOULSHALE_PROFILE`) that overrides the file is named.

use soulshale_command::error::CommandError;
use soulshale_command::{Arg as ErrArg, Parsed};
use soulshale_command_exec::syntax::{CommandId, SoulshaleOp};
use soulshale_config::edit::{self, KeyPath};
use soulshale_config::{Config, Profile, SOULSHALE_FILE, toml};
use soulshale_protocol::text::style;
use soulshale_protocol::text::{ClickEvent, Component, HoverEvent};

use super::config_cmd::edit_file;
use super::soulshale_cmd::{count, name, not_running, t, value};
use super::source::CommandSource;
use crate::server::Server;

/// The command, for clicks and hints.
const COMMAND: &str = "/soulshale mode";

/// What each mode does, short enough for one chat line (the full one is on hover).
fn short_summary(profile: Profile) -> &'static str {
    match profile {
        Profile::Vanilla => "Vanilla, tick for tick",
        Profile::Balanced => "faster than Vanilla, nothing players notice",
        Profile::Spigot => "behaves like a Spigot server",
        Profile::Performance => "the fastest, deviates a little",
        Profile::Crowd => "performance, for very many players",
    }
}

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
        let Some(profile) = Profile::parse_or_retired(&typed) else {
            return Err(CommandError::new(
                "%s",
                vec![ErrArg::Component(Box::new(t(
                    "mode.unknown",
                    "Unknown mode %s; one of vanilla, balanced, spigot, performance, crowd",
                    vec![name(typed)],
                )))],
            ));
        };
        let renamed = !typed.is_empty() && !typed.eq_ignore_ascii_case(profile.name());
        let source = source.clone();
        handle.run_global(move |s: &mut Server| {
            for line in set(s, profile, &typed, renamed) {
                source.send_system(&source.global(), line);
            }
        });
        return Ok(1);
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

/// `mode`: every mode, the current one marked; a click selects another.
fn list(config: &Config) -> Vec<Component> {
    let mut lines = vec![style::header(Component::text(format!(
        "{SOULSHALE_FILE}: mode {}",
        config.profile.name()
    )))];
    for profile in Profile::ALL {
        let current = profile == config.profile;
        let mut label = style::name(profile.name())
            .click(ClickEvent::SuggestCommand(format!(
                "{COMMAND} {}",
                profile.name()
            )))
            .hover(HoverEvent::ShowText(Component::text(format!(
                "{}\n{}\nClick to select this mode",
                profile.name(),
                profile.summary()
            ))));
        if current {
            label = label.append(style::success(Component::text(" (current)")));
        }
        lines.push(style::item(label.append(style::colored(
            format!(" - {}", short_summary(profile)),
            style::TEXT,
        ))));
    }
    lines.push(style::text(t(
        "mode.hint",
        "Keys set in the file keep their value; everything else follows the mode",
        vec![],
    )));
    lines.push(style::usage(COMMAND, "<mode>"));
    lines
}

/// `mode <profile>`: writes the mode into `soulshale.toml` (comments and order stay), reloads
/// and answers what the change did. `typed` is the word of the command line, `renamed` says
/// that it was a retired name.
fn set(server: &mut Server, profile: Profile, typed: &str, renamed: bool) -> Vec<Component> {
    let from = server.config().profile;
    let path = KeyPath {
        world: None,
        entry: edit::Entry::Profile,
    };
    let chosen = toml::Value::String(profile.name().to_owned());
    let reload = match edit_file(server, |text| {
        edit::set_in_text(text, &path, &chosen).map(Some)
    }) {
        Ok(Some(reload)) => reload,
        Ok(None) => return Vec::new(),
        Err(lines) => return lines,
    };
    let mut lines = Vec::new();
    if renamed {
        lines.push(style::text(t(
            "mode.renamed",
            "%s was renamed: using %s",
            vec![name(typed.to_owned()), value(profile.name())],
        )));
    }
    let report = match reload {
        Ok(report) => report,
        Err(e) => {
            lines.push(style::error(t(
                "reload.failed",
                "Reloading soulshale.toml failed, the old values stay:",
                vec![],
            )));
            lines.push(style::item(style::value(e)));
            return lines;
        }
    };
    let now = server.config().profile;
    if now != profile {
        let variable = edit::env_override(&path)
            .map_or_else(|| "SOULSHALE_PROFILE".to_owned(), |(name, _)| name);
        lines.push(style::warning(t(
            "mode.env",
            "soulshale.toml now says %s, but the environment variable %s keeps %s: remove it to use the file",
            vec![value(profile.name()), name(variable), value(now.name())],
        )));
    } else if profile == from {
        lines.push(style::text(t(
            "mode.same",
            "The mode stays %s",
            vec![value(now.name())],
        )));
    } else {
        lines.push(style::success(t(
            "mode.set",
            "The mode is now %s",
            vec![value(profile.name())],
        )));
        lines.push(style::text(Component::text(profile.summary())));
        if !report.applied.is_empty() || !report.restart.is_empty() {
            lines.push(style::text(t(
                "mode.changed",
                "%s settings changed: %s now, %s after a restart",
                vec![
                    count(report.applied.len().saturating_add(report.restart.len()) as u64),
                    count(report.applied.len() as u64),
                    count(report.restart.len() as u64),
                ],
            )));
        }
        if !report.restart.is_empty() {
            let keys: Vec<&str> = report.restart.iter().take(3).map(String::as_str).collect();
            let more = report.restart.len().saturating_sub(keys.len());
            let mut shown = keys.join(", ");
            if more > 0 {
                shown.push_str(", ...");
            }
            lines.push(
                style::rated("Takes effect after a restart ", style::Rating::Fair)
                    .append(style::value(shown)),
            );
            lines.push(style::button(
                Component::text("Restart"),
                Component::text("/soulshale restart"),
                ClickEvent::SuggestCommand("/soulshale restart".to_owned()),
            ));
        }
    }
    lines
}
