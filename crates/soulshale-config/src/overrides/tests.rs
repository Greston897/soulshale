use super::*;
use crate::{Config, EnvOverrides};

fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |name| {
        pairs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }
}

#[test]
fn property_vars_skip_empty_and_keep() {
    let found = property_vars(vars(&[
        ("SOULSHALE_DIFFICULTY", "default"),
        ("SOULSHALE_WHITE_LIST", "default"),
        ("SOULSHALE_MAX_PLAYERS", ""),
        ("SOULSHALE_MOTD", "default"),
        ("SOULSHALE_HARDCORE", "false"),
    ]));
    assert_eq!(found.len(), 2);
    assert!(found.contains(&("motd", "default".to_owned())));
    assert!(found.contains(&("hardcore", "false".to_owned())));
}

#[test]
fn properties_report_replaced_file_values() {
    let file = ServerProperties::from_map(
        &[
            ("difficulty", "hard"),
            ("max-players", "20"),
            ("motd", "Hello"),
            ("rcon.password", "secret"),
            ("server-port", "25566"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
    );
    let set: Vec<(&'static str, String)> = vec![
        ("difficulty", "easy".to_owned()),
        ("max-players", "50".to_owned()),
        ("motd", "Hello".to_owned()),
        ("rcon.password", "other".to_owned()),
        ("server-port", "25565".to_owned()),
    ];
    let (effective, report) = apply_properties(&file, &set);
    assert_eq!(effective.max_players, 50);
    assert_eq!(effective.server_port, 25565);
    let lines: Vec<(&str, &str, &str, bool)> = report
        .iter()
        .map(|o| {
            (
                o.key.as_str(),
                o.value.as_str(),
                o.file_value.as_str(),
                o.default,
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            ("difficulty", "easy", "hard", true),
            ("max-players", "50", "20", false),
            ("rcon.password", "<redacted>", "<redacted>", false),
        ]
    );
    assert!(
        report[0]
            .to_string()
            .contains("SOULSHALE_DIFFICULTY=\"easy\" (the default)")
    );
    assert_eq!(apply_properties(&file, &[]).1, Vec::new());
}

fn build(toml: &str, env: &[(&str, &str)]) -> (Config, Vec<Override>) {
    let env = EnvOverrides::from_vars(env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    match Config::build(ServerProperties::default(), toml.parse().unwrap(), &env) {
        Ok(built) => built,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn profile_of_the_file_wins_over_keep_and_is_reported() {
    let (config, report) = build("profile = \"vanilla\"\n", &[("SOULSHALE_PROFILE", KEEP)]);
    assert_eq!(config.profile, Profile::Vanilla);
    assert_eq!(report, Vec::new());

    let (config, report) = build(
        "profile = \"vanilla\"\n",
        &[("SOULSHALE_PROFILE", "performance")],
    );
    assert_eq!(config.profile, Profile::Performance);
    assert_eq!(report.len(), 1);
    assert_eq!(
        (
            report[0].key.as_str(),
            report[0].file_value.as_str(),
            report[0].default
        ),
        ("profile", "vanilla", true)
    );
}

#[test]
fn rules_report_only_replaced_file_values() {
    let toml = "profile = \"balanced\"\n\
                [performance.budget]\ncpu = 2.0\n\
                [exploits]\ntnt-duplication = true\n\
                [worlds.\"minecraft:the_nether\".exploits]\ncarpet-duplication = true\n";
    let (_, report) = build(
        toml,
        &[
            ("SOULSHALE_PERFORMANCE__BUDGET__CPU", "4"),
            ("SOULSHALE_EXPLOITS__TNT_DUPLICATION", "true"),
            ("SOULSHALE_EXPLOITS__CARPET_DUPLICATION", "false"),
            ("SOULSHALE_EXPLOITS__RAIL_DUPLICATION", "true"),
        ],
    );
    let mut lines: Vec<(&str, &str, &str, bool)> = report
        .iter()
        .map(|o| {
            (
                o.key.as_str(),
                o.value.as_str(),
                o.file_value.as_str(),
                o.default,
            )
        })
        .collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        vec![
            ("performance.budget.cpu", "4.0", "2.0", false),
            (
                "worlds.\"minecraft:the_nether\".exploits.carpet-duplication",
                "false",
                "true",
                true
            ),
        ]
    );
}

#[test]
fn retired_profile_names_still_select_their_replacement() {
    for (old, new) in [
        ("paper", Profile::Balanced),
        ("technical", Profile::Vanilla),
    ] {
        let (config, _) = build("", &[("SOULSHALE_PROFILE", old)]);
        assert_eq!(config.profile, new, "SOULSHALE_PROFILE={old}");
        let (config, _) = build(&format!("profile = \"{old}\"\n"), &[]);
        assert_eq!(config.profile, new, "profile = {old:?}");
    }
    assert!(
        Config::build(
            ServerProperties::default(),
            "profile = \"folia\"\n".parse().unwrap(),
            &EnvOverrides::default()
        )
        .is_err()
    );
}

#[test]
fn retired_profile_in_the_file_is_rewritten_once() {
    for (old, new) in [("paper", "balanced"), ("technical", "vanilla")] {
        let dir = std::env::temp_dir().join(format!(
            "soulshale-retired-profile-{old}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(crate::SOULSHALE_FILE);
        std::fs::write(&file, format!("# mine\nprofile = \"{old}\" # chosen\n")).unwrap();
        let config = Config::load(&dir).unwrap();
        assert_eq!(config.profile.name(), new);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with(&format!("# mine\nprofile = \"{new}\" # chosen\n")),
            "{text}"
        );
        // The file is completed with every setting it does not show yet.
        assert!(text.contains("# --- Sections you can add ---"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn voice_section_moves_once_into_the_voice_plugin() {
    let dir = std::env::temp_dir().join(format!("soulshale-voice-move-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(crate::SOULSHALE_FILE);
    let original =
        "profile = \"vanilla\"\n\n[voice]\nenabled = true\nport = 24500\nhost = \"play.example\"\n";
    std::fs::write(&file, original).unwrap();
    Config::load(&dir).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("profile = \"vanilla\"\n"), "{text}");
    assert!(!text.contains("[voice]"), "{text}");
    // The file is completed with every setting it does not show yet.
    assert!(text.contains("# --- Sections you can add ---"), "{text}");
    let plugin = dir
        .join("plugins")
        .join(crate::VOICE_PLUGIN)
        .join("config.toml");
    let moved: toml::Table = std::fs::read_to_string(&plugin).unwrap().parse().unwrap();
    assert_eq!(
        moved.get("port").and_then(toml::Value::as_integer),
        Some(24500)
    );
    assert_eq!(
        moved.get("host").and_then(toml::Value::as_str),
        Some("play.example")
    );
    assert!(!moved.contains_key("enabled"));
    // An existing plugin configuration is never overwritten.
    std::fs::write(&file, original).unwrap();
    std::fs::write(&plugin, "port = 1\n").unwrap();
    Config::load(&dir).unwrap();
    assert_eq!(std::fs::read_to_string(&plugin).unwrap(), "port = 1\n");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("[voice]"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The performance mode really applies its strongest optimisations - alternate-current redstone,
/// dynamic activation on, wider item merging, a longer monster interval - while the balanced
/// mode keeps Vanilla's values for those.
#[test]
fn the_performance_mode_sets_its_values() {
    let (vanilla, _) = build("profile = \"vanilla\"\n", &[]);
    let (balanced, _) = build("profile = \"balanced\"\n", &[]);
    let (performance, _) = build("profile = \"performance\"\n", &[]);
    assert_eq!(performance.profile, Profile::Performance);
    assert_eq!(
        performance.server.redstone.implementation,
        crate::RedstoneImplementation::AlternateCurrent
    );
    assert_eq!(
        balanced.server.redstone.implementation,
        crate::RedstoneImplementation::Vanilla
    );
    assert_eq!(
        vanilla.server.redstone.implementation,
        crate::RedstoneImplementation::Vanilla
    );
    let world = |c: &Config| c.world_rules("minecraft:overworld");
    assert_eq!(world(&performance).activation.animals, 32);
    assert_eq!(world(&vanilla).activation.animals, 0);
    // Dynamic activation: off in Vanilla and balanced, on in performance.
    assert_eq!(
        world(&performance)
            .activation
            .dynamic_activation
            .start_distance,
        crate::DisabledOr::Value(12)
    );
    assert_eq!(
        world(&balanced)
            .activation
            .dynamic_activation
            .start_distance,
        crate::DisabledOr::Disabled
    );
    assert_eq!(
        world(&vanilla).activation.dynamic_activation.start_distance,
        crate::DisabledOr::Disabled
    );
    // Items merge wider and arrows despawn earlier, monsters spawn in slower rounds.
    assert_eq!(world(&performance).items.merge_radius, 2.5);
    assert_eq!(world(&balanced).items.merge_radius, 0.5);
    assert_eq!(world(&vanilla).items.merge_radius, 0.5);
    assert_eq!(world(&performance).items.arrow_despawn_ticks, 300);
    assert_eq!(world(&balanced).items.arrow_despawn_ticks, 1200);
    assert_eq!(world(&performance).spawning.monster_interval, 2);
    assert_eq!(world(&balanced).spawning.monster_interval, 1);
    assert_eq!(world(&vanilla).spawning.monster_interval, 1);
    // The performance mode ticks the dimensions in parallel like balanced.
    assert!(performance.server.tick.parallel_dimensions);
    assert!(!vanilla.server.tick.parallel_dimensions);
}

/// The performance mode accepts every documented profile value in the file and the environment
/// variable wins over it like for every profile.
#[test]
fn the_performance_mode_can_be_chosen_every_way() {
    let (config, _) = build("profile = \"performance\"\n", &[]);
    assert_eq!(config.profile, Profile::Performance);
    let (config, report) = build(
        "profile = \"balanced\"\n",
        &[("SOULSHALE_PROFILE", "performance")],
    );
    assert_eq!(config.profile, Profile::Performance);
    assert_eq!(report.len(), 1);
}
