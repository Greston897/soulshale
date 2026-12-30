# Soulshale documentation

The user guide (installation, administration, commands and features) is the documentation
site [docs.soulshale.org](https://docs.soulshale.org). This folder holds the reference that is
kept with the code:

| Page | What |
|---|---|
| [Configuration reference](configuration.md) | Every `server.properties` key and `soulshale.toml` rule with its values in each profile. Generated from `soulshale-config` by `cargo xtask config-docs` (also part of `cargo xtask egg`). |
| [Soulshale commands](commands.md) | `/soulshale` (`/soul`): version, status, TPS, tick times, profiler, chunks, entities, memory, config reload and player debug, with their permission nodes. |
| [Hosts that only allow a jar](server-jar.md) | The release's server jar: `java -jar` starts the program for the machine, console, stop, Java for Paper plugins, updates. |
| [Moving from Paper or Spigot](migration.md) | What the first start in a Paper, Spigot or Bukkit server folder takes over: settings, worlds and plugins. |
| [Play with friends without port forwarding](tunnel.md) | The tunnel through a relay: `/soulshale tunnel`, the key and several relays. |
| [The server in a browser tab](browser.md) | `soulshale-web`: building the page, how it runs (Web Workers, OPFS, the relay's gateway) and what a tab cannot do. |
| [Voice chat](voice.md) | The voice chat plugin `soulshale-voice` for the Simple Voice Chat mod: installing it, its settings, who hears whom, proxies and the tunnel. |
| [Distant terrain](distant.md) | The plugin `soulshale-distant`: far-away terrain for players with the Distant Horizons mod, from the chunks the world has; its limits and what it never does. |
| [Tab-list numbers](tablist.md) | The plugin `soulshale-tablist`: live RAM and CPU of the server (and tick time) in the footer of every player's tab list. |
| [TAB](tab.md) | The plugin `soulshale-tab`: TAB 6.3.0's header and footer, player-list names, nametags, below-name and player-list numbers and a sidebar scoreboard, configured like TAB. |
| [Proxy](proxy.md) | `soulshale-proxy` servers and starting them on demand when a player joins (command, Docker, HTTP). |
| [Scheduled tasks](schedule.md) | Restarts, backups, announcements and commands at fixed times (`[schedule]`, `/soulshale schedule`), time zones and daylight saving, missed runs. |
| [Updating without downtime](updating.md) | Restarting and updating the server while the players stay connected (`restart.keep-players`). |
| [Control socket](control-socket.md) | A Unix socket for panels and automation (`admin.control-socket`): commands with their feedback, state, saves, backups, world export, moving players, the console lines. |
| [Worlds](worlds.md) | World formats, folder layouts, conversion and export, data packs, saving and backups. |
| [Plugin development](plugins.md) | Writing native plugins with the Rust SDK, `plugin.toml`, threads, the API and ABI versioning. |
| [Architecture guide](architecture/README.md) | For contributors and forks: what each crate does, who owns which state, how a tick runs, the extension points, adding a mechanic or a crate; details on the server, configuration and world access. |
| [Development](development.md) | Setup, everyday commands, merging, Minecraft version updates, parity tests, benchmarks, Docker, releases and CI. |
| [Benchmarks](../benchmarks/README.md) | Nightly measurements: Soulshale's `vanilla` profile against Vanilla, its `balanced` profile against PaperMC (generated). |
