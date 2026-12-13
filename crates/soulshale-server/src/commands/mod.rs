//! Commands: their execution lives in `soulshale-command-exec` and is re-exported here; the
//! `/soulshale` subcommands that drive the server itself (administration, backups, forks,
//! restarts, schedules, pregeneration, trimming, plugins, the tunnel) live here, behind the
//! server's command frame.

pub use soulshale_command_exec::*;

mod admin_cmd;
pub(crate) mod backup_cmd;
pub(crate) mod config_cmd;
pub(crate) mod fork_cmd;
mod lag_cmd;
mod operator;
pub(crate) mod plugin_manager;
pub(crate) mod plugin_run;
pub(crate) mod plugins_cmd;
mod pregen_cmd;
mod restart_cmd;
pub(crate) mod schedule_cmd;
pub(crate) mod soulshale_cmd;
mod soulshale_debug;
mod trim_cmd;
mod tunnel_cmd;
mod voice_cmd;

pub(crate) use lag_cmd::lag_finished;
pub(crate) use operator::handle as handle_admin;
pub(crate) use soulshale_cmd::profile_finished;
