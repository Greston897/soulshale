//! `soulshale.commands` for plugins: console commands and command trees of players.

use soulshale_abi::commands::{CommandResult, Sender, ServerCommand, sender};
use soulshale_abi::{Str, Uuid, WorldHandle};
use soulshale_plugin_host::api::{Caller, CommandsGlobal, CommandsWrite, Error, Result};

use super::{LevelView, PluginWorld, Services};
use crate::commands::plugin_run::{self, Refused};

impl CommandsGlobal for Services {
    fn run_console(&self, caller: &Caller<'_>, line: &str) -> Result<()> {
        let frame = self.live_frame()?;
        let handle = frame.handle.get().ok_or_else(Error::wrong_phase)?;
        log::debug!("[{}] runs the console command: {line}", caller.id());
        handle.console(line.to_owned());
        Ok(())
    }

    fn update(&self, _caller: &Caller<'_>, player: Uuid) -> Result<()> {
        let global = self.global.upgrade().ok_or_else(Error::wrong_phase)?;
        let player = player.to_u128();
        if global
            .roster
            .players
            .connection(crate::player_list::Uuid(player))
            .is_none()
        {
            return Err(Error::not_found("the player is offline"));
        }
        crate::commands::permissions_changed(&global.parts(), &*self.live_frame()?, player);
        Ok(())
    }

    fn grant(
        &self,
        caller: &Caller<'_>,
        player: Uuid,
        node: &str,
        value: bool,
        ticks: u32,
    ) -> Result<u64> {
        let global = self.global.upgrade().ok_or_else(Error::wrong_phase)?;
        let frame = self.live_frame()?;
        super::permission_grants::grant(&global, &frame, caller.id(), player, node, value, ticks)
    }

    fn revoke(&self, caller: &Caller<'_>, grant: u64) -> Result<()> {
        let global = self.global.upgrade().ok_or_else(Error::wrong_phase)?;
        let frame = self.live_frame()?;
        super::permission_grants::revoke(&global, &frame, caller.id(), grant)
    }

    fn server_commands(
        &self,
        _caller: &Caller<'_>,
        out: &mut dyn FnMut(&ServerCommand),
    ) -> Result<()> {
        let global = self.global.upgrade().ok_or_else(Error::wrong_phase)?;
        let commands = global.systems.commands();
        let root = commands
            .node(crate::commands::CommandDispatcher::ROOT)
            .ok_or_else(Error::wrong_phase)?;
        for node in root.children.iter().filter_map(|id| commands.node(*id)) {
            out(&ServerCommand {
                size: soulshale_abi::size_of::<ServerCommand>(),
                name: Str::new(node.name()),
                permission: Str::new(node.requirement.permission.unwrap_or("")),
                level: u32::from(node.requirement.level),
                alias: u32::from(node.redirect.is_some()),
            });
        }
        Ok(())
    }
}

impl CommandsWrite for PluginWorld<'_> {
    fn run(&mut self, _world: WorldHandle, from: &Sender, line: &str) -> Result<CommandResult> {
        if (from.size as usize) < size_of::<Sender>() {
            return Err(Error::invalid("the sender record is too short"));
        }
        let who = match from.kind {
            sender::CONSOLE => plugin_run::Sender::Console,
            sender::PLAYER => plugin_run::Sender::Player(from.entity.to_u128()),
            sender::ENTITY => plugin_run::Sender::Entity(from.entity.to_u128()),
            sender::COMMAND_BLOCK => plugin_run::Sender::Block(soulshale_base::Vec3::new(
                from.pos.x, from.pos.y, from.pos.z,
            )),
            _ => return Err(Error::invalid("unknown sender kind")),
        };
        match plugin_run::run(self.0, self.1, who, line) {
            Ok(o) => Ok(CommandResult {
                known: u32::from(o.known),
                parsed: u32::from(o.parsed),
                successes: o.successes,
                result: o.result,
            }),
            Err(Refused::NoSender) => Err(Error::not_found("the sender is not in the world")),
            Err(Refused::TooDeep) => Err(Error::new(
                soulshale_abi::status::ERROR,
                "commands run from commands nest too deep",
            )),
        }
    }
}

/// Read-only views run no commands (`WRONG_OWNER`).
impl CommandsWrite for LevelView<'_> {}
