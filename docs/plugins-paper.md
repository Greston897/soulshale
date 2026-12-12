# Coming from Paper

[Plugin development](plugins.md) › Coming from Paper

Paper and Spigot plugins run unchanged on the Open Bukkit Layer ([Paper and Spigot
plugins](plugins.md#paper-and-spigot-plugins)). For native plugins, these are the counterparts
of Paper's API:

| Paper | Soulshale |
|---|---|
| `JavaPlugin.onLoad`, `onEnable`, `onDisable` | `Plugin::load`, `enable`, `disable` |
| `plugin.yml` | `plugin.toml` |
| `@EventHandler(priority, ignoreCancelled)` | `load.on::<event::X>().priority(..).ignore_cancelled().handle(..)` |
| `Event.setCancelled` | `e.cancel()`, `e.set_cancelled(..)` |
| Custom `Event` classes | Plugin events by name (`load.on_custom`, `ctx.fire`) |
| Brigadier commands (Paper command API) | `Command::literal`, `Command::argument`, `ArgType` |
| `Permission`, `hasPermission` | `load.permission`, `Player::has_permission` |
| `BukkitScheduler`, Folia's region and entity schedulers | `scheduler::run_on(Owner::..)`, `every`, `run_async` |
| The main thread | Owners: a world, a region, an entity; `Exclusive` for every world |
| `Player.sendMessage`, titles, action bar, tab list, sounds, particles | `Player::send`, `title`, `action_bar`, `tab_list`, `sound`, `particles` |
| `Player.teleport` across worlds | `Player::move_to` |
| `Entity` and its subtypes | `ctx.entity(uuid)` with properties, attributes, effects, data |
| `PersistentDataContainer` | Persistent data of entities, players and item stacks |
| `MobGoals`, `Pathfinder` | `Goal`, `navigate`, `move_to`, `set_target` |
| `Block`, `BlockData` | `ctx.world(w).block(pos)`, `BlockState` |
| `TileState` | `block_entity`, `merge_block_entity` |
| `World` (time, weather, game rules, border) | `World`, `WorldMut` |
| `WorldCreator` | `World::create` |
| `ChunkGenerator`, `BlockPopulator` | `slots::generator`, `slots::populator` |
| `ItemStack`, `ItemMeta`, data components | `ItemStack` with components and persistent data |
| `Inventory`, custom inventories | `slot`, `set_slot`, `give`, `Menu` |
| `Scoreboard`, `BossBar` | `raw::scoreboard`, `raw::bossbars` |
| `getNewScoreboard`, `Bukkit.createBossBar`, `Player.setWorldBorder`, `sendHurtAnimation`, `unlistPlayer`, `storeCookie`, `sendLinks`, packet holograms and NPCs | `raw::client` ([Client views](plugins-packets.md#client-views)) |
| `ServicesManager` | `provide_service`, `find_service` |
| ProtocolLib, PacketEvents | `network::listen`, transactions |
| Adventure components, MiniMessage | `Text`, `text!` markup |

Not covered yet: maps, villager trades as an API, fake blocks and hidden entities per player,
resource packs, the server list ping; the Open Bukkit Layer covers them for
Paper plugins.
