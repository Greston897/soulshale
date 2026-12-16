#!/usr/bin/env bash
# Provisions soulshale-test2, the second test server (#179): internal only (players cannot reach
# it), for heavy tests and experiments that need no player, so they keep soulshale-test's
# benchmark lock free. Idempotent: safe to run again at any time.
# Run with `cargo xtask testserver --host soulshale-test2 provision` (pipes this script to
# `ssh <host> bash -s`).
# - Work area /opt/soulshale-work (user soulshale-work, own rustup, JDK 25):
#   `cargo xtask testserver run -- <xtask args>` copies the local checkout to
#   /opt/soulshale-work/src and runs `cargo xtask <args>` there while holding the lock (parity
#   fuzz, golden regen, session replay, soak, ...). One build dir (src/target), pruned when the
#   disk runs low.
# - soulshale-disk-guard (timer, #384): retention and threshold cleanup of disposable data
#   (scripts/testserver/disk-guard.sh), journald capped at 500 MB.
# - Lock: `soulshale-lock <owner>` (flock on /run/soulshale-lock), the same protocol as
#   `soulshale-bench lock` on soulshale-test: prints "busy <owner>" while another run holds it,
#   then "locked", and holds it until stdin closes. `soulshale-lock status` shows the holder.
# - Nightly heavy tests: soulshale-nightly.timer (00:30 Europe/Berlin, done by 05:20, at most
#   5 GiB: soulshale-nightly.service) runs scripts/testserver/nightly.sh
#   of the newest green dev commit under the lock; results in /var/lib/soulshale-nightly/<run>/
#   (`soulshale-nightly status`, `cargo xtask testserver --host soulshale-test2 nightly`).
#   The replay worker below copies the new recordings of soulshale-test (ssh host
#   soulshale-recordings of soulshale-work, read-only key; provision soulshale-test after this).
# - Continuous session replay (#392): soulshale-replay-worker.timer (every 20 minutes, not
#   between 00:15 and 05:30 Europe/Berlin) replays the new recordings of soulshale-test
#   (marked first, then by activity) with scripts/testserver/replay-worker.sh under the lock,
#   at low CPU and IO priority; `soulshale-replays` (`cargo xtask testserver replays`) lists
#   the verdicts, the divergences to ticket and the cost. The nightly replays what is left.
# - Vanilla 26.4 reference server /opt/vanilla (vanilla.service, port 30900, RCON 25578) and
#   Paper 26.3 /opt/paper (paper.service, port 30000, RCON 25575) for comparisons and plugin
#   spikes: offline mode, started only on demand (`systemctl start paper`, stop afterwards).
#   `paper-rcon [--port <port>] <command>` talks to both.
# - Soulshale instances for experiments on ports 30001-30999 (/opt/soulshale/<port>,
#   soulshale@<port>.service, offline mode, console `soulshale-console <port> <command>`),
#   deployed with `cargo xtask deploy --host soulshale-test2 --port <port>`.
set -euo pipefail

# Pinned by `cargo xtask bench pins` (the newest build of the pinned Minecraft version).
PAPER_VERSION=26.4
PAPER_BUILD=64
PAPER_SHA256=0836f9303b8a4e5b251c6029965f81447105d6123247a9e53ed9c212a47a6bea
PAPER_URL="https://fill-data.papermc.io/v1/objects/${PAPER_SHA256}/paper-${PAPER_VERSION}-${PAPER_BUILD}.jar"
# The pinned Minecraft version (data/vanilla/version.toml), passed in by `cargo xtask testserver
# provision`: the Vanilla server never lags behind the version the bots speak.
VANILLA_VERSION=${SOULSHALE_VANILLA_VERSION:?run through cargo xtask testserver provision}
VANILLA_SHA1=${SOULSHALE_VANILLA_SHA1:?run through cargo xtask testserver provision}

# Writes stdin to $1 only when the content changed; prints the path when it did.
write_if_changed() {
    local target=$1 tmp
    tmp=$(mktemp)
    cat > "$tmp"
    if [ -f "$target" ] && cmp -s "$tmp" "$target"; then
        rm -f "$tmp"
    else
        install -m "${2:-644}" "$tmp" "$target"
        rm -f "$tmp"
        echo "updated $target"
    fi
}

# rustup-init pinned by version and SHA-256 (instead of piping sh.rustup.rs into sh); prints the
# path of the checked binary, which every user can run (remove its directory afterwards).
RUSTUP_VERSION=1.29.3
rustup_init() {
    local triple hash dir
    case "$(uname -m)" in
        x86_64) triple=x86_64-unknown-linux-gnu hash=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 ;;
        aarch64) triple=aarch64-unknown-linux-gnu hash=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282 ;;
        *) echo "rustup-init: unsupported architecture $(uname -m)" >&2; return 1 ;;
    esac
    dir=$(mktemp -d) || return 1
    curl -fsSL -o "$dir/rustup-init" \
        "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${triple}/rustup-init" || return 1
    echo "$hash  $dir/rustup-init" | sha256sum -c --quiet - >&2 || return 1
    chmod 755 "$dir" "$dir/rustup-init" || return 1
    echo "$dir/rustup-init"
}

# Docker's apt key into /etc/apt/keyrings/docker.gpg, only with Docker's published fingerprint
# ($1: distribution ID of /etc/os-release).
docker_apt_key() {
    local key fpr
    key=$(mktemp) || return 1
    curl -fsSL -o "$key" "https://download.docker.com/linux/$1/gpg" || return 1
    fpr=$(gpg --show-keys --with-colons "$key" \
        | awk -F: '$1 == "pub" { n++ } $1 == "fpr" && f == "" { f = $10 } END { print n ":" f }')
    if [ "$fpr" != "1:9DC858229FC7DD38854AE2D88D81803C0EBFCD88" ]; then
        echo "Docker's apt key has an unexpected fingerprint ($fpr)" >&2
        rm -f "$key"
        return 1
    fi
    gpg --dearmor --yes -o /etc/apt/keyrings/docker.gpg "$key" || return 1
    rm -f "$key"
}

# Downloads $2 to $1 unless present and checks it with `<tool>sum -c` ($3: tool, $4: hash).
fetch() {
    local target=$1 url=$2 tool=$3 hash=$4
    # A present file counts only with the pinned hash (a pin that changed under the same name).
    [ -f "$target" ] && echo "$hash  $target" | "${tool}sum" -c --quiet - > /dev/null 2>&1 && return 0
    curl -fsSL -o "$target.part" "$url"
    echo "$hash  $target.part" | "${tool}sum" -c -
    mv "$target.part" "$target"
}

echo "== packages"
export DEBIAN_FRONTEND=noninteractive
missing=()
# xvfb to libxxf86vm1: Mojang's clients for `cargo xtask multiversion client-parity` (nightly),
# software OpenGL on a virtual display, driven by xdotool, the window libraries GLFW loads;
# libegl1/libegl-mesa0: clients from 26.4 on skip CPU Vulkan devices and open OpenGL through SDL,
# which finds no GLX visual under Xvfb and is pointed at EGL instead.
for pkg in openjdk-25-jdk-headless curl rsync jq python3 git build-essential pkg-config \
    xvfb xdotool imagemagick libgl1 libgl1-mesa-dri libxrandr2 libxinerama1 libxcursor1 libxi6 \
    libxxf86vm1 libegl1 libegl-mesa0; do
    dpkg -s "$pkg" > /dev/null 2>&1 || missing+=("$pkg")
done
if [ ${#missing[@]} -gt 0 ]; then
    apt-get update -q
    apt-get install -y -q "${missing[@]}"
fi
timedatectl set-timezone Etc/UTC 2> /dev/null || true

# Docker engine with buildx for image tests (`DOCKER_HOST=ssh://soulshale-test2 cargo xtask
# docker`). qemu-user runs arm64 binaries (`qemu-aarch64 -L <image rootfs> ...`); binfmt cannot be
# registered in this unprivileged container, so arm64 images themselves do not run in Docker here.
echo "== docker"
if ! command -v docker > /dev/null; then
    . /etc/os-release
    install -m 0755 -d /etc/apt/keyrings
    docker_apt_key "$ID"
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.gpg] https://download.docker.com/linux/${ID} ${VERSION_CODENAME} stable" \
        > /etc/apt/sources.list.d/docker.list
    apt-get update -q
    apt-get install -y -q docker-ce docker-ce-cli containerd.io docker-buildx-plugin
fi
systemctl enable --now docker > /dev/null
dpkg -s qemu-user > /dev/null 2>&1 || apt-get install -y -q qemu-user

echo "== users"
id minecraft > /dev/null 2>&1 || useradd --system --home-dir /opt/paper --create-home --shell /usr/sbin/nologin minecraft
id soulshale > /dev/null 2>&1 || useradd --system --home-dir /opt/soulshale --create-home --shell /usr/sbin/nologin soulshale
id soulshale-work > /dev/null 2>&1 \
    || useradd --system --home-dir /opt/soulshale-work --create-home --shell /usr/sbin/nologin soulshale-work
install -d -o soulshale -g soulshale /opt/soulshale
install -d -o soulshale-work -g soulshale-work /opt/soulshale-work /opt/soulshale-work/src

echo "== lock (soulshale-lock <owner> | status)"
write_if_changed /usr/local/bin/soulshale-lock 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-lock <owner>   wait for the lock of this server (/run/soulshale-lock); prints
#                                 "busy <owner>" while another run holds it, then "locked", and
#                                 holds it until stdin closes (xtask testserver run takes it)
#        soulshale-lock status    who holds it
# Installed by scripts/testserver/provision-test2.sh.
set -uo pipefail
case "${1:-}" in
    status)
        if flock -n /run/soulshale-lock true; then
            echo free
        else
            echo "held by $(cat /run/soulshale-lock.owner 2> /dev/null)"
        fi
        ;;
    "")
        echo "usage: soulshale-lock <owner> | status" >&2
        exit 2
        ;;
    *)
        exec 9>> /run/soulshale-lock
        if ! flock -n 9; then
            echo "busy $(cat /run/soulshale-lock.owner 2> /dev/null)"
            flock 9
        fi
        echo "$1 since $(date -u '+%Y-%m-%d %H:%M UTC')" > /run/soulshale-lock.owner
        echo locked
        # The lock (fd 9) lives as long as this process: until the caller closes stdin.
        cat > /dev/null
        ;;
esac
EOF

echo "== work area (/opt/soulshale-work: rustup, soulshale-work run)"
if [ ! -x /opt/soulshale-work/.cargo/bin/rustup ]; then
    init=$(rustup_init)
    runuser -u soulshale-work -- env HOME=/opt/soulshale-work \
        "$init" -y --quiet --no-modify-path --profile minimal --default-toolchain none
    rm -rf "$(dirname "$init")"
fi
write_if_changed /usr/local/bin/soulshale-work 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-work run <xtask args...>   run `cargo xtask <args>` in /opt/soulshale-work/src
#                                             as user soulshale-work (the caller holds the lock:
#                                             `cargo xtask testserver run`, soulshale-nightly)
#        soulshale-work prune                 free disk space (also before every run)
# One build dir (src/target, no incremental files); when less than 6 GiB are free its build
# outputs are deleted (the Vanilla jars and golden caches under target/ stay).
# Installed by scripts/testserver/provision-test2.sh.
set -uo pipefail
work=/opt/soulshale-work
free_gib() { df --output=avail -BG / | tail -n 1 | tr -dc 0-9; }
prune() {
    rm -rf "$work"/src/target/*/incremental
    if [ "$(free_gib)" -lt 6 ]; then
        echo "less than 6 GiB free: deleting the build outputs in $work/src/target" >&2
        rm -rf "$work"/src/target/{debug,release,release-fast,profiling,tmp}
    fi
}
as_work() {
    runuser -u soulshale-work -- env HOME="$work" PATH="$work/.cargo/bin:/usr/bin:/bin" \
        JAVA_HOME=/usr/lib/jvm/java-25-openjdk-amd64 CARGO_INCREMENTAL=0 "$@"
}
case "${1:-}" in
    prune) prune ;;
    run)
        shift
        prune
        cd "$work/src" || exit 1
        as_work rustup toolchain install --profile minimal > /dev/null 2>&1
        as_work cargo xtask "$@"
        ;;
    *)
        echo "usage: soulshale-work run <xtask args...> | prune" >&2
        exit 2
        ;;
esac
EOF

echo "== session recordings of soulshale-test (nightly replay, #257)"
# The nightly copies the new recordings of Soulshale 30001 and 30100 on soulshale-test with this
# key (ssh host soulshale-recordings of user soulshale-work); soulshale-test lets it only read
# them (`cargo xtask testserver provision` there authorizes the key, here it passes the address).
install -d -m 700 -o soulshale-work -g soulshale-work /opt/soulshale-work/.ssh
if [ ! -f /opt/soulshale-work/.ssh/recordings ]; then
    runuser -u soulshale-work -- ssh-keygen -q -t ed25519 -N '' -C soulshale-test2-recordings \
        -f /opt/soulshale-work/.ssh/recordings
fi
# The key that wrote the replay summaries into the removed replay viewer's library.
rm -f /opt/soulshale-work/.ssh/verdicts /opt/soulshale-work/.ssh/verdicts.pub
if [ -n "${SOULSHALE_RECORDINGS_HOST:-}" ]; then
    write_if_changed /opt/soulshale-work/.ssh/config <<EOF
Host soulshale-recordings
    HostName $SOULSHALE_RECORDINGS_HOST
    User root
    IdentityFile ~/.ssh/recordings
    IdentitiesOnly yes
    BatchMode yes
    StrictHostKeyChecking accept-new
EOF
fi

echo "== soulshale-limited (one core and a memory limit for cargo xtask loadtest weak, #270)"
write_if_changed /usr/local/bin/soulshale-limited 755 <<'EOF'
#!/usr/bin/env bash
# Usage: sudo soulshale-limited <cpu> <memory MiB> <command...>
# Runs the command as the calling user in a systemd scope with a CPU quota of one core and a
# memory limit without swap, pinned to CPU <cpu> (AllowedCPUs does not apply in this
# container): the server of `cargo xtask loadtest weak` (#270), run by soulshale-work.
# Installed by scripts/testserver/provision-test2.sh.
set -euo pipefail
usage="usage: sudo soulshale-limited <cpu> <memory MiB> <command...>"
cpu=${1:?$usage}
mem=${2:?$usage}
shift 2
if ! [[ $cpu =~ ^[0-9]+$ && $mem =~ ^[0-9]+$ ]] || [ "$#" -eq 0 ]; then
    echo "$usage" >&2
    exit 2
fi
exec systemd-run --scope --quiet --uid="${SUDO_UID:?run through sudo}" \
    --gid="${SUDO_GID:?run through sudo}" -p CPUQuota=100% -p "MemoryMax=${mem}M" \
    -p MemorySwapMax=0 -- taskset -c "$cpu" "$@"
EOF
tmp=$(mktemp)
echo 'soulshale-work ALL=(root) NOPASSWD: /usr/local/bin/soulshale-limited' > "$tmp"
if visudo -cqf "$tmp"; then
    write_if_changed /etc/sudoers.d/soulshale-limited 440 < "$tmp"
fi
rm -f "$tmp"

# Only this root-side reader can use the signal credential. Worker output is data.
write_if_changed /usr/local/bin/soulshale-check-signals 755 <<'EOF'
#!/usr/bin/env bash
while IFS= read -r line; do
    printf '%s\n' "$line"
    if [[ $line =~ ^FINDING[[:space:]]+([a-zA-Z0-9_-]+)[[:space:]]+([a-zA-Z0-9_-]+) ]]; then
        key=$1:${BASH_REMATCH[1]}:${BASH_REMATCH[2]}
        soulshale-signal error nightly "$1" "$key" "Early finding: $key" "$line" </dev/null
    fi
done
exit 0
EOF

echo "== nightly heavy tests (soulshale-nightly.timer, 00:30 Europe/Berlin)"
install -d /var/lib/soulshale-nightly
# The coverage history and its trend live next to the runs (root's directory); nightly.sh writes
# them as soulshale-work (#347).
for f in coverage-history.jsonl coverage-trend.md; do
    [ -e "/var/lib/soulshale-nightly/$f" ] || install -m 644 -o soulshale-work -g soulshale-work /dev/null "/var/lib/soulshale-nightly/$f"
done
write_if_changed /usr/local/bin/soulshale-nightly 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-nightly [run | status]
# run (soulshale-nightly.timer): takes the lock, puts the newest dev commit whose CI workflow
# passed into /opt/soulshale-work/src and runs its scripts/testserver/nightly.sh (the steps live
# in the repository) with the output dir /var/lib/soulshale-nightly/<date>-<commit>/ (summary.md
# and one log per step). Keeps the newest 14 runs.
# status: the summaries of the newest runs.
# Installed by scripts/testserver/provision-test2.sh.
set -uo pipefail
api=https://api.github.com/repos/hthoene/soulshale
repo=https://github.com/hthoene/soulshale.git
work=/opt/soulshale-work
state=/var/lib/soulshale-nightly

case "${1:-run}" in
    status)
        for dir in $(ls -1d "$state"/*/ 2> /dev/null | sort | tail -n "${2:-3}"); do
            echo "== $(basename "$dir")"
            cat "$dir/summary.md" 2> /dev/null || echo "(no summary yet: still running?)"
        done
        exit 0
        ;;
    run) ;;
    *)
        echo "usage: soulshale-nightly [run | status [<count>]]" >&2
        exit 2
        ;;
esac

exec 9>> /run/soulshale-lock
flock -w 3600 9 || { echo "lock held for an hour by $(cat /run/soulshale-lock.owner)" >&2; exit 1; }
echo "soulshale-nightly since $(date -u '+%Y-%m-%d %H:%M UTC')" > /run/soulshale-lock.owner

git_work() {
    runuser -u soulshale-work -- git --git-dir="$work/repo.git" --work-tree="$work/src" "$@"
}
[ -d "$work/repo.git" ] || runuser -u soulshale-work -- git clone --quiet --bare "$repo" "$work/repo.git"
git_work fetch --quiet origin "+refs/heads/dev:refs/heads/dev" || { echo "cannot fetch dev" >&2; exit 1; }
# Scheduled runs use the newest green commit. A manual start tests exactly the fetched dev.
if [ -n "${CHECK_PLAN:-}" ]; then
    sha=${CHECK_SHA:?}
    [[ $sha =~ ^[0-9a-f]{40}$ && $CHECK_PLAN =~ ^[0-9a-f]{64}$ ]] || exit 2
    git_work merge-base --is-ancestor "$sha" refs/heads/dev || exit 1
elif [ -n "${TRIGGER_UNIT:-}" ]; then
    sha=$(curl -fsS -H 'Accept: application/vnd.github+json' \
        "$api/actions/workflows/ci.yml/runs?branch=dev&event=push&status=success&per_page=1" \
        | jq -r '.workflow_runs[0].head_sha // empty')
    [ -n "$sha" ] || { echo "no green dev commit found (GitHub API unavailable?)" >&2; exit 1; }
else
    sha=$(git_work rev-parse --verify 'refs/heads/dev^{commit}') || exit 1
fi
git_work reset --quiet --hard "$sha" || exit 1
git_work clean -qffdx -e /target || exit 1
[ "$(git_work rev-parse HEAD)" = "$sha" ] || exit 1
export CHECK_SHA=$sha
out=$state/$(date -u +%Y%m%d-%H%M)-${sha:0:7}
[ ! -e "$out" ] || exit 1
install -d -o soulshale-work -g soulshale-work "$out"
echo "$sha" > "$out/commit"
soulshale-work prune
cd "$work/src" || exit 1
runuser -u soulshale-work -- env HOME="$work" PATH="$work/.cargo/bin:/usr/bin:/bin" \
    JAVA_HOME=/usr/lib/jvm/java-25-openjdk-amd64 CARGO_INCREMENTAL=0 \
    bash scripts/testserver/nightly.sh "$out" "$sha" | soulshale-check-signals heavy
status=$?
ls -1d "$state"/*/ | sort | head -n -14 | xargs -r rm -rf
exit "$status"
EOF
# The JVMs of a step that sets no heap size (BuildTools, the decompiler, the extractors) size it
# from the memory limit of their cgroup: without one they see the Proxmox host's RAM, take up to
# 32 GiB and the kernel's OOM killer ended the whole run. The unit's limit leaves 1 GiB of the
# 6 GiB to the system; a step killed for memory fails alone (OOMPolicy=continue), the steps after
# it still run.
write_if_changed /etc/systemd/system/soulshale-nightly.service <<'EOF'
[Unit]
Description=Nightly heavy tests of dev (scripts/testserver/nightly.sh)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-nightly run
TimeoutStartSec=5h
MemoryMax=5G
MemorySwapMax=0
OOMPolicy=continue
EOF
write_if_changed /etc/systemd/system/soulshale-nightly.timer <<'EOF'
[Unit]
Description=Nightly heavy tests on soulshale-test2 (00:30-05:20 Europe/Berlin)
[Timer]
OnCalendar=*-*-* 00:30:00 Europe/Berlin
Persistent=false
[Install]
WantedBy=timers.target
EOF

echo "== continuous session replay (soulshale-replay-worker.timer, soulshale-replays, #392)"
write_if_changed /usr/local/bin/soulshale-replay-worker 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-replay-worker [run]
# (soulshale-replay-worker.timer, every 20 minutes): outside the nightly window (00:15-05:30
# Europe/Berlin) takes the lock without waiting (held: next time), puts the newest dev commit
# whose CI passed into /opt/soulshale-work/src (or the branch in /etc/soulshale-replay-worker.ref
# while that commit does not contain the branch yet; a deleted branch removes the file) and runs its scripts/testserver/replay-worker.sh
# at low CPU and IO priority: new recordings start for 25 minutes, a started one may finish
# up to the nightly window (two hours at most; a longer one continues in the next run).
# Installed by scripts/testserver/provision-test2.sh.
set -uo pipefail
api=https://api.github.com/repos/hthoene/soulshale
repo=https://github.com/hthoene/soulshale.git
work=/opt/soulshale-work
hhmm=$(TZ=Europe/Berlin date +%H%M)
if [ "$hhmm" -ge 0015 ] && [ "$hhmm" -lt 0530 ]; then
    echo "nightly window, next time"
    exit 0
fi
exec 9>> /run/soulshale-lock
flock -n 9 || { echo "lock held by $(cat /run/soulshale-lock.owner 2> /dev/null), next time"; exit 0; }
echo "soulshale-replay-worker since $(date -u '+%Y-%m-%d %H:%M UTC')" > /run/soulshale-lock.owner
now=$(date +%s)
end=$(TZ=Europe/Berlin date -d 'tomorrow 00:15' +%s)
[ "$(TZ=Europe/Berlin date +%H)" -ge 12 ] || end=$(TZ=Europe/Berlin date -d 'today 00:15' +%s)
[ "$end" -gt "$now" ] && [ $((end - now)) -le 7200 ] || end=$((now + 7200))

git_work() {
    runuser -u soulshale-work -- git --git-dir="$work/repo.git" --work-tree="$work/src" "$@"
}
[ -d "$work/repo.git" ] || runuser -u soulshale-work -- git clone --quiet --bare "$repo" "$work/repo.git"
git_work fetch --quiet origin "+refs/heads/dev:refs/heads/dev" || { echo "cannot fetch dev" >&2; exit 1; }
# Scheduled runs use the newest green commit. A manual start tests exactly the fetched dev.
if [ -n "${CHECK_PLAN:-}" ]; then
    sha=${CHECK_SHA:?}
    [[ $sha =~ ^[0-9a-f]{40}$ && $CHECK_PLAN =~ ^[0-9a-f]{64}$ ]] || exit 2
    git_work merge-base --is-ancestor "$sha" refs/heads/dev || exit 1
elif [ -n "${TRIGGER_UNIT:-}" ]; then
    sha=$(curl -fsS -H 'Accept: application/vnd.github+json' \
        "$api/actions/workflows/ci.yml/runs?branch=dev&event=push&status=success&per_page=1" \
        | jq -r '.workflow_runs[0].head_sha // empty')
    [ -n "$sha" ] || { echo "no green dev commit found (GitHub API unavailable?)" >&2; exit 1; }
else
    sha=$(git_work rev-parse --verify 'refs/heads/dev^{commit}') || exit 1
fi
if [ -z "${CHECK_PLAN:-}" ] && [ -s /etc/soulshale-replay-worker.ref ]; then
    ref=$(cat /etc/soulshale-replay-worker.ref)
    git_work ls-remote --exit-code --heads origin "$ref" > /dev/null
    case $? in
    2)
        # The branch was deleted (landed): dev from now on.
        echo "branch $ref no longer exists, replaying dev from now on"
        rm -f /etc/soulshale-replay-worker.ref
        ;;
    0)
        if git_work fetch --quiet origin "+refs/heads/$ref:refs/heads/$ref" \
            && ! git_work merge-base --is-ancestor "refs/heads/$ref" "$sha"; then
            sha=$(git_work rev-parse "refs/heads/$ref")
        fi
        ;;
    esac
fi
git_work reset --quiet --hard "$sha" || exit 1
git_work clean -qffdx -e /target || exit 1
[ "$(git_work rev-parse HEAD)" = "$sha" ] || exit 1
export CHECK_SHA=$sha
echo "replaying with ${sha:0:12}"
cd "$work/src" || exit 1
runuser -u soulshale-work -- env HOME="$work" PATH="$work/.cargo/bin:/usr/bin:/bin" \
    JAVA_HOME=/usr/lib/jvm/java-25-openjdk-amd64 CARGO_INCREMENTAL=0 \
    nice -n 19 ionice -c 3 bash scripts/testserver/replay-worker.sh "$work/recordings" 25 "$end" | soulshale-check-signals replays
EOF
write_if_changed /usr/local/bin/soulshale-replays 755 <<'EOF'
#!/usr/bin/env python3
"""The results of the continuous session replay (#392).

Usage: soulshale-replays [list [<count>] | divergences | cost | status]
  list         the newest replayed recordings (default 30) with their verdicts
  divergences  every recording with a divergence or a Soulshale failure: first divergence,
               the diverging segments and resyncs, the kept copy and its shrunk repros
  cost         replay time per minute of playtime, and whether the worker keeps up
  status       the timer, the lock and the newest runs
Installed by scripts/testserver/provision-test2.sh."""
import glob, json, os, subprocess, sys, time

STATE = "/opt/soulshale-work/recordings/state"
args = sys.argv[1:] or ["list"]


def results():
    out = []
    for p in glob.glob(os.path.join(STATE, "results", "*.json")):
        try:
            out.append(json.load(open(p)))
        except (OSError, ValueError):
            pass
    return sorted(out, key=lambda r: r.get("replayed") or "")


def clock(ticks):
    s = (ticks or 0) // 20
    return f"{s // 3600}:{s // 60 % 60:02}:{s % 60:02}"


if args[0] == "list":
    count = int(args[1]) if len(args) > 1 else 30
    print("| session | playtime | segments | resyncs | s/min | verdict |\n|---|---|---|---|---|---|")
    for r in results()[-count:]:
        verdict = (r.get("verdict") or "")[:120]
        mark = " (marked)" if r.get("marked") else ""
        print(f"| {r['session']}{mark} | {clock(r.get('playtime_ticks'))} | {r.get('segments', '')} "
              f"| {r.get('resyncs', '')} | {r.get('seconds_per_minute', '')} | {verdict} |")
elif args[0] == "divergences":
    for r in results():
        if not r.get("divergences"):
            continue
        print(f"== {r['session']}: {r.get('verdict')}")
        print(f"   playtime {clock(r.get('playtime_ticks'))}, kept in {r.get('kept')}")
        for l in r.get("results", []):
            if l.get("result") in ("diverges", "soulshale-error"):
                print(f"   segment {l['segment']} (from tick {l['start']}): {l['text']}")
        found = glob.glob(os.path.join(r.get("kept") or "/nonexistent", "replay", "found", "*.json"))
        for f in sorted(found):
            print(f"   repro {f}")
elif args[0] == "cost":
    rs = [r for r in results() if r.get("replayed_ticks")]
    play = sum(r["replayed_ticks"] for r in rs) / 1200
    secs = sum(r.get("replay_seconds") or 0 for r in rs)
    if not rs or play == 0:
        print("nothing replayed yet")
        sys.exit(0)
    per_min = secs / play
    print(f"{len(rs)} recordings, {play:.0f} minutes of playtime replayed in {secs / 60:.0f} minutes:"
          f" {per_min:.1f} s per minute of playtime (Vanilla and Soulshale, resyncs and shrinking)")
    # The recorded playtime per day: of the replayed recordings of the last 7 days.
    week = [r for r in rs if r["session"].split("/")[-1] >= time.strftime("%Y-%m-%d", time.gmtime(time.time() - 7 * 86400))]
    days = 7 if week else 1
    daily = sum(r["playtime_ticks"] for r in week) / 1200 / days
    needed = daily * per_min / 3600
    print(f"recorded (replayed of the last 7 days): {daily:.0f} minutes of playtime per day,"
          f" which takes {needed:.1f} h of replay per day; the worker has about 21 h a day")
    print("keeps up" if needed < 21 else "does NOT keep up")
elif args[0] == "status":
    subprocess.run(["systemctl", "--no-pager", "list-timers", "soulshale-replay-worker.timer"])
    subprocess.run(["systemctl", "--no-pager", "--lines=0", "status", "soulshale-replay-worker.service"])
    subprocess.run(["soulshale-lock", "status"])
    for p in sorted(glob.glob(os.path.join(STATE, "runs", "*.md")))[-3:]:
        print(f"== {os.path.basename(p)}")
        print(open(p).read().strip())
else:
    print(__doc__)
    sys.exit(2)
EOF
write_if_changed /etc/systemd/system/soulshale-replay-worker.service <<'EOF'
[Unit]
Description=Continuous session replay of the recordings of soulshale-test (#392)
After=network-online.target soulshale-nightly.service
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-replay-worker run
Nice=19
IOSchedulingClass=idle
CPUWeight=20
MemoryMax=5G
MemorySwapMax=0
OOMPolicy=continue
TimeoutStartSec=2h15min
EOF
write_if_changed /etc/systemd/system/soulshale-replay-worker.timer <<'EOF'
[Unit]
Description=Continuous session replay on soulshale-test2 every 20 minutes (not in the nightly window)
[Timer]
OnCalendar=*:05/20
Persistent=false
[Install]
WantedBy=timers.target
EOF

echo "== rcon (paper-rcon [--port <port>] <command>, password in /root/.paper-rcon)"
if [ ! -s /root/.paper-rcon ]; then
    (umask 077 && head -c 24 /dev/urandom | base64 | tr -d '/+=' > /root/.paper-rcon)
fi
rcon_password=$(cat /root/.paper-rcon)
write_if_changed /usr/local/bin/paper-rcon 755 <<'EOF'
#!/usr/bin/env python3
"""Sends one console command to a local Paper or Vanilla server via RCON.

Usage: paper-rcon [--port <port>] <command...>  (25575: Paper, 25578: Vanilla)
Installed by scripts/testserver/provision-test2.sh."""
import socket, struct, sys
args = sys.argv[1:]
port = 25575
if args[:1] == ["--port"]:
    port, args = int(args[1]), args[2:]
pw = open("/root/.paper-rcon").read().strip()
def pkt(i, t, body):
    b = body.encode() + b"\x00\x00"
    return struct.pack("<iii", len(b) + 8, i, t) + b
def recv(s):
    n = struct.unpack("<i", s.recv(4))[0]
    data = b""
    while len(data) < n:
        data += s.recv(n - len(data))
    i, t = struct.unpack("<ii", data[:8])
    return i, data[8:-2].decode(errors="replace")
s = socket.create_connection(("127.0.0.1", port), timeout=5)
s.sendall(pkt(1, 3, pw))
if recv(s)[0] == -1:
    sys.exit("RCON auth failed")
s.sendall(pkt(2, 2, " ".join(args)))
print(recv(s)[1])
EOF

# A reference server dir: jar link, EULA (accepted by the owner for this test machine) and the
# offline settings with RCON. $1 dir, $2 port, $3 RCON port.
reference_dir() {
    if [ ! -f "$1/server.properties" ]; then
        echo "eula=true" > "$1/eula.txt"
        printf 'server-port=%s\nonline-mode=false\nwhite-list=false\nenable-rcon=true\nrcon.port=%s\nrcon.password=%s\n' \
            "$2" "$3" "$rcon_password" > "$1/server.properties"
        chown minecraft:minecraft "$1/eula.txt" "$1/server.properties"
    fi
}

echo "== paper 26.3 (port 30000, on demand)"
install -d -o minecraft -g minecraft /opt/paper /opt/paper/plugins
fetch "/opt/paper/paper-${PAPER_VERSION}-${PAPER_BUILD}.jar" "$PAPER_URL" sha256 "$PAPER_SHA256"
ln -sfn "paper-${PAPER_VERSION}-${PAPER_BUILD}.jar" /opt/paper/paper.jar
reference_dir /opt/paper 30000 25575
write_if_changed /etc/systemd/system/paper.service <<'EOF'
[Unit]
Description=Paper 26.3 (offline mode, port 30000, on demand: stop it afterwards)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/paper
ExecStart=/usr/bin/java -Xms512M -Xmx2G -jar paper.jar --nogui
LimitNOFILE=65536
SuccessExitStatus=143
EOF

echo "== vanilla 26.4 (port 30900, on demand)"
install -d -o minecraft -g minecraft /opt/vanilla
fetch "/opt/vanilla/server-$VANILLA_VERSION.jar" \
    "https://piston-data.mojang.com/v1/objects/$VANILLA_SHA1/server.jar" sha1 "$VANILLA_SHA1"
ln -sfn "server-$VANILLA_VERSION.jar" /opt/vanilla/server.jar
reference_dir /opt/vanilla 30900 25578
write_if_changed /etc/systemd/system/vanilla.service <<'EOF'
[Unit]
Description=Vanilla 26.4 (offline mode, port 30900, on demand: stop it afterwards)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/vanilla
ExecStart=/usr/bin/java -Xms512M -Xmx2G -jar server.jar --nogui
LimitNOFILE=65536
SuccessExitStatus=143
EOF

echo "== soulshale instances (ports 30001-30999)"
write_if_changed /etc/systemd/system/soulshale@.service <<'EOF'
[Unit]
Description=Soulshale experiment on port %i
After=network-online.target soulshale-console@%i.socket
Wants=network-online.target
Requires=soulshale-console@%i.socket

[Service]
User=soulshale
Group=soulshale
WorkingDirectory=/opt/soulshale/%i
ExecStart=/opt/soulshale/%i/soulshale
# Console commands: `soulshale-console <port> <command>` writes into this FIFO.
Sockets=soulshale-console@%i.socket
StandardInput=socket
StandardOutput=journal
StandardError=journal
Environment=RUST_BACKTRACE=1
Restart=on-failure
RestartSec=5
KillSignal=SIGTERM
TimeoutStopSec=60
LimitNOFILE=65536
MemoryMax=2G
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/opt/soulshale/%i

[Install]
WantedBy=multi-user.target
EOF
# The console of an instance (its stdin) is a FIFO that systemd keeps open, so it never ends.
write_if_changed /etc/systemd/system/soulshale-console@.socket <<'EOF'
[Unit]
Description=Console FIFO of Soulshale instance %i
[Socket]
ListenFIFO=/run/soulshale-console/%i
SocketMode=0600
RemoveOnStop=true
Service=soulshale@%i.service
EOF
write_if_changed /usr/local/bin/soulshale-console 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-console <port> <command...>
# Runs a console command on a running Soulshale instance (e.g. `soulshale-console 30001 say hi`).
# Installed by scripts/testserver/provision-test2.sh.
set -euo pipefail
port=${1:?usage: soulshale-console <port> <command...>}
shift
fifo=/run/soulshale-console/$port
# No FIFO: an instance started before it existed. Never create a plain file in its place: the
# socket could then not start, nor the instance with it.
if ! systemctl is-active --quiet "soulshale@$port" || [ ! -p "$fifo" ]; then
    echo "soulshale@$port is not running with a console" >&2
    exit 1
fi
printf '%s\n' "$*" > "$fifo"
EOF
write_if_changed /usr/local/bin/soulshale-deploy 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-deploy <port> < soulshale-binary
# Installs the binary from stdin as /opt/soulshale/<port>/soulshale (offline mode, no whitelist:
# this server is internal only) and (re)starts soulshale@<port>.service. Instances are not
# enabled at boot: stop them when done (`cargo xtask testserver --host soulshale-test2 stop <port>`).
# Installed by scripts/testserver/provision-test2.sh.
set -euo pipefail
port=${1:?usage: soulshale-deploy <port> < binary}
if ! [[ "$port" =~ ^[0-9]+$ ]] || [ "$port" -lt 30001 ] || [ "$port" -gt 30999 ] || [ "$port" = 30900 ]; then
    echo "port must be 30001-30999 (30000 is Paper, 30900 Vanilla)" >&2
    exit 2
fi
dir=/opt/soulshale/$port
install -d -o soulshale -g soulshale "$dir"
tmp=$(mktemp -p "$dir" .soulshale.XXXXXX)
cat > "$tmp"
[ -s "$tmp" ] || { rm -f "$tmp"; echo "no binary on stdin" >&2; exit 2; }
chmod 755 "$tmp"
chown soulshale:soulshale "$tmp"
systemctl stop "soulshale@$port" 2> /dev/null || true
mv -f "$tmp" "$dir/soulshale"
props=$dir/server.properties
touch "$props"
set_prop() {
    if grep -q "^$1=" "$props"; then
        sed -i "s|^$1=.*|$1=$2|" "$props"
    else
        echo "$1=$2" >> "$props"
    fi
}
set_prop server-port "$port"
set_prop online-mode false
set_prop white-list false
# The Minecraft EULA is accepted for this test server.
echo "eula=true" > "$dir/eula.txt"
chown soulshale:soulshale "$props" "$dir/eula.txt"
systemctl restart "soulshale@$port"
sleep 1
systemctl --no-pager --lines=10 status "soulshale@$port" || true
EOF

echo "== disk guard (soulshale-disk-guard, #384)"
# Keeps the disk from filling up without deleting what a test needs: retention per kind of data,
# a cleanup from 80 % disk use (more from 90 %) and a list of what is never deleted, all in
# scripts/testserver/disk-guard.sh, which `cargo xtask testserver provision` passes as
# $SOULSHALE_DISK_GUARD_SCRIPT. Runs every 15 minutes; every deletion goes to
# /var/log/soulshale-disk-guard.log; `soulshale-disk-guard status` shows disk use and the last
# deletions, `soulshale-disk-guard keep <path>` protects a path for good.
if [ -n "${SOULSHALE_DISK_GUARD_SCRIPT:-}" ]; then
    printf '%s\n' "$SOULSHALE_DISK_GUARD_SCRIPT" | write_if_changed /usr/local/bin/soulshale-disk-guard 755
else
    echo "no SOULSHALE_DISK_GUARD_SCRIPT (run cargo xtask testserver provision): soulshale-disk-guard unchanged"
fi
echo "test2" | write_if_changed /etc/soulshale-disk-guard.role
install -d /var/lib/soulshale-disk-guard /etc/systemd/journald.conf.d
journald_changed=$(write_if_changed /etc/systemd/journald.conf.d/soulshale.conf <<'EOF'
[Journal]
SystemMaxUse=500M
SystemKeepFree=4G
EOF
)
if [ -n "$journald_changed" ]; then
    echo "$journald_changed"
    systemctl restart systemd-journald
fi
write_if_changed /etc/logrotate.d/soulshale-disk-guard <<'EOF'
/var/log/soulshale-disk-guard.log {
    monthly
    rotate 12
    compress
    missingok
    notifempty
}
EOF
write_if_changed /etc/systemd/system/soulshale-disk-guard.service <<'EOF'
[Unit]
Description=Keep the disk of the Soulshale test server from filling up (soulshale-disk-guard)

[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-disk-guard run
Nice=19
IOSchedulingClass=idle
EOF
write_if_changed /etc/systemd/system/soulshale-disk-guard.timer <<'EOF'
[Unit]
Description=Keep the disk of the Soulshale test server from filling up, every 15 minutes

[Timer]
OnBootSec=5min
OnCalendar=*:0/15
Persistent=true

[Install]
WantedBy=timers.target
EOF
systemctl daemon-reload
if [ -x /usr/local/bin/soulshale-disk-guard ]; then
    systemctl enable --quiet --now soulshale-disk-guard.timer
fi

systemctl daemon-reload
systemctl enable --now soulshale-nightly.timer > /dev/null
systemctl enable --now soulshale-replay-worker.timer > /dev/null
echo "== status probes (soulshale-status-probe, soulshale-signal)"
# The daily status report of soulshale-test (soulshale-status-report) reads the heavy nightly and
# the session replays here with soulshale-status-probe (scripts/testserver/status-probe.sh); its
# key ($SOULSHALE_STATUS_READER, fetched from soulshale-test by `cargo xtask testserver
# provision`) may run that probe and nothing else. soulshale-signal (scripts/testserver/signal.sh)
# sends nothing here unless /etc/soulshale/signal.env exists.
for tool in signal:SOULSHALE_SIGNAL_SCRIPT status-probe:SOULSHALE_STATUS_PROBE_SCRIPT; do
    var=${tool#*:}
    if [ -n "${!var:-}" ]; then
        printf '%s\n' "${!var}" | write_if_changed "/usr/local/bin/soulshale-${tool%%:*}" 755
    else
        echo "no $var (run cargo xtask testserver provision): soulshale-${tool%%:*} unchanged"
    fi
done
if [ -n "${SOULSHALE_STATUS_READER:-}" ]; then
    reader="restrict,command=\"/usr/local/bin/soulshale-status-probe\" $SOULSHALE_STATUS_READER"
    install -d -m 700 /root/.ssh
    touch /root/.ssh/authorized_keys
    if ! grep -qxF "$reader" /root/.ssh/authorized_keys; then
        sed -i '/ soulshale-status$/d' /root/.ssh/authorized_keys
        echo "$reader" >> /root/.ssh/authorized_keys
        echo "updated /root/.ssh/authorized_keys (status reader)"
    fi
fi

echo "== done"
systemctl --no-pager list-timers soulshale-nightly.timer | head -n 2
df -h / | tail -n 1
