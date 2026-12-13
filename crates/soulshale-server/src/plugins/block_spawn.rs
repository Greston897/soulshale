//! Block entity NBT (`/data`) and the world spawn (`/setworldspawn`) for plugins.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use super::ReadWorld;

use crate::world::WorldId;
use soulshale_abi::status;
use soulshale_base::{BlockPos, Vec3};
use soulshale_config::ExtraData;
use soulshale_nbt::{Compound, Tag};
use soulshale_plugin_host::Location;
use soulshale_storage::level_dat::Spawn;
use soulshale_storage::saved_data::SavedDataStore;

use super::PluginWorld;

type Result<T> = std::result::Result<T, i32>;

pub(super) fn block_entity_nbt(w: &impl ReadWorld, [x, y, z]: [i32; 3]) -> Result<Compound> {
    w.level()?
        .block_entity_nbt(BlockPos::new(x, y, z))
        .ok_or(status::NOT_FOUND)
}

/// `/data merge block`.
pub(super) fn merge_block_entity_nbt(
    w: &mut impl super::LevelWrite,
    [x, y, z]: [i32; 3],
    nbt: &Compound,
) -> Result<()> {
    merge_into(w.level_mut()?, BlockPos::new(x, y, z), nbt)
}

/// [`merge_block_entity_nbt`] on the level.
pub(super) fn merge_into(
    level: &mut soulshale_game::level::Level,
    pos: BlockPos,
    nbt: &Compound,
) -> Result<()> {
    let old = level.block_entity_nbt(pos).ok_or(status::NOT_FOUND)?;
    let mut merged = old.clone();
    crate::commands::merge_compound(&mut merged, nbt);
    // A foreign key (Bukkit's persistent data) is the plugin's whole value: it replaces the old
    // one, so a removed persistent data key goes; an empty compound removes the key.
    for (key, value) in nbt.iter() {
        if soulshale_game::level::block_entity::foreign_key(key) {
            merged.insert(key, value.clone());
        }
    }
    if merged == old || level.load_block_entity_nbt(pos, &merged) {
        Ok(())
    } else {
        Err(status::INVALID_ARGUMENT)
    }
}

/// Paper's data of a dimension's own settings; it holds the plugin-set spawn of the default
/// world's Nether and End.
const LEVEL_OVERRIDES: &str = "paper:level_overrides";
/// Soulshale's own place of that spawn (`storage.extra-data` other than `paper`): Vanilla and
/// Spigot keep none.
const OWN_SPAWN: &str = "soulshale:own_spawn";

/// The saved data holding the own spawn with `keys`, then the other one (a world played with
/// other keys before).
fn spawn_files(keys: ExtraData) -> [&'static str; 2] {
    match keys {
        ExtraData::Paper => [LEVEL_OVERRIDES, OWN_SPAWN],
        ExtraData::Soulshale | ExtraData::Spigot => [OWN_SPAWN, LEVEL_OVERRIDES],
    }
}

/// The own spawn a plugin stored for a dimension, from the place `keys` says, else the other.
pub(crate) fn own_spawn(data: &SavedDataStore, keys: ExtraData) -> Option<Spawn> {
    spawn_files(keys)
        .into_iter()
        .find_map(|file| match data.read(file) {
            Ok(found) => found.and_then(|d| match d.get("spawn") {
                Some(Tag::Compound(spawn)) => Some(Spawn::from_nbt(spawn)),
                _ => None,
            }),
            Err(e) => {
                log::error!("Cannot read {file}: {e}");
                None
            }
        })
}

/// Writes `spawn` into the place `keys` says, keeping the file's other entries.
fn store_own_spawn(data: &SavedDataStore, keys: ExtraData, spawn: &Spawn) {
    let [file, _] = spawn_files(keys);
    let mut overrides = data.read(file).ok().flatten().unwrap_or_default();
    overrides.insert("spawn", spawn.to_nbt());
    data.write(file, overrides);
}

/// Stores a new own spawn of the Nether or End (its first start, as Paper's initial spawn of
/// each dimension).
pub(crate) fn init_own_spawn(
    world: &mut crate::world::ServerWorld,
    keys: ExtraData,
    dimension: String,
    pos: BlockPos,
) {
    let spawn = Spawn {
        dimension,
        pos: [pos.x, pos.y, pos.z],
        yaw: 0.0,
        pitch: 0.0,
    };
    store_own_spawn(&world.data, keys, &spawn);
    world.players.own_spawn = Some(spawn);
}

/// The world's spawn block (Bukkit's `getSpawnLocation`): an extra world's own, the own spawn
/// a plugin set for the Nether or End, else the server's.
pub(crate) fn spawn(w: &PluginWorld<'_>) -> Location {
    spawn_of(w.0, w.1)
}

/// [`spawn`] of a world on its own thread.
pub(crate) fn spawn_of(
    world_ref: &crate::world::ServerWorld,
    global: &crate::global::Global,
) -> Location {
    let w = (world_ref, global);
    let world = u32::from(w.0.id().0);
    if let Some(own) = &w.0.players.own_spawn
        && w.1.world.dimensions.folder(w.0.id()).is_none()
    {
        return Location {
            world,
            pos: own.pos.map(f64::from),
            yaw: own.yaw,
            pitch: own.pitch,
        };
    }
    let (pos, yaw) = w.0.players.level.spawn;
    Location {
        world,
        pos: [pos.x.floor(), pos.y.floor(), pos.z.floor()],
        yaw,
        pitch: 0.0,
    }
}

/// Sets the world's spawn: an extra world's own; the Nether's or End's own, kept in its
/// [`LEVEL_OVERRIDES`] like Paper (or Soulshale's own place, `storage.extra-data`); else the server's (`/setworldspawn`).
pub(crate) fn set_spawn(w: &mut PluginWorld<'_>, pos: [f64; 3], yaw: f32, pitch: f32) {
    let id = w.0.id();
    let block = BlockPos::new(
        pos[0].floor() as i32,
        pos[1].floor() as i32,
        pos[2].floor() as i32,
    );
    if w.1.world.dimensions.folder(id).is_some() {
        w.0.players.level.spawn = (
            Vec3::new(
                f64::from(block.x) + 0.5,
                f64::from(block.y),
                f64::from(block.z) + 0.5,
            ),
            yaw,
        );
        return;
    }
    let dimension = w.1.world.dimensions.name_or_overworld(id).to_owned();
    if id != WorldId(0) {
        let spawn = Spawn {
            dimension,
            pos: [block.x, block.y, block.z],
            yaw,
            pitch,
        };
        store_own_spawn(&w.0.data, w.1.world.extra_data, &spawn);
        w.0.players.own_spawn = Some(spawn);
        return;
    }
    crate::commands::world_cmd::set_respawn(
        &w.1.parts(),
        &**w.0.frame(),
        &dimension,
        block,
        yaw,
        pitch,
    );
    // The calling world sees its new spawn at once (the others with their next tick), as
    // Paper's `getSpawnLocation` right after `setSpawnLocation`.
    w.0.players.level.spawn = (
        Vec3::new(
            f64::from(block.x) + 0.5,
            f64::from(block.y),
            f64::from(block.z) + 0.5,
        ),
        yaw,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin filling the chest above a sleeping hopper wakes it: the hopper pulls in the
    /// same tick as an awake one (#800).
    #[test]
    fn plugin_container_write_wakes_hopper() {
        use soulshale_game::level::{BlockEntity, update};
        let mut level = crate::test_level::flat_level();
        let hopper = BlockPos::new(4, -59, 4);
        let chest = BlockPos::new(4, -58, 4);
        for (pos, name) in [(hopper, "minecraft:hopper"), (chest, "minecraft:chest")] {
            let block = soulshale_data::block::BlockId::by_name(name).expect("block");
            level.set_block(pos, block.default_state(), update::ALL);
        }
        let tick = |level: &mut soulshale_game::level::Level| {
            level.tick_time();
            level.tick_block_entities();
        };
        let items = |level: &soulshale_game::level::Level| match level.block_entity(hopper) {
            Some(BlockEntity::Hopper(h)) => h.items.iter().map(|s| s.count).sum::<i32>(),
            _ => -1,
        };
        for _ in 0..3 {
            tick(&mut level);
        }
        assert!(
            matches!(level.block_entity(hopper), Some(BlockEntity::Hopper(h)) if h.sleep.is_asleep())
        );
        let nbt = soulshale_nbt::snbt::parse_compound(
            "{Items:[{Slot:0b,id:\"minecraft:stone\",count:2}]}",
        )
        .expect("snbt");
        assert_eq!(merge_into(&mut level, chest, &nbt), Ok(()));
        tick(&mut level);
        assert_eq!(
            items(&level),
            1,
            "the hopper pulled in the tick after the write"
        );
    }

    /// A plugin's Nether spawn goes into the dimension's level overrides beside Paper's other
    /// entries and is read back on the next start.
    #[test]
    fn own_spawn_is_kept_in_level_overrides() {
        let dir = std::env::temp_dir().join(format!("soulshale-own-spawn-{}", std::process::id()));
        let writer = soulshale_storage::writer::FileWriter::start().expect("writer");
        let data = SavedDataStore::new(&dir, writer.clone());
        data.write(LEVEL_OVERRIDES, Compound::new().with("other", 1));
        writer.flush();
        assert_eq!(own_spawn(&data, ExtraData::Paper), None);
        let spawn = Spawn {
            dimension: "minecraft:the_nether".to_owned(),
            pos: [22, 33, 0],
            yaw: 90.0,
            pitch: 0.0,
        };
        store_own_spawn(&data, ExtraData::Paper, &spawn);
        writer.flush();
        let again = SavedDataStore::new(&dir, writer.clone());
        assert_eq!(own_spawn(&again, ExtraData::Paper), Some(spawn.clone()));
        let overrides = again.read(LEVEL_OVERRIDES).expect("read").expect("file");
        assert_eq!(overrides.get("other"), Some(&Tag::Int(1)));
        // Without Paper's keys the spawn kept by Paper is still read; a new one goes into the
        // own place and wins from then on.
        assert_eq!(own_spawn(&again, ExtraData::Soulshale), Some(spawn.clone()));
        let moved = Spawn {
            pos: [1, 2, 3],
            ..spawn.clone()
        };
        store_own_spawn(&again, ExtraData::Soulshale, &moved);
        writer.flush();
        assert_eq!(own_spawn(&again, ExtraData::Soulshale), Some(moved));
        assert_eq!(own_spawn(&again, ExtraData::Paper), Some(spawn));
        let _ = soulshale_platform::fs::remove_dir_all(&dir);
    }
}
