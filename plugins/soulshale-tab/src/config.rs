//! The configuration, in the three files TAB has, in TOML with TAB's keys and values:
//! `config.toml` (TAB's `config.yml`), `animations.toml` (`animations.yml`) and `groups.toml`
//! (`groups.yml`). A file that is missing is written with the shipped default. A missing key
//! takes the value of [`Default`], so a file written for an older version keeps working.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use soulshale_plugin::{Error, Result, data_dir};

use crate::placeholder::{self, Snap};

/// The shipped files, written when a file is missing (they sit next to this crate).
pub(crate) const CONFIG: &str = include_str!("../config.toml");
pub(crate) const ANIMATIONS: &str = include_str!("../animations.toml");
pub(crate) const GROUPS: &str = include_str!("../groups.toml");

/// Ticks between two header and footer updates.
pub(crate) const HEADER_TICKS: u64 = 4;
/// Ticks between two updates of the boards (teams, numbers, sidebar).
pub(crate) const BOARD_TICKS: u64 = 20;
/// A server tick is 50 milliseconds; TAB's animation intervals are in milliseconds.
const MS_PER_TICK: u64 = 50;

/// The group that every other group takes its values from (TAB's `_DEFAULT_`).
pub(crate) const DEFAULT_GROUP: &str = "_DEFAULT_";

/// `config.toml`: the sections the plugin runs.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Settings {
    pub(crate) header_footer: HeaderFooter,
    pub(crate) scoreboard_teams: Teams,
    pub(crate) playerlist_objective: Numbers,
    pub(crate) belowname_objective: Numbers,
    pub(crate) scoreboard: Sidebar,
    pub(crate) layout: Layout,
    pub(crate) bossbar: Bossbar,
    pub(crate) sorting: Sorting,
    pub(crate) per_world_playerlist: PerWorld,
    /// `groups.toml`, by group name (`_DEFAULT_` included).
    #[serde(skip)]
    pub(crate) groups: BTreeMap<String, Group>,
    /// `animations.toml`, in file order.
    #[serde(skip)]
    pub(crate) animations: Vec<Animation>,
}

impl Settings {
    /// Reads the three files from the plugin's data folder, writing the shipped default of
    /// each one that is missing.
    pub(crate) fn load() -> Result<Settings> {
        let folder = data_dir()?;
        let mut settings: Settings = read(&folder, "config.toml", CONFIG)?;
        let animations: BTreeMap<String, AnimationSpec> =
            read(&folder, "animations.toml", ANIMATIONS)?;
        settings.animations = animations
            .into_iter()
            .map(|(name, spec)| Animation {
                name,
                interval_ticks: (spec.change_interval / MS_PER_TICK).max(1),
                frames: spec.texts,
            })
            .collect();
        settings.groups = read(&folder, "groups.toml", GROUPS)?;
        Ok(settings)
    }

    /// The names of the groups a player can be in (every group but `_DEFAULT_`), in file order.
    pub(crate) fn group_names(&self) -> impl Iterator<Item = &str> {
        self.groups
            .keys()
            .map(String::as_str)
            .filter(|name| *name != DEFAULT_GROUP)
    }

    /// The values of a group: its own, and for each value it does not set, the one of
    /// `_DEFAULT_`.
    pub(crate) fn group(&self, name: &str) -> Group {
        let base = self.groups.get(DEFAULT_GROUP).cloned().unwrap_or_default();
        let own = self.groups.get(name).cloned().unwrap_or_default();
        Group {
            tabprefix: own.tabprefix.or(base.tabprefix),
            tabsuffix: own.tabsuffix.or(base.tabsuffix),
            tagprefix: own.tagprefix.or(base.tagprefix),
            tagsuffix: own.tagsuffix.or(base.tagsuffix),
            weight: own.weight.or(base.weight),
        }
    }

    /// The header and footer design to show, if any: the first whose condition holds.
    pub(crate) fn design(&self, snap: &Snap<'_>) -> Option<&Design> {
        self.header_footer
            .designs
            .iter()
            .find(|design| placeholder::matches(snap, &design.condition))
    }

    /// Ticks between two timer calls: as often as the header, the footer or a board needs.
    pub(crate) fn fastest(&self) -> u64 {
        let header = if self.header_footer.enabled {
            HEADER_TICKS
        } else {
            u64::MAX
        };
        header.clamp(1, BOARD_TICKS)
    }
}

/// Reads a file of the data folder; a missing one is written with `default` first.
fn read<T: DeserializeOwned>(folder: &Path, file: &str, default: &str) -> Result<T> {
    let path = folder.join(file);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let write =
                std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, default));
            if let Err(error) = write {
                return Err(Error::msg(format!(
                    "cannot write {}: {error}",
                    path.display()
                )));
            }
            default.to_owned()
        }
        Err(error) => {
            return Err(Error::msg(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    toml::from_str(&text).map_err(|error| Error::msg(format!("{}: {error}", path.display())))
}

/// The header and the footer (TAB's `header-footer`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct HeaderFooter {
    pub(crate) enabled: bool,
    /// The designs in file order; the first whose `display-condition` holds is shown.
    pub(crate) designs: Vec<Design>,
}

impl Default for HeaderFooter {
    fn default() -> HeaderFooter {
        HeaderFooter {
            enabled: true,
            designs: Vec::new(),
        }
    }
}

/// One header and footer design, with the condition that shows it (an empty one always does).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Design {
    pub(crate) name: String,
    #[serde(rename = "display-condition")]
    pub(crate) condition: String,
    pub(crate) header: Vec<String>,
    pub(crate) footer: Vec<String>,
}

/// The nametags, the team options and the collision (TAB's `scoreboard-teams`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Teams {
    pub(crate) enabled: bool,
    pub(crate) enable_collision: bool,
    /// Hides the nametags (`true`) or shows them (`false`).
    pub(crate) invisible_nametags: bool,
    pub(crate) can_see_friendly_invisibles: bool,
    /// The players whose board does not get the teams (a placeholder condition).
    pub(crate) disable_condition: String,
}

impl Default for Teams {
    fn default() -> Teams {
        Teams {
            enabled: true,
            enable_collision: true,
            invisible_nametags: false,
            can_see_friendly_invisibles: false,
            disable_condition: String::new(),
        }
    }
}

impl Teams {
    /// The `nametagVisibility` team option.
    pub(crate) fn visibility(&self) -> &'static str {
        if self.invisible_nametags {
            "never"
        } else {
            "always"
        }
    }
}

/// A numbered display: the player list (`playerlist-objective`) and the below-name one
/// (`belowname-objective`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Numbers {
    pub(crate) enabled: bool,
    pub(crate) value: String,
    pub(crate) fancy_value: String,
    pub(crate) fancy_value_default: String,
    pub(crate) title: String,
    pub(crate) render_type: String,
    pub(crate) disable_condition: String,
}

impl Default for Numbers {
    fn default() -> Numbers {
        Numbers {
            enabled: false,
            value: "%ping%".to_owned(),
            fancy_value: String::new(),
            fancy_value_default: String::new(),
            title: String::new(),
            render_type: "INTEGER".to_owned(),
            disable_condition: String::new(),
        }
    }
}

impl Numbers {
    /// `render_type::INTEGER` or `render_type::HEARTS`.
    pub(crate) fn render(&self) -> u32 {
        if self.render_type.eq_ignore_ascii_case("hearts") {
            soulshale_plugin::abi::scoreboard::render_type::HEARTS
        } else {
            soulshale_plugin::abi::scoreboard::render_type::INTEGER
        }
    }
}

/// The sidebar scoreboard (TAB's `scoreboard`, its one board).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Sidebar {
    pub(crate) enabled: bool,
    pub(crate) title: String,
    pub(crate) lines: Vec<String>,
}

/// A group of `groups.toml`: the prefixes and suffixes in the player list (`tabprefix`,
/// `tabsuffix`) and above the head (`tagprefix`, `tagsuffix`). `None` is not set.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Group {
    pub(crate) tabprefix: Option<String>,
    pub(crate) tabsuffix: Option<String>,
    pub(crate) tagprefix: Option<String>,
    pub(crate) tagsuffix: Option<String>,
    /// For `sorting.mode = "weight"`: a higher weight comes first in the player list.
    pub(crate) weight: Option<i32>,
}

impl Group {
    pub(crate) fn weight(&self) -> i32 {
        self.weight.unwrap_or(0)
    }

    pub(crate) fn tab_prefix(&self) -> &str {
        self.tabprefix.as_deref().unwrap_or("")
    }

    pub(crate) fn tab_suffix(&self) -> &str {
        self.tabsuffix.as_deref().unwrap_or("")
    }

    pub(crate) fn tag_prefix(&self) -> &str {
        self.tagprefix.as_deref().unwrap_or("")
    }

    pub(crate) fn tag_suffix(&self) -> &str {
        self.tagsuffix.as_deref().unwrap_or("")
    }
}

/// An animation of `animations.toml` as it is written.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct AnimationSpec {
    change_interval: u64,
    texts: Vec<String>,
}

/// A text that steps through its frames.
#[derive(Debug, Clone)]
pub(crate) struct Animation {
    pub(crate) name: String,
    pub(crate) interval_ticks: u64,
    pub(crate) frames: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_files_parse() {
        let settings: Settings = toml::from_str(CONFIG).expect("config.toml parses");
        assert!(settings.header_footer.enabled);
        assert_eq!(settings.header_footer.designs.len(), 2);
        assert_eq!(settings.header_footer.designs[0].name, "world-test");
        assert_eq!(settings.header_footer.designs[0].condition, "%world%=test");
        assert_eq!(settings.header_footer.designs[1].condition, "");
        assert!(settings.scoreboard_teams.enabled);
        assert_eq!(settings.scoreboard_teams.visibility(), "always");
        assert_eq!(
            settings.playerlist_objective.render(),
            soulshale_plugin::abi::scoreboard::render_type::INTEGER
        );
        assert_eq!(settings.scoreboard.lines.len(), 12);
        assert_eq!(settings.fastest(), HEADER_TICKS);
        let groups: BTreeMap<String, Group> = toml::from_str(GROUPS).expect("groups.toml parses");
        assert!(groups.contains_key(DEFAULT_GROUP));
        assert!(groups.contains_key("Player"));
        let animations: BTreeMap<String, AnimationSpec> =
            toml::from_str(ANIMATIONS).expect("animations.toml parses");
        assert_eq!(animations.len(), 7);
        assert_eq!(animations["Welcome"].change_interval, 400);
    }

    #[test]
    fn a_group_takes_the_default_values_it_does_not_set() {
        let settings = Settings {
            groups: toml::from_str(GROUPS).expect("groups.toml parses"),
            ..Settings::default()
        };
        let player = settings.group("Player");
        assert_eq!(player.tab_prefix(), "&0&l[&7&lPlayer&0&l] &3");
        // Not set by `Player`: the `_DEFAULT_` suffix.
        assert_eq!(player.tab_suffix(), "%luckperms-suffix%");
        let unknown = settings.group("nobody");
        assert_eq!(unknown.tab_prefix(), "%luckperms-prefix%");
        assert!(!settings.group_names().any(|name| name == DEFAULT_GROUP));
    }

    #[test]
    fn a_missing_section_takes_the_defaults() {
        let settings: Settings =
            toml::from_str("[scoreboard-teams]\nenabled = false\n").expect("parses");
        assert!(!settings.scoreboard_teams.enabled);
        assert!(settings.header_footer.enabled);
        assert!(settings.header_footer.designs.is_empty());
    }
}

/// The fixed slots of the player list (TAB's `layout`): `columns` by `rows` entries above the
/// players, each with the text of its template. Empty: no slots.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Layout {
    pub(crate) enabled: bool,
    /// Columns of the player list, 1 to 4.
    pub(crate) columns: u32,
    /// Rows per column, 1 to 20.
    pub(crate) rows: u32,
    /// One template per slot, row by row from the top left; a slot without one stays empty.
    pub(crate) slots: Vec<String>,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout {
            enabled: false,
            columns: 4,
            rows: 20,
            slots: Vec::new(),
        }
    }
}

impl Layout {
    /// The number of slots: the columns times the rows, at most the 80 entries a list holds.
    pub(crate) fn capacity(&self) -> u32 {
        self.columns.clamp(1, 4) * self.rows.clamp(1, 20)
    }
}

/// The boss bar of each player (TAB's `bossbar`): one bar with a title, and the announcement
/// that replaces the title for `announce-seconds` after the player joins.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Bossbar {
    pub(crate) enabled: bool,
    pub(crate) title: String,
    /// `pink`, `blue`, `red`, `green`, `yellow`, `purple` or `white`.
    pub(crate) color: String,
    /// `solid`, `notched-6`, `notched-10`, `notched-12` or `notched-20`.
    pub(crate) style: String,
    /// 0 to 1.
    pub(crate) progress: f32,
    pub(crate) announce_title: String,
    pub(crate) announce_seconds: u32,
}

impl Default for Bossbar {
    fn default() -> Bossbar {
        Bossbar {
            enabled: false,
            title: String::new(),
            color: "white".to_owned(),
            style: "solid".to_owned(),
            progress: 1.0,
            announce_title: String::new(),
            announce_seconds: 0,
        }
    }
}

/// The order of the player list (TAB's `tablist-sorting`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Sorting {
    /// `none` (the server's order), `name` (A to Z), `weight` (the group's weight, higher
    /// first, then A to Z) or `placeholder` (the value of `placeholder`, A to Z, like TAB's
    /// `PLACEHOLDER_A_TO_Z`).
    pub(crate) mode: String,
    pub(crate) placeholder: String,
}

impl Default for Sorting {
    fn default() -> Sorting {
        Sorting {
            mode: "none".to_owned(),
            placeholder: "%player%".to_owned(),
        }
    }
}

/// Each player sees only the players of its own world in the list (TAB's
/// `per-world-playerlist`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct PerWorld {
    pub(crate) enabled: bool,
    /// Who sees everyone's entry in any world.
    pub(crate) bypass_permission: String,
}

impl Default for PerWorld {
    fn default() -> PerWorld {
        PerWorld {
            enabled: false,
            bypass_permission: "tab.seeall".to_owned(),
        }
    }
}
