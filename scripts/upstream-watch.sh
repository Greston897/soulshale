#!/usr/bin/env bash
# Usage: upstream-watch.sh [--out <file>]
#
# Watches upstream releases Soulshale has to follow and reports each new one once:
# - a new Minecraft Java version in Mojang's version manifest: a release as warn, a snapshot,
#   pre-release or release candidate as info (dedupe key mc-version:<id>);
# - the Paper API of the Minecraft version Soulshale targets leaving alpha: the newest build of
#   that version on Paper's download API (channel BETA or STABLE) or a -beta/-stable paper-api
#   artifact in Paper's Maven repository, as warn (dedupe key paper-api:<version>:<channel>).
#
# The target version is $SOULSHALE_TARGET_MC, else the id in data/vanilla/version.toml next to
# this script. State (the ids already seen) lives in $UPSTREAM_WATCH_STATE (default
# ~/.local/state/soulshale-upstream-watch). The first run only records what exists, so it sends
# nothing. Without --out every finding goes to soulshale-signal; with --out it is appended to
# <file> as one tab-separated line: severity, dedupe key, title, text. A source that cannot be
# read (network, unexpected answer) is skipped for this run: never a finding, never a hang
# (10 s per request, two retries).
set -euo pipefail

out=
if [ "${1:-}" = --out ]; then
    out=${2:?usage: upstream-watch.sh [--out <file>]}
fi
state=${UPSTREAM_WATCH_STATE:-$HOME/.local/state/soulshale-upstream-watch}
mkdir -p "$state"
here=$(cd "$(dirname "$0")" && pwd)
target=${SOULSHALE_TARGET_MC:-}
if [ -z "$target" ] && [ -r "$here/../data/vanilla/version.toml" ]; then
    target=$(sed -n 's/^id *= *"\([^"]*\)".*/\1/p' "$here/../data/vanilla/version.toml" | head -n 1)
fi

fetch() { curl -fsS --max-time 10 --retry 2 --retry-delay 5 "$1" 2> /dev/null; }

report() { # <severity> <key> <title> <text>
    echo "$1 $3"
    if [ -n "$out" ]; then
        printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "${4//$'\n'/\\n}" >> "$out"
    else
        soulshale-signal "$1" upstream upstream-watch "$2" "$3" "$4"
    fi
}

# Minecraft versions: every id not seen before.
if manifest=$(fetch https://piston-meta.mojang.com/mc/game/version_manifest_v2.json) \
    && ids=$(jq -er '.versions[] | "\(.id)\t\(.type)"' <<< "$manifest"); then
    seen=$state/minecraft.seen
    if [ -s "$seen" ]; then
        # Oldest first, at most 10 per run (a reset state must not flood the inbox).
        new=$(cut -f1 <<< "$ids" | grep -vxF -f "$seen" | tac | tail -n 10 || true)
        for id in $new; do
            type=$(awk -F'\t' -v id="$id" '$1 == id { print $2; exit }' <<< "$ids")
            if [ "$type" = release ]; then
                report warn "mc-version:$id" "Minecraft $id released" \
                    "Mojang published the Minecraft Java release $id. Soulshale targets ${target:-?}: update the Vanilla data pipeline and the protocol to $id."
            else
                report info "mc-version:$id" "Minecraft $id ($type) published" \
                    "Mojang published the Minecraft Java $type $id. Soulshale targets ${target:-?}."
            fi
        done
    fi
    cut -f1 <<< "$ids" | sort -u > "$seen.tmp" && mv "$seen.tmp" "$seen"
else
    echo "Minecraft version manifest not readable, skipped"
fi

# Paper API of the target version: alpha -> beta -> stable.
if [ -n "$target" ]; then
    channel=
    if latest=$(fetch "https://fill.papermc.io/v3/projects/paper/versions/$target/builds/latest"); then
        channel=$(jq -r '.channel // empty' <<< "$latest" 2> /dev/null | tr '[:upper:]' '[:lower:]' || true)
    fi
    if metadata=$(fetch https://repo.papermc.io/repository/maven-public/io/papermc/paper/paper-api/maven-metadata.xml); then
        maven=$(grep -oE "<version>${target//./\\.}\.build\.[0-9]+-(beta|stable)</version>" <<< "$metadata" \
            | sed -E 's/.*-(beta|stable)<.*/\1/' | sort -u || true)
        grep -qx stable <<< "$maven" && channel=stable
        [ "$channel" != stable ] && grep -qx beta <<< "$maven" && channel=beta
    fi
    case $channel in
        beta | stable)
            seen=$state/paper-api.$target
            if [ "$(cat "$seen" 2> /dev/null)" != "$channel" ]; then
                report warn "paper-api:$target:$channel" "Paper API $target is $channel: adopt in Open Bukkit Layer" \
                    "Paper published a $channel build of $target (download API channel or paper-api in Maven). The Open Bukkit Layer still compiles against an older Paper API, so blocks and items new in $target reach plugins as AIR: move it to the $target API."
                echo "$channel" > "$seen"
            fi
            ;;
        *) echo "Paper API $target: ${channel:-not readable}" ;;
    esac
else
    echo "no target Minecraft version, Paper API skipped"
fi
