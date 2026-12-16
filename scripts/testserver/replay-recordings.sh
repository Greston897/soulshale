#!/usr/bin/env bash
# Replays the session recordings of the Soulshale test servers on soulshale-test (#152: 30001,
# #375: the public server 30100) that no earlier run replayed, against Vanilla (step
# session-replay of nightly.sh, #257, and the continuous replay worker, #392).
# Usage: replay-recordings.sh <state dir> <out dir>
# Takes them from the ssh host soulshale-recordings (read-only, one folder per server port, in
# it one folder per world of a server whose worlds record separately;
# scripts/testserver/provision-test2.sh) one at a time, picked by meta.json (#374): first every
# session marked with `/soulshale session mark` (oldest first), then the others by activity
# score, highest first; a finished session below MIN_ACTIVITY is skipped (near idle; the disk
# guard prunes it after a day), one without a score (recorded before #374) counts as 0 but is
# not skipped. Copies one into <state dir>/new/<port>[-<world>]-<name> (a session that is still
# running waits for the next run), runs `cargo xtask parity replay --segments` on it: a recording with
# checkpoints replays as segments, each from one checkpoint to the next (#392), MAX_TICKS ticks
# each (of a marked one at least to its last mark), with up to RESYNCS resyncs per segment
# after a divergence, at most SHRINK_ROUNDS rounds to shrink a divergence and REPLAY_JOBS
# Vanilla recorders. Its summary goes to <out dir>/session-replay/<port>-<name>.md; its
# results, cost and, with a divergence, the kept copy with the repros to <state dir>/state and
# <state dir>/kept (scripts/testserver/replay-results.py). Then <port>/<name> goes to
# <state dir>/replayed and the copy is deleted. A replay keeps its progress in
# <state dir>/partial/<port>[-<world>]-<name>/ (the results of its scenarios so far and
# Vanilla's traces): one stopped at the run's time limit continues there in the next run, before
# the other recordings, so a session longer than one run's time is replayed over several runs.
# A recording whose replay was aborted twice without getting further (killed, out of memory)
# is given up as such. No new recording starts after MAX_MINUTES
# (default 35) or MAX_RECORDINGS (default 60), so a run ends within its time limit and the rest
# follows the next run (#347). Then, in the time left, kept recordings whose result names an
# unregistered divergence and predates the build or the registry's last change, then those whose result is
# older than RECHECK_HOURS (default 48), are replayed again from their kept copy, so their
# results are the current build's. <out dir>/session-replay/summary.md lists them all.
set -uo pipefail
state=${1:?usage: replay-recordings.sh <state dir> <out dir>}
out=${2:?usage: replay-recordings.sh <state dir> <out dir>}
max_recordings=${MAX_RECORDINGS:-60}
max_minutes=${MAX_MINUTES:-35}
max_ticks=${MAX_TICKS:-6000}
min_activity=${MIN_ACTIVITY:-20}
resyncs=${RESYNCS:-2}
shrink_rounds=${SHRINK_ROUNDS:-12}
jobs=${REPLAY_JOBS:-2}
recheck_hours=${RECHECK_HOURS:-48}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$state" "$state/state/results" "$state/kept"
export CHECK_SHA=${CHECK_SHA:-$(git rev-parse HEAD)}
events=${REPLAY_EVIDENCE:-$out}
mkdir -p "$events" || exit 1
touch "$state/replayed" "$state/state/attempts"
# Entries of the time when only 30001 was recorded have no port.
sed -i -E 's|^([0-9]{4}-)|30001/\1|' "$state/replayed"
rm -rf "${state:?}/new" "$out/session-replay"
mkdir -p "$state/new" "$out/session-replay"
summary=$out/session-replay/summary.md
rm -f "$summary.parts" "$summary.verdicts"

list() { # <path>: the names in it
    rsync --list-only "soulshale-recordings:./${1:-}" | awk '{print $NF}'
}
ports=$(list | grep -E '^30[0-9]{3}$' | sort) \
    || { echo "cannot list the recordings of soulshale-test" >&2; exit 1; }
session_name='^[0-9]{4}-[0-9]{2}-[0-9]{2}_[0-9]{2}-[0-9]{2}-[0-9]{2}$'
# <port>/<start>, and <port>/<world>/<start> of a server whose worlds record into folders of their
# own (the public server's personal worlds); oldest first.
recordings=$(for port in $ports; do
    names=$(list "$port/") || { echo "cannot list the recordings of $port" >&2; exit 1; }
    grep -E "$session_name" <<< "$names" | sed "s|^|$port/|"
    for world in $(grep -E '^[a-z][a-z0-9]{0,31}$' <<< "$names"); do
        world_names=$(list "$port/$world/") || exit 1
        printf '%s\n' "$world_names" \
            | grep -E "$session_name" | sed "s|^|$port/$world/|"
    done
    true
done | awk -F/ '{print $NF "\t" $0}' | sort | cut -f2) || exit 1
# The meta.json of every recording (small), to pick by.
rm -rf "${state:?}/meta"
for port in $ports; do
    mkdir -p "$state/meta/$port"
    rsync -am --include='/*/' --include='/*/meta.json' --include='/*/*/' --include='/*/*/meta.json' \
        --exclude='*' \
        "soulshale-recordings:./$port/" "$state/meta/$port/" \
        || { echo "cannot copy the meta.json files of $port" >&2; exit 1; }
done
# Marked recordings (oldest first), then the others by score (highest first); near idle ones
# are skipped.
marked=()
scored=()
skipped=()
# The progress of replays that will not continue: replayed, given up or no longer recorded.
for dir in "$state"/partial/*/; do
    [ -d "$dir" ] || continue
    name=$(basename "$dir")
    grep -qxF "$name" <(tr / - <<< "$recordings") && ! grep -qxF "$name" <(tr / - < "$state/replayed") \
        || rm -rf "$dir"
done
resumed=()
for recording in $recordings; do
    grep -qxF "$recording" "$state/replayed" && continue
    partial=$state/partial/${recording//\//-}
    # An aborted replay that got further than where its last attempt started has not failed:
    # it continues from there.
    if [ "$(wc -l < "$partial/progress.jsonl" 2> /dev/null || echo 0)" -gt "$(cat "$partial/lines" 2> /dev/null || echo 0)" ]; then
        grep -vxF "$recording" "$state/state/attempts" > "$state/state/attempts.tmp"
        mv "$state/state/attempts.tmp" "$state/state/attempts"
    fi
    if [ "$(grep -cxF "$recording" "$state/state/attempts")" -ge 2 ]; then
        rm -rf "$partial"
        echo "FINDING ${events##*/} ${recording//\//-} $CHECK_SHA replay aborted twice, given up"
        printf '{"session":"%s","verdict":"replay aborted twice without getting further (killed or out of memory)","divergence_tick":null}\n' \
            "$recording" > "$state/state/results/${recording//\//-}.json"
        echo "$recording" >> "$state/replayed"
        continue
    fi
    if [ -s "$partial/progress.jsonl" ]; then
        resumed+=("$recording")
        continue
    fi
    meta=$state/meta/$recording/meta.json
    if grep -qsE '"marked" *: *true' "$meta"; then
        marked+=("$recording")
        continue
    fi
    score=$(grep -osE '"score" *: *[0-9]+' "$meta" | grep -oE '[0-9]+$')
    if [ -n "$score" ] && [ "$score" -lt "$min_activity" ] && grep -qsE '"ended" *: *true' "$meta"; then
        skipped+=("$recording (score $score)")
        continue
    fi
    scored+=("${score:-0} $recording")
done
picked=("${resumed[@]}" "${marked[@]}")
for entry in $(printf '%s\n' "${scored[@]}" | sort -s -k1,1nr | cut -d' ' -f2); do
    picked+=("$entry")
done
status=0
done=0
rechecked=0
replayed_marked=0
left=0
# replay_one <recording> <copy> <partial dir>: replays the copy of a recording (its progress in
# the partial dir) and writes its results.
replay_one() {
    local recording=$1 local_dir=$2 partial=$3 name started rc=0 epoch identity
    local args=(--ticks "$max_ticks" --segments --resyncs "$resyncs" --shrink-rounds "$shrink_rounds" --jobs "$jobs" --report-divergences)
    epoch=$(date +%s)
    name=$(basename "$local_dir")
    rm -rf target/parity-fuzz
    started=$SECONDS
    identity=$(python3 "$here/evidence.py" progress "$partial" "$local_dir" \
        "target/${SOULSHALE_PARITY_PROFILE:-debug}/parity_fuzz" "${args[@]}") || { status=1; return 1; }
    echo "$name $identity" >> "$events/inputs" || { status=1; return 1; }
    SOULSHALE_REPLAY_IDENTITY=$identity cargo xtask parity replay "$local_dir" "${args[@]}" --progress "$partial/progress.jsonl" \
        --vanilla-cache "${REPLAY_CACHE:-$partial/vanilla}" || rc=$?
    [ "$rc" = 0 ] || status=1
    python3 "$here/evidence.py" event "$events" "$name" "$epoch" "$rc" \
        target/parity-fuzz/summary.md "${args[@]}" || { status=1; return 1; }
    # A killed driver leaves its output directory behind. Only a completed replay
    # may replace the previous findings or mark a new recording as replayed.
    if [ ! -f target/parity-fuzz/summary.md ] || [ ! -s target/parity-fuzz/sessions.jsonl ]; then
        echo "| $name | incomplete replay, no final results |" >> "$summary.verdicts"
        status=1
        return 1
    fi
    cp target/parity-fuzz/summary.md "$out/session-replay/$name.md"
    { echo "## $recording"; sed '1d' target/parity-fuzz/summary.md; echo; } >> "$summary.parts"
    if ! SOULSHALE_REPLAY_IDENTITY=$identity python3 "$here/replay-results.py" "$state" $((SECONDS - started)) "$max_ticks" \
        "$(pwd)/target/parity-fuzz" "$local_dir" >> "$summary.verdicts"; then
        echo "cannot write the results of $recording" >&2
        status=1
        return 1
    fi
    local result=$state/state/results/$name.json
    if python3 -I "$here/replay-unregistered.py" crates/soulshale-test/scenarios/divergences "$result" ||
        grep -qE '"result": "(vanilla-error|recorder-error)"' "$result"; then
        echo "FINDING ${events##*/} $name $CHECK_SHA check replay result $result"
    fi
    cp "$out/session-replay/$name.md" "$events/$name.md" || status=1
    rm -rf target/parity-fuzz/worlds
}
for recording in "${picked[@]}"; do
    if [ "$done" -ge "$max_recordings" ] || [ "$SECONDS" -ge $((max_minutes * 60)) ]; then
        left=$((left + 1))
        continue
    fi
    name=${recording//\//-}
    local_dir=$state/new/$name
    rsync -a "soulshale-recordings:./$recording/" "$local_dir/" \
        || { echo "cannot copy $recording" >&2; status=1; continue; }
    # A running session writes its packets at least every 10 s.
    if [ -n "$(find "$local_dir/packets.jsonl" -mmin -10)" ]; then
        echo "$recording: still running, next time"
        rm -rf "$local_dir"
        continue
    fi
    partial=$state/partial/$name
    mkdir -p "$partial"
    wc -l < "$partial/progress.jsonl" > "$partial/lines" 2> /dev/null || echo 0 > "$partial/lines"
    echo "replaying $recording in segments, at most $max_ticks ticks each, $resyncs resyncs" \
        "($(cat "$partial/lines") scenario(s) done by aborted runs)"
    echo "$recording" >> "$state/state/attempts"
    if ! replay_one "$recording" "$local_dir" "$partial"; then
        rm -rf "$local_dir"
        continue
    fi
    # Marked even when the replay failed: the summary says so, and a recording that breaks the
    # replay must not block the next ones.
    echo "$recording" >> "$state/replayed"
    grep -qxF "$recording" <(printf '%s\n' "${marked[@]}") && replayed_marked=$((replayed_marked + 1))
    rm -rf "$local_dir" "$partial"
    done=$((done + 1))
done
# Kept recordings (a divergence or failure) whose result is older than RECHECK_HOURS are
# replayed again from their kept copy, oldest result first, in the time left: fixes since then
# show (an equal replay drops the kept copy, replay-results.py), and every divergence stays the
# current build's. Before them, a kept recording whose result names a divergence not registered
# in scenarios/divergences/ and is older than the build or the registry's last change: a fix drops the
# registration of what it fixed, and the old result would report it as unregistered until the
# next recheck. Their result's time is set first, so one that breaks the replay waits as long.
registry=crates/soulshale-test/scenarios/divergences
driver=target/${SOULSHALE_PARITY_PROFILE:-debug}/parity_fuzz
for name in $(find "$state/kept" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | while read -r k; do
    r=$state/state/results/$k.json
    [ -f "$state/kept/$k/packets.jsonl" ] && [ -f "$r" ] || continue
    if [ -n "${CHECK_PLAN:-}" ] && ! grep -qF "\"plan\": \"$CHECK_PLAN\"" "$r"; then
        echo "0 $(stat -c %Y "$r") $k"
    elif [ -n "$(find "$r" -mmin +$((recheck_hours * 60)))" ]; then
        echo "1 $(stat -c %Y "$r") $k"
    elif { [ "$driver" -nt "$r" ] || [ "$registry" -nt "$r" ]; } &&
        python3 -I "$here/replay-unregistered.py" "$registry" "$r"; then
        echo "0 $(stat -c %Y "$r") $k"
    fi
done | sort -k1,1n -k2,2n | cut -d' ' -f3); do
    if [ "$((done + rechecked))" -ge "$max_recordings" ] || [ "$SECONDS" -ge $((max_minutes * 60)) ]; then
        left=$((left + 1))
        continue
    fi
    [ -n "${CHECK_PLAN:-}" ] || touch "$state/state/results/$name.json"
    local_dir=$state/new/$name
    rsync -a --exclude=/replay "$state/kept/$name/" "$local_dir/" \
        || { echo "cannot copy the kept $name" >&2; status=1; continue; }
    echo "replaying the kept $name again"
    partial=$state/partial/$name-again
    mkdir -p "$partial"
    if replay_one "$name (again)" "$local_dir" "$partial"; then
        rm -rf "$partial"
    fi
    rm -rf "$local_dir"
    rechecked=$((rechecked + 1))
done
{
    echo "# Session replay"
    echo
    if [ "$done" = 0 ] && [ "$left" = 0 ]; then
        echo "No new recordings."
    else
        echo "$done recording(s) replayed in $((SECONDS / 60)) min ($replayed_marked marked with" \
            "\`/soulshale session mark\`, the others by activity score), $left left for the next run."
    fi
    [ "$rechecked" = 0 ] || echo "$rechecked kept recording(s) replayed again (results older than $recheck_hours h" \
        "or than a build or change of the divergence registry)."
    if [ "${#skipped[@]}" -gt 0 ]; then
        echo
        echo "Skipped as near idle (activity score below $min_activity): ${skipped[*]}."
    fi
    if [ -s "$summary.verdicts" ]; then
        printf '\n| session | result |\n|---|---|\n'
        cat "$summary.verdicts"
    fi
    echo
    cat "$summary.parts" 2> /dev/null
} > "$summary"
rm -f "$summary.parts" "$summary.verdicts"
rm -rf "${state:?}/new"
if [ "$left" = 0 ] && [ "$status" = 0 ]; then
    touch "$events/drained" || exit 1
fi
exit "$status"
