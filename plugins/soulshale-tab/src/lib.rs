//! TAB for Soulshale, as a native plugin: the tab-list header and footer (with designs,
//! display conditions and animations), the names, sorting by group, latency and game mode of
//! the player list, nametags above the head (teams with prefix, suffix and colour), the
//! below-name and player-list numbers, and a sidebar scoreboard.
//!
//! The layout of the config follows TAB's `config.yml`; see `config.toml` next to this crate.
//! Everything a client only sees goes through the client views (`board_*`, `tab_entry`,
//! `set_tab_list`), so no session replay and no other player's world changes.
//!
//! ## How it works
//!
//! Every viewer has its own scoreboard (one board per player, created on join): the sidebar,
//! the numbers and the teams are sent to that board only, which is what makes per-player text
//! and TAB's per-viewer nametags possible on a shared server.
//!
//! A timer on the global owner calls [`Shared::pass`], which counts ticks and runs the parts
//! that are due: the header and the footer at their own `refresh-ticks` (default 4, so the
//! animations step), the boards at theirs (default 20). Each player also has a small task on
//! its own entity that reads its health for `%health%`; it ends with the player.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_lossless,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::format_push_string,
    clippy::option_if_let_else,
    reason = "the config holds small numbers (pings, counts, ticks) and the ABI takes i32 and \
              f64, and the summary is a handful of formatted lines built once per command"
)]

mod bossbar;
mod config;
mod display;
mod layout;
mod memory;
mod order;
mod placeholder;
mod text;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_plugin::abi;
use soulshale_plugin::prelude::*;
use soulshale_plugin::raw;
use soulshale_plugin::scheduler::{self, TaskId};
use soulshale_plugin::{Concurrent, ConcurrentPlugin, Player, Value, World};

use crate::config::Settings;
use crate::display::{Target, View};
use crate::placeholder::Snap;
use soulshale_plugin::abi::server::ServerStats;

/// The node a player needs to count in `%staffonline%`.
const STAFF_PERMISSION: &str = "tab.staff";
/// The node that allows `/tab` (TAB's `tab.admin`).
const ADMIN_PERMISSION: &str = "tab.reload";
/// Ticks between two reads of a player's health: `%health%` moves slowly enough for this.
const HEALTH_TICKS: u64 = 10;

/// What the timer and the handlers share.
#[derive(Debug)]
struct Shared {
    inner: Mutex<Inner>,
}

/// The state behind the mutex.
#[derive(Debug)]
struct Inner {
    settings: Settings,
    /// Timer calls since `enable`; drives the animations and the update rates.
    tick: u64,
    /// One board per online player (its view of the server).
    boards: HashMap<u128, u64>,
    /// The group of each online player (its `tab.group.<name>` permission).
    groups: HashMap<u128, String>,
    /// Whether each online player counts as staff.
    staff: HashMap<u128, bool>,
    /// The last health read for each online player.
    health: HashMap<u128, f64>,
    /// The health task of each online player.
    health_tasks: HashMap<u128, TaskId>,
    /// The name each player's list entry was last set to (see `display::list_names`).
    list_names: HashMap<u128, String>,
    /// The place in the list each player was last set to (see `order::sort`).
    list_orders: HashMap<u128, i32>,
    /// Whether each (viewer, player) pair is listed as last sent (see `order::visibility`).
    listed: HashMap<(u128, u128), bool>,
    /// The slot texts each viewer has (see `layout`).
    layout_shown: HashMap<u128, Vec<String>>,
    /// The boss bar each viewer has (see `bossbar`).
    bars: HashMap<u128, bossbar::Shown>,
    /// Until which pass each joined player sees the announcement of its boss bar.
    announce_until: HashMap<u128, u64>,
    /// The timer.
    task: Option<TaskId>,
}

impl Shared {
    /// Reads the config and returns the shared state.
    fn new() -> Result<Arc<Shared>> {
        let settings = Settings::load()?;
        Ok(Arc::new(Shared {
            inner: Mutex::new(Inner {
                settings,
                tick: 0,
                boards: HashMap::new(),
                groups: HashMap::new(),
                staff: HashMap::new(),
                health: HashMap::new(),
                health_tasks: HashMap::new(),
                list_names: HashMap::new(),
                list_orders: HashMap::new(),
                listed: HashMap::new(),
                layout_shown: HashMap::new(),
                bars: HashMap::new(),
                announce_until: HashMap::new(),
                task: None,
            }),
        }))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts a tick and updates the parts that are due.
    fn pass(&self) {
        let settings = self.inner().settings.clone();
        let tick = {
            let mut inner = self.inner();
            inner.tick += 1;
            inner.tick
        };
        // The first call of the timer is one tick in: it shows everything straight away.
        let elapsed = tick - 1;
        self.inner().announce_until.retain(|_, until| *until > tick);
        if settings.header_footer.enabled && elapsed.is_multiple_of(config::HEADER_TICKS) {
            self.update_header_footer(&settings, tick);
        }
        if elapsed.is_multiple_of(config::BOARD_TICKS) {
            self.update_boards(&settings, tick);
        }
    }

    /// A player joined: its caches, its board and one update for everyone (the health task is
    /// [`start_health`]'s, which has the `Arc`).
    fn on_join(&self, uuid: Uuid) {
        let settings = self.inner().settings.clone();
        let player = Player::new(uuid);
        let group = group_of(&settings, &player);
        let staff = player.has_permission(STAFF_PERMISSION).unwrap_or(false);
        {
            let mut inner = self.inner();
            inner.groups.insert(uuid.to_u128(), group);
            inner.staff.insert(uuid.to_u128(), staff);
        }
        let board = self.board_of(uuid);
        let tick = {
            let mut inner = self.inner();
            if settings.bossbar.enabled && settings.bossbar.announce_seconds > 0 {
                // Passes per second: the boards' rate; the announcement lasts that many passes.
                let passes = (u64::from(settings.bossbar.announce_seconds) * 20)
                    .div_ceil(settings.fastest());
                let until = inner.tick + passes;
                inner.announce_until.insert(uuid.to_u128(), until);
            }
            inner.tick
        };
        self.update_header_footer(&settings, tick);
        if board.is_some() {
            self.update_boards(&settings, tick);
        }
    }

    /// A player left: its board, its task and its caches go.
    fn on_leave(&self, uuid: Uuid) {
        let key = uuid.to_u128();
        let (board, task, bar) = {
            let mut inner = self.inner();
            inner.groups.remove(&key);
            inner.staff.remove(&key);
            inner.health.remove(&key);
            inner.list_names.remove(&key);
            inner.list_orders.remove(&key);
            inner.layout_shown.remove(&key);
            inner.announce_until.remove(&key);
            inner
                .listed
                .retain(|(viewer, player), _| *viewer != key && *player != key);
            (
                inner.boards.remove(&key),
                inner.health_tasks.remove(&key),
                inner.bars.remove(&key),
            )
        };
        if let Some(task) = task {
            let _ = task.cancel();
        }
        if let Some(board) = board {
            let _ = raw::client::board_release(board);
        }
        if let Some(bar) = bar {
            let _ = raw::client::bar_release(bar.bar);
        }
    }

    /// The board of a player, created (and shown) the first time.
    fn board_of(&self, uuid: Uuid) -> Option<u64> {
        let key = uuid.to_u128();
        if let Some(board) = self.inner().boards.get(&key) {
            return Some(*board);
        }
        let board = raw::client::board_create().ok()?;
        raw::client::board_show(uuid, board).ok()?;
        self.inner().boards.insert(key, board);
        Some(board)
    }

    /// The online players as the others see them.
    fn targets(&self, settings: &Settings) -> Vec<Target> {
        let mut targets = Vec::new();
        for player in Player::online().unwrap_or_default() {
            let Ok(name) = player.name() else {
                continue;
            };
            let Ok(info) = player.info() else {
                continue;
            };
            let uuid = player.uuid();
            let key = uuid.to_u128();
            let (group, staff, health) = self.cached(key);
            let group = if let Some(group) = group {
                group
            } else {
                let group = group_of(settings, &player);
                self.inner().groups.insert(key, group.clone());
                group
            };
            let staff = if let Some(staff) = staff {
                staff
            } else {
                let staff = player.has_permission(STAFF_PERMISSION).unwrap_or(false);
                self.inner().staff.insert(key, staff);
                staff
            };
            let weight = settings.group(&group).weight();
            let see_all = player
                .has_permission(&settings.per_world_playerlist.bypass_permission)
                .unwrap_or(false);
            targets.push(Target {
                uuid,
                name,
                ping: info.ping,
                world: world_name(info.world),
                group,
                health: health.unwrap_or(DEFAULT_HEALTH),
                staff,
                weight,
                see_all,
            });
        }
        targets
    }

    /// The caches of one player: `(group, staff, health)`.
    fn cached(&self, key: u128) -> (Option<String>, Option<bool>, Option<f64>) {
        let inner = self.inner();
        (
            inner.groups.get(&key).cloned(),
            inner.staff.get(&key).copied(),
            inner.health.get(&key).copied(),
        )
    }

    /// The header and the footer of every player, from the first design whose condition holds.
    fn update_header_footer(&self, settings: &Settings, tick: u64) {
        if !settings.header_footer.enabled {
            return;
        }
        let targets = self.targets(settings);
        let stats = soulshale_plugin::server::stats().ok();
        let memory = memory::megabytes();
        for viewer in &targets {
            let snap = snap(settings, tick, viewer, &targets, stats.as_ref(), memory);
            let Some(design) = settings.design(&snap) else {
                continue;
            };
            let header = lines(&snap, &design.header);
            let footer = lines(&snap, &design.footer);
            // A player who just left is no error.
            let _ = Player::new(viewer.uuid).tab_list(&header, &footer);
        }
    }

    /// The boards of every player: names, teams, numbers and the sidebar.
    fn update_boards(&self, settings: &Settings, tick: u64) {
        let targets = self.targets(settings);
        if targets.is_empty() {
            return;
        }
        let stats = soulshale_plugin::server::stats().ok();
        let memory = memory::megabytes();
        // The names of the player list are the same for every viewer: set once per pass.
        {
            let mut names = std::mem::take(&mut self.inner().list_names);
            display::list_names(settings, &targets, &mut names);
            self.inner().list_names = names;
        }
        self.sort_list(settings, tick, &targets, stats.as_ref(), memory);
        {
            let mut listed = std::mem::take(&mut self.inner().listed);
            order::visibility(&settings.per_world_playerlist, &targets, &mut listed);
            self.inner().listed = listed;
        }
        for viewer in &targets {
            let snap = snap(settings, tick, viewer, &targets, stats.as_ref(), memory);
            self.update_layout(settings, viewer, &snap);
            self.update_bossbar(settings, tick, viewer, &snap);
            let Some(board) = self.board_of(viewer.uuid) else {
                continue;
            };
            let view = View {
                board,
                settings,
                targets: &targets,
                snap: &snap,
            };
            if let Err(error) = display::apply(&view) {
                soulshale_plugin::warn!("tab: cannot update {}: {error}", viewer.name);
            }
        }
    }

    /// The place of every player in the list by `sorting.mode`.
    fn sort_list(
        &self,
        settings: &Settings,
        tick: u64,
        targets: &[Target],
        stats: Option<&ServerStats>,
        memory: (u64, Option<u64>),
    ) {
        let mode = settings.sorting.mode.as_str();
        if order::key(mode, 0, "", "").is_none() {
            return;
        }
        let mut keyed: Vec<(Uuid, String)> = targets
            .iter()
            .filter_map(|target| {
                let placeholder = if mode == "placeholder" {
                    let snap = snap(settings, tick, target, targets, stats, memory);
                    placeholder::plain(&snap, &settings.sorting.placeholder)
                } else {
                    String::new()
                };
                order::key(mode, target.weight, &target.name, &placeholder)
                    .map(|key| (target.uuid, key))
            })
            .collect();
        let mut orders = std::mem::take(&mut self.inner().list_orders);
        order::sort(&mut keyed, &mut orders);
        self.inner().list_orders = orders;
    }

    /// The fixed slots of one viewer's list (see `layout`).
    fn update_layout(&self, settings: &Settings, viewer: &Target, snap: &Snap<'_>) {
        let key = viewer.uuid.to_u128();
        if settings.layout.enabled {
            let texts = layout::texts(&settings.layout, snap);
            let shown = self
                .inner()
                .layout_shown
                .get(&key)
                .cloned()
                .unwrap_or_default();
            match layout::show(viewer.uuid, &texts, &shown) {
                Ok(()) => {
                    self.inner().layout_shown.insert(key, texts);
                }
                Err(error) => {
                    soulshale_plugin::warn!(
                        "tab: cannot update the layout of {}: {error}",
                        viewer.name
                    );
                }
            }
        } else if let Some(shown) = self.inner().layout_shown.remove(&key) {
            layout::hide(viewer.uuid, shown.len());
        }
    }

    /// One viewer's boss bar: its title, or the announcement for a while after the join.
    fn update_bossbar(&self, settings: &Settings, tick: u64, viewer: &Target, snap: &Snap<'_>) {
        let key = viewer.uuid.to_u128();
        let bossbar = &settings.bossbar;
        let mut bars = std::mem::take(&mut self.inner().bars);
        let announcing = self
            .inner()
            .announce_until
            .get(&key)
            .is_some_and(|until| tick < *until);
        let template = if announcing && !bossbar.announce_title.is_empty() {
            &bossbar.announce_title
        } else {
            &bossbar.title
        };
        if bossbar.enabled && !template.is_empty() {
            let title = placeholder::resolve(snap, template);
            if let Err(error) = bossbar::update(&mut bars, viewer.uuid, bossbar, &title) {
                soulshale_plugin::warn!(
                    "tab: cannot update the boss bar of {}: {error}",
                    viewer.name
                );
            }
        } else if let Some(shown) = bars.remove(&key) {
            let _ = raw::client::bar_release(shown.bar);
        }
        self.inner().bars = bars;
    }

    /// Takes the boss bars and the slots away from every viewer (reload and disable).
    fn clear_views(&self) {
        let (mut bars, layouts) = {
            let mut inner = self.inner();
            (
                std::mem::take(&mut inner.bars),
                std::mem::take(&mut inner.layout_shown),
            )
        };
        bossbar::release_all(&mut bars);
        for (viewer, shown) in layouts {
            layout::hide(Uuid::from_u128(viewer), shown.len());
        }
    }

    /// Re-reads `config.toml`; the next pass uses it. Every board forgets its teams and its
    /// objectives, so a player whose group or design changed starts from a clean board.
    fn reload(&self) -> Result<()> {
        let settings = Settings::load()?;
        let boards: Vec<u64> = {
            let mut inner = self.inner();
            inner.settings = settings;
            inner.groups.clear();
            inner.staff.clear();
            inner.list_names.clear();
            inner.list_orders.clear();
            inner.listed.clear();
            inner.announce_until.clear();
            inner.boards.values().copied().collect()
        };
        for board in boards {
            display::reset(board);
        }
        self.clear_views();
        Ok(())
    }

    /// What `/tab info` shows.
    fn summary(&self) -> Text {
        let settings = self.inner().settings.clone();
        let targets = self.targets(&settings);
        let mut out = String::new();
        let on = |enabled: bool| if enabled { "on" } else { "off" };
        out.push_str(&format!(
            "<gold>TAB for Soulshale</gold> <gray>·</gray> <white>{} players</white>\n",
            targets.len()
        ));
        out.push_str(&format!(
            "<gray>header/footer </gray>{} <dark_gray>({} designs, every {} ticks)</dark_gray>\n",
            on(settings.header_footer.enabled),
            settings.header_footer.designs.len(),
            config::HEADER_TICKS
        ));
        out.push_str(&format!(
            "<gray>teams          </gray>{} <dark_gray>({} groups, every {} ticks)</dark_gray>\n",
            on(settings.scoreboard_teams.enabled),
            settings.group_names().count(),
            config::BOARD_TICKS
        ));
        out.push_str(&format!(
            "<gray>sidebar        </gray>{} <dark_gray>({} lines)</dark_gray>\n",
            on(settings.scoreboard.enabled),
            settings.scoreboard.lines.len()
        ));
        out.push_str(&format!(
            "<gray>player list    </gray>{}\n",
            on(settings.playerlist_objective.enabled)
        ));
        out.push_str(&format!(
            "<gray>below name     </gray>{}\n",
            on(settings.belowname_objective.enabled)
        ));
        out.push_str(&format!(
            "<gray>layout         </gray>{} <dark_gray>({} slots)</dark_gray>\n",
            on(settings.layout.enabled),
            settings.layout.capacity()
        ));
        out.push_str(&format!(
            "<gray>boss bar       </gray>{}\n",
            on(settings.bossbar.enabled)
        ));
        out.push_str(&format!(
            "<gray>sorting        </gray>{}\n",
            settings.sorting.mode
        ));
        out.push_str(&format!(
            "<gray>per world      </gray>{}\n",
            on(settings.per_world_playerlist.enabled)
        ));
        for target in &targets {
            out.push_str(&format!(
                "<gray>·</gray> <white>{}</white> <dark_gray>{}</dark_gray> <gray>{} ms</gray>\n",
                target.name, target.group, target.ping
            ));
        }
        Text::mini(&out)
    }
}

/// A player's group: the first group (in config order) whose `tab.group.<name>` permission it
/// holds, else `default`.
fn group_of(settings: &Settings, player: &Player) -> String {
    for name in settings.group_names() {
        if player
            .has_permission(&format!("tab.group.{name}"))
            .unwrap_or(false)
        {
            return name.to_owned();
        }
    }
    "default".to_owned()
}

/// The world's name: the last segment of its folder (`world`, `overworld`, `the_end`).
fn world_name(world: abi::WorldHandle) -> String {
    World(world).short_name().unwrap_or_default()
}

/// The health a player has before its task read it once.
const DEFAULT_HEALTH: f64 = 20.0;

/// Reads a player's health on its own entity every [`HEALTH_TICKS`] ticks.
fn start_health(shared: &Arc<Shared>, uuid: Uuid) {
    let writer = Arc::clone(shared);
    let task = scheduler::every(Owner::of_entity(uuid), 0, HEALTH_TICKS, move |ctx| {
        let health = match ctx.entity(uuid).get(abi::entities::prop::HEALTH) {
            Ok(Value::Float(health)) => health,
            Ok(Value::Int(health)) => health as f64,
            // A player who left, or a server without the property: keep the last value.
            _ => return Ok(()),
        };
        writer.inner().health.insert(uuid.to_u128(), health);
        Ok(())
    });
    if let Ok(task) = task {
        // A player who is still listed from an earlier task: stop that one first.
        if let Some(old) = shared.inner().health_tasks.insert(uuid.to_u128(), task) {
            let _ = old.cancel();
        }
    }
}

/// A placeholder view of one player at this tick.
fn snap<'a>(
    settings: &'a Settings,
    tick: u64,
    viewer: &'a Target,
    targets: &[Target],
    stats: Option<&'a ServerStats>,
    memory: (u64, Option<u64>),
) -> Snap<'a> {
    let online = stats.map_or_else(
        || u32::try_from(targets.len()).unwrap_or(0),
        |stats| stats.online,
    );
    let world_online = targets.iter().filter(|t| t.world == viewer.world).count();
    let staff_online = targets.iter().filter(|t| t.staff).count();
    Snap {
        memory_used: memory.0,
        memory_max: memory.1,
        tick,
        animations: &settings.animations,
        name: &viewer.name,
        ping: viewer.ping,
        world: &viewer.world,
        group: &viewer.group,
        health: viewer.health,
        online,
        max_players: stats.map_or(0, |stats| stats.max_players),
        world_online: u32::try_from(world_online).unwrap_or(0),
        staff_online: u32::try_from(staff_online).unwrap_or(0),
        mspt: stats.map_or(0.0, |stats| stats.mspt),
        tps: stats.map_or(0.0, |stats| stats.tps),
    }
}

/// What `/tab` alone shows: the subcommands, as TAB's own help does.
fn help() -> Text {
    Text::mini(
        "<gold>TAB for Soulshale</gold>\n\
         <gray>/tab reload</gray> <dark_gray>-</dark_gray> <white>reload config.toml</white>\n\
         <gray>/tab info</gray> <dark_gray>-</dark_gray> <white>players, designs and the settings in use</white>",
    )
}

/// Lines of a design, resolved and joined for the tab list.
fn lines(snap: &Snap<'_>, lines: &[String]) -> Text {
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&placeholder::resolve(snap, line));
    }
    Text::mini(&out)
}

struct TabPlugin {
    shared: Arc<Shared>,
}

impl ConcurrentPlugin for TabPlugin {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        load.permission(STAFF_PERMISSION, PermissionDefault::Op)?;
        load.permission(ADMIN_PERMISSION, PermissionDefault::Op)?;
        // Writes `plugins/tab/config.toml` with the shipped default the first time.
        load.config(config::CONFIG)?;
        let shared = Shared::new()?;
        load.on::<event::PlayerJoin>().handle(|this, _ctx, e| {
            start_health(&this.shared, e.player());
            this.shared.on_join(e.player());
            Ok(())
        })?;
        load.on::<event::PlayerLeave>().handle(|this, _ctx, e| {
            this.shared.on_leave(e.player());
            Ok(())
        })?;
        load.command(
            Command::<Self, Concurrent>::literal("tab")
                .requires(ADMIN_PERMISSION)
                .executes(|_this, _ctx, inv| {
                    inv.reply(&help())?;
                    Ok(1)
                })
                .then(
                    Command::<Self, Concurrent>::literal("reload").executes(|this, _ctx, inv| {
                        this.shared.reload()?;
                        this.shared.pass();
                        inv.reply(&text!("<green>TAB reloaded from config.toml"))?;
                        Ok(1)
                    }),
                )
                .then(
                    Command::<Self, Concurrent>::literal("info").executes(|this, _ctx, inv| {
                        inv.reply(&this.shared.summary())?;
                        Ok(1)
                    }),
                ),
        )?;
        Ok(TabPlugin { shared })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        // Without the client views there is nothing to show: say so instead of failing per player.
        let probe = raw::client::board_create().map_err(|error| {
            Error::msg(format!(
                "TAB needs the server's client views (soulshale.client): {error}"
            ))
        })?;
        let _ = raw::client::board_release(probe);
        let interval = self.shared.inner().settings.fastest();
        let shared = Arc::clone(&self.shared);
        let task = scheduler::every(Owner::Global, 1, interval, move |_ctx| {
            shared.pass();
            Ok(())
        })?;
        self.shared.inner().task = Some(task);
        // Players who were online before the plugin loaded get their boards now.
        for player in Player::online().unwrap_or_default() {
            start_health(&self.shared, player.uuid());
            self.shared.on_join(player.uuid());
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let (task, boards, health) = {
            let mut inner = self.shared.inner();
            (
                inner.task.take(),
                std::mem::take(&mut inner.boards),
                std::mem::take(&mut inner.health_tasks),
            )
        };
        self.shared.clear_views();
        if let Some(task) = task {
            let _ = task.cancel();
        }
        for task in health.values() {
            let _ = task.cancel();
        }
        for board in boards.values() {
            let _ = raw::client::board_release(*board);
        }
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent TabPlugin);
