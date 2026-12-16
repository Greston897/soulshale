#!/usr/bin/env bash
# Usage: scripts/bench/publish-nightly.sh [--dry-run] [--force [--note <text>]]
#
# Publishes the newest finished run of the nightly benchmark series (soulshale-bench-auto,
# scripts/testserver/provision.sh) when it is normal (#762):
# 1. takes the run `latest` points to on the benchmark machine ($SOULSHALE_NIGHTLY_HOST, an ssh
#    host); nothing to do when origin/dev already has it or an earlier call skipped it;
# 2. runs the gate (`cargo xtask bench gate`, thresholds in benchmarks/gate.toml) in a worktree
#    of origin/dev against the published results, for the 4c8g and the 1c1g results; a run
#    measures only a few sections of the series (#896), the gate judges the scenarios of its
#    steps, each against its own last published values. If the new save baseline is still
#    missing, checks the most recent save separately under its original date and commit;
# 3. normal: `cargo xtask bench publish` there (the scenarios the run did not measure keep their
#    last published results and dates in latest.json), the 1c1g files into benchmarks/1c1g/
#    (results-1c1g.json likewise keeps the scenarios the run did not measure), commits
#    on bench/results-<date> and pushes it; prints `PUBLISHED <branch>` (hand the branch to the
#    normal landing; it carries every publication pushed before but not landed yet, the gate
#    judges against those). Not normal: publishes nothing, prints `SKIPPED` with the reasons, stores
#    them as gate.txt in the run directory on the benchmark machine and exits with 3.
# --dry-run: recheck even a skipped run, nothing pushed or stored. --force: gate the run even when it was
# published or skipped before, and publish it even when it is not normal (by hand, after someone
# looked at the findings): --note says why; it goes with the findings into the commit message
# and gate.txt. `bench publish` still refuses a run that is not newer than dev's.
# Work directory: $SOULSHALE_PUBLISH_DIR (default target/bench/publish of this checkout);
# $SOULSHALE_PUBLISH_REF: another commit than origin/dev to gate and publish from (tests).
set -euo pipefail
dry=false
check_run=
force=false
note=
usage() { sed -n '2,/^set /p' "$0" | sed '$d' | cut -c3- >&2; exit 2; }
while [ $# -gt 0 ]; do
    case $1 in
        --dry-run) dry=true ;;
        --check-run) check_run=${2:?run ID required}; dry=true; shift ;;
        --force) force=true ;;
        --note) [ $# -ge 2 ] || usage; note=$2; shift ;;
        --note=*) note=${1#--note=} ;;
        *) usage ;;
    esac
    shift
done
[ -z "$note" ] || $force || usage
host=${SOULSHALE_NIGHTLY_HOST:?set SOULSHALE_NIGHTLY_HOST to the ssh host of the nightly benchmark machine}
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
work=${SOULSHALE_PUBLISH_DIR:-$repo/target/bench/publish}
ref=${SOULSHALE_PUBLISH_REF:-origin/dev}
auto=/opt/soulshale/bench/auto
# One connection for all the calls below (a short socket path: unix sockets have a length limit).
sock=$(mktemp -u /tmp/publish-nightly.XXXXXX)
trap 'ssh -o ControlPath="$sock" -O exit "$host" 2> /dev/null || true' EXIT
remote() {
    ssh -o BatchMode=yes -o ConnectTimeout=30 -o ControlMaster=auto \
        -o ControlPath="$sock" -o ControlPersist=120 "$host" "$@"
}

if [ -n "$check_run" ]; then
    [[ $check_run =~ ^[0-9]{8}T[0-9]{6}Z-[0-9a-f]{12}$ && $force = false &&
        $ref =~ ^[0-9a-f]{40}$ && ${CHECK_PLAN:-} =~ ^[0-9a-f]{64}$ ]] || usage
    id=$check_run
else
    id=$(remote "readlink $auto/latest") || { echo "cannot reach the benchmark machine"; exit 1; }
    id=${id##*/}
fi
dir=$auto/runs/$id
if [ -n "$check_run" ]; then
    remote "cd $dir && sha256sum --quiet -c complete"
    [ "$(remote "cat $dir/sha")" = "$ref" ] && [ "$(remote "cat $dir/plan")" = "$CHECK_PLAN" ] || exit 1
fi
stamp=${id%%-*}
date=$(date -u -d "${stamp:0:4}-${stamp:4:2}-${stamp:6:2}" +%F)

git -C "$repo" fetch --quiet origin dev
published=$(git -C "$repo" show "$ref:benchmarks/results/latest.json" | jq -r '.date // ""')
# Publications pushed but not landed yet (a bench/results-<date> branch nobody handed to the
# landing): the new one builds on them, so the gate judges against the newest published values
# instead of older ones and landing the new branch lands them too. Branches of runs older than
# the published one were superseded and stay out.
git -C "$repo" fetch --quiet --prune origin '+refs/heads/bench/*:refs/remotes/origin/bench/*'
pending=()
day=$(date -u -d "${published:0:4}-${published:4:2}-${published:6:2}" +%F 2> /dev/null || echo 0)
for b in $(git -C "$repo" for-each-ref --sort=refname --format='%(refname:short)' \
    'refs/remotes/origin/bench/results-*'); do
    [[ ${b#origin/bench/results-} > $day ]] || continue
    git -C "$repo" merge-base --is-ancestor "$b" "$ref" && continue
    if [ -n "$check_run" ] && ! git -C "$repo" diff --quiet "$ref...$b" -- . ':(exclude)benchmarks'; then
        echo "unrelated changes in pending results $b" >&2
        exit 1
    fi
    pending+=("$(git -C "$repo" rev-parse "$b")")
    d=$(git -C "$repo" show "$b:benchmarks/results/latest.json" | jq -r '.date // ""')
    [[ ! $d > $published ]] || published=$d
done
if ! $force && [[ ! $stamp > $published ]]; then
    [ -z "$check_run" ] || { echo "stale series"; exit 1; }
    echo "NOTHING NEW: the newest finished run $id is published already ($published)"
    exit 0
fi
if ! $force && ! $dry && remote "test -s $dir/gate.txt"; then
    echo "NOTHING NEW: run $id was decided before:"
    remote "cat $dir/gate.txt"
    exit 0
fi

rm -rf "$work/run"
install -d "$work/run"
for f in results.json results-1c1g.json done.txt README-1c1g.md history-1c1g.json steps.txt sections.txt plan sha code inputs.json complete; do
    if remote "test -f $dir/$f"; then remote "cat $dir/$f" > "$work/run/$f"; fi
done
[ -s "$work/run/results.json" ] || [ -s "$work/run/results-1c1g.json" ] \
    || { echo "run $id has no results.json"; exit 1; }
# The 4c8g scenarios the run set out to measure (all of them in runs from before #896).
if [ -n "$check_run" ]; then
    (cd "$work/run" && sha256sum --quiet -c complete)
    echo "${CHECK_STEPS:?}  $work/run/steps.txt" | sha256sum --quiet -c -
    cmp "$work/run/steps.txt" <(cut -f1 "$work/run/done.txt")
    [ "$(paste -sd , "$work/run/sections.txt")" = "${CHECK_SECTIONS:?}" ] || exit 1
    awk -F'\t' 'NF != 3 || $2 != "0" || seen[$1]++ { exit 1 }' "$work/run/done.txt"
fi
scenarios=
if [ -s "$work/run/done.txt" ]; then
    scenarios=$(awk -F'\t' '{ split($1, s, " ") } s[1] == "bench" { print s[2] }' "$work/run/done.txt" \
        | sort -u | paste -sd ,)
fi

tree=$work/tree
if [ -d "$tree/.git" ] || [ -f "$tree/.git" ]; then
    git -C "$tree" checkout --quiet --force --detach "$ref"
    git -C "$tree" clean -fdq -- benchmarks
else
    git -C "$repo" worktree prune
    git -C "$repo" worktree add --quiet --detach "$tree" "$ref"
fi
for b in "${pending[@]}"; do
    echo "builds on $b (published, not landed yet)"
    git -C "$tree" merge --quiet --no-edit "$b" || {
        git -C "$tree" merge --abort
        echo "$b does not merge into $ref: land or delete it first"
        exit 1
    }
done
# Its own target directory: never share one with another checkout's `cargo xtask`.
xtask() { (cd "$tree" && CARGO_TARGET_DIR=$work/target cargo run --locked -q -p xtask -- "$@"); }

verdict=$work/run/gate.txt
ok=true
{
    if [ -n "$check_run" ]; then
        echo "candidate $CHECK_PLAN, evaluator $ref, pending ${pending[*]}"
        (cd "$tree" && sha256sum benchmarks/{gate.toml,results/{latest,history}.json,1c1g/{results,history}-1c1g.json}) || exit 1
    fi
    echo "run $id (dev $(remote "cut -c1-12 $dir/code" 2> /dev/null || echo '?')), gated $(date -u '+%F %H:%M UTC')"
    steps=(--steps "$work/run/done.txt")
    if [ -s "$work/run/results.json" ]; then
        xtask bench gate "$work/run/results.json" "${steps[@]}" ${scenarios:+--scenarios "$scenarios"} 2>&1 || ok=false
        steps=()
    elif [ -n "$scenarios" ]; then
        echo "no 4c8g results, but the run had the steps of $scenarios"
        ok=false
    fi
    if [ -s "$work/run/results-1c1g.json" ]; then
        echo "1c1g:"
        xtask bench gate "$work/run/results-1c1g.json" --present-only "${steps[@]}" \
            --baseline "$tree/benchmarks/1c1g/results-1c1g.json" \
            --history "$tree/benchmarks/1c1g/history-1c1g.json" 2>&1 || ok=false
    fi
} > "$verdict"

if ! $ok && ! $force; then
    echo "SKIPPED: run $id is not normal, nothing published"
    grep -v '^error: gate' "$verdict"
    $dry || remote "cat > $dir/gate.txt" < "$verdict"
    exit 3
fi
grep -v '^error: gate' "$verdict"
# A world night can fail on another scenario before the first save of the new method
# reaches dev. Use the machine's history only as an index, never as a gated baseline.
save_source=
if [ -z "$check_run" ] && [ -s "$work/run/results.json" ] && [[ ,$scenarios, != *,save,* ]] &&
    jq -es 'all(.[]; .scenarios | has("save") | not)' \
        "$tree/benchmarks/results/latest.json" "$work/run/results.json" > /dev/null; then
    if source_id=$(remote "jq -r '[.[] | select(.headline.save)] | last | select(.) | .date + \"-\" + .commit' $dir/history.json") &&
        [[ $source_id =~ ^[0-9]{8}T[0-9]{6}Z-[0-9a-f]{12}$ &&
        ${source_id%-*} > $published && ${source_id%-*} < $stamp ]]; then
        source_dir=$auto/runs/$source_id
        save=$work/run/save.json
        if remote "cat $source_dir/done.txt" > "$work/run/save-steps.txt" &&
            remote "cat $source_dir/results.json" > "$work/run/source.json" &&
            jq -e --arg id "$source_id" --slurpfile current "$work/run/results.json" \
                --rawfile steps "$work/run/save-steps.txt" '
            ($steps | split("\n") | map(split("\t")[0])) as $done |
            select(.date + "-" + .code_commit == $id and .dirty == false and
                .hardware.baseline != null and .hardware.baseline == $current[0].hardware.baseline and
                .scenarios.save.commit == .code_commit and
                all(.scenarios.save.results | keys[]; . as $server | $done | index("bench save " + $server)) and
                all(.scenarios.save.results[]; .limits.profile == "4c8g" and .status == "ok" and
                    .load.unreliable == false and ([.save_s, .settle_s, .chunks_written] | all(type == "number"))))
            | .scenarios = {save: .scenarios.save}
        ' "$work/run/source.json" > "$save" &&
            xtask bench gate "$save" --steps "$work/run/save-steps.txt" --scenarios save 2>&1 | tee -a "$verdict"; then
            echo "4c8g/save: using separately gated measurements from $source_id" | tee -a "$verdict"
            xtask bench publish "$save"
            save_source=$source_id
        fi
    fi
fi
if [ -s "$work/run/results.json" ]; then xtask bench publish "$work/run/results.json"; fi
if [ -s "$work/run/results-1c1g.json" ]; then
    one=$tree/benchmarks/1c1g/results-1c1g.json
    jq -s '(.[1].scenarios // {}) as $old | .[0] | .scenarios = ($old + .scenarios)' \
        "$work/run/results-1c1g.json" "$one" > "$work/run/merged-1c1g.json"
    cp "$work/run/merged-1c1g.json" "$one"
    for f in README-1c1g.md history-1c1g.json; do
        if [ -s "$work/run/$f" ]; then cp "$work/run/$f" "$tree/benchmarks/1c1g/$f"; fi
    done
fi
# Compare the actual merged files, including scenarios absent from a partial run.
# A method change may have removed a baseline on dev since the last publication.
check_scenarios() {
    local profile=$1 path=$2 previous
    previous=$(git -C "$tree" log -1 --format=%H --grep='^Benchmarks: publish' -- "$path")
    git -C "$tree" show "${previous:-HEAD}:$path" > "$work/run/$profile-previous.json"
    git -C "$tree" show "HEAD:$path" > "$work/run/$profile-base.json"
    jq -rs --arg profile "$profile" '
        (.[0].scenarios + .[1].scenarios | keys) as $old |
        .[2].scenarios as $new |
        ($old - ($new | keys))[] | "- \($profile)/\(.): missing from publication"
    ' "$work/run/$profile-previous.json" "$work/run/$profile-base.json" "$tree/$path"
}
{
    check_scenarios 4c8g benchmarks/results/latest.json
    check_scenarios 1c1g benchmarks/1c1g/results-1c1g.json
    # The old save baseline was retired before the replacement was published.
    if ! jq -e '.scenarios.save.results.soulshale |
        .status == "ok" and .save_s != null and .settle_s != null and .chunks_written != null' \
        "$tree/benchmarks/results/latest.json" > /dev/null; then
        echo "- 4c8g/save: missing current save measurements"
    fi
} > "$work/run/missing.txt"
if [ -s "$work/run/missing.txt" ]; then
    # nightly-status turns each gate finding into a benchmark signal.
    echo "SKIPPED: run $id is not normal, incomplete publication" | tee -a "$verdict"
    tee -a "$verdict" < "$work/run/missing.txt"
    $dry || remote "cat > $dir/gate.txt" < "$verdict"
    exit 3
fi
body="The run passed the publish gate (cargo xtask bench gate, benchmarks/gate.toml): its 4c8g
results go into benchmarks/README.md and benchmarks/results/, the 1c1g results into
benchmarks/1c1g/; scenarios it did not measure keep their last published results."
if ! $ok; then
    note=${note:-published by hand although the gate found it not normal}
    echo "FORCED: run $id is not normal, published anyway: $note"
    echo "forced by hand: $note" >> "$verdict"
    body="The run did not pass the publish gate (cargo xtask bench gate, benchmarks/gate.toml) and
is published by hand: $note
$(grep '^- ' "$verdict")

Its 4c8g results go into benchmarks/README.md and benchmarks/results/, the 1c1g results into
benchmarks/1c1g/; scenarios it did not measure keep their last published results."
fi
if [ -n "$save_source" ]; then
    body+="
The world save measurements passed the gate separately and retain their original run $save_source."
fi
if $dry; then
    echo "DRY RUN: run $id would be published"
    exit 0
fi

branch=bench/results-$date
git -C "$tree" checkout --quiet -B "$branch"
git -C "$tree" add benchmarks
git -C "$tree" commit --quiet -m "Benchmarks: publish the nightly run of $date on dev ${id#*-} (#762)

$body

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
git -C "$tree" push --quiet --force origin "$branch"
echo "published $(date -u '+%F %H:%M UTC') on $branch" >> "$verdict"
remote "cat > $dir/gate.txt" < "$verdict"
echo "PUBLISHED $branch"
