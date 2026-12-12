#!/usr/bin/env bash
# RUSTC_WRAPPER set by scripts/mem-guard.sh: runs rustc (through the caller's own wrapper, e.g.
# sccache) and repeats a compile the kernel killed with signal 9, which on a shared machine is
# the OOM killer, never a fault of the code. Every other failure is passed on unchanged.
# - Memory decides parallelism while the build runs, not only when it starts: a compile starts
#   only once MEM_GUARD_JOB_GB are available (waiting at most 60 s).
# - A killed compile (rustc itself, or the linker it ran) is repeated up to MEM_GUARD_RETRIES
#   times (default 3), each time alone in this build: new compiles wait and the running ones
#   finish first (locks in MEM_GUARD_LOCKS), then it waits up to 10 minutes for twice
#   MEM_GUARD_JOB_GB of available memory.
# - When the last attempt is killed too, it says so ("rustc-retry: gave up ...") and fails; the
#   check reports that as an infrastructure failure (scripts/infra-retry.sh).
set -u
if [ "${MEM_GUARD_BUILD_JOBS:-unset}" = unset ]; then
    unset CARGO_BUILD_JOBS
else
    export CARGO_BUILD_JOBS=$MEM_GUARD_BUILD_JOBS
fi
cmd=("$@")
[ -n "${MEM_GUARD_INNER_WRAPPER:-}" ] && cmd=("$MEM_GUARD_INNER_WRAPPER" "$@")
tmp=$(mktemp -d) || exec "${cmd[@]}"
trap 'rm -rf "$tmp"' EXIT
crate=unknown
for ((i = 1; i < $#; i++)); do
    [ "${!i}" = --crate-name ] && { j=$((i + 1)); crate=${!j}; break; }
done
job_mib=$((${MEM_GUARD_JOB_GB:-2} * 1024))

# Memory available now in MiB: MemAvailable, or less when a memory limit leaves less.
avail_mib() {
    local a l='' m u cg=/sys/fs/cgroup
    a=$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)
    [ -n "${MEM_GUARD_LIMIT_GB:-}" ] && l=$((MEM_GUARD_LIMIT_GB * 1024))
    if [ -z "$l" ] && read -r m 2>/dev/null <$cg/memory.max && [ "$m" != max ]; then
        l=$((m / 1048576))
    fi
    if [ -n "$l" ] && read -r u 2>/dev/null <$cg/memory.current; then
        u=$(((u - $(awk '$1 == "file" { print $2 }' $cg/memory.stat 2>/dev/null || echo 0)) / 1048576))
        [ $((l - u)) -lt "$a" ] && a=$((l - u))
    fi
    echo "$a"
}
# Waits until $1 MiB are available, at most $2 seconds.
wait_mem() {
    local end=$((SECONDS + $2))
    while [ "$(avail_mib)" -lt "$1" ] && [ $SECONDS -lt $end ]; do sleep 5; done
}

# Locks of this build: every compile holds "run" shared; a repeated compile holds "gate" (no new
# compile starts) and "run" (the running ones have ended) exclusively. The compile itself never
# inherits them: a sccache server it starts would hold them forever.
locks=${MEM_GUARD_LOCKS:-}
if [ -n "$locks" ] && mkdir -p "$locks" 2>/dev/null && exec 7>>"$locks/gate" 8>>"$locks/run"; then
    alone() { flock -u 8 && flock 7 && flock 8; }
else
    locks=''
    alone() { :; }
fi
wait_mem "$job_mib" 60
[ -n "$locks" ] && flock -s 7 && flock -s 8 && flock -u 7

# Runs the compile once. stderr streams live (cargo starts dependent crates on rustc's metadata
# notice); stdout is kept until the compile ends, since sccache reports the kill there. Lines in
# $@ are held back from cargo (and only kept in $tmp/err).
run() {
    local -a drop=()
    local p
    for p in "$@"; do drop+=(-e "$p"); done
    if [ ${#drop[@]} -gt 0 ]; then
        exec 3> >(tee "$tmp/err" | grep --line-buffered -vF "${drop[@]}" >&2)
    else
        exec 3> >(tee "$tmp/err" >&2)
    fi
    filter=$!
    "${cmd[@]}" >"$tmp/out" 2>&3 7>&- 8>&-
    status=$?
    exec 3>&-
    wait "$filter"
}
# Whether the kernel killed the compile: rustc (directly or under sccache) or its linker.
killed() {
    [ "$status" -ne 0 ] || return 1
    [ "$status" -eq 137 ] || grep -q '^sccache: Compile terminated by signal 9' "$tmp/out" \
        || grep -qF -e 'signal: 9 (SIGKILL)' -e 'terminated with signal 9' "$tmp/err"
}

retries=${MEM_GUARD_RETRIES:-3}
artifact='"$message_type":"artifact"'
kill_lines=('signal: 9 (SIGKILL)' 'terminated with signal 9')
held=("${kill_lines[@]}")
for ((attempt = 0; ; attempt++)); do
    # The last attempt shows everything; artifact notices a killed run already sent must not
    # reach cargo a second time.
    [ "$attempt" -ge "$retries" ] && held=("${held[@]:${#kill_lines[@]}}")
    run "${held[@]}"
    killed || break
    if [ "$attempt" -ge "$retries" ]; then
        echo "rustc-retry: gave up: the compile of $crate was killed by signal 9 in all $((retries + 1)) attempts, the last $retries alone in this build ($(avail_mib) MiB available now): the machine is out of memory, an infrastructure failure, not an error in the code" >&2
        break
    fi
    if grep -qF "$artifact" "$tmp/err"; then
        held=("${kill_lines[@]}" "$artifact")
    fi
    echo "rustc-retry: the compile of $crate was killed by signal 9 (out of memory, $(avail_mib) MiB available), repeating it alone in this build (attempt $((attempt + 2)) of $((retries + 1)))" >&2
    alone
    sleep $((10 * (attempt + 1)))
    wait_mem $((2 * job_mib)) 600
done
cat "$tmp/out"
exit "$status"
