#!/usr/bin/env bash
# The continuous session replay on soulshale-test2 (#392). soulshale-replay-worker (timer every
# 20 minutes outside the nightly window) runs this file of the newest green dev commit in
# /opt/soulshale-work/src as user soulshale-work while it holds the server's lock:
# `replay-worker.sh <state dir> <minutes> <end>`.
# Replays the new recordings with replay-recordings.sh (marked first, then by activity score;
# segments from the checkpoints, MAX_TICKS each, resync after a divergence): new ones start for
# <minutes>, a started one may finish (a long one takes longer than the timer's interval), but
# at most up to <end> (seconds since the epoch: the nightly window, or two hours later); one
# stopped there counts as aborted and is given up after the second time. Each run's summary
# goes to <state dir>/state/runs/<time>.md (the newest 200 stay), the results per recording to
# <state dir>/state/results/ (`soulshale-replays`).
set -uo pipefail
usage="usage: replay-worker.sh <state dir> <minutes> <end>"
state=${1:?$usage}
minutes=${2:?$usage}
end=${3:?$usage}
export CHECK_SHA=${CHECK_SHA:-$(git --git-dir="$HOME/repo.git" rev-parse HEAD 2>/dev/null || git rev-parse HEAD)}
[[ $CHECK_SHA =~ ^[0-9a-f]{40}$ ]] || exit 1
export SOULSHALE_PARITY_PROFILE=release-fast
# One Vanilla recorder and one Soulshale run at a time: two of each with a session's large
# region (shrinking a divergence) went over the service's 5 GiB.
export REPLAY_JOBS=${REPLAY_JOBS:-1} SHRINK_ROUNDS=${SHRINK_ROUNDS:-6}
mkdir -p "$state/state/runs"
# /tmp is a tmpfs: the recorders' world copies there count against the service's 5 GiB and a
# killed run leaves them behind (#415, as in nightly.sh for #347). Temporary files go to disk.
export TMPDIR=$HOME/tmp-replay
rm -rf "$TMPDIR"
mkdir -p "$TMPDIR"
export JDK_JAVA_OPTIONS="-Djava.io.tmpdir=$TMPDIR"

rustup toolchain install --profile minimal > /dev/null 2>&1
cargo build --locked -q -p xtask \
    && cargo build --locked -q --profile release-fast -p soulshale-test --bin parity_fuzz \
    || { echo "build failed" >&2; exit 1; }

run=$state/state/runs/$(date -u +%Y%m%d-%H%M%S)
export REPLAY_RUN=${run##*/}
export REPLAY_EVIDENCE=$state/state/events/$REPLAY_RUN
mkdir -p "$state/state/events" || exit 1
mkdir "$REPLAY_EVIDENCE" || exit 1
echo "${CHECK_PLAN:-}" > "$REPLAY_EVIDENCE/plan" || exit 1
export REPLAY_CACHE=$state/vanilla
mkdir -p "$REPLAY_CACHE" || exit 1
find "$REPLAY_CACHE" -type f -mtime +7 -delete
# Retain at most 2 GiB between batches, newest hits first.
find "$REPLAY_CACHE" -type f -printf '%T@ %s %p\n' | sort -rn |
    awk '{total += $2} total > 2147483648 {print $3}' | xargs -r rm -f --
left=$(((end - $(date +%s)) / 60))
[ "$left" -gt 5 ] || exit 0
MAX_MINUTES=$minutes MAX_TICKS=${MAX_TICKS:-12000} \
    timeout --signal=INT --kill-after=60 "${left}m" \
    bash scripts/testserver/replay-recordings.sh "$state" "$run"
status=$?
if [ -f "$run/session-replay/summary.md" ]; then
    cp "$run/session-replay/summary.md" "$run.md"
else
    echo "replay ended with status $status, no summary" > "$run.md"
fi
if [ "$status" != 0 ] || [ ! -s "$run.md" ] || [ ! -f "$REPLAY_EVIDENCE/drained" ]; then
    echo "FINDING $REPLAY_RUN worker $CHECK_SHA exit=$status incomplete or outstanding recordings"
    [ -z "${CHECK_PLAN:-}" ] || status=1
elif [ -n "${CHECK_PLAN:-}" ]; then
    python3 scripts/testserver/evidence.py replays "$REPLAY_EVIDENCE" "$state" || exit 1
    printf '%s %s %s\n' "$CHECK_PLAN" "$CHECK_SHA" "$REPLAY_RUN" > "$REPLAY_EVIDENCE/complete" || exit 1
    echo "CHECKED $REPLAY_RUN"
fi
rm -rf "$run"
find "$state/state/events" -mindepth 1 -maxdepth 1 -type d -mtime +14 -exec rm -rf -- {} +
ls -1 "$state/state/runs"/*.md 2> /dev/null | sort | head -n -200 | xargs -r rm -f
exit "$status"
