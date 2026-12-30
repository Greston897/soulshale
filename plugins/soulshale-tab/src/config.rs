//! `config.toml`: TAB's keys in TOML, read with `serde` so that the nested designs and boards
//! keep TAB's shape. A missing key takes the value of [`Default`], so a config written for an
//! older version keeps working.

use std::collections::BTreeMap;
use std::io::ErrorKind;

use serde::Deserialize;
use soulshale_plugin::{Error, Result, data_dir};

use crate::placeholder::{self, Snap};

/// What the plugin writes when `config.toml` is missing (the file next to this crate).
pub(crate) const DEFAULT: &str = include_str!("../config.toml");

/// The whole file.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Settings {
    pub(crate) header_footer: HeaderFooter,
    pub(crate) teams: Teams,
    pub(crate) playerlist_objective: Numbers,
    pub(crate) belowname_objective: Numbers,
    pub(crate) sidebar: Sidebar,
    pub(crate) groups: BTreeMap<String, Group>,
    pub(crate) animations: Vec<Animation>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            header_footer: HeaderFooter::default(),
            teams: Teams::default(),
            playerlist_objective: Numbers::default(),
            belowname_objective: Numbers::default(),
            sidebar: Sidebar::default(),
            groups: BTreeMap::new(),
            animations: Vec::new(),
        }
    }
}

impl Settings {
    /// Reads `config.toml` from the plugin's data folder, writing the default file first if the
    /// folder holds none.
    pub(crate) fn load() -> Result<Settings> {
        let folder = data_dir()?;
        let path = folder.join("config.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let write =
                    std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&path, DEFAULT));
                if let Err(error) = write {
                    return Err(Error::msg(format!(
                        "cannot write {}: {error}",
                        path.display()
                    )));
                }
                DEFAULT.to_owned()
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

    /// The settings of a group; an unknown one takes `default`'s (or none).
    pub(crate) fn group(&self, name: &str) -> Group {
        self.groups
            .get(name)
            .or_else(|| self.groups.get("default"))
            .cloned()
            .unwrap_or_default()
    }

    /// The header and footer design to show, if any: the first whose condition holds.
    pub(crate) fn design(&self, snap: &Snap<'_>) -> Option<&Design> {
        self.header_footer
            .designs
            .iter()
            .find(|design| placeholder::matches(snap, &design.condition))
    }

    /// Ticks between two updates of the boards (the most frequent of the enabled parts).
    pub(crate) fn board_interval(&self) -> u64 {
        let mut interval = 20;
        if self.teams.enabled {
            interval = interval.min(self.teams.refresh_ticks.max(1));
        }
        if self.sidebar.enabled {
            interval = interval.min(self.sidebar.refresh_ticks.max(1));
        }
        if self.playerlist_objective.enabled {
            interval = interval.min(self.playerlist_objective.refresh_ticks.max(1));
        }
        if self.belowname_objective.enabled {
            interval = interval.min(self.belowname_objective.refresh_ticks.max(1));
        }
        interval.max(1)
    }

    /// Ticks between two timer calls: as often as the header, the footer or a board needs.
    pub(crate) fn fastest(&self) -> u64 {
        let header = if self.header_footer.enabled {
            self.header_footer.refresh_ticks.max(1)
        } else {
            u64::MAX
        };
        header.min(self.board_interval()).max(1)
    }
}

/// The tab-list header and footer.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct HeaderFooter {
    pub(crate) enabled: bool,
    pub(crate) refresh_ticks: u64,
    pub(crate) designs: Vec<Design>,
}

impl Default for HeaderFooter {
    fn default() -> HeaderFooter {
        HeaderFooter {
            enabled: true,
            refresh_ticks: 4,
            designs: vec![Design::default()],
        }
    }
}

/// One header and footer design with the condition that shows it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Design {
    pub(crate) name: String,
    pub(crate) condition: String,
    pub(crate) header: Vec<String>,
    pub(crate) footer: Vec<String>,
}

/// Nametags, prefixes and colours in the player list (TAB's `scoreboard-teams`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Teams {
    pub(crate) enabled: bool,
    pub(crate) enable_collision: bool,
    pub(crate) nametag_visibility: String,
    pub(crate) see_friendly_invisibles: bool,
    pub(crate) refresh_ticks: u64,
}

impl Default for Teams {
    fn default() -> Teams {
        Teams {
            enabled: true,
            enable_collision: true,
            nametag_visibility: "always".to_owned(),
            see_friendly_invisibles: false,
            refresh_ticks: 20,
        }
    }
}

impl Teams {
    /// The `nametagVisibility` team option for the configured name.
    pub(crate) fn visibility(&self) -> &'static str {
        match self.nametag_visibility.as_str() {
            "never" => "never",
            "hide-for-other-teams" | "hideForOtherTeams" => "hideForOtherTeams",
            "hide-for-own-team" | "hideForOwnTeam" => "hideForOwnTeam",
            _ => "always",
        }
    }
}

/// A numbered display: the player list and the below-name objective.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Numbers {
    pub(crate) enabled: bool,
    pub(crate) value: String,
    pub(crate) fancy_value: String,
    pub(crate) fancy_value_default: String,
    pub(crate) title: String,
    pub(crate) render_type: String,
    pub(crate) refresh_ticks: u64,
}

impl Default for Numbers {
    fn default() -> Numbers {
        Numbers {
            enabled: false,
            value: "%ping%".to_owned(),
            fancy_value: String::new(),
            fancy_value_default: String::new(),
            title: String::new(),
            render_type: "integer".to_owned(),
            refresh_ticks: 20,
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

/// The sidebar scoreboard.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Sidebar {
    pub(crate) enabled: bool,
    pub(crate) title: String,
    pub(crate) lines: Vec<String>,
    pub(crate) refresh_ticks: u64,
}

impl Default for Sidebar {
    fn default() -> Sidebar {
        Sidebar {
            enabled: false,
            title: String::new(),
            lines: Vec::new(),
            refresh_ticks: 20,
        }
    }
}

/// The prefix and suffix of a group, in the player list and above the head.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Group {
    pub(crate) tab_prefix: String,
    pub(crate) tab_suffix: String,
    pub(crate) tag_prefix: String,
    pub(crate) tag_suffix: String,
    pub(crate) color: String,
}

/// A text that steps through its frames (TAB's `animations.yml`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Animation {
    pub(crate) name: String,
    pub(crate) interval_ticks: u64,
    pub(crate) frames: Vec<String>,
}

impl Default for Animation {
    fn default() -> Animation {
        Animation {
            name: String::new(),
            interval_ticks: 1,
            frames: Vec::new(),
        }
    }
}

/// TAB's default config for comparison in tests: every section parses and is present.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_file_parses() {
        let settings: Settings = toml::from_str(DEFAULT).expect("the shipped config parses");
        assert!(settings.header_footer.enabled);
        assert_eq!(settings.header_footer.refresh_ticks, 4);
        assert_eq!(settings.header_footer.designs.len(), 2);
        assert_eq!(settings.header_footer.designs[1].condition, "%world%=test");
        assert!(settings.teams.enabled);
        assert_eq!(settings.teams.visibility(), "always");
        assert!(settings.groups.contains_key("admin"));
        assert_eq!(settings.sidebar.lines.len(), 11);
        assert_eq!(settings.animations.len(), 3);
        assert_eq!(settings.fastest(), 4);
        assert_eq!(settings.board_interval(), 20);
    }

    #[test]
    fn a_missing_section_takes_the_defaults() {
        let settings: Settings = toml::from_str("[teams]\nenabled = false\n").expect("parses");
        assert!(!settings.teams.enabled);
        assert!(settings.header_footer.enabled);
        assert_eq!(settings.header_footer.designs.len(), 1);
    }
}
