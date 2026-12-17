#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Temporary for this branch: runs one check and reports its output tail as workflow
# annotations (which the checks API returns), for a client that cannot download Actions logs.
set -euo pipefail
cd "$(dirname "$0")/.."

annotate() {
    # $1 = label, $2 = path of the output file
    LABEL="$1" FILE="$2" python3 - <<'PY'
import os

with open(os.environ["FILE"], "rb") as handle:
    raw = handle.read().decode("utf-8", "replace")
# The head (first failures) and the tail (the summary) both matter on long outputs.
text = raw[:8000] + raw[-24000:] if len(raw) > 32000 else raw
chunks = [text[i:i + 4000] for i in range(0, len(text), 4000)][:8]
label = os.environ["LABEL"]
for i, chunk in enumerate(chunks):
    esc = chunk.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::error title=ci-debug {label} ({i + 1}/{len(chunks)})::{esc}")
PY
}

run_annotated() {
    label="$1"
    shift
    out_file="$(mktemp)"
    set +e
    "$@" > "$out_file" 2>&1
    status=$?
    set -e
    if [ "$status" -ne 0 ]; then
        files="$(grep -o 'Diff in [^:]*' "$out_file" | sort | uniq -c || true)"
        {
            printf 'drifted files:\n%s\n\n' "$files"
            cat "$out_file"
        } > "$out_file.head"
        annotate "$label" "$out_file.head"
    fi
    rm -f "$out_file" "$out_file.head"
    return "$status"
}

case "${1:-}" in
fix)
    run_annotated fix bash -c '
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
    run_annotated fmt cargo fmt --all --check
    ;;
check)
    run_annotated check cargo check --workspace --all-features --locked
    ;;
tests)
    run_annotated tests cargo test -p soulshale-world -p soulshale-game --lib --all-features --locked
    ;;
lints)
    run_annotated lints cargo xtask lints
    ;;
parity)
    run_annotated parity env SOULSHALE_SCENARIO_SHARD=1/3 cargo test -p soulshale-test --all-features --locked \
        --config 'profile.dev.package.soulshale-world.opt-level=1' --no-fail-fast
    ;;
wasm)
    run_annotated wasm env PORTABILITY_FETCH=1 bash scripts/portability-check.sh wasm32-wasip1-threads
    ;;
side)
    run_annotated side cargo build --locked --profile release-fast -p loadbot
    ;;
*)
    echo "usage: ci-debug.sh fix|fmt|check|tests|lints|parity|wasm|side" >&2
    exit 2
    ;;
esac
