//! The settings of a level: game rules taken from the configuration, exploit fixes and spawn
//! protection.

use soulshale_base::BlockPos;
use soulshale_world::entity::EntityId;

/// Vanilla mechanics that are commonly called exploits (decision D1): `true` keeps Vanilla's
/// behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExploitSettings {
    /// TNT duplication with pistons and slime or honey blocks.
    pub tnt_duplication: bool,
    /// Carpet duplication with pistons.
    pub carpet_duplication: bool,
    /// Rail duplication with pistons.
    pub rail_duplication: bool,
    /// Pistons without a head.
    pub headless_pistons: bool,
    /// Bedrock and end portal frames broken with pistons and explosions.
    pub break_unbreakable_blocks: bool,
    /// String duplication with tripwire mechanics.
    pub string_duplication: bool,
    /// Falling block duplication through end portals (`forceTickAfterTeleportToDuplicate`).
    pub gravity_block_duplication: bool,
}

/// Limits of what players write into books and signs (`writing`); 0 keeps Vanilla's limits.
/// Switches of the structure searches in the tick (`performance.structure-searches`). The
/// default is Vanilla.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StructureSearchSettings {
    /// Exploration maps search their structure; `false`: as if none were found.
    pub treasure_maps: bool,
    /// Cartographer maps may lead to structures other maps lead to.
    pub trade_maps_find_discovered: bool,
    /// Loot table maps may lead to discovered structures; `None`: as the table says.
    pub loot_maps_find_discovered: Option<bool>,
    /// Fed dolphins search treasure.
    pub dolphin_treasure: bool,
}

impl Default for StructureSearchSettings {
    fn default() -> Self {
        StructureSearchSettings {
            treasure_maps: true,
            trade_maps_find_discovered: false,
            loot_maps_find_discovered: None,
            dolphin_treasure: true,
        }
    }
}

impl StructureSearchSettings {
    /// Whether an exploration map skips structures other maps lead to: `table` is the map
    /// function's `skip_existing_chunks`, `trade` tells a cartographer's offer.
    pub fn skip_known(&self, table: bool, trade: bool) -> bool {
        if trade {
            table && !self.trade_maps_find_discovered
        } else {
            self.loot_maps_find_discovered.map_or(table, |find| !find)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WritingSettings {
    /// Most UTF-8 bytes of one saved book page.
    pub book_page_max_bytes: usize,
    /// Most UTF-8 bytes of all pages of a saved or signed book.
    pub book_max_bytes: usize,
    /// Most characters (UTF-16 units) of a sign line.
    pub sign_line_max_length: usize,
}

impl WritingSettings {
    /// Whether these pages stay within the book limits.
    pub fn book_fits(&self, pages: &[String]) -> bool {
        let page_ok =
            |p: &String| self.book_page_max_bytes == 0 || p.len() <= self.book_page_max_bytes;
        let total = pages
            .iter()
            .map(String::len)
            .fold(0usize, usize::saturating_add);
        pages.iter().all(page_ok) && (self.book_max_bytes == 0 || total <= self.book_max_bytes)
    }

    /// `line` cut to the sign line limit.
    pub fn cut_sign_line(&self, line: &mut String) {
        if self.sign_line_max_length == 0 || line.len() <= self.sign_line_max_length {
            return;
        }
        let mut units = 0usize;
        let end = line
            .char_indices()
            .find(|(_, c)| {
                units = units.saturating_add(c.len_utf16());
                units > self.sign_line_max_length
            })
            .map_or(line.len(), |(i, _)| i);
        line.truncate(end);
    }
}

impl Default for ExploitSettings {
    fn default() -> Self {
        ExploitSettings {
            tnt_duplication: true,
            carpet_duplication: true,
            rail_duplication: true,
            headless_pistons: true,
            break_unbreakable_blocks: true,
            string_duplication: true,
            gravity_block_duplication: true,
        }
    }
}

/// Explosion behaviour switches (`performance.explosions`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExplosionSettings {
    /// Per-tick budget for the work of one explosion; `None` = no budget
    /// (`performance.explosions.tick-budget-ms`, Vanilla `disabled`).
    pub tick_budget: Option<std::time::Duration>,
    /// Resting primed TNT ticks without re-checking its collision and its way
    /// (`performance.explosions.resting-fast-path`, Vanilla `false`).
    pub resting_fast_path: bool,
}

/// Rules and budgets of a world's simulation.
#[derive(Clone, Debug)]
pub struct LevelSettings {
    /// Scheduled block ticks run per tick (Vanilla: 65536).
    pub max_block_ticks: usize,
    /// Scheduled fluid ticks run per tick (Vanilla: 65536).
    pub max_fluid_ticks: usize,
    /// Chained neighbour updates before the rest is skipped (`max-chained-neighbor-updates`);
    /// negative means unlimited.
    pub max_chained_neighbor_updates: i32,
    /// `randomTickSpeed` game rule.
    pub random_tick_speed: i32,
    /// `waterSourceConversion` game rule.
    pub water_source_conversion: bool,
    /// `lavaSourceConversion` game rule.
    pub lava_source_conversion: bool,
    /// `doTileDrops` game rule (`BLOCK_DROPS`).
    pub block_drops: bool,
    /// `doEntityDrops` game rule (`ENTITY_DROPS`).
    pub entity_drops: bool,
    /// `max_snow_accumulation_height` game rule.
    pub max_snow_accumulation_height: i32,
    /// `fire_spread_radius_around_player` game rule (-1: everywhere).
    pub fire_spread_radius: i32,
    /// `spread_vines` game rule.
    pub spread_vines: bool,
    /// The server's difficulty (`level.getDifficulty()`).
    pub difficulty: crate::survival::rules::Difficulty,
    /// `getOverworldClockTime` (local difficulty), set by the server every tick.
    pub overworld_clock_time: i64,
    /// `getMoonBrightness` of this dimension (`visual/moon_phase`), set by the server every
    /// tick.
    pub moon_brightness: f32,
    /// The dimension's `infiniburn` tag.
    pub infiniburn: crate::block::fire::Infiniburn,
    /// The dimension's `fast_lava` attribute (the Nether).
    pub fast_lava: bool,
    /// The dimension's `gameplay/piglins_zombify` attribute (not in the Nether).
    pub piglins_zombify: bool,
    /// The dimension's `gameplay/increased_fire_burnout` attribute (biomes may set it).
    pub increased_fire_burnout: bool,
    /// `tntExplodes` game rule (`TNT_EXPLODES`).
    pub tnt_explodes: bool,
    /// `tnt_explosion_drop_decay` game rule.
    pub tnt_explosion_drop_decay: bool,
    /// `ServerLevel.isSpawningMonsters`: the `spawn_mobs` and `spawn_monsters` game rules.
    pub spawning_monsters: bool,
    /// The dimension has sky light.
    pub has_sky_light: bool,
    /// The dimension's `water_evaporates` attribute (the Nether).
    pub water_evaporates: bool,
    /// The dimension's `snow_golem_melts` attribute (the Nether); biomes override it.
    pub snow_golem_melts: bool,
    /// The bottom of the dimension's clouds (`visual/cloud_height`) where its
    /// `visual/cloud_color` is not transparent (the Overworld), for `Entity.isInClouds`.
    pub cloud_height: Option<f32>,
    /// Fire lights nether portals here (`BaseFireBlock.inPortalDimension`: the Overworld and
    /// the Nether).
    pub portal_dimension: bool,
    /// Exploit switches (D1).
    pub exploits: ExploitSettings,
    /// Explosion behaviour switches.
    pub explosions: ExplosionSettings,
    /// What the world hides of the items other players see (`anticheat.obfuscation.items`).
    pub item_obfuscation: crate::item_obfuscation::ItemObfuscation,
    /// Book and sign limits.
    pub writing: WritingSettings,
    /// Switches of the structure searches in the tick.
    pub structure_searches: StructureSearchSettings,
    /// Ticks a hopper waits after moving an item (`HopperBlockEntity.MOVE_ITEM_SPEED`, 8).
    pub hopper_transfer_cooldown: i32,
    /// Ticks a hopper waits after finding nothing to move (Vanilla 1: every tick).
    pub hopper_check_cooldown: i32,
    /// `performance.hoppers.sleep`: hoppers whose last attempt moved nothing skip the
    /// attempts until something they read changes (results as in Vanilla).
    pub hopper_sleep: bool,
    /// Radius of the experience orb merge scan (Vanilla 0.5).
    pub xp_merge_radius: f64,
    /// `performance.chunks.dragon-arena-in-background`: the dragon fight waits for its arena
    /// chunks instead of loading them while the tick waits (Vanilla's `isArenaLoaded`).
    pub dragon_arena_in_background: bool,
    /// The difficulty is peaceful (set by the server every tick).
    pub peaceful: bool,
    /// `spawnWardens` game rule (set by the server every tick).
    pub spawn_wardens: bool,
    /// `command_blocks_work` game rule (`isCommandBlockEnabled`).
    pub command_blocks_work: bool,
    /// `max_command_sequence_length` game rule (chain command blocks).
    pub max_command_sequence_length: i32,
    /// `send_command_feedback` game rule (new command blocks track their output).
    pub send_command_feedback: bool,
    /// `mobGriefing` game rule (`MOB_GRIEFING`).
    pub mob_griefing: bool,
    /// `universal_anger` game rule.
    pub universal_anger: bool,
    /// `projectiles_can_break_blocks` game rule.
    pub projectiles_can_break_blocks: bool,
    /// `block_explosion_drop_decay` game rule.
    pub block_explosion_drop_decay: bool,
    /// `mob_explosion_drop_decay` game rule.
    pub mob_explosion_drop_decay: bool,
    /// `players_sleeping_percentage` game rule.
    pub players_sleeping_percentage: i32,
    /// The dimension's `gameplay/bed_rule` attribute.
    pub bed_rule: crate::block::bed::BedRule,
    /// The dimension's `gameplay/straw_bed_rule` attribute.
    pub straw_bed_rule: crate::block::bed::BedRule,
    /// The dimension's `gameplay/respawn_anchor_works` attribute (the Nether).
    pub respawn_anchor_works: bool,
    /// The dimension, e.g. `minecraft:overworld`.
    pub dimension: String,
    /// Spawn protection of this world (set by the server every tick).
    pub spawn_protection: SpawnProtection,
    /// Paper's void damage settings of this world (plugins change them).
    pub void_damage: VoidDamage,
}

/// Paper's void damage of a world (`isVoidDamageEnabled`, `getVoidDamageAmount`,
/// `getVoidDamageMinBuildHeightOffset`): the default is Vanilla's (4 damage per tick from 64
/// blocks below the lowest block).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoidDamage {
    /// Whether living entities below the world take damage.
    pub enabled: bool,
    /// The damage per tick.
    pub amount: f32,
    /// Where it starts, relative to the world's lowest block.
    pub offset: f64,
}

impl Default for VoidDamage {
    fn default() -> Self {
        VoidDamage {
            enabled: true,
            amount: 4.0,
            offset: -64.0,
        }
    }
}

impl VoidDamage {
    /// The damage a living entity at height `y` takes in a world whose lowest block is
    /// `min_y`, `None` above the threshold (`LivingEntity.onBelowWorld` from
    /// `Entity.checkBelowWorld`).
    pub fn damage_at(&self, y: f64, min_y: i32) -> Option<f32> {
        (self.enabled && y < f64::from(min_y) + self.offset).then_some(self.amount)
    }
}

/// `isUnderSpawnProtection` of a world: the square around the world spawn that players other
/// than operators may not change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnProtection {
    /// Centre x, centre z and radius in blocks; `None` when it is off in this world.
    pub area: Option<(i32, i32, i32)>,
    /// The operators among the world's players (exempt).
    pub operators: Vec<EntityId>,
}

impl SpawnProtection {
    /// Whether `player` may not change the block at `pos`.
    pub fn protects(&self, player: EntityId, pos: BlockPos) -> bool {
        let Some((x, z, radius)) = self.area else {
            return false;
        };
        if self.operators.contains(&player) {
            return false;
        }
        let dx = pos.x.saturating_sub(x).saturating_abs();
        let dz = pos.z.saturating_sub(z).saturating_abs();
        dx.max(dz) <= radius
    }
}

impl Default for LevelSettings {
    fn default() -> Self {
        LevelSettings {
            max_block_ticks: 65536,
            max_fluid_ticks: 65536,
            max_chained_neighbor_updates: 1_000_000,
            random_tick_speed: 3,
            water_source_conversion: true,
            lava_source_conversion: false,
            block_drops: true,
            entity_drops: true,
            max_snow_accumulation_height: 1,
            fire_spread_radius: 128,
            spread_vines: true,
            difficulty: crate::survival::rules::Difficulty::Normal,
            overworld_clock_time: 0,
            moon_brightness: 1.0,
            infiniburn: crate::block::fire::Infiniburn::Overworld,
            fast_lava: false,
            piglins_zombify: true,
            increased_fire_burnout: false,
            tnt_explodes: true,
            tnt_explosion_drop_decay: false,
            spawning_monsters: true,
            has_sky_light: true,
            water_evaporates: false,
            snow_golem_melts: false,
            cloud_height: Some(192.33),
            portal_dimension: true,
            exploits: ExploitSettings::default(),
            explosions: ExplosionSettings::default(),
            item_obfuscation: crate::item_obfuscation::ItemObfuscation::default(),
            writing: WritingSettings::default(),
            structure_searches: StructureSearchSettings::default(),
            hopper_transfer_cooldown: 8,
            hopper_check_cooldown: 1,
            hopper_sleep: true,
            xp_merge_radius: 0.5,
            dragon_arena_in_background: false,
            peaceful: false,
            spawn_wardens: true,
            command_blocks_work: true,
            max_command_sequence_length: 65536,
            send_command_feedback: true,
            mob_griefing: true,
            universal_anger: false,
            projectiles_can_break_blocks: true,
            spawn_protection: SpawnProtection::default(),
            void_damage: VoidDamage::default(),
            block_explosion_drop_decay: true,
            mob_explosion_drop_decay: true,
            players_sleeping_percentage: 100,
            bed_rule: crate::block::bed::BedRule::can_sleep_when_dark(),
            straw_bed_rule: crate::block::bed::BedRule::destroy_on_leave(),
            respawn_anchor_works: false,
            dimension: "minecraft:overworld".to_owned(),
        }
    }
}

impl LevelSettings {
    /// Takes the simulation's game rules from `rules`.
    pub fn apply_game_rules(&mut self, rules: &crate::survival::rules::GameRules) {
        use crate::survival::rules::Rule;
        // Resolved once: this runs every tick in every world.
        static NAMED: std::sync::OnceLock<[Option<Rule>; 13]> = std::sync::OnceLock::new();
        let named = NAMED.get_or_init(|| {
            [
                "random_tick_speed",
                "water_source_conversion",
                "lava_source_conversion",
                "block_drops",
                "tnt_explodes",
                "tnt_explosion_drop_decay",
                "entity_drops",
                "max_snow_accumulation_height",
                "fire_spread_radius_around_player",
                "spread_vines",
                "mob_griefing",
                "projectiles_can_break_blocks",
                "players_sleeping_percentage",
            ]
            .map(Rule::by_name)
        });
        let [
            random_tick_speed,
            water_source_conversion,
            lava_source_conversion,
            block_drops,
            tnt_explodes,
            tnt_explosion_drop_decay,
            entity_drops,
            max_snow_accumulation_height,
            fire_spread_radius,
            spread_vines,
            mob_griefing,
            projectiles_can_break_blocks,
            players_sleeping_percentage,
        ] = named.map(|rule| rule.map(|r| rules.get(r)));
        if let Some(v) = random_tick_speed {
            self.random_tick_speed = v;
        }
        if let Some(v) = water_source_conversion {
            self.water_source_conversion = v != 0;
        }
        if let Some(v) = lava_source_conversion {
            self.lava_source_conversion = v != 0;
        }
        if let Some(v) = block_drops {
            self.block_drops = v != 0;
        }
        if let Some(v) = tnt_explodes {
            self.tnt_explodes = v != 0;
        }
        if let Some(v) = tnt_explosion_drop_decay {
            self.tnt_explosion_drop_decay = v != 0;
        }
        self.spawning_monsters = rules.bool(Rule::SPAWN_MOBS) && rules.bool(Rule::SPAWN_MONSTERS);
        if let Some(v) = entity_drops {
            self.entity_drops = v != 0;
        }
        if let Some(v) = max_snow_accumulation_height {
            self.max_snow_accumulation_height = v;
        }
        if let Some(v) = fire_spread_radius {
            self.fire_spread_radius = v;
        }
        if let Some(v) = spread_vines {
            self.spread_vines = v != 0;
        }
        self.command_blocks_work = rules.bool(Rule::COMMAND_BLOCKS_WORK);
        self.max_command_sequence_length = rules.get(Rule::MAX_COMMAND_SEQUENCE_LENGTH);
        self.send_command_feedback = rules.bool(Rule::SEND_COMMAND_FEEDBACK);
        if let Some(v) = mob_griefing {
            self.mob_griefing = v != 0;
        }
        self.universal_anger = rules.bool(Rule::UNIVERSAL_ANGER);
        if let Some(v) = projectiles_can_break_blocks {
            self.projectiles_can_break_blocks = v != 0;
        }
        self.block_explosion_drop_decay = rules.bool(Rule::BLOCK_EXPLOSION_DROP_DECAY);
        self.mob_explosion_drop_decay = rules.bool(Rule::MOB_EXPLOSION_DROP_DECAY);
        if let Some(v) = players_sleeping_percentage {
            self.players_sleeping_percentage = v;
        }
    }
}
