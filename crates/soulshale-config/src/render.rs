//! The text of `soulshale.toml`: the file written on the first start, and the settings a file
//! lacks when it is read (every rule of the catalogue, commented out with its documentation).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::{EXAMPLE_MARKER, EXAMPLE_SECTIONS, HARD_WIRED_HINT, PROFILE_HINT, SOULSHALE_FILE};
use crate::{Profile, RuleSet, ServerRules, WorldRules, edit, kind_name, toml};

/// The `soulshale.toml` written on first start: the mode and every rule, commented out with
/// its documentation and its value in that mode. A hard-wired server (`hard_wired`, every real
/// server) writes the mode `performance` and no profile line; the harness's load keeps the
/// profile of the file.
pub fn default_soulshale_toml() -> String {
    default_soulshale_toml_of(true)
}

/// [`default_soulshale_toml`] for the hard-wired mode or the harness's profile choice.
pub(crate) fn default_soulshale_toml_of(hard_wired: bool) -> String {
    soulshale_toml_of(Profile::default(), &BTreeMap::new(), "", hard_wired)
}

/// A `soulshale.toml` of `profile`: every rule commented out with its documentation and its
/// value in that profile, except the rules of `set` (key → value and where it comes from),
/// which are set. `intro` is added to the leading comment. With `hard_wired` the file says the
/// mode is `performance`, hard-wired into the server: no profile line, no list of modes, and
/// the values of the performance mode (the harness's `false` renders exactly the file as it
/// was before the mode was hard-wired, `# keep` comment included).
pub(crate) fn soulshale_toml_of(
    profile: Profile,
    set: &BTreeMap<String, (toml::Value, String)>,
    intro: &str,
    hard_wired: bool,
) -> String {
    let mut out = String::from(
        "# Soulshale configuration. Vanilla's options are in server.properties.\n\
         #\n\
         # Quick start:\n",
    );
    if hard_wired {
        out.push_str("#   1. The mode is performance, hard-wired into the server (see below).\n");
    } else {
        out.push_str(
            "#   1. Pick a mode below (the line with profile = ...), or run /soulshale mode in\n\
             #      game, or set SOULSHALE_PROFILE.\n",
        );
    }
    out.push_str(
        "#   2. Uncomment a key to override the mode's value for that key.\n\
         #   3. Keys marked \"Needs a restart.\" take effect after a restart, the others at\n\
         #      once or with /soulshale reload.\n\
         #\n",
    );
    if hard_wired {
        out.push_str(HARD_WIRED_HINT);
        out.push_str("#\n");
    } else {
        out.push_str(
            "# Modes, from closest to Vanilla to fastest (docs/configuration.md lists every rule):\n",
        );
        for p in Profile::ALL {
            let mark = if p == Profile::default() {
                " (default)"
            } else {
                ""
            };
            let _ = writeln!(out, "#   {:<11} {}{mark}", p.name(), p.summary());
        }
        out.push_str("#\n");
    }
    out.push_str(
        "# Every key below is commented out with its value in the chosen mode. The file stays\n\
         # complete: settings of newer Soulshale versions are added here at the start,\n\
         # commented out. Per-world overrides go into [worlds.\"minecraft:the_nether\"]\n\
         # sections with the same keys, extra worlds (own folder, seed and generator) into\n\
         # [extra-worlds.<name>] sections, scheduled tasks into [schedule]: examples of all\n\
         # three are at the end of this file. Environment variables SOULSHALE_<KEY> override\n\
         # the file, e.g. SOULSHALE_PERFORMANCE__TICK__PARALLEL_DIMENSIONS=false.\n",
    );
    let _ = writeln!(out, "{intro}");
    if !hard_wired {
        // `balanced` keeps the `# keep` comment an explicit choice gets: without it the line
        // would be the bare `profile = "balanced"` of earlier versions and the next start would
        // move it to the hard-wired `performance` mode (a migrated Paper folder must stay on
        // its mode).
        let line = if profile == Profile::Balanced {
            format!("{PROFILE_HINT}profile = \"{profile}\" # keep")
        } else {
            format!("{PROFILE_HINT}profile = \"{profile}\"")
        };
        let _ = writeln!(out, "{line}");
    }
    render_rules(&mut out, &ServerRules::for_profile(profile), set);
    render_rules(&mut out, &WorldRules::for_profile(profile), set);
    out.push_str(EXAMPLE_SECTIONS);
    out
}

fn render_rules<R: RuleSet>(
    out: &mut String,
    rules: &R,
    set: &BTreeMap<String, (toml::Value, String)>,
) {
    let mut group = "";
    for info in R::RULES {
        if info.group != group {
            group = info.group;
            let _ = write!(out, "\n[{group}]\n");
        }
        for line in info.doc.lines() {
            let _ = writeln!(out, "#{line}");
        }
        let _ = writeln!(out, "# Kind: {}.", kind_name(info.kind));
        if let Some((min, max)) = info.range {
            let _ = writeln!(out, "# Range: {min}..={max}.");
        }
        if info.restart {
            let _ = writeln!(out, "# Needs a restart.");
        }
        if let Some((value, source)) = set.get(info.key) {
            let _ = writeln!(out, "# Migrated from {source}.");
            let _ = writeln!(out, "{} = {value}", info.name);
        } else if let Some(value) = rules.get(info.key) {
            let _ = writeln!(out, "#{} = {value}", info.name);
        }
    }
}

/// Adds the settings of `profile` that the `soulshale.toml` at `path` does not show yet, and
/// the example sections when the file has none: a file written before a rule existed (or a
/// hand-made one) gets every key of the catalogue, commented out with its documentation and its
/// value in `profile`, in its own table (or a new one at the end), and the operator's own keys
/// and comments stay as they are. Returns the new text when the file changed, else `None`.
pub(crate) fn update_soulshale_toml(
    text: &str,
    table: &toml::Table,
    profile: Profile,
) -> Option<String> {
    let mut text = text.to_owned();
    let mut added = Vec::new();
    add_missing_rules(
        &mut text,
        table,
        &ServerRules::for_profile(profile),
        &mut added,
    );
    add_missing_rules(
        &mut text,
        table,
        &WorldRules::for_profile(profile),
        &mut added,
    );
    let mut changed = !added.is_empty();
    if !text.contains(EXAMPLE_MARKER) {
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        text.push_str(EXAMPLE_SECTIONS);
        changed = true;
    }
    changed.then(|| {
        log::info!(
            "{SOULSHALE_FILE}: added {} settings the file did not have{}",
            added.len(),
            if added.is_empty() {
                String::new()
            } else {
                format!(" ({})", added.join(", "))
            }
        );
        text
    })
}

/// Appends every rule of `rules` that `table` does not set and `text` does not show (as a
/// commented `#name = value` line anywhere) to the rule's table in `text`, with its
/// documentation and its value in `rules`, and notes its key in `added`.
fn add_missing_rules<R: RuleSet>(
    text: &mut String,
    table: &toml::Table,
    rules: &R,
    added: &mut Vec<&'static str>,
) {
    for info in R::RULES {
        let set = info
            .key
            .split('.')
            .try_fold(table, |t, part| match t.get(part) {
                Some(toml::Value::Table(t)) => Some(t),
                _ => None,
            })
            .is_some_and(|t| t.contains_key(info.name));
        if set || edit::shows_commented_in(text, info.group, info.name) {
            continue;
        }
        let mut block = String::new();
        for line in info.doc.lines() {
            let _ = writeln!(block, "#{line}");
        }
        let _ = writeln!(block, "# Kind: {}.", kind_name(info.kind));
        if let Some((min, max)) = info.range {
            let _ = writeln!(block, "# Range: {min}..={max}.");
        }
        if info.restart {
            let _ = writeln!(block, "# Needs a restart.");
        }
        if let Some(value) = rules.get(info.key) {
            let _ = writeln!(block, "#{} = {value}", info.name);
        } else {
            continue;
        }
        let new_text = edit::append_into_group(text, info.group, &block);
        let grew = new_text.len() != text.len();
        *text = new_text;
        if grew {
            added.push(info.key);
        }
    }
}
