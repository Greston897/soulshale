//! Server ticks of typical scenes, ticked by the scenario server (`vanilla` profile, compute
//! jobs inline, the real server's level tick): one iteration is one tick (`world.step()`), for
//! the toggle scenes a `fill` that switches the sources plus one tick.
//!
//! - `tick/mobs_mixed_1000`: zombies, villagers, cows, sheep, bats and cod at night (mob AI,
//!   pathfinding, movement and collision).
//! - `tick/village_ai_poi`: 16 villagers and 32 zombies at night among beds, composters and
//!   bells (villager POI sensors and zombie `MoveThroughVillageGoal`).
//! - `tick/items_500`: 500 dropped items that fall and lie on the ground (item physics).
//! - `tick/animals_200` and `tick/animals_200_players_8`: wandering animals alone and with
//!   eight players watching them; the difference is the players' share, mostly the entity
//!   tracker (movement packets for every watcher).
//! - `tick/hoppers_busy`: 256 rings of 4 hoppers passing items around; `tick/hoppers_idle`: a
//!   storage hall of 4 096 hoppers where nothing moves.
//! - `tick/redstone_dust_toggle`: 32 lines of 15 redstone dust switched on or off every tick
//!   (block updates and power propagation).
//! - `tick/repeaters_toggle`: 32 lines of 15 repeaters fed a pulse every other tick (scheduled
//!   ticks).
//! - `tick/random_ticks_farm` and `tick/random_ticks_farm_wide`: 96 × 96 and 256 × 256 wheat
//!   on farmland at the default random tick speed.
//! - `tick/special_block_entities_idle`: idle mob spawners, trial spawners and bells, without
//!   nearby players.
//!
//! Needs the Vanilla data pack (`$SOULSHALE_CACHE`, default `<workspace>/target/vanilla-cache`).
//! Under `cargo xtask callgrind -p soulshale-test --bench tick -- <filter>` the cost per tick
//! is the difference of a `MICROBENCH_SMOKE_ITERS=N` and a `MICROBENCH_SMOKE_ITERS=2N` run.

use microbench::{Bench, bench_group, bench_main};
use soulshale_base::BlockPos;
use soulshale_test::scenario::Scenario;
use soulshale_test::world::{Execution, ScenarioWorld, parse_state};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The floor of the flat world: the first free block row.
const Y: i32 = -60;

/// A scenario world of `size` × `size` blocks with `extra` scenario keys, set up by `commands`.
fn world(
    name: &str,
    size: i32,
    extra: &serde_json::Value,
    commands: &[String],
) -> Box<dyn ScenarioWorld> {
    let mut text = serde_json::json!({
        "description": name,
        "dimensions": true,
        "region": [[0, -64, 0], [size, -50, size]],
        "ticks": 1,
    });
    if let (Some(text), Some(extra)) = (text.as_object_mut(), extra.as_object()) {
        text.extend(extra.clone());
    }
    let scenario = Scenario::parse(name, &text.to_string()).unwrap();
    let mut world = soulshale_test::server_world::factory(&scenario.world, Execution::Serial);
    for line in commands {
        world.command(line).unwrap();
    }
    world.settle_light();
    world.add_entities(&scenario.entities, 0).unwrap();
    world.settle_light();
    world
}

/// Ticks of `world`, one per iteration.
fn ticks(c: &mut Bench, name: &str, setup: impl FnOnce() -> Box<dyn ScenarioWorld>) {
    c.bench_function(name, |b| {
        let mut world = setup();
        b.iter(|| tick(world.as_mut()));
    });
}

/// One tick; its own function so callgrind can collect only the ticks.
#[inline(never)]
fn tick(world: &mut dyn ScenarioWorld) {
    world.step();
}

/// The side of the smallest square with `count` places.
fn side(count: usize) -> usize {
    let side = count.isqrt();
    if side * side < count { side + 1 } else { side }
}

/// `count` mobs of `kinds` in a square 3 blocks apart; fish in a pool under their place.
fn mobs(kinds: &[&str], count: usize, players: usize) -> (Vec<serde_json::Value>, i32) {
    let side = side(count);
    let mut entities = Vec::new();
    for i in 0..count {
        let kind = kinds[i % kinds.len()];
        let (x, z) = (
            i32::try_from(i % side).unwrap() * 3,
            i32::try_from(i / side).unwrap() * 3,
        );
        let y = if kind == "cod" { Y - 2 } else { Y };
        entities.push(serde_json::json!({
            "name": format!("m{i}"),
            "type": format!("minecraft:{kind}"),
            "pos": [f64::from(x) + 1.5, f64::from(y), f64::from(z) + 1.5],
            "seed": i,
            "finalize": false,
        }));
    }
    let size = i32::try_from(side).unwrap() * 3;
    for i in 0..players {
        let at = f64::from(size) * (f64::from(u32::try_from(i).unwrap()) + 0.5)
            / f64::from(u32::try_from(players).unwrap());
        entities.push(serde_json::json!({
            "name": format!("p{i}"),
            "type": "minecraft:player",
            "pos": [at, f64::from(Y), at],
        }));
    }
    (entities, size)
}

fn mob_scenes(c: &mut Bench) {
    ticks(c, "tick/mobs_mixed_1000", || {
        let kinds = ["zombie", "villager", "cow", "sheep", "bat", "cod"];
        let (entities, size) = mobs(&kinds, 1000, 0);
        let side = side(1000);
        let pools: Vec<String> = (0..1000)
            .filter(|i| kinds[i % kinds.len()] == "cod")
            .map(|i| {
                let (x, z) = ((i % side) * 3, (i / side) * 3);
                format!(
                    "fill {x} {} {z} {} {} {} minecraft:water",
                    Y - 3,
                    x + 2,
                    Y - 1,
                    z + 2
                )
            })
            .collect();
        let extra =
            serde_json::json!({"time": 18000, "difficulty": "normal", "entities": entities});
        world("mobs", size, &extra, &pools)
    });
    for players in [0, 8] {
        let name = if players == 0 {
            "tick/animals_200".to_owned()
        } else {
            format!("tick/animals_200_players_{players}")
        };
        ticks(c, &name, || {
            let (entities, size) = mobs(&["cow", "sheep", "pig", "chicken"], 200, players);
            let extra = serde_json::json!({"time": 6000, "entities": entities});
            world("animals", size, &extra, &[])
        });
    }
    ticks(c, "tick/items_500", || {
        let commands: Vec<String> = (0..500)
            .map(|i| {
                let (x, z) = (f64::from(i % 23) * 1.5 + 0.5, f64::from(i / 23) * 1.5 + 0.5);
                format!(
                    "summon minecraft:item {x} {} {z} {{Item:{{id:\"minecraft:cobblestone\",count:1}},\
                     PickupDelay:32767s,Age:-32768s}}",
                    Y + 4 + i % 5
                )
            })
            .collect();
        world("items", 36, &serde_json::json!({"time": 6000}), &commands)
    });
}

fn village_scenes(c: &mut Bench) {
    ticks(c, "tick/village_ai_poi", || {
        let mut commands = Vec::new();
        let mut entities = Vec::new();
        for i in 0..16 {
            let (column, row) = (i % 4, i / 4);
            let (x, z) = (4 + column * 14, 4 + row * 14);
            commands.push(format!("setblock {x} {Y} {z} minecraft:composter"));
            commands.push(format!(
                "setblock {} {Y} {} minecraft:bell[attachment=floor,facing=north]",
                x + 6,
                z + 2
            ));
            commands.push(format!(
                "setblock {} {Y} {} minecraft:red_bed[facing=north,part=foot]",
                x + 3,
                z + 1
            ));
            commands.push(format!(
                "setblock {} {Y} {z} minecraft:red_bed[facing=north,part=head]",
                x + 3
            ));
            entities.push(serde_json::json!({
                "name": format!("villager{i}"),
                "type": "minecraft:villager",
                "pos": [f64::from(x) + 1.5, f64::from(Y), f64::from(z) + 3.5],
                "seed": 10_000 + i,
                "finalize": false,
            }));
            for j in 0..2 {
                entities.push(serde_json::json!({
                    "name": format!("zombie{i}_{j}"),
                    "type": "minecraft:zombie",
                    "pos": [
                        f64::from(x) + 7.5 + f64::from(j),
                        f64::from(Y),
                        f64::from(z) + 6.5,
                    ],
                    "seed": 20_000 + 2 * i + j,
                    "finalize": false,
                }));
            }
        }
        let extra = serde_json::json!({
            "time": 18000,
            "difficulty": "normal",
            "entities": entities,
        });
        world("village_ai_poi", 64, &extra, &commands)
    });
}

/// `count` stacks of 64 `item` in slots 0.. as block entity NBT.
fn items(item: &str, count: usize) -> String {
    let stacks: Vec<String> = (0..count)
        .map(|slot| format!("{{Slot:{slot}b,id:\"minecraft:{item}\",count:64}}"))
        .collect();
    format!("{{Items:[{}]}}", stacks.join(","))
}

fn hopper_scenes(c: &mut Bench) {
    ticks(c, "tick/hoppers_busy", || {
        let mut commands = Vec::new();
        for i in 0..16 {
            for j in 0..16 {
                let (x, z) = (1 + 3 * i, 1 + 3 * j);
                let full = items("cobblestone", 1);
                commands.push(format!(
                    "setblock {x} {Y} {z} minecraft:hopper[facing=east]{full}"
                ));
                commands.push(format!(
                    "setblock {} {Y} {z} minecraft:hopper[facing=south]",
                    x + 1
                ));
                commands.push(format!(
                    "setblock {} {Y} {} minecraft:hopper[facing=west]",
                    x + 1,
                    z + 1
                ));
                commands.push(format!(
                    "setblock {x} {Y} {} minecraft:hopper[facing=north]",
                    z + 1
                ));
            }
        }
        world("hoppers_busy", 49, &serde_json::json!({}), &commands)
    });
    ticks(c, "tick/hoppers_idle", || {
        let mut commands = Vec::new();
        for x in 0..64 {
            for z in 0..64 {
                if (x + z) % 2 == 0 {
                    commands.push(format!("setblock {x} {Y} {z} minecraft:barrel"));
                    commands.push(format!("setblock {x} {} {z} minecraft:hopper", Y + 1));
                    commands.push(format!("setblock {x} {} {z} minecraft:barrel", Y + 2));
                } else {
                    let barrel = items("stone", 27);
                    let hopper = items("stone", 5);
                    commands.push(format!("setblock {x} {Y} {z} minecraft:barrel{barrel}"));
                    commands.push(format!(
                        "setblock {x} {} {z} minecraft:hopper{hopper}",
                        Y + 1
                    ));
                }
            }
        }
        world("hoppers_idle", 64, &serde_json::json!({}), &commands)
    });
}

/// Lines along x from x = 1 to 15 at every other z, made of `block`, fed by sources at x = 0.
fn lines(block: &str) -> Vec<String> {
    (0..32)
        .map(|i| format!("fill 1 {Y} {} 15 {Y} {} {block}", 2 * i, 2 * i))
        .collect()
}

/// A tick after switching the 32 line sources at x = 0 on or off.
fn toggles(c: &mut Bench, name: &str, every: u32, block: &'static str) {
    c.bench_function(name, |b| {
        let mut world = world(name, 64, &serde_json::json!({}), &lines(block));
        let mut tick_count = 0u32;
        b.iter(|| {
            tick_count = tick_count.wrapping_add(1);
            if tick_count.is_multiple_of(every) {
                let source = if (tick_count / every).is_multiple_of(2) {
                    "minecraft:redstone_block"
                } else {
                    "minecraft:air"
                };
                world
                    .command(&format!("fill 0 {Y} 0 0 {Y} 62 {source}"))
                    .unwrap();
            }
            tick(world.as_mut());
        });
    });
}

fn block_scenes(c: &mut Bench) {
    toggles(c, "tick/redstone_dust_toggle", 1, "minecraft:redstone_wire");
    // A repeater takes its input from the side it faces: these pass the signal east.
    toggles(
        c,
        "tick/repeaters_toggle",
        2,
        "minecraft:repeater[facing=west]",
    );
    ticks(c, "tick/random_ticks_farm", || {
        let commands = vec![
            format!(
                "fill 0 {} 0 95 {} 95 minecraft:farmland[moisture=7]",
                Y - 1,
                Y - 1
            ),
            format!("fill 0 {Y} 0 95 {Y} 95 minecraft:wheat"),
        ];
        let extra = serde_json::json!({"time": 6000, "rules": {"random_tick_speed": "3"}});
        let world = world("farm", 96, &extra, &commands);
        let wheat = parse_state("minecraft:wheat").unwrap();
        assert_eq!(
            world.block(BlockPos::new(5, Y, 5)),
            wheat,
            "the farm is planted"
        );
        world
    });
    ticks(c, "tick/random_ticks_farm_wide", || {
        let size = 256;
        let edge = size - 1;
        let commands = vec![
            format!(
                "fill 0 {} 0 {edge} {} {edge} minecraft:farmland[moisture=7]",
                Y - 1,
                Y - 1
            ),
            format!("fill 0 {Y} 0 {edge} {Y} {edge} minecraft:wheat"),
        ];
        let extra = serde_json::json!({"time": 6000, "rules": {"random_tick_speed": "3"}});
        world("farm_wide", size, &extra, &commands)
    });
    ticks(c, "tick/special_block_entities_idle", || {
        let mut commands = Vec::new();
        for i in 0..128 {
            let (x, z) = (1 + (i % 16) * 4, 1 + (i / 16) * 4);
            commands.push(format!("setblock {x} {Y} {z} minecraft:spawner"));
            commands.push(format!(
                "setblock {} {Y} {z} minecraft:trial_spawner",
                x + 1
            ));
            commands.push(format!(
                "setblock {} {Y} {z} minecraft:bell[attachment=floor,facing=north]",
                x + 2
            ));
        }
        world(
            "special_block_entities_idle",
            64,
            &serde_json::json!({}),
            &commands,
        )
    });
}

bench_group!(
    benches,
    mob_scenes,
    village_scenes,
    hopper_scenes,
    block_scenes
);
bench_main!(benches);
