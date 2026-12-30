//! What one player sees: the teams (nametags, prefixes and colours), the names and the numbers
//! of the player list, the below-name numbers and the sidebar. Every viewer has its own board,
//! so each of them may see different text (`%player%`, `%ping%`, `%online%`) and TAB's
//! per-viewer nametags come for free.

use std::collections::BTreeSet;

use soulshale_plugin::abi;
use soulshale_plugin::abi::client::{ObjectiveSpec, ScoreSpec, TabEntry, TeamSpec};
use soulshale_plugin::abi::scoreboard::{display_slot, number_format};
use soulshale_plugin::{Result, Text, Uuid, raw};

use crate::config::{Group, Numbers, Settings};
use crate::placeholder::{self, Snap};
use crate::text;

/// The teams a board can hold: one per group, so at most this many groups get their own team.
const MAX_GROUPS: usize = 16;

/// The objective names on a board.
const SIDEBAR: &str = "tab_sidebar";
const LIST: &str = "tab_list";
const BELOW: &str = "tab_below";

/// A player as the others see it.
#[derive(Clone, Debug)]
pub(crate) struct Target {
    pub(crate) uuid: Uuid,
    pub(crate) name: String,
    pub(crate) ping: i32,
    pub(crate) game_mode: u32,
    pub(crate) world: String,
    pub(crate) group: String,
    pub(crate) health: f64,
    /// Whether the player counts as staff (`%staffonline%`).
    pub(crate) staff: bool,
}

/// One viewer's board and the players to show on it.
#[derive(Debug)]
pub(crate) struct View<'a> {
    pub(crate) board: u64,
    pub(crate) settings: &'a Settings,
    pub(crate) viewers: &'a [Uuid],
    pub(crate) targets: &'a [Target],
    pub(crate) snap: &'a Snap<'a>,
}

/// Sends the board of one viewer: teams, the player list, the numbers and the sidebar.
pub(crate) fn apply(view: &View<'_>) -> Result<()> {
    let settings = view.settings;
    // The names in the list first: a team prefix and suffix are shown on top of them.
    tab_entries(view)?;
    if settings.teams.enabled {
        teams(view)?;
    }
    if settings.playerlist_objective.enabled {
        numbers(
            view,
            &settings.playerlist_objective,
            display_slot::LIST,
            LIST,
        )?;
    }
    if settings.belowname_objective.enabled {
        numbers(
            view,
            &settings.belowname_objective,
            display_slot::BELOW_NAME,
            BELOW,
        )?;
    }
    if settings.sidebar.enabled {
        sidebar(view)?;
    }
    Ok(())
}

/// Forgets everything this plugin put on `board`: its teams and its objectives. The next
/// [`apply`] builds them again, so a player who changed group leaves its old team.
pub(crate) fn reset(board: u64) {
    for index in 0..MAX_GROUPS {
        let _ = raw::client::board_team_remove(board, &team_name(index));
    }
    for (objective, slot) in [
        (SIDEBAR, display_slot::SIDEBAR),
        (LIST, display_slot::LIST),
        (BELOW, display_slot::BELOW_NAME),
    ] {
        let _ = raw::client::board_display(board, slot, "");
        let _ = raw::client::board_objective_remove(board, objective);
    }
}

/// The player list names, latency and game modes; every viewer gets the same entries, with the
/// prefix and the suffix of each player's group.
fn tab_entries(view: &View<'_>) -> Result<()> {
    for target in view.targets {
        let group = view.settings.group(&target.group);
        let display = if group.tab_prefix.is_empty() && group.tab_suffix.is_empty() {
            String::new()
        } else {
            format!(
                "{}{}{}",
                text::mini(&group.tab_prefix),
                target.name,
                text::mini(&group.tab_suffix)
            )
        };
        let display_text = Text::mini(&display);
        let entry = TabEntry {
            size: abi::size_of::<TabEntry>(),
            uuid: target.uuid,
            name: abi::Str::new(&target.name),
            properties: abi::Str::new(""),
            flags: abi::client::tab_flag::LISTED | abi::client::tab_flag::SHOW_HAT,
            latency: target.ping,
            game_mode: target.game_mode,
            display_name: display_text.raw(),
            order: 0,
        };
        raw::client::tab_entry(&entry, view.viewers)?;
    }
    Ok(())
}

/// One team per group, in the order of the config's keys: the prefix and suffix above the head,
/// the name colour, the nametag visibility and the collision rule.
fn teams(view: &View<'_>) -> Result<()> {
    let groups: BTreeSet<&str> = view.targets.iter().map(|t| t.group.as_str()).collect();
    for (index, name) in groups.iter().enumerate() {
        let team = team_name(index);
        let group = view.settings.group(name);
        send_team(view.board, &team, name, &group, view.settings)?;
        let members: Vec<abi::Str> = view
            .targets
            .iter()
            .filter(|t| t.group == *name)
            .map(|t| abi::Str::new(&t.name))
            .collect();
        raw::client::board_team_members(view.board, &team, &members, true)?;
    }
    Ok(())
}

/// The sidebar: the title, then one score per line (its number hidden).
fn sidebar(view: &View<'_>) -> Result<()> {
    let settings = view.settings;
    let lines = &settings.sidebar.lines;
    let title = placeholder::resolve(view.snap, &settings.sidebar.title);
    send_objective(
        view.board,
        SIDEBAR,
        &title,
        soulshale_plugin::abi::scoreboard::render_type::INTEGER,
        number_format::BLANK,
    )?;
    for (index, line) in lines.iter().enumerate() {
        let value = i32::try_from(lines.len() - index).unwrap_or(0);
        let line = placeholder::resolve(view.snap, line);
        send_score(
            view.board,
            SIDEBAR,
            &format!("#{index}"),
            value,
            &line,
            true,
        )?;
    }
    raw::client::board_display(view.board, display_slot::SIDEBAR, SIDEBAR)
}

/// The player-list or below-name numbers: one score per player, in that player's context.
fn numbers(view: &View<'_>, numbers: &Numbers, slot: u32, objective: &str) -> Result<()> {
    let title = placeholder::resolve(view.snap, &numbers.title);
    // The numbers are the point of this objective: `NONE` shows them, `BLANK` would hide them.
    send_objective(
        view.board,
        objective,
        &title,
        numbers.render(),
        number_format::NONE,
    )?;
    for target in view.targets {
        let snap = Snap {
            name: &target.name,
            ping: target.ping,
            world: &target.world,
            group: &target.group,
            health: target.health,
            ..*view.snap
        };
        let value = placeholder::plain(&snap, &numbers.value)
            .trim()
            .parse::<f64>()
            .map_or(0, |value| value.round() as i32);
        let display = if numbers.fancy_value.is_empty() {
            String::new()
        } else {
            placeholder::resolve(&snap, &numbers.fancy_value)
        };
        send_score(
            view.board,
            objective,
            &target.name,
            value,
            &display,
            display.is_empty(),
        )?;
    }
    raw::client::board_display(view.board, slot, objective)
}

/// The team of one group (`g0`, `g1`, ...: a team name is at most 16 characters).
fn team_name(index: usize) -> String {
    format!("g{index}")
}

fn send_team(
    board: u64,
    name: &str,
    display: &str,
    group: &Group,
    settings: &Settings,
) -> Result<()> {
    let display_text = Text::plain(display);
    let prefix = decorated(&group.tag_prefix);
    let suffix = decorated(&group.tag_suffix);
    let mut flags = 0;
    if settings.teams.see_friendly_invisibles {
        flags |= abi::client::team_flag::SEE_FRIENDLY_INVISIBLES;
    }
    let spec = TeamSpec {
        size: abi::size_of::<TeamSpec>(),
        name: abi::Str::new(name),
        display: display_text.raw(),
        prefix: prefix.raw(),
        suffix: suffix.raw(),
        color: abi::Str::new(&group.color),
        flags,
        nametag_visibility: abi::Str::new(settings.teams.visibility()),
        death_message_visibility: abi::Str::new(""),
        collision_rule: abi::Str::new(if settings.teams.enable_collision {
            "always"
        } else {
            "never"
        }),
    };
    raw::client::board_team(board, &spec)
}

fn send_objective(board: u64, name: &str, display: &str, render: u32, numbers: u32) -> Result<()> {
    let display_text = Text::mini(display);
    let format_value = Text::plain("");
    let spec = ObjectiveSpec {
        size: abi::size_of::<ObjectiveSpec>(),
        name: abi::Str::new(name),
        display: display_text.raw(),
        render_type: render,
        number_format: numbers,
        format_value: format_value.raw(),
    };
    raw::client::board_objective(board, &spec)
}

fn send_score(
    board: u64,
    objective: &str,
    holder: &str,
    value: i32,
    display: &str,
    hide_number: bool,
) -> Result<()> {
    let display_text = Text::mini(display);
    let format_value = Text::plain("");
    let spec = ScoreSpec {
        size: abi::size_of::<ScoreSpec>(),
        value,
        display: display_text.raw(),
        number_format: if hide_number {
            number_format::BLANK
        } else {
            number_format::NONE
        },
        format_value: format_value.raw(),
    };
    raw::client::board_score(board, objective, holder, &spec)
}

/// A configured text as `MiniMessage`: legacy `&` codes converted, `MiniMessage` kept, empty stays
/// empty.
fn decorated(raw: &str) -> Text {
    if raw.is_empty() {
        Text::plain("")
    } else {
        Text::mini(&text::mini(raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_names_are_short() {
        assert_eq!(team_name(0), "g0");
        assert_eq!(team_name(12), "g12");
    }

    #[test]
    fn empty_texts_stay_empty() {
        let empty = decorated("");
        assert_eq!(empty.raw().text.len, 0);
        assert!(!empty.is_json());
        let gold = decorated("&6Admin");
        assert!(gold.is_json());
        assert!(gold.as_str().contains("Admin"));
        assert!(gold.as_str().contains("gold"));
    }
}
