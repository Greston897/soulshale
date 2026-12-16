#!/usr/bin/env python3
"""Whether a session replay result names a divergence that is not registered.

Usage: replay-unregistered.py <divergence registry dir> <result json>
Exits 0 when one of the result's divergences (named as scripts/testserver/status-probe.sh
names them for the nightly status) has no <name>.toml in the registry, 1 otherwise or when the
result cannot be read. Called by scripts/testserver/replay-recordings.sh."""
import json, os, re, sys


def slug(s):
    s = re.sub(r"_+", "_", "".join(c.lower() if c.isascii() and c.isalnum() else "_" for c in s))
    return s.strip("_")[:48]


registry, path = sys.argv[1], sys.argv[2]
try:
    result = json.load(open(path))
except (OSError, ValueError):
    sys.exit(1)
# Older workers wrote this placeholder over the result of an interrupted recheck.
if result.get("verdict") == "not replayed (see the summary)":
    sys.exit(0)
names = {"session_" + slug(x.get("signature") or "") for x in result.get("results", [])
         if x.get("result") in ("diverges", "soulshale-error") and x.get("resyncs") == 0}
sys.exit(0 if any(not os.path.isfile(os.path.join(registry, n + ".toml")) for n in names) else 1)
