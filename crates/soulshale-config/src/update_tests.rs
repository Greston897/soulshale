//! The tests of the generated and completed `soulshale.toml` (moved out of `lib.rs` along a
//! clear seam: the file may have at most 1500 lines, `cargo xtask lints`).

use super::*;

/// The value at a dotted key of a parsed file.
fn lookup<'a>(table: &'a toml::Table, parts: &[&str]) -> Option<&'a toml::Value> {
    let (last, parents) = parts.split_last()?;
    let mut table = table;
    for part in parents {
        table = table.get(*part)?.as_table()?;
    }
    table.get(*last)
}

/// The generated file shows the mode, every rule of the catalogue commented out with its
/// value in that mode, and the example sections at the end.
#[test]
fn the_generated_file_lists_every_setting_and_the_examples() {
    let text = default_soulshale_toml();
    assert!(text.contains("profile = \"performance\""), "{text}");
    assert!(text.contains(EXAMPLE_MARKER), "{text}");
    assert!(text.contains("#[schedule]"), "{text}");
    assert!(
        text.contains("#[worlds.\"minecraft:the_nether\"]"),
        "{text}"
    );
    assert!(text.contains("#[extra-worlds.lobby]"), "{text}");
    let all: Vec<&RuleInfo> = ServerRules::RULES
        .iter()
        .chain(WorldRules::RULES.iter())
        .collect();
    for info in &all {
        // Rule names repeat between tables (`enabled`, `interval`): every rule needs its
        // own commented line.
        let same_name = all.iter().filter(|r| r.name == info.name).count();
        let commented = text.matches(&format!("#{} = ", info.name)).count();
        let active = text.matches(&format!("\n{} = ", info.name)).count();
        assert!(
            commented + active >= same_name,
            "{} ({}) is missing from the generated file ({commented} commented, {active} active, {same_name} rules)",
            info.key,
            info.name
        );
    }
    edit::validate(&text).unwrap_or_else(|e| panic!("{e}"));
}

/// A file written before the rules existed gets every missing setting, commented out in its
/// own table, and the example sections; its own keys and comments stay, and a second run
/// changes nothing.
#[test]
fn an_old_file_gets_the_missing_settings_and_keeps_its_own() {
    let text =
        "# my server\nprofile = \"performance\"\n[performance.tick]\nparallel-dimensions = false\n";
    let table: toml::Table = text.parse().unwrap();
    let updated = update_soulshale_toml(text, &table, Profile::Performance)
        .expect("it adds the missing settings");
    assert!(updated.starts_with(text), "the operator's text stays first");
    assert!(updated.contains(EXAMPLE_MARKER), "{updated}");
    assert!(updated.contains("#hide-durability = "), "{updated}");
    assert!(updated.contains("#generator = "), "{updated}");
    assert!(updated.contains("##generator = \"flat\""), "{updated}");
    // The operator's own key stays set and active.
    let reparsed: toml::Table = updated.parse().unwrap();
    assert_eq!(
        lookup(&reparsed, &["performance", "tick", "parallel-dimensions"])
            .and_then(toml::Value::as_bool),
        Some(false)
    );
    edit::validate(&updated).unwrap_or_else(|e| panic!("{e}"));
    // A second run changes nothing.
    assert_eq!(
        update_soulshale_toml(&updated, &reparsed, Profile::Performance),
        None
    );
}

/// Setting a key of the last rule table leaves the example keys alone: they are written
/// `##key = value` and can never be uncommented by a rule's key.
#[test]
fn setting_the_last_groups_key_leaves_the_examples_alone() {
    let text = default_soulshale_toml();
    let path = edit::KeyPath::parse("anticheat.obfuscation.items.hide-durability")
        .unwrap_or_else(|e| panic!("{e}"));
    let set = edit::set_in_text(&text, &path, &toml::Value::Boolean(true))
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(set.lines().count(), text.lines().count());
    let table: toml::Table = set.parse().unwrap();
    assert_eq!(
        lookup(
            &table,
            &["anticheat", "obfuscation", "items", "hide-durability"]
        )
        .and_then(toml::Value::as_bool),
        Some(true)
    );
    // No example key became active anywhere.
    assert!(set.contains("##generator = \"flat\""), "{set}");
    assert!(set.contains("##countdown = "), "{set}");
    assert!(
        lookup(&table, &["generation", "generator"]).is_none(),
        "an example key was uncommented"
    );
    assert!(
        lookup(&table, &["restart", "countdown"]).is_none(),
        "an example key was uncommented"
    );
    edit::validate(&set).unwrap_or_else(|e| panic!("{e}"));
}

/// The performance mode is the hard-wired default: a fresh file says it, and the bare
/// `profile = "balanced"` line earlier versions generated is moved to it once - while an
/// explicit `profile = "balanced" # keep` and every other choice stay as they are.
#[test]
fn the_performance_mode_is_the_default() {
    assert_eq!(Profile::default(), Profile::Performance);
    let text = default_soulshale_toml();
    assert!(text.contains("profile = \"performance\""), "{text}");
    assert!(text.contains("performance (default)"), "{text}");
    // The old generated default line is moved to the hard-wired mode.
    let dir =
        std::env::temp_dir().join(format!("soulshale-default-profile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(crate::SOULSHALE_FILE);
    std::fs::write(&file, "# mine\nprofile = \"balanced\"\n").unwrap();
    let config = Config::load(&dir).unwrap();
    assert_eq!(config.profile, Profile::Performance);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("profile = \"performance\""), "{text}");
    assert!(text.contains("# mine"), "{text}");
    // An explicit choice stays as it is, and so does every other profile.
    std::fs::write(&file, "profile = \"balanced\" # keep\n").unwrap();
    let config = Config::load(&dir).unwrap();
    assert_eq!(config.profile, Profile::Balanced);
    std::fs::write(&file, "profile = \"vanilla\"\n").unwrap();
    let config = Config::load(&dir).unwrap();
    assert_eq!(config.profile, Profile::Vanilla);
    // A file without a profile runs the default and gets it written once.
    std::fs::write(&file, "# mine\n").unwrap();
    let config = Config::load(&dir).unwrap();
    assert_eq!(config.profile, Profile::Performance);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("profile = \"performance\""), "{text}");
    assert!(text.contains("# mine"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
