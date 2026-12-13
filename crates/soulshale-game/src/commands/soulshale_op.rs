//! The subcommands of `soulshale` and their permission nodes.

use super::{ScheduleOp, level};

/// The subcommands of Soulshale's own `soulshale` (`soul`) command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoulshaleOp {
    /// `soulshale [help [<page>]]`: the subcommands the source may use, in pages.
    Help,
    /// `soulshale version`.
    Version,
    /// `soulshale status`: version, uptime, TPS, MSPT, memory, CPU and the worlds.
    Status,
    /// Paper's `tps` (also `soulshale:tps`).
    Tps,
    /// Paper's `mspt` (also `soulshale:mspt`).
    Mspt,
    /// `soulshale profile [<seconds>]`.
    Profile,
    /// `soulshale lag [<seconds>]`: starts a lag measurement.
    Lag,
    /// `soulshale lag stop`.
    LagStop,
    /// `soulshale lag (chunks|entities|blocks|worlds|plugins) [<page>]`: a ranking of the last
    /// lag report.
    LagShow,
    /// `soulshale chunks [<world>]`.
    Chunks,
    /// `soulshale entities [<world> [<type>]]`.
    Entities,
    /// `soulshale memory`.
    Memory,
    /// `soulshale reload config`.
    ReloadConfig,
    /// `soulshale config`: the sections of `soulshale.toml` (#615).
    Config,
    /// `soulshale config list [<section>] [<page>]`.
    ConfigList,
    /// `soulshale config get <key>`.
    ConfigGet,
    /// `soulshale config set <key> <value>`.
    ConfigSet,
    /// `soulshale config reset <key>`.
    ConfigReset,
    /// `soulshale config search <text>`.
    ConfigSearch,
    /// `soulshale debug <player>`.
    Debug,
    /// `soulshale session`: the session recording (#374), only with `debug.session-recording`.
    Session,
    /// `soulshale session mark [<note>]`.
    SessionMark,
    /// `soulshale tablist <targets> set <header> <footer>`: the player list header and footer.
    TabListSet,
    /// `soulshale tablist <targets> clear`.
    TabListClear,
    /// `soulshale plugins [list]`: the plugins with their state and version.
    Plugins,
    /// `soulshale plugins reload [<plugin>]`: every hosted (Java) plugin, or one.
    PluginsReload,
    /// `soulshale plugins enable <plugin>`.
    PluginsEnable,
    /// `soulshale plugins disable <plugin>`.
    PluginsDisable,
    /// `soulshale plugins load [<file>]`: a plugin jar added while the server runs (none: the
    /// jars to choose from).
    PluginsLoad,
    /// `soulshale maintenance`: whether maintenance mode is on.
    Maintenance,
    /// `soulshale maintenance on [<reason>]`.
    MaintenanceOn,
    /// `soulshale maintenance kick [<reason>]`: on, and players without bypass are kicked.
    MaintenanceKick,
    /// `soulshale maintenance off`.
    MaintenanceOff,
    /// `soulshale restart [<seconds> [<reason>]]`: a restart after a countdown.
    Restart,
    /// `soulshale restart cancel`.
    RestartCancel,
    /// `soulshale restart update [<seconds> [<reason>]]`: a restart onto the new server
    /// program waiting next to the running one.
    RestartUpdate,
    /// `soulshale backup status`.
    BackupStatus,
    /// `soulshale backup [now] [<name>]`.
    BackupNow,
    /// `soulshale backup list`.
    BackupList,
    /// `soulshale backup restore [<backup>]`: what a restore would do, or the scheduled one.
    BackupRestore,
    /// `soulshale backup restore <backup> confirm`: restores at the next start.
    BackupRestoreConfirm,
    /// `soulshale backup restore cancel`.
    BackupRestoreCancel,
    /// `soulshale backup export <backup>`: an incremental backup as one zip archive.
    BackupExport,
    /// `soulshale backup save`: what the worlds still have to write.
    BackupSave,
    /// `soulshale schedule ...`: the scheduled tasks (#716).
    Schedule(ScheduleOp),
    /// `soulshale players [<page>]`.
    Players,
    /// `soulshale ping [<player>]`.
    Ping,
    /// `soulshale worlds`.
    Worlds,
    /// `soulshale pregen start [<world>] [center <x> <z> | spawn] [radius <radius>
    /// [blocks|chunks]] [shape square|circle]`, `... start [<world>] worldborder`: shows what
    /// it would cost and asks for `confirm`.
    PregenStart,
    /// `soulshale pregen confirm`: starts what `start` showed.
    PregenConfirm,
    /// `soulshale pregen status`.
    PregenStatus,
    /// `soulshale pregen pause [<world>]`.
    PregenPause,
    /// `soulshale pregen continue [<world>]` (also `resume`).
    PregenResume,
    /// `soulshale pregen cancel [<world>]`.
    PregenCancel,
    /// `soulshale trim start [<world>] [inhabited <seconds>]`: scans and shows the plan.
    TrimStart,
    /// `soulshale trim confirm [<world>]`.
    TrimConfirm,
    /// `soulshale trim [status]`.
    TrimStatus,
    /// `soulshale trim pause [<world>]`.
    TrimPause,
    /// `soulshale trim continue [<world>]` (also `resume`).
    TrimResume,
    /// `soulshale trim cancel [<world>]`.
    TrimCancel,
    /// `soulshale trim undo [<world>]`.
    TrimUndo,
    /// `soulshale trim purge [<world>]`.
    TrimPurge,
    /// `soulshale dump`: a zip for bug reports.
    Dump,
    /// `soulshale tunnel [status]`: the tunnel to the relay (#673).
    Tunnel,
    /// `soulshale tunnel on`.
    TunnelOn,
    /// `soulshale tunnel off`.
    TunnelOff,
    /// `soulshale tunnel name [<name>]`: an own tunnel name, or the default one.
    TunnelName,
    /// `soulshale fork <world> [<name>]`: copies a world into a new fork (#717).
    Fork,
    /// `soulshale fork <world> [<name>] creative`: a fork whose visitors play in creative.
    ForkCreative,
    /// `soulshale fork [list]`: the forks.
    ForkList,
    /// `soulshale fork tp <name>`: the sender to the fork's spawn.
    ForkTp,
    /// `soulshale fork reset <name>`: asks for `confirm`.
    ForkReset,
    /// `soulshale fork reset <name> confirm`: copies the source again.
    ForkResetConfirm,
    /// `soulshale fork delete <name>`: asks for `confirm`.
    ForkDelete,
    /// `soulshale fork delete <name> confirm`.
    ForkDeleteConfirm,
    /// `soulshale voice [status]`: the built-in voice chat and its players.
    Voice,
}

impl SoulshaleOp {
    /// Whether running it may change a world, a player or the simulation's settings in a way a
    /// session replay on Vanilla cannot follow (the session recording marks it). Not:
    /// information, measurements, client displays, maintenance and restarts (their kicks are
    /// recorded leaves), backups (only saves, a restore comes at the next start), schedules
    /// (their tasks count when they run). Exhaustive: every new subcommand must be classified
    /// here.
    #[must_use]
    pub const fn changes_replay(self) -> bool {
        match self {
            Self::ReloadConfig
            | Self::ConfigSet
            | Self::ConfigReset
            | Self::PluginsReload
            | Self::PluginsEnable
            | Self::PluginsDisable
            | Self::PluginsLoad
            | Self::PregenConfirm
            | Self::PregenResume
            | Self::TrimConfirm
            | Self::TrimResume
            | Self::TrimUndo
            | Self::TrimPurge
            | Self::Fork
            | Self::ForkCreative
            | Self::ForkTp
            | Self::ForkResetConfirm
            | Self::ForkDeleteConfirm => true,
            Self::Help
            | Self::Version
            | Self::Status
            | Self::Tps
            | Self::Mspt
            | Self::Profile
            | Self::Lag
            | Self::LagStop
            | Self::LagShow
            | Self::Chunks
            | Self::Entities
            | Self::Memory
            | Self::Config
            | Self::ConfigList
            | Self::ConfigGet
            | Self::ConfigSearch
            | Self::Debug
            | Self::Session
            | Self::SessionMark
            | Self::TabListSet
            | Self::TabListClear
            | Self::Plugins
            | Self::Maintenance
            | Self::MaintenanceOn
            | Self::MaintenanceKick
            | Self::MaintenanceOff
            | Self::Restart
            | Self::RestartCancel
            | Self::RestartUpdate
            | Self::BackupStatus
            | Self::BackupNow
            | Self::BackupList
            | Self::BackupRestore
            | Self::BackupRestoreConfirm
            | Self::BackupRestoreCancel
            | Self::BackupExport
            | Self::BackupSave
            | Self::Schedule(_)
            | Self::Players
            | Self::Ping
            | Self::Worlds
            | Self::PregenStart
            | Self::PregenStatus
            | Self::PregenPause
            | Self::PregenCancel
            | Self::TrimStart
            | Self::TrimStatus
            | Self::TrimPause
            | Self::TrimCancel
            | Self::Dump
            | Self::Tunnel
            | Self::TunnelOn
            | Self::TunnelOff
            | Self::TunnelName
            | Self::ForkList
            | Self::ForkReset
            | Self::ForkDelete
            | Self::Voice => false,
        }
    }

    /// Permission node of `soulshale ping <player>` (another player's ping), with its default
    /// level.
    pub const PING_OTHERS: (&'static str, u8) =
        ("soulshale.command.ping.others", level::GAMEMASTERS);
    /// Permission node of Paper's `tps`, with its default level.
    pub const TPS: (&'static str, u8) = ("soulshale.command.tps", level::GAMEMASTERS);
    /// Permission node of Paper's `mspt`, with its default level.
    pub const MSPT: (&'static str, u8) = ("soulshale.command.mspt", level::GAMEMASTERS);
    /// Permission node of joining while maintenance mode is on, with its default level.
    pub const MAINTENANCE_BYPASS: (&'static str, u8) =
        ("soulshale.command.maintenance.bypass", level::ADMINS);

    /// The subcommands with their permission nodes and default permission levels, in help
    /// order.
    pub const SUBCOMMANDS: [(SoulshaleOp, &'static str, &'static str, u8); 26] = [
        (
            SoulshaleOp::Version,
            "version",
            "soulshale.command.version",
            level::ALL,
        ),
        (
            SoulshaleOp::Status,
            "status",
            "soulshale.command.status",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Memory,
            "memory",
            "soulshale.command.memory",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Chunks,
            "chunks",
            "soulshale.command.chunks",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Entities,
            "entities",
            "soulshale.command.entities",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Profile,
            "profile",
            "soulshale.command.profile",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Lag,
            "lag",
            "soulshale.command.lag",
            level::ADMINS,
        ),
        (
            SoulshaleOp::ReloadConfig,
            "reload",
            "soulshale.command.reload",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Config,
            "config",
            "soulshale.command.config",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Debug,
            "debug",
            "soulshale.command.debug",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Session,
            "session",
            "soulshale.command.session",
            level::GAMEMASTERS,
        ),
        (
            SoulshaleOp::TabListSet,
            "tablist",
            "soulshale.command.tablist",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Plugins,
            "plugins",
            "soulshale.command.plugins",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Players,
            "players",
            "soulshale.command.players",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Ping,
            "ping",
            "soulshale.command.ping",
            level::ALL,
        ),
        (
            SoulshaleOp::Worlds,
            "worlds",
            "soulshale.command.worlds",
            level::ADMINS,
        ),
        (
            SoulshaleOp::Maintenance,
            "maintenance",
            "soulshale.command.maintenance",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Restart,
            "restart",
            "soulshale.command.restart",
            level::OWNERS,
        ),
        (
            SoulshaleOp::BackupStatus,
            "backup",
            "soulshale.command.backup",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Schedule(ScheduleOp::List),
            "schedule",
            "soulshale.command.schedule",
            level::OWNERS,
        ),
        (
            SoulshaleOp::PregenStatus,
            "pregen",
            "soulshale.command.pregen",
            level::OWNERS,
        ),
        (
            SoulshaleOp::TrimStatus,
            "trim",
            "soulshale.command.trim",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Dump,
            "dump",
            "soulshale.command.dump",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Tunnel,
            "tunnel",
            "soulshale.command.tunnel",
            level::OWNERS,
        ),
        (
            SoulshaleOp::ForkList,
            "fork",
            "soulshale.command.fork",
            level::OWNERS,
        ),
        (
            SoulshaleOp::Voice,
            "voice",
            "soulshale.command.voice",
            level::ADMINS,
        ),
    ];
}
