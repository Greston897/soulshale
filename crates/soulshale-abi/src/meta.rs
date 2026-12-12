//! Facts about the ABI that its declarations do not hold as types, kept as data next to them
//! for code generators (other language bindings, sandboxed plugin layers): which record each
//! event kind passes, whether it can fire while a world's entities tick, and which values are
//! handles to resources the host keeps for a plugin.
//!
//! The tests of this module fail when a new event kind or a new function of a handle's kind is
//! missing here, so a generator never has to guess from documentation.

use super::events::event;

/// The record an event kind passes to its handlers (the `kind` of [`super::EventHeader`]).
#[derive(Debug, Clone, Copy)]
pub struct EventRecord {
    /// The kind, from [`event`].
    pub kind: u32,
    /// The name of its record in `soulshale.events`, e.g. `PlayerJoinEvent`.
    pub record: &'static str,
    /// Whether it can fire in a world's entity walk (an entity's tick, a player's tick in the
    /// walk or in the players' ticks after it, or what they set off: explosions, block
    /// reactions, deaths). The walk and the players' ticks may run on several threads
    /// (entity lanes) only while every plugin subscribed to such a kind is region-safe
    /// ([`super::plugin_flag::REGION_SAFE`]); the other kinds fire outside it (packets,
    /// logins, commands, block entities, chunk and world events) and keep no lanes from
    /// running.
    pub walk: bool,
}

/// A kind of handle: a number that names a resource the host keeps for the plugin that got it,
/// until the plugin releases it. A handle is valid in every call of the plugin, but the host
/// does not check which plugin presents it, so a layer that hosts untrusted plugins translates
/// them per plugin.
#[derive(Debug, Clone, Copy)]
pub struct HandleKind {
    /// Its name, e.g. `item-stack`.
    pub name: &'static str,
    /// The value that is no resource and needs no release (`item_stack::EMPTY`), if any.
    pub none: Option<u64>,
    /// The interface and function that release it.
    pub release: (&'static str, &'static str),
}

/// Where a handle of a [`HandleKind`] appears: a parameter, the result of a function, or a
/// field of a record. Values of the type [`super::ItemStack`] are item-stack handles wherever
/// they appear and are not listed.
#[derive(Debug, Clone, Copy)]
pub struct HandleSite {
    /// The handle's kind ([`HandleKind::name`]).
    pub kind: &'static str,
    /// The interface of the function (`soulshale.inventories`), or the interface that declares
    /// the record.
    pub interface: &'static str,
    /// The function, or the record.
    pub item: &'static str,
    /// The parameter or field; [`RESULT`] for the function's result.
    pub name: &'static str,
    /// The call releases the handle (also when it fails): the plugin no longer holds it.
    pub consumes: bool,
}

/// [`HandleSite::name`] of a function's result.
pub const RESULT: &str = "->";

/// The kinds of handles.
pub const HANDLE_KINDS: &[HandleKind] = &[
    HandleKind {
        name: "item-stack",
        none: Some(super::item_stack::EMPTY),
        release: ("soulshale.items", "release"),
    },
    HandleKind {
        name: "container",
        none: Some(0),
        release: ("soulshale.inventories", "release_container"),
    },
    HandleKind {
        name: "chunk-capture",
        none: None,
        release: ("soulshale.chunks", "release_capture"),
    },
];

/// Every place a handle of a kind other than item stacks appears.
pub const HANDLE_SITES: &[HandleSite] = &[
    site(
        "container",
        "soulshale.inventories",
        "create_container",
        RESULT,
    ),
    consumed(site(
        "container",
        "soulshale.inventories",
        "release_container",
        "container",
    )),
    site(
        "container",
        "soulshale.inventories",
        "container_slot",
        "container",
    ),
    site(
        "container",
        "soulshale.inventories",
        "set_container_slot",
        "container",
    ),
    site(
        "container",
        "soulshale.inventories",
        "container_version",
        "container",
    ),
    site(
        "container",
        "soulshale.inventories",
        "MenuSpec",
        "container",
    ),
    site(
        "container",
        "soulshale.inventories",
        "take_into",
        "container",
    ),
    site("container", "soulshale.inventories", "Holder", "container"),
    site("chunk-capture", "soulshale.chunks", "capture", RESULT),
    consumed(site(
        "chunk-capture",
        "soulshale.chunks",
        "capture_nbt",
        "capture",
    )),
    site("chunk-capture", "soulshale.chunks", "capture_queued", "out"),
    consumed(site(
        "chunk-capture",
        "soulshale.chunks",
        "release_capture",
        "capture",
    )),
];

const fn site(
    kind: &'static str,
    interface: &'static str,
    item: &'static str,
    name: &'static str,
) -> HandleSite {
    HandleSite {
        kind,
        interface,
        item,
        name,
        consumes: false,
    }
}

/// A site whose call releases the handle.
const fn consumed(site: HandleSite) -> HandleSite {
    HandleSite {
        consumes: true,
        ..site
    }
}

/// The record of every event kind.
pub const EVENT_RECORDS: &[EventRecord] = &[
    outside(event::PLAYER_JOIN, "PlayerJoinEvent"),
    outside(event::PLAYER_LEAVE, "PlayerJoinEvent"),
    outside(event::PLAYER_LOGIN, "LoginEvent"),
    outside(event::PLAYER_CHAT, "PlayerTextEvent"),
    outside(event::PLAYER_COMMAND, "PlayerTextEvent"),
    outside(event::PLAYERS_MOVED, "PlayersMovedEvent"),
    outside(event::PLAYER_MOVE, "PlayerMoveEvent"),
    walk(event::PLAYER_TELEPORT, "PlayerTeleportEvent"),
    outside(event::PLAYER_INTERACT, "InteractEvent"),
    outside(event::PLAYER_INTERACT_ENTITY, "InteractEntityEvent"),
    walk(event::PLAYER_ATTACK_ENTITY, "InteractEntityEvent"),
    outside(event::PLAYER_DROP_ITEM, "PlayerItemEvent"),
    outside(event::PLAYER_TOGGLE_SNEAK, "PlayerToggleEvent"),
    outside(event::PLAYER_TOGGLE_SPRINT, "PlayerToggleEvent"),
    outside(event::PLAYER_TOGGLE_FLIGHT, "PlayerToggleEvent"),
    outside(event::PLAYER_ITEM_HELD, "ItemHeldEvent"),
    walk(event::PLAYER_ITEM_CONSUME, "PlayerItemEvent"),
    outside(event::PLAYER_KICK, "KickEvent"),
    walk(event::PLAYER_STATISTIC, "StatisticEvent"),
    outside(event::PLAYER_RESOURCE_PACK, "ResourcePackEvent"),
    outside(event::PLAYER_SWAP_HANDS, "SwapHandsEvent"),
    walk(event::PLAYER_EXP_CHANGE, "ExpChangeEvent"),
    outside(event::PLAYER_LAUNCH_PROJECTILE, "LaunchProjectileEvent"),
    walk(event::PLAYER_FISH, "FishEvent"),
    outside(event::PLAYER_BED_ENTER, "PlayerBlockEvent"),
    outside(event::PLAYER_BED_LEAVE, "PlayerBlockEvent"),
    outside(event::PLAYER_SPAWN_CHANGE, "PlayerBlockEvent"),
    walk(event::PLAYER_DEATH, "PlayerDeathEvent"),
    outside(event::PLAYER_RESPAWN, "PlayerWorldEvent"),
    outside(event::PLAYER_CHANGE_WORLD, "PlayerWorldEvent"),
    outside(event::PLAYER_GAME_MODE_CHANGE, "GameModeEvent"),
    walk(event::PLAYER_ADVANCEMENT_DONE, "AdvancementEvent"),
    outside(event::PLAYER_PLUGIN_MESSAGE, "PluginMessageEvent"),
    outside(event::PLAYER_CUSTOM_CLICK, "CustomClickEvent"),
    outside(
        event::PLAYER_ADVANCEMENT_CRITERION_REVOKE,
        "AdvancementCriterionEvent",
    ),
    outside(event::PLAYER_ADVANCEMENT_REVOKE, "AdvancementEvent"),
    walk(event::PLAYER_FOOD_LEVEL_CHANGE, "FoodLevelEvent"),
    outside(event::PLAYER_BUCKET, "BucketEvent"),
    outside(event::PLAYER_LOCALE_CHANGE, "LocaleChangeEvent"),
    walk(event::PLAYER_PICKUP_ARROW, "PickupArrowEvent"),
    walk(event::PLAYER_EGG_THROW, "EggThrowEvent"),
    outside(event::PLAYER_RECIPE_BOOK_CLICK, "RecipeBookClickEvent"),
    walk(
        event::PLAYER_ADVANCEMENT_CRITERION,
        "AdvancementCriterionEvent",
    ),
    outside(event::PLAYER_CLIENT_OPTIONS, "ClientOptionsEvent"),
    outside(event::PLAYER_CLIENT_LOADED, "ClientLoadedEvent"),
    outside(event::PLAYER_INPUT, "InputEvent"),
    outside(event::PLAYER_ARM_SWING, "ArmSwingEvent"),
    outside(event::PLAYER_USE_UNKNOWN_ENTITY, "UnknownEntityEvent"),
    outside(
        event::PLAYER_RECIPE_BOOK_SETTINGS,
        "RecipeBookSettingsEvent",
    ),
    outside(event::PLAYER_CONNECTION_CLOSE, "ConnectionCloseEvent"),
    outside(event::PLAYER_SPAWN_LOCATION, "SpawnLocationEvent"),
    outside(event::SERVER_COMMAND, "ServerCommandEvent"),
    outside(event::UNKNOWN_COMMAND, "UnknownCommandEvent"),
    outside(event::PLAYER_PRE_LOGIN, "LoginEvent"),
    outside(event::VOICE_CONNECTED, "VoiceEvent"),
    outside(event::VOICE_DISCONNECTED, "VoiceEvent"),
    outside(event::VOICE_SPEAK, "VoiceEvent"),
    walk(event::ENTITY_DAMAGE, "EntityDamageEvent"),
    walk(event::ENTITY_DEATH, "EntityDeathEvent"),
    walk(event::ENTITY_SPAWN, "EntitySpawnEvent"),
    walk(event::ENTITY_DROPS, "EntityDropsEvent"),
    walk(event::ENTITY_TARGET, "EntityTargetEvent"),
    walk(event::ENTITY_EXPLODE, "ExplodeEvent"),
    walk(event::ENTITY_PICKUP_ITEM, "PickupEvent"),
    walk(event::ENTITY_TAME, "TameEvent"),
    walk(event::ENTITY_BREED, "BreedEvent"),
    outside(event::ENTITY_PORTAL, "PortalEvent"),
    walk(event::ENTITY_TRANSFORM, "TransformEvent"),
    walk(event::ENTITY_RESURRECT, "EntityEvent"),
    outside(event::SHEEP_DYE_WOOL, "SheepDyeEvent"),
    walk(event::ENTITY_DROP_ITEM, "EntityDropItemEvent"),
    outside(event::ENTITY_ATTRIBUTE_CHANGE, "AttributeChangeEvent"),
    walk(event::ENTITY_PORTAL_ENTER, "PortalEvent"),
    walk(event::ENTITY_PORTAL_READY, "PortalEvent"),
    outside(event::ENTITY_PORTAL_EXIT, "PortalEvent"),
    walk(event::EQUIPMENT_CHANGE, "EquipmentChangeEvent"),
    walk(event::ENTITY_REGAIN_HEALTH, "RegainHealthEvent"),
    walk(event::ENTITY_COMBUST, "CombustEvent"),
    walk(event::ENTITY_SHOOT_BOW, "ShootBowEvent"),
    walk(event::ENTITY_CHANGE_BLOCK, "ChangeBlockEvent"),
    walk(event::ENTITY_EXHAUSTION, "ExhaustionEvent"),
    walk(event::ITEM_DAMAGE, "ItemDamageEvent"),
    walk(event::ITEM_BREAK, "EntityItemEvent"),
    walk(event::PLAYER_ITEM_MEND, "ItemMendEvent"),
    walk(event::PLAYER_LEVEL_CHANGE, "LevelChangeEvent"),
    walk(event::ENTITY_TOGGLE, "EntityToggleEvent"),
    walk(event::ITEM_DESPAWN, "EntityEvent"),
    walk(event::ENTITY_MERGE, "MergeEvent"),
    outside(event::PRE_CREATURE_SPAWN, "PreSpawnEvent"),
    walk(event::ENTITY_POTION_EFFECT, "PotionEffectEvent"),
    walk(event::GAMEPLAY_ACTION, "ActionEvent"),
    walk(event::ENTITY_AIR_CHANGE, "ActionEvent"),
    walk(event::ENTITY_WORLD_CHANGE, "ActionEvent"),
    outside(event::CLIENT_TICK_END, "ActionEvent"),
    walk(event::ENTITY_MOVE, "ActionEvent"),
    outside(event::PLAYER_CHUNK_SEND, "ActionEvent"),
    walk(event::ENTITY_COLLIDE, "ActionEvent"),
    walk(event::ENTITY_EFFECT_TICK, "ActionEvent"),
    walk(event::ENTITY_JUMP, "ActionEvent"),
    walk(event::ENTITY_PATHFIND, "ActionEvent"),
    walk(event::ENDERMAN_ATTACK_PLAYER, "ActionEvent"),
    walk(event::ENTITY_INSIDE_BLOCK, "ActionEvent"),
    walk(event::SLIME_PATHFIND, "ActionEvent"),
    outside(event::PLAYER_NATURAL_SPAWN, "ActionEvent"),
    walk(event::PROJECTILE_LAUNCH, "ProjectileLaunchEvent"),
    walk(event::PROJECTILE_HIT, "ProjectileHitEvent"),
    walk(event::POTION_SPLASH, "PotionSplashEvent"),
    walk(event::VEHICLE_ENTER, "VehicleEvent"),
    walk(event::VEHICLE_EXIT, "VehicleEvent"),
    outside(event::VEHICLE_CREATE, "VehicleEvent"),
    walk(event::VEHICLE_DAMAGE, "VehicleDamageEvent"),
    walk(event::VEHICLE_DESTROY, "VehicleDamageEvent"),
    walk(event::VEHICLE_MOVE, "VehicleMoveEvent"),
    walk(event::VEHICLE_UPDATE, "VehicleEvent"),
    walk(event::VEHICLE_BLOCK_COLLISION, "VehicleBlockEvent"),
    walk(event::VEHICLE_ENTITY_COLLISION, "VehicleCollisionEvent"),
    outside(event::BLOCK_BREAK, "PlayerBlockEvent"),
    outside(event::BLOCK_PLACE, "PlayerBlockEvent"),
    walk(event::BLOCK_DROP, "BlockDropEvent"),
    walk(event::BLOCK_GROW, "BlockChangeEvent"),
    walk(event::BLOCK_FORM, "BlockChangeEvent"),
    walk(event::BLOCK_SPREAD, "BlockChangeEvent"),
    outside(event::BLOCK_FADE, "BlockChangeEvent"),
    outside(event::LEAVES_DECAY, "BlockChangeEvent"),
    outside(event::BLOCK_FLUID_FLOW, "FluidFlowEvent"),
    outside(event::BLOCK_BURN, "BlockChangeEvent"),
    walk(event::BLOCK_IGNITE, "IgniteEvent"),
    outside(event::BLOCK_FERTILIZE, "PlayerBlockEvent"),
    outside(event::STRUCTURE_GROW, "StructureGrowEvent"),
    walk(event::BLOCK_PISTON, "PistonEvent"),
    outside(event::SIGN_CHANGE, "SignChangeEvent"),
    outside(event::BLOCK_DISPENSE, "DispenseEvent"),
    walk(event::BLOCK_RECEIVE_GAME_EVENT, "BlockGameEvent"),
    walk(event::NOTE_PLAY, "NotePlayEvent"),
    walk(event::BELL_RING, "BellRingEvent"),
    outside(event::BELL_RESONATE, "BellResonateEvent"),
    walk(event::TNT_PRIME, "TntPrimeEvent"),
    walk(event::SPONGE_ABSORB, "SpongeAbsorbEvent"),
    outside(event::MOISTURE_CHANGE, "BlockChangeEvent"),
    walk(event::CAULDRON_LEVEL_CHANGE, "CauldronEvent"),
    outside(event::FLUID_LEVEL_CHANGE, "BlockChangeEvent"),
    walk(event::BLOCK_PHYSICS, "PhysicsEvent"),
    outside(event::BLOCK_DAMAGE, "BlockDamageEvent"),
    outside(event::BLOCK_DAMAGE_ABORT, "BlockDamageEvent"),
    outside(event::BLOCK_CAN_BUILD, "CanBuildEvent"),
    outside(event::BLOCK_DISPENSE_ARMOR, "DispenseEntityEvent"),
    outside(event::BLOCK_SHEAR_ENTITY, "DispenseEntityEvent"),
    outside(event::BLOCK_DISPENSE_LOOT, "LootEvent"),
    walk(event::BLOCK_REDSTONE, "RedstoneEvent"),
    walk(event::ENTITY_BLOCK_FORM, "EntityBlockFormEvent"),
    walk(event::SCULK_BLOOM, "SculkBloomEvent"),
    outside(event::VAULT_DISPLAY_ITEM, "BlockItemEvent"),
    outside(event::VAULT_CHANGE_STATE, "PlayerBlockChangeEvent"),
    outside(event::BEACON_ACTIVATE, "PlayerBlockEvent"),
    outside(event::BEACON_DEACTIVATE, "PlayerBlockEvent"),
    outside(event::BEACON_APPLY_EFFECT, "BeaconApplyEvent"),
    outside(event::BLOCK_BREAK_BLOCK, "BlockBreakBlockEvent"),
    outside(event::BLOCK_BREAK_PROGRESS, "BreakProgressEvent"),
    outside(event::BLOCK_FAILED_DISPENSE, "PlayerBlockEvent"),
    outside(event::BLOCK_PRE_DISPENSE, "PreDispenseEvent"),
    walk(event::DRAGON_EGG_FORM, "BlockChangeEvent"),
    outside(event::PLAYER_SHEAR_BLOCK, "ShearBlockEvent"),
    walk(event::TARGET_HIT, "TargetHitEvent"),
    walk(event::BLOCK_DESTROY, "BlockDestroyEvent"),
    walk(event::COMPOST_ITEM, "CompostEvent"),
    walk(event::BLOCK_PHYSICS_BATCH, "PhysicsBatchEvent"),
    outside(event::INVENTORY_OPEN, "MenuEvent"),
    outside(event::INVENTORY_CLICK, "ClickEvent"),
    outside(event::INVENTORY_DRAG, "DragEvent"),
    outside(event::INVENTORY_CLOSE, "MenuEvent"),
    outside(event::CRAFT_PREPARE, "CraftPrepareEvent"),
    outside(event::CRAFT_ITEM, "CraftEvent"),
    outside(event::ANVIL_PREPARE, "AnvilPrepareEvent"),
    outside(event::FURNACE_SMELT, "SmeltEvent"),
    outside(event::FURNACE_BURN, "FuelBurnEvent"),
    outside(event::FURNACE_EXTRACT, "FurnaceExtractEvent"),
    walk(event::INVENTORY_MOVE_ITEM, "ItemMoveEvent"),
    outside(event::ENCHANT_ITEM, "EnchantEvent"),
    outside(event::BREW, "BrewEvent"),
    outside(event::PREPARE_RESULT, "ResultPrepareEvent"),
    outside(event::ENCHANT_PREPARE, "EnchantPrepareEvent"),
    outside(event::FURNACE_START_SMELT, "CookStartEvent"),
    outside(event::CAMPFIRE_START, "CookStartEvent"),
    outside(event::BREWING_START, "CookStartEvent"),
    outside(event::CAMPFIRE_COOK, "SmeltEvent"),
    outside(event::BREWING_FUEL, "BrewFuelEvent"),
    walk(event::INVENTORY_PICKUP_ITEM, "ContainerPickupEvent"),
    walk(event::HOPPER_SEARCH, "HopperSearchEvent"),
    outside(event::CRAFTER_CRAFT, "CrafterCraftEvent"),
    outside(event::INVENTORY_CREATIVE, "CreativeSlotEvent"),
    outside(event::TRADE_SELECT, "TradeSelectEvent"),
    outside(event::PLAYER_TRADE, "PlayerTradeEvent"),
    walk(event::VILLAGER_ACQUIRE_TRADE, "TradeEvent"),
    walk(event::VILLAGER_REPLENISH_TRADE, "TradeEvent"),
    walk(event::INVENTORY_SLOT_CHANGE, "SlotChangeEvent"),
    walk(event::ARMOR_CHANGE, "SlotChangeEvent"),
    walk(event::RECIPE_DISCOVER, "RecipeDiscoverEvent"),
    outside(event::MENU_SELECT, "MenuSelectEvent"),
    outside(event::BEACON_EFFECT, "BeaconEffectEvent"),
    outside(event::BUNDLE_SELECT, "BundleSelectEvent"),
    outside(event::ANVIL_DAMAGE, "AnvilDamageEvent"),
    outside(event::LECTERN_TAKE, "LecternEvent"),
    outside(event::LECTERN_INSERT, "LecternEvent"),
    outside(event::LECTERN_PAGE, "LecternEvent"),
    outside(event::CHUNK_LOAD, "ChunkEvent"),
    outside(event::CHUNK_UNLOAD, "ChunkEvent"),
    outside(event::WORLD_SAVE, "WorldEvent"),
    outside(event::WEATHER_CHANGE, "WeatherChangeEvent"),
    outside(event::TIME_SKIP, "TimeSkipEvent"),
    walk(event::PORTAL_CREATE, "PortalCreateEvent"),
    outside(event::WORLD_LOAD, "WorldLoadEvent"),
    outside(event::WORLD_UNLOAD, "WorldLoadEvent"),
    outside(event::WORLD_OVERLOAD, "OverloadEvent"),
    walk(event::GENERIC_GAME_EVENT, "GameSignalEvent"),
    walk(event::LOOT_GENERATE, "LootEvent"),
    outside(event::SPAWN_CHANGE, "SpawnChangeEvent"),
    outside(event::DIFFICULTY_CHANGE, "DifficultyEvent"),
    outside(event::GAME_RULE_CHANGE, "GameRuleEvent"),
    outside(event::BORDER_SIZE_CHANGE, "BorderEvent"),
    outside(event::BORDER_SIZE_FINISH, "BorderEvent"),
    outside(event::BORDER_CENTER_CHANGE, "BorderEvent"),
    walk(event::LIGHTNING_STRIKE, "LightningEvent"),
    outside(event::WORLD_PREGEN_START, "PregenEvent"),
    outside(event::WORLD_PREGEN_FINISH, "PregenEvent"),
    outside(event::CHUNKS_SAVED, "ChunksSavedEvent"),
    outside(event::STRUCTURE_GENERATE, "StructureGenerateEvent"),
    walk(event::STRUCTURES_LOCATE, "StructuresLocateEvent"),
    walk(event::RAID_TRIGGER, "RaidEvent"),
    outside(event::RAID_SPAWN_WAVE, "RaidEvent"),
    outside(event::RAID_FINISH, "RaidEvent"),
    outside(event::RAID_STOP, "RaidEvent"),
    outside(event::BEDROCK_FORM_RESPONSE, "FormResponseEvent"),
    outside(event::SERVER_MAINTENANCE, "MaintenanceEvent"),
    outside(event::SERVER_RESTART_SCHEDULE, "RestartEvent"),
    outside(event::SERVER_RESTART_CANCEL, "RestartEvent"),
    outside(event::SERVER_BACKUP_START, "BackupEvent"),
    outside(event::SERVER_BACKUP_FINISH, "BackupEvent"),
];

/// A kind that can fire in the entity walk ([`EventRecord::walk`]).
const fn walk(kind: u32, record: &'static str) -> EventRecord {
    EventRecord {
        kind,
        record,
        walk: true,
    }
}

/// A kind that fires outside the entity walk.
const fn outside(kind: u32, record: &'static str) -> EventRecord {
    EventRecord {
        kind,
        record,
        walk: false,
    }
}

/// Whether event kind `kind` can fire in a world's entity walk ([`EventRecord::walk`]):
/// plugin events can (a handler may fire one anywhere), and so can a kind this table does not
/// know.
pub fn fires_in_walk(kind: u32) -> bool {
    kind >= event::FIRST_CUSTOM
        || EVENT_RECORDS
            .iter()
            .find(|r| r.kind == kind)
            .is_none_or(|r| r.walk)
}

/// The record of an event kind; [`super::events::CustomEvent`] for plugin events.
pub fn event_record(kind: u32) -> Option<&'static str> {
    if kind >= event::FIRST_CUSTOM {
        return Some("CustomEvent");
    }
    EVENT_RECORDS
        .iter()
        .find(|r| r.kind == kind)
        .map(|r| r.record)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::String;
    use std::vec::Vec;

    use super::*;
    use crate::layout::{Abi, normalize};

    fn units() -> impl Iterator<Item = &'static Abi> {
        crate::UNITS.iter().map(|(_, abi)| *abi)
    }

    /// Every event kind has its record, once, and it is the record its documentation names.
    #[test]
    fn every_event_kind_has_its_record() {
        let events = &crate::events::LAYOUT;
        let mut seen = Vec::new();
        for c in events.consts {
            let Some(name) = c.name.strip_prefix("event::") else {
                continue;
            };
            if name == "FIRST_CUSTOM" {
                continue;
            }
            let kind = u32::try_from(c.value).expect("an event kind is a u32");
            let entries: Vec<_> = EVENT_RECORDS.iter().filter(|r| r.kind == kind).collect();
            assert_eq!(
                entries.len(),
                1,
                "event::{name}: one entry in EVENT_RECORDS"
            );
            let record = entries[0].record;
            let docs = c.docs.join(" ");
            assert!(
                docs.contains(&std::format!("events::{record})")),
                "event::{name}: its documentation names another record than {record}"
            );
            let s = events
                .structs
                .iter()
                .find(|s| s.name == record)
                .unwrap_or_else(|| panic!("event::{name}: no record {record}"));
            assert_eq!(
                s.fields.first().map(|f| f.ty),
                Some("EventHeader"),
                "{record} starts with its header"
            );
            seen.push(kind);
        }
        assert_eq!(
            seen.len(),
            EVENT_RECORDS.len(),
            "no entry for an unknown kind"
        );
        assert_eq!(event_record(event::FIRST_CUSTOM + 3), Some("CustomEvent"));
    }

    /// The type of a parameter or field of a site, `None` when it does not exist.
    fn site_type(site: &HandleSite) -> Option<String> {
        let abi = units().find(|a| a.interfaces.iter().any(|i| i.name == site.interface))?;
        if let Some(s) = abi.structs.iter().find(|s| s.name == site.item) {
            return s
                .fields
                .iter()
                .find(|f| f.name == site.name)
                .map(|f| normalize(f.ty));
        }
        let f = abi.interfaces[0]
            .functions
            .iter()
            .find(|f| f.name == site.item)?;
        if site.name == RESULT {
            return f.result.map(normalize);
        }
        f.params
            .iter()
            .find(|p| p.name == site.name)
            .map(|p| normalize(p.ty))
    }

    /// Every site exists and holds a `u64`; every kind is released by an existing function.
    #[test]
    fn handle_sites_exist() {
        for site in HANDLE_SITES {
            let ty = site_type(site).unwrap_or_else(|| {
                panic!(
                    "{}.{}.{} does not exist",
                    site.interface, site.item, site.name
                )
            });
            assert!(
                ty == "u64" || ty == "ItemsMut<u64>",
                "{}.{}.{} is a {ty}, not a handle",
                site.interface,
                site.item,
                site.name
            );
            assert!(HANDLE_KINDS.iter().any(|k| k.name == site.kind));
        }
        for kind in HANDLE_KINDS {
            let (interface, function) = kind.release;
            assert!(
                units()
                    .flat_map(|a| a.interfaces)
                    .any(|i| i.name == interface && i.functions.iter().any(|f| f.name == function)),
                "{interface}.{function} releases {}",
                kind.name
            );
        }
    }

    /// A `u64` parameter or field named after a handle kind (`container`, `capture`) is one of
    /// its sites.
    #[test]
    fn no_handle_is_missing() {
        let named = |name: &str| {
            HANDLE_KINDS
                .iter()
                .find(|k| name.contains(k.name.rsplit('-').next().unwrap_or(k.name)))
        };
        let listed = |interface: &str, item: &str, name: &str| {
            HANDLE_SITES
                .iter()
                .any(|s| s.interface == interface && s.item == item && s.name == name)
        };
        for abi in units() {
            for i in abi.interfaces {
                for f in i.functions {
                    for p in f.params {
                        let ty = normalize(p.ty);
                        if (ty == "u64" || ty == "ItemsMut<u64>") && named(p.name).is_some() {
                            assert!(
                                listed(i.name, f.name, p.name),
                                "{}.{}({}) is a handle",
                                i.name,
                                f.name,
                                p.name
                            );
                        }
                    }
                }
                for s in abi.structs {
                    for field in s.fields {
                        if normalize(field.ty) == "u64" && named(field.name).is_some() {
                            assert!(
                                listed(i.name, s.name, field.name),
                                "{}.{} is a handle",
                                s.name,
                                field.name
                            );
                        }
                    }
                }
            }
        }
    }
}
