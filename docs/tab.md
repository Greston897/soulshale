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
2. Restart the server. The first start writes `plugins/soulshale-tab/config.toml` with the shipped
   default and shows it: a header with the server name, the player and the online and staff
   counts, a footer with the ping, and nametag prefixes for the `admin` and `vip` groups.
3. Edit `plugins/soulshale-tab/config.toml` and run `/tab reload` (permission `tab.reload`).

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

- the header and the footer every `header-footer.refresh-ticks` (default 4: 5 times a second, so
  the animations step), two packets per player per pass;
- the boards every `teams`/`sidebar`/`*-objective` `refresh-ticks` (default 20: once a second),
  which is one pass over every player per viewer, so a server with many players pays
  `players²` packets a second for its boards — TAB pays the same. Raise the intervals on a big
  server: 40 or 60 ticks for the boards is unremarkable.

Each player also has a task on its own entity that reads its health every 10 ticks for
`%health%`; it ends with the player, like every entity task.

Everything a client only sees goes through the client views (`board_*`, `tab_entry`,
`set_tab_list`): no world changes, no session replay, no packet is hand-written.

## The config

`plugins/soulshale-tab/config.toml` follows TAB's `config.yml`: the same sections, the same meanings, in
TOML. Lines take TAB's `&` codes (`&3`, `&l`, `&r`) or MiniMessage (`<gold>`, `<#E0B11E>`).

```toml
[header-footer]
enabled = true
refresh-ticks = 4

[[header-footer.designs]]
name = "default"
condition = ""                 # empty: always; `%world%=test` only in that world
header = ["&3&lSoulshale", "&7%player%"]
footer = ["&2Ping: %ping%"]

[teams]                        # TAB's `scoreboard-teams`
enabled = true
enable-collision = true        # `enable-collision`
nametag-visibility = "always"  # always | never | hide-for-other-teams | hide-for-own-team
see-friendly-invisibles = false
refresh-ticks = 20

[playerlist-objective]         # numbers next to the names
enabled = false
value = "%ping%"
fancy-value = ""
title = "TAB"
render-type = "integer"        # integer | hearts
refresh-ticks = 20

[belowname-objective]          # numbers below the name
enabled = false
value = "%health%"
fancy-value = "&c%health%"
fancy-value-default = "NPC"
title = "&cHealth"
refresh-ticks = 20

[sidebar]                      # TAB's `scoreboard`
enabled = false
title = "<#E0B11E>MyServer"
lines = ["&6Online:", "* &e%online%", "", "&bPing: &f%ping%"]
refresh-ticks = 20

[[animations]]                 # TAB's `animations.yml`
name = "Welcome"
interval-ticks = 10
frames = ["&eWelcome", "&6Welcome", "&cWelcome"]

[groups.admin]                 # TAB's `groups.yml`
tab-prefix = "&4&l[Admin] &c"  # the name in the player list
tab-suffix = ""
tag-prefix = "&4&l[Admin] &c"  # above the head
tag-suffix = ""
color = "dark_red"             # the name's colour (a team colour name)
```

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
| `%time%`, `%date%` | The UTC clock (`14:03:27`) and date (`2026-12-28`). |
| `%animation:<name>%` | The frame of that animation at this tick. |

An unknown placeholder stays as it is written, so a typo shows up in the list instead of
vanishing. Conditions take `%world%=test`, `%ping%>=100`, `!=`, `<`, `<=`, `>`, `;` for *and*
and `||` for *or*.

## Differences from TAB on Bukkit

These are deliberate; each comes from the server's model, not from a missing feature:

- **Tab-list name and nametag prefix are separate.** The name in the player list is the profile
  plus `tab-prefix`/`tab-suffix` (`tab_entry`'s display name), the nametag above the head is the
  team's `tag-prefix`/`tag-suffix`. On Bukkit both come from one team prefix, which is why TAB's
  `tabprefix` and `tagprefix` cannot both win there; here they can.
- **`%world%` is the folder's last segment**, not Bukkit's world name: one world in Soulshale is
  a folder with dimensions in it.
- **Groups come from permissions** (`tab.group.<name>`), TAB's `groups.yml` shape. TAB's
  sorting by weight is the config's key order today; a `weight` key and TAB's
  `PLACEHOLDER_A_TO_Z` sorters are on the roadmap below.
- **No proxy anything.** TAB syncs over MySQL/Redis/RabbitMQ for a proxy network; Soulshale
  servers talk through `soulshale-proxy`, and a network-wide scoreboard is not part of this
  plugin yet.
- **No PlaceholderAPI.** The table above is what there is; a plugin can offer a service instead
  (see [plugin development](plugins.md)), which is how another plugin would add its own
  placeholders.

## Not in this version

TAB's remaining features, in the order they are worth adding (the API already carries all of
them, no API change is needed):

1. `layout` (fixed slots in the player list: `tab_entry.order`, columns, `%ping%` icons).
2. `bossbar` (TAB's `bossbar.yml`: `bar_create`/`bar_set`/`bar_show` with the announce bar).
3. Sorting by `weight` and TAB's `PLACEHOLDER_A_TO_Z`/`%group%` sorters.
4. `per-world-playerlist` and `globalplayerlist` (`tab_listed` per viewer, the same call TAB's
   `unlistPlayer` ends up in).
5. `spectator-fix` and `pingspoof` (per-viewer `tab_entry` latency and flags).
6. `%memory-used%`/`%memory-max%` need a server rule the API does not expose; the plugin's own
   `soulshale-tablist` shows the process's memory instead.
7. Placeholders of other plugins (a service, see above).
