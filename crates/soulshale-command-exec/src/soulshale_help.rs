//! The help of `soulshale` (#608): `/soulshale [help [<page>]]` lists the subcommands the
//! sender may use in pages, each with its arguments and a short description (the full usage
//! and the permission node on hover, a click fills it in); a line of `soulshale` that does not
//! parse gets its usage below the error. Also the tab completion values of its arguments.

use std::sync::{Arc, PoisonError};

use soulshale_command::{Requirement, Source as _};
use soulshale_game::commands::{SoulshaleOp, suggest};
use soulshale_protocol::text::style;
use soulshale_protocol::text::{Arg, Component, NamedColor};

use super::source::{CommandSource, SourceKind};
use crate::Parts;

/// A text of the `soulshale` commands: key `soulshale.command.<key>`, English fallback.
pub fn t(key: &str, fallback: &str, args: Vec<Arg>) -> Component {
    Component::translatable_args(format!("soulshale.command.{key}"), args).fallback(fallback)
}

/// A component argument of a `soulshale` text.
pub fn arg(c: Component) -> Arg {
    Arg::Component(Box::new(c))
}

/// A subcommand in the help: name, arguments shown in the list, every form, description.
struct Sub {
    name: &'static str,
    arguments: &'static str,
    forms: &'static [&'static str],
    description: &'static str,
}

const fn sub(
    name: &'static str,
    arguments: &'static str,
    forms: &'static [&'static str],
    description: &'static str,
) -> Sub {
    Sub {
        name,
        arguments,
        forms,
        description,
    }
}

/// Every subcommand of [`SoulshaleOp::SUBCOMMANDS`]; a list line stays within the chat width.
const SUBS: [Sub; 27] = [
    sub("version", "", &[""], "Server version"),
    sub("status", "", &[""], "TPS, tick times, memory"),
    sub("memory", "", &[""], "Memory use"),
    sub("chunks", "[<world>]", &["[<world>]"], "Busiest chunks"),
    sub(
        "entities",
        "[<world>]",
        &["[<world> [<type>]]"],
        "Entities by type",
    ),
    sub(
        "profile",
        "[<seconds>]",
        &["[<seconds>]"],
        "Profile the server",
    ),
    sub(
        "lag",
        "[<seconds>]",
        &[
            "[<seconds>]",
            "stop",
            "chunks|entities|blocks|worlds|plugins [<page>]",
        ],
        "Find lag",
    ),
    sub("reload", "config", &["config"], "Reload soulshale.toml"),
    sub(
        "config",
        "[<action>]",
        &[
            "[list [<section>] [<page>]]",
            "get <key>",
            "set <key> <value>",
            "reset <key>",
            "search <text>",
        ],
        "Change settings",
    ),
    sub("debug", "<player>", &["<player>"], "Connection details"),
    sub(
        "session",
        "[mark]",
        &["", "mark [<note>]"],
        "Session recording",
    ),
    sub(
        "replay",
        "[<action>]",
        &[
            "list [<page>]",
            "load <recording>",
            "play",
            "pause",
            "speed <factor>",
            "seek <tick|mm:ss|divergence>",
            "follow <player>",
            "info",
            "stop",
        ],
        "Replay viewer",
    ),
    sub(
        "tablist",
        "<targets> set|clear",
        &["<targets> set <header> <footer>", "<targets> clear"],
        "Tab list",
    ),
    sub(
        "plugins",
        "[<action>]",
        &[
            "[list [<page>]]",
            "reload [<plugin>]",
            "enable <plugin>",
            "disable <plugin>",
            "load [<file>]",
        ],
        "Manage plugins",
    ),
    sub("players", "[<page>]", &["[<page>]"], "Online players"),
    sub("ping", "[<player>]", &["[<player>]"], "Latency"),
    sub("worlds", "", &[""], "Loaded worlds"),
    sub(
        "maintenance",
        "[<action>]",
        &["", "on [<reason>]", "kick [<reason>]", "off"],
        "Maintenance mode",
    ),
    sub(
        "restart",
        "[<seconds>]",
        &[
            "[<seconds> [<reason>]]",
            "update [<seconds> [<reason>]]",
            "cancel",
        ],
        "Restart the server",
    ),
    sub(
        "backup",
        "[<name>]",
        &[
            "[<name>]",
            "now [<name>]",
            "status",
            "list [<page>]",
            "save",
            "restore <backup> | cancel",
            "export <backup>",
        ],
        "Backups",
    ),
    sub(
        "schedule",
        "[<action>]",
        &[
            "[list [<page>]]",
            "add <name> restart|backup <when>",
            "add <name> announce|command \"<when>\" <text>",
            "remove <task>",
            "run <task>",
            "skip <task>",
            "pause|resume <task>",
        ],
        "Scheduled tasks",
    ),
    sub(
        "pregen",
        "[<action>]",
        &[
            "start [<world>] [center <x> <z>|spawn] [radius <n> [blocks|chunks]] \
             [shape square|circle]",
            "start [<world>] worldborder",
            "confirm",
            "status",
            "pause [<world>]",
            "continue [<world>]",
            "cancel [<world>]",
        ],
        "Generate chunks",
    ),
    sub(
        "trim",
        "[<action>]",
        &[
            "start [<world>] [inhabited <seconds>]",
            "confirm [<world>]",
            "status",
            "pause [<world>]",
            "continue [<world>]",
            "cancel [<world>]",
            "undo [<world>]",
            "purge [<world>]",
        ],
        "Remove unvisited chunks",
    ),
    sub("dump", "", &[""], "Bug report file"),
    sub(
        "tunnel",
        "[<action>]",
        &["[status]", "on", "off", "name [<name>]"],
        "No port forwarding",
    ),
    sub(
        "fork",
        "[<action>]",
        &[
            "[list]",
            "<world> [<name>] [creative]",
            "tp <name>",
            "reset <name>",
            "delete <name>",
        ],
        "Test copies of worlds",
    ),
    sub("voice", "[status]", &["[status]"], "Voice chat"),
];

/// Help entries per page.
const PER_PAGE: usize = 8;

/// The labels of the command.
const LABELS: [&str; 4] = ["soulshale", "soul", "soulshale:soulshale", "soulshale:soul"];

/// The actions of `soulshale replay` for the tab completion.
const REPLAY_ACTIONS: [&str; 10] = [
    "help", "list", "load", "play", "pause", "speed", "seek", "follow", "info", "stop",
];

/// The subcommands `source` may use, with their permission node; those the server left out
/// (`session` and `replay` without their settings) are not there.
fn allowed(source: &CommandSource) -> Vec<(&'static Sub, &'static str)> {
    let commands = Arc::clone(
        &source
            .global()
            .systems
            .commands
            .read()
            .unwrap_or_else(PoisonError::into_inner),
    );
    SoulshaleOp::SUBCOMMANDS
        .into_iter()
        .filter(|(_, name, ..)| commands.find(&["soulshale", name]).is_some())
        .filter(|(_, _, node, level)| {
            source.meets(&Requirement {
                level: *level,
                permission: Some(node),
                node_decides: true,
            })
        })
        .filter_map(|(_, name, node, _)| SUBS.iter().find(|s| s.name == name).map(|s| (s, node)))
        .collect()
}

/// The full usage of a subcommand, a line per form.
fn forms(sub: &Sub) -> String {
    sub.forms
        .iter()
        .map(|form| {
            if form.is_empty() {
                format!("/soulshale {}", sub.name)
            } else {
                format!("/soulshale {} {form}", sub.name)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `soulshale help [<page>]`: the page of the subcommands `source` may use.
pub fn help_lines(source: &CommandSource, page: usize) -> Vec<Component> {
    help_page(&allowed(source), page)
}

fn help_page(allowed: &[(&Sub, &str)], page: usize) -> Vec<Component> {
    let (entries, page, pages) = style::page(allowed, page, PER_PAGE);
    let mut lines = vec![style::header_page(
        t("help", "Soulshale commands", vec![]),
        page,
        pages,
    )];
    for (sub, node) in entries {
        let details = Component::text(forms(sub)).append(style::colored(
            format!("\nPermission: {node}"),
            NamedColor::DarkGray,
        ));
        lines.push(style::help_entry(
            &format!("/soulshale {}", sub.name),
            sub.arguments,
            t(&format!("help.{}", sub.name), sub.description, vec![]),
            Some(details),
        ));
    }
    lines.extend(style::pager("/soulshale help", page, pages));
    lines
}

/// Below the error of a `soulshale` line that does not parse: the usage of its subcommand, or
/// where the help is. Nothing for other commands and for command blocks.
pub fn send_usage_hint(source: &CommandSource, global: &Parts<'_>, command: &str) {
    if matches!(
        source.kind,
        SourceKind::CommandBlock(_) | SourceKind::Server
    ) {
        return;
    }
    for line in usage_hint(&allowed(source), command) {
        source.send_system(global, line);
    }
}

fn usage_hint(allowed: &[(&Sub, &str)], command: &str) -> Vec<Component> {
    let mut words = command.trim_start_matches('/').split_whitespace();
    if !words.next().is_some_and(|label| LABELS.contains(&label)) {
        return Vec::new();
    }
    let Some(sub) = words
        .next()
        .and_then(|name| allowed.iter().find(|(s, _)| s.name == name))
        .map(|(s, _)| *s)
    else {
        return vec![style::text(t(
            "help.hint",
            "See %s for the commands",
            vec![arg(style::run(
                style::colored("/soulshale help", style::COMMAND),
                "/soulshale help",
                Component::text("Click to show the commands"),
            ))],
        ))];
    };
    let command = format!("/soulshale {}", sub.name);
    let label = style::text(t("usage", "Usage:", vec![]));
    match sub.forms {
        [form] => vec![
            label
                .append(Component::text(" "))
                .append(style::usage(&command, form)),
        ],
        forms => std::iter::once(label)
            .chain(
                forms
                    .iter()
                    .map(|form| style::item(style::usage(&command, form))),
            )
            .collect(),
    }
}

/// The values of the `soulshale.*` suggestion providers.
pub fn suggestions(provider: &str) -> Vec<String> {
    let values: &[&str] = match provider {
        suggest::SOULSHALE_SECONDS => &["10", "30", "60", "300"],
        suggest::SOULSHALE_RADIUS => &["500", "1000", "2500", "5000", "10000"],
        suggest::SOULSHALE_REPLAY => &REPLAY_ACTIONS,
        _ => &[],
    };
    values.iter().map(|v| (*v).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english(c: &Component) -> String {
        c.to_string_in(&|_| None)
    }

    fn all() -> Vec<(&'static Sub, &'static str)> {
        SUBS.iter().map(|s| (s, "soulshale.command.x")).collect()
    }

    #[test]
    fn every_subcommand_has_help_and_fits_the_chat() {
        for (_, name, ..) in SoulshaleOp::SUBCOMMANDS {
            let sub = SUBS.iter().find(|s| s.name == name);
            let sub = sub.unwrap_or_else(|| panic!("no help for {name}"));
            let line = format!(
                "/soulshale {} {} - {}",
                sub.name, sub.arguments, sub.description
            );
            assert!(line.len() <= style::MAX_LINE, "{line}");
        }
    }

    #[test]
    fn help_pages_and_usage() {
        let lines = help_page(&all(), 1);
        let text: Vec<String> = lines.iter().map(english).collect();
        assert_eq!(text[0], "--- Soulshale commands (1/4) ---");
        assert_eq!(text[1], "/soulshale version - Server version");
        assert_eq!(text[9], "« Page 1/4 »");
        assert_eq!(help_page(&all(), 7).len(), 5);
        let hint: Vec<String> = usage_hint(&all(), "soul debug")
            .iter()
            .map(english)
            .collect();
        assert_eq!(hint, ["Usage: /soulshale debug <player>"]);
        let hint = usage_hint(&all(), "soulshale backup x");
        assert_eq!(hint.len(), 8);
        assert_eq!(english(&hint[4]), " • /soulshale backup list [<page>]");
        assert_eq!(
            english(&usage_hint(&all(), "soulshale nope")[0]),
            "See /soulshale help for the commands"
        );
        assert_eq!(usage_hint(&all(), "give @s stone").len(), 0);
    }
}
