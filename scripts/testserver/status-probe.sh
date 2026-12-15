#!/usr/bin/env bash
# Usage: soulshale-status-probe heavy | replays | bench | arena
#
# The read-only probes of scripts/nightly-status.sh: each prints the newest result of one
# unattended run on this machine and changes nothing. Installed as
# /usr/local/bin/soulshale-status-probe on every test and benchmark machine by
# scripts/testserver/provision.sh and provision-test2.sh. It is also the forced command of the
# status reader's SSH key (restrict,command="/usr/local/bin/soulshale-status-probe"): that key
# can run these probes and nothing else, so the probe name then comes from the SSH command.
#
# heavy    the newest finished heavy nightly run (scripts/testserver/nightly.sh): its directory,
#          modification time, the service's state and result, then its summary.md
# replays  one line per session replay that is not "replays equal": DIV <session> <divergence
#          names...> or FAIL <session> <verdict>; then WORKER <result of the worker service>
# bench    the newest benchmark series run: "<run> <finished epoch> <unbuildable commit>", then
#          its gate.txt
# arena    the finding files of the bot arena (exit 1 when the arena is not installed)
set -uo pipefail
probe=${SSH_ORIGINAL_COMMAND:-${1:-}}
probe=${probe##* }

case $probe in
    heavy)
        state=/var/lib/soulshale-nightly
        runs=$(ls -1d "$state"/2*/ 2> /dev/null | sort)
        active=$(systemctl is-active soulshale-nightly.service)
        dir=$(tail -n 1 <<< "$runs")
        if [ "$active" = active ] || [ "$active" = activating ]; then
            dir=$(tail -n 2 <<< "$runs" | head -n 1)
        fi
        [ -n "$dir" ] || exit 3
        echo "${dir%/} $(stat -c %Y "$dir") $active $(systemctl show -P Result soulshale-nightly.service)"
        cat "$dir/summary.md" 2> /dev/null
        ;;
    replays)
        exec python3 -I - << 'EOF'
import glob, json, os, re, subprocess
def slug(s):
    s = re.sub(r"_+", "_", "".join(c.lower() if c.isascii() and c.isalnum() else "_" for c in s))
    return s.strip("_")[:48]
for p in sorted(glob.glob("/opt/soulshale-work/recordings/state/results/*.json")):
    try:
        r = json.load(open(p))
    except (OSError, ValueError):
        print("FAIL", os.path.basename(p), "unreadable result file")
        continue
    v = (r.get("verdict") or "").replace("\n", " ")
    if v.startswith("replays equal") or v.startswith("not replayed: only Bedrock"):
        continue
    names = sorted({"session_" + slug(x.get("signature") or "") for x in r.get("results", [])
                    if x.get("result") in ("diverges", "soulshale-error") and x.get("resyncs") == 0})
    if names:
        print("DIV", r["session"], *names)
    else:
        print("FAIL", r["session"], v[:160])
res = subprocess.run(["systemctl", "show", "-P", "Result", "soulshale-replay-worker.service"],
                     capture_output=True, text=True).stdout.strip()
print("WORKER", res)
EOF
        ;;
    bench)
        state=/var/lib/soulshale-bench-auto
        run=$(readlink -f /opt/soulshale/bench/auto/latest) || exit 3
        echo "${run##*/} $(cat "$state/last-finished" 2> /dev/null || echo 0) $(cut -c1-12 "$state/failed-code" 2> /dev/null)"
        if [ -e "$run/gate.txt" ]; then cat "$run/gate.txt"; fi
        ;;
    arena)
        find /var/lib/soulbot-arena/findings -type f 2> /dev/null | sort
        test -d /var/lib/soulbot-arena
        ;;
    *)
        echo "usage: soulshale-status-probe heavy | replays | bench | arena" >&2
        exit 2
        ;;
esac
