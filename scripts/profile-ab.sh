#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Usage: scripts/profile-ab.sh
#
# Live-server check that the mode cannot be changed any more: the server is built once with
# release-fast and run with a fresh world and a `soulshale.toml` that says `profile =
# "vanilla"` (the old way to choose a mode) plus `SOULSHALE_PROFILE=vanilla` in the
# environment. The check asserts that
#   1. the server logs that the profile of the file and of the environment is ignored and the
#      mode is "performance" hard-wired into the server,
#   2. the `profile` line has been removed from `soulshale.toml` (every other setting stays),
#   3. `/soulshale mode` answers that the mode is performance, hard-wired into the server,
#      and cannot be changed.
# The old live profile A/B (balanced vs performance) is gone with the mode choice itself: the
# mode of every real server is performance, hard-wired into the server. Default port 30963.
set -euo pipefail

port=${PROFILE_AB_PORT:-30963}
root=$(git rev-parse --show-toplevel)
cd "$root"
head_ref=$(git rev-parse HEAD)
# Absolute: the server and the bot run in $out/run and reopen the FIFOs there.
out=$root/target/profile-ab
rm -rf "$out"
mkdir -p "$out/server"

say() { printf '%s\n' "$*"; }

say "==> building $(git rev-parse --short HEAD)"
cargo build --locked --profile release-fast -p soulshale
cp target/release-fast/soulshale "$out/server/"

label=hardwired
dir=$out/$label/run
console=$dir/console.fifo
mkdir -p "$dir"
mkfifo "$console"

# The old way to choose a mode: both the file and the environment ask for vanilla.
cat >"$dir/soulshale.toml" <<'EOF'
# my comment
profile = "vanilla"
EOF

fail() {
  say "$*"
  say "--- run.log tail ---"
  tail -n 60 "$dir/run.log" 2>/dev/null || true
  exit 1
}

say "==> starting the server (port $port) with profile = \"vanilla\" in file and environment"
(
  cd "$dir"
  exec env \
    SOULSHALE_EULA=true \
    SOULSHALE_PROFILE=vanilla \
    SOULSHALE_SERVER_IP=127.0.0.1 \
    SOULSHALE_SERVER_PORT="$port" \
    SOULSHALE_ONLINE_MODE=false \
    SOULSHALE_LEVEL_SEED=-578941029922802438 \
    SOULSHALE_DIFFICULTY=peaceful \
    SOULSHALE_VIEW_DISTANCE=10 \
    SOULSHALE_SIMULATION_DISTANCE=10 \
    SOULSHALE_PAUSE_WHEN_EMPTY_SECONDS=0 \
    ../../server/soulshale <"$console" >run.log 2>&1
) &
server_pid=$!
exec 9>"$console"

ready=
for i in $(seq 1 120); do
  if grep -q "Done (" "$dir/run.log" 2>/dev/null; then ready=1; break; fi
  kill -0 "$server_pid" 2>/dev/null || fail "server died during startup"
  sleep 1
done
[ -n "$ready" ] || fail "server not ready (no \"Done (\") within 120 s"

# 1. The log says the profile of the file and of the environment is ignored.
grep -q 'profile = "vanilla" is ignored: the mode is "performance" hard-wired into the server' \
  "$dir/run.log" || fail "the log does not name the ignored profile of the file"
grep -q 'SOULSHALE_PROFILE=vanilla is ignored: the mode is "performance" hard-wired into the server' \
  "$dir/run.log" || fail "the log does not name the ignored SOULSHALE_PROFILE"

# 2. The profile line is removed from the file; the operator's own comment stays.
if grep -q '^profile = ' "$dir/soulshale.toml"; then
  fail "the profile line is still in soulshale.toml"
fi
grep -q '^# my comment' "$dir/soulshale.toml" || fail "the operator's comment was lost"

# 3. /soulshale mode answers that the mode cannot be changed.
echo "soulshale mode" >&9
answered=
for i in $(seq 1 30); do
  if grep -q 'hard-wired into the server, it cannot be changed' "$dir/run.log" 2>/dev/null; then
    answered=1; break
  fi
  kill -0 "$server_pid" 2>/dev/null || fail "server died before the mode answer"
  sleep 1
done
[ -n "$answered" ] || fail "no hard-wired answer of /soulshale mode within 30 s"

echo "quit" >&9 2>/dev/null || true
kill -9 "$server_pid" 2>/dev/null || true
wait "$server_pid" 2>/dev/null || true
exec 9>&-

say ""
say "OK: the mode is performance, hard-wired into the server; profile = \"vanilla\" in the file"
say "and SOULSHALE_PROFILE=vanilla are ignored and removed from the file."

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "## Mode hard-wired on a live server ($(git rev-parse --short "$head_ref"))"
    echo
    echo "The server started with \`profile = \"vanilla\"\` in \`soulshale.toml\` and"
    echo "\`SOULSHALE_PROFILE=vanilla\` in the environment. Both are ignored, the profile line"
    echo "is removed from the file, and \`/soulshale mode\` answers that the mode is performance,"
    echo "hard-wired into the server, and cannot be changed."
  } >>"$GITHUB_STEP_SUMMARY"
fi
