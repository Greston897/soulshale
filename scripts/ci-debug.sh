#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Temporary for this branch: runs one check and reports its output tail as workflow
# annotations (which the checks API returns), for a client that cannot download Actions logs.
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in
fmt)
    cmd=(cargo fmt --all --check)
    ;;
check)
    cmd=(cargo check --workspace --all-features --locked)
    ;;
tests)
    cmd=(cargo test -p soulshale-world -p soulshale-game --lib --all-features --locked)
    ;;
*)
    echo "usage: ci-debug.sh fmt|check|tests" >&2
    exit 2
    ;;
esac
set +e
out="$("${command[@]}" 2>&1)"
status=$?
set -e
if [ "$status" -ne 0 ]; then
    ANNOTATE="$out" python3 - <<'PY'
import os

text = os.environ.get("ANNOTATE", "")
tail = text[-28000:]
chunks = [tail[i:i + 4000] for i in range(0, len(tail), 4000)][:8]
for i, chunk in enumerate(chunks):
    esc = chunk.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(f"::error title=ci-debug ({i + 1}/{len(chunks)})::{esc}")
PY
fi
exit "$status"
