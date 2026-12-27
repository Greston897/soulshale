#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Usage: scripts/mspt-ab.sh <base-ref> [<seconds> [<bots>]]
#
# Live-server MSPT A/B of this checkout against a base revision on one machine: both servers
# are built with release-fast and run one after the other, each with a fresh world under the
# standard benchmark conditions (seed -578941029922802438, peaceful, view and simulation
# distance 10, offline, never paused) and <bots> tools/loadbot players (--movement mix, two
# joining per second). `soulshale profile <seconds>` reports the average tick time and its
# phase breakdown; both reports and a per-row difference go to stdout and, when set, to
# $GITHUB_STEP_SUMMARY. Absolute numbers depend on the machine; the difference between the
# two sides is what they mean. The script checks out the base revision and returns to the
# current one; run it from a clean tree. Default: 30 s (600 ticks), 4 bots. MSPT_AB_PROFILE
# picks the profile both sides run in (default balanced).
set -euo pipefail

base=${1:?usage: scripts/mspt-ab.sh <base-ref> [<seconds> [<bots>]]}
seconds=${2:-30}
bots=${3:-4}
port=${MSPT_AB_PORT:-30961}
root=$(git rev-parse --show-toplevel)
cd "$root"
head_ref=$(git rev-parse HEAD)
# Absolute: the server and the bot run in $out/<label>/run and reopen the FIFOs there.
out=${MSPT_AB_OUT:-$root/target/mspt-ab}
# The build the servers are made with: release-fast (the default, what the benchmark has always
# measured) or the production build (MSPT_AB_BUILD_PROFILE=release with MSPT_AB_FEATURES=
# release-allocator: fat LTO, one codegen unit, jemalloc, as the Dockerfile builds it).
build_profile=${MSPT_AB_BUILD_PROFILE:-release-fast}
build_features=${MSPT_AB_FEATURES:-}
# `run` reuses the built binaries and the reports of a previous `build` phase in $out.
if [ "${MSPT_PHASE:-}" != "run" ]; then rm -rf "$out"; fi
mkdir -p "$out"

restore() { git checkout -q --detach "$head_ref" 2>/dev/null || true; }
trap restore EXIT

say() { printf '%s\n' "$*"; }

# Builds the checked-out revision and keeps the binaries as <label>.
build() {
  local label=$1
  say "==> building $label ($(git rev-parse --short HEAD))"
  local features=()
  [ -n "$build_features" ] && features=(--features "$build_features")
  say "==> build profile $build_profile, features '${build_features:-none}'"
  cargo build --locked --profile "$build_profile" -p soulshale "${features[@]}"
  cargo build --locked --profile "$build_profile" -p loadbot
  mkdir -p "$out/$label"
  cp "target/$build_profile/soulshale" "target/$build_profile/loadbot" "$out/$label/"
}

# How fast this machine is right now: the time of a fixed 64 MiB hash, in ms. The runner's
# speed drifts between jobs (the same code measured 0.85 ms in one job and 1.35 ms in another),
# so each run logs it before and after: a run whose calibration moved is a noisy one.
calibrate() {
  local t0 t1
  t0=$(date +%s%N)
  head -c 67108864 /dev/zero | sha256sum >/dev/null
  t1=$(date +%s%N)
  echo $(((t1 - t0) / 1000000))
}

# Runs the built server with a fresh world and keeps its profile report as <label>-report.txt.
run_profile() {
  local label=$1 dir=$out/$1/run
  # Settings per side, as KEY=VALUE words (the server reads SOULSHALE_<KEY> from the environment):
  # the same build can be measured with two sets of values.
  local extra=""
  case "$label" in
    base-*) extra=${MSPT_AB_BASE_ENV:-} ;;
    candidate-*) extra=${MSPT_AB_CANDIDATE_ENV:-} ;;
  esac
  [ -z "$extra" ] || say "==> $label: settings $extra"
  local cal_before cal_after
  cal_before=$(calibrate)
  say "==> $label: calibration $cal_before ms before, load $(cut -d' ' -f1-3 /proc/loadavg), $(nproc) cores"
  local console=$dir/console.fifo bot=$dir/bot.fifo
  mkdir -p "$dir"
  mkfifo "$console" "$bot"

  fail() {
    say "$*"
    say "--- $label run.log tail ---"
    tail -n 40 "$dir/run.log" 2>/dev/null || true
    say "--- $label bot.log tail ---"
    tail -n 20 "$dir/bot.log" 2>/dev/null || true
    exit 1
  }

  say "==> profiling $label (port $port, $bots bots, $seconds s)"
  (
    cd "$dir"
    # $extra is deliberately unquoted: KEY=VALUE words.
    exec env $extra \
      SOULSHALE_EULA=true \
      SOULSHALE_SPANS="${SOULSHALE_SPANS_RUN:-0}" \
      SOULSHALE_PROFILE="${MSPT_AB_PROFILE:-balanced}" \
      SOULSHALE_SERVER_IP=127.0.0.1 \
      SOULSHALE_SERVER_PORT="$port" \
      SOULSHALE_ONLINE_MODE=false \
      SOULSHALE_LEVEL_SEED=-578941029922802438 \
      SOULSHALE_DIFFICULTY=peaceful \
      SOULSHALE_VIEW_DISTANCE=10 \
      SOULSHALE_SIMULATION_DISTANCE=10 \
      SOULSHALE_PAUSE_WHEN_EMPTY_SECONDS=0 \
      ../soulshale <"$console" >run.log 2>&1
  ) &
  local server_pid=$!
  exec 9>"$console"

  # Wait until the world is up ("Done (") before any player joins: loadbot starts
  # each bot exactly once, so a login during startup is lost for good.
  local ready=
  for i in $(seq 1 120); do
    if grep -q "Done (" "$dir/run.log" 2>/dev/null; then ready=1; break; fi
    kill -0 "$server_pid" 2>/dev/null || fail "server died during startup"
    sleep 1
  done
  [ -n "$ready" ] || fail "server not ready (no \"Done (\") within 120 s"

  (
    cd "$dir"
    exec ../loadbot --host 127.0.0.1 --port "$port" --join-rate 2 \
      --movement mix --view-distance 10 <"$bot" >bot.log 2>&1
  ) &
  local bot_pid=$!
  exec 8>"$bot"
  echo "target $bots" >&8

  # Every bot logged in, then the world around them settles before the window.
  local i n=0
  for i in $(seq 1 180); do
    n=$(grep -c "logged in with entity id" "$dir/run.log" 2>/dev/null || true)
    [ "${n:-0}" -ge "$bots" ] && break
    kill -0 "$server_pid" 2>/dev/null || fail "server died before the bots joined"
    sleep 1
  done
  [ "${n:-0}" -ge "$bots" ] || fail "only ${n:-0}/$bots bots logged in within 180 s"
  echo "gamerule player_movement_check false" >&9
  sleep 15

  echo "soulshale profile $seconds" >&9
  local report=
  for i in $(seq 1 $((seconds + 90))); do
    report=$(find "$dir" -name 'profile-*.txt' -print -quit 2>/dev/null || true)
    [ -n "$report" ] && break
    kill -0 "$server_pid" 2>/dev/null || fail "server died during the profile"
    sleep 1
  done
  [ -n "$report" ] || fail "no profile report appeared within $((seconds + 90)) s"

  echo "quit" >&8 2>/dev/null || true
  # The report is complete; take it first and then kill outright. SIGTERM starts a
  # graceful shutdown that can wait on connected bots, and `wait` then never returns.
  cp "$report" "$out/$label-report.txt"
  kill -9 "$bot_pid" "$server_pid" 2>/dev/null || true
  wait "$bot_pid" "$server_pid" 2>/dev/null || true
  exec 8>&- 9>&-
  cal_after=$(calibrate)
  # The machine's speed around the run (scripts/mspt-summary.py normalises the totals by it).
  echo "$cal_before $cal_after" >"$out/$label-machine.txt"
  say "==> $label: $(grep -m1 'ms per tick on average' "$out/$label-report.txt"), calibration $cal_after ms after"
}

if [ "${MSPT_PHASE:-}" != "run" ]; then
  build candidate
  git checkout -q --detach "$base"
  build base
  restore
fi

if [ "${MSPT_PHASE:-}" != "build" ]; then
  # Interleaved rounds: the order alternates (base, candidate, then candidate, base, ...), so
  # the drift of the machine over the run lands on both sides alike. One run per side is
  # noise (drift, the bots' random moves, a fresh world each time): scripts/mspt-summary.py
  # reports the median over the rounds and calls a row a change only when every round agrees.
  say "cpu: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ *//'), $(nproc) cores"
  rounds=${MSPT_AB_ROUNDS:-5}
  for ((r = 1; r <= rounds; r++)); do
    if ((r % 2 == 1)); then order="base candidate"; else order="candidate base"; fi
    for side in $order; do
      # Each run finds its binaries next to its own directory: hard links to the build.
      mkdir -p "$out/$side-r$r"
      cp -lf "$out/$side/soulshale" "$out/$side/loadbot" "$out/$side-r$r/"
      run_profile "$side-r$r"
    done
  done

  table=$(python3 scripts/mspt-summary.py "$out" "$rounds")
  say ""
  say "$table"

  # With MSPT_AB_SPANS=1: one more run of the candidate with the span profiler, after the
  # comparison (its spans cost time of their own, so its numbers stay out of the table): the
  # table of file, line and function, most self time first.
  if [ -n "${MSPT_AB_SPANS:-}" ]; then
    mkdir -p "$out/spans-r0"
    cp -lf "$out/candidate/soulshale" "$out/candidate/loadbot" "$out/spans-r0/"
    SOULSHALE_SPANS_RUN=1 run_profile spans-r0
    say "span profile: $out/spans-r0-report.txt"
  fi

  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
      echo "## MSPT profile A/B ($(git rev-parse --short "$base") vs $(git rev-parse --short "$head_ref"), $rounds interleaved rounds)"
      echo
      echo "$table"
      echo
      echo "Full reports: \`base-r<k>-report.txt\` and \`candidate-r<k>-report.txt\` in the uploaded artifact."
    } >>"$GITHUB_STEP_SUMMARY"
  fi
fi
