# Soulshale commands

Besides Vanilla's commands (and Paper's `/plugins`, `/version` with `commands.bukkit-commands`),
Soulshale has its own admin commands under `/soulshale <subcommand>`, alias `/soul`, also with
the namespace: `/soulshale:soulshale`, `/soulshale:soul`. They cost nothing while nobody uses
them: the figures are read when a command asks, and the profiler measures only while a profile
or a lag measurement runs. `/soulshale` alone (or `/soulshale help [<page>]`) lists the subcommands the sender may
use, in pages, each with a short description; hover shows every form and the permission node,
a click fills the command in. A line that does not parse gets the usage of its subcommand below
the error.

Each subcommand has its own permission node `soulshale.command.<subcommand>`. A permission
plugin (LuckPerms through the Paper layer, or a native plugin's permission provider) can grant
or deny it; without its answer the default operator level below applies. The command tree a
client gets shows only what the player may use. Texts are translatable
(`soulshale.command.*`) with English as the fallback.

| Command | Default | What |
|---|---|---|
| `/soulshale version` | everyone | Version, Minecraft version and commit, author, website and licence. Works in every profile; plain `/version` stays Vanilla's (or Bukkit's with `commands.bukkit-commands`). |
| `/soulshale status` | level 3 | TPS and tick times over the last 5 s, 1 min and 5 min (hover: average, p50, p95, max per window), resident memory of the process with its peak and limit, CPU use since the last `status`, players, per world the loaded chunks, entities and block entities, uptime and version. |
| `/tps` | level 2 | Ticks per second over the last 5 s, 1 min and 5 min, like Paper's `/tps`. Also `/soulshale:tps`; `/tps` without the namespace when `commands.bukkit-commands` is on (`balanced` and `spigot` profiles). Permission `soulshale.command.tps`. |
| `/mspt` | level 2 | Tick times (average, minimum, maximum in ms) over the last 5 s, 1 min and 5 min, like Paper's `/mspt`. Also `/soulshale:mspt`; `/mspt` with `commands.bukkit-commands`. Permission `soulshale.command.mspt`. |
| `/soulshale memory` | level 3 | Resident memory of the process and its parts: the worlds' chunks (blocks, light, heightmaps), entities and block entities, the cached chunk packets (per world on hover), the chunk copies the generation jobs running now work on (jobs per world on hover), the receive and send buffers of the connections (connections and bytes queued to send on hover), the program's code, the allocator's reserve of freed memory and, with the release allocator, what lies outside its pages (thread stacks, its own tables, a plugin JVM). "Other" is the rest of the heap: game data, registries, caches, work buffers of generation and light, plugins. Counting runs only when the command asks: nothing costs while it is unused. |
| `/soulshale chunks [<world>]` | level 3 | The chunks with the most entities and block entities, in one world or all; hover shows the entity types, a click teleports there. |
| `/soulshale entities [<world> [<type>]]` | level 3 | Entities by type; with a type the chunks with the most of it (click to teleport). |
| `/soulshale profile [<seconds>]` | level 4 | Profiles the server for 1 to 600 seconds (default 10): time per tick phase and world (network, plugins including the Paper layer, block ticks and redstone, chunk system, spawning, random ticks, entities, block entities, tracking, chunk sending, saving; plus the chunk system's work between ticks, which is not part of the tick time but takes the world's thread), entities by type, the chunks whose entities take the most time, plugins by their own time, natural spawn attempts by mob category, random ticks by block (with the precipitation checks), and synchronous chunk loads. In region threading the spawn attempts run on several threads; their times are summed over the threads. The summary goes to the sender (with hover and teleport clicks), the full report to `profiles/profile-<date>.txt` in the server folder. One profile at a time. |
| `/soulshale lag [<seconds>]` | level 3 | The built-in lag finder: measures what the ticks spend their time on for 1 to 300 seconds (default 10), then shows the top of each ranking; `/soulshale lag stop` ends the measurement early. See [Finding lag](#finding-lag). |
| `/soulshale lag (chunks\|entities\|blocks\|worlds\|plugins) [<page>]` | level 3 | A full ranking of the last lag measurement, in pages of ten. |
| `/soulshale reload config` | level 4 | Reloads `soulshale.toml` and names the changed keys that apply now and those that need a restart. Also from the console. |
| `/soulshale config [list [<section>] [<page>]]` | level 4 | Every setting of `soulshale.toml`. Without a section: the profile and the sections (the first part of the keys, and `worlds.<world>` for every loaded world), a click opens one. With a section (`performance`, `performance.threads`, `worlds.the_nether`): its keys in pages of eight, each with its value and where it comes from (`file`, `world` for a world's section, `env` for an environment variable, `auto` when weak hardware lowered it, `default` for the profile's value). Hover shows the description, the allowed values, the profile's default and whether a change applies at once or after a restart; a click fills in `set`. The keys come from the same catalogue as the [configuration reference](configuration.md), so new settings appear by themselves. Also from the console. |
| `/soulshale config get <key>` | level 4 | One key in full: value, source, default, allowed values, when a change applies, description, and `[Change]` and `[Reset]` buttons. A world's key is `worlds.<world>.<key>` (`worlds.the_nether.performance.spawning.monster-interval`; `minecraft:` may be left out, a world whose name has dots goes in quotes). |
| `/soulshale config set <key> <value>` | level 4 | Checks the value (a wrong one is refused with the allowed values or range), writes it into `soulshale.toml` and reloads it like `/soulshale reload config`. The file keeps its comments, order and formatting: a key that is commented out (as in the generated file) is uncommented in place, the file is replaced atomically. The answer says whether the change applies now or after a restart (with a `[Restart]` button that fills in `/soulshale restart`); when an environment variable sets the key, it says that the variable keeps winning. Values: `true`/`false`, a number, a word of an enumeration, `auto`, `vanilla` or `disabled` where the key accepts it, text (quotes optional), lists as `a, b` or `["a", "b"]`. Tab completion offers the keys part by part and the values a key accepts. |
| `/soulshale config reset <key>` | level 4 | Takes the key out of `soulshale.toml` (a key on its own line is commented out with the profile's value, so its documentation stays) and reloads, so the profile's value applies again. |
| `/soulshale config search <text>` | level 4 | The keys whose name or description holds the text, names first. |
| `/soulshale debug <player>` | level 4 | Client edition and version (Java, Java through the multi-version layer, Bedrock), brand, language, ping, address, world, view distance (effective, client, server) and the packet rates over the next second. |
| `/soulshale session` | level 2 | Only with session recording on (`debug.session-recording`); otherwise the subcommand does not exist (not in the help, not completed). The running session: its start (UTC, the name of its folder), ticks and marks. Also from the console. |
| `/soulshale session mark [<note>]` | level 2 | Marks the running session for checking at the current tick: `meta.json` of the recording gets `"marked": true` and the mark with its tick and note (the note is not recorded as a command). The nightly replay replays marked sessions first, at least up to the last mark, names the marks in its report, and the test servers keep them. Also from the console. |
| `/soulshale plugins [list [<page>]]` | level 4 | Every plugin (in pages of ten), native ones and the Paper/Spigot plugins of the Open Bukkit Layer, with version and state (enabled in green, disabled in red). Also from the console. |
| `/soulshale plugins reload` | level 4 | Loads all Paper/Spigot plugins anew while the server runs and players stay online: the plugins are disabled in reverse order (they save as on a shutdown), the Open Bukkit Layer drops their classes and loads itself and every plugin jar in `plugins/` from disk (new and changed jars and their configs), then enables them. Players see no join or quit; plugins find them online as after a reload on Paper. The plugins load in the background, only disabling and enabling run in the tick. One line tells how many plugins run and how long it took; a plugin that fails to load or enable is named and stays off, the others run. Unlike Paper's `/reload`, no class of the old plugins stays in memory. Also from the console. |
| `/soulshale plugins reload <plugin>` | level 4 | Loads one plugin, and the plugins that need it (`depend`), anew from its jar. Plugins that keep state in static fields or in other plugins can break this way; `/soulshale plugins reload` is the safe way. |
| `/soulshale plugins disable <plugin>` | level 4 | Disables a plugin and the plugins that need it. They stay disabled after a restart (`plugins/openbukkit/disabled-plugins.txt`) until `/soulshale plugins enable <plugin>`. |
| `/soulshale plugins enable <plugin>` | level 4 | Enables a disabled plugin (loading it first if it is not loaded); its dependencies must be enabled. |
| `/soulshale plugins load [<file>]` | level 4 | Loads and enables a jar put into `plugins/` while the server runs; the sender sees what loads, then the name and version of each plugin that runs or why one does not. Without a file it lists the jars of `plugins/` to load with a click. A plugin that listens to events no other plugin needed so far, or that needs Minecraft's internals while they are not loaded, gets them with `/soulshale plugins reload`. When the Open Bukkit Layer started without any plugin, it loads anew with the new jar instead (as `/soulshale plugins reload`), so the plugin gets every event and permission at once. Native plugins load only at the start. |
| `/soulshale tablist <targets> set <header> <footer>` | level 3 | Sets the header and footer of the player list (Tab) for the target players, each a text component like in `/tellraw` (`""` leaves one empty). `/soulshale tablist <targets> clear` empties both. Nothing is stored: players who join later see no header or footer until the command runs again, so a script that keeps them current runs it regularly (for example from the console or RCON with `@a`). Not recorded in session recordings. |
| `/soulshale players [<page>]` | level 3 | Every online player, by name and in pages of ten, with ping, client (Java version, through the multi-version layer, Bedrock) and world. Hover shows the UUID (and, for level 4, the address), a click runs `/soulshale debug <player>`. Also from the console. |
| `/soulshale ping [<player>]` | everyone | The own ping; another player's needs `soulshale.command.ping.others` (level 2). |
| `/soulshale worlds` | level 3 | The loaded worlds with their chunks (loaded, full), entities and players; hover shows the dimension type, view and simulation distance and what is not saved yet, a click teleports to the world's center. |
| `/soulshale maintenance` | level 4 | Whether maintenance mode is on. `/soulshale maintenance on [<reason>]` turns it on: only players with `soulshale.command.maintenance.bypass` (level 3) may join, others are refused with `maintenance.kick-message` and the reason, and the server list shows `maintenance.motd`. Players online stay; `/soulshale maintenance kick [<reason>]` also kicks those without bypass. `/soulshale maintenance off` ends it. Kept across restarts. |
| `/soulshale restart [update] [<seconds> [<reason>]]` | level 4 | Restarts after a countdown (`restart.countdown`, 60 seconds, without seconds): players see it in the chat at fixed steps and above the hotbar in the last ten seconds; then the server saves like `/stop` and exits with `restart.exit-code` (75), which a process manager restarts (Docker or systemd with a restart policy, a panel's restart on crash). On Linux with `restart.keep-players` (on by default) the players stay connected instead: the server starts the program again in the same process, which takes over their connections, and they only see the world reload ([Updating without downtime](updating.md)); a new binary placed next to the old one as `<name>.new` is used for it. The answer says whether the players stay connected (and why not). `/soulshale restart update [<seconds> [<reason>]]` updates to that `<name>.new`: it checks the new binary first and answers with its version, or why it cannot be used. `/soulshale restart 0` restarts at once. `/soulshale restart cancel` stops the countdown. `restart.schedule` restarts at fixed times of day. |
| `/soulshale backup [<name>]` | level 4 | Makes a backup at once while the server keeps running (the server saves, a background thread writes the backup, then uploads it to `backup.remote` if set) and tells the sender when it is written; `/soulshale backup now [<name>]` does the same. A name (1 to 48 letters, digits, `-` and `_`) goes into the backup's file name (`<level>-<date>_<time>-<name>.manifest`, or `.zip` with `backup.format = "zip"`); named backups are never deleted by `backup.keep`. `/soulshale backup status` shows the running backup, the last one with its file and duration, when the next automatic one (`backup.interval`) is due, the format, the remote with its last upload and a scheduled restore; `/soulshale backup list [<page>]` lists the backups in `backup.directory` with size (of the world; the hover shows what each added) and age, in pages of ten, named ones marked with their name (a click copies a backup's path, **Restore** suggests the restore). `/soulshale backup restore <backup>` (`latest`, a time stamp or a name, tab-completed) shows the folders a restore replaces with a **Confirm** button (`/soulshale backup restore <backup> confirm`): the restore is applied at the next start, never into the running world, after the worlds are kept as the backup `before-restore`; `/soulshale backup restore cancel` drops it. `/soulshale backup export <backup>` writes an incremental backup as one zip archive into `backup.directory/exports/`. `/soulshale backup save` shows whether autosave is on and when the next round starts, and per world the changed chunks, a running save round and the bytes waiting for the disk (saving itself stays `/save-all`). See [Worlds](worlds.md#backups). |
| `/soulshale schedule [list [<page>]]` | level 4 | The scheduled tasks of `[schedule]` with their next runs; `/soulshale schedule add <name> restart\|backup <when>`, `add <name> announce\|command "<when>" <text>`, `remove`, `run`, `skip`, `pause` and `resume <task>` change them (written into `soulshale.toml`, comments stay). Each action has its own node (`soulshale.command.schedule.add`, `.remove`, `.run`, `.skip`, `.pause`). See [Scheduled tasks](schedule.md). |
| `/soulshale pregen start [<world>] [center <x> <z>\|spawn] [radius <radius> [blocks\|chunks]] [shape square\|circle]` | level 4 | Pregenerates the chunks of a square (default) or circle around the center: the sender's position in that world, `spawn` (the world spawn; other dimensions than the overworld: 0 0) or the column given; without one the console takes the spawn. The radius is in blocks (default 1000) or, with `chunks`, in chunks. `/soulshale pregen start [<world>] worldborder` covers the world border. The world defaults to the sender's. `start` only shows the area, the number of chunks and an estimate of the disk space they take; `/soulshale pregen confirm` (or the `[Start]` button) within 60 seconds starts it. Chunks are generated, lit and saved in a spiral from the center by the normal chunk pipeline, then unloaded again, so memory stays flat; chunks that exist are skipped from the region index without loading them. It runs at full speed while the server has room and admits no new chunks while the ticks are slow (more than 80 % of their time), so players do not lag; `pregen.max-chunks-in-flight` bounds the chunks in progress at once (`auto`: 16 per CPU core). One pregeneration per world; it survives restarts (`soulshale-pregen.json`) and goes on where it stopped. |
| `/soulshale pregen [status]` | level 4 | The running pregenerations: done and total chunks, chunks per second, time left and the disk space used so far, with buttons to pause, continue and cancel. Progress also goes to the log and to the player who started it every 30 seconds. `/soulshale pregen pause [<world>]`, `continue [<world>]` (also `resume`) and `cancel [<world>]` act on one world, or every world without one. |
| `/soulshale trim start [<world>] [inhabited <seconds>]` | level 4 | Looks at the chunks of a world (default: the sender's) in the background and shows which barely visited chunks a trim would remove: chunks players spent at most `trim.max-inhabited-seconds` near (or the seconds given) that hold nothing of players and are not near their places or the spawn ([rules](worlds.md#trimming-barely-visited-chunks)). It shows their number and area, the disk space freed, how many chunks stay and why, and the regions with the most chunks to remove (a click teleports there). Nothing is changed; `/soulshale trim confirm [<world>]` (or the `[Trim]` button) within 30 minutes starts the trim. |
| `/soulshale trim [status]` | level 4 | The running scans, trims and undos with their progress (regions, chunks removed, disk space freed) and buttons to pause, continue and cancel, plans waiting for `confirm`, and the newest trims of the undo store with an `[Undo]` button. Progress also goes to the log and to the player who started a trim every 30 seconds. `/soulshale trim pause [<world>]`, `continue [<world>]` (also `resume`) and `cancel [<world>]` act on one world, or every world without one; a cancelled trim stops after the region in progress. A trim runs in the background region by region, waits while ticks get slow, writes every chunk into the undo store before it removes it, and goes on after a restart. The first trim of a world waits for a named backup `pre-trim` when backups are set up. |
| `/soulshale trim undo [<world>]` | level 4 | Puts back the chunks of the newest trim of the world that was not undone, where no chunk was generated meanwhile; loaded chunks and chunks with players near stay as they are. |
| `/soulshale trim purge [<world>]` | level 4 | Deletes the undo store of the world's trims (every world without one); they cannot be undone afterwards. Trims older than `trim.keep-days` are deleted on their own. |
| `/soulshale tunnel [status]` | level 4 | Play with friends without port forwarding ([tunnel](tunnel.md)): whether the tunnel to the relay is on, the address friends join (a click copies it), the relay, and why it waits or was refused. `/soulshale tunnel on` and `off` turn it on and off (`tunnel.enabled`, kept across restarts), `/soulshale tunnel name <name>` asks the relay for an own name (`tunnel.name`), `/soulshale tunnel name` alone goes back to the name the relay gave. Also from the console. |
| `/soulshale fork <world> [<name>] [creative]` | level 4 | Copies a running world into a separate test world `<name>` (default `<world>-test`, e.g. `overworld-test`) to try builds, redstone or plugins: the world is saved in its normal save round (no stall), then copied in the background with progress every five seconds, and the fork loads as an extra world with the same seed and generator, so new chunks match. The answer has a **Teleport** button. With `creative`, players play in creative mode inside the fork and get their game mode back when they leave it. The source world is never written to. `/soulshale fork tp <name>` takes the sender to the fork's spawn: players keep their inventory, but everything they change happens only in the fork. `/soulshale fork [list]` lists the forks with their source, age and buttons; `/soulshale fork reset <name>` makes the fork a fresh copy of its source again and `/soulshale fork delete <name>` removes it, both after a **Confirm** button (`... confirm`), and both only for forks, never for the default world or configured worlds; nobody may be in the fork. Permission `soulshale.command.fork`. See [Worlds](worlds.md#forks-test-copies-of-a-world). |
| `/soulshale voice [status]` | level 3 | The built-in [voice chat](voice.md): whether it runs and on which UDP port (or why not), the traffic, and every player with the Simple Voice Chat mod: connected, voice off, or not connected, and its group. Also from the console. |
| `/soulshale dump` | level 4 | Writes `dumps/dump-<date>.zip` for bug reports: version, system, tick times, worlds, plugins, threads, `soulshale.toml` and `server.properties` with every password, secret, token and key replaced by `<redacted>`, and the end of `logs/latest.log` with IP addresses masked. Nothing is uploaded; check the file before sharing it. |

Secrets (`proxy.velocity-secret`, `proxy.bungeeguard-tokens` and other keys marked secret) are
shown as `<redacted>` in every answer, also in the console, and only the console can change
them (not players and not RCON).

## Blocking commands

`commands.blocked` in `soulshale.toml` lists commands nobody may run: not players, operators,
command blocks, functions or the console. They are left out of the command tree players get,
so they are not suggested either, and a player who types one gets Vanilla's "Unknown or
incomplete command". An entry is a command (its namespaced name is blocked too) or a command
with subcommands; an entry for `soulshale` also covers `/soul`:

```toml
[commands]
# No stopping from the game or the console, no forks, no pre-generation.
blocked = ["stop", "save-off", "save-on", "soulshale fork", "soulshale pregen"]
```

or as a variable: `SOULSHALE_COMMANDS__BLOCKED='["stop", "soulshale fork"]'`. The list is read
at the start. Only the source `admin` of the [control socket](control-socket.md) runs blocked
commands.

## Finding lag

`/soulshale lag [<seconds>]` finds what slows the server down, like a profiler plugin but built
in. While no measurement runs it costs nothing: the ticks only check a flag. During a
measurement every world times, on its own tick thread, each ticked entity, block entity,
scheduled block and fluid tick, block event and random tick, and the plugin host times each
plugin's calls.
When the time is up (or after `/soulshale lag stop`) the sender gets the top three of each
ranking:

- **Chunks**: the time of the entities and blocks in each chunk. Hover shows what the time is
  made of (for example `hopper (block entity)`, `zombie`, `observer (block tick)`), a click
  teleports there.
- **Entity types**: the time of each entity type in all worlds; hover shows the chunks where it
  is spent.
- **Blocks and redstone**: block entities (hoppers, furnaces, spawners), scheduled block ticks
  (repeaters, comparators, observers, command blocks), fluid ticks, block events (pistons,
  note blocks) and random ticks (crops, grass, lava, snow and ice); redstone dust updates count
  for the block that caused them. Hover shows the chunks.
- **Worlds**: each world's tick time, with its busiest tick phases on hover.
- **Plugins**: each plugin's own time in calls from the server (event handlers, scheduled
  tasks, commands) on every thread; the time of a plugin called from another plugin counts for
  the called one. The Open Bukkit Layer counts as one plugin with the plugins it hosts.

Each line shows the milliseconds per tick and the share of the server's tick time. Worlds tick
in parallel, so the shares of several worlds can add up to more than 100%. Every ranking stays
available in pages (`/soulshale lag chunks 2`) until the next measurement. One measurement runs
at a time, a lag measurement or a `/soulshale profile`. The console gets the same report as
plain text.

## How the commands look

Every Soulshale command (the server's `/soulshale` and the proxy's commands) answers in one
style, built from the shared helpers in `soulshale_protocol::text::style`:

- **Header**: `--- Title ---`, the dashes dark grey, the title gold; lists in pages show
  `--- Title (1/3) ---` and end with `« Page 1/3 »`, whose arrows open the page before and after.
- **Help entries**: `/command <argument> - description`: the command aqua (a click fills it into
  the chat), arguments grey, the dash dark grey, the description white. Values of an argument,
  the full usage and the permission are on hover.
- **Fields**: `Label: value`, the label grey, values white, names (players, worlds, plugins,
  files, keys) yellow. List entries start with ` • `.
- **Outcomes**: success green, errors red, warnings gold; ratings such as TPS, tick times and
  ping green, yellow or red.
- **Actions**: `[Action]` buttons in green; a button that changes something fills the command in,
  one that only shows something runs it.
- **Width**: a line fits the default chat width (about 53 characters); details go into hover
  texts, long lists into pages. Numbers have thousands separators (`1,234`), sizes binary units
  (`64.0 MiB`), durations `1h 2m 3s`.
- **Console**: the same texts; the console shows the colours or plain text (`SOULSHALE_COLOR`).
- **Texts**: English, translatable (`soulshale.command.*`). Vanilla's commands keep Vanilla's
  texts, and Paper's `/tps`, `/mspt`, `/plugins` and `/version` keep Paper's.

With `plugins.development`, the console also has `soulshale plugin reload <id>` (a new build of a
native plugin).
