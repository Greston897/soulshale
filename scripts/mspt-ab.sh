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
out=$root/target/mspt-ab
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
  cargo build --locked --profile release-fast -p soulshale -p loadbot
  mkdir -p "$out/$label"
  cp target/release-fast/soulshale target/release-fast/loadbot "$out/$label/"
}

# Runs the built server with a fresh world and keeps its profile report as <label>-report.txt.
run_profile() {
  local label=$1 dir=$out/$1/run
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
    exec env \
      SOULSHALE_EULA=true \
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
  say "==> $label: $(grep -m1 'ms per tick on average' "$out/$label-report.txt")"
}

# One markdown table of every profile row of both reports, keyed by name, base order.
compare() {
  awk '
    function name( i, s) { s = ""; for (i = 6; i <= NF; i++) s = s (i > 6 ? " " : "") $i; return s }
    /^[ ]*[0-9.]+ ms\/tick/ {
      if (FILENAME == ARGV[1]) { b[name()] = $1; order[++len] = name() }
      else { c[name()] = $1 }
    }
    END {
      print "| Row | base ms/tick | candidate ms/tick | delta |"
      print "|---|---:|---:|---:|"
      for (i = 1; i <= len; i++) {
        k = order[i]
        if (!(k in c)) { printf "| %s | %s | – | – |\n", k, b[k]; continue }
        d = b[k] > 0 ? sprintf("%+.1f %%", (c[k] - b[k]) / b[k] * 100) : "–"
        printf "| %s | %s | %s | %s |\n", k, b[k], c[k], d
      }
    }' "$1" "$2"
}

if [ "${MSPT_PHASE:-}" != "run" ]; then
  build candidate
  git checkout -q --detach "$base"
  build base
  restore
fi

if [ "${MSPT_PHASE:-}" != "build" ]; then
  run_profile base
  run_profile candidate

  base_line=$(grep -m1 'ms per tick on average' "$out/base-report.txt")
  cand_line=$(grep -m1 'ms per tick on average' "$out/candidate-report.txt")
  say ""
  say "base:      $base_line"
  say "candidate: $cand_line"

  table=$(compare "$out/base-report.txt" "$out/candidate-report.txt")
  say ""
  say "$table"

  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
      echo "## MSPT profile A/B ($(git rev-parse --short "$base") vs $(git rev-parse --short "$head_ref"))"
      echo
      echo "| | run |"
      echo "|---|---|"
      echo "| base | $base_line |"
      echo "| candidate | $cand_line |"
      echo
      echo "$table"
      echo
      echo "Full reports: \`base-report.txt\` and \`candidate-report.txt\` in the uploaded artifact."
    } >>"$GITHUB_STEP_SUMMARY"
  fi
fi
