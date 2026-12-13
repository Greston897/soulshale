#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# PlainBoard check commands of Soulshale (#546), run in the checkout to check:
#   soulshale-check quick   the quick check (scripts/quick-check.sh)
#   soulshale-check train   the train check (scripts/train-check.sh: everything ci.yml checks)
# Both run on the build worker soulshale-buildbox (#545) when it is reachable and has disk space,
# else here; a run that failed on the box because its disk ran full runs again here (buildbox-run).
# - quick: in one of the box's persistent warm slots (/cache/quick-slots), beside the box's run
#   slots and at a higher priority than member builds; here, in the local slots, when no quick
#   slot of the box got free within 150 s, so it never waits past PlainBoard's 10 minutes.
# - train: in its own lane on the box (no wait for a run slot) and one persistent folder there,
#   so only what changed rebuilds; train checks run one at a time. The tests run under
#   cargo-nextest (all test binaries in parallel), then the doc tests (#687).
# BUILDBOX=off runs everything here. Installed on the agents' machine from the repository:
# `install -m 755 scripts/soulshale-check.sh ~/.local/bin/soulshale-check` (a new file, so a
# running check keeps reading the old one).
# Here, the slots and the train's target directory live in ~/soulshale-build (CACHEDIR.TAG at its
# top): while a check runs, a process works in that folder, so PlainBoard's cleanup lists it as
# busy; idle it is a safe build folder to delete (#7485). Steps that fail because a folder they
# need was deleted under them run once more (scripts/infra-retry.sh) and are reported as
# infrastructure failures ("!! INFRASTRUCTURE FAILURE", exit 75), never as check failures.
set -uo pipefail
kind=${1:-}
top=$(git rev-parse --show-toplevel) || exit 97
cd "$top" || exit 97
repo=$(basename "$top")
case $top in /workspaces/*/*/*) member=$(echo "$top" | cut -d/ -f4) ;; *) member=plainboard ;; esac
cache=$HOME/.cache/soulshale
build=$HOME/soulshale-build

# Makes the build folder (again, after a cleanup) and keeps a process in it and in each folder
# given (the target directories this check builds in) while this check runs here: PlainBoard's
# cleanup counts a folder with a process working in it as busy, also each target directory
# (CACHEDIR.TAG) on its own, so one in the build folder alone did not keep them. The processes
# end at the latest 5 s after this script, however it ends.
local_build() {
    local dir
    mkdir -p "$build" "$@" || exit 75
    [ -f "$build/CACHEDIR.TAG" ] || printf '%s\n' 'Signature: 8a477f597d28d172789f06886806bc55' \
        '# Build folders of the Soulshale checks (soulshale-check); deleted, they are made again.' \
        >"$build/CACHEDIR.TAG"
    for dir in "$build" "$@"; do
        (cd "$dir" && exec -a soulshale-check-busy bash -c 'while kill -0 "$1" 2>/dev/null; do sleep 5; done' hold $$) \
            </dev/null >/dev/null 2>&1 &
    done
}
# One-time move of a folder of the old place (~/.cache/soulshale) when no check uses it: keeps
# the builds warm. $1: name; the rest: the old locks that must all be free.
move_old() {
    local name=$1 l fd fds=() free=1
    shift
    [ -d "$cache/$name" ] && [ ! -e "$build/$name" ] || return 0
    for l in "$@"; do
        [ -e "$l" ] || continue
        exec {fd}>"$l" || { free=0; break; }
        fds+=("$fd")
        flock -n "$fd" || { free=0; break; }
    done
    if [ $free = 1 ] && mv "$cache/$name" "$build/$name"; then
        if [ -d "$build/$name/repo.git" ]; then
            git -C "$build/$name/repo.git" worktree repair "$build/$name"/slot[0-9]* >/dev/null 2>&1
        fi
        echo "(moved $cache/$name to $build/$name)"
    fi
    for fd in "${fds[@]}"; do exec {fd}>&-; done
}

# Runs "$@" on the box (with the given extra environment for buildbox-run); returns 255 when
# the box could not take it, so that the caller runs it here.
on_box() {
    command -v buildbox-run >/dev/null 2>&1 || return 255
    [ "${BUILDBOX:-auto}" = off ] && return 255
    env "$@"
}

train='[ -f Cargo.toml ] || exit 0
# The train check of the checkout (everything ci.yml checks, in parallel lanes); the steps below
# only for a checkout from before it.
[ -f scripts/train-check.sh ] && exec bash scripts/train-check.sh
[ -f scripts/mem-guard.sh ] && . scripts/mem-guard.sh
t0=$SECONDS
cargo xtask clean-stale --auto || true
t1=$SECONDS
# The flags of the test jobs in ci.yml (--all-features): a test failing only with a feature fails here.
opt=(--workspace --all-features --config profile.dev.opt-level=1 --no-fail-fast)
if cargo nextest --version > /dev/null 2>&1 && [ -f .config/nextest.toml ]; then
    # The same test targets as cargo test, all binaries at once (cargo test runs them one by one).
    cargo nextest run "${opt[@]}" --profile ci --no-tests=warn
    status=$?
    t2=$SECONDS
    cargo test "${opt[@]}" --doc || status=1
else
    cargo test "${opt[@]}"
    status=$?
    t2=$SECONDS
fi
t3=$SECONDS
# The micro benchmarks run every routine once (smoke run), as in ci.yml: a bench that panics
# keeps dev red on GitHub while every test passes here.
cargo test "${opt[@]}" --benches || status=1
echo "train: clean-stale $((t1 - t0)) s, build + tests $((t2 - t1)) s, doc tests $((t3 - t2)) s, bench smoke $((SECONDS - t3)) s" >&2
exit $status'
# Runs the train through scripts/infra-retry.sh where the checkout has it (#7485).
# shellcheck disable=SC2016
retry='if [ -f scripts/infra-retry.sh ]; then exec bash scripts/infra-retry.sh bash -c "$1"; fi
exec bash -c "$1"'

# Waits up to $1 seconds for the box to answer again (not between 21:00 and 10:00 Berlin time,
# when it is shut down); fails when it does not.
box_back() {
    local end=$((SECONDS + $1)) hour
    hour=$(TZ=Europe/Berlin date +%-H)
    [ "$hour" -ge 10 ] && [ "$hour" -lt 21 ] || return 1
    while [ $SECONDS -lt $end ]; do
        timeout 20 ssh -o ConnectTimeout=10 "${BUILDBOX_HOST:-soulshale-buildbox}" true 2>/dev/null && return 0
        sleep 10
    done
    return 1
}

case $kind in
quick)
    # PlainBoard stops a quick check after 10 minutes without a word: the check time-boxes itself
    # 30 s before that (QUICK_CHECK_DEADLINE, the box wait included), then names the step it
    # stopped and ends as an infrastructure failure; every run lists the time of each step.
    t0=$(date +%s)
    deadline=$((t0 + ${QUICK_CHECK_BUDGET:-570}))
    # Own lane on the box (#567): no wait behind member builds or the train in the run slots,
    # only for one of the 2 warm quick-check slots, which run at a higher priority than member
    # builds (nice 4 against their 10) but below the train check (nice 0), which every branch of
    # the train waits for (#946).
    on_box BUILDBOX_KEY="$member/quick-$repo" BUILDBOX_NOSLOT=1 BUILDBOX_IF_FREE=150 \
        BUILDBOX_IF_FREE_LOCKS='/cache/quick-slots/slot*.lock' buildbox-run --remote \
        nice -n 4 env QUICK_CHECK_SLOTS=/cache/quick-slots QUICK_CHECK_SLOT_COUNT=2 \
        QUICK_CHECK_T0="$t0" QUICK_CHECK_DEADLINE="$deadline" bash scripts/quick-check.sh
    status=$?
    [ $status = 255 ] || exit $status
    local_build
    move_old quick-slots "$cache"/quick-slots/*.lock
    QUICK_CHECK_SLOTS=$build/quick-slots CARGO_TARGET_DIR=$build/quick-target QUICK_CHECK_T0=$t0 \
        QUICK_CHECK_DEADLINE=$deadline bash scripts/quick-check.sh
    exit $?
    ;;
train)
    local_build "$build"/train-target{,-lint,-port,-size}
    # Train checks run one at a time; a lock file deleted and made anew while it was waited for
    # is taken again.
    while :; do
        exec 8>"$build/train-$repo.lock" || exit 75
        flock 8
        [ "$(stat -L -c %d:%i /dev/fd/8)" = "$(stat -c %d:%i "$build/train-$repo.lock" 2>/dev/null)" ] && break
    done
    # Own lane on the box: no wait behind member builds in the run slots, at their higher
    # priority (members run at nice 10); train checks still run one at a time (the lock above).
    start=$SECONDS
    on_box BUILDBOX_KEY="plainboard/train-$repo" BUILDBOX_NOSLOT=1 buildbox-run --remote bash -c "$retry" retry "$train"
    status=$?
    # The box went away during the run (its container restarted, #946): run it there again once
    # it answers, instead of here with a cold target directory and the container's little free
    # memory (25 min instead of 5). Not in the box's evening shutdown, when it stays away.
    if [ $status = 255 ] && [ $((SECONDS - start)) -ge 30 ] && box_back 300; then
        echo "soulshale-check: the build box dropped the train check, running it there again" >&2
        on_box BUILDBOX_KEY="plainboard/train-$repo" BUILDBOX_NOSLOT=1 buildbox-run --remote bash -c "$retry" retry "$train"
        status=$?
    fi
    [ $status = 255 ] || exit $status
    move_old train-target "$cache/train-$repo.lock"
    CARGO_TARGET_DIR=$build/train-target bash -c "$retry" retry "$train"
    exit $?
    ;;
*)
    sed -n '2,18s/^# \{0,1\}//p' "$0" >&2
    exit 2
    ;;
esac
