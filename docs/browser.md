# The server in a browser tab

`soulshale-web` runs the server in a browser tab: the same core, built for
`wasm32-wasip1-threads`, with a small JavaScript host (`crates/soulshale-web/web/`). Nothing is
installed; the world stays in the tab's private storage (OPFS) and can be exported as a ZIP.
Players join through the [tunnel](tunnel.md), since a page cannot listen on a port.

## Building and trying it

```sh
export WASI_SDK_PATH=/path/to/wasi-sdk-34.0   # wasi-sdk 34 or newer
cargo xtask web                                # module and page in target/web/
cargo xtask web --serve 127.0.0.1:8080         # the same, then serves the page
cargo xtask web --smoke /tmp/web-server        # starts and stops the server under Node
cargo xtask web --smoke /tmp/web-server --runs 5   # five times, each with a fresh world
cargo xtask web-bundle /tmp/web-bundle         # the versioned web bundle of a release
```

The web bundle (`soulshale-<version>-mc<minecraft>-web.tar.gz`, a release file; the nightly keeps
dev's as the artifact `web-bundle-dev`) holds the module, the runtime (`host.js`, `kernel.js`,
`thread.js`, `wasi.js`, `zip.js`, `storage-opfs.js`), the developer page, LICENSE, NOTICE and
THIRD-PARTY-LICENSES (needs cargo-about), and `manifest.json`: version, Minecraft version, commit,
the entry points (`entry`, `wasm`, `workers`, `storage`, `page`) and the size and SHA-256 of every
file. Its `hash` (the first 16 hex digits of the SHA-256 over the file sums) changes with any file;
all imports are relative, so a site serves the folder as it is under `/runtime/<hash>/` with
`Cache-Control: immutable`. The manifest also comes as `soulshale-<version>-mc<minecraft>-web.json`.

The page needs cross-origin isolation for its threads (`SharedArrayBuffer`): it must be served
with `Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp`,
as `--serve` does. Any static host that sets these two headers works.

On the page: accept the Minecraft EULA, start the server, type commands into the console, and
export or import the server folder as a ZIP. At the first start the server downloads the
Vanilla data from Mojang like everywhere else.

## How it works

| Part | Where |
|---|---|
| The server | `soulshale-web` (`src/main.rs`): the server with a console on standard input and output. |
| Threads | One Web Worker per thread (`thread.js`), on one shared memory (`wasi-threads`). WASI tells no core count, so the host passes `navigator.hardwareConcurrency` (Node: `os.availableParallelism()`) as `SOULSHALE_CORES`, at most one core per 128 MiB of the memory's maximum; a value outside 1..=1024 is logged and counts as one core. |
| Memory | `soulshale-platform`'s WASI allocator (`alloc`): each thread keeps freed blocks of up to 4 KiB in its own lists, so the threads seldom wait on the C library's `malloc` and its one lock (with eight busy threads about three times the allocations per second). The caches stay small (128 KiB per thread, 1 MiB shared) and go back after bursts of work: WebAssembly memory never shrinks. Under `malloc`, the platform's `sbrk` (`wasi/brk.rs`) grows the memory 32 MiB ahead of what it hands out: other threads see a grow only a moment later (until then their bounds checks use the old size), so memory just grown must not reach them. |
| WASI preview 1 | The kernel worker (`kernel.js`): descriptors, files, clocks, randomness, `poll_oneoff`. The threads call it synchronously over shared memory. |
| Files | OPFS with synchronous access handles in the browser (`storage-opfs.js`), the machine's folder under Node (`storage-node.js`). |
| Network | `soulshale-platform`'s `browser` feature: streams to other hosts are WebSockets to the relay's gateway (`wss://<relay>:25581/`), HTTP goes through `fetch`. |
| Mojang's APIs | They answer browsers without CORS headers, so the session and services APIs go through the relay's gateway (`/fetch?url=`); the Vanilla data comes from Mojang directly. |

### What the page gets from the shell

- **Status events.** The shell registers `ServerBuilder::events` and hands each event as one
  JSON object to the host import `soulshale_web.event`; the kernel passes it on in order with
  the output, and `startServer` calls `onEvent(object)`. Events (`event` field):
  `starting {step, percent}` (a step of the start finished), `ready`,
  `tunnel {state, address, message}` (`state`: `connecting`, `online`, `reconnecting`,
  `captcha`, `offline`), `captcha {url}`, `players {online, max, names}` (on changes, checked
  once a second), `saved {generation, flushed}` (every world saved; `flushed`: on disk, as
  after `save-all flush`), `stats {…}` (below), `stopping`, and `stopped {code}` (the shell
  ended, also after a failed start). Unknown fields and events are to be ignored: more come.
- **Stats.** Every 20 ticks (a second at the normal tick rate) while the server ticks, nothing
  while it is paused: `tps` (over those ticks, at most the tick rate), `mspt` and `msptMax`
  (mean and longest tick in ms), `ticks` (the ms of each of those ticks, oldest first, for a
  curve), `chunks` and `entities` (loaded in all worlds), `players`, `maxPlayers`,
  `memoryUsed` (bytes of the wasm memory; it only grows, so it is what reaches the limit) and
  `memoryLimit` (bytes, the runtime's `SOULSHALE_WEB_MEMORY_LIMIT`; `null` without it). The
  numbers are those the server measures anyway; without an event sink nothing is built.
- **Settings.** `startServer({args: ['settings', 'get']})` prints one JSON object on standard
  output and exits 0: `level-name`, `level-seed`, `gamemode`, `difficulty`, `view-distance`,
  `simulation-distance`, `max-players`, `white-list`, `enforce-whitelist`, `motd` (booleans and
  numbers typed), `profile`, `whitelist` (the names of `whitelist.json`) and `world-exists`.
  `['settings', 'set', '<json object>']` writes those keys (not `whitelist` and
  `world-exists`) into `server.properties` and `soulshale.toml` and exits 0, or writes nothing
  and exits 1 with the reason on standard error. A new `level-name` renames an existing world
  folder; `level-seed` cannot change once the world exists. No world is loaded.
- **Browser defaults** (`src/defaults.rs`, applied at the start and on every config reload):
  `online-mode` is always on (the relay carries only encrypted play traffic; the runtime sets
  `SOULSHALE_WEB_TEST=1` for local end-to-end tests with offline bots only), and where
  `soulshale.toml` does not set them: `storage.world-format = "anvil"` (an exported world opens
  in Vanilla), `tunnel.enabled = true`, `performance.threads.tick-phases` at most 4 and
  `storage.io-threads = 1` (every thread takes a 16 MiB stack of the tab's memory).

URL parameters of the page: `gateway` (WebSocket address template, `{host}` and `{port}` are
replaced; default `wss://{host}:25581/`) and `api-relay` (prefix for Mojang API requests; empty
turns it off).

A relay serves browser servers when its `listen.gateway` is set and its `[tls]` certificate is
publicly trusted (browsers refuse a self-signed one).

## What a tab cannot do

UDP (Bedrock players, voice chat, query), native plugins and the Paper plugin layer, restarts
that keep the players, and updates of the program. Turned on, they report at the start that the
target does not support them. A tab that is closed or put to sleep stops the server: export the world
to keep a copy outside the browser.
