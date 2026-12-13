//! The survival commands: `time` on the world clocks, `weather`, `gamerule` and `kill`.

use soulshale_command::error::{Arg as ErrArg, CommandError};
use soulshale_game::survival::clock::MoveResult;
use soulshale_game::survival::rules::{Rule, RuleType};
use soulshale_game::survival::weather::{RAIN_DELAY, RAIN_DURATION, THUNDER_DURATION, sample};
use soulshale_protocol::text::{Arg, Component};

use super::Env;
use super::select::Target;
use super::source::CommandSource;
use crate::global::Global;
use crate::survival::{broadcast_all, clock_update, full_time_sync};

fn error(key: &'static str, args: Vec<ErrArg>) -> CommandError {
    CommandError::new(key, args)
}

/// `TimeCommand.wrapTime`.
fn wrap_time(ticks: i64) -> i32 {
    i32::try_from(ticks % i64::from(i32::MAX)).unwrap_or(0)
}

/// The clock a `time` command works on: `of <clock>` or the default clock of the source's
/// dimension (`getDefaultClock`).
pub(crate) fn clock(
    source: &CommandSource,
    global: &Global,
    named: Option<&str>,
) -> Result<(usize, String), CommandError> {
    let level = &global.world.level;
    if let Some(name) = named {
        let id = if name.contains(':') {
            name.to_owned()
        } else {
            format!("minecraft:{name}")
        };
        level
            .clocks()
            .index(&id)
            .map(|i| (i, id.clone()))
            .ok_or_else(|| {
                error(
                    "argument.resource.not_found",
                    vec![
                        ErrArg::Str(id),
                        ErrArg::Str("minecraft:world_clock".to_owned()),
                    ],
                )
            })
    } else {
        let dimension = global.world.dimensions.name_or_overworld(source.world);
        let clock = global.world.dimensions.default_clock(source.world);
        match clock {
            Some(i) => {
                let id = level
                    .clocks()
                    .clocks
                    .get(i)
                    .map(|c| c.id.clone())
                    .unwrap_or_default();
                Ok((i, id))
            }
            None => Err(error(
                "commands.time.no_default_clock",
                vec![ErrArg::Str(dimension.to_owned())],
            )),
        }
    }
}

/// Sends the changed clock to all players (`modifyClock`).
pub(crate) fn clock_changed(global: &Global, clock: usize) {
    crate::survival::broadcast_time(global, &clock_update(&global.world.level, clock));
}

/// `TIME_SKIP` (Bukkit's `TimeSkipEvent`, reason `COMMAND`) of `ticks`: the ticks to skip
/// (`None` when a plugin cancelled it).
fn time_skip_event(source: &CommandSource, global: &Global, ticks: i64) -> Option<i64> {
    if !global
        .plugin
        .plugins
        .wants(soulshale_abi::events::event::TIME_SKIP)
    {
        return Some(ticks);
    }
    let mut ev = soulshale_game::hooks::Event {
        value: ticks,
        cause: soulshale_abi::events::time_skip_reason::COMMAND,
        ..soulshale_game::hooks::Event::new(soulshale_game::hooks::EventKind::TimeSkip)
    };
    crate::plugins::fire_detached(global, source.world, &mut ev);
    (!ev.cancelled).then_some(ev.value)
}

/// `time set <time>`.
pub(crate) fn time_set(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
    ticks: i32,
) -> Result<i32, CommandError> {
    {
        let clocks = global.world.level.clocks();
        let current = clocks.clocks.get(clock).map_or(0, |c| c.total_ticks);
        if current == i64::from(ticks) {
            return Err(error(
                "commands.time.set.already_at_time",
                vec![ErrArg::Str(name), ErrArg::Int(ticks)],
            ));
        }
        drop(clocks);
        let Some(skip) = time_skip_event(source, global, i64::from(ticks) - current) else {
            return Ok(0);
        };
        global
            .world
            .level
            .clocks()
            .set_total_ticks(clock, current.saturating_add(skip));
    }
    clock_changed(global, clock);
    source.send_success(
        global,
        Component::translatable_args(
            "commands.time.set.absolute",
            vec![Arg::String(name), Arg::Long(i64::from(ticks))],
        ),
        true,
    );
    Ok(ticks)
}

/// `time add <time>`.
pub(crate) fn time_add(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
    ticks: i32,
) -> i32 {
    let Some(skip) = time_skip_event(source, global, i64::from(ticks)) else {
        return 0;
    };
    let ticks = i32::try_from(skip).unwrap_or(ticks);
    let total = {
        let mut clocks = global.world.level.clocks();
        clocks.add_ticks(clock, ticks);
        clocks.clocks.get(clock).map_or(0, |c| c.total_ticks)
    };
    clock_changed(global, clock);
    source.send_success(
        global,
        Component::translatable_args(
            "commands.time.set.absolute",
            vec![Arg::String(name), Arg::Long(total)],
        ),
        true,
    );
    wrap_time(total)
}

/// `time set <timemarker>`.
pub(crate) fn time_set_marker(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
    marker: &str,
) -> Result<i32, CommandError> {
    let marker = if marker.contains(':') {
        marker.to_owned()
    } else {
        format!("minecraft:{marker}")
    };
    let (result, before, mut total) = {
        let mut clocks = global.world.level.clocks();
        let before = clocks.clocks.get(clock).map_or(0, |c| c.total_ticks);
        let result = clocks.move_to_marker(clock, &marker);
        (
            result,
            before,
            clocks.clocks.get(clock).map_or(0, |c| c.total_ticks),
        )
    };
    // Paper's `TimeSkipEvent` of the move: cancelled, the clock stays; changed, it moves by the
    // plugin's amount.
    if matches!(result, MoveResult::Moved) {
        let moved = total.saturating_sub(before);
        let skip = time_skip_event(source, global, moved).unwrap_or(0);
        if skip != moved {
            total = before.saturating_add(skip);
            global.world.level.clocks().set_total_ticks(clock, total);
        }
    }
    // `ServerClockManager.modifyClock` sends the clock whatever the marker did.
    clock_changed(global, clock);
    match result {
        MoveResult::NoTimeMarkerFound => Err(error(
            "commands.time.no_time_marker_found",
            vec![ErrArg::Str(marker), ErrArg::Str(name)],
        )),
        MoveResult::NotMoved => Err(error(
            "commands.time.set.already_at_time_marker",
            vec![ErrArg::Str(name), ErrArg::Str(marker)],
        )),
        MoveResult::Moved => {
            source.send_success(
                global,
                Component::translatable_args(
                    "commands.time.set.time_marker",
                    vec![Arg::String(name), Arg::String(marker)],
                ),
                true,
            );
            Ok(wrap_time(total))
        }
    }
}

/// `time pause` and `time resume`.
pub(crate) fn time_pause(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
    paused: bool,
) -> Result<i32, CommandError> {
    {
        let mut clocks = global.world.level.clocks();
        let Some(c) = clocks.clocks.get_mut(clock) else {
            return Ok(0);
        };
        if c.paused == paused {
            let key = if paused {
                "commands.time.pause.already_paused"
            } else {
                "commands.time.pause.already_running"
            };
            return Err(error(key, vec![ErrArg::Str(name)]));
        }
        c.paused = paused;
    }
    clock_changed(global, clock);
    let key = if paused {
        "commands.time.pause"
    } else {
        "commands.time.resume"
    };
    source.send_success(
        global,
        Component::translatable_args(key, vec![Arg::String(name)]),
        true,
    );
    Ok(1)
}

/// `time rate <rate>`.
pub(crate) fn time_rate(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
    rate: f32,
) -> Result<i32, CommandError> {
    {
        let mut clocks = global.world.level.clocks();
        let Some(c) = clocks.clocks.get_mut(clock) else {
            return Ok(0);
        };
        if c.rate == rate {
            return Err(error(
                "commands.time.rate.already_same",
                vec![ErrArg::Str(name), ErrArg::Float(rate)],
            ));
        }
        c.rate = rate;
    }
    clock_changed(global, clock);
    source.send_success(
        global,
        Component::translatable_args(
            "commands.time.rate",
            vec![Arg::String(name), Arg::Float(rate)],
        ),
        true,
    );
    Ok(1)
}

/// `time query time`.
pub(crate) fn time_query(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
) -> i32 {
    let total = global
        .world
        .level
        .clocks()
        .clocks
        .get(clock)
        .map_or(0, |c| c.total_ticks);
    source.send_success(
        global,
        Component::translatable_args(
            "commands.time.query.absolute",
            vec![Arg::String(name), Arg::Long(total)],
        ),
        false,
    );
    wrap_time(total)
}

/// `time query <timeline> [repetition]`.
pub(crate) fn time_timeline(
    source: &CommandSource,
    global: &Global,
    (clock, name): (usize, String),
    timeline: &str,
    repetition: bool,
) -> Result<i32, CommandError> {
    let timeline = if timeline.contains(':') {
        timeline.to_owned()
    } else {
        format!("minecraft:{timeline}")
    };
    let value = {
        let clocks = global.world.level.clocks();
        let Some(info) = clocks.timeline(&timeline) else {
            return Err(error(
                "argument.resource.not_found",
                vec![
                    ErrArg::Str(timeline),
                    ErrArg::Str("minecraft:timeline".to_owned()),
                ],
            ));
        };
        if info.clock != clock {
            return Err(error(
                "commands.time.wrong_timeline_for_clock",
                vec![ErrArg::Str(timeline), ErrArg::Str(name)],
            ));
        }
        let total = clocks.clocks.get(clock).map_or(0, |c| c.total_ticks);
        if repetition {
            info.period_count(total)
        } else {
            info.current_ticks(total)
        }
    };
    let key = if repetition {
        "commands.time.query.timeline.repetitions"
    } else {
        "commands.time.query.timeline"
    };
    source.send_success(
        global,
        Component::translatable_args(key, vec![Arg::String(timeline), Arg::Long(value)]),
        false,
    );
    Ok(wrap_time(value))
}

/// The kinds of `weather`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Weather {
    Clear,
    Rain,
    Thunder,
}

/// `weather clear|rain|thunder [<duration>]` (`setWeatherParameters`).
pub(crate) fn weather(
    source: &CommandSource,
    env: &mut super::Env<'_>,
    kind: Weather,
    duration: Option<i32>,
) -> i32 {
    let global = env.global;
    let key = match kind {
        Weather::Clear => "commands.weather.set.clear",
        Weather::Rain => "commands.weather.set.rain",
        Weather::Thunder => "commands.weather.set.thunder",
    };
    // `getDuration`: the default distribution draws from the source level's random.
    let range = match kind {
        Weather::Clear => RAIN_DELAY,
        Weather::Rain => RAIN_DURATION,
        Weather::Thunder => THUNDER_DURATION,
    };
    let ticks =
        duration.or_else(|| (source.world == env.world).then(|| sample(range, env.level.random())));
    let before = global.world.level.weather().clone();
    set_weather(global, kind, ticks);
    weather_command_event(source, global, &before);
    source.send_success(global, Component::translatable(key, vec![]), true);
    duration.unwrap_or(-1)
}

/// Bukkit's `WeatherChangeEvent` and `ThunderChangeEvent` (cause `COMMAND`) of `weather`,
/// fired after the change as Paper's `setRaining` and `setThundering` do: cancelled, the old
/// weather comes back.
fn weather_command_event(
    source: &CommandSource,
    global: &Global,
    before: &soulshale_game::survival::weather::WeatherData,
) {
    if !global
        .plugin
        .plugins
        .wants(soulshale_abi::events::event::WEATHER_CHANGE)
    {
        return;
    }
    let (raining, thundering) = {
        let now = global.world.level.weather();
        (now.raining, now.thundering)
    };
    if (raining, thundering) == (before.raining, before.thundering) {
        return;
    }
    let mut ev = soulshale_game::hooks::Event {
        cause: crate::survival::weather_code(raining, thundering),
        extra: i64::from(crate::survival::weather_code(
            before.raining,
            before.thundering,
        )),
        value: i64::from(soulshale_abi::events::weather_cause::COMMAND),
        flags: crate::survival::thunder_bits(before.thundering, thundering),
        ..soulshale_game::hooks::Event::new(soulshale_game::hooks::EventKind::WeatherChange)
    };
    crate::plugins::fire_detached(global, source.world, &mut ev);
    if ev.cancelled {
        *global.world.level.weather() = before.clone();
    }
}

/// `setWeatherParameters` as `/weather` sets them: `None` samples Vanilla's duration.
pub(crate) fn set_weather(global: &Global, kind: Weather, duration: Option<i32>) {
    let mut random =
        soulshale_base::random::LegacyRandom::new(global.world.level.game_time() ^ 0x5DEE_CE66);
    let mut sampled = |range| duration.unwrap_or_else(|| sample(range, &mut random));
    let mut data = global.world.level.weather();
    match kind {
        Weather::Clear => data.set(sampled(RAIN_DELAY), 0, false, false),
        Weather::Rain => data.set(0, sampled(RAIN_DURATION), true, false),
        Weather::Thunder => data.set(0, sampled(THUNDER_DURATION), true, true),
    }
}

/// `gamerule <rule>`.
pub(crate) fn game_rule_query(source: &CommandSource, global: &Global, rule: Rule) -> i32 {
    let value = global.world.level.rules().get(rule);
    let info = rule.info();
    source.send_success(
        global,
        Component::translatable_args(
            "commands.gamerule.query",
            vec![
                Arg::String(info.name.to_owned()),
                Arg::String(rule.serialize(value)),
            ],
        ),
        false,
    );
    value
}

/// `gamerule <rule> <value>` and the rule's side effects (`onGameRuleChanged`).
pub(crate) fn game_rule_set(
    source: &CommandSource,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    rule: Rule,
    value: i32,
) -> Result<i32, CommandError> {
    let info = rule.info();
    let mut value = match info.kind {
        RuleType::Bool => i32::from(value != 0),
        RuleType::Int { .. } => value,
    };
    // `GAME_RULE_CHANGE` (Paper's `WorldGameRuleChangeEvent`): cancelled, nothing changes; a
    // plugin may set another value.
    if global
        .plugin
        .plugins
        .wants(soulshale_abi::events::event::GAME_RULE_CHANGE)
    {
        let player = match &source.kind {
            crate::commands::source::SourceKind::Player { uuid, .. } => *uuid,
            _ => 0,
        };
        let key = if info.name.contains(':') {
            info.name.to_owned()
        } else {
            format!("minecraft:{}", info.name)
        };
        let mut ev = soulshale_game::hooks::Event {
            player,
            key,
            text: rule.serialize(value),
            ..soulshale_game::hooks::Event::new(soulshale_game::hooks::EventKind::GameRuleChange)
        };
        crate::plugins::fire_detached(global, source.world, &mut ev);
        if ev.cancelled {
            return Ok(0);
        }
        if let Some(text) = &ev.text_out {
            let text = text.as_str().trim();
            value = match info.kind {
                RuleType::Bool => i32::from(text.eq_ignore_ascii_case("true")),
                RuleType::Int { .. } => text.parse().unwrap_or(value),
            };
        }
    }
    {
        let mut rules = global.world.level.rules_mut();
        if rules.get(rule) == value {
            return Err(error(
                "commands.gamerule.not_set",
                vec![
                    ErrArg::Str(info.name.to_owned()),
                    ErrArg::Str(rule.serialize(value)),
                ],
            ));
        }
        rules.set(rule, value);
    }
    on_game_rule_changed(global, frame, rule, value);
    source.send_success(
        global,
        Component::translatable_args(
            "commands.gamerule.set",
            vec![
                Arg::String(info.name.to_owned()),
                Arg::String(rule.serialize(value)),
            ],
        ),
        true,
    );
    Ok(value)
}

/// `MinecraftServer.onGameRuleChanged`: what the clients learn of a changed rule.
pub(crate) fn on_game_rule_changed(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    rule: Rule,
    value: i32,
) {
    if rule == Rule::REDUCED_DEBUG_INFO {
        // Entity event 22 or 23 to every player about itself.
        let event: i8 = if value != 0 { 22 } else { 23 };
        for index in global.world.dimensions.worlds().map(|w| w.0) {
            frame.run_in_world(crate::world::WorldId(index), move |w| {
                let entities = w.entities();
                for (id, player) in entities.all_players() {
                    if let Some(e) = entities.store.get(id) {
                        player.connection.sink.send(
                            &soulshale_protocol::packets::play::clientbound::EntityEvent {
                                entity_id: e.network_id().0,
                                event,
                            },
                        );
                    }
                }
            });
        }
    } else if rule == Rule::LIMITED_CRAFTING || rule == Rule::IMMEDIATE_RESPAWN {
        let event = if rule == Rule::LIMITED_CRAFTING {
            soulshale_game::survival::weather::event::LIMITED_CRAFTING
        } else {
            soulshale_game::survival::weather::event::IMMEDIATE_RESPAWN
        };
        broadcast_all(
            global,
            &soulshale_protocol::packets::play::clientbound::GameEvent {
                event,
                param: if value != 0 { 1.0 } else { 0.0 },
            },
        );
    } else if rule == Rule::ADVANCE_TIME {
        crate::survival::broadcast_time(global, &full_time_sync(&global.world.level));
    }
}

/// `kill [<targets>]`: `kill` on every victim; players of other worlds die between ticks.
pub(crate) fn kill(source: &CommandSource, env: &mut Env<'_>, victims: &[Target]) -> i32 {
    let global = env.global;
    for victim in victims {
        match victim.entity {
            Some(id) if victim.world == env.world => {
                let dimension = global.world.dimensions.name_or_overworld(victim.world);
                super::entities_cmd::kill_any(env.level, global, env.frame, dimension, id);
            }
            _ => {
                let uuid = victim.uuid;
                super::entities_cmd::on_level(
                    env,
                    victim.world,
                    move |level, global, frame, dimension| {
                        if let Some(id) = super::select::find_uuid(&level.entities, uuid) {
                            super::entities_cmd::kill_any(level, global, frame, dimension, id);
                        }
                    },
                );
            }
        }
    }
    let message = match victims {
        [one] => Component::translatable_args(
            "commands.kill.success.single",
            vec![Arg::Component(Box::new(one.display(global)))],
        ),
        _ => Component::translatable_args(
            "commands.kill.success.multiple",
            vec![Arg::Int(i32::try_from(victims.len()).unwrap_or(i32::MAX))],
        ),
    };
    source.send_success(global, message, true);
    i32::try_from(victims.len()).unwrap_or(i32::MAX)
}
