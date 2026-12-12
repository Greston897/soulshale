//! The data fixers of `soulshale-datafix` on stored worlds: chunks of older versions decode
//! through the codec, and the upgrade of whole region folders matches Vanilla's.

use std::path::Path;

use soulshale_base::ChunkPos;
use soulshale_data::version::DATA_VERSION;
use soulshale_datafix::{OLDEST_DATA_VERSION, data_version, upgrade_chunk, upgrade_entity_chunk};
use soulshale_nbt::{Budget, Compound, Tag};

use crate::region::RegionFile;

fn get_str<'a>(c: &'a Compound, key: &str) -> Option<&'a str> {
    c.get(key).and_then(Tag::as_str)
}

fn list<'a>(c: &'a Compound, key: &str) -> &'a [Tag] {
    match c.get(key) {
        Some(Tag::List(list)) => &list.0,
        _ => &[],
    }
}

/// The records of a region folder by chunk position.
fn records(dir: &Path) -> Vec<(ChunkPos, Compound)> {
    let mut out = Vec::new();
    let Ok(entries) = soulshale_platform::fs::read_dir(dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let parts: Vec<&str> = name.split('.').collect();
        let [_, rx, rz, "mca"] = parts[..] else {
            continue;
        };
        let (rx, rz): (i32, i32) = (rx.parse().unwrap(), rz.parse().unwrap());
        let Some(mut region) = RegionFile::open(&path, false).unwrap() else {
            continue;
        };
        for i in 0..1024 {
            let pos = ChunkPos::new(rx * 32 + i % 32, rz * 32 + i / 32);
            // Damaged records are left out.
            if let Ok(Some((compression, data))) = region.read(pos)
                && let Ok(bytes) = compression.decompress(&data)
                && let Ok(root) =
                    soulshale_nbt::read::read_named(&mut bytes.as_slice(), &mut Budget::file())
            {
                out.push((pos, root));
            }
        }
    }
    out
}

/// The differences of two values, one line per differing path.
fn diff(path: &str, a: &Tag, b: &Tag, out: &mut Vec<String>) {
    match (a, b) {
        (Tag::Compound(a), Tag::Compound(b)) => {
            for (name, value) in a.iter() {
                match b.get(name) {
                    Some(other) => diff(&format!("{path}.{name}"), value, other, out),
                    None => out.push(format!("{path}.{name}: only ours {}", short(value))),
                }
            }
            for (name, value) in b.iter() {
                if a.get(name).is_none() {
                    out.push(format!("{path}.{name}: only Vanilla's {}", short(value)));
                }
            }
        }
        (Tag::List(a), Tag::List(b)) if a.0.len() == b.0.len() => {
            for (i, (a, b)) in a.0.iter().zip(&b.0).enumerate() {
                diff(&format!("{path}[{i}]"), a, b, out);
            }
        }
        _ if a == b => {}
        _ => out.push(format!("{path}: ours {} Vanilla's {}", short(a), short(b))),
    }
}

fn short(tag: &Tag) -> String {
    let s = soulshale_nbt::snbt::to_string(tag);
    if s.len() > 300 {
        format!("{}…", &s[..s.floor_char_boundary(300)])
    } else {
        s
    }
}

/// Our upgrade of worlds against Vanilla's `--forceUpgrade` of them: `SOULSHALE_DATAFIX_REFERENCE`
/// names folders (separated like `PATH`), each with an old world in `original/` and Vanilla's
/// upgrade of a copy in `run/world/` (the current server jar run once with `--forceUpgrade`,
/// without the world's chunk tickets in `data/chunks.dat`, so no chunk is saved again at
/// runtime); `scripts/reference-worlds.sh` makes them. Records Vanilla left at their old version
/// are skipped. Writes the differences to `diff.txt` in each folder.
#[test]
#[ignore = "needs SOULSHALE_DATAFIX_REFERENCE (scripts/reference-worlds.sh)"]
fn matches_vanilla_force_upgrade() {
    let references = std::env::var_os("SOULSHALE_DATAFIX_REFERENCE")
        .expect("SOULSHALE_DATAFIX_REFERENCE: make the worlds with scripts/reference-worlds.sh");
    let mut failures = Vec::new();
    for reference in std::env::split_paths(&references) {
        let (compared, differences) = compare_force_upgrade(&reference);
        eprintln!("{}: {compared} records compared", reference.display());
        assert!(compared > 0, "{}: no record compared", reference.display());
        if differences > 0 {
            failures.push(format!(
                "{differences} differences, see {}",
                reference.join("diff.txt").display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Compares one reference folder of [`matches_vanilla_force_upgrade`]; returns the records
/// compared and the differences found.
fn compare_force_upgrade(reference: &Path) -> (usize, usize) {
    let mut lines = Vec::new();
    let mut compared = 0;
    for (old, new, dimension) in [
        ("", "dimensions/minecraft/overworld", "minecraft:overworld"),
        (
            "DIM-1",
            "dimensions/minecraft/the_nether",
            "minecraft:the_nether",
        ),
        ("DIM1", "dimensions/minecraft/the_end", "minecraft:the_end"),
    ] {
        for kind in ["entities", "region"] {
            let ours = records(&reference.join("original").join(old).join(kind));
            let theirs = records(&reference.join("run/world").join(new).join(kind));
            for (pos, mut root) in ours {
                let Some((_, vanilla)) = theirs.iter().find(|(p, _)| *p == pos) else {
                    continue;
                };
                if data_version(vanilla) != i64::from(DATA_VERSION)
                    || data_version(&root) < i64::from(OLDEST_DATA_VERSION)
                {
                    continue;
                }
                if kind == "entities" {
                    upgrade_entity_chunk(&mut root);
                } else {
                    upgrade_chunk(&mut root, dimension);
                }
                compared += 1;
                let mut out = Vec::new();
                diff(
                    "",
                    &Tag::Compound(root),
                    &Tag::Compound(vanilla.clone()),
                    &mut out,
                );
                for line in out {
                    lines.push(format!("{dimension} {kind} {pos:?}{line}"));
                }
            }
        }
    }
    soulshale_platform::fs::write(reference.join("diff.txt"), lines.join("\n")).unwrap();
    (compared, lines.len())
}

/// A chunk of 1.21.1 decodes through the data fixers.
#[test]
fn old_chunks_decode() {
    let chunks = crate::chunk_nbt::tests::golden_26_3();
    let codec = crate::chunk_nbt::tests::codec(&chunks);
    for (pos, _, mut root) in chunks {
        root.insert("DataVersion", 3955);
        codec.read(pos, &root).unwrap();
    }
}

/// The entity chunks of a 1.21.1 world (`escape_room` of the parity corpus, from its download
/// cache when present) load with every boat of the old single type split by wood.
#[test]
fn escape_room_entities_upgrade() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let zip = Path::new(&home)
        .join(".cache/soulshale/parity-worlds/escape_room/download/escape_room.zip");
    let Ok(file) = soulshale_platform::fs::File::open(&zip) else {
        eprintln!("skipped: {} is not there", zip.display());
        return;
    };
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let dir = std::env::temp_dir().join(format!("soulshale-datafix-{}", std::process::id()));
    soulshale_platform::fs::create_dir_all(&dir).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry
            .name()
            .map(std::borrow::Cow::into_owned)
            .unwrap_or_default();
        if let Some(region) = name.strip_prefix("Escape/entities/")
            && region.ends_with(".mca")
        {
            let mut out = soulshale_platform::fs::File::create(dir.join(region)).unwrap();
            std::io::copy(&mut entry, &mut out).unwrap();
        }
    }
    let records = records(&dir);
    soulshale_platform::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(
        records,
        [] as [(soulshale_base::ChunkPos, soulshale_nbt::Compound); 0]
    );
    let mut boats = 0;
    for (pos, mut root) in records {
        assert_eq!(data_version(&root), 3955);
        let entities = crate::chunk_nbt::read_entities(pos, &root).unwrap().value;
        upgrade_entity_chunk(&mut root);
        assert_eq!(entities.len(), list(&root, "Entities").len());
        for entity in list(&root, "Entities").iter().filter_map(Tag::as_compound) {
            let id = get_str(entity, "id").unwrap_or("");
            assert!(
                !matches!(id, "minecraft:boat" | "minecraft:chest_boat"),
                "{pos:?}: {id}"
            );
            if id == "minecraft:birch_chest_boat" {
                boats += 1;
                assert!(
                    matches!(entity.get("CustomName"), Some(Tag::String(name)) if name == "Web")
                );
            }
        }
    }
    assert!(boats > 0);
}
