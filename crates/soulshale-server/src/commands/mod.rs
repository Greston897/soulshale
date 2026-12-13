//! Commands of players and the console: parsing through the command tree with the source's
//! permission (SEC-11), signed message arguments, execution with Vanilla's feedback, tab
//! completion and the command tree packet. Permissions are checked centrally here: the tree
//! only offers and parses nodes the source may use, and every command node carries its
//! required level (SEC-12).

mod admin_cmd;
mod advancement_cmd;
mod backup_cmd;
mod bans;
mod blocked;
mod blocks_cmd;
mod border_cmd;
mod bossbar_cmd;
mod chat_cmd;
mod compute_cmd;
mod config_cmd;
mod data;
mod data_cmd;
mod dispatch;
mod engine;
mod entities_cmd;
pub(crate) mod exec;
mod execute;
mod fork_cmd;
pub(crate) mod functions;
pub(crate) mod gametest;
pub(crate) mod items;
mod lag_cmd;
mod locate;
pub(crate) mod loot_cmd;
pub(crate) mod nbt_ops;
mod operator;
mod pack_cmd;
mod particle;
mod player_data;
pub(crate) mod plugin_manager;
pub(crate) mod plugin_run;
pub(crate) mod plugins_cmd;
mod pregen_cmd;
mod restart_cmd;
mod schedule;
mod schedule_cmd;
mod scores;
mod select;
mod slot_source;
mod suggest;
pub(crate) use suggest::answer_suggestions;
mod soulshale_cmd;
mod soulshale_debug;
mod soulshale_help;
pub(crate) mod sound;
mod source;
mod survival;
pub(crate) mod system_cmd;
pub(crate) mod teams;
mod text;
mod tracker;
mod trim_cmd;
mod tunnel_cmd;
mod voice_cmd;
pub(crate) mod world_cmd;

use std::collections::HashMap;
use std::sync::Arc;

use soulshale_command::error::CommandError;
use soulshale_game::commands::CommandId;
use soulshale_game::entities::Entities;
use soulshale_game::player::chat::{ChainError, ChatMessage, MessageBody};
use soulshale_game::player::{PacketSink, SignedCommand};
use soulshale_protocol::packets::play::clientbound::{Commands, SystemChat};
use soulshale_protocol::text::{Arg, ClickEvent, Color, Component, NamedColor};
use soulshale_world::entity::EntityId;

pub(crate) use advancement_cmd::perform_on as perform_advancement;
pub(crate) use bans::ban_reason;
pub(crate) use blocked::{BLOCKED_LEVEL, blocked_by};
pub(crate) use blocks_cmd::{fill_biome_box, resend_biomes};
pub(crate) use data::{apply_entity_nbt, entity_nbt};
pub(crate) use data_cmd::merge_compound;
pub(crate) use entities_cmd::{dismount, hurt_any, kill_any, mount, mount_refusal};
pub(crate) use exec::permission_event;
pub(crate) use execute::summon_for;
pub(crate) use lag_cmd::lag_finished;
pub(crate) use locate::{plugin_locate, plugin_locate_biome};
pub(crate) use operator::handle as handle_admin;
pub(crate) use particle::particle;
pub(crate) use player_data::add_experience;
pub(crate) use select::{find_uuid, local as local_target};
pub(crate) use soulshale_cmd::profile_finished;
pub(crate) use sound::{send_post_effects, sound_source};
pub(crate) use source::RconOutput;
pub(crate) use source::{CommandSource, RconReply, SourceKind};
pub(crate) use survival::{Weather, clock_changed, on_game_rule_changed, set_weather};
pub(crate) use world_cmd::sprint_finished;

use crate::global::Global;
use crate::world::{ServerWorld, WorldId};

/// The command tree of the server: built once, shared by all worlds.
pub(crate) type CommandDispatcher = soulshale_command::Dispatcher<CommandId>;

/// Builds the dispatcher with the configured limits, commands and `commands.blocked`.
pub(crate) fn build_dispatcher(
    limits: soulshale_command::limits::Limits,
    config: &soulshale_config::Config,
) -> CommandDispatcher {
    let mut dispatcher = CommandDispatcher::new();
    dispatcher.set_limits(limits);
    let server = &config.server;
    let options = soulshale_game::commands::ServerCommands {
        bukkit: server.commands.bukkit_commands,
        session: server.debug.session_recording,
        replay: !server.debug.replay_library.is_empty(),
    };
    soulshale_game::commands::register_server(&mut dispatcher, options);
    blocked::block(&mut dispatcher, &server.commands.blocked);
    dispatcher
}

/// What a command execution may touch: the world it runs on and the server.
pub(crate) struct Env<'a> {
    pub(crate) level: &'a mut soulshale_game::level::Level,
    pub(crate) global: &'a Global,
    /// The server's handle and operator tools.
    pub(crate) frame: &'a std::sync::Arc<crate::frame::Frame>,
    /// The world of `level`.
    pub(crate) world: WorldId,
    /// The levels of the other worlds, when the execution has them at hand.
    pub(crate) others: OtherLevels<'a>,
}

/// The levels of the other worlds by world index, with `None` at the own world's index: what
/// a world's tick sees of the others when the dimensions tick one after another (Vanilla's
/// order). Empty when they are not at hand (parallel dimensions, work between the ticks):
/// what leaves the world then runs there later.
pub(crate) type OtherLevels<'a> = Vec<Option<&'a mut soulshale_game::level::Level>>;

impl<'a> Env<'a> {
    /// Whether `world` is this execution's world or one at hand.
    pub(crate) fn has(&self, world: WorldId) -> bool {
        world == self.world || self.others.get(world.index()).is_some_and(Option::is_some)
    }

    /// The level of `world`, when it is this one or at hand.
    pub(crate) fn level_of(&mut self, world: WorldId) -> Option<&mut soulshale_game::level::Level> {
        if world == self.world {
            return Some(&mut *self.level);
        }
        self.others.get_mut(world.index())?.as_deref_mut()
    }

    /// A target's level and entity, when its world is this one or at hand (`clear`, `give` and
    /// the other player commands reach every dimension at once, like Vanilla).
    pub(crate) fn target_level(
        &mut self,
        target: &select::Target,
    ) -> Option<(
        &mut soulshale_game::level::Level,
        soulshale_world::entity::EntityId,
    )> {
        if let Some(id) = target.entity {
            return Some((&mut *self.level, id));
        }
        let level = self.others.get_mut(target.world.index())?.as_deref_mut()?;
        let id = select::find_uuid(&level.entities, target.uuid)?;
        Some((level, id))
    }

    /// Runs `f` on `target` as seen from its own world: there with its `entity` set when that
    /// is another world at hand, else here.
    pub(crate) fn at_target<R>(
        &mut self,
        target: &select::Target,
        f: impl FnOnce(&mut Env<'a>, &select::Target) -> R,
    ) -> R {
        if target.entity.is_none()
            && target.world != self.world
            && let Some(id) = self
                .level_ref(target.world)
                .and_then(|level| select::find_uuid(&level.entities, target.uuid))
        {
            let mut local = target.clone();
            local.entity = Some(id);
            return self.at(target.world, |env| f(env, &local));
        }
        f(self, target)
    }

    /// [`Self::level_of`] for reading.
    pub(crate) fn level_ref(&self, world: WorldId) -> Option<&soulshale_game::level::Level> {
        if world == self.world {
            return Some(&*self.level);
        }
        self.others.get(world.index())?.as_deref()
    }

    /// The other levels at hand with their worlds.
    pub(crate) fn other_levels(
        &self,
    ) -> impl Iterator<Item = (WorldId, &soulshale_game::level::Level)> {
        self.others.iter().enumerate().filter_map(|(index, level)| {
            Some((WorldId(u16::try_from(index).ok()?), &**level.as_ref()?))
        })
    }

    /// Runs `f` as an execution on `world` with this world among its others (a source that
    /// left its world, `execute in`), or here when `world` is not at hand.
    #[allow(
        clippy::mut_mut,
        reason = "swaps which world the borrowed level points to, not the levels themselves"
    )]
    pub(crate) fn at<R>(&mut self, world: WorldId, f: impl FnOnce(&mut Env<'a>) -> R) -> R {
        let home = self.world;
        let other = if world != home && home.index() < self.others.len() {
            self.others.get_mut(world.index()).and_then(Option::take)
        } else {
            None
        };
        let Some(other) = other else {
            return f(self);
        };
        let own = std::mem::replace(&mut self.level, other);
        if let Some(slot) = self.others.get_mut(home.index()) {
            *slot = Some(own);
        }
        self.world = world;
        let result = f(self);
        if let Some(own) = self.others.get_mut(home.index()).and_then(Option::take) {
            let other = std::mem::replace(&mut self.level, own);
            if let Some(slot) = self.others.get_mut(world.index()) {
                *slot = Some(other);
            }
            self.world = home;
        }
        result
    }
}

/// The other worlds' levels lent to a world's command blocks while a phase of its tick runs:
/// the blocks run inside the level, which cannot carry the borrows itself.
///
/// The slot holds the levels only inside [`LentLevels::with`], and a command reads them only
/// under the lock, which the lender takes again before it has the levels back.
#[derive(Default)]
pub(crate) struct LentLevels(std::sync::Mutex<Vec<Option<LevelPtr>>>);

struct LevelPtr(std::ptr::NonNull<soulshale_game::level::Level>);

// SAFETY: a `LevelPtr` stands for a `&mut Level` (see `LentLevels::with`), which is `Send`.
unsafe impl Send for LevelPtr {}

impl LentLevels {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Option<LevelPtr>>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lends `levels` (as [`OtherLevels`]) to the command blocks that run inside `f`.
    pub(crate) fn with<'a, R>(
        &self,
        levels: impl Iterator<Item = Option<&'a mut soulshale_game::level::Level>>,
        f: impl FnOnce() -> R,
    ) -> R {
        struct TakeBack<'s>(&'s LentLevels);
        impl Drop for TakeBack<'_> {
            fn drop(&mut self) {
                // Waits for a command that still runs on the levels.
                self.0.lock().clear();
            }
        }
        let take_back = TakeBack(self);
        {
            let mut slot = self.lock();
            slot.clear();
            slot.extend(levels.map(|l| l.map(|l| LevelPtr(std::ptr::NonNull::from(l)))));
        }
        let result = f();
        drop(take_back);
        result
    }

    /// The slot for one command, or nothing while another command has it (a command block
    /// run from inside a command sees no other worlds).
    fn hold(&self) -> Option<std::sync::MutexGuard<'_, Vec<Option<LevelPtr>>>> {
        match self.0.try_lock() {
            Ok(slot) => Some(slot),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }
}

/// Loads the functions and advancements of the selected data packs once the server exists
/// (`ServerFunctionLibrary.reload`, `ServerAdvancementManager`).
pub(crate) fn load_game_systems(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    packs: &[soulshale_datapack::OpenedPack],
) {
    // Read when the first player logs in, or when a function names one: `advancement`
    // arguments parse against the packs' advancements (a reloadable registry, loaded before
    // the functions).
    global
        .systems
        .game
        .set_advancement_roots(packs.iter().flat_map(|p| p.layers.clone()).collect());
    global
        .systems
        .game
        .set_functions(functions::load(global, frame, packs, None, None, None));
    global.systems.game.load(&global.world.level.data, &|key| {
        global.world.level.legacy(key)
    });
}

/// The advancements of the packs (`ServerAdvancementManager.apply`).
pub(crate) fn load_advancements(
    packs: &[soulshale_datapack::OpenedPack],
    plugin: &std::collections::BTreeMap<String, String>,
) -> soulshale_game::advancements::Advancements {
    let roots: Vec<std::path::PathBuf> = packs.iter().flat_map(|p| p.layers.clone()).collect();
    load_advancements_from(&roots, plugin)
}

/// The advancements of the pack directories `roots`, in load order, and those of plugins
/// (`plugin`, id → JSON; a pack's file of the same id wins).
pub(crate) fn load_advancements_from(
    roots: &[std::path::PathBuf],
    plugin: &std::collections::BTreeMap<String, String>,
) -> soulshale_game::advancements::Advancements {
    let mut files = functions::list(roots, "advancement", ".json")
        .into_iter()
        .filter_map(
            |(id, file)| match soulshale_platform::fs::read_to_string(&file) {
                Ok(text) => Some((id, text)),
                Err(e) => {
                    log::error!("Couldn't read advancement {id}: {e}");
                    None
                }
            },
        )
        .collect::<std::collections::BTreeMap<_, _>>();
    for (id, json) in plugin {
        files.entry(id.clone()).or_insert_with(|| json.clone());
    }
    soulshale_game::advancements::Advancements::load(&files)
}

/// `ServerFunctionManager.tick` on the overworld.
pub(crate) fn tick_functions<'a>(
    level: &'a mut soulshale_game::level::Level,
    global: &'a Global,
    frame: &'a std::sync::Arc<crate::frame::Frame>,
    world: WorldId,
    others: OtherLevels<'a>,
) {
    let mut env = Env {
        frame: frame,
        level,
        global,
        world,
        others,
    };
    functions::tick(&mut env);
}

/// The scheduled functions due now (`TimerQueue.tick` in the overworld's `tickTime`).
pub(crate) fn tick_scheduled<'a>(
    level: &'a mut soulshale_game::level::Level,
    global: &'a Global,
    frame: &'a std::sync::Arc<crate::frame::Frame>,
    world: WorldId,
    others: OtherLevels<'a>,
) {
    let mut env = Env {
        frame: frame,
        level,
        global,
        world,
        others,
    };
    schedule::tick(&mut env);
}

/// Runs a parsed line for a source in a new execution (`Commands.executeCommandInContext`).
fn run_line(env: &mut Env<'_>, line: engine::Line, source: CommandSource) {
    let mut engine = functions::new_engine(env.global);
    engine.queue_command(line, source, engine::Callback::Empty);
    engine.run(env);
    // `ServerScoreboard.onScoreChanged` and its kin send at once: the changes go out before
    // what the tick does next.
    crate::scoreboard::flush(env.global);
}

/// Installs the structure search of exploration maps with the current registry tags.
pub(crate) fn install_map_explorer(global: &Global) {
    soulshale_game::map::install_explorer(Box::new(locate::MapExplorer {
        tags: global.systems.game.tags(),
    }));
}

/// The local time zone's offset from UTC at the Unix time `secs` (the system's time zone, as
/// `localtime_r` sees it), for the command block output stamps; 0 outside jiff's range.
#[cfg(unix)]
pub(crate) fn local_offset(secs: i64) -> i64 {
    jiff::Timestamp::from_second(secs).map_or(0, |time| {
        i64::from(jiff::tz::TimeZone::system().to_offset(time).seconds())
    })
}

/// Installs the local time zone of the command block output stamps.
pub(crate) fn install_local_time() {
    #[cfg(unix)]
    soulshale_game::block::technical::command_block::install_local_offset(local_offset);
}

/// Where a written book to resolve is.
#[derive(Clone, Copy, Debug)]
pub(crate) enum BookAt {
    /// In a hand of the player; it opens afterwards (`openItemGui`).
    Hand(soulshale_protocol::packets::play::serverbound::Hand),
    /// On the lectern at the position (`LecternBlockEntity.resolveBook`).
    Lectern(soulshale_base::BlockPos),
    /// On the lectern at the position, loaded from its block entity data: resolved by the
    /// lectern itself (`Lectern` at its centre, game master permissions, no entity).
    PlacedLectern(soulshale_base::BlockPos),
}

/// `WrittenBookContent.resolveForItem` of a stack outside the world (`Player.openBook`), with
/// the player's command source.
pub(crate) fn resolve_book_stack(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    id: EntityId,
    world: WorldId,
    stack: &mut soulshale_game::item::ItemStack,
) {
    if !soulshale_game::book::needs_resolving(stack) {
        return;
    }
    let Some(source) = player_source(&level.entities, global, frame, id, world) else {
        return;
    };
    let env = Env {
        frame: frame,
        level,
        global,
        world,
        others: Vec::new(),
    };
    soulshale_game::book::resolve_for_item(stack, &mut |c| {
        text::resolve(&env, &source, c, None).ok()
    });
}

/// `WrittenBookContent.resolveForItem` with the player's command source.
pub(crate) fn resolve_book(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    id: EntityId,
    world: WorldId,
    at: BookAt,
) {
    use soulshale_protocol::packets::play::serverbound::Hand;
    let source = match at {
        BookAt::PlacedLectern(pos) => {
            let Some(arc) = global.arc() else {
                return;
            };
            let name = soulshale_protocol::text::Component::text("Lectern");
            CommandSource::new(
                arc,
                std::sync::Arc::clone(frame),
                SourceKind::CommandBlock(Arc::new(source::BlockOutput::new(false, name))),
                2,
                world,
                soulshale_base::Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 0.5,
                    f64::from(pos.z) + 0.5,
                ),
                (0.0, 0.0),
                None,
            )
        }
        _ => match player_source(&level.entities, global, frame, id, world) {
            Some(source) => source,
            None => return,
        },
    };
    let slot = |level: &soulshale_game::level::Level, hand: Hand| match hand {
        Hand::MainHand => level
            .entities
            .player(id)
            .map_or(0, |p| p.inventory.selected),
        Hand::OffHand => soulshale_game::inventory::OFFHAND,
    };
    let mut stack = match at {
        BookAt::Hand(hand) => {
            let i = slot(level, hand);
            match level.entities.player(id) {
                Some(p) => p.inventory.get(i).clone(),
                None => return,
            }
        }
        BookAt::Lectern(pos) | BookAt::PlacedLectern(pos) => match level.block_entity(pos) {
            Some(soulshale_game::level::BlockEntity::Lectern(l)) => l.book.clone(),
            _ => return,
        },
    };
    // `commands.book-resolution-for-everyone` off: only for the books game masters open or
    // place.
    let may_resolve = global.roster.chat.book_resolution_for_everyone
        || permission_level(global, level.entities.store.get(id).map_or(0, |e| e.uuid())) >= 2;
    if may_resolve && soulshale_game::book::needs_resolving(&stack) {
        let env = Env {
            frame: frame,
            level: &mut *level,
            global,
            world,
            others: Vec::new(),
        };
        soulshale_game::book::resolve_for_item(&mut stack, &mut |c| {
            text::resolve(&env, &source, c, None).ok()
        });
        match at {
            BookAt::Hand(hand) => {
                let i = slot(level, hand);
                if let Some(p) = level.entities.player_mut(id) {
                    p.inventory.set(i, stack);
                }
            }
            BookAt::Lectern(pos) | BookAt::PlacedLectern(pos) => {
                if let Some(soulshale_game::level::BlockEntity::Lectern(l)) =
                    level.block_entity_mut(pos)
                {
                    l.book = stack;
                }
                level.block_entity_changed(pos);
            }
        }
    }
    if let BookAt::Hand(hand) = at
        && let Some(p) = level.entities.player_mut(id)
    {
        // `containerMenu.broadcastChanges()` first: the client opens the resolved book.
        let sink = Arc::clone(&p.connection.sink);
        if p.inventory.container.is_none() {
            p.inventory.broadcast_changes(sink.as_ref());
        }
        sink.send(&soulshale_protocol::packets::play::clientbound::OpenBook { hand });
    }
}

/// The permission level of a player: its operator level or 0.
pub(crate) fn permission_level(global: &Global, uuid: u128) -> u8 {
    global.roster.access.op_level(uuid).unwrap_or(0)
}

/// The source of a player of this world.
pub(crate) fn player_source(
    entities: &Entities,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    id: EntityId,
    world: WorldId,
) -> Option<CommandSource> {
    let entity = entities.store.get(id)?;
    let player = entities.player(id)?;
    let uuid = entity.uuid();
    let name = player.profile.name.clone();
    let target = select::local(entities, world, id)?;
    Some(CommandSource::new(
        global.arc()?,
        std::sync::Arc::clone(frame),
        SourceKind::Player {
            uuid,
            name,
            sink: Arc::clone(&player.connection.sink),
        },
        permission_level(global, uuid),
        world,
        entity.pos(),
        (entity.rot().y_rot, entity.rot().x_rot),
        Some(target.source_entity(global)),
    ))
}

/// The tree packet for a source (`Commands.sendCommands`).
pub(crate) fn tree_packet(global: &Global, source: &CommandSource) -> Commands {
    Commands(global.systems.commands().to_tree(source))
}

/// Sends a joining player its permission level and command tree.
pub(crate) fn send_permissions(
    global: &Global,
    sink: &dyn PacketSink,
    entity_id: i32,
    source: &CommandSource,
) {
    sink.send(&permission_event(entity_id, source.level));
    sink.send(&tree_packet(global, source));
}

/// `sendPlayerPermissionLevel` of a player on its way into `world`, before it is in the
/// world's entities (`ServerPlayer.teleport` sends it before the player moves).
#[allow(
    clippy::too_many_arguments,
    reason = "the player's parts while it travels"
)]
pub(crate) fn send_traveller_permissions(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    sink: &Arc<dyn soulshale_game::player::PacketSink>,
    entity_id: i32,
    uuid: u128,
    name: String,
    world: WorldId,
    pos: soulshale_base::Vec3,
    rot: (f32, f32),
) {
    let Some(global_arc) = global.arc() else {
        return;
    };
    let source = CommandSource::new(
        global_arc,
        std::sync::Arc::clone(frame),
        SourceKind::Player {
            uuid,
            name,
            sink: Arc::clone(sink),
        },
        permission_level(global, uuid),
        world,
        pos,
        rot,
        None,
    );
    send_permissions(global, sink.as_ref(), entity_id, &source);
}

/// `PlayerList.sendPlayerPermissionLevel` after `op`/`deop`: on the player's world.
pub(crate) fn permissions_changed(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    uuid: u128,
) {
    let Some(entry) = global
        .roster
        .players
        .snapshot()
        .into_iter()
        .find(|p| p.uuid.0 == uuid)
    else {
        return;
    };
    sync_rate_exempt(global, uuid, entry.details.as_deref());
    let world = entry.world;
    let Some(global_arc) = global.arc() else {
        return;
    };
    frame.run_in_world(world, move |w: &mut ServerWorld| {
        let frame = Arc::clone(w.frame());
        let entities = w.entities();
        let Some(id) = exec::find_player(entities, uuid) else {
            return;
        };
        let (Some(source), Some(entity)) = (
            player_source(entities, &global_arc, &frame, id, w.id()),
            entities.store.get(id),
        ) else {
            return;
        };
        if let SourceKind::Player { sink, .. } = &source.kind {
            send_permissions(&global_arc, sink.as_ref(), entity.network_id().0, &source);
        }
    });
}

/// Tells the player's connection whether it is exempt from the chat and command volume
/// limits: like Vanilla's spam throttle (`detectRateSpam`), operators are.
pub(crate) fn sync_rate_exempt(
    global: &Global,
    uuid: u128,
    details: Option<&soulshale_net::ClientDetails>,
) {
    if let Some(details) = details {
        details.set_rate_exempt(global.roster.access.op_level(uuid).is_some());
    }
}

/// Vanilla's two error lines: the message and, for syntax errors, the context with a click
/// that suggests the command again (`Commands.performCommand`). With
/// `commands.joined-parse-error` both go out as one message.
fn send_error(source: &CommandSource, global: &Global, error: &CommandError, command: &str) {
    send_vanilla_error(source, global, error, command);
    soulshale_help::send_usage_hint(source, global, command);
}

fn send_vanilla_error(
    source: &CommandSource,
    global: &Global,
    error: &CommandError,
    command: &str,
) {
    let Some(context) = error.context() else {
        source.send_failure(global, error_message(error));
        return;
    };
    let mut line = Component::empty()
        .color(Color::Named(NamedColor::Gray))
        .click(ClickEvent::SuggestCommand(format!("/{command}")));
    if context.ellipsis {
        line = line.append(Component::text("..."));
    }
    // `MutableComponent.append(String)` leaves out an empty text.
    if !context.before.is_empty() {
        line = line.append(Component::text(context.before));
    }
    if !context.after.is_empty() {
        line = line.append(
            Component::text(context.after)
                .color(Color::Named(NamedColor::Red))
                .underlined(true),
        );
    }
    line = line.append(
        Component::translatable("command.context.here", vec![])
            .color(Color::Named(NamedColor::Red))
            .italic(true),
    );
    if global.roster.chat.joined_parse_error {
        let joined = Component::empty()
            .color(Color::Named(NamedColor::Red))
            .append(error_message(error))
            .append(Component::text("\n"))
            .append(line);
        source.send_failure(global, joined);
    } else {
        source.send_failure(global, error_message(error));
        source.send_failure(global, line);
    }
}

/// A command line that did not parse: Bukkit's `UnknownCommandEvent` first when no command of
/// the tree matched (`unknown`, asked only while a plugin listens), whose message replaces
/// Vanilla's error lines.
fn command_failed(
    source: &CommandSource,
    global: &Global,
    error: &CommandError,
    command: &str,
    unknown: impl FnOnce() -> bool,
) {
    use crate::plugins::UnknownCommandMessage as Message;
    let kind = soulshale_abi::events::event::UNKNOWN_COMMAND;
    if !global.plugin.plugins.wants(kind) || !unknown() {
        send_error(source, global, error, command);
        return;
    }
    match crate::plugins::unknown_command(global, source.uuid(), command, &error_message(error)) {
        Message::Vanilla => send_error(source, global, error, command),
        Message::Hidden => {}
        Message::Plugin(message) => source.send_failure(global, *message),
    }
}

/// Bukkit's `ServerCommandEvent` and `RemoteServerCommandEvent` for a command of the console
/// or RCON: the command line that runs, `None` when a plugin cancelled it.
fn server_command_event<'a>(
    global: &Global,
    kind: &SourceKind,
    command: &'a str,
) -> Option<std::borrow::Cow<'a, str>> {
    use soulshale_abi::events::command_sender;
    let (sender, address) = match kind {
        SourceKind::Console => (command_sender::CONSOLE, ""),
        SourceKind::Rcon(out) => (command_sender::RCON, out.address()),
        _ => return Some(std::borrow::Cow::Borrowed(command)),
    };
    crate::plugins::server_command(global, sender, address, command)
}

/// The error message with Vanilla's primitive translation arguments.
pub(crate) fn error_message(error: &CommandError) -> Component {
    use soulshale_command::error::Arg as E;
    let args = error
        .args
        .iter()
        .map(|a| match a {
            E::Str(s) => Arg::String(s.clone()),
            E::Int(v) => Arg::Int(*v),
            E::Long(v) => Arg::Long(*v),
            E::Float(v) => Arg::Float(*v),
            E::Double(v) => Arg::Double(*v),
            E::Component(c) => Arg::from((**c).clone()),
        })
        .collect();
    Component::translatable_args(error.key, args)
}

/// Signed arguments of a command, by name (`CommandSigningContext.SignedArguments`).
pub(crate) type SignedArguments = HashMap<String, ChatMessage>;

/// A player runs a command line (without the slash): `performUnsignedChatCommand` or
/// `performSignedChatCommand`, then the spam check. Returns a kick reason.
pub(crate) fn run_player_command(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    id: EntityId,
    world: WorldId,
    command: &str,
    signed: Option<&SignedCommand>,
) -> Option<Component> {
    let entities = &mut level.entities;
    let source = player_source(entities, global, frame, id, world)?;
    let uuid = source.uuid()?;
    let name = source.text_name().to_owned();
    let commands = global.systems.commands();
    let parse = commands.parse(command, &source);
    let signable = parse.signable_arguments(&commands);
    let signed_arguments = {
        let player = entities.player_mut(id)?;
        let sink = Arc::clone(&player.connection.sink);
        let chain = &mut player.connection.chat.chain;
        let enforce = global.roster.chat.enforce_secure;
        let result = match signed {
            None if enforce && !signable.is_empty() => {
                log::error!(
                    "Received unsigned command packet from {name}, but the command requires signable arguments: {command}"
                );
                Err(ChainError::InvalidCommandSignature)
            }
            None => Ok(SignedArguments::new()),
            Some(signed) => {
                collect_signed_arguments(chain, uuid, signed, &signable, enforce, command)
            }
        };
        match result {
            Ok(arguments) => arguments,
            Err(e) => {
                if e == ChainError::InvalidCommandSignature {
                    sink.send(&SystemChat {
                        content: Component::translatable(e.key(), vec![])
                            .color(Color::Named(NamedColor::Red)),
                        overlay: false,
                    });
                } else {
                    crate::chat::decode_failure(sink.as_ref(), &name, e);
                }
                return (global.roster.chat.count_refused_commands)
                    .then(|| command_spam(player, global, uuid))
                    .flatten();
            }
        }
    };
    // The handlers of the command event read the player's world like Paper's (read-only).
    let decision = {
        let hooks = crate::plugins::Hooks::of_world(global, world);
        let mut view = hooks.view(soulshale_game::hooks::HookWorld::of(level));
        global
            .plugin
            .plugins
            .player_command(Some(&mut view), uuid, &name, command)
    };
    if decision.cancelled {
        // A cancelled command still counts towards the spam limit.
        return level
            .entities
            .player_mut(id)
            .and_then(|player| command_spam(player, global, uuid));
    }
    let replaced = decision.text.map(|t| match t {
        soulshale_plugin_host::NewText::Plain(s) | soulshale_plugin_host::NewText::Json(s) => s,
    });
    // A plugin's replacement runs instead of the original (parsed anew, without the
    // original's signatures), so what is logged is what runs.
    let (parse, signed_arguments) = match replaced.as_deref() {
        Some(text) if text != command => (commands.parse(text, &source), SignedArguments::new()),
        _ => (parse, signed_arguments),
    };
    let command = replaced.as_deref().unwrap_or(command);
    log::info!("{name} issued server command: /{}", logged_command(command));
    let mut env = Env {
        frame: frame,
        level,
        global,
        world,
        others: Vec::new(),
    };
    let unknown = parse.nodes().next().is_none();
    match parse.finish(&commands) {
        Ok(parsed) => {
            let line = engine::Line {
                parsed: Arc::new(parsed),
                signed: Some(Arc::new(signed_arguments)),
            };
            run_line(&mut env, line, source);
        }
        Err(e) => command_failed(&source, global, &e, command, || unknown),
    }
    command_spam(env.level.entities.player_mut(id)?, global, uuid)
}

/// Characters of a command line the log shows.
const LOGGED_COMMAND_CHARS: usize = 1024;

/// A command line as the log shows it: long ones cut, with how much is left out.
fn logged_command(command: &str) -> std::borrow::Cow<'_, str> {
    match command.char_indices().nth(LOGGED_COMMAND_CHARS) {
        None => std::borrow::Cow::Borrowed(command),
        Some((cut, _)) => {
            let rest = command[cut..].chars().count();
            std::borrow::Cow::Owned(format!("{}... ({rest} more characters)", &command[..cut]))
        }
    }
}

/// `detectCommandRateSpam`: the kick reason once a player who is no operator sent commands
/// above `command-spam-threshold-seconds`.
fn command_spam(
    player: &mut soulshale_game::player::PlayerData,
    global: &Global,
    uuid: u128,
) -> Option<Component> {
    let spam = &mut player.connection.chat.command_spam;
    spam.increment();
    (!spam.is_under_threshold() && global.roster.access.op_level(uuid).is_none())
        .then(|| Component::translatable("disconnect.spam", vec![]))
}

/// `collectSignedArguments`: every signed argument must be one the command has, and every
/// signable argument must be signed.
fn collect_signed_arguments(
    chain: &mut soulshale_game::player::chat::MessageChain,
    uuid: u128,
    signed: &SignedCommand,
    signable: &[(String, String)],
    enforce: bool,
    command: &str,
) -> Result<SignedArguments, ChainError> {
    let mut out = SignedArguments::new();
    if signed.signatures.is_empty() {
        for (name, value) in signable {
            let message =
                chain.unpack(uuid, None, MessageBody::unsigned(value.clone()), enforce)?;
            out.insert(name.clone(), message);
        }
        return Ok(out);
    }
    let mismatch = || {
        log::error!("Signed command mismatch between server and client ('{command}')");
        ChainError::InvalidCommandSignature
    };
    for argument in &signed.signatures {
        let Some((name, value)) = signable.iter().find(|(n, _)| *n == argument.name) else {
            chain.set_broken();
            return Err(mismatch());
        };
        let body = MessageBody {
            content: value.clone(),
            timestamp: signed.timestamp,
            salt: signed.salt,
            last_seen: signed.last_seen.clone(),
        };
        let message = chain.unpack(uuid, Some(argument.signature.clone()), body, enforce)?;
        out.insert(name.clone(), message);
    }
    if signable.iter().any(|(n, _)| !out.contains_key(n)) {
        return Err(mismatch());
    }
    Ok(out)
}

/// The command of a line as Vanilla's `Commands.performPrefixedCommand` takes it: without one
/// leading `/` and the line break it was read with. Other whitespace stays, so a trailing space
/// is the parse error it is in Vanilla (only function lines are trimmed, by their loader).
pub(crate) fn command_text(line: &str) -> &str {
    let line = line.trim_end_matches(['\n', '\r']);
    line.strip_prefix('/').unwrap_or(line)
}

/// A console command, run on the overworld.
/// Runs a command line as the server (permission level 4) at `pos` in the overworld on
/// `level`, outside a running server (parity scenarios): the execution is the console's;
/// a line that does not parse is an error (with `errors_as_feedback` its messages, like on
/// the console). Returns what the console got: `msg <network JSON>` per message and
/// `result <success> <value>` per result, in order.
pub fn run_command_on_level(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    level: &mut soulshale_game::level::Level,
    pos: soulshale_base::Vec3,
    line: &str,
    errors_as_feedback: bool,
) -> Result<Vec<String>, String> {
    let arc = global.arc().ok_or("the server is gone")?;
    let world = WorldId(0);
    let mut source = CommandSource::new(
        arc,
        std::sync::Arc::clone(frame),
        SourceKind::Console,
        4,
        world,
        pos,
        (0.0, 0.0),
        None,
    );
    let feedback = Arc::new(std::sync::Mutex::new(Vec::new()));
    source.feedback = Some(Arc::clone(&feedback));
    source.callback = engine::Callback::Record(Arc::clone(&feedback));
    let command = command_text(line);
    let parsed = match global.systems.commands().parse_command(command, &source) {
        Ok(parsed) => parsed,
        Err(e) if errors_as_feedback => {
            send_error(&source, global, &e, command);
            return Ok(std::mem::take(
                &mut feedback
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            ));
        }
        Err(e) => return Err(format!("`{line}`: {}", error_message(&e).plain())),
    };
    let mut env = Env {
        frame: frame,
        level,
        global,
        world,
        others: Vec::new(),
    };
    run_line(
        &mut env,
        engine::Line {
            parsed: Arc::new(parsed),
            signed: None,
        },
        source,
    );
    Ok(std::mem::take(
        &mut feedback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    ))
}

/// Installs the overworld's command block dispatcher on `level`, outside a running server
/// (parity scenarios).
pub fn install_command_runner(
    global: &Global,
    frame: &Arc<crate::frame::Frame>,
    level: &mut soulshale_game::level::Level,
) {
    if let Some(arc) = global.arc() {
        level.set_command_runner(Arc::new(BlockCommands::new(&arc, frame, WorldId(0))));
        level.set_loot_access(Arc::new(crate::progress::ServerLootAccess::new(&arc)));
    }
}

/// A console command on the overworld; `execute in` continues at once in the `others` at
/// hand (`MinecraftServer.handleConsoleInputs` runs between the ticks with every level).
pub(crate) fn run_console_command(
    world: &mut ServerWorld,
    others: OtherLevels<'_>,
    global: &Global,
    line: &str,
) {
    global.diagnostics.session.server_command("console", line);
    let pos = global.systems.game.spawn();
    run_server_command_at(world, others, global, line, SourceKind::Console, pos, None);
}

/// A command the server runs for itself (the replay viewer): no feedback to the log or the
/// operators.
pub(crate) fn run_quiet_command(
    world: &mut ServerWorld,
    others: OtherLevels<'_>,
    global: &Global,
    line: &str,
) {
    global.diagnostics.session.server_command("server", line);
    let pos = global.systems.game.spawn();
    run_server_command_at(world, others, global, line, SourceKind::Server, pos, None);
}

/// A recorded command of a replayed player: run as its bot, at the game master level (never
/// above, whatever the recording says), on the replay world alone and without feedback.
pub(crate) fn run_replay_command(world: &mut ServerWorld, global: &Global, bot: u128, line: &str) {
    let command = command_text(line);
    let Some(arc) = global.arc() else {
        return;
    };
    let id = world.id();
    let entities = &world.level().entities;
    let Some(entity) = entities.player_by_uuid(bot) else {
        return;
    };
    let (Some(e), Some(target)) = (
        entities.store.get(entity),
        select::local(entities, id, entity),
    ) else {
        return;
    };
    let source = CommandSource::new(
        arc,
        std::sync::Arc::clone(world.frame()),
        SourceKind::Server,
        soulshale_game::commands::level::GAMEMASTERS,
        id,
        e.pos(),
        (e.rot().y_rot, e.rot().x_rot),
        Some(target.source_entity(global)),
    );
    let Ok(parsed) = global.systems.commands().parse_command(command, &source) else {
        return;
    };
    let (level, frame) = world.level_and_frame();
    let mut env = Env {
        frame,
        level,
        global,
        world: id,
        others: Vec::new(),
    };
    let line = engine::Line {
        parsed: Arc::new(parsed),
        signed: None,
    };
    run_line(&mut env, line, source);
}

/// An RCON command (`DedicatedServer.runCommand`), run on the overworld with the `others`
/// at hand: its feedback goes to `reply`. A command that answers later (`/soulshale` between
/// the ticks or from a thread of its own) still holds its source: `reply` waits for it up to
/// [`RCON_WAIT`] on a thread; what comes after that goes to the log.
pub(crate) fn run_rcon_command(
    world: &mut ServerWorld,
    others: OtherLevels<'_>,
    global: &Global,
    line: &str,
    out: source::RconOutput,
    reply: Box<dyn FnOnce(String) + Send>,
) {
    global.diagnostics.session.server_command("rcon", line);
    let out = Arc::new(out);
    let pos = global.systems.game.spawn();
    let kind = SourceKind::Rcon(Arc::clone(&out));
    run_server_command_at(world, others, global, line, kind, pos, None);
    if Arc::strong_count(&out) == 1 {
        reply(out.answer());
        return;
    }
    // Shared with the thread, so that the answer also goes out when it cannot start.
    let slot = Arc::new(std::sync::Mutex::new(Some((out, reply))));
    let in_thread = Arc::clone(&slot);
    let take = |slot: &std::sync::Mutex<Option<_>>| {
        slot.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    };
    let spawned = soulshale_platform::thread::named("RCON answer".to_owned()).spawn(move || {
        let Some((out, reply)) = take(&in_thread) else {
            return;
        };
        let deadline = soulshale_platform::time::now() + RCON_WAIT;
        while Arc::strong_count(&out) > 1 && soulshale_platform::time::now() < deadline {
            soulshale_platform::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut text = out.answer();
        if Arc::strong_count(&out) > 1 {
            text.push_str("\n(continues in the background; the rest goes to the server log)");
        }
        reply(text);
    });
    if let Err(e) = spawned {
        log::warn!("Cannot start the thread of an RCON answer: {e}");
        if let Some((out, reply)) = take(&slot) {
            reply(out.answer());
        }
    }
}

/// How long an RCON answer waits for feedback that comes after the command.
const RCON_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The dispatcher of one world's command blocks and command block minecarts
/// (`BaseCommandBlock.performCommand`).
pub(crate) struct BlockCommands {
    global: std::sync::Weak<Global>,
    frame: std::sync::Weak<crate::frame::Frame>,
    world: WorldId,
    lent: Arc<LentLevels>,
}

impl BlockCommands {
    pub(crate) fn new(
        global: &Arc<Global>,
        frame: &Arc<crate::frame::Frame>,
        world: WorldId,
    ) -> Self {
        Self {
            global: Arc::downgrade(global),
            frame: Arc::downgrade(frame),
            world,
            lent: Arc::default(),
        }
    }

    /// Where the world lends the other worlds' levels to its command blocks.
    pub(crate) fn lent(&self) -> Arc<LentLevels> {
        Arc::clone(&self.lent)
    }
}

impl soulshale_game::block::technical::command_block::CommandRunner for BlockCommands {
    fn run(
        &self,
        level: &mut soulshale_game::level::Level,
        run: &soulshale_game::block::technical::command_block::CommandRun<'_>,
    ) -> soulshale_game::block::technical::command_block::CommandOutcome {
        let (Some(global), Some(frame)) = (self.global.upgrade(), self.frame.upgrade()) else {
            return soulshale_game::block::technical::command_block::CommandOutcome::default();
        };
        let output = Arc::new(source::BlockOutput::new(run.track_output, run.name.clone()));
        let entity = run
            .entity
            .and_then(|id| select::local(&level.entities, self.world, id))
            .map(|t| t.source_entity(&global));
        let successes = Arc::new(std::sync::atomic::AtomicI32::new(0));
        let source = CommandSource::new(
            Arc::clone(&global),
            std::sync::Arc::clone(&frame),
            SourceKind::CommandBlock(Arc::clone(&output)),
            2,
            self.world,
            run.pos,
            run.rot,
            entity,
        )
        .with_callback(engine::Callback::Count(Arc::clone(&successes)));
        // `performPrefixedCommand`: one leading `/` is optional.
        let command = run.command.strip_prefix('/').unwrap_or(run.command);
        // Held while the command runs: nothing else reaches the levels meanwhile, and the
        // lender waits for the command before it takes them back.
        let lent = self.lent.hold();
        let mut env = Env {
            frame: &frame,
            level,
            global: &global,
            world: self.world,
            others: lent
                .iter()
                .flat_map(|slot| slot.iter())
                .map(|l| {
                    // SAFETY: the slot holds a level only inside `LentLevels::with`, which
                    // has the exclusive borrow of it and empties the slot under the lock
                    // before it returns, so the pointer is valid while `lent` is held; `env`
                    // is dropped before `lent`, and holding the lock makes this the only
                    // reference made of it.
                    l.as_ref().map(|l| unsafe { &mut *l.0.as_ptr() })
                })
                .collect(),
        };
        match global.systems.commands().parse_command(command, &source) {
            Ok(parsed) => run_line(
                &mut env,
                engine::Line {
                    parsed: Arc::new(parsed),
                    signed: None,
                },
                source,
            ),
            Err(e) => send_error(&source, &global, &e, command),
        }
        drop(env);
        drop(lent);
        soulshale_game::block::technical::command_block::CommandOutcome {
            successes: successes.load(std::sync::atomic::Ordering::Relaxed),
            last_message: output.take(),
        }
    }

    fn resolve(
        &self,
        level: &mut soulshale_game::level::Level,
        component: &soulshale_protocol::text::Component,
        pos: soulshale_base::Vec3,
    ) -> Option<soulshale_protocol::text::Component> {
        let (global, frame) = (self.global.upgrade()?, self.frame.upgrade()?);
        let name = soulshale_protocol::text::Component::text("Sign");
        let source = CommandSource::new(
            Arc::clone(&global),
            std::sync::Arc::clone(&frame),
            SourceKind::CommandBlock(Arc::new(source::BlockOutput::new(false, name))),
            soulshale_game::commands::level::GAMEMASTERS,
            self.world,
            pos,
            (0.0, 0.0),
            None,
        );
        let lent = self.lent.hold();
        let env = Env {
            frame: &frame,
            level,
            global: &global,
            world: self.world,
            others: lent
                .iter()
                .flat_map(|slot| slot.iter())
                .map(|l| {
                    // SAFETY: as in `run`: the slot holds a level only inside
                    // `LentLevels::with`, which has the exclusive borrow of it and empties the
                    // slot under the lock before it returns; `env` is dropped before `lent`.
                    l.as_ref().map(|l| unsafe { &mut *l.0.as_ptr() })
                })
                .collect(),
        };
        let resolved = text::resolve(&env, &source, component, None).ok();
        drop(env);
        drop(lent);
        resolved
    }

    fn run_function(
        &self,
        level: &mut soulshale_game::level::Level,
        id: &str,
        entity: soulshale_world::entity::EntityId,
        pos: soulshale_base::Vec3,
        rot: (f32, f32),
    ) -> bool {
        let (Some(global), Some(frame)) = (self.global.upgrade(), self.frame.upgrade()) else {
            return false;
        };
        let Some(function) = global.systems.game.functions().get(id).cloned() else {
            log::error!("Enchantment run_function effect failed for non-existent function {id}");
            return false;
        };
        // `createCommandSourceStack().withPermission(GAMEMASTER).withSuppressedOutput()
        // .withEntity(entity).withLevel(level).withPosition(pos).withRotation(rot)`.
        let entity =
            select::local(&level.entities, self.world, entity).map(|t| t.source_entity(&global));
        let mut source = CommandSource::new(
            Arc::clone(&global),
            std::sync::Arc::clone(&frame),
            SourceKind::Server,
            soulshale_game::commands::level::GAMEMASTERS,
            self.world,
            pos,
            rot,
            entity,
        );
        source.silent = true;
        let lent = self.lent.hold();
        let mut env = Env {
            frame: &frame,
            level,
            global: &global,
            world: self.world,
            others: lent
                .iter()
                .flat_map(|slot| slot.iter())
                .map(|l| {
                    // SAFETY: as in `run`: the slot holds a level only inside
                    // `LentLevels::with`, which has the exclusive borrow of it and empties the
                    // slot under the lock before it returns; `env` is dropped before `lent`.
                    l.as_ref().map(|l| unsafe { &mut *l.0.as_ptr() })
                })
                .collect(),
        };
        functions::run_function(&function, &source, &mut env);
        drop(env);
        drop(lent);
        true
    }
}

/// A command of the console or RCON with the owner permission level.
/// A command whose feedback goes to `buffer`, also when it arrives after the command
/// (`/soulshale` answers between the ticks).
#[cfg(test)]
pub(crate) fn run_collected(
    world: &mut ServerWorld,
    global: &Global,
    line: &str,
    buffer: &Arc<source::RconOutput>,
) {
    run_server_command(world, global, line, SourceKind::Rcon(Arc::clone(buffer)));
}

#[cfg(test)]
fn run_server_command(world: &mut ServerWorld, global: &Global, line: &str, kind: SourceKind) {
    let pos = global.systems.game.spawn();
    run_server_command_at(world, Vec::new(), global, line, kind, pos, None);
}

/// A server command as the console at `pos` of the world (parity scenarios run theirs at the
/// origin, like the Vanilla recorder).
#[cfg(feature = "test-support")]
pub(crate) fn run_console_command_at(
    world: &mut ServerWorld,
    others: OtherLevels<'_>,
    global: &Global,
    line: &str,
    pos: soulshale_base::Vec3,
    feedback: Arc<std::sync::Mutex<Vec<String>>>,
) {
    run_server_command_at(
        world,
        others,
        global,
        line,
        SourceKind::Console,
        pos,
        Some(feedback),
    );
}

fn run_server_command_at(
    world: &mut ServerWorld,
    others: OtherLevels<'_>,
    global: &Global,
    line: &str,
    kind: SourceKind,
    pos: soulshale_base::Vec3,
    feedback: Option<Arc<std::sync::Mutex<Vec<String>>>>,
) {
    let command = command_text(line);
    if command.is_empty() {
        return;
    }
    let Some(command) = server_command_event(global, &kind, command) else {
        return;
    };
    let command = command.as_ref();
    let Some(arc) = global.arc() else {
        return;
    };
    let level = match &kind {
        SourceKind::Rcon(out) => out.level(),
        _ => 4,
    };
    let mut source = CommandSource::new(
        arc,
        std::sync::Arc::clone(world.frame()),
        kind,
        level,
        world.id(),
        pos,
        (0.0, 0.0),
        None,
    );
    source.feedback = feedback;
    if let Some(out) = &source.feedback {
        source.callback = engine::Callback::Record(Arc::clone(out));
    }
    let id = world.id();
    let (level, frame) = world.level_and_frame();
    let mut env = Env {
        frame,
        level,
        global,
        world: id,
        others,
    };
    match global.systems.commands().parse_command(command, &source) {
        Ok(parsed) => {
            let line = engine::Line {
                parsed: Arc::new(parsed),
                signed: None,
            };
            run_line(&mut env, line, source);
            drop(env);
            world.pair_added(global, &Arc::clone(world.frame()));
        }
        Err(e) => {
            if matches!(source.kind, SourceKind::Console | SourceKind::Rcon(_)) {
                // `Commands.performCommand`: both lines as failures of the source (the console
                // logs them translated, like `MinecraftServer.sendSystemMessage`).
                let unknown = || {
                    global
                        .systems
                        .commands()
                        .parse(command, &source)
                        .nodes()
                        .next()
                        .is_none()
                };
                command_failed(&source, global, &e, command, unknown);
                return;
            }
            log::warn!("{}", global.edge.console_text(&error_message(&e)));
            if let Some(context) = e.context() {
                log::warn!(
                    "{}{}{}<--[HERE]",
                    if context.ellipsis { "..." } else { "" },
                    context.before,
                    context.after
                );
            }
        }
    }
}

/// Tab completion of the server console: the start (byte offset in `input`, the command without
/// a slash) of the range the suggestions replace, and their texts. The same tree and providers
/// as for players (native plugins and the Open Bukkit Layer included), from the console's level 4.
pub fn console_suggestions(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    input: &str,
) -> (usize, Vec<String>) {
    suggestions_at(global, frame, input, 4)
}

/// [`console_suggestions`] at the permission `level` (the control socket's `admin` source sees
/// the blocked commands).
pub(crate) fn suggestions_at(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    input: &str,
    level: u8,
) -> (usize, Vec<String>) {
    let Some(arc) = global.arc() else {
        return (input.len(), Vec::new());
    };
    let pos = global.systems.game.spawn();
    let source = CommandSource::new(
        arc,
        std::sync::Arc::clone(frame),
        SourceKind::Console,
        level,
        WorldId(0),
        pos,
        (0.0, 0.0),
        None,
    );
    let commands = global.systems.commands();
    let max = commands.limits().max_suggestions;
    let suggestions = commands.suggest(input, &source);
    let texts = suggestions.list.into_iter().take(max).map(|s| s.text);
    (suggestions.start, texts.collect())
}
