#![allow(clippy::unwrap_used, reason = "test code")]

use soulshale_platform::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soulshale-fork-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Every file below `dir` with its bytes and modification time.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut files = Vec::new();
    files_below(dir, Path::new(""), &mut files).unwrap();
    let mut out: Vec<_> = files
        .into_iter()
        .map(|(rel, _)| {
            let path = dir.join(&rel);
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            (rel, fs::read(&path).unwrap(), modified)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn reserved() -> Reserved<'static> {
    Reserved {
        level_name: "world",
        extra_worlds: vec!["lobby"],
    }
}

fn fork(dir: &Path, name: &str) {
    let folder = dir.join(name);
    fs::create_dir_all(&folder).unwrap();
    ForkInfo {
        name: name.to_owned(),
        source: "minecraft:overworld".to_owned(),
        environment: Environment::Normal,
        created: 1,
        creative: false,
    }
    .write(&folder)
    .unwrap();
}

#[test]
fn only_forks_can_be_reset_or_deleted() {
    let dir = temp_dir("delete");
    // The default world and a configured extra world, even with a (planted) marker.
    fork(&dir, "world");
    fork(&dir, "lobby");
    fork(&dir, "world_nether");
    fs::create_dir_all(dir.join("survival")).unwrap();
    fork(&dir, "test");
    let reserved = reserved();
    for name in ["world", "WORLD", "world_nether", "world_the_end", "lobby"] {
        let refused = check_fork(&dir, &reserved, name).unwrap_err();
        assert!(refused.contains("not a fork"), "{name}: {refused}");
    }
    // A world folder without the marker, missing folders and names out of the folder.
    for name in [
        "survival",
        "missing",
        "../test",
        "test/..",
        "minecraft:test",
        "",
        ".",
    ] {
        assert!(check_fork(&dir, &reserved, name).is_err(), "{name}");
    }
    let (folder, info) = check_fork(&dir, &reserved, "test").unwrap();
    assert_eq!(folder, dir.join("test"));
    assert_eq!(info.source, "minecraft:overworld");
    assert_eq!(
        list(&dir)
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["lobby", "test", "world", "world_nether"]
    );
    #[cfg(unix)]
    {
        // A link to a fork is no fork folder of its own.
        std::os::unix::fs::symlink(dir.join("test"), dir.join("link")).unwrap();
        assert!(check_fork(&dir, &reserved, "link").is_err());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn new_forks_never_take_an_existing_folder() {
    let dir = temp_dir("new");
    fs::create_dir_all(dir.join("survival")).unwrap();
    let reserved = reserved();
    for name in [
        "world",
        "lobby",
        "world_the_end",
        "survival",
        "minecraft:x",
        "a/b",
        "x.fork-tmp",
    ] {
        assert!(check_new(&dir, &reserved, name).is_err(), "{name}");
    }
    assert_eq!(
        check_new(&dir, &reserved, "world-test").unwrap(),
        dir.join("world-test")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn copy_leaves_the_source_untouched() {
    let dir = temp_dir("copy");
    let source = dir.join("world/dimensions/minecraft/overworld");
    write(&source.join("region/r.0.0.mca"), &[1; 9000]);
    write(&source.join("entities/r.0.0.mca"), &[2; 100]);
    write(&source.join("data/chunks.dat"), b"tickets");
    write(&source.join("session.lock"), b"lock");
    write(&source.join("region/r.1.0.mca.tmp"), b"partial");
    let before = snapshot(&source);
    let target = dir.join("world-test/dimensions/minecraft/world-test");
    let progress = Progress::default();
    copy_tree(&source, &target, 4, &progress, &AtomicBool::new(false)).unwrap();
    assert_eq!(snapshot(&source), before, "the source changed");
    let copied = snapshot(&target);
    assert_eq!(copied.len(), 3);
    for ((a, bytes_a, _), (b, bytes_b, _)) in before
        .iter()
        .filter(|(p, ..)| !p.ends_with("session.lock") && !p.to_string_lossy().ends_with(".tmp"))
        .zip(&copied)
    {
        assert_eq!(a, b);
        assert_eq!(bytes_a, bytes_b);
    }
    assert_eq!(progress.done.load(Ordering::Relaxed), 9107);
    assert_eq!(progress.files.load(Ordering::Relaxed), 3);
    // Copies into the source (or around it) are refused before anything is written.
    let inside = source.join("region/fork");
    assert!(
        copy_tree(
            &source,
            &inside,
            1,
            &Progress::default(),
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert!(!inside.exists() || fs::read_dir(&inside).unwrap().next().is_none());
    let _ = fs::remove_dir_all(&inside);
    assert!(
        copy_tree(
            &source,
            &dir,
            1,
            &Progress::default(),
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert_eq!(snapshot(&source), before, "the source changed");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn creative_forks_give_the_game_mode_back() {
    let dir = temp_dir("visitors");
    let forks = Forks::default();
    let uuid = 7u128;
    // Nobody uses creative forks: nothing changes.
    assert_eq!(
        forks.mode_in(&dir, "minecraft:test", uuid, GameMode::Survival),
        None
    );
    forks.set_creative("minecraft:test", true);
    forks.set_creative("minecraft:other", true);
    assert_eq!(
        forks.mode_in(&dir, "minecraft:test", uuid, GameMode::Adventure),
        Some(GameMode::Creative)
    );
    // From one creative fork into another: the first mode stays kept.
    assert_eq!(
        forks.mode_in(&dir, "minecraft:other", uuid, GameMode::Creative),
        None
    );
    assert!(dir.join(VISITORS_FILE).is_file());
    // Kept over a restart, and given back in any other world (also after the fork is gone).
    let restarted = Forks::load(&dir);
    assert_eq!(
        restarted.mode_in(&dir, "minecraft:overworld", uuid, GameMode::Creative),
        Some(GameMode::Adventure)
    );
    assert!(!dir.join(VISITORS_FILE).exists());
    assert_eq!(
        restarted.mode_in(&dir, "minecraft:overworld", uuid, GameMode::Adventure),
        None
    );
    let _ = fs::remove_dir_all(&dir);
}
