#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Usage: scripts/ci-tools.sh <tool>...
#
# Fails with one clear error per tool that a CI job installed in an earlier step but cannot run.
# An install step can pass without installing anything (rustup ignores `--component` without a
# toolchain name, a cache restores an older toolchain): the job then fails much later with an
# error that names neither the tool nor the step. Every job of ci.yml lists the tools its steps
# rely on beyond cargo and rustc in a "Tools present" step right after the installs.
#
# A tool is a command name (run as `<tool> --version`; `cargo-<sub>` as `cargo <sub> --version`,
# which also catches a rustup proxy whose component is missing) or a path to an executable.
set -uo pipefail
[ $# -gt 0 ] || { sed -n '3,12s/^# \{0,1\}//p' "$0" >&2; exit 2; }
missing=0
for tool in "$@"; do
    case $tool in
        */*) [ -x "$tool" ] && { echo "ok  $tool"; continue; }
            why="no executable file at this path" ;;
        cargo-*) out=$(cargo "${tool#cargo-}" --version 2>&1) && { echo "ok  $tool: ${out%%$'\n'*}"; continue; }
            why="\`cargo ${tool#cargo-} --version\` failed: ${out//$'\n'/ }" ;;
        *) out=$("$tool" --version 2>&1) && { echo "ok  $tool: ${out%%$'\n'*}"; continue; }
            why="\`$tool --version\` failed: ${out//$'\n'/ }" ;;
    esac
    echo "::error title=Tool missing: $tool::$tool is not installed or does not run ($why). The step of this job that installs it did not do its job: fix that step, not the steps that use the tool."
    missing=1
done
exit $missing
