#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Temporary for this branch: runs one check and reports its output tail as workflow
# annotations (which the checks API returns), for a client that cannot download Actions logs.
set -euo pipefail
cd "$(dirname "$0")/.."

annotate() {
    ANNOTATE="$1" python3 - <<'PY'
import os

text = os.environ.get("ANNOTATE", "")
tail = text[-28000:]
chunks = [tail[i:i + 4000] for i in range(0, len(tail), 4000)][:8]
for i, chunk in enumerate(chunks):
    esc = chunk.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::error title=ci-debug ({i + 1}/{len(chunks)})::{esc}")
PY
}

run_annotated() {
    set +e
    out="$("$@" 2>&1)"
    status=$?
    set -e
    if [ "$status" -ne 0 ]; then
        files="$(printf '%s' "$out" | grep -o 'Diff in [^:]*' | sort | uniq -c || true)"
        annotate "drifted files:
$files

$out"
    fi
    return "$status"
}

case "${1:-}" in
fix)
    run_annotated bash -c '
        set -e
        cargo fmt --all
        git config user.name "github-actions[bot]"
        git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
        if ! git diff --quiet; then
            git commit -am "rustfmt (ci-debug auto-fix)"
            git push origin "HEAD:${GITHUB_HEAD_REF:?}"
        fi
    '
    ;;
fmt)
    run_annotated cargo fmt --all --check
    ;;
check)
    run_annotated cargo check --workspace --all-features --locked
    ;;
tests)
    run_annotated cargo test -p soulshale-world -p soulshale-game --lib --all-features --locked
    ;;
lints)
    run_annotated cargo xtask lints
    ;;
parity)
    run_annotated env SOULSHALE_SCENARIO_SHARD=1/3 cargo test -p soulshale-test --all-features --locked \
        --config 'profile.dev.package.soulshale-world.opt-level=1' --no-fail-fast
    ;;
wasm)
    run_annotated env PORTABILITY_FETCH=1 bash scripts/portability-check.sh wasm32-wasip1-threads
    ;;
side)
    run_annotated cargo build --locked --profile release-fast -p loadbot
    ;;
*)
    echo "usage: ci-debug.sh fix|fmt|check|tests|lints|parity|wasm|side" >&2
    exit 2
    ;;
esac
