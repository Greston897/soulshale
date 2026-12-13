#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Usage: scripts/dev-ci-status.sh [--signal <file>]
#
# The result of the newest finished CI run (.github/workflows/ci.yml) of a push to dev, so that a
# red dev reaches the team within minutes: the check that lands branches runs the tests, not
# every job of ci.yml (the portability builds, the binary size, the Vanilla light worlds), and
# dev can turn red on GitHub while every landing passes. Exits 0 when the newest finished run
# passed, 1 when it failed (its failed jobs and steps are listed), 2 when GitHub cannot be read.
# Cancelled and skipped runs do not count; a run still going is not waited for.
#
# --signal <file> writes one tab-separated line for the signal inbox: severity, dedupe key, run
# id, title, text. Red: the key names the first red run since the last green one, so a dev that
# stays red is one signal that counts its runs. Green after red: an info line, keyed by the run.
# Needs gh with read access to the repository (GH_TOKEN). Run by soulshale-ci-watch on the test
# server every 10 minutes (scripts/testserver/provision.sh).
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
signal=/dev/null
if [ "${1:-}" = --signal ] && [ -n "${2:-}" ]; then
    signal=$2
    : >"$signal" || exit 2
fi
repo=${DEV_CI_REPO:-$(git remote get-url origin | sed -E 's#(\.git)?$##; s#^.*github\.com[:/]##')}

runs=$(gh run list -R "$repo" --workflow ci.yml --branch dev --event push --status completed -L 50 \
    --json databaseId,headSha,conclusion,url \
    --jq '.[] | select(.conclusion != "cancelled" and .conclusion != "skipped" and .conclusion != "neutral")
          | [.databaseId, .headSha, .conclusion, .url] | @tsv' 2>&1) ||
    { echo "cannot read the CI runs of dev: $runs"; exit 2; }
[ -n "$runs" ] || { echo "no finished CI run of dev"; exit 0; }

IFS=$'\t' read -r id sha conclusion url <<<"$(head -n 1 <<<"$runs")"
if [ "$conclusion" = success ]; then
    echo "green: dev ${sha:0:9} passed CI ($url)"
    # Green after red: the run before it (the newest older finished one) failed.
    prev=$(sed -n 2p <<<"$runs" | cut -f3)
    if [ -n "$prev" ] && [ "$prev" != success ]; then
        printf '%s\t%s\t%s\t%s\t%s\n' info "dev-ci-green:${sha:0:12}" "$id" \
            "dev CI green again at ${sha:0:9}" "The CI run of dev ${sha:0:9} passed: $url" >>"$signal"
    fi
    exit 0
fi

# The red streak: every finished run since the newest green one; its first run names it.
first=$(awk -F'\t' '$3 == "success" { exit } { sha = $2; n++ } END { print n "\t" sha }' <<<"$runs")
count=${first%%$'\t'*}
first_sha=${first#*$'\t'}
jobs=$(gh run view -R "$repo" "$id" --json jobs \
    --jq '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped")
          | "- \(.name): \(.conclusion) (\([.steps[] | select(.conclusion == "failure") | .name] | join(", "))) \(.url)"' \
    2>/dev/null)
text="CI of dev ${sha:0:9}: $conclusion ($url). Red for $count finished run(s) since ${first_sha:0:9}.
${jobs:-(the failed jobs could not be read)}"
echo "RED   $text"
printf '%s\t%s\t%s\t%s\t%s\n' error "dev-ci-red:${first_sha:0:12}" "$id" \
    "dev CI red since ${first_sha:0:9} (now ${sha:0:9})" "${text//$'\n'/\\n}" >>"$signal"
exit 1
