//! The layer check, part of `cargo xtask lints`: crates depend only downwards, and inside
//! `soulshale-game` the base modules stay below the simulation and no new module cycle appears.
//!
//! - **Crates:** every crate in `crates/` has a layer in [`CRATE_LAYERS`]; a normal dependency
//!   may only point to a crate of the same layer or a lower one. A new crate names its layer here.
//! - **Game modules:** dependencies stay within a layer or point downwards. Only the listed
//!   live gameplay edges may be part of a cycle, including inside the existing component.
//!   Removing a cyclic edge also removes its allowance.
//!
//! The layers are described in `docs/architecture/README.md` (Layers).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::Result;

/// The crate layers, lowest first. The network edge sits above the simulation so the game can
/// never reach a connection.
const CRATE_LAYERS: [(&str, &[&str]); 7] = [
    (
        "foundation",
        &[
            "soulshale-abi",
            "soulshale-base",
            "soulshale-datagen",
            "soulshale-macros",
            "soulshale-nbt",
            "soulshale-platform",
            "soulshale-plugin",
        ],
    ),
    (
        "data",
        &[
            "soulshale-chunk",
            "soulshale-command",
            "soulshale-config",
            "soulshale-data",
            "soulshale-datafix",
            "soulshale-datapack",
            "soulshale-light",
            "soulshale-plugin-host",
            "soulshale-protocol",
            "soulshale-storage",
            "soulshale-world",
        ],
    ),
    (
        "rules",
        &["soulshale-block", "soulshale-item", "soulshale-worldgen"],
    ),
    ("game data", &["soulshale-gamedata"]),
    ("simulation", &["soulshale-game"]),
    (
        "edge",
        &[
            "soulshale-bedrock",
            "soulshale-multiversion",
            "soulshale-net",
            "soulshale-proxy",
        ],
    ),
    (
        "server",
        &[
            "soulshale",
            "soulshale-command-exec",
            "soulshale-embed",
            "soulshale-plugin-bridge",
            "soulshale-server",
            "soulshale-server-state",
            "soulshale-test",
            "soulshale-web",
        ],
    ),
];

/// The game crate's sources, relative to the repository root.
const GAME_SRC: &str = "crates/soulshale-game/src";

const GAME_LAYERS: &[(&str, &[&str])] = &[
    (
        "foundation",
        &[
            "block_types",
            "blocking",
            "boss_bar",
            "cooldowns",
            "event",
            "game_events",
            "item",
            "item_obfuscation",
            "mob_kind",
            "output",
            "poi",
            "random_sequences",
            "recipe",
            "rules",
            "scoreboard",
            "seeds",
            "sink",
            "stats",
            "tags",
        ],
    ),
    ("world state", &["state"]),
    ("hooks", &["hooks"]),
    (
        "events",
        &["gameplay_events", "hook_events", "inventory_events"],
    ),
    (
        "mechanics",
        &[
            "book",
            "carried",
            "durability",
            "equip",
            "gameplay_actions",
            "inventory",
            "locate",
            "map",
            "npc",
            "slots",
            "status",
            "totem",
        ],
    ),
    (
        "simulation",
        &[
            "advancements",
            "block",
            "crossbow",
            "decoration",
            "effect",
            "elytra",
            "enchant",
            "experience_orb",
            "firework",
            "fishing",
            "item_entity",
            "level",
            "lightning",
            "loot",
            "menu",
            "minecart",
            "mob",
            "player",
            "portal",
            "raid",
            "riding",
            "spear",
            "survival",
            "trident",
            "vehicle",
        ],
    ),
    ("integration", &["entities", "plugin_state", "presence"]),
];

/// Only these pairs may participate in a cycle. The table lists direct dependencies,
/// not reachability: another edge inside the simulation is a new cycle too.
const CYCLIC_EDGES: &[(&str, &str)] = &[
    ("advancements", "lightning mob player raid spear"),
    (
        "block",
        "advancements decoration effect experience_orb firework item_entity level loot menu minecart mob player portal riding survival vehicle",
    ),
    ("crossbow", "firework mob"),
    (
        "decoration",
        "advancements block crossbow level minecart mob player riding survival",
    ),
    (
        "effect",
        "advancements crossbow decoration enchant experience_orb level mob player spear survival",
    ),
    ("elytra", "advancements block firework mob player survival"),
    (
        "enchant",
        "block effect elytra experience_orb level lightning mob spear survival",
    ),
    ("experience_orb", "block item_entity mob player survival"),
    ("firework", "mob player survival"),
    (
        "fishing",
        "advancements experience_orb level loot mob player",
    ),
    ("item_entity", "block level mob survival"),
    (
        "level",
        "advancements block decoration effect experience_orb item_entity minecart mob raid survival vehicle",
    ),
    (
        "lightning",
        "advancements block decoration item_entity level minecart mob survival vehicle",
    ),
    ("loot", "mob"),
    ("menu", "advancements block enchant level mob player"),
    (
        "minecart",
        "block experience_orb level menu mob riding survival vehicle",
    ),
    (
        "mob",
        "advancements block crossbow decoration effect enchant experience_orb firework fishing item_entity level lightning loot menu minecart player portal raid riding spear survival trident vehicle",
    ),
    (
        "player",
        "advancements block crossbow decoration effect elytra enchant firework fishing item_entity level loot menu minecart mob riding spear survival trident vehicle",
    ),
    ("portal", "block level mob survival"),
    ("raid", "effect level mob"),
    (
        "riding",
        "advancements decoration effect experience_orb level minecart mob player vehicle",
    ),
    ("spear", "block decoration mob riding survival"),
    (
        "survival",
        "advancements block effect elytra enchant level mob player portal raid riding trident",
    ),
    (
        "trident",
        "advancements crossbow experience_orb mob player survival",
    ),
    (
        "vehicle",
        "block decoration effect experience_orb minecart mob player riding survival",
    ),
];

/// The state tree has its own graph. The store and callback signatures refer to one
/// another (e.g. `Level` holds `GameHooks`, and `HookWorld` borrows `Level`). Keep independent
/// records outside that component.
const STATE_CYCLIC_EDGES: &[(&str, &str)] = &[
    ("block", "level mob"),
    ("entities", "hooks level minecart mob player survival"),
    ("hooks", "entities level mob"),
    ("level", "block entities hooks loot mob survival"),
    ("loot", "entities level"),
    ("minecart", "block"),
    ("mob", "block entities hooks level survival"),
    ("player", "survival"),
    ("survival", "block entities hooks level mob player"),
];

pub fn check(root: &Path) -> Result<()> {
    let mut problems = crate_problems(&crate::crate_map::actual(root)?);
    let (graph, state) = module_graph(&root.join(GAME_SRC))?;
    problems.extend(module_problems(&graph));
    problems.extend(
        cycle_problems(&state, STATE_CYCLIC_EDGES)
            .into_iter()
            .map(|p| format!("state: {p}")),
    );
    if problems.is_empty() {
        println!("lints: crates and game modules follow the layer order");
        Ok(())
    } else {
        Err(format!(
            "lints: layer order broken (see xtask/src/layer_check.rs):\n  {}",
            problems.join("\n  ")
        ))
    }
}

fn crate_problems(deps: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let layer_of = |name: &str| {
        CRATE_LAYERS
            .iter()
            .position(|(_, crates)| crates.contains(&name))
    };
    let mut problems = Vec::new();
    for (name, uses) in deps {
        let Some(layer) = layer_of(name) else {
            problems.push(format!("crate `{name}` has no layer in CRATE_LAYERS"));
            continue;
        };
        for dep in uses {
            if let Some(below) = layer_of(dep)
                && below > layer
            {
                problems.push(format!(
                    "crate `{name}` ({}) depends on `{dep}` ({}), a higher layer",
                    CRATE_LAYERS[layer].0, CRATE_LAYERS[below].0
                ));
            }
        }
    }
    problems
}

/// The game's top-level modules, each with the modules its non-test code names
/// (`crate::x`, with the place of the first use).
type Graph = BTreeMap<String, BTreeMap<String, String>>;

fn module_graph(src: &Path) -> Result<(Graph, Graph)> {
    let mut game = Graph::new();
    let mut state = Graph::new();
    let mut files = Vec::new();
    collect(src, &mut files)?;
    for file in files {
        let path = file.strip_prefix(src).map_err(|e| e.to_string())?;
        let place = path.display().to_string();
        if place == "lib.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&file).map_err(|e| format!("{place}: {e}"))?;
        let depth = path.components().count() - usize::from(path.ends_with("mod.rs"));
        let module = module_name(path);
        record(&mut game, &module, &place, &text, "crate::", depth);
        if let Ok(child) = path.strip_prefix("state") {
            record(
                &mut state,
                &module_name(child),
                &place,
                &text,
                "crate::state::",
                depth - 1,
            );
        }
    }
    Ok((game, state))
}

fn module_name(path: &Path) -> String {
    let first = path.iter().next().unwrap_or_default().to_string_lossy();
    first.trim_end_matches(".rs").to_owned()
}

fn record(graph: &mut Graph, module: &str, place: &str, text: &str, prefix: &str, depth: usize) {
    let uses = graph.entry(module.to_owned()).or_default();
    for (mut used, line) in crate_refs(text, prefix, depth) {
        if prefix == "crate::state::" {
            // Short names exported by state.rs.
            used = match used.as_str() {
                "Entities" => "entities".into(),
                "Level" => "level".into(),
                "MobData" => "mob".into(),
                "PlayerData" => "player".into(),
                _ => used,
            };
        }
        if used != module {
            uses.entry(used)
                .or_insert_with(|| format!("{GAME_SRC}/{place}:{line}"));
        }
    }
}

/// The non-test Rust files under `path` (a file or a directory).
fn collect(path: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            collect(&entry.path(), out)?;
        }
        return Ok(());
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let test = name == "tests.rs" || name.ends_with("_tests.rs");
    if name.ends_with(".rs") && !test {
        out.push(path.to_path_buf());
    }
    Ok(())
}

/// Top-level names in `crate::` paths and grouped imports, with 1-based lines.
/// Skip only the test module itself. Several modules declare their tests before production code.
fn crate_refs(text: &str, prefix: &str, depth: usize) -> Vec<(String, usize)> {
    let mut refs = Vec::new();
    let parents = "super::".repeat(depth.max(1));
    let mut group = 0usize;
    let mut test = false;
    let mut skip_until = None;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.split("//").next().unwrap_or_default();
        let trimmed = line.trim();
        if let Some(indent) = skip_until {
            if trimmed == "}" && line.len() == indent + 1 {
                skip_until = None;
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "#[cfg(test)]" || trimmed == "#[test]" {
            test = true;
            continue;
        }
        if test && !trimmed.starts_with('#') {
            test = false;
            if trimmed.ends_with('{') {
                skip_until = Some(line.len() - line.trim_start().len());
                continue;
            }
            if trimmed.ends_with(';') || trimmed.ends_with('}') {
                continue;
            }
        }
        let normalized;
        let mut rest = if line.contains(&parents) {
            normalized = line.replace(&parents, prefix);
            normalized.as_str()
        } else {
            line
        };
        if group > 0 {
            group = scan_group(rest, group, &mut refs, index + 1);
            continue;
        }
        while let Some(at) = rest.find(prefix) {
            let after = &rest[at + prefix.len()..];
            if let Some(inner) = after.strip_prefix('{') {
                group = scan_group(inner, 1, &mut refs, index + 1);
                break;
            }
            let name: String = after
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                refs.push((name, index + 1));
            }
            rest = after;
        }
    }
    refs
}

/// Reads the entries of a `crate::{...}` group at brace depth `depth` and returns the depth
/// after `text` (0 once the group is closed).
fn scan_group(text: &str, mut depth: usize, refs: &mut Vec<(String, usize)>, line: usize) -> usize {
    let mut start = depth == 1;
    let mut word = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' {
            if start {
                word.push(c);
            }
            continue;
        }
        if start && !word.is_empty() {
            refs.push((std::mem::take(&mut word), line));
            start = false;
        }
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 1 => start = true,
            _ => {}
        }
        if depth == 0 {
            return 0;
        }
    }
    if start && !word.is_empty() {
        refs.push((word, line));
    }
    depth
}

fn module_problems(graph: &Graph) -> Vec<String> {
    let mut problems = Vec::new();
    let mut layers = BTreeMap::new();
    for (index, &(_, modules)) in GAME_LAYERS.iter().enumerate() {
        for &name in modules {
            if layers.insert(name, index).is_some() || !graph.contains_key(name) {
                problems.push(format!("game module `{name}` duplicated or missing"));
            }
        }
    }
    for (module, deps) in graph {
        let Some(&layer) = layers.get(module.as_str()) else {
            problems.push(format!(
                "game module `{module}` has no layer in GAME_LAYERS"
            ));
            continue;
        };
        for (used, place) in deps {
            if let Some(&other) = layers.get(used.as_str())
                && other > layer
            {
                problems.push(format!(
                    "{place}: `{module}` ({}) uses `{used}` ({}) above it",
                    GAME_LAYERS[layer].0, GAME_LAYERS[other].0
                ));
            }
        }
    }
    problems.extend(cycle_problems(graph, CYCLIC_EDGES));
    problems
}

fn cycle_problems(graph: &Graph, allowed: &[(&str, &str)]) -> Vec<String> {
    let mut remaining: BTreeSet<_> = allowed
        .iter()
        .flat_map(|&(from, targets)| {
            targets
                .split_whitespace()
                .map(move |to| (from.to_owned(), to.to_owned()))
        })
        .collect();
    let mut problems = Vec::new();
    for component in components(graph).into_iter().filter(|c| c.len() > 1) {
        for from in &component {
            for (to, place) in &graph[from] {
                if component.contains(to) && !remaining.remove(&(from.clone(), to.clone())) {
                    problems.push(format!(
                        "{place}: new cyclic game dependency `{from}` -> `{to}`"
                    ));
                }
            }
        }
    }
    for (from, to) in remaining {
        problems.push(format!(
            "remove `{from}` -> `{to}` from CYCLIC_EDGES: no longer cyclic"
        ));
    }
    problems
}

/// The strongly connected components of the module graph (Tarjan).
fn components(graph: &Graph) -> Vec<BTreeSet<String>> {
    struct State<'a> {
        graph: &'a Graph,
        index: BTreeMap<&'a str, (usize, usize)>,
        stack: Vec<&'a str>,
        on_stack: BTreeSet<&'a str>,
        out: Vec<BTreeSet<String>>,
    }
    fn visit<'a>(s: &mut State<'a>, v: &'a str) {
        let n = s.index.len();
        s.index.insert(v, (n, n));
        s.stack.push(v);
        s.on_stack.insert(v);
        let graph = s.graph;
        for w in graph[v].keys().filter(|w| graph.contains_key(*w)) {
            let w = w.as_str();
            if !s.index.contains_key(w) {
                visit(s, w);
                let low = s.index[w].1;
                let entry = s.index.entry(v).or_default();
                entry.1 = entry.1.min(low);
            } else if s.on_stack.contains(w) {
                let low = s.index[w].0;
                let entry = s.index.entry(v).or_default();
                entry.1 = entry.1.min(low);
            }
        }
        if s.index[v].0 == s.index[v].1 {
            let mut component = BTreeSet::new();
            while let Some(w) = s.stack.pop() {
                s.on_stack.remove(w);
                component.insert(w.to_owned());
                if w == v {
                    break;
                }
            }
            s.out.push(component);
        }
    }
    let mut state = State {
        graph,
        index: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        out: Vec::new(),
    };
    for v in graph.keys() {
        if !state.index.contains_key(v.as_str()) {
            visit(&mut state, v);
        }
    }
    state.out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_paths_and_groups_but_not_tests() {
        let text = "use crate::a::X;\nuse crate::{b::{Y, Z}, c,\n    d::W};\nfn f() { \
                    crate::e::g(); } // crate::h\n#[cfg(test)]\nmod tests { use crate::t; }\ncrate::f::run();\nuse super::super::g::G;\n#[cfg(test)]\nmod more;\ncrate::i::run();\n";
        let names: Vec<String> = crate_refs(text, "crate::", 2)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, ["a", "b", "c", "d", "e", "f", "g", "i"]);
    }

    #[test]
    fn finds_cycles() {
        let edge = |to: &[&str]| -> BTreeMap<String, String> {
            to.iter()
                .map(|t| ((*t).to_owned(), String::new()))
                .collect()
        };
        let graph = Graph::from([
            ("a".into(), edge(&["b"])),
            ("b".into(), edge(&["a", "c"])),
            ("c".into(), edge(&[])),
        ]);
        let mut sizes: Vec<usize> = components(&graph).iter().map(BTreeSet::len).collect();
        sizes.sort_unstable();
        assert_eq!(sizes, [1, 2]);
        let allowed = [("a", "b"), ("b", "a")];
        assert_eq!(cycle_problems(&graph, &allowed), Vec::<String>::new());
        assert_eq!(cycle_problems(&Graph::new(), &allowed).len(), 2);
        let mut expanded = graph;
        expanded.insert("c".into(), edge(&["a"]));
        assert_eq!(cycle_problems(&expanded, &allowed).len(), 2);
        expanded.insert("a".into(), edge(&["b", "c"]));
        assert_eq!(cycle_problems(&expanded, &allowed).len(), 3);
    }

    #[test]
    fn a_crate_may_not_depend_upwards() {
        let deps = BTreeMap::from([
            (
                "soulshale-item".to_owned(),
                BTreeSet::from(["soulshale-game".to_owned()]),
            ),
            ("soulshale-game".to_owned(), BTreeSet::new()),
            ("soulshale-new".to_owned(), BTreeSet::new()),
        ]);
        assert_eq!(crate_problems(&deps).len(), 2);
    }
}
