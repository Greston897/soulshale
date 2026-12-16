//! The layer check, part of `cargo xtask lints`: crates depend only downwards, and inside
//! `soulshale-game` the base modules stay below the simulation and no new module cycle appears.
//!
//! - **Crates:** every crate in `crates/` has a layer in [`CRATE_LAYERS`]; a normal dependency
//!   may only point to a crate of the same layer or a lower one. A new crate names its layer here.
//! - **Game modules:** every top-level module of `soulshale-game` is either a base module
//!   ([`GAME_BASE`]: it uses only other base modules of the crate) or one of the simulation
//!   modules ([`GAME_CYCLE`]), which form one cycle as Vanilla's own domain does (a block spawns
//!   a mob, a mob changes blocks, a player uses both). Any other cycle fails, a module joining
//!   the cycle must be added to the list by hand, and a module that left it must move to
//!   [`GAME_BASE`], so the cycle can only shrink unnoticed. Test code does not count.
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

/// The game modules below the simulation: they use only each other (and the crates below).
const GAME_BASE: [&str; 10] = [
    "blocking",
    "item",
    "item_obfuscation",
    "poi",
    "random_sequences",
    "recipe",
    "scoreboard",
    "seeds",
    "stats",
    "tags",
];

/// The simulation modules: one cycle, like Vanilla's domain.
const GAME_CYCLE: [&str; 42] = [
    "advancements",
    "block",
    "book",
    "boss_bar",
    "carried",
    "crossbow",
    "decoration",
    "durability",
    "effect",
    "elytra",
    "enchant",
    "entities",
    "equip",
    "experience_orb",
    "firework",
    "fishing",
    "gameplay_actions",
    "gameplay_events",
    "hook_events",
    "hooks",
    "inventory",
    "inventory_events",
    "item_entity",
    "level",
    "lightning",
    "loot",
    "map",
    "menu",
    "minecart",
    "mob",
    "npc",
    "player",
    "plugin_state",
    "portal",
    "presence",
    "raid",
    "riding",
    "spear",
    "survival",
    "totem",
    "trident",
    "vehicle",
];

pub fn check(root: &Path) -> Result<()> {
    let mut problems = crate_problems(&crate::crate_map::actual(root)?);
    let graph = module_graph(&root.join(GAME_SRC))?;
    problems.extend(module_problems(&graph));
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

fn module_graph(src: &Path) -> Result<Graph> {
    let mut graph = Graph::new();
    let entries = std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let module = name.strip_suffix(".rs").unwrap_or(&name).to_owned();
        if module == "lib" {
            continue;
        }
        let uses = graph.entry(module.clone()).or_default();
        let mut files = Vec::new();
        collect(&entry.path(), &mut files);
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let place = file
                .strip_prefix(src)
                .unwrap_or(&file)
                .display()
                .to_string();
            for (used, line) in crate_refs(&text) {
                if used != module {
                    uses.entry(used)
                        .or_insert_with(|| format!("{GAME_SRC}/{place}:{line}"));
                }
            }
        }
    }
    Ok(graph)
}

/// The non-test Rust files under `path` (a file or a directory).
fn collect(path: &Path, out: &mut Vec<std::path::PathBuf>) {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            collect(&entry.path(), out);
        }
        return;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let test = name == "tests.rs" || name.ends_with("_tests.rs");
    if name.ends_with(".rs") && !test {
        out.push(path.to_path_buf());
    }
}

/// The top-level modules named by `crate::` paths in the code before a trailing test module,
/// with their 1-based lines. In a group (`crate::{a::X, b}`) each entry counts.
fn crate_refs(text: &str) -> Vec<(String, usize)> {
    let mut refs = Vec::new();
    let mut group = 0usize;
    for (index, raw) in text.lines().enumerate() {
        let line = raw.split("//").next().unwrap_or_default();
        if raw.trim_start().starts_with("#[cfg(test)]") && group == 0 {
            let rest: String = text.lines().skip(index + 1).take(1).collect();
            if rest.trim_start().starts_with("mod ") {
                break;
            }
        }
        let mut rest = line;
        if group > 0 {
            group = scan_group(rest, group, &mut refs, index + 1);
            continue;
        }
        while let Some(at) = rest.find("crate::") {
            let after = &rest[at + "crate::".len()..];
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
    for module in graph.keys() {
        let declared =
            GAME_BASE.contains(&module.as_str()) || GAME_CYCLE.contains(&module.as_str());
        if !declared {
            problems.push(format!(
                "game module `{module}` is in neither GAME_BASE nor GAME_CYCLE"
            ));
        }
    }
    for listed in GAME_BASE.iter().chain(&GAME_CYCLE) {
        if !graph.contains_key(*listed) {
            problems.push(format!(
                "game module `{listed}` is listed but does not exist"
            ));
        }
    }
    for base in GAME_BASE {
        for (used, place) in graph.get(base).into_iter().flatten() {
            if !GAME_BASE.contains(&used.as_str()) && graph.contains_key(used) {
                problems.push(format!(
                    "{place}: base module `{base}` uses `{used}` of the simulation"
                ));
            }
        }
    }
    for component in components(graph).into_iter().filter(|c| c.len() > 1) {
        let cycle = component.iter().any(|m| GAME_CYCLE.contains(&m.as_str()));
        for module in &component {
            if !cycle {
                problems.push(format!(
                    "game module `{module}` is in a new module cycle {component:?}"
                ));
            } else if !GAME_CYCLE.contains(&module.as_str()) {
                problems.push(format!(
                    "game module `{module}` joined the simulation cycle: break the edge, or add \
                     it to GAME_CYCLE"
                ));
            }
        }
        if cycle {
            for listed in GAME_CYCLE.iter().filter(|m| !component.contains(**m)) {
                problems.push(format!(
                    "game module `{listed}` left the cycle: move it to GAME_BASE"
                ));
            }
        }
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
                    crate::e::g(); } // crate::h\n#[cfg(test)]\nmod tests { use crate::t; }\n";
        let names: Vec<String> = crate_refs(text).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e"]);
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
