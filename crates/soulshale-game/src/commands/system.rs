//! Syntax of the system commands: debug, fetchprofile, jfr, random, schedule, spectate,
//! stopwatch, test, version, waypoint.

use soulshale_command::{ArgumentType, Builder, Dispatcher, StringKind, argument, literal};

use super::{
    CommandId, FetchProfileOp, RandomOp, SoulshaleOp, StopwatchOp, TestOp, WaypointOp, level,
    suggest,
};

fn int() -> ArgumentType {
    ArgumentType::Integer {
        min: None,
        max: None,
    }
}

fn entity() -> ArgumentType {
    ArgumentType::Entity {
        single: true,
        players_only: false,
    }
}

/// `DebugCommand`.
pub(super) fn register_debug(d: &mut Dispatcher<CommandId>) {
    d.register(
        literal("debug")
            .requires(level::ADMINS)
            .then(literal("start").executes(CommandId::DebugStart))
            .then(literal("stop").executes(CommandId::DebugStop))
            .then(
                literal("function").requires(level::ADMINS).then(
                    argument("name", ArgumentType::Function)
                        .suggests(suggest::FUNCTIONS)
                        .executes(CommandId::DebugFunction),
                ),
            ),
    );
}

/// `RandomCommand`.
pub(super) fn register_random(d: &mut Dispatcher<CommandId>) {
    let draw = |name: &str, op: RandomOp| {
        literal(name).then(
            argument("range", ArgumentType::IntRange)
                .executes(CommandId::Random(op))
                .then(
                    argument("sequence", ArgumentType::Identifier)
                        .suggests(suggest::RANDOM_SEQUENCES)
                        .requires(level::GAMEMASTERS)
                        .executes(CommandId::Random(op)),
                ),
        )
    };
    let seed = |op: RandomOp| {
        let id = CommandId::Random(op);
        argument("seed", int()).executes(id).then(
            argument("includeWorldSeed", ArgumentType::Bool)
                .executes(id)
                .then(argument("includeSequenceId", ArgumentType::Bool).executes(id)),
        )
    };
    d.register(
        literal("random")
            .then(draw("value", RandomOp::Value))
            .then(draw("roll", RandomOp::Roll))
            .then(
                literal("reset")
                    .requires(level::GAMEMASTERS)
                    .then(
                        literal("*")
                            .executes(CommandId::Random(RandomOp::ResetAll))
                            .then(seed(RandomOp::ResetAllWithDefaults)),
                    )
                    .then(
                        argument("sequence", ArgumentType::Identifier)
                            .suggests(suggest::RANDOM_SEQUENCES)
                            .executes(CommandId::Random(RandomOp::Reset))
                            .then(seed(RandomOp::ResetWithSeed)),
                    ),
            ),
    );
}

/// `FetchProfileCommand`.
pub(super) fn register_fetch_profile(d: &mut Dispatcher<CommandId>) {
    let fetch = CommandId::FetchProfile;
    d.register(
        literal("fetchprofile")
            .requires(level::GAMEMASTERS)
            .then(
                literal("name").then(
                    argument("name", ArgumentType::String(StringKind::GreedyPhrase))
                        .executes(fetch(FetchProfileOp::Name)),
                ),
            )
            .then(
                literal("id")
                    .then(argument("id", ArgumentType::Uuid).executes(fetch(FetchProfileOp::Id))),
            )
            .then(
                literal("entity")
                    .then(argument("entity", entity()).executes(fetch(FetchProfileOp::Entity))),
            ),
    );
}

/// `ScheduleCommand`.
pub(super) fn register_schedule(d: &mut Dispatcher<CommandId>) {
    d.register(
        literal("schedule")
            .requires(level::GAMEMASTERS)
            .then(
                literal("function").then(
                    argument("function", ArgumentType::Function)
                        .suggests(suggest::FUNCTIONS)
                        .then(
                            argument("time", ArgumentType::Time { min: 0 })
                                .executes(CommandId::ScheduleFunction(true))
                                .then(
                                    literal("append").executes(CommandId::ScheduleFunction(false)),
                                )
                                .then(
                                    literal("replace").executes(CommandId::ScheduleFunction(true)),
                                ),
                        ),
                ),
            )
            .then(
                literal("clear").then(
                    argument("function", ArgumentType::Identifier)
                        .suggests(suggest::SCHEDULED)
                        .executes(CommandId::ScheduleClear),
                ),
            ),
    );
}

/// `VersionCommand` (with the dedicated server's permission check), as `label`.
pub(super) fn register_version(d: &mut Dispatcher<CommandId>, label: &str) {
    d.register(
        literal(label)
            .requires(level::GAMEMASTERS)
            .executes(CommandId::Version),
    );
}

/// Paper's `plugins` and its alias `pl`.
pub(super) fn register_plugins(d: &mut Dispatcher<CommandId>) {
    for label in ["plugins", "pl"] {
        d.register(
            literal(label)
                .permission("bukkit.command.plugins")
                .executes(CommandId::Plugins),
        );
    }
}

/// Bukkit's `version [<plugin>]` and its aliases `ver` and `about`.
pub(super) fn register_bukkit_version(d: &mut Dispatcher<CommandId>) {
    for label in ["version", "ver", "about"] {
        d.register(
            literal(label)
                .permission("bukkit.command.version")
                .executes(CommandId::BukkitVersion)
                .then(
                    argument("plugin", ArgumentType::String(StringKind::GreedyPhrase))
                        .suggests(suggest::PLUGINS)
                        .executes(CommandId::BukkitVersion),
                ),
        );
    }
}

/// Soulshale's own `soulshale <sub>` and its alias `soul`, also namespaced `soulshale:`; Paper's
/// `tps` and `mspt` as commands of their own, without a namespace only with `options.bukkit`.
/// `session` and `replay` only exist with their settings. Each subcommand needs its node
/// `soulshale.command.<sub>`, which a permission plugin can grant or deny; without its answer
/// the default permission level of [`SoulshaleOp::SUBCOMMANDS`].
pub(super) fn register_soulshale(d: &mut Dispatcher<CommandId>, options: super::ServerCommands) {
    let run = CommandId::Soulshale;
    let world = || argument("world", ArgumentType::Dimension);
    for label in ["soulshale", "soul", "soulshale:soulshale", "soulshale:soul"] {
        let mut root = operator_nodes(
            literal(label)
                .executes(run(SoulshaleOp::Help))
                .then(
                    literal("help")
                        .executes(run(SoulshaleOp::Help))
                        .then(page().executes(run(SoulshaleOp::Help))),
                )
                .then(guarded(
                    SoulshaleOp::Version,
                    literal("version").executes(run(SoulshaleOp::Version)),
                ))
                .then(guarded(
                    SoulshaleOp::Status,
                    literal("status").executes(run(SoulshaleOp::Status)),
                ))
                .then(guarded(
                    SoulshaleOp::Profile,
                    literal("profile").executes(run(SoulshaleOp::Profile)).then(
                        argument(
                            "seconds",
                            ArgumentType::Integer {
                                min: Some(1),
                                max: Some(600),
                            },
                        )
                        .suggests(suggest::SOULSHALE_SECONDS)
                        .executes(run(SoulshaleOp::Profile)),
                    ),
                ))
                .then(guarded(SoulshaleOp::Lag, lag_node()))
                .then(guarded(
                    SoulshaleOp::Chunks,
                    literal("chunks")
                        .executes(run(SoulshaleOp::Chunks))
                        .then(world().executes(run(SoulshaleOp::Chunks))),
                ))
                .then(guarded(
                    SoulshaleOp::Entities,
                    literal("entities")
                        .executes(run(SoulshaleOp::Entities))
                        .then(
                            world().executes(run(SoulshaleOp::Entities)).then(
                                argument(
                                    "type",
                                    ArgumentType::Resource {
                                        registry: "minecraft:entity_type",
                                    },
                                )
                                .executes(run(SoulshaleOp::Entities)),
                            ),
                        ),
                ))
                .then(guarded(
                    SoulshaleOp::Memory,
                    literal("memory").executes(run(SoulshaleOp::Memory)),
                ))
                .then(guarded(
                    SoulshaleOp::ReloadConfig,
                    literal("reload")
                        .then(literal("config").executes(run(SoulshaleOp::ReloadConfig))),
                ))
                .then(guarded(
                    SoulshaleOp::Debug,
                    literal("debug").then(
                        argument(
                            "player",
                            ArgumentType::Entity {
                                single: true,
                                players_only: true,
                            },
                        )
                        .executes(run(SoulshaleOp::Debug)),
                    ),
                ))
                .then(guarded(
                    SoulshaleOp::TabListSet,
                    literal("tablist").then(
                        argument(
                            "targets",
                            ArgumentType::Entity {
                                single: false,
                                players_only: true,
                            },
                        )
                        .then(literal("clear").executes(run(SoulshaleOp::TabListClear)))
                        .then(
                            literal("set").then(
                                argument("header", ArgumentType::Component).then(
                                    argument("footer", ArgumentType::Component)
                                        .executes(run(SoulshaleOp::TabListSet)),
                                ),
                            ),
                        ),
                    ),
                ))
                .then(guarded(SoulshaleOp::Plugins, plugins_node())),
        );
        if options.session {
            root = root.then(guarded(
                SoulshaleOp::Session,
                literal("session").executes(run(SoulshaleOp::Session)).then(
                    literal("mark")
                        .executes(run(SoulshaleOp::SessionMark))
                        .then(
                            argument("note", ArgumentType::String(StringKind::GreedyPhrase))
                                .executes(run(SoulshaleOp::SessionMark)),
                        ),
                ),
            ));
        }
        d.register(root);
    }
    let mut short = vec!["soulshale:tps", "soulshale:mspt"];
    if options.bukkit {
        short.extend(["tps", "mspt"]);
    }
    for label in short {
        let (op, (node, level)) = if label.ends_with("tps") {
            (SoulshaleOp::Tps, SoulshaleOp::TPS)
        } else {
            (SoulshaleOp::Mspt, SoulshaleOp::MSPT)
        };
        d.register(
            literal(label)
                .executes(run(op))
                .permission_or_level(node, level),
        );
    }
}

/// `soulshale lag [<seconds>]`, `lag stop` and `lag <ranking> [<page>]`.
fn lag_node() -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let mut node = literal("lag")
        .executes(run(SoulshaleOp::Lag))
        .then(
            argument(
                "seconds",
                ArgumentType::Integer {
                    min: Some(1),
                    max: Some(300),
                },
            )
            .suggests(suggest::SOULSHALE_SECONDS)
            .executes(run(SoulshaleOp::Lag)),
        )
        .then(literal("stop").executes(run(SoulshaleOp::LagStop)));
    for ranking in ["chunks", "entities", "blocks", "worlds", "plugins"] {
        node = node.then(
            literal(ranking)
                .executes(run(SoulshaleOp::LagShow))
                .then(page().executes(run(SoulshaleOp::LagShow))),
        );
    }
    node
}

/// A subcommand node with its permission node and default level of
/// [`SoulshaleOp::SUBCOMMANDS`].
fn guarded(op: SoulshaleOp, node: Builder<CommandId>) -> Builder<CommandId> {
    let (_, _, permission, default) = SoulshaleOp::SUBCOMMANDS
        .into_iter()
        .find(|(o, ..)| *o == op)
        .unwrap_or((op, "", "soulshale.command", level::OWNERS));
    node.permission_or_level(permission, default)
}

/// `<seconds> [<reason>]` of a restart.
fn restart_seconds(op: SoulshaleOp) -> Builder<CommandId> {
    argument(
        "seconds",
        ArgumentType::Integer {
            min: Some(0),
            max: Some(86_400),
        },
    )
    .suggests(suggest::SOULSHALE_SECONDS)
    .executes(CommandId::Soulshale(op))
    .then(reason(op))
}

fn reason(op: SoulshaleOp) -> Builder<CommandId> {
    argument("reason", ArgumentType::String(StringKind::GreedyPhrase))
        .executes(CommandId::Soulshale(op))
}

/// `<page>` of a list in pages.
fn page() -> Builder<CommandId> {
    argument(
        "page",
        ArgumentType::Integer {
            min: Some(1),
            max: None,
        },
    )
}

/// The `name` of a backup: greedy, so that every text reaches the command's check of the name.
fn backup_name() -> Builder<CommandId> {
    argument("name", ArgumentType::String(StringKind::GreedyPhrase))
        .executes(CommandId::Soulshale(SoulshaleOp::BackupNow))
}

/// A `<backup>` of `/soulshale backup restore|export`: `latest`, a time stamp or a name.
fn backup_arg(op: SoulshaleOp) -> Builder<CommandId> {
    argument("backup", ArgumentType::String(StringKind::SingleWord))
        .suggests(suggest::SOULSHALE_BACKUPS)
        .executes(CommandId::Soulshale(op))
}

fn one_player() -> ArgumentType {
    ArgumentType::Entity {
        single: true,
        players_only: true,
    }
}

/// The operator subcommands: `players`, `ping`, `worlds`, `maintenance`, `restart`, `backup`,
/// `pregen`, `dump` and `tunnel`.
fn operator_nodes(root: Builder<CommandId>) -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let status = |name: &str, op: SoulshaleOp| literal(name).executes(run(op));
    root.then(guarded(
        SoulshaleOp::Players,
        status("players", SoulshaleOp::Players).then(page().executes(run(SoulshaleOp::Players))),
    ))
    .then(guarded(
        SoulshaleOp::Ping,
        status("ping", SoulshaleOp::Ping)
            .then(argument("player", one_player()).executes(run(SoulshaleOp::Ping))),
    ))
    .then(guarded(
        SoulshaleOp::Worlds,
        status("worlds", SoulshaleOp::Worlds),
    ))
    .then(guarded(
        SoulshaleOp::Maintenance,
        status("maintenance", SoulshaleOp::Maintenance)
            .then(status("on", SoulshaleOp::MaintenanceOn).then(reason(SoulshaleOp::MaintenanceOn)))
            .then(
                status("kick", SoulshaleOp::MaintenanceKick)
                    .then(reason(SoulshaleOp::MaintenanceKick)),
            )
            .then(status("off", SoulshaleOp::MaintenanceOff)),
    ))
    .then(guarded(
        SoulshaleOp::Restart,
        status("restart", SoulshaleOp::Restart)
            .then(status("cancel", SoulshaleOp::RestartCancel))
            .then(
                status("update", SoulshaleOp::RestartUpdate)
                    .then(restart_seconds(SoulshaleOp::RestartUpdate)),
            )
            .then(restart_seconds(SoulshaleOp::Restart)),
    ))
    .then(guarded(
        SoulshaleOp::BackupStatus,
        status("backup", SoulshaleOp::BackupNow)
            .then(backup_name())
            .then(status("status", SoulshaleOp::BackupStatus))
            .then(status("save", SoulshaleOp::BackupSave))
            .then(status("now", SoulshaleOp::BackupNow).then(backup_name()))
            .then(
                status("list", SoulshaleOp::BackupList)
                    .then(page().executes(run(SoulshaleOp::BackupList))),
            )
            .then(
                status("restore", SoulshaleOp::BackupRestore)
                    .then(status("cancel", SoulshaleOp::BackupRestoreCancel))
                    .then(
                        backup_arg(SoulshaleOp::BackupRestore)
                            .then(status("confirm", SoulshaleOp::BackupRestoreConfirm)),
                    ),
            )
            .then(literal("export").then(backup_arg(SoulshaleOp::BackupExport))),
    ))
    .then(guarded(
        SoulshaleOp::Schedule(ScheduleOp::List),
        schedule_node(),
    ))
    .then(guarded(SoulshaleOp::PregenStatus, pregen_node()))
    .then(guarded(SoulshaleOp::TrimStatus, trim_node()))
    .then(guarded(SoulshaleOp::Config, config_node()))
    .then(guarded(
        SoulshaleOp::Dump,
        status("dump", SoulshaleOp::Dump),
    ))
    .then(guarded(
        SoulshaleOp::Tunnel,
        status("tunnel", SoulshaleOp::Tunnel)
            .then(status("status", SoulshaleOp::Tunnel))
            .then(status("on", SoulshaleOp::TunnelOn))
            .then(status("off", SoulshaleOp::TunnelOff))
            .then(
                status("name", SoulshaleOp::TunnelName).then(
                    argument("name", ArgumentType::String(StringKind::SingleWord))
                        .executes(run(SoulshaleOp::TunnelName)),
                ),
            ),
    ))
    .then(guarded(SoulshaleOp::ForkList, fork_node()))
    .then(guarded(
        SoulshaleOp::Voice,
        status("voice", SoulshaleOp::Voice).then(status("status", SoulshaleOp::Voice)),
    ))
}

/// `soulshale fork [list | <world> [<name>] [creative] | tp <name> | reset <name> [confirm] |
/// delete <name> [confirm]]` (#717).
fn fork_node() -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let fork = || {
        argument("name", ArgumentType::String(StringKind::SingleWord))
            .suggests(suggest::SOULSHALE_FORKS)
    };
    let creative = || literal("creative").executes(run(SoulshaleOp::ForkCreative));
    let confirmed = |name: &str, op: SoulshaleOp, confirm: SoulshaleOp| {
        literal(name).then(
            fork()
                .executes(run(op))
                .then(literal("confirm").executes(run(confirm))),
        )
    };
    literal("fork")
        .executes(run(SoulshaleOp::ForkList))
        .then(literal("list").executes(run(SoulshaleOp::ForkList)))
        .then(literal("tp").then(fork().executes(run(SoulshaleOp::ForkTp))))
        .then(confirmed(
            "reset",
            SoulshaleOp::ForkReset,
            SoulshaleOp::ForkResetConfirm,
        ))
        .then(confirmed(
            "delete",
            SoulshaleOp::ForkDelete,
            SoulshaleOp::ForkDeleteConfirm,
        ))
        .then(
            argument("world", ArgumentType::Dimension)
                .executes(run(SoulshaleOp::Fork))
                .then(creative())
                .then(
                    argument("name", ArgumentType::String(StringKind::SingleWord))
                        .executes(run(SoulshaleOp::Fork))
                        .then(creative()),
                ),
        )
}

/// The subcommands of `soulshale schedule` (#716).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScheduleOp {
    /// `schedule [list [<page>]]`.
    List,
    /// `schedule add <name> restart <when>`.
    AddRestart,
    /// `schedule add <name> backup <when>`.
    AddBackup,
    /// `schedule add <name> announce "<when>" <text>`.
    AddAnnounce,
    /// `schedule add <name> command "<when>" <command>`.
    AddCommand,
    /// `schedule remove <task>`.
    Remove,
    /// `schedule run <task>`: now.
    Run,
    /// `schedule skip <task>`: its next run (again: not).
    Skip,
    /// `schedule pause <task>`.
    Pause,
    /// `schedule resume <task>`.
    Resume,
}

/// `soulshale schedule [list [<page>]] | add <name> <type> <when> [<text>] | remove|run|skip|
/// pause|resume <task>`: each action with its own permission node (default level 4).
fn schedule_node() -> Builder<CommandId> {
    let run = |op| CommandId::Soulshale(SoulshaleOp::Schedule(op));
    let task = |name: &str, node: &'static str, op| {
        literal(name).permission_or_level(node, level::OWNERS).then(
            argument("task", ArgumentType::String(StringKind::SingleWord))
                .suggests(suggest::SOULSHALE_SCHEDULE_TASKS)
                .executes(run(op)),
        )
    };
    let simple = |kind: &str, op| {
        literal(kind).then(
            argument("when", ArgumentType::String(StringKind::GreedyPhrase))
                .suggests(suggest::SOULSHALE_SCHEDULE_WHEN)
                .executes(run(op)),
        )
    };
    let with_text = |kind: &str, op| {
        literal(kind).then(
            argument("when", ArgumentType::String(StringKind::QuotablePhrase))
                .suggests(suggest::SOULSHALE_SCHEDULE_WHEN_QUOTED)
                .then(
                    argument("text", ArgumentType::String(StringKind::GreedyPhrase))
                        .executes(run(op)),
                ),
        )
    };
    literal("schedule")
        .executes(run(ScheduleOp::List))
        .then(
            literal("list")
                .executes(run(ScheduleOp::List))
                .then(page().executes(run(ScheduleOp::List))),
        )
        .then(
            literal("add")
                .permission_or_level("soulshale.command.schedule.add", level::OWNERS)
                .then(
                    argument("name", ArgumentType::String(StringKind::SingleWord))
                        .then(simple("restart", ScheduleOp::AddRestart))
                        .then(simple("backup", ScheduleOp::AddBackup))
                        .then(with_text("announce", ScheduleOp::AddAnnounce))
                        .then(with_text("command", ScheduleOp::AddCommand)),
                ),
        )
        .then(task(
            "remove",
            "soulshale.command.schedule.remove",
            ScheduleOp::Remove,
        ))
        .then(task(
            "run",
            "soulshale.command.schedule.run",
            ScheduleOp::Run,
        ))
        .then(task(
            "skip",
            "soulshale.command.schedule.skip",
            ScheduleOp::Skip,
        ))
        .then(task(
            "pause",
            "soulshale.command.schedule.pause",
            ScheduleOp::Pause,
        ))
        .then(task(
            "resume",
            "soulshale.command.schedule.pause",
            ScheduleOp::Resume,
        ))
}

/// `soulshale config [list [<section>] [<page>] | get <key> | set <key> <value> | reset <key> |
/// search <text>]` (#615). Keys hold dots and world keys a namespace, so the arguments are
/// greedy and parsed by the command; the suggestions complete them part by part.
fn config_node() -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let rest = |name: &str, provider: &'static str, op: SoulshaleOp| {
        argument(name, ArgumentType::String(StringKind::GreedyPhrase))
            .suggests(provider)
            .executes(run(op))
    };
    literal("config")
        .executes(run(SoulshaleOp::Config))
        .then(
            literal("list")
                .executes(run(SoulshaleOp::Config))
                .then(rest(
                    "section",
                    suggest::SOULSHALE_CONFIG_SECTION,
                    SoulshaleOp::ConfigList,
                )),
        )
        .then(literal("get").then(rest(
            "key",
            suggest::SOULSHALE_CONFIG_KEY,
            SoulshaleOp::ConfigGet,
        )))
        .then(literal("set").then(rest(
            "setting",
            suggest::SOULSHALE_CONFIG_SET,
            SoulshaleOp::ConfigSet,
        )))
        .then(literal("reset").then(rest(
            "key",
            suggest::SOULSHALE_CONFIG_KEY,
            SoulshaleOp::ConfigReset,
        )))
        .then(
            literal("search").then(
                argument("text", ArgumentType::String(StringKind::GreedyPhrase))
                    .executes(run(SoulshaleOp::ConfigSearch)),
            ),
        )
}

/// `soulshale pregen [status | start [<world>] [center <x> <z> | spawn] [radius <radius>
/// [blocks|chunks]] [shape square|circle] | start [<world>] worldborder | confirm |
/// pause [<world>] | continue [<world>] | cancel [<world>]]` (`resume` as an alias of
/// `continue`). The options of `start` come in this order, each one optional.
fn pregen_node() -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let world = || argument("world", ArgumentType::Dimension);
    let control = |name: &str, op: SoulshaleOp| {
        literal(name)
            .executes(run(op))
            .then(world().executes(run(op)))
    };
    literal("pregen")
        .executes(run(SoulshaleOp::PregenStatus))
        .then(literal("status").executes(run(SoulshaleOp::PregenStatus)))
        .then(literal("confirm").executes(run(SoulshaleOp::PregenConfirm)))
        .then(control("pause", SoulshaleOp::PregenPause))
        .then(control("continue", SoulshaleOp::PregenResume))
        .then(control("resume", SoulshaleOp::PregenResume))
        .then(control("cancel", SoulshaleOp::PregenCancel))
        .then(pregen_options(literal("start"), 0))
}

/// `soulshale trim [status | start [<world>] [inhabited <seconds>] | confirm [<world>] |
/// pause [<world>] | continue [<world>] | cancel [<world>] | undo [<world>] |
/// purge [<world>]]` (`resume` as an alias of `continue`).
fn trim_node() -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let world = || argument("world", ArgumentType::Dimension);
    let control = |name: &str, op: SoulshaleOp| {
        literal(name)
            .executes(run(op))
            .then(world().executes(run(op)))
    };
    let inhabited = || {
        literal("inhabited").then(
            argument(
                "seconds",
                ArgumentType::Integer {
                    min: Some(0),
                    max: Some(3600),
                },
            )
            .executes(run(SoulshaleOp::TrimStart)),
        )
    };
    literal("trim")
        .executes(run(SoulshaleOp::TrimStatus))
        .then(literal("status").executes(run(SoulshaleOp::TrimStatus)))
        .then(
            literal("start")
                .executes(run(SoulshaleOp::TrimStart))
                .then(inhabited())
                .then(
                    world()
                        .executes(run(SoulshaleOp::TrimStart))
                        .then(inhabited()),
                ),
        )
        .then(control("confirm", SoulshaleOp::TrimConfirm))
        .then(control("pause", SoulshaleOp::TrimPause))
        .then(control("continue", SoulshaleOp::TrimResume))
        .then(control("resume", SoulshaleOp::TrimResume))
        .then(control("cancel", SoulshaleOp::TrimCancel))
        .then(control("undo", SoulshaleOp::TrimUndo))
        .then(control("purge", SoulshaleOp::TrimPurge))
}

/// The options of `soulshale pregen start` from option `from` on (0 the world, 1 the center,
/// 2 the radius, 3 the shape) below `node`, which runs the command.
fn pregen_options(node: Builder<CommandId>, from: u8) -> Builder<CommandId> {
    let start = CommandId::Soulshale(SoulshaleOp::PregenStart);
    let mut node = node.executes(start);
    if from == 0 {
        node = node
            .then(pregen_options(
                argument("world", ArgumentType::Dimension),
                1,
            ))
            .then(literal("worldborder").executes(start));
    }
    if from <= 1 {
        node = node
            .then(literal("center").then(pregen_options(
                argument("center", ArgumentType::ColumnPos),
                2,
            )))
            .then(pregen_options(literal("spawn"), 2));
        if from == 1 {
            node = node.then(literal("worldborder").executes(start));
        }
    }
    if from <= 2 {
        let radius = || {
            argument(
                "radius",
                ArgumentType::Integer {
                    min: Some(1),
                    max: Some(30_000_000),
                },
            )
            .suggests(suggest::SOULSHALE_RADIUS)
        };
        node = node.then(
            literal("radius").then(
                pregen_options(radius(), 3)
                    .then(pregen_options(literal("blocks"), 3))
                    .then(pregen_options(literal("chunks"), 3)),
            ),
        );
    }
    if from <= 3 {
        node = node.then(
            literal("shape")
                .then(literal("square").executes(start))
                .then(literal("circle").executes(start)),
        );
    }
    node
}

/// `soulshale plugins [list | reload [<plugin>] | enable <plugin> | disable <plugin> |
/// load [<file>]]`.
fn plugins_node() -> Builder<CommandId> {
    let run = CommandId::Soulshale;
    let plugin = |op: SoulshaleOp| {
        argument("plugin", ArgumentType::String(StringKind::GreedyPhrase))
            .suggests(suggest::PLUGINS)
            .executes(run(op))
    };
    literal("plugins")
        .executes(run(SoulshaleOp::Plugins))
        .then(
            literal("list")
                .executes(run(SoulshaleOp::Plugins))
                .then(page().executes(run(SoulshaleOp::Plugins))),
        )
        .then(
            literal("reload")
                .executes(run(SoulshaleOp::PluginsReload))
                .then(plugin(SoulshaleOp::PluginsReload)),
        )
        .then(literal("enable").then(plugin(SoulshaleOp::PluginsEnable)))
        .then(literal("disable").then(plugin(SoulshaleOp::PluginsDisable)))
        .then(
            literal("load")
                .executes(run(SoulshaleOp::PluginsLoad))
                .then(
                    argument("file", ArgumentType::String(StringKind::GreedyPhrase))
                        .suggests(suggest::PLUGIN_FILES)
                        .executes(run(SoulshaleOp::PluginsLoad)),
                ),
        )
}

/// `SpectateCommand`.
pub(super) fn register_spectate(d: &mut Dispatcher<CommandId>) {
    d.register(
        literal("spectate")
            .requires(level::GAMEMASTERS)
            .executes(CommandId::Spectate)
            .then(
                argument("target", entity())
                    .executes(CommandId::Spectate)
                    .then(
                        argument(
                            "player",
                            ArgumentType::Entity {
                                single: true,
                                players_only: true,
                            },
                        )
                        .executes(CommandId::Spectate),
                    ),
            ),
    );
}

/// `StopwatchCommand`.
pub(super) fn register_stopwatch(d: &mut Dispatcher<CommandId>) {
    let op = CommandId::Stopwatch;
    let id = || argument("id", ArgumentType::Identifier);
    d.register(
        literal("stopwatch")
            .requires(level::GAMEMASTERS)
            .then(literal("create").then(id().executes(op(StopwatchOp::Create))))
            .then(
                literal("query").then(
                    id().suggests(suggest::STOPWATCHES)
                        .then(
                            argument(
                                "scale",
                                ArgumentType::Double {
                                    min: None,
                                    max: None,
                                },
                            )
                            .executes(op(StopwatchOp::Query)),
                        )
                        .executes(op(StopwatchOp::Query)),
                ),
            )
            .then(
                literal("restart").then(
                    id().suggests(suggest::STOPWATCHES)
                        .executes(op(StopwatchOp::Restart)),
                ),
            )
            .then(
                literal("remove").then(
                    id().suggests(suggest::STOPWATCHES)
                        .executes(op(StopwatchOp::Remove)),
                ),
            ),
    );
}

fn test_op(op: TestOp) -> CommandId {
    CommandId::Test(op)
}

/// `TestCommand.runWithRetryOptions`: `[<numberOfTimes> [<untilFailed> ...]]`, `more` adds
/// to `<untilFailed>`.
fn with_retries(
    node: Builder<CommandId>,
    op: TestOp,
    more: impl FnOnce(Builder<CommandId>) -> Builder<CommandId>,
) -> Builder<CommandId> {
    node.executes(test_op(op)).then(
        argument(
            "numberOfTimes",
            ArgumentType::Integer {
                min: Some(0),
                max: None,
            },
        )
        .executes(test_op(op))
        .then(more(
            argument("untilFailed", ArgumentType::Bool).executes(test_op(op)),
        )),
    )
}

/// `TestCommand.runWithRetryOptionsAndBuildInfo`: `... [<rotationSteps> [<testsPerRow>]]`.
fn with_build_info(node: Builder<CommandId>, op: TestOp) -> Builder<CommandId> {
    with_retries(node, op, |until| {
        until.then(
            // `IntegerArgumentType.integer(0, 3)` since 26.4.
            argument(
                "rotationSteps",
                ArgumentType::Integer {
                    min: Some(0),
                    max: Some(3),
                },
            )
            .executes(test_op(op))
            .then(argument("testsPerRow", int()).executes(test_op(op))),
        )
    })
}

/// `TestCommand`.
pub(super) fn register_test(d: &mut Dispatcher<CommandId>) {
    let tests = || {
        argument(
            "tests",
            ArgumentType::ResourceSelector {
                registry: "minecraft:test_instance",
            },
        )
        .suggests(suggest::TEST_INSTANCES)
    };
    let plain = |op| with_retries(literal(op_name(op)), op, |b| b);
    let run_failed = with_build_info(
        literal("runfailed").then(with_build_info(
            argument("onlyRequiredTests", ArgumentType::Bool),
            TestOp::RunFailed,
        )),
        TestOp::RunFailed,
    );
    d.register(
        literal("test")
            .requires(level::GAMEMASTERS)
            .then(literal("run").then(with_build_info(tests(), TestOp::Run)))
            .then(
                literal("runmultiple").then(
                    tests()
                        .executes(test_op(TestOp::RunMultiple))
                        .then(argument("amount", int()).executes(test_op(TestOp::RunMultiple))),
                ),
            )
            .then(plain(TestOp::RunThese))
            .then(plain(TestOp::RunClosest))
            .then(plain(TestOp::RunThat))
            .then(run_failed)
            .then(literal("verify").then(tests().executes(test_op(TestOp::Verify))))
            .then(literal("locate").then(tests().executes(test_op(TestOp::Locate))))
            .then(literal("resetclosest").executes(test_op(TestOp::ResetClosest)))
            .then(literal("resetthese").executes(test_op(TestOp::ResetThese)))
            .then(literal("resetthat").executes(test_op(TestOp::ResetThat)))
            .then(literal("clearthat").executes(test_op(TestOp::ClearThat)))
            .then(literal("clearthese").executes(test_op(TestOp::ClearThese)))
            .then(
                literal("clearall")
                    .executes(test_op(TestOp::ClearAll))
                    .then(argument("radius", int()).executes(test_op(TestOp::ClearAll))),
            )
            .then(literal("stop").executes(test_op(TestOp::Stop)))
            .then(
                literal("pos").executes(test_op(TestOp::Pos)).then(
                    argument("var", ArgumentType::String(StringKind::SingleWord))
                        .executes(test_op(TestOp::Pos)),
                ),
            )
            .then(
                literal("create").then(
                    argument("id", ArgumentType::Identifier)
                        .executes(test_op(TestOp::Create))
                        .then(
                            argument("width", int())
                                .executes(test_op(TestOp::Create))
                                .then(argument("height", int()).then(
                                    argument("depth", int()).executes(test_op(TestOp::Create)),
                                )),
                        ),
                ),
            ),
    );
}

fn op_name(op: TestOp) -> &'static str {
    match op {
        TestOp::RunThese => "runthese",
        TestOp::RunClosest => "runclosest",
        _ => "runthat",
    }
}

/// `WaypointCommand`.
pub(super) fn register_waypoint(d: &mut Dispatcher<CommandId>) {
    let op = CommandId::Waypoint;
    d.register(
        literal("waypoint")
            .requires(level::GAMEMASTERS)
            .then(literal("list").executes(op(WaypointOp::List)))
            .then(
                literal("modify").then(
                    argument("waypoint", entity())
                        .then(
                            literal("color")
                                .then(
                                    argument("color", ArgumentType::TeamColor)
                                        .executes(op(WaypointOp::Color)),
                                )
                                .then(
                                    literal("hex").then(
                                        argument("color", ArgumentType::HexColor)
                                            .executes(op(WaypointOp::ColorHex)),
                                    ),
                                )
                                .then(literal("reset").executes(op(WaypointOp::ColorReset))),
                        )
                        .then(
                            literal("style")
                                .then(literal("reset").executes(op(WaypointOp::StyleReset)))
                                .then(
                                    literal("set").then(
                                        argument("style", ArgumentType::Identifier)
                                            .executes(op(WaypointOp::StyleSet)),
                                    ),
                                ),
                        ),
                ),
            ),
    );
}

/// `JfrCommand` (registered when the JVM profiler is available, as on a dedicated server).
pub(super) fn register_jfr(d: &mut Dispatcher<CommandId>) {
    d.register(
        literal("jfr")
            .requires(level::OWNERS)
            .then(literal("start").executes(CommandId::JfrStart))
            .then(literal("stop").executes(CommandId::JfrStop)),
    );
}
