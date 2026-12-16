#!/usr/bin/env bash
# Nightly heavy tests on soulshale-test2 (#179). soulshale-nightly (timer, 00:30 Europe/Berlin)
# runs this file of the newest green dev commit in /opt/soulshale-work/src as user
# soulshale-work while it holds the server's lock: `nightly.sh <out dir> <commit>`.
# Every step gets a time limit; its output goes to <out dir>/<name>.log and one line per step
# to <out dir>/summary.md. All steps together must end before 05:20 Europe/Berlin, when the
# replay worker takes the machine again; the steps run one after another, each with the
# memory of the service (soulshale-nightly.service). Add new heavy nightly tests (soak, ...) as
# steps here and keep the sum of their time limits inside the window.
set -uo pipefail
out=${1:?usage: nightly.sh <out dir> <commit>}
commit=${2:-unknown}
failed=0
export CHECK_SHA=$commit
unset SWEEP_REFERENCES
layer_ref=${CHECK_LAYER:-main}
[[ $layer_ref == main || $layer_ref =~ ^[0-9a-f]{40}$ ]] || exit 2
if [ -n "${CHECK_PLAN:-}" ]; then
    printf '%s\n' "$CHECK_PLAN" > "$out/plan" || exit 1
fi

{
    echo "Nightly heavy tests of dev ${commit:0:12}, started $(date -u '+%Y-%m-%d %H:%M UTC')"
    echo
    echo "| step | result | minutes |"
    echo "|---|---|---|"
} > "$out/summary.md"

# step <name> <time limit in minutes> <command...>
step() {
    local name=$1 limit=$2 started=$SECONDS status result
    local epoch=$(date +%s)
    shift 2
    timeout --signal=INT --kill-after=120 "${limit}m" "$@" > "$out/$name.log" 2>&1
    status=$?
    case $status in
        0) result=ok ;;
        124) result="time limit (${limit} min)" ;;
        *) result="FAILED ($status)" ;;
    esac
    if [ "$status" = 0 ] && [[ $name == parity-* ]] &&
        grep -qE '^## .* \(unregistered\)$|^Unregistered divergences: [1-9]' "target/$name/summary.md" 2>/dev/null; then
        echo "FINDING ${out##*/} $name $commit unregistered divergence"
    fi
    if ! python3 scripts/testserver/evidence.py event "$out" "$name" "$epoch" "$status" "$out/$name.log" "$@"; then
        status=1
        result="FAILED (missing evidence)"
    fi
    [ "$status" = 0 ] || failed=1
    echo "| $name | $result | $(((SECONDS - started) / 60)) |" >> "$out/summary.md"
    return "$status"
}

# Minutes left until 05:20 Europe/Berlin; a run started by hand at another time gets 290.
minutes_left() {
    local now end
    now=$(date +%s)
    end=$(TZ=Europe/Berlin date -d '05:20' +%s)
    if [ "$end" -le "$now" ] || [ $((end - now)) -gt 18000 ]; then
        end=$((started_at + 290 * 60))
    fi
    echo $(((end - now) / 60))
}
started_at=$(date +%s)

# /tmp on soulshale-test2 is a tmpfs: the recorders' world copies there take RAM next to the
# JVMs, and a killed run leaves them behind (#347). Temporary files go to the disk instead.
export TMPDIR=$HOME/tmp
rm -rf "$TMPDIR"
mkdir -p "$TMPDIR"
export JDK_JAVA_OPTIONS="-Djava.io.tmpdir=$TMPDIR"

rustup toolchain install --profile minimal > /dev/null 2>&1
step build 30 bash -c 'cargo build --locked -q -p xtask -p soulshale-test --bins -p soulshale -p loadbot &&
    cargo build --locked -q --profile release-fast -p soulshale-test --bin parity_soak --bin parity_fuzz --bin parity_farms &&
    cargo test --locked -q --release -p soulshale-worldgen --test vanilla_sweep --no-run &&
    cargo test --locked -q --release -p soulshale-light --test vanilla_light_sweep --no-run'

# Provenance (#534): clone detection of this repository and of the Open Bukkit Layer (main) against
# related projects and Mojang's decompiled server code (references cached in
# ~/.cache/soulshale/provenance/); a common token run without an accepted entry in the
# repository's provenance.toml fails the step and is listed in provenance*.md.
step provenance 20 python3 scripts/provenance.py clones --report "$out/provenance.md"
bukkit=$HOME/.cache/soulshale/provenance/openbukkit
step provenance-bukkit 20 bash -c "{ git -C '$bukkit' fetch -q --depth 1 origin '$layer_ref' &&
    git -C '$bukkit' reset -q --hard FETCH_HEAD; } 2> /dev/null ||
    { rm -rf '$bukkit' && git clone -q --depth 1 https://github.com/hthoene/open-bukkit-layer.git '$bukkit' &&
    git -C '$bukkit' fetch -q --depth 1 origin '$layer_ref' && git -C '$bukkit' reset -q --hard FETCH_HEAD; } &&
    git -C '$bukkit' rev-parse HEAD > '$out/bukkit.sha' &&
    python3 '$bukkit/scripts/provenance.py' clones --root '$bukkit' --report '$out/provenance-bukkit.md'"

# Bulk parity scenarios: records missing or stale bulk goldens and runs the ignored tests.
step golden-bulk 35 cargo xtask golden regen --bulk

# World generation against Vanilla (#223): new world seeds every night, every dimension and
# world type (origin area and a far area each).
step worldgen-sweep 30 cargo xtask worldgen sweep --seed "$(($(date -u +%s) / 86400))" --seeds 4
[ -f target/worldgen-sweep/summary.md ] && cp target/worldgen-sweep/summary.md "$out/worldgen-sweep.md"

# Complex real-world worlds (#244): the corpus of crates/soulshale-test/parity-worlds.toml
# (downloads and upgraded copies cached in ~/.cache/soulshale/parity-worlds/, Vanilla's runs in
# the bulk store), every world tick by tick against Vanilla. Results next to the sweep's.
# A recorder change re-records every world in Vanilla: about 72 minutes of recordings and runs
# on 2 JVMs (13.12: 54 minutes of recordings and 13 of Soulshale runs for 85 of the 93 worlds),
# so the scenarios get 50 minutes; the rest is preparation. On other nights the recordings come
# from the bulk store and the step takes about 8 minutes.
step parity-worlds 65 cargo xtask parity worlds --jobs 2 --heap 2G --minutes 50
[ -f target/parity-worlds/summary.md ] && cp target/parity-worlds/summary.md "$out/parity-worlds.md"
[ -d target/parity-worlds ] && cp -r target/parity-worlds "$out/parity-worlds"

# Farm-rate and dupe check of the balanced profile (#799): the farm and sorter
# worlds of the corpus in balanced and in balanced under a forced overload; items per kind after the
# last tick within 3 % of Vanilla's (recorded once into the bulk store), else the step fails.
step parity-farms 40 cargo xtask parity farms --jobs 2 --heap 2G
[ -f target/parity-farms/summary.md ] && cp target/parity-farms/summary.md "$out/parity-farms.md"

# Light against Vanilla (#237): after generation and after scripted block changes, other new
# world seeds every night, every dimension and world type.
step light-sweep 20 cargo xtask light sweep --seed "$(($(date -u +%s) / 86400 + 500000))" --seeds 4
[ -f target/light-sweep/summary.md ] && cp target/light-sweep/summary.md "$out/light-sweep.md"

# World round trips (#476): a test world through Vanilla, Paper and Spigot and Soulshale (Anvil
# and own format with export), NBT compared against each server's own reload; new differences
# fail the step. Jars cached in ~/.cache/soulshale/roundtrip/; two legs at a time.
step roundtrip 30 cargo xtask roundtrip --jobs 2
[ -f target/roundtrip/summary.md ] && cp target/roundtrip/summary.md "$out/roundtrip.md"

# What server owners do to their folder (#713): files deleted, damaged or read-only, kill -9,
# two servers, switched settings, worlds copied from and to Vanilla and Paper; new findings
# (not in xtask/robustness/known.txt) fail the step. Two scenarios at a time.
step robustness 30 cargo xtask robustness --jobs 2
[ -f target/robustness/summary.md ] && cp target/robustness/summary.md "$out/robustness.md"

# Session recordings across dimensions: a synthetic session Overworld -> Nether -> Overworld
# (then the console sends the player into the End) and one that starts in the End, recorded by
# the test and replayed against Vanilla; any divergence or stray replay fails the step.
step session-dimensions 15 bash -c 'rm -rf target/session-dimensions &&
    SOULSHALE_SESSION_RECORDINGS=$PWD/target/session-dimensions cargo test --locked -q \
        -p soulshale-test --test session_dimensions &&
    cargo xtask parity replay target/session-dimensions/session_nether \
        target/session-dimensions/session_end --out target/session-dimensions/replay'

# Session replays (#152, #257) are no nightly step: the replay worker (#392,
# replay-worker.sh) replays the recordings outside the nightly window. As a step one long
# recording overran its 50 minutes, was killed and left no time for the steps below (#415).

# Coverage of Vanilla's code by the parity scenarios (#257, #267): every scenario on the pinned
# jar under JaCoCo, two 2 GiB recorders (the host has 6 GiB). Each night's gameplay and
# per-system figures go to coverage-history.jsonl next to the nightly runs; coverage-trend.md
# there is the readable trend (`cargo xtask parity coverage --trend <history>` prints it too).
history=$(dirname "$out")/coverage-history.jsonl
rm -f target/parity-coverage/summary.md
step parity-coverage 50 cargo xtask parity coverage --jobs 2 --heap 2g --history "$history"
[ -f target/parity-coverage/summary.md ] && cp target/parity-coverage/summary.md "$out/parity-coverage.md"
[ -f "$history" ] && cargo xtask parity coverage --trend "$history" > "$(dirname "$out")/coverage-trend.md" 2>/dev/null

# Stream identity on the real server (#284): 64 players, every connection's packets with the
# tick phases on threads must equal those with one thread; a run with stale blocks must differ.
step stream-identity 20 cargo test --locked -q --profile release-fast -p soulshale-test \
    --test stream_identity -- --ignored --exact stream_identity_64_players --nocapture

# Weak hardware (#270): 20 minutes of a mixed survival load (explorers, builders, mob and
# redstone farms) on one core with 1 GiB; MSPT, TPS, RSS and chunk delivery in result.json.
step weak-hardware 35 cargo xtask loadtest weak --minutes 20
weak=$(ls -d target/loadtest-weak/2* 2> /dev/null | tail -n 1)
[ -n "$weak" ] && cp "$weak/result.json" "$out/weak-hardware.json"

# The 128 MiB gate (#1069): three players on the smallest machines (one core, 128 MiB) have to
# get the overworld's view distance under memory pressure up to 4; below, the step fails.
step weak-128mib 15 cargo xtask loadtest weak --small --memory-mib 128 --minutes 10 \
    --expect-view-distance 4
weak=$(ls -d target/loadtest-weak/2* 2> /dev/null | tail -n 1)
[ -n "$weak" ] && cp "$weak/result.json" "$out/weak-128mib.json"

# Paper and Spigot plugins under load: WorldEdit, LuckPerms, EssentialsX and PlotSquared (jars
# pinned by the layer) with 100 walking, chatting load bots, first on Paper and then on this build
# with the Open Bukkit Layer of its main branch (the layer's scripts/load-bench.sh, cloned and
# built in ~/.cache/soulshale/openbukkit-load, downloads cached in ~/.cache/openbukkit): tick
# times, CPU, RSS and single API calls of both. A side that does not start, a plugin that is not
# enabled or bots that do not join fail the step, and so does a Block.setType with physics that
# costs more than 2.5 times Paper's (one upcall per event and priority made it 7 times, one upcall
# per event 3.2-3.6 times; with the neighbour events of one change in one call it is about 1.5
# times on a quiet machine).
layer=$HOME/.cache/soulshale/openbukkit-load
rm -f "$layer/build/load-bench/report.md"
step plugin-load 40 bash -c "{ git -C '$layer' fetch -q --depth 1 origin '$layer_ref' &&
    git -C '$layer' reset -q --hard FETCH_HEAD; } 2> /dev/null ||
    { rm -rf '$layer' && git clone -q --depth 1 https://github.com/hthoene/open-bukkit-layer.git '$layer' &&
    git -C '$layer' fetch -q --depth 1 origin '$layer_ref' && git -C '$layer' reset -q --hard FETCH_HEAD; } &&
    git -C '$layer' rev-parse HEAD > '$out/layer.sha' &&
    cargo build --locked -q --profile release-fast -p soulshale -p loadbot --bin soulshale --bin loadbot &&
    EULA=true SOULSHALE_BIN='$PWD/target/release-fast/soulshale' LOADBOT_BIN='$PWD/target/release-fast/loadbot' \
        '$layer/scripts/load-bench.sh' --port 30950 --gate 'Block.setType (physics on)=2.5'"
[ -f "$layer/build/load-bench/report.md" ] && cp "$layer/build/load-bench/report.md" "$out/plugin-load.md"

# Generated parity scenarios: every block, item and mob in a few situations
# (soulshale_test::generate), a fourteenth of them each night, compared without shrinking.
# The parity fuzz steps report divergences in the summary (--report-divergences); a recorder
# JVM that does not start or dies, or a run that compares nothing, fails them (#1036).
shard=$(($(date -u +%s) / 86400 % 14))
step parity-generated 30 cargo xtask parity fuzz --generate blocks --generate items \
    --generate mobs --shard "$shard/14" --shrink-rounds 0 --jobs 2 --out target/parity-generated \
    --report-divergences
mkdir -p "$out/parity-generated"
cp target/parity-generated/summary.md "$out/parity-generated/" 2> /dev/null

# Generated game-system scenarios: every recipe, menu and click class, loot table,
# advancement, scoreboard criterion, display slot, team option and game rule (from the Vanilla
# data pack and registries), every game mode and hardcore doing every kind of player action,
# and every minecart, boat and rideable mob doing every kind of vehicle action, a fourteenth
# each night. Vanilla rejecting a generated scenario
# fails the step like a recorder that does not run: its generator is broken (#1036).
step parity-game-systems 30 cargo xtask parity fuzz --generate recipes --generate menus \
    --generate loot --generate advancements --generate scoreboard --generate gamemodes \
    --generate vehicles --shard "$shard/14" \
    --shrink-rounds 0 --jobs 2 --out target/parity-game-systems --report-divergences
mkdir -p "$out/parity-game-systems"
cp target/parity-game-systems/summary.md "$out/parity-game-systems/" 2> /dev/null

# Recording determinism: the same night's vehicle scenarios recorded on one recorder JVM and
# on three at once must give the same Vanilla traces; a recording that depends on the host's
# load or on the other recorders makes every parity result flaky (exit 1 lists them).
step parity-determinism 15 cargo xtask parity fuzz --generate vehicles --shard "$shard/14" \
    --determinism 3 --heap 1g --out target/parity-determinism
mkdir -p "$out/parity-determinism"
cp target/parity-determinism/summary.md "$out/parity-determinism/" 2> /dev/null

# Older clients against Vanilla: Mojang's client of every supported version plays a session
# under Xvfb against Mojang's server of that version and against Soulshale; a difference not
# listed in crates/soulshale-multiversion/client-differences.toml fails the step. It runs when
# the multi-version layer or the comparison changed since its last green run, or a week after
# it; a red run repeats every night until it is fixed or listed.
green_file=$HOME/.cache/soulshale/client-parity-green
last_green=
last_time=0
[ -f "$green_file" ] && read -r last_green last_time < "$green_file"
if [ -n "${CHECK_PLAN:-}" ] || [ -z "$last_green" ] || [ $(($(date +%s) - last_time)) -ge $((7 * 86400)) ] ||
    ! git --git-dir="$HOME/repo.git" diff --quiet "$last_green" "$commit" -- \
        crates/soulshale-multiversion crates/soulshale-datagen/src/multiversion.rs data/multiversion \
        xtask/src/clientparity.rs xtask/src/clientparity xtask/src/realclients.rs 2> /dev/null; then
    rm -rf target/client-parity
    if step client-parity 60 cargo xtask multiversion client-parity --jobs 1 --port 30700; then
        mkdir -p "$(dirname "$green_file")"
        echo "$commit $(date +%s)" > "$green_file"
    fi
    mkdir -p "$out/client-parity"
    cp target/client-parity/report.md target/client-parity/result.json "$out/client-parity/" 2> /dev/null
else
    echo "| client-parity | skipped (layer unchanged since green ${last_green:0:12}) | 0 |" >> "$out/summary.md"
fi

# Soak parity runs (#166): game days against Vanilla, per-tick checksums; Vanilla's run is
# recorded once per golden key, so only a new jar, harness or scenario costs its recording.
soak=$(($(minutes_left) / 2))
[ "$soak" -gt 45 ] && soak=45
if [ "$soak" -ge 5 ]; then
    step parity-soak $((soak + 10)) cargo xtask parity soak --minutes "$soak"
    [ -d target/parity-soak ] && cp -r target/parity-soak "$out/parity-soak"
else
    echo "| parity-soak | skipped (no time left) | 0 |" >> "$out/summary.md"
fi

# Fluid fuzzer (#372): random water and lava in real (Vanilla-prepared, cached in
# ~/.cache/soulshale/parity-fluids/) and synthetic terrain, all three profiles against Vanilla;
# a new seed range every night. Two recorder JVMs and four Soulshale runs at a time (#347).
fluids=$(($(minutes_left) / 3))
[ "$fluids" -gt 30 ] && fluids=30
if [ "$fluids" -ge 5 ]; then
    step parity-fluids $((fluids + 15)) cargo xtask parity fluids --seed "$(($(date -u +%s) / 86400 * 1000))" --minutes "$fluids" --jobs 2 --report-divergences
    mkdir -p "$out/parity-fluids"
    cp -r target/parity-fluids/summary.md target/parity-fluids/found "$out/parity-fluids/" 2> /dev/null
else
    echo "| parity-fluids | skipped (no time left) | 0 |" >> "$out/summary.md"
fi

# Random parity scenarios (#132): a new seed range every night, for the time that is left.
seed=$(($(date -u +%s) / 86400 * 1000))
fuzz=$(($(minutes_left) - 10))
if [ "$fuzz" -ge 5 ]; then
    if [ -f target/parity-coverage/coverage.json ]; then
        cp target/parity-coverage/coverage.json "$out/coverage.json" || failed=1
    fi
    step parity-fuzz $((fuzz + 8)) cargo xtask parity fuzz --seed "$seed" --minutes "$fuzz" --report-divergences
    [ -d target/parity-fuzz ] && cp -r target/parity-fuzz "$out/parity-fuzz"
else
    echo "| parity-fuzz | skipped (no time left) | 0 |" >> "$out/summary.md"
fi

# Reproduce an earlier seed group after allocating the full nightly fuzz budget.
if [ -n "${CHECK_SWEEP:-}" ]; then
    if grep -Fq -- "--seed $CHECK_SWEEP\`)" "$out/worldgen-sweep.md"; then
        cp "$out/worldgen-sweep.md" "$out/original-sweep.md" || failed=1
    else
        step original-sweep 30 cargo xtask worldgen sweep --seed "$CHECK_SWEEP" --seeds 4
        cp target/worldgen-sweep/summary.md "$out/original-sweep.md" || failed=1
    fi
fi
for report in provenance provenance-bukkit; do
    if [ "$(wc -l < "$out/$report.md" 2> /dev/null || echo 0)" -gt 2 ]; then
        { echo; echo "## $report: new common runs"; cat "$out/$report.md"; } >> "$out/summary.md"
    fi
done
if [ -f "$out/worldgen-sweep.md" ]; then
    { echo; echo "## worldgen sweep"; sed '1d' "$out/worldgen-sweep.md"; } >> "$out/summary.md"
fi
if [ -f "$out/light-sweep.md" ]; then
    { echo; echo "## light sweep"; sed '1d' "$out/light-sweep.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-worlds.md" ]; then
    { echo; echo "## parity worlds"; sed '1d' "$out/parity-worlds.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-farms.md" ]; then
    { echo; echo "## parity farms"; cat "$out/parity-farms.md"; } >> "$out/summary.md"
fi
if [ -f "$out/roundtrip.md" ]; then
    { echo; echo "## world round trips"; sed '1d' "$out/roundtrip.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-coverage.md" ]; then
    { echo; echo "## parity coverage"; sed -n '/^## Per system/,/^## The/p' "$out/parity-coverage.md" | sed '1d;$d'; } >> "$out/summary.md"
fi
if [ -f "$out/plugin-load.md" ]; then
    { echo; cat "$out/plugin-load.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-generated/summary.md" ]; then
    { echo; echo "## parity generated (shard $shard/14)"; sed '1d' "$out/parity-generated/summary.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-game-systems/summary.md" ]; then
    { echo; echo "## parity game systems (shard $shard/14)"; sed '1d' "$out/parity-game-systems/summary.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-soak/summary.md" ]; then
    { echo; echo "## parity soak"; cat "$out/parity-soak/summary.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-fluids/summary.md" ]; then
    { echo; echo "## parity fluids"; sed '1d' "$out/parity-fluids/summary.md"; } >> "$out/summary.md"
fi
if [ -f "$out/parity-fuzz/summary.md" ]; then
    { echo; echo "## parity fuzz (seeds from $seed)"; cat "$out/parity-fuzz/summary.md"; } >> "$out/summary.md"
fi
echo >> "$out/summary.md"
echo "Finished $(date -u '+%Y-%m-%d %H:%M UTC')" >> "$out/summary.md"
if [ "$failed" = 0 ] && [ -n "${CHECK_PLAN:-}" ]; then
    python3 scripts/testserver/evidence.py finish "$out" || exit 1
fi
exit "$failed"
