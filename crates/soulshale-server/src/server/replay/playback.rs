//! The `/replay` command and the playback of recordings.

use super::super::Server;
use super::{
    Bot, DIMENSION, Discard, EYE, Entry, Info, LISTED, Recording, Replay, State, clock, help,
    library, line, parse_time, prepare_folder, text,
};
use crate::world::WorldId;
use soulshale_protocol::text::{ClickEvent, Component, HoverEvent, NamedColor};
use std::path::{Path, PathBuf};
use std::sync::Arc;

impl Server {
    pub(super) fn replay_library(&self) -> Option<PathBuf> {
        let dir = &self.config.server.debug.replay_library;
        (!dir.is_empty()).then(|| self.dir.join(dir))
    }

    /// Everyone online except the replayed players.
    fn replay_viewers(&self) -> Vec<crate::player_list::PlayerEntry> {
        let bots: Vec<u128> = match &self.replay.state {
            State::Running(r) => r.bots.iter().map(|b| b.uuid).collect(),
            _ => Vec::new(),
        };
        self.global
            .roster
            .players
            .snapshot()
            .into_iter()
            .filter(|p| !bots.contains(&p.uuid.0))
            .collect()
    }

    fn replay_say(&self, message: Component) {
        let viewers = self.replay_viewers();
        let names: Vec<String> = viewers.into_iter().map(|p| p.name).collect();
        let prefixed = line(vec![text("[Replay] ", NamedColor::Gold), message]);
        log::info!("{}", prefixed.plain());
        self.global
            .roster
            .players
            .broadcast_system_to(prefixed, |n| names.iter().any(|v| v == n));
    }

    /// `/soulshale replay <args>` of `source` (a player's name, or `None` for the console).
    pub(crate) fn replay_command(&mut self, args: &str, who: Option<&str>) -> Vec<Component> {
        let Some(root) = self.replay_library() else {
            return vec![text(
                "The replay viewer is off on this server (debug.replay-library).",
                NamedColor::Red,
            )];
        };
        let words: Vec<&str> = args.split_whitespace().collect();
        let err = |s: String| vec![text(s, NamedColor::Red)];
        match words.as_slice() {
            [] | ["help"] => help(),
            ["list", rest @ ..] => {
                let page: usize = rest
                    .first()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(1)
                    .max(1);
                Self::replay_list(&root, page)
            }
            ["load", what] => match Self::replay_find(&root, what) {
                Some((id, dir)) => match Recording::load(id.clone(), dir) {
                    Ok(recording) => {
                        let summary = format!(
                            "Loading {id}: {} player(s), {}{}",
                            recording.info.players.max(1),
                            clock(recording.end()),
                            recording
                                .info
                                .divergence
                                .map(|d| format!(", diverges at tick {d}"))
                                .unwrap_or_default()
                        );
                        self.replay_start(recording, None);
                        vec![text(summary, NamedColor::Yellow)]
                    }
                    Err(e) => err(format!("Cannot load {id}: {e}")),
                },
                None => err(format!("No recording {what} (see /soulshale replay list)")),
            },
            ["play"] => self.replay_control(|server, r| {
                r.pause_at = None;
                server.run_quiet_command("tick unfreeze");
                format!("Playing from {}", clock(r.tick))
            }),
            ["pause"] => self.replay_control(|server, r| {
                server.run_quiet_command("tick freeze");
                format!("Paused at {} (tick {})", clock(r.tick), r.tick)
            }),
            ["speed", x] => match x.trim_end_matches('x').parse::<f32>() {
                Ok(x) if (0.05..=50.0).contains(&x) => self.replay_control(|server, _| {
                    server.run_quiet_command(&format!("tick rate {}", 20.0 * x));
                    format!("Speed {x}x")
                }),
                _ => err("The speed is a number from 0.05 to 50".to_owned()),
            },
            ["seek", to] => {
                let target = match *to {
                    "divergence" | "div" => match &self.replay.state {
                        State::Running(r) => match r.recording.before_divergence() {
                            Some(t) => t,
                            None => return err("No divergence is known for it".to_owned()),
                        },
                        _ => return err("No replay is loaded".to_owned()),
                    },
                    other => match parse_time(other) {
                        Some(t) => t,
                        None => {
                            return err("seek <tick>, seek <mm:ss> or seek divergence".to_owned());
                        }
                    },
                };
                self.replay_seek(target)
            }
            ["follow", name] => {
                let Some(who) = who else {
                    return err("Only players can follow".to_owned());
                };
                let known = matches!(&self.replay.state, State::Running(r)
                    if r.bots.iter().any(|b| b.name == *name && b.tx.is_some()));
                if !known {
                    return err(format!("{name} is not in the replay now"));
                }
                self.run_quiet_command(&format!("gamemode spectator {who}"));
                self.run_quiet_command(&format!("tp {who} {name}"));
                vec![text(format!("Following {name}"), NamedColor::Yellow)]
            }
            ["info"] => self.replay_info(),
            ["stop"] => {
                if matches!(self.replay.state, State::Idle) {
                    return err("No replay is loaded".to_owned());
                }
                self.replay_clear(None);
                self.run_quiet_command("tick rate 20");
                self.run_quiet_command("tick unfreeze");
                vec![text("Replay stopped", NamedColor::Yellow)]
            }
            _ => {
                let mut out = err(format!("Unknown: /soulshale replay {args}"));
                out.extend(help());
                out
            }
        }
    }

    pub(super) fn replay_find(root: &Path, what: &str) -> Option<(String, PathBuf)> {
        let all = library(root);
        if let Ok(n) = what.parse::<usize>()
            && n >= 1
        {
            return all.into_iter().nth(n - 1);
        }
        all.into_iter()
            .find(|(id, _)| id == what || id.ends_with(&format!("-{what}")))
    }

    fn replay_list(root: &Path, page: usize) -> Vec<Component> {
        let all = library(root);
        if all.is_empty() {
            return vec![text(
                "The library holds no recordings yet",
                NamedColor::Gray,
            )];
        }
        let pages = all.len().div_ceil(LISTED);
        let mut out = vec![text(
            format!(
                "Recordings (page {page} of {pages}; source server, start UTC, players, length, \
                 packets, replay result):"
            ),
            NamedColor::Gold,
        )];
        for (i, (id, dir)) in all
            .iter()
            .enumerate()
            .skip((page - 1) * LISTED)
            .take(LISTED)
        {
            let info = Info::read(dir);
            let verdict = match (&info.verdict, info.divergence) {
                (_, Some(d)) => text(format!(" diverges at tick {d}"), NamedColor::Red),
                (Some(v), None) => text(format!(" {v}"), NamedColor::Green),
                (None, None) => text(" not replayed yet", NamedColor::DarkGray),
            };
            let mut parts = vec![
                text(format!(" {}. ", i + 1), NamedColor::Gray),
                text(
                    format!("{} {}", info.source, info.start.replace('_', " ")),
                    NamedColor::Yellow,
                ),
                text(
                    format!(
                        "  {} pl{}, {}, {} pk",
                        info.players,
                        if info.bedrock.is_empty() {
                            String::new()
                        } else {
                            format!(" ({} Bedrock)", info.bedrock.len())
                        },
                        clock(info.ticks),
                        info.packets
                    ),
                    NamedColor::White,
                ),
                verdict,
            ];
            if info.marked {
                parts.push(text(" [marked]", NamedColor::LightPurple));
            }
            let command = format!("/soulshale replay load {}", i + 1);
            out.push(
                line(parts)
                    .click(ClickEvent::RunCommand(command.clone()))
                    .hover(HoverEvent::ShowText(Component::text(format!(
                        "{command}\n{id}"
                    )))),
            );
        }
        if page < pages {
            out.push(text(
                format!(" More: /soulshale replay list {}", page + 1),
                NamedColor::Gray,
            ));
        }
        out
    }

    fn replay_info(&self) -> Vec<Component> {
        let (recording, state) = match &self.replay.state {
            State::Idle => return vec![text("No replay is loaded", NamedColor::Gray)],
            State::Clearing { .. } => return vec![text("The last replay ends", NamedColor::Gray)],
            State::Opening { recording, .. } => (recording, "loading".to_owned()),
            State::Running(r) => {
                let rate = self.global.ticking.tick_rate();
                let state = if r.ended {
                    "finished".to_owned()
                } else if rate.is_sprinting() {
                    "seeking".to_owned()
                } else if rate.is_frozen() {
                    "paused".to_owned()
                } else {
                    format!("playing at {}x", rate.tick_rate() / 20.0)
                };
                let players: Vec<String> = r
                    .bots
                    .iter()
                    .filter(|b| b.tx.is_some())
                    .map(|b| {
                        if r.recording.info.bedrock.contains(&b.name) {
                            format!("{} (Bedrock)", b.name)
                        } else {
                            b.name.clone()
                        }
                    })
                    .collect();
                (
                    &r.recording,
                    format!(
                        "{state}, at {} (tick {}), in it now: {}",
                        clock(r.tick),
                        r.tick,
                        if players.is_empty() {
                            "nobody".to_owned()
                        } else {
                            players.join(", ")
                        }
                    ),
                )
            }
        };
        let info = &recording.info;
        let mut out = vec![
            text(format!("Recording {}", recording.id), NamedColor::Gold),
            text(
                format!(
                    " From {} at {} UTC: {} player(s), {} long, {} packets",
                    info.source,
                    info.start.replace('_', " "),
                    info.players,
                    clock(recording.end()),
                    info.packets
                ),
                NamedColor::White,
            ),
            text(format!(" Now: {state}"), NamedColor::Yellow),
        ];
        if !info.bedrock.is_empty() {
            out.push(text(
                format!(
                    " Bedrock players (through the Bedrock frontend, not compared with Java \
                     Vanilla): {}",
                    info.bedrock.join(", ")
                ),
                NamedColor::Aqua,
            ));
        }
        match (info.divergence, &info.verdict) {
            (Some(d), v) => out.push(
                text(
                    format!(
                        " Check: diverges at tick {d}{} (seek divergence: {})",
                        v.as_deref().map(|v| format!(" - {v}")).unwrap_or_default(),
                        clock(recording.before_divergence().unwrap_or(0))
                    ),
                    NamedColor::Red,
                )
                .click(ClickEvent::RunCommand(
                    "/soulshale replay seek divergence".to_owned(),
                )),
            ),
            (None, Some(v)) => out.push(text(format!(" Check: {v}"), NamedColor::Green)),
            (None, None) => {}
        }
        if info.marked {
            out.push(text(" Marked for review", NamedColor::LightPurple));
        }
        out
    }

    /// Runs `f` on the running replay.
    fn replay_control(
        &mut self,
        f: impl FnOnce(&mut Server, &mut Replay) -> String,
    ) -> Vec<Component> {
        let State::Running(mut replay) = std::mem::take(&mut self.replay.state) else {
            let state = std::mem::take(&mut self.replay.state);
            let loading = !matches!(state, State::Idle);
            self.replay.state = state;
            return vec![text(
                if loading {
                    "The replay is still loading"
                } else {
                    "No replay is loaded (/soulshale replay list)"
                },
                NamedColor::Red,
            )];
        };
        let message = f(self, &mut replay);
        self.replay.state = State::Running(replay);
        vec![text(message, NamedColor::Yellow)]
    }

    fn replay_seek(&mut self, target: u64) -> Vec<Component> {
        let State::Running(replay) = &mut self.replay.state else {
            return vec![text("No replay is loaded", NamedColor::Red)];
        };
        let target = target.min(replay.recording.end());
        if target >= replay.tick {
            let ticks = target - replay.tick;
            replay.pause_at = Some(target);
            if ticks > 0 {
                self.run_quiet_command("tick unfreeze");
                self.run_quiet_command(&format!("tick sprint {ticks}"));
            } else {
                self.run_quiet_command("tick freeze");
            }
        } else {
            let recording = replay.recording.clone();
            self.replay_start(recording, Some(target));
        }
        vec![text(
            format!("Seeking to {} (tick {target})", clock(target)),
            NamedColor::Yellow,
        )]
    }

    /// Loads `recording` (after the replay that runs has ended), then sprints to `seek`.
    pub(super) fn replay_start(&mut self, recording: Recording, seek: Option<u64>) {
        if seek.is_none() {
            self.replay.resume = false;
        }
        // Nothing ticks in the replay world before its tick 0.
        self.run_quiet_command("tick freeze");
        self.replay_clear(Some((recording, seek)));
    }

    /// Ends the replay that runs: its players leave, viewers go back to the overworld; then
    /// `next` loads.
    fn replay_clear(&mut self, next: Option<(Recording, Option<u64>)>) {
        let viewers = self.replay_viewers();
        self.replay.dirty = true;
        // Loading the same recording again (seek back): the viewers come back where they were.
        self.replay.keep.clear();
        let same = match (&self.replay.state, &next) {
            (State::Running(r), Some((n, _))) => r.recording.id == n.id,
            _ => false,
        };
        if let (true, State::Running(r)) = (same, &self.replay.state) {
            for v in viewers.iter().filter(|v| v.world == r.world) {
                if let Some(at) = v.presence.read(u64::MAX) {
                    let at = [at.eye.x, at.eye.y - EYE, at.eye.z];
                    self.replay.keep.push((v.name.clone(), at));
                }
            }
        }
        let world = match std::mem::take(&mut self.replay.state) {
            State::Running(r) => Some(r.world),
            State::Opening { world, .. } => Some(world),
            State::Clearing { world, .. } => Some(world),
            State::Idle => self.global.world.dimensions.world(DIMENSION),
        };
        match world.filter(|&w| self.global.world.dimensions.is_loaded(w)) {
            Some(world) => {
                for viewer in viewers {
                    if viewer.world == world {
                        self.run_quiet_command(&format!(
                            "execute in minecraft:overworld run tp {} ~ ~ ~",
                            viewer.name
                        ));
                    }
                }
                self.replay.state = State::Clearing {
                    world,
                    next,
                    ticks: 0,
                };
            }
            None => {
                if let Some((recording, seek)) = next {
                    self.replay_open(recording, seek);
                }
            }
        }
    }

    fn replay_open(&mut self, recording: Recording, seek: Option<u64>) {
        let opened = prepare_folder(self, &recording).and_then(|spec| {
            self.open_world_in_background(&spec, false)
                .map_err(|e| e.to_string())
        });
        match opened {
            Ok(world) => {
                self.replay.state = State::Opening {
                    recording,
                    world,
                    seek,
                }
            }
            Err(e) => {
                log::error!("Cannot open the replay of {}: {e}", recording.id);
                self.replay_say(text(
                    format!("Cannot load {}: {e}", recording.id),
                    NamedColor::Red,
                ));
            }
        }
    }

    /// One server tick of the viewer (after the global phase, before the worlds tick).
    pub(crate) fn tick_replay(&mut self) {
        if self.global.diagnostics.replay_guard.is_some() {
            self.tick_viewers();
        }
        match std::mem::take(&mut self.replay.state) {
            State::Idle => {}
            State::Clearing { world, next, ticks } => {
                let occupied = self
                    .global
                    .roster
                    .players
                    .snapshot()
                    .iter()
                    .any(|p| p.world == world);
                if occupied && ticks < 200 {
                    self.replay.state = State::Clearing {
                        world,
                        next,
                        ticks: ticks + 1,
                    };
                    return;
                }
                if let Err(e) = self.unload_world(world, false) {
                    log::warn!("The replay world stays loaded: {e}");
                }
                if let Some((recording, seek)) = next {
                    self.replay_open(recording, seek);
                }
            }
            State::Opening {
                recording,
                world,
                seek,
            } => {
                if !self.global.world.dimensions.is_loaded(world) {
                    self.replay.state = State::Opening {
                        recording,
                        world,
                        seek,
                    };
                    return;
                }
                self.replay_begin(recording, world, seek);
            }
            State::Running(mut replay) => {
                if self.global.ticking.tick_rate().runs_normally() && !replay.ended {
                    self.replay_step(&mut replay);
                }
                self.replay.state = State::Running(replay);
            }
        }
    }

    /// The replay world is open: the recorded weather and time, the viewers into it.
    fn replay_begin(&mut self, recording: Recording, world: WorldId, seek: Option<u64>) {
        let meta = &recording.meta;
        let weather = meta["weather"]
            .as_str()
            .filter(|w| matches!(*w, "rain" | "thunder"))
            .unwrap_or("clear");
        let difficulty = meta["difficulty"].as_str().unwrap_or("normal").to_owned();
        let time = meta["day_time"].as_i64().unwrap_or(0);
        let start = recording.entries.iter().find_map(|e| match e {
            Entry::Join { pos, .. } => Some(*pos),
            _ => None,
        });
        for command in [
            format!("execute in {DIMENSION} run weather {weather}"),
            format!(
                "execute in {DIMENSION} run time set {}",
                time.rem_euclid(24_000 * 8)
            ),
            format!("difficulty {difficulty}"),
        ] {
            self.run_quiet_command(&command);
        }
        let keep = std::mem::take(&mut self.replay.keep);
        if let Some([x, y, z]) = start {
            for viewer in self.ui_viewers() {
                self.run_quiet_command(&format!("gamemode creative {}", viewer.name));
                let [x, y, z] = keep
                    .iter()
                    .find(|(n, _)| *n == viewer.name)
                    .map_or([x, y + 3.0, z], |(_, at)| *at);
                self.run_quiet_command(&format!(
                    "execute in {DIMENSION} run tp {} {x} {y} {z}",
                    viewer.name
                ));
            }
        }
        self.replay.dirty = true;
        let id = recording.id.clone();
        let mut replay = Replay {
            recording,
            world,
            tick: 0,
            next: 0,
            bots: Vec::new(),
            pause_at: None,
            ended: false,
        };
        match seek {
            Some(target) if target > 0 => {
                replay.pause_at = Some(target);
                self.run_quiet_command("tick unfreeze");
                self.run_quiet_command(&format!("tick sprint {target}"));
                self.replay_say(text(
                    format!("{id} loaded, seeking to {}", clock(target)),
                    NamedColor::Yellow,
                ));
            }
            _ => self.replay_say(
                text(
                    format!("{id} loaded, paused at the start. /soulshale replay play"),
                    NamedColor::Yellow,
                )
                .click(ClickEvent::RunCommand("/soulshale replay play".to_owned())),
            ),
        }
        self.replay.state = State::Running(replay);
    }

    /// Plays the recorded tick `replay.tick` (the order of `cargo xtask parity replay`: joins, the clients'
    /// teleport answers and loaded reports, then the tick's commands and packets).
    fn replay_step(&mut self, replay: &mut Replay) {
        let tick = replay.tick;
        let first = replay.next;
        let mut last = first;
        while replay
            .recording
            .entries
            .get(last)
            .is_some_and(|e| e.tick() == tick)
        {
            last += 1;
        }
        replay.next = last;
        let entries = &replay.recording.entries[first..last];
        for entry in entries {
            if let Entry::Join {
                name,
                pos,
                rot,
                game_mode,
                food,
                inventory,
                ..
            } = entry
            {
                let bot =
                    self.replay_join(replay.world, name, *pos, *rot, game_mode, *food, inventory);
                replay.bots.retain(|b| b.name != *name);
                replay.bots.push(bot);
            }
        }
        // The clients' side, in the world: teleport answers, loaded reports, packets.
        let bots: Vec<(String, u128, Arc<soulshale_protocol::InboundSender>, bool)> = replay
            .bots
            .iter_mut()
            .filter_map(|b| {
                let tx = b.tx.clone()?;
                let first = !std::mem::replace(&mut b.loaded, true);
                Some((b.name.clone(), b.uuid, tx, first))
            })
            .collect();
        let packets: Vec<(String, String, Vec<u8>, Option<String>)> = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Packet {
                    player,
                    packet,
                    data,
                    target,
                    ..
                } => Some((player.clone(), packet.clone(), data.clone(), target.clone())),
                _ => None,
            })
            .collect();
        if !bots.is_empty() {
            self.run_in_world(
                replay.world,
                Box::new(move |w: &mut crate::world::ServerWorld| client_side(w, &bots, &packets)),
            );
        }
        // Recorded commands run as their bot in the replay world, at most at the game master
        // level, and only those a recording keeps (a file from elsewhere may hold anything).
        let commands: Vec<(u128, String)> = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Command {
                    player, command, ..
                } if crate::session_recording::kept_command(command) => replay
                    .bots
                    .iter()
                    .find(|b| b.name == *player && b.tx.is_some())
                    .map(|b| (b.uuid, command.clone())),
                _ => None,
            })
            .collect();
        if !commands.is_empty() {
            let global = Arc::clone(&self.global);
            self.run_in_world(
                replay.world,
                Box::new(move |w: &mut crate::world::ServerWorld| {
                    for (bot, command) in &commands {
                        crate::commands::run_replay_command(w, &global.parts(), *bot, command);
                    }
                }),
            );
        }
        for entry in entries {
            if let Entry::Leave { name, .. } = entry {
                // The player's queue closes: the server removes it like a disconnect.
                if let Some(b) = replay.bots.iter_mut().find(|b| b.name == *name) {
                    b.tx = None;
                }
            }
        }
        replay.tick += 1;
        if replay.pause_at == Some(replay.tick) {
            replay.pause_at = None;
            if std::mem::take(&mut self.replay.resume) {
                self.replay_say(text(
                    format!("Playing from {}", clock(replay.tick)),
                    NamedColor::Yellow,
                ));
            } else {
                self.run_quiet_command("tick freeze");
                self.replay_say(text(
                    format!("Paused at {} (tick {})", clock(replay.tick), replay.tick),
                    NamedColor::Yellow,
                ));
            }
            self.replay.dirty = true;
        }
        if replay.tick > replay.recording.end() {
            replay.ended = true;
            self.replay.dirty = true;
            self.run_quiet_command("tick freeze");
            self.replay_say(text(
                "The recording is over. /soulshale replay seek 0 to watch it again",
                NamedColor::Yellow,
            ));
        }
    }

    /// A recorded player joins the replay world like a player with saved data.
    #[allow(clippy::too_many_arguments, reason = "one parameter per field")]
    fn replay_join(
        &mut self,
        world: WorldId,
        name: &str,
        pos: [f64; 3],
        rot: [f32; 2],
        game_mode: &str,
        food: Option<i32>,
        inventory: &[(usize, String, i32)],
    ) -> Bot {
        let uuid = soulshale_protocol::types::Uuid::offline(&format!("replay-{name}")).0;
        if let Some(guard) = &self.global.diagnostics.replay_guard {
            guard.add_bot(uuid);
        }
        let (tx, inbound) = soulshale_protocol::inbound_queue(4096);
        let mode = match game_mode {
            "creative" => 1,
            "adventure" => 2,
            "spectator" => 3,
            _ => 0,
        };
        let arrival = crate::players::Arrival {
            uuid,
            profile: soulshale_game::player::GameProfile {
                name: name.to_owned(),
                properties: Vec::new(),
            },
            client: soulshale_game::player::ClientInformation {
                // Every skin layer shown.
                model_customisation: 0x7F,
                ..soulshale_game::player::ClientInformation::default()
            },
            game_mode: soulshale_config::GameMode::Survival,
            sink: Arc::new(Discard),
            inbound,
            memory_connection: true,
            virtual_connection: true,
            saved: Some(soulshale_storage::player_data::PlayerData {
                pos,
                rotation: rot,
                on_ground: false,
                dimension: DIMENSION.to_owned(),
                game_mode: mode,
                other: soulshale_nbt::Compound::new(),
            }),
            stats: None,
            advancements: None,
            address: "replay".to_owned(),
            inbox: Arc::default(),
            transferred: false,
            details: None,
            spawn_at: None,
        };
        self.place_new_player(arrival, std::net::SocketAddr::from(([127, 0, 0, 1], 0)));
        let inventory = inventory.to_vec();
        self.run_in_world(
            world,
            Box::new(move |w: &mut crate::world::ServerWorld| {
                let level = w.level_mut();
                let Some(id) = level.entities.player_by_uuid(uuid) else {
                    return;
                };
                if let Some(p) = level.entities.player_mut(id) {
                    for (slot, item, count) in &inventory {
                        if let (Some(item), Some(s)) = (
                            soulshale_data::item::ItemId::by_name(item),
                            p.inventory.get_mut(*slot),
                        ) {
                            *s = soulshale_game::item::ItemStack::new(item.0, *count);
                        }
                    }
                    if let Some(food) = food {
                        p.survival.food.food_level = food;
                    }
                }
            }),
        );
        Bot {
            name: name.to_owned(),
            uuid,
            tx: Some(Arc::new(tx)),
            loaded: false,
        }
    }
}

/// The replayed clients of one tick in the replay world: each answers the teleport the server
/// waits for, reports the world loaded in its first tick, then sends its recorded packets.
fn client_side(
    w: &mut crate::world::ServerWorld,
    bots: &[(String, u128, Arc<soulshale_protocol::InboundSender>, bool)],
    packets: &[(String, String, Vec<u8>, Option<String>)],
) {
    use soulshale_protocol::packets::play::serverbound::{AcceptTeleportation, PlayerLoaded};
    use soulshale_protocol::sets::ServerboundPlay;
    let level = w.level_mut();
    let send = |tx: &soulshale_protocol::InboundSender, packet| {
        tx.try_send(soulshale_protocol::Inbound { seq: 0, packet });
    };
    for (_, uuid, tx, first) in bots {
        let Some(id) = level.entities.player_by_uuid(*uuid) else {
            continue;
        };
        let pending = level
            .entities
            .player(id)
            .and_then(|p| p.connection.movement.pending_teleport());
        let rot = level.entities.store.get(id).map(|e| e.rot());
        if let (Some((teleport, to)), Some(rot)) = (pending, rot) {
            send(
                tx,
                ServerboundPlay::AcceptTeleportation(AcceptTeleportation {
                    id: teleport,
                    x: to.x,
                    y: to.y,
                    z: to.z,
                    y_rot: rot.y_rot,
                    x_rot: rot.x_rot,
                }),
            );
        }
        if *first {
            send(tx, ServerboundPlay::PlayerLoaded(PlayerLoaded));
        }
    }
    for (player, name, data, target) in packets {
        let Some((_, _, tx, _)) = bots.iter().find(|b| b.0 == *player) else {
            continue;
        };
        if let Some(id) = bots
            .iter()
            .find(|b| b.0 == *player)
            .and_then(|b| level.entities.player_by_uuid(b.1))
            && let Some(p) = level.entities.player_mut(id)
        {
            p.connection.movement.mark_client_loaded();
        }
        let Some(packet_id) = soulshale_protocol::ids::play::serverbound::NAMES
            .iter()
            .position(|n| n.strip_prefix("minecraft:").unwrap_or(n) == name)
            .and_then(|i| i32::try_from(i).ok())
        else {
            continue;
        };
        let target = target.as_deref().map(|t| {
            let uuid = match t.strip_prefix("uuid:") {
                Some(hex) => u128::from_str_radix(hex, 16).unwrap_or(0),
                None => bots.iter().find(|b| b.0 == t).map_or(0, |b| b.1),
            };
            let network_id = level
                .entities
                .store
                .by_uuid(uuid)
                .and_then(|id| level.entities.store.get(id).map(|e| e.network_id().0))
                .unwrap_or(-1);
            (network_id, uuid)
        });
        let mut bytes = Vec::with_capacity(data.len() + 5);
        soulshale_protocol::codec::write_varint(&mut bytes, packet_id);
        match target {
            None => bytes.extend_from_slice(data),
            Some((_, uuid)) if name == "spectator_action" => {
                bytes.extend_from_slice(&uuid.to_be_bytes());
            }
            Some((network_id, _)) => {
                // The recorded body starts with the zeroed VarInt of the target.
                let skip = data.iter().position(|b| b & 0x80 == 0).unwrap_or(0);
                soulshale_protocol::codec::write_varint(&mut bytes, network_id);
                bytes.extend_from_slice(data.get(skip + 1..).unwrap_or(&[]));
            }
        }
        if let Ok(packet) = ServerboundPlay::decode(&bytes) {
            send(tx, packet);
        }
    }
}
