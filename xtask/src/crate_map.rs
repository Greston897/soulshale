//! The crate map check, part of `cargo xtask lints`: the crate table of the architecture guide
//! ([`GUIDE`]) names every crate in `crates/` with exactly the workspace crates it depends on.
//!
//! The table is the documented layering: a new crate, a removed one or a new dependency between
//! two crates changes it in the same change, so the guide stays true and every new coupling is a
//! visible decision. Only normal dependencies count; dev- and build-dependencies are free.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::Result;

/// The architecture guide, relative to the repository root.
const GUIDE: &str = "docs/architecture/README.md";
/// The heading of the section that holds the table.
const SECTION: &str = "## Crates";

pub type Map = BTreeMap<String, BTreeSet<String>>;

pub fn check(root: &Path) -> Result<()> {
    let text = std::fs::read_to_string(root.join(GUIDE)).map_err(|e| format!("{GUIDE}: {e}"))?;
    let documented = documented(&text)?;
    let actual = actual(root)?;
    let problems = compare(&documented, &actual);
    if problems.is_empty() {
        println!("lints: the architecture guide's crate table matches the workspace");
        Ok(())
    } else {
        Err(format!(
            "lints: the crate table of {GUIDE} does not match the workspace (update the table, or \
             drop the dependency):\n  {}",
            problems.join("\n  ")
        ))
    }
}

/// The rows of the table: `` | `crate` | `dep`, `dep` | role | `` (`—` for no dependency).
fn documented(text: &str) -> Result<Map> {
    let mut map = Map::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("## ") {
            inside = line.trim_end() == SECTION;
            continue;
        }
        if !inside || !line.starts_with("| `") {
            continue;
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let (Some(name), Some(deps)) = (cells.get(1), cells.get(2)) else {
            continue;
        };
        let name = name.trim_matches('`').to_owned();
        let deps = ticked(deps);
        if map.insert(name.clone(), deps).is_some() {
            return Err(format!("{GUIDE}: crate `{name}` is listed twice"));
        }
    }
    if map.is_empty() {
        return Err(format!("{GUIDE}: no crate table under `{SECTION}`"));
    }
    Ok(map)
}

/// The names in backticks of a table cell.
fn ticked(cell: &str) -> BTreeSet<String> {
    cell.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// Every package directly in `crates/` with its normal dependencies on such packages.
pub fn actual(root: &Path) -> Result<Map> {
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()))
        .current_dir(root)
        .args(["metadata", "--format-version", "1", "--no-deps", "--locked"])
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let metadata: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let root_prefix = format!("{}/", root.display());
    let packages: Vec<&Value> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|package| {
            package["manifest_path"]
                .as_str()
                .and_then(|m| m.strip_prefix(&root_prefix))
                .and_then(|m| m.strip_suffix("/Cargo.toml"))
                .and_then(|dir| dir.strip_prefix("crates/"))
                .is_some_and(|rest| !rest.contains('/'))
        })
        .collect();
    let names: BTreeSet<&str> = packages.iter().filter_map(|p| p["name"].as_str()).collect();
    let mut map = Map::new();
    for package in packages {
        let name = package["name"].as_str().unwrap_or_default().to_owned();
        let deps = package["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["kind"].is_null())
            .filter_map(|d| d["name"].as_str())
            .filter(|d| names.contains(d))
            .map(str::to_owned)
            .collect();
        map.insert(name, deps);
    }
    Ok(map)
}

fn compare(documented: &Map, actual: &Map) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, deps) in actual {
        let Some(listed) = documented.get(name) else {
            problems.push(format!("`{name}` is missing from the table"));
            continue;
        };
        for dep in deps.difference(listed) {
            problems.push(format!(
                "`{name}` depends on `{dep}`, the table does not say so"
            ));
        }
        for dep in listed.difference(deps) {
            problems.push(format!(
                "`{name}` does not depend on `{dep}`, the table says it does"
            ));
        }
    }
    for name in documented.keys().filter(|n| !actual.contains_key(*n)) {
        problems.push(format!("`{name}` is in the table but not in `crates/`"));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_table_of_its_section_only() {
        let text = "## Crates\n\n| Crate | Depends on | Role |\n|---|---|---|\n\
                    | `a` | — | x |\n| `b` | `a`, `c` | y |\n\n## Other\n\n| `z` | — | q |\n";
        let map = documented(text).unwrap();
        assert_eq!(map.len(), 2);
        assert!(map["a"].is_empty());
        assert_eq!(map["b"], BTreeSet::from(["a".to_owned(), "c".to_owned()]));
    }

    #[test]
    fn names_every_difference() {
        let set = |s: &[&str]| s.iter().map(|&s| s.to_owned()).collect::<BTreeSet<_>>();
        let documented = Map::from([("a".into(), set(&[])), ("b".into(), set(&["a"]))]);
        let actual = Map::from([("b".into(), set(&["c"])), ("c".into(), set(&[]))]);
        let problems = compare(&documented, &actual);
        assert_eq!(problems.len(), 4, "{problems:?}");
    }
}
