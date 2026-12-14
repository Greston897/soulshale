# Development

## Setup

- Rust is pinned in `rust-toolchain.toml`; rustup installs it on the first `cargo` call.
- `cargo install --locked cargo-nextest cargo-deny` (or the prebuilt binaries).
- Recommended: [sccache](https://github.com/mozilla/sccache) as `RUSTC_WRAPPER` shares compiled
  dependencies between checkouts and target directories (a fresh clone builds in about half
  the time).
- The first build extracts the Vanilla data from Mojang's server jars (network, `curl` and a JDK; see
  [Vanilla data](#vanilla-data)): about two minutes, once per machine. A JDK 25 is otherwise
  needed only for golden regeneration.
- `cargo xtask setup` once per clone (`--global`: for every clone of this user): installs the
  merge driver for generated and collective files (see [Merging](#merging)).

## Merging

Many branches land in parallel, so files that every branch extends are built to merge without
conflicts:

- **Merge driver** `soulshale` (`xtask/src/merge.rs`, installed by `cargo xtask setup`, a copy
  of the xtask binary under `.git/soulshale/` or with `--global` under
  `~/.local/share/soulshale/`). `.gitattributes` lists the files it merges: `Cargo.lock` (per
  package; dependency lists as sets), the golden `KEYS.toml` files (per entry), the Pterodactyl
  egg (per field and per variable), `Cargo.toml` files and the rule catalogue (two insertions at
  the same place keep both; TOML must still parse, Rust must pass rustfmt) and `lib.rs`,
  `mod.rs`, `main.rs` (the same for `mod`/`use` lines). Any other conflict stays a normal
  conflict. Run `cargo xtask setup` again after the driver changes.
- **After a merge** run `cargo xtask regen`: it rewrites the generated files from their sources
  (the egg and the configuration reference; cargo updates `Cargo.lock` while building xtask). A conflict in a
  generated file is resolved by taking either side and running it.
- **One file per entry** where a list grows with every change: parity scenarios
  (`scenarios/*.json`) and their known divergences (`scenarios/divergences/<scenario>.toml`).
  Keep new registries that way (directory scanning), or sorted with one entry per line and a
  trailing separator.

## Everyday commands

| Command | What |
|---|---|
| `cargo fmt --all` | Format. |
| `cargo xtask lints` | Clippy with the clean-code rules: CI fails on any warning or source file over 1500 lines (see CONTRIBUTING.md). |
| `cargo nextest run` | Tests (`.config/nextest.toml`; no fail-fast). |
| `cargo nextest run --run-ignored all` | Including the bulk tests that CI runs nightly. The comparisons with Vanilla worlds need the worlds and their environment from `scripts/reference-worlds.sh` (`set -a; . <(scripts/reference-worlds.sh); set +a`). |
| `cargo test --doc` | Doc tests (nextest does not run them). |
| `cargo deny check` | Licences, advisories, duplicate and wildcard dependencies (`deny.toml`). |
| `cargo xtask codegen [--check]` | Write the tables the build generates to `target/generated/` for reading (`--check`: only generate them). |
| `cargo xtask egg --check` | The two Pterodactyl eggs and `docs/configuration.md` match the configuration schema (`cargo xtask egg` regenerates them). |
| `cargo xtask dev [--release] [-- <args>]` | Build and run the server in `./run`. |
| `cargo xtask regen` | After a merge: rewrite generated files (egg, configuration reference). |
| `cargo bench -p <crate> --bench <name> [-- <filter>]` | Measure micro benchmarks (see [Micro benchmarks](#micro-benchmarks)); `cargo test --bench '*' -p <crate>` runs each once. |
| `cargo xtask microbench ab <A> <B> [<filter>] [-p <crate>]... [--host soulshale-bench2]` | A/B comparison of the micro benchmarks of two revisions (`.` = this checkout). |
| `cargo xtask callgrind -p <crate> --test <name> [--base <rev>] [--set K=V]... [-- <args>]` | Instruction counts of one test binary at a base commit (default `origin/dev`) and in this checkout, totals and the functions that changed most. The base stays built in `target/callgrind/base`, so repeated comparisons only rebuild what changed. |

## Vanilla data

The data in Mojang's server jar (block states, registries, packets, items, entities, biome
parameters, ...) belongs to Mojang and is not in the repository. The repository only pins the
versions: `data/vanilla/version.toml` (the current version) and
`data/multiversion/<id>/version.toml` (the older versions the multi-version layer translates),
each with the jar's URL and SHA-1.

The build scripts of `soulshale-data` and `soulshale-multiversion` (`crates/soulshale-datagen`)
make the data on the first build: they download each pinned jar from Mojang, verify its SHA-1,
run Mojang's data generator and `tools/extractor`, write the normalised data to the cache and
generate the Rust tables into `OUT_DIR`. A cache entry is
`<cache>/vanilla-data/<id>-<full|mv>-<key>/`, where the key hashes the jar's SHA-1, the extractor
sources and the pipeline code, so it is made once per machine and pipeline version and every
branch finds its own. Warm builds do not touch the network or Java; a build script reruns only
when a pin, the extractor sources or the cache entry changes.

| Variable | Effect |
|---|---|
| `SOULSHALE_CACHE_DIR` | Cache root (default `$XDG_CACHE_HOME/soulshale`, `~/.cache/soulshale`, `%LOCALAPPDATA%\soulshale`). |
| `SOULSHALE_DATA_DIR` | Use this pre-extracted directory instead (`vanilla/`, `multiversion/<id>/`, made by `cargo xtask vanilla export <dir>`): offline machines or machines without Java. Its jar SHA-1s must match the pins. |
| `SOULSHALE_JAVA_HOME`, `JAVA_HOME` | The JDK for the extraction (also `JAVA_HOME_25_X64` of GitHub runners and `java` on `PATH`). Without a JDK of the version the jar needs, Eclipse Temurin 25 is downloaded from Adoptium (SHA-256 checked) into `<cache>/jdk/`. |

The first build prints a warning with the extracted versions and the time (about 20 s for the
current version, two minutes for the eleven older ones, in parallel with compiling). CI, the
release and nightly workflows keep `vanilla-data/` in the GitHub cache; the Docker build keeps
`~/.cache/soulshale` in a cache mount. Tests that read the data files use
`soulshale_data::VANILLA_DATA_DIR` and `soulshale_multiversion::data_paths`; code that embeds a
report uses `soulshale_data::raw`.

| Command | What |
|---|---|
| `cargo xtask vanilla update [<id>] [--jar <server.jar>]` | Extract a version into the cache, pin it in `data/vanilla/version.toml` and print a change report. |
| `cargo xtask multiversion add <id>...` | Extract older versions for the multi-version layer and pin them in `data/multiversion/<id>/version.toml`. |
| `cargo xtask vanilla export <dir>` | Copy the data of all pinned versions to `<dir>` (for `SOULSHALE_DATA_DIR`). |

## New Minecraft versions

Soulshale targets only the newest Minecraft release, pinned in `data/vanilla/version.toml`. The
nightly workflow runs `cargo xtask version check` and opens an issue when Mojang releases a newer
version. While the switch to that release is under way, `data/vanilla/port.toml`
(`version = "<id>"`) names it: the check then reports it as a warning instead of failing, and
still fails as soon as an even newer release appears. The final switch removes the file.

| Command | What |
|---|---|
| `cargo xtask version check` | Fails if a newer release than the pinned one exists (a warning for the release named in `data/vanilla/port.toml`). |
| `cargo xtask version update <id>` | Preview (any release, pre-release or snapshot): data (into the cache), pins, generated code, built-in block tags, packet test vectors, version texts, goldens and a test run in the worktree `target/version/<id>/tree/`, and the change report `target/version/<id>/change-report.md` (protocol, packet fields, registries, blocks, items, entities, data pack, goldens, failing tests, affected code areas, hand work checklist). The pinned version stays. |
| `cargo xtask version update <id> --final` | The switch itself (releases only): the same in this checkout, and removes `data/vanilla/port.toml` if it names `<id>`. |
| `cargo xtask place-tags` | Rewrite the built-in block tag lists (block ids) of `crates/soulshale-game/src/block/place/tags.rs` from the pinned version. |
| `cargo xtask vectors` | Record the packet test vectors again from the pinned Vanilla server. |

Golden harness sources that do not compile against the new jar are left out (with what needs
them) and named in the report; porting them is part of the switch.

### Switching to a new version

1. Preview as soon as a pre-release or release candidate is out:
   `cargo xtask version update <id>`, on a branch `version/<id>` (`--allow-snapshot` with
   `--final` pins a pre-release there; the branch lands only after the release).
2. The command does everything that follows from the data alone: extracts both server jars
   with `tools/extractor`, stores and pins the new data, keeps the outgoing version for the
   multi-version layer (`data/multiversion/<old>/version.toml`), generates the code, the
   Pterodactyl eggs and the Minecraft version lists, rewrites the built-in block tags, the
   version in the README and the release examples, records the packet test vectors and all
   goldens from the new Vanilla server, builds and runs the tests.
3. Work through the checklist at the end of the change report. It lists what is left for
   the given version, typically:
   - failed pipeline steps: the extractor or golden harness against changed game code;
   - the affected code areas with their compile errors, failing tests and goldens
     (worldgen, gameplay scenarios, data tables), compared with the decompiled Vanilla
     classes;
   - the multi-version step for clients of the outgoing version
     (`crates/soulshale-multiversion/src/v<old>.rs`) when the protocol changed;
   - Vanilla's data fixes between the two data versions
     (`crates/soulshale-datafix/`);
   - the behaviour of new blocks, items and entity types;
   - the Bedrock tables (`tools/bedrock-data/generate.py`) once the Java and Bedrock
     mappings of the new version are published;
   - a release of the Open Bukkit Layer for the new server (`scripts/release/pin-openbukkit.sh`);
   - `cargo xtask lints` and `cargo xtask parity quick`.
4. Commit the pins, goldens, vectors, block tags and version texts with the code changes.

Tests that fail when a new version brings something nobody handled yet:

| Test | Fails when |
|---|---|
| `soulshale-protocol` `sets::coverage` | a serverbound packet is neither decoded nor listed as knowingly not decoded |
| `soulshale-worldgen` `behaviour::class` | a block is missing from the generation class table while other blocks of its Vanilla class are listed, or a new Vanilla block class has not been classified |
| `soulshale-bedrock` `data::tests` | the Bedrock tables do not cover every Java block state and item |
| `soulshale-multiversion` `steps::every_entity_type_reaches_every_version` | a new entity type has no stand-in for clients of an older supported version |

## Build profiles

| Profile | Use |
|---|---|
| `dev` | Daily work. Line tables only; dependencies optimised. |
| `release` | Shipped binary: fat LTO, one codegen unit, stripped. Slow to build. |
| `release-fast` | Close to release speed, quick to rebuild; test server deploys. |
| `profiling` | Release code with symbols for perf, flamegraphs and heaptrack. |

Keep `cargo build` and `cargo test` on one set of compiled crates: a feature enabled only in
`[dev-dependencies]` (directly or by a dev-only crate's own dependencies) changes the features
of a shared dependency in test builds, and cargo then compiles that dependency and every
workspace crate above it a second time. Enable such a feature in the normal dependency, and
keep dev-only crates free of dependencies (the micro benchmarks use `tools/microbench`, not
criterion, for that reason). Build scripts share no compiled crates with the rest, so their
dependencies (`soulshale-datagen`) stay few: downloads go through the system `curl`.

## Test server

`ssh soulshale-test` (host overridable with `SOULSHALE_TEST_HOST`). Players may only use ports
30000-30999: Paper (reference) runs on 30000, Soulshale on 30001 and up. The machine is
provisioned by `scripts/testserver/provision.sh`; every Soulshale server is a systemd unit
`soulshale@<port>` in `/opt/soulshale/<port>`, with Paper's whitelist.

**30001, 30002 and the proxy on 30010 always run the newest green dev.** `soulshale-autodeploy`
(a systemd timer on the test server, every 30 minutes) downloads the build of the newest dev
commit whose CI workflow passed (artifact `testserver-bin` of the job "Binary size", `release-fast`;
the test server compiles nothing), announces the
restart in chat 10 seconds ahead, restarts the instances and rolls back to the previous binary
if one does not start. The MOTD shows the deployed commit; the deploy log is
`/var/log/soulshale-autodeploy.log` (`soulshale-autodeploy status`). Don't deploy branches to
these ports by hand: landing on dev is enough. For a test before landing, use a port in
30003-30099 and stop it afterwards.

| Command | What |
|---|---|
| `cargo xtask testserver provision` | Install or update users, units and the deploy helper (idempotent). |
| `cargo xtask deploy [--port 30003] [--release]` | Build (`release-fast`, or `release`) and (re)start `soulshale@<port>` (not 30001/30002). |
| `cargo xtask testserver status` | Services, listening ports and the last auto-deploys. |
| `cargo xtask testserver logs [<port>]` | Follow the log. |
| `cargo xtask testserver start\|stop\|restart [<port>]` | Control a server; stop also disables it. |
| `cargo xtask testserver incidents [list [<count>]]` | The newest crashes and suspicious disconnects. |
| `cargo xtask testserver incidents show <id>` | Summary and backtrace of an incident. |
| `cargo xtask testserver incidents fetch [<id>...]` | Download bundles to `target/incidents/<id>/` (no ids: all not downloaded yet). |

### Incidents

No log digging: `soulshale-incidents` (a systemd service on the test server) follows the journal
of every `soulshale@<port>` and of `soulshale-proxy` and saves an incident bundle in
`/var/lib/soulshale-incidents/<id>/` for

- every **crash**: a panic, a crashed world thread, an exit with an error, a kill or an OOM kill
  (systemd restarts the instance as before);
- every **suspicious disconnect**: a log line starting with `Suspicious disconnect` (the
  server's disconnect diagnosis), a player who loses the connection within 10 s of logging in,
  or a disconnect with an error as reason. Not on the load test instance 30901; at most one per
  instance and player in 10 minutes.

A bundle has `summary.txt` (time, instance, signature, deployed commit and binary, the players
online with their world and login position, the trigger lines, the Soulshale frames of the
backtrace), `backtrace.txt`, `journal.log` (the instance's journal from 5 minutes before a crash,
2 minutes before a disconnect, to 30 seconds after) and `meta.json`. The signature is the panic
location (the first Soulshale frame when the panic is inside std), the exit status or the
disconnect reason; `list` marks the first incident of a signature `new`, so known crashes stand
out from new ones. Bundles are kept 60 days, at most 300. `cargo xtask testserver status` shows
the last five. On the test server itself: `soulshale-incidents list|show <id>`, and
`soulshale-incidents scan <since> [<until>]` collects a past time range after the fact.

## Micro benchmarks

A change outside the hot paths proves that it costs no performance with a micro benchmark of
what it touches (a full load test is only needed on the hot paths themselves). The micro
benchmarks are `[[bench]]` targets with `harness = false` on `tools/microbench` (no criterion:
see [Build profiles](#build-profiles)):

| Bench (package) | What |
|---|---|
| `tick` (soulshale-test) | One server tick of typical scenes in the scenario server: `mobs_mixed_1000` (mob AI, movement, collision), `items_500` (item physics), `animals_200` and `animals_200_players_8` (the difference is mostly the entity tracker), `hoppers_busy`, `hoppers_idle`, `redstone_dust_toggle` (block updates, power), `repeaters_toggle` (scheduled ticks), `random_ticks_farm` |
| `chunk` (soulshale-chunk) | Section block reads and writes per palette, chunk packet encoding |
| `tickets` (soulshale-world) | Chunk ticket levels of a moving player |
| `light` (soulshale-light) | Recomputing a 3 × 3 chunk area, updates after one and after 40 block changes |
| `worldgen` (soulshale-worldgen) | Noise biomes of a 3 × 3 area, terrain without and with carvers (the difference is the carver step) |
| `storage` (soulshale-storage) | Chunk decode and encode (Vanilla's golden chunk), zlib and LZ4, region file record writes and reads |
| `nbt` (soulshale-nbt) | Binary NBT read and write (file and network), SNBT parsing and printing |
| `packets` (soulshale-protocol) | Framing movement packets (plain, compressed, encrypted), decoding incoming movement, zlib |
| `dispatch` (soulshale-plugin-host) | Plugin event dispatch through the C ABI: no-op handler, handler with one upcall, 100 events |
| `alloc` (soulshale) | Allocation patterns with the release allocator (`--all-features`): small objects, buffer growth, string trees, frees on another thread |
| `platform` (microbench) | Clocks, thread spawn and park/unpark, atomics and mutex, positioned file IO and `sync_data` |

`cargo bench -p <crate> --bench <name> [-- <filter>]` measures: every benchmark warms up,
calibrates its iterations per sample and prints min, median and max time per iteration
(`MICROBENCH_MEASURE_MS`, default 3000, sets the measuring time). `cargo test --bench '*'`
runs every routine once; CI and the train check do that for every bench, the quick check for
the benches whose file a change touches (`scripts/bench-smoke.sh`), so they keep compiling and
working.
Under `cargo xtask callgrind -p <crate> --bench <name> -- <filter>`, `--set
MICROBENCH_SMOKE_ITERS=N --set MICROBENCH_SMOKE_ITERS=2N` gives the instructions of N iterations
without the setup. The `tick`, `worldgen` benches need the Vanilla data pack
(`$SOULSHALE_CACHE`, extracted on first use).

A new benchmark: realistic inputs (Vanilla data, typical sizes), named `<area>/<what>`, a few
seconds at most, expensive setup inside the `bench_function` closure (a filter then skips it),
and an entry in the table above.

### Comparing two revisions

`cargo xtask microbench ab <A> <B> [<filter>] [-p <crate>]... [--rounds n] [--host <host>]`
builds both revisions (`.` is this checkout with its uncommitted changes) with `release-fast`
and all features, each in its own worktree `target/microbench/a` or `b` whose target directory
stays warm (`-p` builds only those packages: much faster). It then runs the benchmarks 6 rounds
per side (`--rounds`), interleaved per bench binary in the order A B, B A, ..., 0.5 s each
(`--measure-ms`), and prints (and writes `target/microbench/runs/<time>/summary.md`) one row
per benchmark:

| Column | Meaning |
|---|---|
| A, B | Median of the side's round medians (time per iteration) |
| change | B against A |
| noise | Robust spread of a side's round medians: 1.4826 × their median absolute deviation, in percent of the median (the larger side); one disturbed round does not move it |
| verdict | **faster** / **SLOWER** when a rank test (Mann-Whitney U, two-sided, p < 1 %) separates the rounds of the two sides and the change is larger than the noise; `~` otherwise; `only A`/`only B` for benchmarks one side lacks |

Where to run it: `--host soulshale-bench2` (the A/B machine: 4 dedicated cores, idle, under its
benchmark lock; the binaries are copied there, the Vanilla data downloads there once) for
changes of a few percent; without `--host` on the shared development machine only for changes
far larger than the noise column shows (it is often heavily loaded). A **SLOWER** row on bench2
is a regression to fix or to explain; noise over 5 % means the benchmark or the machine was
not quiet: run it again with a filter.

`cargo xtask ab <A> <B> -- micro -p <crate> --bench <name> [<filter>] [--rounds n]` measures
one bench binary on the A/B machines through the team's A/B queue (the first free of bench2 and
the mini-PC outside its nightly series, under its benchmark lock): both binaries are built on
the build box (here when it is offline), run in turns A B, B A, ... (6 rounds) on the same
machine, pinned to one thread of every physical core but the first, and the summary
(`target/ab/<time>/summary.md`) shows per benchmark the runs, medians, B against A and its 95 %
confidence interval. This is the way to time micro benchmarks on a measurement machine;
instruction counts (`cargo xtask callgrind`) may still run locally.

## Benchmarks

`cargo xtask bench all|<scenario>...` runs the benchmark suite on the test server against
Soulshale (soulshale@30901) with the `vanilla` and the `balanced` rule profile, Vanilla and Paper
(`cargo xtask bench list` shows the
scenarios; the test server is locked with `soulshale-bench lock` while it runs, about 3.5 h for
`all`). Raw results stay on the test server under `/opt/soulshale/bench/suite/<time>/`
(`<scenario>-<server>.json` plus `run.json`, the whole run).

**The repository is the source of truth for the published numbers** (the documentation site
reads them from there). Nobody copies numbers by hand:

| File | What |
|---|---|
| `benchmarks/README.md` | Generated summary: regressions and improvements of Soulshale against the previous run at the top, then per scenario tables and mermaid charts, with date, dev commit, versions and hardware. Never edit it. |
| `benchmarks/results/latest.json` | The newest result of every scenario (each with its own date and commit). |
| `benchmarks/results/history.json` | One line per run: the numbers the regression check compares. |
| `benchmarks/results/runs/<time>.json` | Every published run as measured, one line per scenario. |

Values that a server cannot measure are marked n/a (with the reason), broken runs error and
servers that did not reach the load failed; nothing is filled in. A change counts as a
regression or improvement when it exceeds 10 % and a small absolute step per unit (0.5 ms,
0.3 s, 16 MiB, 2 %), or three robust deviations (MAD) of the last 10 runs where the number
scatters more. Changes of the reference servers are listed separately as an indicator of the
machine's own noise.

- `cargo xtask bench <scenarios> --publish` (clean checkout only) or, for a finished run,
  `cargo xtask bench publish <time|latest|path/to/results.json>` writes these files.
  `cargo xtask bench report` regenerates the README from them.
- **Nightly, unattended:** the benchmark machine runs the series by itself
  (`soulshale-bench-auto`, see `scripts/testserver/provision.sh`), a few sections per night in
  rotation (`sections_per_night` in `/etc/soulshale-bench-auto.conf` on the machine, default 2 of
  the 6 sections entities, dense, blocks, players, world and 1c1g; `soulshale-bench-auto status`
  shows the next ones), and renders the results with its own history (`bench publish`); it has
  no write access to the repository. Every scenario keeps the date of the run that measured it,
  the gate judges only the scenarios a night measured. A daily job
  copies those results into `benchmarks/` of a fresh dev checkout, regenerates the READMEs with
  that checkout's `cargo xtask bench report`, commits them on the branch
  `bench/results-<date>` and hands it over; it lands on dev like any other branch. Changes
  under `benchmarks/` alone start no CI run. `cargo xtask bench nightly` does the same on a
  machine that may push. When a run breaks half-way, `cargo xtask bench publish <time>`
  publishes what it measured.

## Docker image

`Dockerfile` builds a static (musl) binary on an empty base for linux/amd64 and
linux/arm64. `cargo xtask docker [--push]` cross-compiles both binaries here (fast, sccache) and
builds the image on `$DOCKER_HOST`, the local engine, or else the test server over SSH (dev
containers cannot run an engine); `--push` pushes `$SOULSHALE_IMAGE` (`<registry>/<name>`,
required for pushing; without `--push` the image is called `soulshale`) with the tags `dev` and
the short commit hash (needs `PRIVATE_DOCKER_REPO_KEY`). Plain
`docker build .` builds the binary inside the image instead.

The proxy image is the Dockerfile's target `proxy`: the static `soulshale-proxy` (musl, with the
server's allocators) and its own third-party licences on an empty base, nothing else.
`cargo xtask docker --proxy [--push]` builds it as `$SOULSHALE_IMAGE-proxy`, `docker build
--target proxy .` builds the binary inside the image. Usage and a Compose example: [Proxy](proxy.md#docker).

Plugins: the static binaries cannot load libraries, so the image and the Linux release archives
also ship `soulshale-gnu` (zigbuild `<arch>-unknown-linux-gnu.2.28`, feature `release-allocator`: the same allocator), and the
image the glibc files it and a Java runtime load (from `debian:bookworm-slim`, copied without
running anything). The static binary starts it in its place only when `plugins/` holds plugins
(`crates/soulshale/src/runtime.rs`, `plugins.runtime`). The release also publishes it alone
(`<stem>-gnu`, in `SHA256SUMS`): the bare Linux binary downloads exactly its own release's one
when it is missing, and stops with an error naming the file when it cannot.

Linux x86_64 (image and release archive) ships two builds: `soulshale` for every x86-64 CPU and
`soulshale-x86-64-v3` (AVX2/BMI2/FMA, bit-identical, fewer instructions). The baseline binary
starts the v3 build in its place when the CPU supports it (`crates/soulshale/src/cpu.rs`) and the
log says which one runs (`CPU build: ...`); `SOULSHALE_CPU=baseline` keeps the baseline. The static
builds and `soulshale-gnu` bring their own allocator (`crates/soulshale/src/alloc.rs`): jemalloc
on x86-64 (a background thread returns freed pages after 1 s, `background_thread:true,
dirty_decay_ms:1000,muzzy_decay_ms:0` as built-in options, which `_RJEM_MALLOC_CONF` overrides;
#591: 15-35 MiB less RSS with players than mimalloc at the same speed), mimalloc on aarch64
(jemalloc fixes its page size at build time and would not start on 16/64 KiB page kernels).
The mimalloc builds commit arena memory only on use and return freed pages after 10 ms
(`MIMALLOC_ARENA_EAGER_COMMIT=0`, `MIMALLOC_PURGE_DELAY=10` as built-in defaults; the variables
still override them), and give blocks of 128-512 KiB pages of their own, which go back to the
system once freed, for lower RSS (#164, #313, #412).

Host tools for the cross build:

```sh
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl \
    x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
cargo install --locked cargo-zigbuild
mkdir -p ~/.local/zig && curl -fsSL https://ziglang.org/download/0.14.1/zig-x86_64-linux-0.14.1.tar.xz \
    | tar -xJ -C ~/.local/zig --strip-components=1   # then put ~/.local/zig on PATH
scripts/docker/install-docker.sh --client   # Docker CLI and buildx
```

### Pterodactyl eggs

`deploy/pterodactyl/egg-soulshale.json` (*Soulshale*, every setting) is generated from the typed
schema in `soulshale-config`:
every `server.properties` key (`ServerProperties::INFO`, except those declared `panel = false`)
and every `soulshale.toml` rule (except the `debug` group) becomes a variable named like its
`SOULSHALE_<KEY>` override, with the documentation, default, range or allowed values. The
curated `ESSENTIALS` in `xtask/src/egg.rs` come first, in their order and with plain names and
one-sentence descriptions; all other variables follow grouped by area (`AREAS`, the first part
of the rule's table) with the area as name prefix, so new keys appear without changes to the
generator. Panels render `in:true,false` as a switch (Pterodactyl) and other `in:` rules as
dropdowns. No variable decides before the operator enters a value (precedence: panel > file >
profile): text and number fields start empty, booleans and enumerations of `server.properties`
keys, rules and the profile get a dropdown starting at `default`, which the server ignores like
an empty value (`EnvOverrides`, `property_vars` in `soulshale-config/src/overrides.rs`). Only the
EULA, the log level and the ports (from the allocation, in the startup line) are always set.
Every start logs each value a variable replaces in a file (`Override`).
The image dropdown comes from `deploy/minecraft-versions.txt` (one line per Minecraft version
with images, `<version> beta|stable`, newest first): one entry per version (`mc<id>-beta` or
`mc<id>`), the version of the sources first (the default), then `latest` (once a stable exists)
and `beta`. `cargo xtask egg` (also run by `version update` and `regen`) adds the version of the
sources and marks it stable for a stable workspace version, `egg --check` fails while the file
lacks it; delete a line by hand when a version gets no more images. `deploy/pterodactyl/egg-soulshale-simple.json` (*Soulshale
(Simple)*) holds only the curated `SIMPLE` settings with plain-language descriptions; everything
else keeps the file's or the profile's value. Both eggs share images, startup, stop and variable names, so a
server can switch between them; `egg --check` fails if a simple variable is missing in the full
egg or its default is not valid there. After a change of the schema run `cargo xtask egg`; CI
and the `egg` test of xtask fail while a committed egg is stale. `cargo xtask egg smoke [--image
<ref>]` starts an image like Wings does (STARTUP, `/home/container`, UID 988, read-only root)
and pings it. How to import and use the eggs is in the README.

### Configuration reference

`docs/configuration.md` is generated from the same schema by `cargo xtask config-docs`
(`xtask/src/configdoc.rs`): every `server.properties` key with its default, and every
`soulshale.toml` rule with its value in each profile, its kind, whether it needs a restart and
its environment variable. `cargo xtask egg` writes it too and `cargo xtask egg --check` fails
while it is stale, so a new or changed rule only needs its doc comment in the catalogue.

## Fuzzing

`fuzz/` holds the cargo-fuzz targets of the input decoders (crate `soulshale-fuzz`, its own
workspace, built with nightly): binary NBT, SNBT, inbound framing and decompression, the framing
round trip, and one target per connection state for the serverbound packet decoders. Committed
seeds are in `fuzz/seeds/<target>`; the growing corpus (`fuzz/corpus`) and crashes
(`fuzz/artifacts`) are not committed.

| Command | What |
|---|---|
| `scripts/fuzz.sh [seconds] [jobs]` | Build all targets once and run them in parallel (default 300 s each). |
| `cargo +nightly fuzz run -O <target> fuzz/corpus/<target> fuzz/seeds/<target>` | Run one target. |
| `cargo +nightly fuzz run -O <target> fuzz/artifacts/<target>/<file>` | Reproduce a crash. |

A crash becomes a regular regression test next to the exploit tests in
`crates/<crate>/tests/exploits.rs`, which name the SEC rule of the security research they cover.

## Parity tests

Soulshale is compared with the pinned Vanilla jar (architecture section 13). The Java harness in
`tools/extractor/src/dev/soulshale/extractor/golden/` runs Vanilla in-process and records
goldens; the Rust tests compare against them exactly.

- **Data goldens** (`crates/soulshale-test/tests/data_goldens.rs`): registries, block state ids,
  items, packet ids and the loaded Vanilla data pack (dynamic registries, tags).
- **Scenario traces** (`crates/soulshale-test/scenarios/*.json`, format in
  `crates/soulshale-test/src/scenario.rs`): a scenario runs tick by tick on Vanilla and in
  Soulshale; blocks of a region, pending block and fluid ticks and entities must match in every
  frame. Every scenario also runs serially and in parallel (verify mode). Tier `fast` goldens
  are in the repository and run on every push; tier `bulk` goldens live in
  `$SOULSHALE_GOLDENS` (default `target/goldens`) and run nightly.
- **World generation goldens** (`crates/soulshale-worldgen/tests/`).

Every golden is keyed by Minecraft version, jar SHA-1, harness version
(`tools/extractor/harness-version`, bump it when shared recording code changes) and the hash of
its scenario or recorder source. A missing or stale golden fails; it is never skipped.

| Command | What |
|---|---|
| `cargo xtask golden check` | Repository goldens are current (CI, no Java). |
| `cargo xtask golden regen [--all] [--bulk] [<name>...]` | Record missing or stale goldens (JDK 25). |
| `cargo xtask golden bless <scenario>...` | Accept Soulshale's trace for intended differences. |

`SOULSHALE_SCENARIO=<name>,... cargo test -p soulshale-test --test parity` runs only those scenarios.
`SOULSHALE_SCENARIO_SHARD=<k>/<n>` runs only every n-th scenario in name order from the k-th on.

### Mob parity scenarios

Mob AI, path finding and entity behaviour must match Vanilla tick for tick. Every mob gets at
least one scenario `crates/soulshale-test/scenarios/mob_<what>.json` (see `mob_zombie_chase.json`):
a small arena (`setup`), the time of day (`time`), the entities (`entities`: players and mobs
with a `name` and a `seed`, `"finalize": false` to skip `finalizeSpawn`) and actions such as
`hurt`. The recorder runs it in Vanilla with fixed entity ids, UUIDs and seeds (its Java agent
makes every Vanilla random reproducible), and the trace holds per tick and entity: position,
motion, rotation, health, target, running goals and target goals (Vanilla class names), the
navigation path and the state of the entity's random (`rng`) and of the level random.

Adding a mob:

1. Map its goals to Vanilla's class names in `goal_name` (`crates/soulshale-test/src/game_world.rs`).
2. Write the scenario and record it: `cargo xtask golden regen mob_<what>` (JDK 25).
3. Run `SOULSHALE_SCENARIO=mob_<what> cargo test -p soulshale-test --test parity`: it prints the
   first differences with expected and actual values. The first tick where `rng` differs is
   the first random call Soulshale makes differently (a missing goal, a draw from the wrong
   random, a different call order). The number of draws between two `rng` states shows how
   many calls each side made.
4. Fix it, or record what is left in `scenarios/divergences/<scenario>.toml` (tick, cause, owner): the
   check then stays green while the first difference is at exactly that tick, fails when it
   moves earlier (a regression) and asks to raise the tick when it moves later. Editing that
   file needs no new recording.

Adding an action or a field to `Op` (`crates/soulshale-test/src/scenario.rs`): give the new
field a type that implements `Default` (usually `Option<_>`) and derive `Default` for new action
structs that need it. Every construction site names only `tick`, `kind` and the fields of its own
kind and ends with `..Op::default()`, so a field added on another branch never breaks it; keep
new sites that way.

Scenario players are mock players: they join on a connection nobody reads and load no chunks
(the region's chunks are the world). No client moves them, so the server does, in Vanilla as in
Soulshale (`Survival::simulate_movement`): knockback, pushes and explosions move them with
gravity, friction and collisions. Their motion is not compared, their position and body yaw
are.

The recorder makes Vanilla's other hidden state fixed as well: every scenario starts at game
time 0, and every shuffled behaviour list (`ShufflingList`, the brains' `RunOne` gates) seeds its
own random with the same constant (`ParityHooks.SHUFFLE_SEED`), as Soulshale's scenario world
does.

### Older clients against Vanilla

The multi-version layer is compared with Mojang's own servers, using Mojang's clients:

| Command | What |
|---|---|
| `cargo xtask multiversion real-clients [--versions <id>,...]` | One Soulshale server, every supported client version joins it under Xvfb and plays a fixed session (join, walk, break, place, inventory, chest, chat, command, nether portal, death and respawn, leave). |
| `cargo xtask multiversion client-parity [--versions <id>,...] [--jobs <n>] [--shard <k>/<n>]` | Per version, the same session once against Mojang's server of that version and once against Soulshale, each on its own server with a void world. A relay between client and server records every clientbound packet. |

`client-parity` compares what the client of each version receives: the packet kinds per
connection state (and in play the counts where they differ several times over), the order of
the configuration phase, the synchronised registries with their data, the tags (each difference
is classified against the tags of the current version: lost by the translation, or changed by
Vanilla since that version), feature flags and known packs, the session steps, and warnings in
the client log that only Soulshale causes. It needs Java, `xvfb`, `xdotool`, `imagemagick` and
Mesa (`libgl1-mesa-dri`, and `libegl1` for clients from 26.4 on), downloads the clients and servers into `~/.cache/soulshale/clients`,
and writes `report.md` and `result.json` to `target/client-parity`. Every difference is either
fixed or listed in `crates/soulshale-multiversion/client-differences.toml` with its versions,
cause and owner; an unlisted difference fails the run. Packets about other entities and batched
block changes depend on randomly spawned mobs and on tick timing: they are not compared. The heavy nightly on
soulshale-test2 runs it (step `client-parity`) when the multi-version layer or the comparison
changed since its last green run, or a week after it; a red run repeats every night and reaches
PlainBoard through the daily status report.

The state: every supported version from 1.20.1 up to the current one is compared, and no
version shows a difference that is not listed. The listed differences are deliberate (the `raw`
chat type plugins use, known packs naming every release of a protocol, the recipe list resent to
clients before the newer recipe book), follow from what Vanilla changed since that version (older
clients get the current version's tags, so their prediction follows the rules the server
enforces), or are core
differences the current version's own client sees as well. Open in the layer: tags Vanilla
renamed or removed since a version are not recreated under their old name.

## Releases

Soulshale has its own [SemVer](https://semver.org) version (`version` of `[workspace.package]`
in `Cargo.toml`) with the Minecraft version it targets attached as build metadata; the Minecraft
version is the `id` pinned in `data/vanilla/version.toml` (`cargo xtask version update`), never
written by hand. `soulshale --version` and the first log line show both and the commit, e.g.
`Soulshale 0.1.0-beta.1 (Minecraft 26.4, 3bd22ae)`.

| What | Scheme | Example |
|---|---|---|
| Git tag, GitHub release | `v<version>+mc<minecraft>` | `v0.1.0-beta.1+mc26.4` |
| Release archive | `soulshale-<version>-mc<minecraft>-<os>-<arch>.<tar.xz\|zip>` (`.tar.gz` up to 0.1.0-beta.11) | `soulshale-0.1.0-beta.1-mc26.4-windows-x86_64.zip` |
| Bare server binary (without archive) | `soulshale-<version>-mc<minecraft>-<os>-<arch>[.exe]` | `soulshale-0.1.0-beta.1-mc26.4-linux-x86_64`, `soulshale-0.1.0-beta.1-mc26.4-windows-x86_64.exe` |
| Bare plugin build (Linux, `soulshale-gnu`) | `soulshale-<version>-mc<minecraft>-linux-<arch>-gnu` | `soulshale-0.1.0-beta.1-mc26.4-linux-x86_64-gnu` |
| Web bundle (server in a browser tab) and its manifest | `soulshale-<version>-mc<minecraft>-web.tar.gz`, `.json` | `soulshale-0.1.0-beta.1-mc26.4-web.tar.gz` |
| Docker tag, immutable | `<version>-mc<minecraft>` | `0.1.0-beta.1-mc26.4` |
| Docker tag, newest of a channel for a Minecraft version | `mc<minecraft>-<channel>`, stable: `mc<minecraft>` | `mc26.4-beta`, `mc26.4` |
| Docker tag, newest of a channel | `<channel>` | `beta` |
| Docker tag, newest release | `latest` | `latest` |

The channel is the first part of the pre-release (`beta` of `0.1.0-beta.1`, `rc` of
`0.2.0-rc.1`). Pre-releases are GitHub pre-releases and never move `mc<minecraft>`; they move `latest`
only while no stable release exists (no tag `v<x.y.z>+mc<minecraft>`), a stable release always
moves it, so a later pre-release never takes `latest` back from a stable.
`scripts/release/meta.sh [<tag>]` derives all names from the sources and fails for a tag that
does not match them.

The server's update check (`[updates]`, see [Updating](updating.md)) reads GitHub's release list
and these names. To test it against a fake release, set `SOULSHALE_TEST_RELEASES_URL` to a
release list in GitHub's format (`tag_name`, `html_url`, `assets[].name`,
`assets[].browser_download_url`); the list and its files may then be served over plain HTTP.

To release: set the workspace version (and the `version` of every internal crate in
`[workspace.dependencies]`), land it on dev, promote dev to main and push the tag
`v<version>+mc<minecraft>` on that commit. The tag starts `.github/workflows/release.yml`:

- It builds the release profile for Linux (static musl, x86_64 and aarch64, cargo-zigbuild on a
  runner of each architecture, plus `soulshale-x86-64-v3` and `soulshale-gnu` for plugins),
  Windows (x86_64, static C runtime) and macOS (aarch64 and x86_64), one job per binary, packs
  each platform's binaries with LICENSE, NOTICE, THIRD-PARTY-LICENSES and a README.txt
  (`scripts/release/package.sh`, template `scripts/release/README.txt`) and creates the GitHub
  release with SHA256SUMS and generated notes. Every build job stops after 45 minutes; the jar
  and the release are only made when every platform was built (the `Server jar` job names what is
  missing). A job that GitHub cancels because no runner took it (short macOS arm64 pool) is
  started again by `.github/workflows/release-retry.yml` (up to three more attempts); a job that
  ran and failed is not.
- The archives: `.tar.xz` for Linux and macOS (`xz -9e`, files in name order: its 64 MiB
  dictionary reaches back over one binary, so the three Linux x86_64 builds, which share most of
  their bytes, pack to about 24 MB together; 64 MiB is the most BusyBox's tar unpacks),
  `.zip` for Windows (7-Zip Deflate at its strongest, which Windows' own extractor opens).
- Its `size` job holds every release binary against its `[release]` entry in
  `size-baseline.toml` and warns about more than 5 % growth (see "Binary size" under CI).
- Every release file gets a build provenance attestation (`gh attestation verify <file> --repo
  hthoene/soulshale`) and SHA256SUMS a keyless Sigstore signature, `SHA256SUMS.sigstore.json`
  (`cosign verify-blob --bundle SHA256SUMS.sigstore.json --certificate-identity-regexp
  '^https://github.com/hthoene/soulshale/.github/workflows/release.yml@refs/tags/v'
  --certificate-oidc-issuer https://token.actions.githubusercontent.com SHA256SUMS`).
- Its `docker` job builds the linux/amd64 and linux/arm64 images from the same Linux binaries
  (`Dockerfile`, `BINARY=prebuilt`): the server image `<user>/soulshale` and the proxy image
  `<user>/soulshale-proxy` (target `proxy`, from the static proxy binaries the build job makes
  as artifacts `proxy-linux-<arch>`, which are not in the archives). It checks them
  (`scripts/docker/check-image.sh`: `--version`, `/licenses/`, the server's
  `license --third-party`) and keeps both platforms of each as an OCI archive (artifact
  `docker-<image>`); it pushes nothing. The last job, `publish`, is the only one that makes
  anything public, and only after every platform was built, packed and signed and the jars and
  both images were made: it first checks that neither image's version tag nor the
  release is published yet, then attests and signs the files, pushes both images byte for byte
  with the tags above (`scripts/release/docker-publish.sh`, skopeo `--preserve-digests`), signs
  them with keyless cosign (`cosign verify` against the workflow like above) and creates the
  release last. A run that fails earlier leaves nothing public; when `publish` fails after the
  pushes, re-running the failed job finds this run's own images on the version tags and goes on
  (a version tag that holds another image stays as it is and stops the release). The Docker Hub secrets `DOCKERHUB_USERNAME` and
  `DOCKERHUB_TOKEN` belong to the GitHub environment `docker-hub`. The channel tags `beta` and `latest` move only for
  the newest Minecraft version of `deploy/minecraft-versions.txt`, so an update for an older
  version does not take them back; a stable release also moves `mc<minecraft>-beta` and `beta`.
  The Pterodactyl eggs offer every version of that file (see "Pterodactyl eggs").
- A manual run (`gh workflow run release.yml --ref <branch>`) is a dry run: the archives become
  workflow artifacts, the images are built and checked and `publish` pushes them to a registry of
  its own on the runner, and nothing is published.

`.github/workflows/docker.yml` is for manual Docker Hub runs and compiles inside Docker. With
`release_tag` it rebuilds that release's image with the branch's Dockerfile; with `release_tag`
and `retag` it builds nothing and only points the moving tags, as the branch's `meta.sh` computes
them, at the published image of that release (`gh workflow run docker.yml --ref dev -f
release_tag=v0.1.0-beta.3+mc26.3 -f retag=true`). `-f dry_run=true` builds both platforms of the
ref and checks the image without pushing. `image` (`both`, the default, `server` or `proxy`)
chooses the images of a run; each runs as a job of its own with the same rules. Publishing runs only from main or dev (environment
`docker-hub`), signs the pushed image with keyless cosign and refuses to rebuild a release whose
version tag (`<version>-mc<minecraft>`) is already on Docker Hub: published version tags never
change, only `retag` moves the other tags.

All workflows read with `permissions: contents: read` and widen it only in the jobs that publish,
attest or sign. Every action is pinned to a full commit SHA with its version as a comment, the
Docker base images to digests; Dependabot (`.github/dependabot.yml`) proposes the updates to dev.
The Dockerfile checks the downloaded cargo-about and Zig archives with SHA-256 sums.

THIRD-PARTY-LICENSES comes from `scripts/release/third-party-licenses.py` (needs cargo-about:
`cargo install --locked cargo-about --features cli`): the licences of every crate in the
server's dependency graph for the built targets, the bundled C sources and the static C library,
checked against the allow list of `deny.toml`. The build embeds the file `SOULSHALE_THIRD_PARTY_LICENSES`
names (`soulshale license --third-party`); without it a note stands in its place. The Docker
image and `cargo xtask docker` generate it themselves; CI's dependency job runs the script, so a
new dependency without an allowed, readable licence fails there.

The binaries hold everything but Mojang's data: the first start downloads the pinned server jar
into `cache/` (internet access needed once, no Java). Only the part with the data (the inner
server jar, a third of the jar) is downloaded and unpacked while it arrives; it is checked against
its pinned SHA-256 before the server uses it. This runs while the plugins load, and the log shows
the download's progress.

The data is unpacked into `cache/vanilla/<sha1>/` (about ten thousand small files) and then
written once more as one file, `cache/vanilla/<sha1>.bundle` (`soulshale_datapack::files`):
every start reads that file once from start to end, checks its CRC-32, keeps its index in memory
(about half a MiB) and serves the Vanilla pack's files from it. On slow storage such as SD cards,
opening thousands of files took minutes; one file takes seconds. A bundle that is missing,
broken, of an older format or of another pack is built again from the folder (an existing cache
is converted on its next start); if that fails, the folder is read as before. Only the Vanilla
pack is bundled: world and plugin data packs are read from their folders and zip files. Code
that lists or reads data pack files uses `soulshale_datapack::files::{read_dir, read, is_dir,
is_file}`, never `std::fs` directly, so it gets the bundle too. The browser build makes no bundle:
its host already serves the pack folder from one archive (`folder_archive`).

### Signing the Windows build

`soulshale.exe` is signed with a Certum code signing certificate kept in Certum's cloud
(SimplySign). SimplySign has no command-line or API login, only the login dialog of SimplySign
Desktop, so the release workflow does what a person would: the job `sign` (only on tags) runs on
`windows-latest`, installs SimplySign Desktop (official installer, pinned by version and
SHA-256 in `.github/workflows/release.yml`), fills its login dialog with the account e-mail and
a TOTP code computed from the secret of the SimplySign app's QR code
(`scripts/release/simplysign-login.ps1`, TOTP in `scripts/release/totp.ps1`, tested against the
RFC 6238 vectors by `scripts/release/totp.tests.ps1`, which the job runs first), waits for the
certificate in the user's certificate store and signs `soulshale.exe` in the Windows archive
with `scripts/release/sign-windows.ps1 -ArchiveDir` (signtool, SHA-256 file digest, RFC 3161
timestamp from `http://time.certum.pl`, `signtool verify /pa`) and puts the signed
`soulshale.exe` in place of the bare executable asset. The signed files replace the build's
artifact, so SHA256SUMS and the release are made from it and the notes say
"`soulshale.exe` is code-signed (publisher: ...)".

- Without the secrets (forks, or before they are set) the job only notes that, and the release
  is published unsigned; its notes say that `soulshale.exe` is not code-signed.
- With the secrets, any failure (login rejected, no certificate, signing or verification
  failed) fails the job and nothing is published: re-run the failed jobs of the workflow run
  (Actions, the run, "Re-run failed jobs"). A rejected login is retried with a code of a later
  TOTP period, at most three submissions in all, because repeated wrong codes can lock the
  Certum account.
- The secrets live in the GitHub environment `release-signing`, which only `v*` tags may use, so
  pull requests, forks and other workflows cannot read them. Only the login step gets them in
  its environment; the step before learns only whether they are set. The workflow never prints them
  and masks each generated code. Whoever has the TOTP secret and the e-mail can sign as the
  certificate owner until a new QR code is issued in SimplySign; treat it like the private key.

Setting it up, once:

1. In the Certum SimplySign web portal (or the SimplySign app), use "Regain access" to show a
   new QR code for the SimplySign mobile app. Read the QR code's text (it starts with
   `otpauth://totp/`, e.g. with a phone's QR scanner or `zbarimg` on a screenshot) and keep the
   whole line. Scan the same QR code with the SimplySign app again, so the phone keeps working
   (the old QR code stops working).
2. On GitHub, in the repository: Settings > Environments > New environment, name
   `release-signing`, Configure environment.
3. Deployment branches and tags: "Selected branches and tags" > Add deployment branch or tag
   rule > Ref type "Tag", name pattern `v*` > Add rule. Leave "Required reviewers" off, so a
   tag is signed and published without waiting.
4. Environment secrets > Add environment secret, twice:
   - `CERTUM_SIMPLYSIGN_USER`: the e-mail address of the SimplySign account (the "ID" of the
     SimplySign Desktop login).
   - `CERTUM_TOTP_URI`: the whole `otpauth://totp/...` line from step 1, preferred because
     it carries the TOTP parameters. Only the value after `secret=` (with or without the
     trailing `=`) also works; then Certum's parameters are assumed: HMAC-SHA256, 6 digits,
     30 s.
5. Optional: Environment variables > Add environment variable `CERTUM_CERT_THUMBPRINT` with the
   certificate's SHA-1 thumbprint (shown in the job log), if more than one certificate whose
   subject contains "Open Source Developer" is in the account.

The next release tag is then signed; check the job "Sign the Windows build" and Properties >
Digital Signatures of the downloaded `soulshale.exe`.

#### No signing after publishing

Signing happens only in the release workflow, before the release, SHA256SUMS, the provenance
attestations and the Sigstore signature are made; files of a published release are never
replaced. If the automatic signing cannot be used (secrets not set, SimplySign login changed),
fix it and release the next version signed.

## CI

`.github/workflows/ci.yml` runs on every push and pull request: format, clippy (`cargo xtask lints`), cargo-deny, the
binary size check (`cargo xtask size`, see "Binary size"), the
doc tests with the codegen, egg and golden checks, and the tests in four jobs, all in parallel
with Rust and toolchain caches written by `dev`. The tests are split by crate: the world
generation goldens (`-p soulshale-worldgen`), the game and world crates (`-p soulshale-game -p
soulshale-world`, the menu fuzz and chunk level tests), the test harness with the parity
scenarios (`-p soulshale-test`, built with the world crate at opt-level 1, in three parts by
`SOULSHALE_SCENARIO_SHARD=<k>/3`) and all
other crates (`--workspace` with those four excluded). A crate added to the workspace lands in
the last job by itself.

**A change to a workflow is finished only when the changed step has demonstrably done its job in
a GitHub run** (its asserting step passed, the tool it installs runs in the log): the quick check
and the train check run no workflow, so a branch that only changes ci.yml lands green unproven.
Guards against the mistakes that slip past both checks:

- Every job ends its installs with a `Tools present` step (`scripts/ci-tools.sh <tool>...`): a
  tool an install step did not really install fails there, by name, not steps later.
- `scripts/ci-lint.py` (quick check and the format job): actionlint over the workflows, `rustup
  toolchain install --component` without a toolchain name (rustup then ignores the component;
  use `rustup component add`) and keys Cargo ignores in a `Cargo.toml` (a dependency line a
  merge moved into a `[[bench]]` table).
- The train check (`scripts/train-check.sh`, run by `soulshale-check train`) checks what ci.yml
  checks, in four parallel lanes with target directories of their own: the tests, doc tests,
  benchmark smoke runs and the Vanilla light worlds; the quick check over the whole workspace
  with cargo-deny and the licences; the portability builds (`scripts/portability-check.sh`,
  shared with ci.yml); the binary size with the idle-CPU and join stall guards. A step added to
  ci.yml belongs there too. Should dev still turn red on GitHub, the test server's
  `soulshale-ci-watch` (every 10 minutes, `scripts/dev-ci-status.sh`) sends it to the signal
  inbox.
### Binary size

The `size` job of ci.yml (`cargo xtask size`) builds the server with the `release-fast` profile
for x86_64-unknown-linux-gnu with `release-allocator` and fails when its stripped size is more
than 5 % above its `[release-fast]` entry in `size-baseline.toml`. The release build (fat LTO,
one codegen unit) takes too long for every check run; the release-fast binary is larger than
the release binary (x86_64 glibc, 0.1.0-beta.11: 57.2 MB against 49.1 MB of `soulshale-gnu`),
but new code, data and dependencies grow both. The release workflow checks
the real release binaries against the `[release]` entries the same way, warning only
(`cargo xtask size --binary <file> --key <os-arch/file> --warn`). When the growth is intended,
`cargo xtask size --update` (for a release binary with `--binary` and `--key`) records the new
size; the changed baseline is part of the reviewed change, never edited by hand. Speed comes
first: the release profile stays at opt-level 3 with fat LTO, never opt-level `s`/`z`,
`panic = "abort"` or packed executables.

`.github/workflows/nightly.yml` records missing bulk goldens, makes the Vanilla reference worlds
(`scripts/reference-worlds.sh`, cached) and runs the ignored bulk tests (with Java 25 and a goldens
cache), a
release build and the fuzz targets (`scripts/fuzz.sh`, corpus cached between nights) once a
night.
