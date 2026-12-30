# TAB (tab list, nametags, scoreboard)

The plugin `soulshale-tab` is TAB 6.3.0's user-facing features as a native Soulshale plugin: a
tab-list header and footer with designs, conditions and animations, the names, latency and game
modes of the player list, nametags above the head (prefix, suffix, colour, visibility and
collision), the player-list and below-name numbers and a sidebar scoreboard.

It is written against the plugin API in Rust (see [plugin development](plugins.md)), not a
Bukkit jar in a JVM: there is no Open Bukkit Layer, no `plugin.yml`, no PlaceholderAPI. A server
without it shows the vanilla list and spends nothing on it.

## Install it

1. Download `soulshale-<version>-mc<minecraft>-tab.soul` from the release of your server's
   version (it holds the plugin for every system) and put it into the server's `plugins/`
   folder. Plugins need `plugins.enabled` (on by default); on Linux the server starts
   `soulshale-gnu` for them, which the release archive holds.
2. Restart the server. The first start writes `config.toml`, `animations.toml` and `groups.toml`
   into `plugins/soulshale-tab/` with TAB's defaults, and shows them: the header and footer, the
   ping in the player list and the group prefixes.
3. Edit those files and run `/tab reload` (permission `tab.reload`). `/tab` alone lists the
   subcommands.

To build it yourself: `cargo build --release -p soulshale-tab`, then put
`plugins/soulshale-tab/plugin.toml`, `config.toml` and the library (`libsoulshale_tab.so`,
`soulshale_tab.dll`) into `plugins/soulshale-tab/` of the server folder.

## Commands and permissions

| Command | What |
|---|---|
| `/tab reload` | Re-reads `config.toml` and shows it to everyone at once. |
| `/tab info` | The enabled parts, the counts and every online player with its group and ping. |

| Permission | Default | What |
|---|---|---|
| `tab.reload` | op | `/tab`. |
| `tab.staff` | op | Counts the player in `%staffonline%`. |
| `tab.group.<name>` | — | Puts the player into the group `<name>` of the config (the first match in the config's order wins; without one it is `default`). |

## How it works

Every viewer has its own scoreboard: the plugin creates one board per player on join, shows it
(`board_show`) and sends that board's teams, objectives and scores. That is what makes
per-viewer text (`%player%`, `%ping%`, `%online%` in a line) and per-viewer nametags possible on
one server, and it is how TAB does it on Bukkit (a scoreboard per player there too).

A timer on the global owner counts ticks and runs the parts that are due:

- the header and the footer every 4 ticks (5 times a second, so the animations step), two packets
  per player per pass;
- the boards every 20 ticks (once a second),
  which is one pass over every player per viewer, so a server with many players pays
  `players²` packets a second for its boards — TAB pays the same. Raise the intervals on a big
  server: the rate is fixed for now.

Each player also has a task on its own entity that reads its health every 10 ticks for
`%health%`; it ends with the player, like every entity task.

Everything a client only sees goes through the client views (`board_*`, `set_list_name`,
`set_tab_list`): no world changes, no session replay, no packet is hand-written. The names of the
player list are the players' own entries, so they change with `set_list_name`, never with a fake
entry of their UUID.

## The config

Three files in `plugins/soulshale-tab/`, each the TAB file of the same name in TOML, with TAB's
keys and values (the shipped files are TAB 6.3.0's `config.yml`, `animations.yml` and
`groups.yml`, copied over):

- `config.toml` (TAB's `config.yml`): `header-footer`, `scoreboard-teams`, `playerlist-objective`,
  `belowname-objective` and `scoreboard`;
- `animations.toml` (TAB's `animations.yml`): one table per animation, `change-interval` in
  milliseconds and the `texts` it steps through;
- `groups.toml` (TAB's `groups.yml`): one table per group; `_DEFAULT_` gives the values a group
  does not set.

Lists are written one item per line. Lines take TAB's `&` codes (`&3`, `&l`, `&r`, `&#E0B11E`)
or MiniMessage (`<gold>`, `<#E0B11E>`, `<reset>`). A missing file is written with the shipped one.

```toml
[header-footer]
enabled = true

[[header-footer.designs]]          # the first design whose display-condition holds is shown
name = "default"
# no display-condition: always
header = [
  "&3&lServer name",
  "&r&7Online players: &f%online%",
]
footer = [
  "&2Ping: %ping%",
]

[scoreboard-teams]                 # nametags and the team options
enabled = true
enable-collision = true
invisible-nametags = false         # true hides the nametags
can-see-friendly-invisibles = false
disable-condition = "%world%=disabledworld"

[playerlist-objective]             # numbers next to the names
enabled = true
value = "%ping%"
fancy-value = "&7Ping: %ping%"
title = "TAB"
render-type = "INTEGER"            # INTEGER | HEARTS
disable-condition = "%world%=disabledworld"
```

```toml
# animations.toml
[Welcome]
change-interval = 400              # milliseconds
texts = [
  "&7&lW_",
  "&7&lWe_",
]
```

```toml
# groups.toml
[Player]
tabprefix = "&0&l[&7&lPlayer&0&l] &3"
tagprefix = "&2&lPlayer &3"

[_DEFAULT_]
tabprefix = "%luckperms-prefix%"
tabsuffix = "%luckperms-suffix%"
```

Not read yet (TAB's keys are kept in the files, the plugin ignores them): `scoreboard-teams.sorting-types`,
`case-sensitive-sorting`, `playerlist-objective`'s and `belowname-objective`'s `view-distance`, the
`scoreboard` profiles other than the one board, `customtabname`, `tablist-name-formatting`, and the
proxy and MySQL sections.

Three sections are TAB's, in the shape TAB uses, but they are not in TAB's `config.yml`; they are
this plugin's own keys, given here so each feature has a place: `[layout]` (TAB's `layout.yml`),
`[bossbar]` (TAB's `bossbar.yml`), `[sorting]` (TAB's `tablist-sorting`) and
`[per-world-playerlist]`. Their defaults are off (`sorting` is `none`).

`/tab reload` reads the three files again.

### Placeholders

| Placeholder | What |
|---|---|
| `%player%`, `%displayname%` | The player's name. |
| `%ping%` | Its latency in milliseconds. |
| `%health%` | Its health (one decimal). |
| `%world%` | Its world: the last segment of the world's folder (`world`, `overworld`, `the_end`). |
| `%group%` | Its group. |
| `%online%`, `%max_players%` | Players online, and the limit. |
| `%worldonline%` | Players in the same world as the viewer. |
| `%staffonline%` | Players with `tab.staff`. |
| `%mspt%`, `%tps%` | The server's tick time and ticks per second. |
| `%memory-used%`, `%memory-max%` | The memory the server uses and its limit, in megabytes (`unlimited` without one). Read from the server's cgroup (what a service manager or container limits), else the process's resident memory; Linux only, elsewhere `0`. |
| `%time%`, `%date%` | The UTC clock (`14:03:27`) and date (`2026-12-28`). |
| `%animation:<name>%` | The frame of that animation at this tick. |

An unknown placeholder stays as it is written, so a typo shows up in the list instead of
vanishing. Conditions take `%world%=test`, `%ping%>=100`, `!=`, `<`, `<=`, `>`, `;` for *and*
and `||` for *or*.

## Differences from TAB on Bukkit

These are deliberate; each comes from the server's model, not from a missing feature:

- **Tab-list name and nametag prefix are separate.** The name in the player list is the player's
  own entry with `tabprefix`/`tabsuffix` (`set_list_name`), the nametag above the head is the
  team's `tagprefix`/`tagsuffix`. On Bukkit both come from one team prefix, which is why TAB's
  `tabprefix` and `tagprefix` cannot both win there; here they can.
- **`%world%` is the folder's last segment**, not Bukkit's world name: one world in Soulshale is
  a folder with dimensions in it.
- **Groups come from permissions** (`tab.group.<name>`), TAB's `groups.yml` shape. A group's
  `weight` (default 0) orders the list with `sorting.mode = "weight"`.
- **No proxy anything.** TAB syncs over MySQL/Redis/RabbitMQ for a proxy network; Soulshale
  servers talk through `soulshale-proxy`, and a network-wide scoreboard is not part of this
  plugin yet.
- **No PlaceholderAPI.** The table above is what there is; a plugin can offer a service instead
  (see [plugin development](plugins.md)), which is how another plugin would add its own
  placeholders.

## Not in this version

TAB's remaining features, in the order they are worth adding:

1. `spectator-fix` and `pingspoof` (per-viewer `tab_entry` latency and flags of online players).
   The host refuses a `tab_entry` of an online player's UUID, so this needs a per-viewer call
   for latency and game mode in the server first.
2. `globalplayerlist`: the list of players on other servers of a proxy network. Single servers
   have none; the proxy's player data is not in the API yet.
3. Placeholders of other plugins (a service, see above; this is the next step, as PlaceholderAPI
   has its own expansions).
