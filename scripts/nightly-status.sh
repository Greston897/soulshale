#!/usr/bin/env bash
# Usage: scripts/nightly-status.sh [--signals <file>]
#        scripts/nightly-status.sh --heavy-steps < summary.md
#        scripts/nightly-status.sh --replays < probe.txt
#
# The latest result of every unattended test run in one report, so that a red nightly or a new
# finding reaches the team without anyone looking at a job summary or a test server. Exits 1
# when anything is red: a failed job or step, a run that died, did not run or is too old, a
# source that cannot be read, or a finding that is not registered with owner and cause. Exits 0
# only when every source is green. Read-only: it changes nothing, here or on the servers.
# Run it once a day after the nightlies, from a scheduler that reports a non-zero exit: the test
# server does (soulshale-status-report, scripts/testserver/provision.sh), and sends every red
# line as a signal. --signals <file> writes one tab-separated line per red finding for that:
# category, dedupe key (stable while the finding stays the same), source, text.
#
# Sources and what counts as red:
# 1. GitHub nightly (.github/workflows/nightly.yml, gh): the newest finished run fails or is
#    older than the age limit; its failed jobs are listed. Also the newest finished release dry
#    run of a push to dev (.github/workflows/release.yml, runs when the release path changes):
#    red when it failed, whatever its age, so a broken release path shows before a release.
# 2. Heavy nightly (scripts/testserver/nightly.sh on $NIGHTLY_STATUS_HEAVY): a step that failed,
#    hit its time limit or was skipped (a test that does not run finds nothing), a run that ended
#    without its "Finished" line (killed, out of memory), a run older than the age limit, and the
#    divergences its parity steps list as unregistered.
# 3. Session replays (scripts/testserver/replay-worker.sh on the same host): a replayed recording
#    whose divergence name (session_<signature>, as parity_fuzz names its repros) has no entry in
#    crates/soulshale-test/scenarios/divergences/, a recording whose replay failed (aborted,
#    rejected by Vanilla) without an entry in scripts/testserver/replays-known.txt, and a worker
#    run that failed. Recordings with only Bedrock players are not compared and not counted.
# 4. Benchmark series (soulshale-bench-auto on $NIGHTLY_STATUS_BENCH): the publish gate's
#    findings of the newest run (scripts/bench/publish-nightly.sh) unless it was published, a
#    finished run that was not gated within a day, a dev commit that does not build, no finished
#    run within $NIGHTLY_STATUS_BENCH_HOURS hours.
# 5. Bot arena (on $NIGHTLY_STATUS_ARENA): any file in its findings directory.
#
# The registries come from origin/dev (fetched first). Hosts are ssh host names of the local
# ssh configuration, or "local" for this machine: NIGHTLY_STATUS_HEAVY (default
# soulshale-test2), NIGHTLY_STATUS_BENCH (default soulshale-minipc), NIGHTLY_STATUS_ARENA
# (default soulshale-test). They read each source with soulshale-status-probe
# (scripts/testserver/status-probe.sh, installed there by the provision scripts). Age limit
# NIGHTLY_STATUS_MAX_AGE_HOURS (default 36: GitHub starts scheduled runs late).
set -uo pipefail

# heavy_steps: the steps of a heavy nightly summary (stdin) that are not ok, one "<step>:
# <result>" line each. Only the step table counts (from its "| step | result | minutes |" header
# to the first line that is no table row): the reports appended below it have tables of their
# own, whose rows are no steps.
heavy_steps() {
    awk -F' [|] ' '
        /^\| step \| result \| minutes \|$/ { table = 1; next }
        !table { next }
        !/^\|/ { exit }
        /^\|---/ { next }
        $2 != "ok" { sub(/^\| /, "", $1); print $1 ": " $2 }'
}
# --heavy-steps: only that, for scripts/nightly-status tests.
if [ "${1:-}" = --heavy-steps ]; then
    heavy_steps
    exit
fi

cd "$(dirname "$0")/.." || exit 2

heavy=${NIGHTLY_STATUS_HEAVY:-soulshale-test2}
bench=${NIGHTLY_STATUS_BENCH:-soulshale-minipc}
arena=${NIGHTLY_STATUS_ARENA:-soulshale-test}
max_age=${NIGHTLY_STATUS_MAX_AGE_HOURS:-36}
bench_age=${NIGHTLY_STATUS_BENCH_HOURS:-54}
signals=/dev/null
if [ "${1:-}" = --signals ] && [ -n "${2:-}" ]; then
    signals=$2
    : > "$signals" || exit 2
fi
repo=$(git remote get-url origin | sed -E 's#(\.git)?$##; s#^.*github\.com[:/]##')
reds=0

# red <source> <key> <text>: one red line; the run exits 1. <key> names the finding for the
# signal's dedupe key (<source>:<key>): the same finding keeps the same key from day to day.
red() {
    echo "RED   $1: $3"
    reds=$((reds + 1))
    local category
    case $1 in
        github | heavy) category=nightly ;;
        replays) category=comparison ;;
        bench) category=bench ;;
        arena) category=bots ;;
    esac
    printf '%s\t%s\t%s\t%s\n' "$category" "$1:${2//[$'\t\n']/ }" "$1" "${3//[$'\t\n']/ }" >> "$signals"
}
ok() { echo "ok    $1: $2"; }
# probe <host> <name>: one read-only probe of scripts/testserver/status-probe.sh on a host.
probe() {
    if [ "$1" = local ]; then
        bash scripts/testserver/status-probe.sh "$2"
    else
        ssh -o BatchMode=yes -o ConnectTimeout=20 "$1" soulshale-status-probe "$2" < /dev/null
    fi
}
hours_since() { echo $((($(date +%s) - $1) / 3600)); }

# --- 1. GitHub nightly -----------------------------------------------------------------------
gh_nightly() {
    local run id conclusion created url
    run=$(gh run list -R "$repo" --workflow nightly.yml --status completed -L 1 \
        --json databaseId,conclusion,createdAt,url \
        --jq '.[0] | [.databaseId, .conclusion, .createdAt, .url] | @tsv' 2>&1) ||
        { red github unreadable "cannot read the nightly runs: $run"; return; }
    [ -n "$run" ] || { red github missing "no finished nightly run"; return; }
    IFS=$'\t' read -r id conclusion created url <<< "$run"
    local age
    age=$(hours_since "$(date -d "$created" +%s)")
    [ "$age" -le "$max_age" ] || red github stale "the newest nightly run started ${age} h ago ($url)"
    if [ "$conclusion" = success ]; then
        ok github "nightly passed, ${age} h ago ($url)"
        return
    fi
    # One red line per failed job: a job that stays red keeps its finding from night to night.
    local jobs name result job_url
    jobs=$(gh run view -R "$repo" "$id" --json jobs \
        --jq '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped")
              | [.name, .conclusion, .url] | @tsv' 2>&1) || jobs=
    if [ -z "$jobs" ]; then
        red github "run-$conclusion" "nightly $conclusion, ${age} h ago ($url)"
        return
    fi
    while IFS=$'\t' read -r name result job_url; do
        red github "job:$name" "nightly job $name: $result, ${age} h ago ($job_url)"
    done <<< "$jobs"
}

gh_release_dry_run() {
    local run conclusion url
    run=$(gh run list -R "$repo" --workflow release.yml --branch dev --event push --status completed \
        -L 1 --json conclusion,url --jq '.[0] | [.conclusion, .url] | @tsv' 2>&1) ||
        { red github release-unreadable "cannot read the release dry runs: $run"; return; }
    [ -n "$run" ] || { ok github "no release dry run of a dev push yet"; return; }
    IFS=$'\t' read -r conclusion url <<< "$run"
    case $conclusion in
        success | cancelled) ok github "release dry run: $conclusion ($url)" ;;
        *) red github release-dry-run "release dry run of dev: $conclusion ($url)" ;;
    esac
}

# --- 2. Heavy nightly ------------------------------------------------------------------------
heavy_nightly() {
    local out head dir mtime active result age
    out=$(probe "$heavy" heavy 2>&1) || { red heavy unreadable "cannot read the heavy nightly: $out"; return; }
    head=$(head -n 1 <<< "$out")
    read -r dir mtime active result <<< "$head"
    dir=${dir##*/}
    age=$(hours_since "$mtime")
    local before=$reds
    [ "$age" -le "$max_age" ] || red heavy stale "the newest heavy nightly run ($dir) is ${age} h old"
    if ! grep -q '^Finished ' <<< "$out"; then
        red heavy unfinished "run $dir ended without finishing (service: $active, result $result): killed or out of memory; the steps after the last one below did not run"
    fi
    local steps
    steps=$(heavy_steps <<< "$out")
    while IFS= read -r line; do
        [ -n "$line" ] && red heavy "step:${line%%:*}" "run $dir, step $line"
    done <<< "$steps"
    # The parity steps head each divergence without an entry in scenarios/divergences/ so.
    local name
    while IFS= read -r line; do
        name=${line#\#\# }
        [ -n "$line" ] && red heavy "divergence:${name% (unregistered)}" "run $dir: unregistered divergence $name"
    done <<< "$(grep -E '^## .* \(unregistered\)$' <<< "$out")"
    [ "$before" = "$reds" ] && ok heavy "run $dir: every step ok"
}

# --- 3. Session replays ----------------------------------------------------------------------
replays() {
    local out registered registry
    out=$(probe "$heavy" replays 2>&1) || { red replays unreadable "cannot read the replay results: $out"; return; }
    registered=$(git ls-tree --name-only origin/dev crates/soulshale-test/scenarios/divergences/ |
        sed -n 's#.*/\(.*\)\.toml$#\1#p')
    registry=$(git show origin/dev:scripts/testserver/replays-known.txt)
    replay_report "$registered" "$registry" <<< "$out"
}

replay_report() {
    local registered=$1 known
    known=$(awk '
        /^[0-9]+\// && $3 == "stray" {print $1, $3, $4}
        /^[0-9]+\// && $3 == "legacy-abort" {print $1, $3}
    ' <<< "$2")
    local stray='^not compared, the replay strays: (p[0-9]+) does not follow its recorded moves from tick ([0-9]+) on:'
    local before=$reds diverging=0 kind session rest name
    # Unregistered divergence name -> its recordings, one red line per name; the same for the
    # verdicts of failed replays (aborted, rejected by Vanilla).
    local -A unregistered=() failed=()
    while read -r kind session rest; do
        case $kind in
            DIV)
                diverging=$((diverging + 1))
                for name in $rest; do
                    grep -qxF "$name" <<< "$registered" ||
                        unregistered[$name]+=" $session"
                done
                ;;
            FAIL)
                if [[ "$rest" =~ $stray ]] &&
                    grep -qxF "$session stray ${BASH_REMATCH[1]}@${BASH_REMATCH[2]}" <<< "$known"; then
                    continue
                fi
                if [ "$rest" = "replay aborted twice (killed or out of memory)" ] &&
                    grep -qxF "$session legacy-abort" <<< "$known"; then
                    continue
                fi
                failed[${rest:-missing verdict}]+=" $session"
                ;;
            WORKER)
                [ "$session" = success ] || red replays worker "the last replay worker run failed ($session)"
                ;;
        esac
    done
    local sessions verdict
    while IFS= read -r verdict; do
        [ -n "$verdict" ] || continue
        read -ra sessions <<< "${failed[$verdict]}"
        red replays "failed:$(tr -c 'A-Za-z\n' _ <<< "${verdict:0:60}" | tr -s _)" \
            "$verdict: ${#sessions[@]} recording(s) not in scripts/testserver/replays-known.txt: ${sessions[*]}"
    done <<< "$(printf '%s\n' "${!failed[@]}" | sort)"
    for name in $(printf '%s\n' "${!unregistered[@]}" | sort); do
        read -ra sessions <<< "${unregistered[$name]}"
        red replays "divergence:$name" "$name (not in scenarios/divergences/): ${#sessions[@]} recording(s), newest ${sessions[-1]}"
    done
    [ "$before" = "$reds" ] && ok replays "$diverging diverging recording(s), every divergence registered"
}

# --- 4. Benchmark series ---------------------------------------------------------------------
bench_series() {
    local out id finished unbuildable age status="gate passed"
    out=$(probe "$bench" bench 2>&1) || { red bench unreadable "cannot read the benchmark series: $out"; return; }
    read -r id finished unbuildable <<< "$(head -n 1 <<< "$out")"
    age=$(hours_since "$finished")
    local before=$reds
    [ -z "$unbuildable" ] || red bench "unbuildable:$unbuildable" "dev $unbuildable does not build on the benchmark machine"
    [ "$age" -le "$bench_age" ] || red bench stale "no finished benchmark run for ${age} h (newest $id)"
    if [ "$(wc -l <<< "$out")" -le 1 ]; then
        status="not yet gated"
        [ "$age" -le 24 ] || red bench ungated "run $id finished ${age} h ago and was never gated (scripts/bench/publish-nightly.sh)"
    elif grep -q 'not normal' <<< "$out" && ! grep -qE '^(published|forced by hand)' <<< "$out"; then
        # One red line per gate section and kind of finding (a server that does not speak the
        # bots' protocol, a spread over the limit, a change outside its band).
        local -A gate=()
        local section="" line kind
        while IFS= read -r line; do
            case $line in
                [a-z0-9]*:) [[ $line =~ ^[a-z0-9]+:$ ]] && section="${line%:}/" ;;
                "- "*)
                    case $line in
                        *unsupported*) kind=unsupported ;;
                        *spread*) kind=spread ;;
                        *) kind=change ;;
                    esac
                    gate["$section$kind"]+="; ${line#- }"
                    ;;
            esac
        done <<< "$out"
        local k
        for k in $(printf '%s\n' "${!gate[@]}" | sort); do
            red bench "gate:$k" "run $id is not published, gate $k: ${gate[$k]#; }"
        done
    fi
    [ "$before" = "$reds" ] && ok bench "run $id: $status, finished ${age} h ago"
}

# --- 5. Bot arena ----------------------------------------------------------------------------
bot_arena() {
    local out file
    out=$(probe "$arena" arena 2>&1) || { red arena unreadable "cannot read the arena findings: $out"; return; }
    if [ -n "$out" ]; then
        while IFS= read -r file; do
            red arena "finding:${file#/var/lib/soulbot-arena/findings/}" "finding $file"
        done <<< "$out"
    else
        ok arena "no findings"
    fi
}

# Evaluate a saved replay probe against the working tree without contacting any hosts.
if [ "${1:-}" = --replays ]; then
    registered=$(find crates/soulshale-test/scenarios/divergences -name '*.toml' -printf '%f\n' | sed 's/\.toml$//')
    replay_report "$registered" "$(< scripts/testserver/replays-known.txt)"
    exit
fi

git fetch -q origin dev 2> /dev/null || echo "note: cannot fetch dev, using the local origin/dev"
echo "Nightly status, $(date -u '+%Y-%m-%d %H:%M UTC')"
gh_nightly
gh_release_dry_run
heavy_nightly
replays
bench_series
bot_arena
if [ "$reds" = 0 ]; then
    echo "GREEN: every nightly source passed"
    exit 0
fi
echo "RED: $reds finding(s) above"
exit 1
