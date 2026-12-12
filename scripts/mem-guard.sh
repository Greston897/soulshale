# Source this file (`. scripts/mem-guard.sh`) before a check on a shared build machine. It makes
# the cargo commands that follow robust against memory pressure from other work on the machine,
# without checking less:
# - parallel rustc jobs (CARGO_BUILD_JOBS) and test threads (RUST_TEST_THREADS,
#   NEXTEST_TEST_THREADS) are capped by the free memory, so a check does not push the machine
#   into the OOM killer itself;
# - every rustc call goes through scripts/rustc-retry.sh, which starts a compile only once memory
#   is available and repeats a compile the kernel killed with signal 9 (never one with a real
#   error) alone in this build, up to 3 times, then says that the machine is out of memory.
# Free memory is the smaller of MemAvailable and, in a container, its memory limit minus what the
# container uses (without page cache). A limit set above the container's own cgroup is invisible
# from inside: give it as MEM_GUARD_LIMIT_GB. Tuning: MEM_GUARD_RESERVE_GB (kept free, default 2),
# MEM_GUARD_JOB_GB (per rustc job, default 2), MEM_GUARD_TEST_GB (per test thread, default 1).
_mg_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
if [ "${RUSTC_WRAPPER:-}" != "$_mg_dir/rustc-retry.sh" ]; then
    _mg_avail=$(awk '/^MemAvailable:/ { print int($2 / 1048576) }' /proc/meminfo)
    _mg_cg=/sys/fs/cgroup
    _mg_limit=${MEM_GUARD_LIMIT_GB:-}
    if [ -z "$_mg_limit" ] && [ -r $_mg_cg/memory.max ] && [ "$(cat $_mg_cg/memory.max)" != max ]; then
        _mg_limit=$(($(cat $_mg_cg/memory.max) / 1073741824))
    fi
    if [ -n "$_mg_limit" ] && [ -r $_mg_cg/memory.current ] && [ -r $_mg_cg/memory.stat ]; then
        _mg_used=$((($(cat $_mg_cg/memory.current) - $(awk '$1 == "file" { print $2 }' $_mg_cg/memory.stat)) / 1073741824))
        [ $((_mg_limit - _mg_used)) -lt "$_mg_avail" ] && _mg_avail=$((_mg_limit - _mg_used))
    fi
    _mg_free=$((_mg_avail - ${MEM_GUARD_RESERVE_GB:-2}))
    _mg_cpus=$(nproc)
    # A container's CPU quota (cpu.max) is invisible to nproc: more jobs than CPUs only cost memory.
    if read -r _mg_quota _mg_period 2>/dev/null <$_mg_cg/cpu.max && [ "$_mg_quota" != max ]; then
        _mg_quota=$(((_mg_quota + _mg_period - 1) / _mg_period))
        [ "$_mg_quota" -lt "$_mg_cpus" ] && _mg_cpus=$_mg_quota
    fi
    # rustc-retry.sh restores the caller's CARGO_BUILD_JOBS for rustc: sccache hashes every
    # CARGO_* variable, a changed job count would miss the shared cache.
    export MEM_GUARD_BUILD_JOBS=${CARGO_BUILD_JOBS-unset}
    _mg_jobs=$((_mg_free / ${MEM_GUARD_JOB_GB:-2}))
    _mg_max=${CARGO_BUILD_JOBS:-$_mg_cpus}
    [ "$_mg_jobs" -gt "$_mg_max" ] && _mg_jobs=$_mg_max
    [ "$_mg_jobs" -lt 2 ] && _mg_jobs=2
    export CARGO_BUILD_JOBS=$_mg_jobs
    _mg_threads=$((_mg_free / ${MEM_GUARD_TEST_GB:-1}))
    _mg_max=${RUST_TEST_THREADS:-$_mg_cpus}
    [ "$_mg_threads" -gt "$_mg_max" ] && _mg_threads=$_mg_max
    [ "$_mg_threads" -lt 2 ] && _mg_threads=2
    export RUST_TEST_THREADS=$_mg_threads NEXTEST_TEST_THREADS=$_mg_threads
    MEM_GUARD_LOCKS=$(mktemp -d "${TMPDIR:-/tmp}/mem-guard.XXXXXX") || MEM_GUARD_LOCKS=''
    export MEM_GUARD_LOCKS MEM_GUARD_INNER_WRAPPER=${RUSTC_WRAPPER:-}
    export RUSTC_WRAPPER=$_mg_dir/rustc-retry.sh
    echo "(mem-guard: ${_mg_avail} GiB available: $_mg_jobs rustc jobs, $_mg_threads test threads)" >&2
    unset _mg_avail _mg_cg _mg_limit _mg_used _mg_free _mg_cpus _mg_quota _mg_period _mg_jobs _mg_max _mg_threads
fi
unset _mg_dir
