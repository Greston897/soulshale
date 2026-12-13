//! The controls, menus and follow camera of replay viewers.

use super::super::Server;
use super::{
    BACK, BACK_SLOT, DIMENSION, DIVERGENCE, DIVERGENT_SLOT, EYE, FASTER, FOLLOW, FORWARD, INFO,
    Info, LIBRARY_ITEM, LOAD_DIVERGENCE_SLOT, LOAD_SLOT, NEXT_SLOT, PAGE_SLOT, PAGE_SLOTS, PAUSE,
    PLAY, PREV_SLOT, Recording, Replay, SLOWER, SNEAK_STEP, SOURCE_SLOT, SPEEDS, STEP, STOP_SLOT,
    State, UNFOLLOW_SLOT, ViewerUi, before_divergence, clock, gray, item, library, line, text,
};
use crate::player_list::PlayerEntry;
use crate::replay_guard::{Action, Screen};
use soulshale_game::item::ItemStack;
use soulshale_protocol::text::{Component, NamedColor};
use std::sync::Arc;

/// The viewers' controls: the hotbar, the menus, following a player.
impl Server {
    /// The viewers online (everyone but the recorded players).
    pub(super) fn ui_viewers(&self) -> Vec<PlayerEntry> {
        let Some(guard) = &self.global.diagnostics.replay_guard else {
            return Vec::new();
        };
        self.global
            .roster
            .players
            .snapshot()
            .into_iter()
            .filter(|p| guard.is_viewer(p.uuid.0))
            .collect()
    }

    fn tell(&self, name: &str, lines: Vec<Component>) {
        for l in lines {
            self.global
                .roster
                .players
                .broadcast_system_to(l, |n| n == name);
        }
    }

    /// The viewers' part of a tick: their clicks, new viewers, following, the hotbars.
    pub(super) fn tick_viewers(&mut self) {
        let Some(guard) = self.global.diagnostics.replay_guard.clone() else {
            return;
        };
        let actions = guard.take_actions();
        let tick = self.tick_count;
        if actions.is_empty() && !self.replay.dirty && !tick.is_multiple_of(10) {
            return;
        }
        let viewers = self.ui_viewers();
        // A viewer is new once its world has it (the game mode command finds it).
        for v in viewers
            .iter()
            .filter(|v| v.presence.read(u64::MAX).is_some())
        {
            let control = self.may_control(v.uuid.0);
            if let std::collections::hash_map::Entry::Vacant(e) =
                self.replay.viewers.entry(v.uuid.0)
            {
                e.insert(ViewerUi {
                    control,
                    ..ViewerUi::default()
                });
                self.run_quiet_command(&format!("gamemode creative {}", v.name));
                // Into the replay that runs, at its first player.
                if let State::Running(r) = &self.replay.state
                    && v.world != r.world
                    && let Some(b) = r.bots.iter().find(|b| b.tx.is_some())
                {
                    let command = format!("execute in {DIMENSION} run tp {} {}", v.name, b.name);
                    self.run_quiet_command(&command);
                }
                self.replay.dirty = true;
            }
        }
        self.replay.viewers.retain(|uuid, _| {
            let online = viewers.iter().any(|v| v.uuid.0 == *uuid);
            if !online {
                guard.forget(*uuid);
            }
            online
        });
        if tick.is_multiple_of(20) || !actions.is_empty() {
            for v in &viewers {
                let control = self.may_control(v.uuid.0);
                if let Some(ui) = self.replay.viewers.get_mut(&v.uuid.0)
                    && ui.control != control
                {
                    ui.control = control;
                    self.replay.dirty = true;
                }
            }
        }
        for action in actions {
            self.viewer_action(action, &viewers);
        }
        if tick.is_multiple_of(10) {
            self.follow_step(&viewers);
        }
        if self.replay.dirty || tick.is_multiple_of(20) {
            self.replay.dirty = false;
            for v in &viewers {
                let items = self.hotbar(v.uuid.0);
                let uuid = v.uuid.0;
                self.run_in_world(
                    v.world,
                    Box::new(move |w: &mut crate::world::ServerWorld| {
                        let level = w.level_mut();
                        let Some(id) = level.entities.player_by_uuid(uuid) else {
                            return;
                        };
                        let Some(p) = level.entities.player_mut(id) else {
                            return;
                        };
                        // Not under an open menu: its own slots show the inventory.
                        if p.inventory.container.is_some() {
                            return;
                        }
                        // The control items, nothing else (also after the creative inventory).
                        for i in 0..=soulshale_game::inventory::OFFHAND {
                            let want = items.get(i).unwrap_or(&ItemStack::EMPTY);
                            if !soulshale_game::item::matches(p.inventory.get(i), want) {
                                p.inventory.set(i, want.clone());
                            }
                        }
                        let sink = Arc::clone(&p.connection.sink);
                        p.inventory.broadcast_changes(sink.as_ref());
                    }),
                );
            }
        }
    }

    fn viewer_action(&mut self, action: Action, viewers: &[PlayerEntry]) {
        self.replay.dirty = true;
        let uuid = match &action {
            Action::Use { player, .. } | Action::Menu { player, .. } => *player,
        };
        let Some(viewer) = viewers.iter().find(|v| v.uuid.0 == uuid).cloned() else {
            return;
        };
        let control = self.replay.viewers.get(&uuid).is_some_and(|u| u.control);
        let watching = match &action {
            Action::Use { item, .. } => {
                let bare = item.strip_prefix("minecraft:").unwrap_or(item);
                [FOLLOW, INFO]
                    .iter()
                    .any(|c| c.strip_prefix("minecraft:") == Some(bare))
            }
            Action::Menu { screen, .. } => matches!(screen, Screen::Players { .. }),
        };
        if !control && !watching {
            return self.tell(
                &viewer.name,
                vec![text(
                    "You may watch only: controlling the replay needs the permission \
                     soulshale.command.replay",
                    NamedColor::Red,
                )],
            );
        }
        match action {
            Action::Use { item, sneaking, .. } => {
                let tick = self.tick_count;
                let ui = self.replay.viewers.entry(uuid).or_default();
                // A right click on a block also uses the item in the air.
                if ui.last_use != 0 && tick.saturating_sub(ui.last_use) < 4 {
                    return;
                }
                ui.last_use = tick;
                self.control(&viewer, &item, sneaking);
            }
            Action::Menu {
                screen,
                slot,
                right,
                ..
            } => self.menu_click(&viewer, screen, slot, right),
        }
    }

    /// Whether a viewer may control the replay: the node of `/soulshale replay`, else its
    /// default operator level.
    fn may_control(&self, uuid: u128) -> bool {
        use soulshale_game::commands::SoulshaleOp;
        let Some((_, _, node, level)) = SoulshaleOp::SUBCOMMANDS
            .into_iter()
            .find(|(o, ..)| *o == SoulshaleOp::Replay)
        else {
            return false;
        };
        let op = self.global.roster.access.op_level(uuid);
        self.global
            .plugin
            .plugins
            .permission_answer(uuid, node, op.is_some())
            .unwrap_or(op.unwrap_or(0) >= level)
    }

    /// `/soulshale replay <args>` for a viewer.
    fn viewer_command(&mut self, viewer: &PlayerEntry, args: &str) {
        let lines = self.replay_command(args, Some(&viewer.name));
        self.tell(&viewer.name, lines);
    }

    /// The speed now (playing or paused).
    fn speed(&self) -> f32 {
        self.global.ticking.tick_rate().tick_rate() / 20.0
    }

    /// A click with the control item `item`.
    fn control(&mut self, viewer: &PlayerEntry, item: &str, sneaking: bool) {
        let item = format!(
            "minecraft:{}",
            item.strip_prefix("minecraft:").unwrap_or(item)
        );
        let running = match &self.replay.state {
            State::Running(r) => Some((r.tick, r.ended)),
            _ => None,
        };
        let frozen = self.global.ticking.tick_rate().is_frozen();
        match item.as_str() {
            PLAY | PAUSE => match running {
                Some((_, true)) => self.viewer_command(viewer, "seek 0"),
                Some(_) if frozen => self.viewer_command(viewer, "play"),
                Some(_) => self.viewer_command(viewer, "pause"),
                None => self.open_library(viewer),
            },
            SLOWER | FASTER => {
                let now = self.speed();
                let next = if item == SLOWER {
                    SPEEDS.iter().rev().find(|s| **s < now - 0.001)
                } else {
                    SPEEDS.iter().find(|s| **s > now + 0.001)
                };
                match next {
                    Some(x) => self.viewer_command(viewer, &format!("speed {x}")),
                    None => self.tell(&viewer.name, vec![gray(format!("Speed {now}x"))]),
                }
            }
            BACK | FORWARD => {
                let Some((tick, _)) = running else {
                    return self.viewer_command(viewer, "info");
                };
                let step = if sneaking { SNEAK_STEP } else { STEP };
                let target = if item == BACK {
                    tick.saturating_sub(step)
                } else {
                    tick + step
                };
                self.viewer_command(viewer, &format!("seek {target}"));
                // Seeking while it plays goes on playing.
                self.replay.resume = !frozen;
            }
            DIVERGENCE => {
                self.viewer_command(viewer, "seek divergence");
                self.replay.resume = false;
            }
            FOLLOW => self.open_players(viewer),
            LIBRARY_ITEM => self.open_library(viewer),
            _ => self.viewer_command(viewer, "info"),
        }
    }

    /// The hotbar of a viewer: the control items with the state in their names and lore.
    fn hotbar(&self, uuid: u128) -> Vec<ItemStack> {
        let rate = {
            let r = self.global.ticking.tick_rate();
            (r.is_frozen(), r.is_sprinting(), r.tick_rate() / 20.0)
        };
        let (frozen, sprinting, speed) = rate;
        let follow = self
            .replay
            .viewers
            .get(&uuid)
            .and_then(|u| u.follow.clone());
        let running = match &self.replay.state {
            State::Running(r) => Some(r),
            _ => None,
        };
        let loading = matches!(
            self.replay.state,
            State::Opening { .. } | State::Clearing { next: Some(_), .. }
        );
        let at = running.map(|r| {
            gray(format!(
                "At {} of {}",
                clock(r.tick),
                clock(r.recording.end())
            ))
        });
        let none = || {
            gray(if loading {
                "The recording is loading"
            } else {
                "No replay is loaded"
            })
        };
        let at_or_none = || at.clone().unwrap_or_else(none);
        let speed_line = gray(format!("Speed now: {speed}x"));
        let toggle = toggle_item(running, (frozen, sprinting, speed), &at_or_none, &none);
        let next_speed = |slower: bool| {
            let s = if slower {
                SPEEDS.iter().rev().find(|s| **s < speed - 0.001)
            } else {
                SPEEDS.iter().find(|s| **s > speed + 0.001)
            };
            gray(match s {
                Some(s) => format!("Click: {s}x"),
                None => "Click: no further".to_owned(),
            })
        };
        let seek = |id: &str, name: &str, sneak: &str| {
            item(
                id,
                1,
                text(name, NamedColor::Yellow),
                vec![gray(sneak), at_or_none()],
                false,
            )
        };
        let divergence = divergence_item(running, &none);
        let follow = item(
            FOLLOW,
            1,
            text("Follow a player", NamedColor::Aqua),
            vec![
                gray(match &follow {
                    Some(name) => format!("Following {name}"),
                    None => "Following nobody".to_owned(),
                }),
                gray("Click: choose a recorded player"),
            ],
            follow.is_some(),
        );
        let library = item(
            LIBRARY_ITEM,
            1,
            text("Recordings", NamedColor::Gold),
            vec![gray("Choose, filter and load a recording")],
            false,
        );
        let info = info_item(running, &none);
        if !self.replay.viewers.get(&uuid).is_some_and(|u| u.control) {
            // Watching only.
            let mut out = vec![ItemStack::EMPTY; 9];
            out[6] = follow;
            out[8] = info;
            return out;
        }
        vec![
            toggle,
            item(
                SLOWER,
                1,
                text("Slower", NamedColor::Yellow),
                vec![speed_line.clone(), next_speed(true)],
                false,
            ),
            item(
                FASTER,
                1,
                text("Faster", NamedColor::Yellow),
                vec![speed_line, next_speed(false)],
                false,
            ),
            seek(BACK, "Back 10 s", "Sneak + click: back 1 min"),
            seek(FORWARD, "Forward 10 s", "Sneak + click: forward 1 min"),
            divergence,
            follow,
            library,
            info,
        ]
    }

    /// Opens a viewer menu of `rows` rows for `viewer`.
    fn open_menu(
        &mut self,
        viewer: &PlayerEntry,
        rows: u8,
        title: String,
        items: Vec<ItemStack>,
        screen: Screen,
    ) {
        let uuid = viewer.uuid.0;
        let guard = self.global.diagnostics.replay_guard.clone();
        self.run_in_world(
            viewer.world,
            Box::new(move |w: &mut crate::world::ServerWorld| {
                use soulshale_game::menu::container;
                let level = w.level_mut();
                let Some(id) = level.entities.player_by_uuid(uuid) else {
                    return;
                };
                let kind = container::MenuKind::Generic { rows };
                if container::open_plugin(level, id, kind, Component::text(title), items).is_some()
                    && let Some(guard) = guard
                {
                    guard.opened(uuid, screen);
                }
            }),
        );
    }

    fn close_menu(&mut self, viewer: &PlayerEntry) {
        let uuid = viewer.uuid.0;
        self.run_in_world(
            viewer.world,
            Box::new(move |w: &mut crate::world::ServerWorld| {
                let level = w.level_mut();
                if let Some(id) = level.entities.player_by_uuid(uuid) {
                    soulshale_game::menu::container::close_for(level, id);
                }
            }),
        );
    }

    /// The id of the recording that is loaded or loading.
    fn loaded_id(&self) -> Option<&str> {
        match &self.replay.state {
            State::Running(r) => Some(&r.recording.id),
            State::Opening { recording, .. } => Some(&recording.id),
            State::Clearing {
                next: Some((recording, _)),
                ..
            } => Some(&recording.id),
            _ => None,
        }
    }

    /// The menu item of a recording.
    fn recording_item(&self, id: &str, info: &Info, hint: &str) -> ItemStack {
        let loaded = self.loaded_id() == Some(id);
        let (block, verdict) = match (&info.verdict, info.divergence) {
            (v, Some(d)) => (
                "minecraft:red_concrete",
                text(
                    format!(
                        "Check: diverges at tick {d}{}",
                        v.as_deref().map(|v| format!(" ({v})")).unwrap_or_default()
                    ),
                    NamedColor::Red,
                ),
            ),
            (Some(v), None) => (
                "minecraft:lime_concrete",
                text(format!("Check: {v}"), NamedColor::Green),
            ),
            (None, None) => ("minecraft:light_gray_concrete", Component::text("")),
        };
        let mut lore = vec![
            gray(format!("Server: {}", info.source)),
            gray(format!("Start: {} UTC", info.start.replace('_', " "))),
            gray(format!("Length: {}", clock(info.ticks))),
            line(vec![
                gray(format!("Players: {}", info.players)),
                if info.bedrock.is_empty() {
                    Component::text("")
                } else {
                    text(
                        format!(" ({} Bedrock)", info.bedrock.len()),
                        NamedColor::Aqua,
                    )
                },
            ]),
            gray(format!("Packets: {}", info.packets)),
        ];
        if info.verdict.is_some() || info.divergence.is_some() {
            lore.push(verdict);
        }
        if info.marked {
            lore.push(text("Marked for review", NamedColor::LightPurple));
        }
        if loaded {
            lore.push(text("Loaded now", NamedColor::Gold));
        }
        lore.push(text(id.to_owned(), NamedColor::DarkGray));
        if !hint.is_empty() {
            lore.push(text(hint.to_owned(), NamedColor::Yellow));
        }
        item(
            block,
            i32::try_from(info.players).unwrap_or(64),
            text(
                format!("{} · {}", info.source, info.start.replace('_', " ")),
                NamedColor::Yellow,
            ),
            lore,
            loaded,
        )
    }

    /// The recordings menu of a viewer (its page and filters).
    fn open_library(&mut self, viewer: &PlayerEntry) {
        let Some(root) = self.replay_library() else {
            return;
        };
        let all: Vec<(String, Info)> = library(&root)
            .into_iter()
            .map(|(id, dir)| {
                let info = Info::read(&dir);
                (id, info)
            })
            .collect();
        let mut sources: Vec<String> = all.iter().map(|(_, i)| i.source.clone()).collect();
        sources.sort();
        sources.dedup();
        let ui = self.replay.viewers.entry(viewer.uuid.0).or_default();
        if ui.source.as_ref().is_some_and(|s| !sources.contains(s)) {
            ui.source = None;
        }
        let (source, divergent) = (ui.source.clone(), ui.divergent);
        let shown: Vec<&(String, Info)> = all
            .iter()
            .filter(|(_, i)| source.as_ref().is_none_or(|s| *s == i.source))
            .filter(|(_, i)| !divergent || i.divergence.is_some())
            .collect();
        let pages = shown.len().div_ceil(PAGE_SLOTS).max(1);
        ui.page = ui.page.clamp(1, pages);
        let page = ui.page;
        let mut items = vec![ItemStack::EMPTY; 54];
        let mut slots = vec![None; 54];
        for (slot, (id, info)) in shown
            .iter()
            .skip((page - 1) * PAGE_SLOTS)
            .take(PAGE_SLOTS)
            .enumerate()
        {
            items[slot] = self.recording_item(id, info, "Click: details and load");
            slots[slot] = Some(id.clone());
        }
        let button = |id: &str, name: &str, lore: Vec<Component>| {
            item(id, 1, text(name, NamedColor::Yellow), lore, false)
        };
        if page > 1 {
            items[PREV_SLOT] = button("minecraft:arrow", "Previous page", vec![]);
        }
        if page < pages {
            items[NEXT_SLOT] = button("minecraft:arrow", "Next page", vec![]);
        }
        let mut source_lore: Vec<Component> = std::iter::once(None)
            .chain(sources.iter().map(Some))
            .map(|s| {
                let name = s.map_or("all servers".to_owned(), |s| format!("server {s}"));
                if s == source.as_ref() {
                    text(format!("» {name}"), NamedColor::Gold)
                } else {
                    gray(format!("  {name}"))
                }
            })
            .collect();
        source_lore.push(gray("Click: next, right click: previous"));
        items[SOURCE_SLOT] = button(
            "minecraft:hopper",
            &format!("Server: {}", source.as_deref().unwrap_or("all")),
            source_lore,
        );
        items[DIVERGENT_SLOT] = item(
            if divergent {
                "minecraft:red_dye"
            } else {
                "minecraft:gray_dye"
            },
            1,
            text(
                format!("Only divergent: {}", if divergent { "on" } else { "off" }),
                NamedColor::Yellow,
            ),
            vec![gray("Only recordings a check found divergent (info.json)")],
            divergent,
        );
        items[PAGE_SLOT] = button(
            "minecraft:paper",
            &format!("Page {page} of {pages}"),
            vec![gray(format!("{} of {} recordings", shown.len(), all.len()))],
        );
        if self.loaded_id().is_some() {
            items[STOP_SLOT] = button(
                "minecraft:barrier",
                "Stop the replay",
                vec![gray("Back to the overworld")],
            );
        }
        let title = format!(
            "Recordings{}",
            source.map(|s| format!(" of {s}")).unwrap_or_default()
        );
        self.open_menu(viewer, 6, title, items, Screen::Library { slots });
    }

    /// The menu of one recording.
    fn open_details(&mut self, viewer: &PlayerEntry, id: &str) {
        let Some(root) = self.replay_library() else {
            return;
        };
        let Some((id, dir)) = Self::replay_find(&root, id) else {
            return self.open_library(viewer);
        };
        let info = Info::read(&dir);
        let mut items = vec![ItemStack::EMPTY; 27];
        items[4] = self.recording_item(&id, &info, "");
        items[LOAD_SLOT] = item(
            "minecraft:lime_wool",
            1,
            text("Load it", NamedColor::Green),
            vec![gray("Paused at the start; play with the hotbar")],
            false,
        );
        items[LOAD_DIVERGENCE_SLOT] = match info.divergence {
            Some(d) => item(
                "minecraft:red_wool",
                1,
                text("Load it at the divergence", NamedColor::Red),
                vec![gray(format!(
                    "Paused at {}, 5 s before tick {d}",
                    clock(before_divergence(d))
                ))],
                true,
            ),
            None => item(
                "minecraft:gray_wool",
                1,
                text("No divergence known", NamedColor::DarkGray),
                vec![],
                false,
            ),
        };
        items[BACK_SLOT] = item(
            "minecraft:arrow",
            1,
            text("Back to the recordings", NamedColor::Yellow),
            vec![],
            false,
        );
        let title = format!("{} · {}", info.source, info.start.replace('_', " "));
        self.open_menu(viewer, 3, title, items, Screen::Details { id });
    }

    /// The menu of the recorded players to follow.
    fn open_players(&mut self, viewer: &PlayerEntry) {
        let State::Running(r) = &self.replay.state else {
            return self.tell(
                &viewer.name,
                vec![text("No replay is loaded", NamedColor::Red)],
            );
        };
        let following = self
            .replay
            .viewers
            .get(&viewer.uuid.0)
            .and_then(|u| u.follow.clone());
        let mut items = vec![ItemStack::EMPTY; 27];
        let mut slots = vec![None; 27];
        for (slot, b) in r
            .bots
            .iter()
            .filter(|b| b.tx.is_some())
            .take(UNFOLLOW_SLOT)
            .enumerate()
        {
            let bedrock = r.recording.info.bedrock.contains(&b.name);
            let mut lore = Vec::new();
            if bedrock {
                lore.push(text(
                    "Bedrock player (not compared with Java Vanilla)",
                    NamedColor::Aqua,
                ));
            }
            let me = following.as_deref() == Some(b.name.as_str());
            lore.push(gray(if me {
                "Following now"
            } else {
                "Click: follow (stays near it)"
            }));
            items[slot] = item(
                "minecraft:player_head",
                1,
                text(
                    if bedrock {
                        format!("{} [Bedrock]", b.name)
                    } else {
                        b.name.clone()
                    },
                    if bedrock {
                        NamedColor::Aqua
                    } else {
                        NamedColor::Yellow
                    },
                ),
                lore,
                me,
            );
            slots[slot] = Some(b.name.clone());
        }
        if following.is_some() {
            items[UNFOLLOW_SLOT] = item(
                "minecraft:barrier",
                1,
                text("Stop following", NamedColor::Yellow),
                vec![],
                false,
            );
        }
        self.open_menu(
            viewer,
            3,
            "Follow a player".to_owned(),
            items,
            Screen::Players { slots },
        );
    }

    fn menu_click(&mut self, viewer: &PlayerEntry, screen: Screen, slot: usize, right: bool) {
        let uuid = viewer.uuid.0;
        match screen {
            Screen::Library { slots } => {
                if let Some(Some(id)) = slots.get(slot) {
                    return self.open_details(viewer, id);
                }
                let sources: Vec<String> = match self.replay_library() {
                    Some(root) => {
                        let mut s: Vec<String> = library(&root)
                            .iter()
                            .map(|(_, dir)| Info::read(dir).source)
                            .collect();
                        s.sort();
                        s.dedup();
                        s
                    }
                    None => Vec::new(),
                };
                let ui = self.replay.viewers.entry(uuid).or_default();
                match slot {
                    PREV_SLOT => ui.page = ui.page.saturating_sub(1),
                    NEXT_SLOT => ui.page += 1,
                    SOURCE_SLOT => {
                        // None, then each source in turn.
                        let at = ui
                            .source
                            .as_ref()
                            .and_then(|s| sources.iter().position(|x| x == s))
                            .map_or(0, |i| i + 1);
                        let n = sources.len() + 1;
                        let next = if right {
                            (at + n - 1) % n
                        } else {
                            (at + 1) % n
                        };
                        ui.source = next.checked_sub(1).map(|i| sources[i].clone());
                        ui.page = 1;
                    }
                    DIVERGENT_SLOT => {
                        ui.divergent = !ui.divergent;
                        ui.page = 1;
                    }
                    STOP_SLOT if self.loaded_id().is_some() => {
                        self.close_menu(viewer);
                        return self.viewer_command(viewer, "stop");
                    }
                    _ => return,
                }
                self.open_library(viewer);
            }
            Screen::Details { id } => match slot {
                LOAD_SLOT => {
                    self.close_menu(viewer);
                    self.viewer_command(viewer, &format!("load {id}"));
                }
                LOAD_DIVERGENCE_SLOT => {
                    let Some(root) = self.replay_library() else {
                        return;
                    };
                    let Some((id, dir)) = Self::replay_find(&root, &id) else {
                        return;
                    };
                    match Recording::load(id.clone(), dir) {
                        Ok(recording) => {
                            let Some(target) = recording.before_divergence() else {
                                return;
                            };
                            self.close_menu(viewer);
                            self.tell(
                                &viewer.name,
                                vec![text(
                                    format!("Loading {id} at {}", clock(target)),
                                    NamedColor::Yellow,
                                )],
                            );
                            self.replay_start(recording, Some(target));
                        }
                        Err(e) => self.tell(
                            &viewer.name,
                            vec![text(format!("Cannot load {id}: {e}"), NamedColor::Red)],
                        ),
                    }
                }
                BACK_SLOT => self.open_library(viewer),
                _ => {}
            },
            Screen::Players { slots } => {
                let target = match slots.get(slot) {
                    Some(Some(name)) => Some(name.clone()),
                    _ if slot == UNFOLLOW_SLOT => None,
                    _ => return,
                };
                self.close_menu(viewer);
                let message = match &target {
                    Some(name) => format!("Following {name}"),
                    None => "Following nobody".to_owned(),
                };
                self.replay.viewers.entry(uuid).or_default().follow = target;
                self.tell(&viewer.name, vec![text(message, NamedColor::Yellow)]);
                self.follow_step(std::slice::from_ref(viewer));
            }
        }
    }

    /// Viewers that follow a recorded player and are far from it move near it, facing it.
    fn follow_step(&mut self, viewers: &[PlayerEntry]) {
        let State::Running(r) = &self.replay.state else {
            return;
        };
        let world = r.world;
        let players = self.global.roster.players.snapshot();
        let mut commands = Vec::new();
        let mut gone = Vec::new();
        for v in viewers {
            let Some(name) = self
                .replay
                .viewers
                .get(&v.uuid.0)
                .and_then(|u| u.follow.clone())
            else {
                continue;
            };
            let bot = r.bots.iter().find(|b| b.name == name && b.tx.is_some());
            let at = bot
                .and_then(|b| players.iter().find(|p| p.uuid.0 == b.uuid))
                .and_then(|p| p.presence.read(u64::MAX));
            let Some(at) = at else {
                if bot.is_none() {
                    gone.push((v.uuid.0, v.name.clone(), name));
                }
                continue;
            };
            let here = (v.world == world)
                .then(|| v.presence.read(u64::MAX))
                .flatten()
                .map(|p| p.eye);
            let (dx, dy, dz) = match here {
                Some(h) => (h.x - at.eye.x, h.y - at.eye.y, h.z - at.eye.z),
                None => (0.0, 100.0, 0.0),
            };
            let distance = (dx * dx + dy * dy + dz * dz).sqrt();
            if distance <= 10.0 {
                continue;
            }
            // Four blocks from it on the line to where the viewer was.
            let (ux, uy, uz) = if here.is_some() && distance > 0.01 {
                (dx / distance, dy / distance, dz / distance)
            } else {
                (0.0, 0.6, -0.8)
            };
            let (x, y, z) = (
                at.eye.x + ux * 4.0,
                at.eye.y + uy * 4.0 - EYE,
                at.eye.z + uz * 4.0,
            );
            commands.push(format!(
                "execute in {DIMENSION} run tp {} {x:.2} {y:.2} {z:.2} facing entity {name} eyes",
                v.name
            ));
        }
        for c in commands {
            self.run_quiet_command(&c);
        }
        for (uuid, viewer, name) in gone {
            if let Some(u) = self.replay.viewers.get_mut(&uuid) {
                u.follow = None;
            }
            self.tell(
                &viewer,
                vec![gray(format!("{name} left the recording: following nobody"))],
            );
            self.replay.dirty = true;
        }
    }
}

/// The play/pause item of the hotbar, by the replay's state and its tick rate's
/// `(frozen, sprinting, speed)`.
fn toggle_item(
    running: Option<&Replay>,
    (frozen, sprinting, speed): (bool, bool, f32),
    at_or_none: &impl Fn() -> Component,
    none: &impl Fn() -> Component,
) -> ItemStack {
    match running {
        Some(r) if r.ended => item(
            PLAY,
            1,
            text("Watch again", NamedColor::Green),
            vec![gray("The recording is over"), at_or_none()],
            false,
        ),
        Some(_) if sprinting => item(
            PAUSE,
            1,
            text("Pause", NamedColor::Gold),
            vec![gray("Seeking"), at_or_none()],
            false,
        ),
        Some(_) if frozen => item(
            PLAY,
            1,
            text("Play", NamedColor::Green),
            vec![gray(format!("Paused, plays at {speed}x")), at_or_none()],
            false,
        ),
        Some(_) => item(
            PAUSE,
            1,
            text("Pause", NamedColor::Gold),
            vec![gray(format!("Playing at {speed}x")), at_or_none()],
            false,
        ),
        None => item(
            PLAY,
            1,
            text("Choose a recording", NamedColor::Green),
            vec![none()],
            false,
        ),
    }
}

/// The divergence item of the hotbar.
fn divergence_item(running: Option<&Replay>, none: &impl Fn() -> Component) -> ItemStack {
    match running.and_then(|r| r.recording.info.divergence) {
        Some(d) => item(
            DIVERGENCE,
            1,
            text("Jump to the divergence", NamedColor::Red),
            vec![
                gray(format!("A check found a divergence at tick {d}")),
                gray(format!(
                    "Click: pause at {}, 5 s before it",
                    clock(before_divergence(d))
                )),
            ],
            true,
        ),
        None => item(
            DIVERGENCE,
            1,
            text("Jump to the divergence", NamedColor::DarkGray),
            vec![match running {
                Some(_) => gray("No divergence is known for it"),
                None => none(),
            }],
            false,
        ),
    }
}

/// The info item of the hotbar.
fn info_item(running: Option<&Replay>, none: &impl Fn() -> Component) -> ItemStack {
    let mut info_lore = match running {
        Some(r) => {
            let i = &r.recording.info;
            vec![
                gray(r.recording.id.clone()),
                gray(format!(
                    "From {} at {} UTC",
                    i.source,
                    i.start.replace('_', " ")
                )),
                gray(format!(
                    "{} player(s){}",
                    i.players.max(1),
                    if i.bedrock.is_empty() {
                        String::new()
                    } else {
                        format!(", {} Bedrock", i.bedrock.len())
                    }
                )),
            ]
        }
        None => vec![none()],
    };
    info_lore.push(gray("Click: details in the chat"));
    item(INFO, 1, text("Info", NamedColor::White), info_lore, false)
}
