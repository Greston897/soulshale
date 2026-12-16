#!/usr/bin/env bash
# Provisions the Soulshale test server (Ubuntu). Idempotent: safe to run again at any time.
# Run with `cargo xtask testserver provision` (pipes this script to `ssh <host> bash -s`).
#
# - Paper reference server on port 30000 (/opt/paper, paper.service, user minecraft).
# - Soulshale test servers on ports 30001-30999 (/opt/soulshale/<port>, soulshale@<port>.service,
#   user soulshale), deployed with `cargo xtask deploy` through /usr/local/bin/soulshale-deploy.
# - Benchmark instances (`cargo xtask loadtest` and `cargo xtask bench`), running only during a
#   run, all offline mode with the settings of `soulshale-bench props`: Soulshale on 30901 and,
#   taking turns on 30900, Paper (/opt/paper-loadtest), Vanilla (/opt/vanilla-loadtest),
#   Pumpkin (/opt/pumpkin-loadtest) and the proxies Velocity (/opt/velocity-loadtest) and
#   soulshale-proxy (/opt/soulshale/bench/proxy) in front of 30901. Controlled with
#   /usr/local/bin/soulshale-bench; every run pins them to a fixed hardware profile
#   (`soulshale-bench limit`: 4c8g or 1c1g) so results stay comparable when this machine changes.
# - Docker engine for `cargo xtask docker` (image builds over SSH).
# - soulshale-proxy on 30010 (/opt/soulshale-proxy, soulshale-proxy.service, deployed with
#   `ssh <host> soulshale-proxy-deploy < target/release-fast/soulshale-proxy`) in front of
#   Soulshale 30001, 30002 and 30040 (`/server plugins`) and a Paper with modern forwarding on
#   30011 (/opt/paper-proxy). Console: `soulshale-console proxy <command>`; a changed proxy.toml
#   is applied with `proxy reload`, never by a restart while players are online.
# - Bedrock players on UDP 30019: the Bedrock frontend of Soulshale 30001 (`[bedrock]` set by the
#   drop-in soulshale@30001.service.d/bedrock.conf), and on UDP 30020 the Bedrock frontend of
#   the proxy (`[bedrock]` in /opt/soulshale-proxy/proxy.toml).
# - soulshale-autodeploy (timer, every 30 minutes): downloads the CI build of the newest green dev
#   commit (nothing is compiled here) and deploys it to 30001, 30002, 30030, 30040, 30060, 30100 and
#   the proxy on 30010, with a chat announcement and rollback; log in /var/log/soulshale-autodeploy.log.
#   Skips a round while a benchmark holds the lock of `soulshale-bench lock`. Manual deploys of a
#   branch go to 30003-30099.
# - Load isolation: test.slice (MemoryMax 7G, lowest CPU/IO weight) holds all test, bot, replay
#   and measurement load; ad-hoc runs go through `soulshale-testrun`. 30100 and the free servers
#   (soulshale.slice) are protected with MemoryMin/MemoryLow, login sessions are capped at 3G.
#   Autodeploy restarts servers one after the other (settled, memory to spare) at :07 and :37.
# - Soulshale 30030: chunk generation test server (own world, flight allowed, all server-side
#   movement checks off so fast flying is never teleported back; drop-in chunk-test.conf).
# - Soulshale 30040: plugin test server (#192; own world, profile balanced, drop-in plugins.conf) with
#   the native example plugins and the Open Bukkit Layer (the release pinned in
#   openbukkit.txt), both updated by soulshale-autodeploy. Plugins are
#   added and removed with `soulshale-plugin 30040 add|remove|list`. No other instance has the layer.
# - Soulshale 30100: public server (#375; one world, reset every Monday 04:00 Berlin time, survival, difficulty
#   normal, no whitelist, 50 slots, profile vanilla, spawn protection 128, session recording,
#   daily backups kept 3 days; drop-in public.conf with tighter memory and CPU limits, no forced
#   creative mode).
# - Soulshale 30060: distant terrain test server (own world, profile balanced, no whitelist, drop-in
#   distant.conf) with the plugin soulshale-distant (Distant Horizons 3.4 clients) from each dev
#   build soulshale-autodeploy brings; pregenerate its spawn area with `/soulshale pregen`.
# - Join info on 30001, 30002, 30030, 30040, 30060 and 30100 (soulshale-join-notice@<port>): links,
#   version and dev commit, profile, hardware share (live use on 30100), distances, recording notice and
#   how to report bugs, in chat for every player who joins.
# - Plugins of the public server 30100: the packages of the voice chat (UDP 30100) and the
#   tab-list numbers (RAM, CPU in the footer), from each dev build soulshale-autodeploy brings.
# - Session recording on Soulshale 30001 and 30100 (drop-ins session-recording.conf and
#   public.conf, #152): every player session goes to /opt/soulshale/<port>/recordings/<start>/ for
#   `cargo xtask parity replay <port>:latest`; soulshale-disk-guard keeps them 7 days (near-empty
#   ones 1 day), at most 40 per server, fewer when the disk fills up, and never a marked one.
#   soulshale-test2 replays them at night (/srv/soulshale-recordings).
# - soulshale-disk-guard (timer, #384, all roles): retention and threshold cleanup of disposable
#   data (scripts/testserver/disk-guard.sh), journald capped at 500 MB.
# - soulshale-upstream-watch (timer, every 3 hours): new Minecraft versions and a beta/stable Paper
#   API of the targeted version as signals (scripts/upstream-watch.sh, state in /var/lib/soulshale-status).
# - soulshale-plugin-index (timer, Sundays 13:30 Berlin time): the Open Bukkit Layer's weekly
#   renewal of its top-500 plugin list and internals scan (its scripts/plugin-index-update.sh),
#   then every new or updated plugin started once on Paper and once on Soulshale (its
#   scripts/plugin-start-compare.sh); what changed and what fails only on Soulshale as signals.
# - soulshale-incidents (service): saves every crash and suspicious disconnect of the Soulshale
#   instances and the proxy as a bundle in /var/lib/soulshale-incidents (`soulshale-incidents
#   list|show`, `cargo xtask testserver incidents`).
# Only ports 30000-30999 are reachable by players.
#
# Role bench (SOULSHALE_TESTSERVER_ROLE=bench, `cargo xtask testserver --host soulshale-bench
# provision`, #186): the dedicated benchmark server with a public address. Only the parts the
# benchmarks need (packages, users, RCON helper, Soulshale units and deploy, the benchmark
# instances, the monitor and the forwarding secret), plus hardening: a firewall that allows only
# SSH and TCP/UDP 30000-30999, SSH with keys only, unattended security upgrades, no other
# services. Nothing runs there outside a benchmark. soulshale-bench-auto (timer, #232) runs the
# benchmark series of the newest green dev by itself at night (03:00-06:59 Europe/Berlin, #312)
# whenever the bench is free (see below).
# The same role also provisions the benchmark mini-PC soulshale-minipc (#437, an LXC container
# without a public address, reached by a reverse SSH tunnel): in a container the firewall is
# left to the host. SOULSHALE_BENCH_AUTO=off (set by xtask per host) installs soulshale-bench-auto
# but keeps its timer off: the nightly series runs on one benchmark machine only.
# And the A/B machine soulshale-bench2 (#1105, a VM with dedicated cores and a public address,
# only for before/after comparisons): SOULSHALE_BENCH_HARDENING=off (set by xtask for that host)
# leaves its SSH settings and firewall exactly as they are, the machine's owner manages them.
# On every bench machine the periodic timers (package updates, log rotation, trim, scrub) and the
# package update services give way to every benchmark (`soulshale-bench yield`).
set -euo pipefail
role=${SOULSHALE_TESTSERVER_ROLE:-test}
hardening=${SOULSHALE_BENCH_HARDENING:-on}
case $role in
    test | bench) ;;
    *) echo "unknown role $role (test, bench)" >&2; exit 2 ;;
esac

# Pinned by `cargo xtask bench pins` (the newest build of the pinned Minecraft version).
PAPER_VERSION=26.4
PAPER_BUILD=64
PAPER_CHANNEL=alpha
PAPER_SHA256=0836f9303b8a4e5b251c6029965f81447105d6123247a9e53ed9c212a47a6bea
PAPER_URL="https://fill-data.papermc.io/v1/objects/${PAPER_SHA256}/paper-${PAPER_VERSION}-${PAPER_BUILD}.jar"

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

echo "== packages"
export DEBIAN_FRONTEND=noninteractive
# A fresh cloud machine upgrades its packages on first boot: wait until that holds no apt lock.
if [ "$role" = bench ] && command -v cloud-init > /dev/null; then
    cloud-init status --wait > /dev/null || true
fi
missing=()
for pkg in openjdk-25-jre-headless openjdk-25-jdk-headless curl rsync jq python3 git build-essential zstd; do
    dpkg -s "$pkg" > /dev/null 2>&1 || missing+=("$pkg")
done
if [ ${#missing[@]} -gt 0 ]; then
    apt-get update -q
    apt-get install -y -q "${missing[@]}"
fi

if [ "$role" = bench ] && [ "$hardening" = off ]; then
    echo "== security upgrades (SSH settings and firewall left to the machine's owner)"
    if ! dpkg -s unattended-upgrades > /dev/null 2>&1; then
        apt-get update -q
        apt-get install -y -q unattended-upgrades
    fi
elif [ "$role" = bench ]; then
    echo "== hardening (public address: firewall, SSH keys only, security upgrades)"
    missing=()
    for pkg in ufw unattended-upgrades; do
        dpkg -s "$pkg" > /dev/null 2>&1 || missing+=("$pkg")
    done
    if [ ${#missing[@]} -gt 0 ]; then
        apt-get update -q
        apt-get install -y -q "${missing[@]}"
    fi
    # The first value sshd reads wins: this file sorts before the cloud image's settings.
    write_if_changed /etc/ssh/sshd_config.d/00-soulshale-hardening.conf <<'EOF'
# Installed by scripts/testserver/provision.sh (role bench): keys only.
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitRootLogin prohibit-password
PermitEmptyPasswords no
X11Forwarding no
EOF
    sshd -t
    systemctl reload ssh
fi
# A container (the mini-PC) has no address of its own on the internet: its host owns the firewall.
if [ "$role" = bench ] && [ "$hardening" = on ] && ! systemd-detect-virt -c -q; then
    ufw default deny incoming > /dev/null
    ufw default allow outgoing > /dev/null
    ufw allow 22/tcp > /dev/null
    ufw allow 30000:30999/tcp > /dev/null
    ufw allow 30000:30999/udp > /dev/null
    ufw --force enable > /dev/null
fi
if [ "$role" = bench ]; then
    write_if_changed /etc/apt/apt.conf.d/20auto-upgrades <<'EOF'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
APT::Periodic::AutocleanInterval "7";
EOF
    # Package updates at a fixed time of day, never during the nightly benchmark (02:00 UTC).
    for timer in apt-daily apt-daily-upgrade; do
        install -d "/etc/systemd/system/$timer.timer.d"
        write_if_changed "/etc/systemd/system/$timer.timer.d/soulshale.conf" <<EOF
[Timer]
OnCalendar=
OnCalendar=*-*-* $([ "$timer" = apt-daily ] && echo 10:00 || echo 10:30)
RandomizedDelaySec=0
EOF
    done
    # No services besides SSH and the benchmark instances; nothing that wakes up during a run.
    for unit in snapd.service snapd.socket snapd.seeded.service ModemManager.service \
        fwupd.service fwupd-refresh.timer udisks2.service multipathd.service multipathd.socket \
        motd-news.timer; do
        if systemctl list-unit-files "$unit" > /dev/null 2>&1; then
            systemctl disable --now --quiet "$unit" 2> /dev/null || true
            systemctl mask --quiet "$unit" 2> /dev/null || true
        fi
    done
    systemctl daemon-reload
    # The servers and scripts print and parse numbers with a decimal point: services and logins
    # run in the C locale, as on the cloud images (a German image wrote decimal commas).
    if ! grep -qx 'LANG=C.UTF-8' /etc/default/locale 2> /dev/null; then
        printf 'LANG=C.UTF-8\n' > /etc/default/locale
        systemctl daemon-reexec
        echo "updated /etc/default/locale"
    fi
    # Periodic work that would wake up during a run stops for the run and catches up after it
    # (`soulshale-bench yield` and `resume`): only units this machine has.
    install -d /etc/soulshale-bench.yield.d
    quiet=()
    for unit in apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service \
        logrotate.timer man-db.timer fstrim.timer e2scrub_all.timer dpkg-db-backup.timer \
        systemd-tmpfiles-clean.timer; do
        [ "$(systemctl show -P LoadState "$unit" 2> /dev/null)" = loaded ] && quiet+=("$unit")
    done
    printf '%s\n' "# Installed by scripts/testserver/provision.sh (role bench)." "${quiet[@]}" \
        | write_if_changed /etc/soulshale-bench.yield.d/periodic
fi

# Docker engine with buildx: `cargo xtask docker` builds the image here over SSH.
if [ "$role" = test ]; then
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
fi

echo "== users"
id minecraft > /dev/null 2>&1 || useradd --system --home-dir /opt/paper --create-home --shell /usr/sbin/nologin minecraft
id soulshale > /dev/null 2>&1 || useradd --system --home-dir /opt/soulshale --create-home --shell /usr/sbin/nologin soulshale
install -d -o soulshale -g soulshale /opt/soulshale

# Players who are whitelisted and OP level 4 on every test server. Paper's whitelist.json and
# ops.json are the source; soulshale-deploy copies both into every Soulshale instance.
# "creative": always in creative mode on every test server (see testserver-creative below).
players='[
  {"uuid": "d97211d5-1155-4faa-95db-7ddec775418c", "name": "de_hannes"},
  {"uuid": "997ddb16-a31a-43b1-8f10-dac13d1f6af6", "name": "Looxtastisch", "creative": true},
  {"uuid": "759689da-4bf5-4370-8f27-08382b24bb63", "name": "Tiegertropfen119", "creative": true},
  {"uuid": "57c2aa2f-d04a-4e8f-9e49-9e85adb3cef3", "name": "MobilGame06"},
  {"uuid": "00000000-0000-0000-0009-01f0d0488531", "name": ".Hannes7589"}
]'
install -d /etc/soulshale-test
echo "$players" | jq '[.[] | select(.creative) | {uuid, name}]' \
    | write_if_changed /etc/soulshale-test/creative-players.json

echo "== rcon (paper-rcon [--port <port>] <command>, password in /root/.paper-rcon)"
if [ ! -s /root/.paper-rcon ]; then
    (umask 077 && head -c 24 /dev/urandom | base64 | tr -d '/+=' > /root/.paper-rcon)
fi
rcon_password=$(cat /root/.paper-rcon)
write_if_changed /usr/local/bin/paper-rcon 755 <<'EOF'
#!/usr/bin/env python3
"""Sends one console command to a local Paper server via RCON.

Usage: paper-rcon [--port <port>] <command...>  (25575: reference server, 25576: load test)
Installed by scripts/testserver/provision.sh."""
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

echo "== shown versions (soulshale-motd: MOTDs rendered from the running build's Minecraft version)"
write_if_changed /usr/local/bin/soulshale-motd 755 <<'EOF'
#!/usr/bin/env bash
# Keeps every Minecraft version that players or visitors see equal to the version of the build
# that runs. A server whose MOTD names its version has <dir>/motd.template: the MOTD as written
# in server.properties, with {mc} where the version goes. Nobody writes a version by hand.
#   soulshale-motd version <dir> [<program>]  the Minecraft version of a Soulshale binary or of
#                                            Paper (paper.jar), default the server in <dir>
#   soulshale-motd render <dir> [<program>]   writes motd= from the template (no template: nothing)
#   soulshale-motd fix                        renders every template from the running programs
#   soulshale-motd check                      lists every shown version that differs from the
#                                            build it belongs to; exit 1 if there is one
# soulshale-deploy renders when it installs a binary, the public server's updater before it
# hands over, soulshale-autodeploy runs fix and check every round (ALERT in its log and the
# journal). Installed by scripts/testserver/provision.sh.
set -uo pipefail
# Directories of servers with a server.properties that players see.
dirs() {
    ls -d /opt/soulshale/[0-9]*/ /opt/soulbot-watch/server/ /opt/paper/ /opt/paper-proxy/ \
        2> /dev/null | sed 's|/$||'
}
# Further texts players or visitors see (chat, tab list, dashboard, proxy MOTD); a version in
# them must be the public server's.
texts=(/usr/local/bin/soulshale-public-welcome
    /usr/local/bin/soulshale-join-notice /opt/soulshale-dashboard/index.html
    /opt/soulshale-proxy/proxy.toml)
# A version as written after "Minecraft", "MC" or "Paper".
shown='(Minecraft|MC|Paper)[ :]+[0-9]+\.[0-9]+(\.[0-9]+)?(-(pre|rc)-?[0-9]+)?'

version() { # <dir> [<program>]
    local prog=${2:-}
    if [ -z "$prog" ]; then
        if [ -f "$1/soulshale" ]; then prog=$1/soulshale; else prog=$1/paper.jar; fi
    fi
    case $prog in
        *.jar) readlink -f "$prog" | sed -nE 's,.*/paper-([0-9][^-]*(-(pre|rc)-?[0-9]+)?)-[0-9]+\.jar$,\1,p' ;;
        *) timeout 20 "$prog" --version 2> /dev/null | sed -nE '1s/.*\(Minecraft ([^,)]+).*/\1/p' ;;
    esac
}
render() { # <dir> [<program>]
    local dir=$1 tpl mc line props=$1/server.properties
    [ -f "$dir/motd.template" ] && [ -f "$props" ] || return 0
    # Not installed yet: the deploy renders it.
    [ -e "${2:-$dir/soulshale}" ] || [ -e "$dir/paper.jar" ] || return 0
    mc=$(version "$dir" "${2:-}")
    [ -n "$mc" ] || { echo "soulshale-motd: no Minecraft version for $dir" >&2; return 1; }
    tpl=$(head -n 1 "$dir/motd.template")
    line="motd=${tpl//\{mc\}/$mc}"
    grep -qxF -- "$line" "$props" && return 0
    # Rewritten in place, so the file keeps its owner and mode.
    { grep -v '^motd=' "$props"; printf '%s\n' "$line"; } > "$props.motd.tmp" \
        && cat "$props.motd.tmp" > "$props"
    rm -f "$props.motd.tmp"
    echo "soulshale-motd: $dir shows Minecraft $mc"
}
check() {
    local dir mc v f ref bad=0
    for dir in $(dirs); do
        mc=$(version "$dir")
        [ -n "$mc" ] || continue
        if [ -f "$dir/motd.template" ] && ! grep -q '{mc}' "$dir/motd.template"; then
            echo "$dir/motd.template has no {mc}"
            bad=1
        fi
        for v in $(grep -E '^motd=' "$dir/server.properties" 2> /dev/null | grep -oE "$shown" |
            grep -oE '[0-9][^ ]*$'); do
            [ "$v" = "$mc" ] || { echo "$dir: MOTD shows $v, the server runs Minecraft $mc"; bad=1; }
        done
    done
    ref=$(version /opt/soulshale/30100)
    if [ -n "$ref" ]; then
        for f in "${texts[@]}"; do
            [ -f "$f" ] || continue
            for v in $(grep -oE "$shown" "$f" | grep -oE '[0-9][^ ]*$' | sort -u); do
                [ "$v" = "$ref" ] || { echo "$f: shows $v, the public server runs Minecraft $ref"; bad=1; }
            done
        done
    fi
    return $bad
}

case ${1:-} in
    version) version "${2:?usage: soulshale-motd version <dir> [<program>]}" "${3:-}" ;;
    render) render "${2:?usage: soulshale-motd render <dir> [<program>]}" "${3:-}" ;;
    fix)
        rc=0
        for dir in $(dirs); do render "$dir" || rc=1; done
        exit $rc
        ;;
    check) check ;;
    *)
        echo "usage: soulshale-motd version|render <dir> [<program>] | fix | check" >&2
        exit 2
        ;;
esac
EOF

echo "== paper (reference server, port 30000)"
install -d -o minecraft -g minecraft /opt/paper
jar="/opt/paper/paper-${PAPER_VERSION}-${PAPER_BUILD}.jar"
if [ ! -f "$jar" ]; then
    curl -fsSL -o "$jar.part" "$PAPER_URL"
    echo "${PAPER_SHA256}  $jar.part" | sha256sum -c -
    mv "$jar.part" "$jar"
    chown minecraft:minecraft "$jar"
fi
ln -sfn "$(basename "$jar")" /opt/paper/paper.jar
# The build's release channel next to it: `soulshale-bench jar paper` reports it with the build.
echo "$PAPER_CHANNEL" | write_if_changed "${jar%.jar}.channel" > /dev/null
chown -h minecraft:minecraft /opt/paper/paper.jar
if [ ! -f /opt/paper/server.properties ]; then
    # Fresh install: the owner accepted the Minecraft EULA for this test machine.
    echo "eula=true" > /opt/paper/eula.txt
    printf 'server-port=30000\nonline-mode=true\nwhite-list=true\n' > /opt/paper/server.properties
    printf 'enable-rcon=true\nrcon.port=25575\nrcon.password=%s\n' "$rcon_password" \
        >> /opt/paper/server.properties
    echo "$players" | jq '[.[] | {uuid, name}]' > /opt/paper/whitelist.json
    echo "$players" | jq '[.[] | {uuid, name, level: 4, bypassesPlayerLimit: false}]' \
        > /opt/paper/ops.json
    chown minecraft:minecraft /opt/paper/eula.txt /opt/paper/server.properties /opt/paper/*.json
fi
# The MOTD names the Paper build's Minecraft version (soulshale-motd), shown after its next restart.
write_if_changed /opt/paper/motd.template <<'EOF'
Soulshale test\: Paper {mc}
EOF
soulshale-motd render /opt/paper
write_if_changed /etc/systemd/system/paper.service <<'EOF'
[Unit]
Description=Paper Minecraft server (test)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/paper
ExecStart=/usr/bin/java -Xms1G -Xmx4G -jar paper.jar --nogui
Restart=always
RestartSec=5
[Install]
WantedBy=multi-user.target
EOF

echo "== soulshale (test servers, ports 30001-30999)"
write_if_changed /etc/systemd/system/soulshale@.service <<'EOF'
[Unit]
Description=Soulshale test server on port %i
After=network-online.target soulshale-console@%i.socket
Wants=network-online.target
Requires=soulshale-console@%i.socket

[Service]
User=soulshale
Group=soulshale
WorkingDirectory=/opt/soulshale/%i
ExecStartPre=-/usr/local/bin/testserver-creative soulshale /opt/soulshale/%i
ExecStart=/opt/soulshale/%i/soulshale
# The rule profile is explicit, not the binary's default (balanced, #319); an instance's drop-in
# overrides it (30040: balanced; the bench start: its profile argument).
Environment=SOULSHALE_PROFILE=vanilla
# Console commands: `soulshale-console <port> <command>` writes into this FIFO.
Sockets=soulshale-console@%i.socket
StandardInput=socket
StandardOutput=journal
StandardError=journal
Environment=RUST_BACKTRACE=1
Restart=always
RestartSec=5
KillSignal=SIGTERM
TimeoutStopSec=60
LimitNOFILE=65536
MemoryMax=3G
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
# Runs a console command on a running Soulshale instance (e.g. `soulshale-console 30001 say hi`);
# `proxy` as port: on soulshale-proxy (e.g. `soulshale-console proxy proxy reload`).
# Installed by scripts/testserver/provision.sh.
set -euo pipefail
port=${1:?usage: soulshale-console <port> <command...>}
shift
fifo=/run/soulshale-console/$port
unit=soulshale@$port
[ "$port" = proxy ] && unit=soulshale-proxy
# No FIFO: an instance started before it existed. Never create a plain file in its place: the
# socket could then not start, nor the instance with it.
if ! systemctl is-active --quiet "$unit" || [ ! -p "$fifo" ]; then
    echo "$unit is not running with a console" >&2
    exit 1
fi
printf '%s\n' "$*" > "$fifo"
EOF

echo "== creative players (/etc/soulshale-test/creative-players.json)"
write_if_changed /usr/local/bin/testserver-creative 755 <<'EOF'
#!/usr/bin/env python3
"""Keeps the players in /etc/soulshale-test/creative-players.json in creative mode.

Usage: testserver-creative paper [<rcon port>] (Paper timer: gamemode creative for online ones)
       testserver-creative soulshale <dir>    (Soulshale: player data, before the instance starts
                                              and whenever the server writes player data)
Installed by scripts/testserver/provision.sh."""
import gzip, json, os, re, struct, subprocess, sys

players = json.load(open("/etc/soulshale-test/creative-players.json"))

def paper(port):
    rcon = ["paper-rcon"] + (["--port", port] if port else [])
    online = subprocess.run(rcon + ["list"], capture_output=True, text=True).stdout
    names = {n.strip() for n in online.partition(":")[2].split(",") if n.strip()}
    for p in players:
        if p["name"] in names:
            subprocess.run(rcon + ["gamemode", "creative", p["name"]], capture_output=True)

# Minimal NBT reader and writer: tags as (type, value).
def read_tag(b, i, t):
    fixed = {1: ">b", 2: ">h", 3: ">i", 4: ">q", 5: ">f", 6: ">d"}
    if t in fixed:
        n = struct.calcsize(fixed[t])
        return struct.unpack_from(fixed[t], b, i)[0], i + n
    if t in (7, 11, 12):
        n = struct.unpack_from(">i", b, i)[0]
        f = {7: "b", 11: "i", 12: "q"}[t]
        size = struct.calcsize(f)
        return list(struct.unpack_from(">%d%s" % (n, f), b, i + 4)), i + 4 + n * size
    if t == 8:
        n = struct.unpack_from(">H", b, i)[0]
        return b[i + 2:i + 2 + n], i + 2 + n
    if t == 9:
        et, n = struct.unpack_from(">bi", b, i)
        i += 5
        items = []
        for _ in range(n):
            v, i = read_tag(b, i, et)
            items.append(v)
        return (et, items), i
    if t == 10:
        c = {}
        while b[i] != 0:
            ct = b[i]
            n = struct.unpack_from(">H", b, i + 1)[0]
            name = b[i + 3:i + 3 + n]
            v, i = read_tag(b, i + 3 + n, ct)
            c[name] = (ct, v)
        return c, i + 1
    raise ValueError("bad tag type %d" % t)

def write_tag(t, v):
    fixed = {1: ">b", 2: ">h", 3: ">i", 4: ">q", 5: ">f", 6: ">d"}
    if t in fixed:
        return struct.pack(fixed[t], v)
    if t in (7, 11, 12):
        return struct.pack(">i%d%s" % (len(v), {7: "b", 11: "i", 12: "q"}[t]), len(v), *v)
    if t == 8:
        return struct.pack(">H", len(v)) + v
    if t == 9:
        et, items = v
        return struct.pack(">bi", et, len(items)) + b"".join(write_tag(et, x) for x in items)
    if t == 10:
        out = b""
        for name, (ct, cv) in v.items():
            out += struct.pack(">bH", ct, len(name)) + name + write_tag(ct, cv)
        return out + b"\x00"
    raise ValueError("bad tag type %d" % t)

def read_file(path):
    b = gzip.decompress(open(path, "rb").read())
    n = struct.unpack_from(">H", b, 1)[0]
    return read_tag(b, 3 + n, 10)[0]

def write_file(path, root):
    tmp = path + ".creative-tmp"
    with open(tmp, "wb") as f:
        f.write(gzip.compress(b"\x0a\x00\x00" + write_tag(10, root)))
    os.replace(tmp, path)

def soulshale(dir):
    props = open(os.path.join(dir, "server.properties")).read() if os.path.exists(
        os.path.join(dir, "server.properties")) else ""
    m = re.search(r"^level-name=(.*)$", props, re.M)
    world = os.path.join(dir, m.group(1).strip() if m else "world")
    if not os.path.exists(os.path.join(world, "level.dat")):
        return
    data = os.path.join(world, "players", "data")
    os.makedirs(data, exist_ok=True)
    for p in players:
        path = os.path.join(data, p["uuid"] + ".dat")
        if os.path.exists(path):
            root = read_file(path)
            if root.get(b"playerGameType") == (3, 1):
                continue
        else:
            # Never joined: a new player at the world spawn, like the server would place it.
            spawn = read_file(os.path.join(world, "level.dat"))[b"Data"][1].get(b"spawn", (10, {}))[1]
            x, y, z = spawn.get(b"pos", (11, [0, 64, 0]))[1]
            yaw = spawn.get(b"yaw", (5, 0.0))[1]
            root = {
                b"Pos": (9, (6, [x + 0.5, float(y), z + 0.5])),
                b"Rotation": (9, (5, [yaw, 0.0])),
                b"Dimension": (8, b"minecraft:overworld"),
            }
        root[b"playerGameType"] = (3, 1)
        write_file(path, root)
        print("creative:", p["name"], path)

if sys.argv[1:2] == ["paper"] and len(sys.argv) <= 3:
    paper(sys.argv[2] if len(sys.argv) == 3 else None)
elif sys.argv[1:2] == ["soulshale"] and len(sys.argv) == 3:
    soulshale(sys.argv[2])
else:
    sys.exit(__doc__)
EOF
write_if_changed /etc/systemd/system/paper-creative.service <<'EOF'
[Unit]
Description=Keep the creative test players in creative mode on Paper (testserver-creative)
[Service]
Type=oneshot
ExecStart=/usr/local/bin/testserver-creative paper
ExecStart=-/usr/local/bin/testserver-creative paper 25577
EOF
write_if_changed /etc/systemd/system/paper-creative.timer <<'EOF'
[Unit]
Description=Run paper-creative.service every 15 seconds
[Timer]
OnBootSec=30
OnUnitActiveSec=15
AccuracySec=1
[Install]
WantedBy=timers.target
EOF
# Soulshale overwrites a player's data when they leave: put creative back right after each write.
write_if_changed /etc/systemd/system/soulshale-creative@.path <<'EOF'
[Unit]
Description=Watch the player data of Soulshale instance %i for creative test players
[Path]
PathChanged=/opt/soulshale/%i/world/players/data
[Install]
WantedBy=multi-user.target
EOF
write_if_changed /etc/systemd/system/soulshale-creative@.service <<'EOF'
[Unit]
Description=Keep the creative test players in creative mode on Soulshale instance %i
[Service]
Type=oneshot
User=soulshale
Group=soulshale
ExecStart=/usr/local/bin/testserver-creative soulshale /opt/soulshale/%i
EOF

write_if_changed /usr/local/bin/soulshale-deploy 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-deploy <port> < soulshale-binary
# Installs the binary from stdin as /opt/soulshale/<port>/soulshale, writes the Vanilla keys
# this test setup needs into server.properties, copies Paper's whitelist and ops and (re)starts
# soulshale@<port>.service. Port 30901 is the load test instance: offline mode without
# whitelist, started but not enabled (`cargo xtask loadtest` stops it after the run).
# 30001, 30002, 30030, 30040, 30060 and 30100 belong to soulshale-autodeploy (newest green dev), which
# sets SOULSHALE_DEPLOY_AUTO=1 and the MOTD in SOULSHALE_DEPLOY_MOTD. 30100 is public: no
# whitelist and no forced creative mode.
# Installed by scripts/testserver/provision.sh.
set -euo pipefail
port=${1:?usage: soulshale-deploy <port> < binary}
if ! [[ "$port" =~ ^[0-9]+$ ]] || [ "$port" -lt 30001 ] || [ "$port" -gt 30999 ]; then
    echo "port must be 30001-30999 (30000 is Paper)" >&2
    exit 2
fi
if [[ " 30001 30002 30030 30040 30060 30100 " == *" $port "* ]] && [ "${SOULSHALE_DEPLOY_AUTO:-}" != 1 ]; then
    echo "30001, 30002, 30030, 30040, 30060 and 30100 run the newest green dev (soulshale-autodeploy): land on dev instead," >&2
    echo "or test a branch on a port in 30003-30099 and stop it afterwards" >&2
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
if [ "$port" = 30901 ]; then
    # The shared benchmark settings (seed, offline mode, distances), like the references.
    soulshale-bench props soulshale
    rm -f "$dir/tick.log"
elif [ "$port" = 30100 ] || [ "$port" = 30060 ]; then
    # The public test server and the distant terrain test server: everyone may join.
    set_prop online-mode true
    set_prop white-list false
    set_prop enforce-whitelist false
else
    set_prop online-mode true
    set_prop white-list true
fi
if [ -n "${SOULSHALE_DEPLOY_MOTD:-}" ]; then
    set_prop motd "$SOULSHALE_DEPLOY_MOTD"
fi
# A server whose MOTD names its version (motd.template) shows this binary's.
soulshale-motd render "$dir" || true
# The Minecraft EULA is accepted for this test server.
echo "eula=true" > "$dir/eula.txt"
# The public server (30100) keeps its own operator list (only its admins).
ops_files="whitelist.json ops.json"; [ "$port" = 30100 ] && ops_files=whitelist.json
for f in $ops_files; do
    if [ -f "/opt/paper/$f" ]; then
        cp "/opt/paper/$f" "$dir/$f"
    fi
done
chown soulshale:soulshale "$props" "$dir/eula.txt" "$dir"/*.json 2> /dev/null || true

if [ "$port" = 30901 ]; then
    systemctl restart "soulshale@$port"
    exit 0
fi
if [ "$port" = 30100 ]; then
    systemctl enable --quiet "soulshale@$port"
else
    systemctl enable --quiet "soulshale@$port" "soulshale-creative@$port.path"
    systemctl start "soulshale-creative@$port.path"
fi
systemctl restart "soulshale@$port"
sleep 1
systemctl --no-pager --lines=10 status "soulshale@$port" || true
EOF

echo "== benchmark instances (xtask loadtest and bench; running only during a run)"
# Soulshale on 30901; the references take turns on 30900: Paper (paper-loadtest), Vanilla
# (vanilla-loadtest), Pumpkin (pumpkin-loadtest), and as proxies in front of 30901 Velocity
# (velocity-loadtest) and soulshale-proxy (soulshale-proxy-loadtest). All share the settings of
# `soulshale-bench props` (same seed, world type, difficulty and distances).
# The pinned Minecraft version (data/vanilla/version.toml), passed in by `cargo xtask testserver
# provision`: the Vanilla server never lags behind the version the bots speak.
VANILLA_VERSION=${SOULSHALE_VANILLA_VERSION:?run through cargo xtask testserver provision}
VANILLA_SHA1=${SOULSHALE_VANILLA_SHA1:?run through cargo xtask testserver provision}
# Release tag and its commit; `cargo xtask bench` reads both into the published results.
PUMPKIN_TAG="0.2.2+26.3-26.60"
PUMPKIN_COMMIT=eda69440e6369c5f8a05c3f69fc809c40dab93a6
PUMPKIN_SHA256=3755df414cdece664223388a93421c5c674682f5b9264387416b8a9074cd8d59
VELOCITY_JAR=velocity-4.4.1-1.jar
VELOCITY_SHA256=b42e65870c967e066c4ec464fcebfa115658facb676e0cce6077116b094e0b78
FOLIA_JAR=folia-26.3-30.jar
FOLIA_SHA256=a49e498c4973edbd1aaac2ca72da72e06ad8d423842f6a9595fab60e33f07cab
CHUNKY_JAR=Chunky-Paper-1.5.66.jar
CHUNKY_URL=https://cdn.modrinth.com/data/fALzjamp/versions/RBuKjN4k/Chunky-Paper-1.5.66.jar
CHUNKY_SHA512=c67b14569b8624d8d4ca550f0a064703e144d388073b4c34a913c3bd34ea39351bef504542101d7f85b499b4de95c24d027a62ee64aad3f9a7051ae4bec80c52

# Downloads $2 to $1 unless present and checks it with `<tool>sum -c` ($3: tool, $4: hash).
fetch() {
    local target=$1 url=$2 tool=$3 hash=$4
    # A present file counts only with the pinned hash (a pin that changed under the same name).
    [ -f "$target" ] && echo "$hash  $target" | "${tool}sum" -c --quiet - > /dev/null 2>&1 && return 0
    curl -fsSL -o "$target.part" "$url"
    echo "$hash  $target.part" | "${tool}sum" -c -
    mv "$target.part" "$target"
}

install -d /etc/systemd/system/soulshale@30901.service.d
write_if_changed /etc/systemd/system/soulshale@30901.service.d/loadtest.conf <<'EOF'
[Service]
# Tick durations for `cargo xtask loadtest`; the same memory limit as the Paper instance's heap.
Environment=SOULSHALE_TICK_LOG=tick.log
# Accepts the benchmark proxies (modern forwarding) and still direct connections.
EnvironmentFile=/etc/soulshale-test/proxy-backend.env
MemoryMax=6G
Restart=no
EOF
install -d -o soulshale -g soulshale /opt/soulshale/bench /opt/soulshale/bench/bin /opt/soulshale/bench/results

install -d -o minecraft -g minecraft /opt/paper-loadtest /opt/paper-loadtest/plugins
ln -sfn "$jar" /opt/paper-loadtest/paper.jar
# All bots connect from one address: no per-address connection throttle.
if [ -f /opt/paper-loadtest/bukkit.yml ]; then
    sed -i 's/^\(\s*connection-throttle:\).*/\1 -1/' /opt/paper-loadtest/bukkit.yml
else
    printf 'settings:\n  connection-throttle: -1\n' > /opt/paper-loadtest/bukkit.yml
fi
# Paper saves bukkit.yml at startup: it must belong to the server's user.
chown minecraft:minecraft /opt/paper-loadtest/bukkit.yml
# The load test world was flat before the suite (#71): start over with the shared seed.
if grep -q '^level-type=minecraft\\\?:flat' /opt/paper-loadtest/server.properties 2> /dev/null; then
    rm -rf /opt/paper-loadtest/world*
fi
fetch "/opt/soulshale/bench/$CHUNKY_JAR" "$CHUNKY_URL" sha512 "$CHUNKY_SHA512"
write_if_changed /etc/systemd/system/paper-loadtest.service <<'EOF'
[Unit]
Description=Paper benchmark reference (offline mode, port 30900, only during xtask loadtest/bench)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/paper-loadtest
ExecStart=/usr/bin/java -Xms1G -Xmx6G -jar paper.jar --nogui
LimitNOFILE=65536
SuccessExitStatus=143
EOF

# Folia (regionised multithreading, internal comparisons only) with the Paper settings; its
# tick threads (threaded-regions.threads) come from `soulshale-bench folia-threads`.
install -d -o minecraft -g minecraft /opt/folia-loadtest
fetch "/opt/folia-loadtest/$FOLIA_JAR" \
    "https://fill-data.papermc.io/v1/objects/$FOLIA_SHA256/$FOLIA_JAR" sha256 "$FOLIA_SHA256"
ln -sfn "$FOLIA_JAR" /opt/folia-loadtest/folia.jar
if [ -f /opt/folia-loadtest/bukkit.yml ]; then
    sed -i 's/^\(\s*connection-throttle:\).*/\1 -1/' /opt/folia-loadtest/bukkit.yml
else
    printf 'settings:\n  connection-throttle: -1\n' > /opt/folia-loadtest/bukkit.yml
fi
chown -R minecraft:minecraft /opt/folia-loadtest
write_if_changed /etc/systemd/system/folia-loadtest.service <<'EOF'
[Unit]
Description=Folia benchmark reference (offline mode, port 30900, only during xtask loadtest)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/folia-loadtest
ExecStart=/usr/bin/java -Xms1G -Xmx6G -jar folia.jar --nogui
LimitNOFILE=65536
SuccessExitStatus=143
EOF

install -d -o minecraft -g minecraft /opt/vanilla-loadtest
fetch "/opt/vanilla-loadtest/server-$VANILLA_VERSION.jar" \
    "https://piston-data.mojang.com/v1/objects/$VANILLA_SHA1/server.jar" sha1 "$VANILLA_SHA1"
ln -sfn "server-$VANILLA_VERSION.jar" /opt/vanilla-loadtest/server.jar
write_if_changed /etc/systemd/system/vanilla-loadtest.service <<'EOF'
[Unit]
Description=Vanilla benchmark reference (offline mode, port 30900, only during xtask bench)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/vanilla-loadtest
ExecStart=/usr/bin/java -Xms1G -Xmx6G -jar server.jar --nogui
LimitNOFILE=65536
SuccessExitStatus=143
EOF

install -d -o minecraft -g minecraft /opt/pumpkin-loadtest
fetch "/opt/pumpkin-loadtest/pumpkin-$PUMPKIN_TAG" \
    "https://github.com/Pumpkin-MC/Pumpkin/releases/download/${PUMPKIN_TAG/+/%2B}/pumpkin-X64-Linux" \
    sha256 "$PUMPKIN_SHA256"
chmod 755 "/opt/pumpkin-loadtest/pumpkin-$PUMPKIN_TAG"
ln -sfn "pumpkin-$PUMPKIN_TAG" /opt/pumpkin-loadtest/pumpkin
# Pumpkin's defaults with the benchmark settings (seed, port, offline, distances, peaceful), no
# Bedrock listener, no telemetry and no update check.
write_if_changed /opt/pumpkin-loadtest/pumpkin.toml <<'EOF'
seed = "-578941029922802438"
default_difficulty = "Peaceful"
op_permission_level = 4
allow_nether = true
allow_end = true
hardcore = false
tps = 20.0
default_gamemode = "Survival"
force_gamemode = false
scrub_ips = true
use_favicon = true
default_level_name = "world"
allow_chat_reports = false
white_list = false
enforce_whitelist = false
accepts_transfers = true
spawn_protection = 0

[logging]
enabled = true
level = "info"
threads = false
thread_ids = false
target = false
color = false
timestamp = true
timestamp_format = "[hour]:[minute]:[second]"
file = "latest.log"

[world]
lighting = "default"
autosave_ticks = 6000

[networking.java]
enabled = true
address = "0.0.0.0:30900"
encryption = false
online_mode = false
max_players = 10000
view_distance = 10
simulation_distance = 10
keep_alive_time = 15
motd = "Pumpkin benchmark reference"

[networking.java.compression]
enabled = true
threshold = 256
level = 4

[networking.bedrock]
enabled = false

[networking.lan_broadcast]
enabled = false

[commands]
use_console = true
use_tty = false
log_console = true
broadcast_console_to_ops = true
default_op_level = 0

[update_checker]
enabled = false

[telemetry]
enabled = false
EOF
chown -R minecraft:minecraft /opt/pumpkin-loadtest
write_if_changed /etc/systemd/system/pumpkin-loadtest-console.socket <<'EOF'
[Unit]
Description=Console FIFO of the Pumpkin benchmark reference
[Socket]
ListenFIFO=/run/soulshale-console/pumpkin
SocketUser=minecraft
SocketMode=0600
RemoveOnStop=true
Service=pumpkin-loadtest.service
EOF
write_if_changed /etc/systemd/system/pumpkin-loadtest.service <<'EOF'
[Unit]
Description=Pumpkin benchmark reference (offline mode, port 30900, only during xtask bench)
After=network-online.target pumpkin-loadtest-console.socket
Requires=pumpkin-loadtest-console.socket
[Service]
User=minecraft
WorkingDirectory=/opt/pumpkin-loadtest
ExecStart=/opt/pumpkin-loadtest/pumpkin
Sockets=pumpkin-loadtest-console.socket
StandardInput=socket
StandardOutput=journal
StandardError=journal
LimitNOFILE=65536
MemoryMax=6G
EOF

install -d -o minecraft -g minecraft /opt/velocity-loadtest /opt/velocity-loadtest/plugins/bStats
fetch "/opt/velocity-loadtest/$VELOCITY_JAR" \
    "https://fill-data.papermc.io/v1/objects/$VELOCITY_SHA256/$VELOCITY_JAR" sha256 "$VELOCITY_SHA256"
ln -sfn "$VELOCITY_JAR" /opt/velocity-loadtest/velocity.jar
install -d /etc/soulshale-test
if [ ! -s /etc/soulshale-test/forwarding.secret ]; then
    (umask 077 && head -c 24 /dev/urandom | base64 | tr -d '/+=' > /etc/soulshale-test/forwarding.secret)
fi
install -m 600 /etc/soulshale-test/forwarding.secret /opt/velocity-loadtest/forwarding.secret
printf 'enabled=false\n' > /opt/velocity-loadtest/plugins/bStats/config.txt
write_if_changed /opt/velocity-loadtest/velocity.toml <<'EOF'
# Velocity in front of the Soulshale benchmark instance 30901 (xtask bench proxy).
# Installed by scripts/testserver/provision.sh.
config-version = "2.9"
bind = "0.0.0.0:30900"
motd = "Velocity benchmark reference"
show-max-players = 10000
online-mode = false
force-key-authentication = false
prevent-client-proxy-connections = false
player-info-forwarding-mode = "MODERN"
forwarding-secret-file = "forwarding.secret"
announce-forge = false
kick-existing-players = false
sample-players-in-ping = false
enable-player-address-logging = false

[servers]
soulshale = "127.0.0.1:30901"
try = ["soulshale"]

[forced-hosts]

[advanced]
compression-threshold = 256
compression-level = -1
# All bots connect from one address.
login-ratelimit = 0
connection-timeout = 5000
read-timeout = 30000
haproxy-protocol = false
tcp-fast-open = false
bungee-plugin-message-channel = true
show-ping-requests = false
failover-on-unexpected-server-disconnect = true
announce-proxy-commands = true
log-command-executions = false
log-player-connections = false
accepts-transfers = false

[query]
enabled = false
port = 30900
map = "Velocity"
show-plugins = false
EOF
chown -R minecraft:minecraft /opt/velocity-loadtest
write_if_changed /etc/systemd/system/velocity-loadtest.service <<'EOF'
[Unit]
Description=Velocity benchmark reference in front of 30901 (port 30900, only during xtask bench)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/velocity-loadtest
ExecStart=/usr/bin/java -Xms512M -Xmx2G -jar velocity.jar
LimitNOFILE=65536
SuccessExitStatus=143
EOF

install -d -o soulshale -g soulshale /opt/soulshale/bench/proxy
install -m 600 -o soulshale -g soulshale /etc/soulshale-test/forwarding.secret \
    /opt/soulshale/bench/proxy/forwarding.secret
write_if_changed /opt/soulshale/bench/proxy/proxy.toml <<'EOF'
# soulshale-proxy in front of the Soulshale benchmark instance 30901 (xtask bench proxy).
# Installed by scripts/testserver/provision.sh.
bind = "0.0.0.0:30900"
online-mode = false
motd = "soulshale-proxy benchmark"
max-players = 10000
forwarding-secret-file = "forwarding.secret"
try = ["soulshale"]

[servers]
soulshale = "127.0.0.1:30901"

[limits]
max-connections = 12000
# All bots connect from one address.
max-pending-per-ip = 1000
login-interval-ms = 0
EOF
write_if_changed /etc/systemd/system/soulshale-proxy-loadtest.service <<'EOF'
[Unit]
Description=soulshale-proxy benchmark in front of 30901 (port 30900, only during xtask bench)
After=network-online.target
[Service]
User=soulshale
Group=soulshale
WorkingDirectory=/opt/soulshale/bench/proxy
ExecStart=/opt/soulshale/bench/bin/soulshale-proxy
LimitNOFILE=65536
MemoryMax=2G
EOF

write_if_changed /usr/local/bin/soulshale-bench 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-bench <command> [<target>] ...   (driven by `cargo xtask bench`)
# Targets: soulshale (soulshale@30901), paper, folia, vanilla, pumpkin (30900), velocity and
# soulshale-proxy (30900, in front of 30901).
#   props <target>                 write the shared benchmark settings into server.properties
#   reset <target>                 stop it, delete its world (fresh world with the shared seed) and
#                                  drop its hardware limits
#   limit <target> <profile>       fixed hardware limits for its next start, the same for every
#                                  server: 4c8g (4 CPUs, 8 GiB), 10c8g (10 CPUs, 8 GiB; with
#                                  fewer than 10 physical cores both threads of each core,
#                                  shared with the bots), 3c6g, 2c4g or 1c1g (1 CPU, 1 GiB) pins
#                                  CPUs of this machine (AllowedCPUs; with SMT one thread per
#                                  physical core, siblings idle) with a CPUQuota of
#                                  100 % per CPU, MemoryMax and no swap; prints them as JSON.
#                                  `limit <target> <cpu %> <MiB>` sets only quota and memory.
#                                  `reset` drops them
#   hw                             prints the hardware as JSON: CPU model, CPUs of this machine
#                                  and of the host, RAM of both, kernel, virtualisation, the
#                                  CPUs of the bots (`bots`)
#   load                           prints the host load averages, this machine's CPU pressure
#                                  counter (/proc/pressure/cpu) and the CPU time stolen by the
#                                  hypervisor (/proc/stat) as JSON
#   start <target> [<profile> [<NAME=value>...]]
#                                  start it (Soulshale: rule profile, default vanilla, and
#                                  environment variables for this start, e.g.
#                                  SOULSHALE_PERFORMANCE__THREADS__COMPUTE=1) and wait
#                                  for a status ping answered by its own process (fails when
#                                  another process holds the port);
#                                  prints {"ready_s", "version", "protocol"}
#   stop <target>                  clean stop (saves); prints {"stop_s"}
#   cmds <target>                  console commands from stdin, one per line; prints
#                                  {"sent", "failed", "errors"}; exit 3 when it has no console
#   timed <target> <timeout s> <regex|-> <command...>
#                                  runs a command and prints {"seconds", "line"} until a log line
#                                  matches (the line; -: until RCON answers, no line)
#   cpu <target>                   prints {"cpu_s"}: CPU time of the server process so far
#   chunks <target>                prints {"chunks"}: chunks in the overworld region files
#   idle <target> <seconds>        prints {"rss_mib", "rss_max_mib", "cpu_percent"} over the time
#   chunky on <threads>|off        add the Chunky plugin to paper-loadtest and give its chunk
#                                  system <threads> worker threads (Paper's default is 1 on 4
#                                  CPUs), or remove both again
#   folia-threads <n>|default      Folia's tick threads (threaded-regions.threads; default -1)
#   install <name>                 binary from stdin into /opt/soulshale/bench/bin/<name>
#   bots <loadbot args...>         runs bin/loadbot against 127.0.0.1 (stdin/stdout passed through)
#                                  on the physical cores the 4c8g profile leaves free (all CPUs when none
#                                  are), so the bots never take CPU time from the server
#   lock <owner>                   waits for the benchmark lock (/run/soulshale-bench.lock), prints
#                                  "busy <owner>" while another run holds it, then "locked", and
#                                  holds it until stdin closes (xtask bench and loadtest take it);
#                                  stops the background work first (`yield`) and refuses the lock
#                                  when it does not stop; starts it again afterwards (`resume`);
#                                  a waiting run is listed in /run/soulshale-bench.queue and its
#                                  "busy" line names the runs that wait ahead of it
#   queue                          the holder of the lock, whether the benchmark series is under
#                                  way and the waiting runs in their order, one per line
#   free-until                     until when (Unix seconds) a run may hold the bench without
#                                  delaying the nightly benchmark series of this machine: `none`
#                                  without the series (soulshale-bench-auto.timer off), 0 while the
#                                  series reserves it (a tick works, or a night 03:00-06:59
#                                  Europe/Berlin whose run is not done yet), else the next 03:00
#                                  Europe/Berlin (xtask ab starts no pair that would run into it)
#   yield                          stops the units listed in /etc/soulshale-bench.yield (one per
#                                  line: background work such as a Vanilla comparison worker that
#                                  must not run during a benchmark) and /etc/soulshale-bench.yield.d/*
#                                  (periodic timers, from provision.sh); fails when one stays active
#   resume                         starts them again when the lock is free and no run of the
#                                  benchmark series is under way (soulshale-bench-resume.timer
#                                  every 10 minutes, and after every lock and series tick)
#   forceload <target> <radius> <timeout s>
#                                  pre-generation with Vanilla commands over RCON (paper, vanilla):
#                                  `tick freeze`, then `forceload add` over the chunks within
#                                  <radius> - 2 of chunk 0, 0 (in pieces of 16 x 16 chunks), until
#                                  `execute if loaded` passes for all of them (forced chunks are
#                                  entity ticking once every chunk within 2 of them is generated:
#                                  the (2 radius + 1)^2 chunks around 0, 0); prints
#                                  {"seconds", "chunks"} from the first `forceload add`
#   pregen <radius> <threads> <repetitions>
#                                  runs bin/chunk_bench (generate, save, load) under the hardware
#                                  profile 4c8g and prints its JSON
#   profile <profile>              prints a hardware profile as JSON (like `limit`, not applied)
#   jar <target>                   without starting it: the Minecraft version and protocol of a
#                                  Java server's jar (paper, folia, vanilla; version.json in the
#                                  jar), the jar's file name and its release channel when known;
#                                  prints {"jar", "channel", "version", "protocol"}
# Installed by scripts/testserver/provision.sh.
set -euo pipefail
# Numbers with a decimal point (awk, printf, jq), whatever the login's locale.
export LC_ALL=C.UTF-8
seed=-578941029922802438
cmd=${1:?usage: soulshale-bench <command> [<target>] ...}
shift
target=${1:-}

# The units that give way to every benchmark (`yield`, `resume`).
yield_units() {
    cat /etc/soulshale-bench.yield /etc/soulshale-bench.yield.d/* 2> /dev/null \
        | grep -v -e '^[[:space:]]*#' -e '^[[:space:]]*$' || true
}
unit_of() {
    case $1 in
        soulshale) echo soulshale@30901.service ;;
        paper | folia | vanilla | pumpkin | velocity | soulshale-proxy) echo "$1-loadtest.service" ;;
        *) echo "unknown target $1" >&2; exit 2 ;;
    esac
}
dir_of() {
    case $1 in
        soulshale) echo /opt/soulshale/30901 ;;
        soulshale-proxy) echo /opt/soulshale/bench/proxy ;;
        *) echo "/opt/$1-loadtest" ;;
    esac
}
port_of() { [ "$1" = soulshale ] && echo 30901 || echo 30900; }
# Whether the run of a lock queue entry (/run/soulshale-bench.queue/<ns>.<pid>) still waits:
# its process lives and is still a soulshale-bench (not a reused PID).
waiting() { grep -qs soulshale-bench "/proc/${1##*.}/cmdline"; }
rcon_of() {
    case $1 in
        paper) echo 25576 ;;
        vanilla) echo 25578 ;;
        folia) echo 25579 ;;
        *) echo "" ;;
    esac
}
now() { date +%s.%N; }
# Stops a unit; Pumpkin with its console socket, whose next write (the monitor's tick query)
# would start it again.
stop_unit() {
    case $1 in
        pumpkin-loadtest.service) systemctl stop pumpkin-loadtest-console.socket "$1" 2> /dev/null || true ;;
        *) systemctl stop "$1" 2> /dev/null || true ;;
    esac
}
since() { awk -v a="$1" -v b="$(now)" 'BEGIN { printf "%.3f", b - a }'; }
# The processes listening on TCP port $1 ("name pid ..."); fails when there are none.
port_holder() {
    local pids p out=
    pids=$(ss -Hltnp "sport = :$1" | grep -o 'pid=[0-9]*' | cut -d= -f2 | sort -u)
    [ -n "$pids" ] || return 1
    for p in $pids; do
        out="$out$(cat "/proc/$p/comm" 2> /dev/null) (pid $p, $(sed -n 's|^0::||p' "/proc/$p/cgroup" 2> /dev/null)) "
    done
    echo "${out% }"
}
# True when TCP port $1 is listened on, and only by processes of systemd unit $2.
own_port() {
    local pids p
    pids=$(ss -Hltnp "sport = :$1" | grep -o 'pid=[0-9]*' | cut -d= -f2 | sort -u)
    [ -n "$pids" ] || return 1
    for p in $pids; do
        grep -qF "/$2" "/proc/$p/cgroup" 2> /dev/null || return 1
    done
}

props() {
    local file=$1 port=$2 rcon=$3
    touch "$file"
    set_prop() {
        if grep -q "^$1=" "$file"; then
            sed -i "s|^$1=.*|$1=$2|" "$file"
        else
            echo "$1=$2" >> "$file"
        fi
    }
    set_prop server-port "$port"
    set_prop online-mode false
    set_prop white-list false
    set_prop enforce-secure-profile false
    set_prop max-players 10000
    set_prop level-seed "$seed"
    set_prop level-type minecraft:normal
    set_prop generate-structures true
    set_prop spawn-protection 0
    # Straight-flight bots (loadbot --movement straight:...) cruise above the terrain.
    set_prop allow-flight true
    # No mobs spawn by themselves: hostile mobs would kill the bots, which do not respawn.
    set_prop difficulty peaceful
    set_prop view-distance 10
    set_prop simulation-distance 10
    # The world keeps ticking without players: idle numbers measure a running server.
    set_prop pause-when-empty-seconds 0
    if [ -n "$rcon" ]; then
        set_prop enable-rcon true
        set_prop rcon.port "$rcon"
        set_prop rcon.password "$(cat /root/.paper-rcon)"
    fi
    echo "eula=true" > "$(dirname "$file")/eula.txt"
}

# Writing to a systemd console FIFO can start a new server after the measured one died.
console_ready() {
    [ -p "$2" ] && systemctl is-active --quiet "$1"
}

# Sends the lines of stdin to the console of $target; prints the JSON summary.
send_cmds() {
    local unit=$1 rcon=$2 fifo=$3
    if [ -n "$rcon" ]; then
        python3 -c '
import json, socket, struct, sys
port = int(sys.argv[1])
pw = open("/root/.paper-rcon").read().strip()
def pkt(i, t, body):
    b = body.encode() + b"\x00\x00"
    return struct.pack("<iii", len(b) + 8, i, t) + b
def recv(s):
    n = struct.unpack("<i", s.recv(4))[0]
    data = b""
    while len(data) < n:
        data += s.recv(n - len(data))
    return struct.unpack("<ii", data[:8]), data[8:-2].decode(errors="replace")
s = socket.create_connection(("127.0.0.1", port), timeout=1800)
s.sendall(pkt(1, 3, pw))
if recv(s)[0][0] == -1:
    sys.exit("RCON auth failed")
sent, errors = 0, []
bad = ("<--[HERE]", "unexpected error")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    s.sendall(pkt(2, 2, line))
    reply = recv(s)[1]
    sent += 1
    if any(b in reply for b in bad):
        errors.append(line[:80] + ": " + reply[:160])
print(json.dumps({"sent": sent, "failed": len(errors), "errors": errors[:5]}))
' "$rcon"
        return
    fi
    console_ready "$unit" "$fifo" || { echo '{"sent": 0, "failed": 0, "errors": ["no console"]}'; exit 3; }
    local start marker sent tmp
    start=$(date '+%Y-%m-%d %H:%M:%S')
    marker="bench-marker-$RANDOM$RANDOM"
    # The commands, then an unknown command as a marker: its error line says that all of them
    # ran (every server logs console errors).
    tmp=$(mktemp)
    grep . > "$tmp" || true
    sent=$(wc -l < "$tmp")
    { cat "$tmp"; echo "$marker"; } > "$fifo"
    rm -f "$tmp"
    local deadline=$((SECONDS + 300))
    while [ "$SECONDS" -lt "$deadline" ]; do
        journalctl -q -u "$unit" --since "$start" -o cat | grep -q "$marker" && break
        sleep 0.5
    done
    journalctl -q -u "$unit" --since "$start" -o cat \
        | grep -E '<--\[HERE\]|unexpected error' | grep -v "$marker" \
        | head -n 50 | jq -R -s --argjson sent "$sent" \
            '(split("\n") | map(select(length > 0))) as $e
             | {sent: $sent, failed: ($e | length), errors: ($e[:5] | map(.[:200]))}'
}

# The CPU layout of this machine (#437): `cpu_layout server <n>` prints the CPUs of a server
# with n CPUs, `cpu_layout bots` those of the load bots. With SMT (sibling threads of one
# physical core in the cpuset) a server gets one thread of each of the first n physical cores and
# the siblings stay idle, the bots get every thread of the cores after the first four (the 4c8g
# profile; all CPUs when there are none); so server and bots never share a physical core.
# Without SMT (one CPU per core, soulshale-bench): the first n CPUs, the bots those after the
# first four. A machine with only four cores (soulshale-bench2) gives the bots the CPUs the last
# `limit` left free (3c6g: the fourth core), all CPUs when it left none.
cpu_layout() {
    python3 -c '
import sys
cpus = []
for part in open("/sys/fs/cgroup/cpuset.cpus.effective").read().strip().split(","):
    a, _, b = part.partition("-")
    cpus += range(int(a), int(b or a) + 1)
cores = {}
for c in cpus:
    try:
        key = open(f"/sys/devices/system/cpu/cpu{c}/topology/thread_siblings_list").read().strip()
    except OSError:
        key = str(c)
    cores.setdefault(key, []).append(c)
cores = list(cores.values())
if sys.argv[1] == "bots":
    spare = [c for core in cores[4:] for c in core]
    if not spare:
        try:
            server = {int(c) for c in open("/run/soulshale-bench.server-cpus").read().split(",")}
        except (OSError, ValueError):
            server = set()
        spare = [c for c in cpus if c not in server]
    print(",".join(map(str, spare or cpus)))
else:
    n = int(sys.argv[2])
    if len(cpus) < n:
        sys.exit(f"the profile needs {n} CPUs, this machine has {len(cpus)}")
    pick = [core[0] for core in cores[:n]] if len(cores) >= n else cpus[:n]
    print(",".join(map(str, pick)))
' "$@"
}

# Named hardware profile $1: sets cpus (n CPUs of this machine's cpuset in the host's numbering,
# see cpu_layout), quota, mib and profile_json. The numbers stay the same when the machine changes.
hw_profile() {
    local n
    case $1 in
        4c8g) n=4 mib=8192 ;;
        10c8g) n=10 mib=8192 ;;
        3c6g) n=3 mib=6144 ;;
        2c4g) n=2 mib=4096 ;;
        1c1g) n=1 mib=1024 ;;
        *) echo "unknown hardware profile $1 (4c8g, 10c8g, 3c6g, 2c4g, 1c1g)" >&2; exit 2 ;;
    esac
    cpus=$(cpu_layout server "$n")
    quota=$((n * 100))
    profile_json=$(jq -n -c --arg p "$1" --arg cpus "$cpus" --argjson n "$n" --argjson mib "$mib" \
        '{profile: $p, cpus: $n, cpu_list: $cpus, cpu_quota_percent: ($n * 100), memory_max_mib: $mib, swap: false}')
}

# The CPUs of the load bots (cpu_layout bots).
bot_cpus() { cpu_layout bots; }

case $cmd in
    jar)
        case $target in
            paper | folia) jar=$(dir_of "$target")/$target.jar ;;
            vanilla) jar=$(dir_of "$target")/server.jar ;;
            *) echo "jar: $target has no Java server jar" >&2; exit 2 ;;
        esac
        jar=$(readlink -f "$jar") || { echo "jar: $target has no jar installed" >&2; exit 1; }
        channel=$(cat "${jar%.jar}.channel" 2> /dev/null || true)
        python3 -c '
import json, sys, zipfile
v = json.loads(zipfile.ZipFile(sys.argv[1]).read("version.json"))
print(json.dumps({"jar": sys.argv[1].rsplit("/", 1)[-1], "channel": sys.argv[2] or None,
                  "version": v.get("id"), "protocol": v.get("protocol_version")}))
' "$jar" "$channel"
        ;;
    props)
        case $target in
            soulshale | paper | folia | vanilla)
                props "$(dir_of "$target")/server.properties" "$(port_of "$target")" "$(rcon_of "$target")"
                chown "$( [ "$target" = soulshale ] && echo soulshale || echo minecraft)": \
                    "$(dir_of "$target")/server.properties" "$(dir_of "$target")/eula.txt"
                ;;
            *) ;; # Pumpkin and the proxies have their own configuration files.
        esac
        ;;
    reset)
        # The references take turns on 30900: one left running would answer the status ping of
        # the next one, which then cannot bind the port.
        if [ "$(port_of "$target")" = 30900 ]; then
            for other in paper folia vanilla pumpkin velocity soulshale-proxy; do
                stop_unit "$(unit_of "$other")"
            done
        fi
        stop_unit "$(unit_of "$target")"
        if [ -e "/run/systemd/system/$(unit_of "$target").d/zz-bench-limit.conf" ]; then
            rm -f "/run/systemd/system/$(unit_of "$target").d/zz-bench-limit.conf"
            systemctl daemon-reload
        fi
        "$0" props "$target"
        # A pregeneration left unfinished would go on at the next start (it survives restarts).
        rm -rf "$(dir_of "$target")"/world* "$(dir_of "$target")/tick.log" \
            "$(dir_of "$target")/soulshale-pregen.json"
        ;;
    start)
        unit=$(unit_of "$target")
        dropin=/run/systemd/system/soulshale@30901.service.d/bench-profile.conf
        if [ "$target" = soulshale ]; then
            # Always explicit (#319): without a profile argument the run uses vanilla.
            install -d "$(dirname "$dropin")"
            {
                printf '[Service]\nEnvironment=SOULSHALE_PROFILE=%s\n' "${2:-vanilla}"
                for env in "${@:3}"; do
                    [[ $env =~ ^SOULSHALE_[A-Z0-9_]+=[A-Za-z0-9._-]*$ ]] \
                        || { echo "start: $env is no SOULSHALE_<NAME>=<value>" >&2; exit 2; }
                    printf 'Environment=%s\n' "$env"
                done
            } > "$dropin"
            systemctl daemon-reload
            rm -f /opt/soulshale/30901/tick.log
        fi
        # A process left on the port would answer the status ping in place of this server,
        # which then cannot bind it: every number of the run would belong to the other one.
        if holder=$(port_holder "$(port_of "$target")") && ! own_port "$(port_of "$target")" "$unit"; then
            echo "port $(port_of "$target") is taken by $holder; $unit cannot start" >&2
            exit 1
        fi
        t0=$(now)
        systemctl start "$unit"
        for _ in $(seq 3000); do
            if own_port "$(port_of "$target")" "$unit" && status=$(python3 -c '
import json, socket, struct, sys
def varint(v):
    out = b""
    while True:
        b = v & 0x7F
        v >>= 7
        out += bytes([b | (0x80 if v else 0)])
        if not v:
            return out
def read_varint(s):
    v, shift = 0, 0
    while True:
        b = s.recv(1)[0]
        v |= (b & 0x7F) << shift
        shift += 7
        if not b & 0x80:
            return v
port = int(sys.argv[1])
s = socket.create_connection(("127.0.0.1", port), timeout=2)
host = b"127.0.0.1"
hs = varint(0) + varint(0xFFFFFFFF) + varint(len(host)) + host + struct.pack(">H", port) + varint(1)
s.sendall(varint(len(hs)) + hs + varint(1) + varint(0))
read_varint(s)
read_varint(s)
n = read_varint(s)
data = b""
while len(data) < n:
    data += s.recv(n - len(data))
v = json.loads(data).get("version", {})
print(json.dumps({"version": v.get("name"), "protocol": v.get("protocol")}))
' "$(port_of "$target")" 2> /dev/null); then
                echo "$status" | jq -c --argjson s "$(since "$t0")" '{ready_s: $s} + .'
                exit 0
            fi
            if ! systemctl is-active --quiet "$unit"; then
                holder=$(port_holder "$(port_of "$target")") || holder=
                echo "$unit stopped while starting${holder:+ (port $(port_of "$target") held by $holder)}" >&2
                exit 1
            fi
            sleep 0.1
        done
        echo "$unit did not answer a status ping within 300 s" >&2
        exit 1
        ;;
    limit)
        # Sorts after the unit's other drop-ins (loadtest.conf sets MemoryMax), so it wins.
        dropin=/run/systemd/system/$(unit_of "$target").d/zz-bench-limit.conf
        install -d "$(dirname "$dropin")"
        if [ -n "${3:-}" ]; then
            printf '[Service]\nCPUQuota=%s%%\nMemoryMax=%sM\nMemorySwapMax=0\n' "${2:?cpu %}" "$3" > "$dropin"
            systemctl daemon-reload
            exit 0
        fi
        hw_profile "${2:?profile}"
        printf '[Service]\nAllowedCPUs=%s\nCPUQuota=%s%%\nMemoryMax=%sM\nMemorySwapMax=0\n' \
            "$cpus" "$quota" "$mib" > "$dropin"
        echo "$cpus" > /run/soulshale-bench.server-cpus
        systemctl daemon-reload
        echo "$profile_json"
        ;;
    profile)
        hw_profile "${1:?profile}"
        echo "$profile_json"
        ;;
    hw)
        python3 -c '
import json, os, platform, sys
def first(path, key):
    for line in open(path):
        if line.startswith(key):
            return line.split(":", 1)[1].strip()
def count(spec):
    n = 0
    for part in spec.strip().split(","):
        a, _, b = part.partition("-")
        n += int(b or a) - int(a) + 1
    return n
node_kib = 0
for node in os.listdir("/sys/devices/system/node"):
    if node.startswith("node"):
        node_kib += int(first(f"/sys/devices/system/node/{node}/meminfo", f"Node {node[4:]} MemTotal").split()[0])
virt = os.popen("systemd-detect-virt 2> /dev/null").read().strip() or "none"
def governor():
    # The CPU frequency governor, or "none" where the guest cannot set it (a VM).
    try:
        return open("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").read().strip()
    except OSError:
        return "none"
print(json.dumps({
    "cpu_model": first("/proc/cpuinfo", "model name"),
    "cpus": count(open("/sys/fs/cgroup/cpuset.cpus.effective").read()),
    "cpu_list": open("/sys/fs/cgroup/cpuset.cpus.effective").read().strip(),
    "host_cpus": count(open("/sys/devices/system/cpu/online").read()) if virt == "none" else count(open("/sys/devices/system/cpu/possible").read()),
    "mem_mib": int(first("/proc/meminfo", "MemTotal").split()[0]) // 1024,
    "host_mem_mib": node_kib // 1024,
    "kernel": platform.release(),
    "governor": governor(),
    "virtualisation": virt,
    "bot_cpu_list": sys.argv[1],
}))
' "$(bot_cpus)"
        ;;
    load)
        # In the container /proc/loadavg is the host's, /proc/pressure/cpu this machine's.
        read -r l1 l5 l15 _ < /proc/loadavg
        some=$(awk '/^some/ { sub("total=", "", $5); print $5 }' /proc/pressure/cpu)
        # In a VM: CPU time the hypervisor gave to others (all CPUs, in clock ticks).
        steal=$(awk '/^cpu / { print $9 + 0 }' /proc/stat)
        jq -n -c --argjson t "$(now)" --argjson l1 "$l1" --argjson l5 "$l5" --argjson l15 "$l15" \
            --argjson some "$some" --argjson steal "$steal" --argjson hz "$(getconf CLK_TCK)" \
            '{t: $t, load1: $l1, load5: $l5, load15: $l15, cpu_pressure_some_us: $some,
              steal_s: ($steal / $hz)}'
        ;;
    stop)
        t0=$(now)
        stop_unit "$(unit_of "$target")"
        jq -n -c --argjson s "$(since "$t0")" '{stop_s: $s}'
        ;;
    cmds)
        fifo=
        case $target in
            soulshale) fifo=/run/soulshale-console/30901 ;;
            pumpkin) fifo=/run/soulshale-console/pumpkin ;;
        esac
        send_cmds "$(unit_of "$target")" "$(rcon_of "$target")" "$fifo"
        ;;
    timed)
        timeout=${2:?timeout}
        regex=${3:?regex}
        shift 3
        unit=$(unit_of "$target")
        rcon=$(rcon_of "$target")
        start=$(date '+%Y-%m-%d %H:%M:%S')
        if [ -n "$rcon" ]; then
            t0=$(now)
            echo "$*" | send_cmds "$unit" "$rcon" "" > /dev/null
            # "-": RCON answers when the command has run.
            if [ "$regex" = - ]; then
                jq -n -c --argjson s "$(since "$t0")" '{seconds: $s}'
                exit 0
            fi
        else
            [ "$regex" != - ] || { echo "$target has no RCON: give a log regex" >&2; exit 2; }
            fifo=/run/soulshale-console/$([ "$target" = soulshale ] && echo 30901 || echo "$target")
            console_ready "$unit" "$fifo" || { echo "$target has no console" >&2; exit 3; }
            t0=$(now)
            echo "$*" > "$fifo"
        fi
        # printf, not print: awk prints big numbers with 6 digits (1.76443e+09), which put the
        # deadline up to ~5000 s in the past.
        deadline=$(awk -v a="$t0" -v t="$timeout" 'BEGIN { printf "%.3f", a + t }')
        while awk -v d="$deadline" -v n="$(now)" 'BEGIN { exit !(n < d) }'; do
            # grep reads everything (no -q, -m): an early exit would fail journalctl (pipefail).
            line=$(journalctl -q -u "$unit" --since "$start" -o cat | grep -E "$regex" || true)
            if [ -n "$line" ]; then
                jq -n -c --argjson s "$(since "$t0")" --arg line "${line%%$'\n'*}" '{seconds: $s, line: $line}'
                exit 0
            fi
            sleep 0.1
        done
        echo "no log line matching $regex within $timeout s" >&2
        exit 1
        ;;
    idle)
        seconds=${2:?seconds}
        unit=$(unit_of "$target")
        pid=$(systemctl show -p MainPID --value "$unit")
        [ "${pid:-0}" -gt 0 ] || { echo "$unit is not running" >&2; exit 1; }
        hz=$(getconf CLK_TCK)
        cpu() { sed 's/^.*) //' "/proc/$pid/stat" | awk '{ print $12 + $13 }'; }
        c0=$(cpu)
        sum=0 max=0
        for _ in $(seq "$seconds"); do
            rss=$(awk '/^VmRSS:/ { print $2 }' "/proc/$pid/status")
            sum=$((sum + rss))
            [ "$rss" -gt "$max" ] && max=$rss
            sleep 1
        done
        c1=$(cpu)
        jq -n -c --argjson sum "$sum" --argjson max "$max" --argjson n "$seconds" \
            --argjson cpu "$((c1 - c0))" --argjson hz "$hz" \
            '{rss_mib: ($sum / $n / 1024 * 100 | round / 100), rss_max_mib: ($max / 1024 * 100 | round / 100),
              cpu_percent: ($cpu / $hz / $n * 100 * 100 | round / 100)}'
        ;;
    cpu)
        pid=$(systemctl show -p MainPID --value "$(unit_of "$target")")
        [ "${pid:-0}" -gt 0 ] || { echo "$target is not running" >&2; exit 1; }
        sed 's/^.*) //' "/proc/$pid/stat" | awk -v hz="$(getconf CLK_TCK)" '{ printf "{\"cpu_s\": %.2f}\n", ($12 + $13) / hz }'
        ;;
    chunks)
        # Chunks stored in the overworld region files: Anvil header entries in use, or entries
        # with data in the newer index copy of Soulshale's own format (.vwr, see vwr.rs).
        python3 -c '
import glob, json, struct, sys
n = 0
for f in glob.glob(sys.argv[1] + "/world*/**/region/r.*.*", recursive=True):
    if "nether" in f or "the_end" in f or "DIM" in f:
        continue
    with open(f, "rb") as h:
        head = h.read(4096 + 2 * 24832)
    if f.endswith(".mca"):
        n += sum(1 for i in range(0, 4096, 4) if head[i:i + 4] != b"\0\0\0\0")
    elif f.endswith(".vwr") and len(head) == 4096 + 2 * 24832:
        index = max((4096, 4096 + 24832), key=lambda o: struct.unpack_from("<Q", head, o)[0])
        n += sum(1 for i in range(1024) if struct.unpack_from("<I", head, index + 16 + 24 * i + 6)[0])
print(json.dumps({"chunks": n}))
' "$(dir_of "$target")"
        ;;
    lock)
        # Every waiting run has an entry in the queue until it holds the lock, so `queue` and
        # the "busy" line show who waits ahead instead of leaving the waiters guessing.
        queue=/run/soulshale-bench.queue
        mkdir -p "$queue"
        # The caller is gone once stdin closes (the ssh connection ends or the caller gives up
        # its request): the watchdog then ends this run at once, also while it waits in `flock`
        # or for the series. Without a pty nothing else tells it (no SIGHUP), and a forgotten
        # waiter would stay in the queue and later take the lock and stop the background work.
        # It starts before fd 9 is opened, so it never keeps the lock alive by itself.
        watchdog='' waiter=''
        entry="$queue/$(date +%s%N).$$"
        echo "${target:-unknown} since $(date -u '+%Y-%m-%d %H:%M UTC')" > "$entry"
        trap 'rm -f "$entry"; kill $watchdog $waiter 2> /dev/null || true' EXIT
        trap 'exit 1' HUP INT TERM USR1
        exec 7<&0
        (
            cat <&7 > /dev/null 2>&1 || true
            kill -USR1 $$ 2> /dev/null || true
        ) > /dev/null 2>&1 &
        watchdog=$!
        exec 7<&-
        # Waits in the background, so the watchdog's signal ends the wait at once.
        wait_for() {
            "$@" &
            waiter=$!
            wait "$waiter"
            waiter=
        }
        ahead() {
            local f list=
            for f in "$queue"/*; do
                [ "$f" = "$entry" ] && break
                waiting "$f" || { rm -f "$f"; continue; }
                list+="${list:+; }$(cat "$f" 2> /dev/null)"
            done
            [ -z "$list" ] || echo "; waiting ahead: $list"
        }
        # While a run of the benchmark series is under way (soulshale-bench-auto), only its own
        # steps get the lock: everybody else waits until the run is done, so a run is never cut
        # up across nights or measured partly under other conditions.
        case ${target:-} in
            *" from /opt/soulshale-bench-auto/"*) ;;
            *)
                said=false
                while pid=$(cat /run/soulshale-bench.series 2> /dev/null) && [ -n "$pid" ] \
                    && kill -0 "$pid" 2> /dev/null; do
                    $said || echo "busy the benchmark series (soulshale-bench-auto status) until its run is done$(ahead)"
                    said=true
                    wait_for sleep 20
                done
                ;;
        esac
        exec 9>> /run/soulshale-bench.lock
        if ! flock -n 9; then
            echo "busy $(cat /run/soulshale-bench.owner 2> /dev/null)$(ahead)"
            wait_for flock 9
        fi
        rm -f "$entry"
        # The background work gives way for the whole run and comes back once the lock is
        # released, also when the caller dies (stdin closes: the watchdog).
        trap 'kill $watchdog 2> /dev/null; exec 9>&-; "$0" resume || true' EXIT
        trap 'exit 1' HUP INT TERM
        trap 'exit 0' USR1
        if ! "$0" yield; then
            echo "refused: background work still active, the run would be disturbed" >&2
            exit 1
        fi
        echo "${target:-unknown} since $(date -u '+%Y-%m-%d %H:%M UTC')" > /run/soulshale-bench.owner
        echo locked
        # The lock (fd 9) lives as long as this process: until the caller closes stdin.
        wait "$watchdog" || true
        ;;
    queue)
        if (flock -n 8) 8>> /run/soulshale-bench.lock; then
            echo "free"
        else
            echo "held by $(cat /run/soulshale-bench.owner 2> /dev/null)"
        fi
        if pid=$(cat /run/soulshale-bench.series 2> /dev/null) && [ -n "$pid" ] \
            && kill -0 "$pid" 2> /dev/null; then
            echo "benchmark series under way (only its own steps get the lock until its run is done)"
        fi
        for f in /run/soulshale-bench.queue/*; do
            [ -f "$f" ] || continue
            # An entry whose run is gone (killed before its trap ran) waits for nothing.
            if waiting "$f"; then echo "waiting: $(cat "$f" 2> /dev/null)"; else rm -f "$f"; fi
        done
        ;;
    free-until)
        systemctl is-enabled --quiet soulshale-bench-auto.timer 2> /dev/null || { echo none; exit 0; }
        if pid=$(cat /run/soulshale-bench.series 2> /dev/null) && [ -n "$pid" ] \
            && kill -0 "$pid" 2> /dev/null; then
            echo 0
            exit 0
        fi
        now=$(date +%s)
        # The nights of soulshale-bench-auto.timer (night-only.conf): one run per night, counted
        # from 18:00 like the series' own last-night.
        hour=$(TZ=Europe/Berlin date -d "@$now" +%H)
        night=$(TZ=Europe/Berlin date -d "@$((now - 18 * 3600))" +%F)
        if [ $((10#$hour)) -ge 3 ] && [ $((10#$hour)) -lt 7 ] \
            && [ "$night" != "$(cat /var/lib/soulshale-bench-auto/last-night 2> /dev/null)" ]; then
            echo 0
            exit 0
        fi
        next=$(TZ=Europe/Berlin date -d "today 03:00" +%s)
        [ "$next" -gt "$now" ] || next=$(TZ=Europe/Berlin date -d "tomorrow 03:00" +%s)
        echo "$next"
        ;;
    yield)
        for unit in $(yield_units); do
            systemctl stop "$unit" 2> /dev/null || true
        done
        busy=
        for unit in $(yield_units); do
            systemctl is-active --quiet "$unit" && busy+=" $unit"
        done
        [ -z "$busy" ] || { echo "still active:$busy" >&2; exit 1; }
        ;;
    resume)
        units=$(yield_units)
        [ -n "$units" ] || exit 0
        exec 8>> /run/soulshale-bench.lock
        flock -n 8 || exit 0
        if pid=$(cat /run/soulshale-bench.series 2> /dev/null) && [ -n "$pid" ] \
            && kill -0 "$pid" 2> /dev/null; then
            exit 0
        fi
        # shellcheck disable=SC2086
        systemctl start --no-block $units
        ;;
    chunky)
        paper_global=/opt/paper-loadtest/config/paper-global.yml
        case $target in
            on)
                threads=${2:?usage: soulshale-bench chunky on <threads>}
                ln -sfn /opt/soulshale/bench/Chunky-Paper-*.jar /opt/paper-loadtest/plugins/Chunky.jar
                # A task saved by an interrupted run makes `chunky start` wait for `chunky confirm`.
                rm -rf /opt/paper-loadtest/plugins/Chunky
                # Paper writes its configuration on the first start.
                if [ ! -e "$paper_global" ]; then
                    systemctl start paper-loadtest.service
                    for _ in $(seq 600); do [ -e "$paper_global" ] && break; sleep 0.5; done
                    stop_unit paper-loadtest.service
                    rm -rf /opt/paper-loadtest/world*
                fi
                sed -i "/^chunk-system:/,/^[a-z]/s/^  worker-threads: .*/  worker-threads: $threads/" "$paper_global"
                chown minecraft:minecraft "$paper_global"
                grep -q "^  worker-threads: $threads\$" "$paper_global" \
                    || { echo "could not set worker-threads in $paper_global" >&2; exit 1; }
                ;;
            off)
                rm -rf /opt/paper-loadtest/plugins/Chunky.jar /opt/paper-loadtest/plugins/Chunky
                [ ! -e "$paper_global" ] \
                    || { sed -i "/^chunk-system:/,/^[a-z]/s/^  worker-threads: .*/  worker-threads: -1/" "$paper_global" \
                        && chown minecraft:minecraft "$paper_global"; }
                ;;
            *) echo "usage: soulshale-bench chunky on <threads>|off" >&2; exit 2 ;;
        esac
        ;;
    folia-threads)
        threads=${target:?usage: soulshale-bench folia-threads <n>|default}
        [ "$threads" = default ] && threads=-1
        folia_global=/opt/folia-loadtest/config/paper-global.yml
        # Folia writes its configuration on the first start.
        if [ ! -e "$folia_global" ]; then
            "$0" reset folia
            systemctl start folia-loadtest.service
            for _ in $(seq 600); do [ -e "$folia_global" ] && break; sleep 0.5; done
            stop_unit folia-loadtest.service
            rm -rf /opt/folia-loadtest/world*
        fi
        sed -i "/^threaded-regions:/,/^[a-z]/s/^  threads: .*/  threads: $threads/" "$folia_global"
        chown minecraft:minecraft "$folia_global"
        grep -q "^  threads: $threads\$" "$folia_global" \
            || { echo "could not set threaded-regions.threads in $folia_global" >&2; exit 1; }
        ;;
    install)
        case $target in
            soulshale-proxy | chunk_bench | loadbot) ;;
            *) echo "usage: soulshale-bench install soulshale-proxy|chunk_bench|loadbot < binary" >&2; exit 2 ;;
        esac
        tmp=$(mktemp -p /opt/soulshale/bench/bin)
        cat > "$tmp"
        [ -s "$tmp" ] || { rm -f "$tmp"; echo "no binary on stdin" >&2; exit 2; }
        chmod 755 "$tmp"
        chown soulshale:soulshale "$tmp"
        mv -f "$tmp" "/opt/soulshale/bench/bin/$target"
        ;;
    bots)
        # stdin and stdout stay the caller's (--pipe): loadbot ends when stdin closes.
        exec systemd-run --quiet --wait --pipe --collect --uid=soulshale --gid=soulshale \
            -p AllowedCPUs="$(bot_cpus)" -p LimitNOFILE=1048576 -p MemoryMax=3G -p MemorySwapMax=0 \
            /opt/soulshale/bench/bin/loadbot --host 127.0.0.1 "$@"
        ;;
    forceload)
        radius=${2:?usage: soulshale-bench forceload <target> <radius> <timeout s>}
        timeout=${3:?usage: soulshale-bench forceload <target> <radius> <timeout s>}
        rcon=$(rcon_of "$target")
        [ -n "$rcon" ] || { echo "$target has no RCON" >&2; exit 2; }
        python3 -c '
import json, socket, struct, sys, time
port, radius, timeout = int(sys.argv[1]), int(sys.argv[2]), float(sys.argv[3])
pw = open("/root/.paper-rcon").read().strip()
def pkt(i, t, body):
    b = body.encode() + b"\x00\x00"
    return struct.pack("<iii", len(b) + 8, i, t) + b
def read(s, n):
    data = b""
    while len(data) < n:
        chunk = s.recv(n - len(data))
        if not chunk:
            sys.exit("RCON connection closed (server stopped?)")
        data += chunk
    return data
def recv(s):
    data = read(s, struct.unpack("<i", read(s, 4))[0])
    return struct.unpack("<ii", data[:8]), data[8:-2].decode(errors="replace")
s = socket.create_connection(("127.0.0.1", port), timeout=600)
s.sendall(pkt(1, 3, pw))
if recv(s)[0][0] == -1:
    sys.exit("RCON auth failed")
def cmd(line):
    s.sendall(pkt(2, 2, line))
    return recv(s)[1]
inner = radius - 2
cmd("tick freeze")
starts = range(-inner, inner + 1, 16)
pieces = [(x, z, min(x + 15, inner), min(z + 15, inner)) for x in starts for z in starts]
chunks = [(x, z) for x in range(-inner, inner + 1) for z in range(-inner, inner + 1)]
# A few dozen positions per check: an RCON request holds at most 1460 bytes.
checks = ["execute " + " ".join("if loaded %d 0 %d" % (x * 16 + 8, z * 16 + 8) for x, z in chunks[i:i + 40])
          for i in range(0, len(chunks), 40)]
t0 = time.monotonic()
for x0, z0, x1, z1 in pieces:
    reply = cmd("forceload add %d %d %d %d" % (x0 * 16, z0 * 16, x1 * 16 + 15, z1 * 16 + 15))
    if not reply.startswith("Marked"):
        sys.exit("forceload add: " + reply[:200])
    # Vanilla generates each newly forced chunk before the command returns. Back-to-back
    # commands would run without a tick in between, until its watchdog stops the server.
    time.sleep(0.1)
pending = checks
while pending:
    if time.monotonic() - t0 > timeout:
        sys.exit("%d of %d checks still failing after %d s" % (len(pending), len(checks), timeout))
    pending = [c for c in pending if "Test passed" not in cmd(c)]
    if pending:
        time.sleep(0.2)
seconds = time.monotonic() - t0
cmd("forceload remove all")
cmd("tick unfreeze")
print(json.dumps({"seconds": round(seconds, 3), "chunks": (2 * radius + 1) ** 2}))
' "$rcon" "$radius" "$timeout"
        ;;
    pregen)
        radius=${1:?radius}
        threads=${2:?threads}
        reps=${3:-1}
        work=/opt/soulshale/bench/pregen
        install -d -o soulshale -g soulshale "$work"
        # The same hardware profile as the servers (4c8g).
        hw_profile 4c8g
        for _ in $(seq "$reps"); do
            systemd-run --quiet --wait --pipe --collect --uid=soulshale --gid=soulshale \
                -p AllowedCPUs="$cpus" -p CPUQuota="$quota%" -p MemoryMax="${mib}M" \
                -p MemorySwapMax=0 -E SOULSHALE_CACHE=/opt/soulshale/30901/cache \
                /opt/soulshale/bench/bin/chunk_bench --radius "$radius" --threads "$threads" \
                --pump --load --dir "$work/world" 2> /dev/null
        done
        rm -rf "$work/world"
        ;;
    *)
        sed -n '2,/^# Installed/p' "$0" | sed 's/^# \{0,1\}//' >&2
        exit 2
        ;;
esac
EOF
"/usr/local/bin/soulshale-bench" props paper
"/usr/local/bin/soulshale-bench" props vanilla
"/usr/local/bin/soulshale-bench" props folia

write_if_changed /usr/local/bin/soulshale-loadtest-monitor 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-loadtest-monitor <unit> [cpu-stat]
# Streams load test metrics of a systemd unit to stdout until the connection closes:
#   H <clock ticks per second>
#   S <rss KiB> <cpu ticks> <net rx bytes> <net tx bytes> <read syscalls> <storage read bytes>
#     <storage write bytes>                                  every second
#   C <nr_periods> <nr_throttled> <throttled_usec>            every second with cpu-stat
#   T <tick nanoseconds>                                     every tick (soulshale@<port>)
#   Q <output of /tick query>                                every 5 s (paper/vanilla/pumpkin-loadtest)
#   F <output of /tps>                                       every 5 s (folia-loadtest)
# Installed by scripts/testserver/provision.sh.
set -u
unit=${1:?usage: soulshale-loadtest-monitor <unit>}
stat_file=
if [ "${2:-}" = cpu-stat ]; then
    group=$(systemctl show -p ControlGroup --value "$unit")
    if [[ $group == /* && $group != / ]]; then
        stat_file=/sys/fs/cgroup$group/cpu.stat
    fi
fi
trap 'kill $(jobs -p) 2> /dev/null' EXIT
echo "H $(getconf CLK_TCK)"
case $unit in
    soulshale@*)
        port=${unit#soulshale@}
        port=${port%.service}
        tail -n 0 -F "/opt/soulshale/$port/tick.log" 2> /dev/null | sed -u 's/^/T /' &
        ;;
    folia-loadtest*)
        # Folia has no tick query: its health report (TPS and MSPT per region) instead.
        while sleep 5; do
            echo "F $(paper-rcon --port 25579 tps 2> /dev/null | sed 's/\xc2\xa7.//g; s/\xa7.//g' | tr '\n' ' ')"
        done &
        ;;
    paper-loadtest* | vanilla-loadtest*)
        rcon=25576
        case $unit in vanilla-loadtest*) rcon=25578 ;; esac
        while sleep 5; do
            echo "Q $(paper-rcon --port "$rcon" tick query 2> /dev/null | tr '\n' ' ')"
        done &
        ;;
    pumpkin-loadtest*)
        # No RCON: the query goes to the console FIFO, its answer to stdout (the journal).
        journalctl -u "$unit" -f -n 0 -o cat 2> /dev/null | sed -u 's/\x1b\[[0-9;]*m//g' |
            while IFS= read -r line; do
                case $line in
                    *"Average time per tick:"*) avg=$line ;;
                    *Percentiles:*) echo "Q ${avg:-} $line"; avg= ;;
                esac
            done &
        while sleep 5; do
            systemctl is-active --quiet "$unit" || break
            [ -p /run/soulshale-console/pumpkin ] && echo "tick query" > /run/soulshale-console/pumpkin
        done &
        ;;
esac
while sleep 1; do
    pid=$(systemctl show -p MainPID --value "$unit")
    rss=0 cpu=0 io="0 0 0"
    if [ "${pid:-0}" -gt 0 ] && [ -r "/proc/$pid/stat" ]; then
        rss=$(awk '/^VmRSS:/ { print $2 }' "/proc/$pid/status")
        cpu=$(sed 's/^.*) //' "/proc/$pid/stat" | awk '{ print $12 + $13 }')
        io=$(awk '{ v[$1] = $2 } END { print v["syscr:"] + 0, v["read_bytes:"] + 0, v["write_bytes:"] + 0 }' "/proc/$pid/io" 2> /dev/null)
    fi
    net=$(awk -F'[: ]+' 'NR > 2 && $2 != "lo" { rx += $3; tx += $11 } END { print rx + 0, tx + 0 }' /proc/net/dev)
    echo "S $rss $cpu $net $io"
    if [ -r "$stat_file" ]; then
        periods= throttled= usec=
        while read -r key value; do
            case $key in
                nr_periods) periods=$value ;;
                nr_throttled) throttled=$value ;;
                throttled_usec) usec=$value ;;
            esac
        done < "$stat_file"
        echo "C ${periods:--} ${throttled:--} ${usec:--}"
    fi
done
EOF

if [ ! -s /etc/soulshale-test/forwarding.secret ]; then
    (umask 077 && head -c 24 /dev/urandom | base64 | tr -d '/+=' > /etc/soulshale-test/forwarding.secret)
fi
secret=$(cat /etc/soulshale-test/forwarding.secret)
# Soulshale 30001, 30002, 30040 and 30901 accept proxied players and still direct connections.
printf 'SOULSHALE_PROXY__VELOCITY_SECRET=%s\nSOULSHALE_PROXY__ALLOW_DIRECT_CONNECTIONS=true\n' \
    "$secret" | write_if_changed /etc/soulshale-test/proxy-backend.env 600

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
echo "$role" | write_if_changed /etc/soulshale-disk-guard.role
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
# Replaced by soulshale-disk-guard: the former recordings prune (timer and instance start).
if [ -e /etc/systemd/system/soulshale-recordings-prune.timer ]; then
    systemctl disable --quiet --now soulshale-recordings-prune.timer || true
    rm -f /etc/systemd/system/soulshale-recordings-prune.timer \
        /etc/systemd/system/soulshale-recordings-prune.service /usr/local/bin/soulshale-recordings-prune
fi
systemctl daemon-reload
if [ -x /usr/local/bin/soulshale-disk-guard ]; then
    systemctl enable --quiet --now soulshale-disk-guard.timer
fi

echo "== signals and status probes (soulshale-signal, soulshale-status-probe)"
# soulshale-signal (scripts/testserver/signal.sh) sends a finding of an unattended run to the
# team's signal inbox; it sends only where /etc/soulshale/signal.env exists (copied by hand,
# root 600, never in the repository). soulshale-status-probe (scripts/testserver/status-probe.sh)
# prints the newest results this machine holds for scripts/nightly-status.sh. Both files come
# from `cargo xtask testserver provision` as $SOULSHALE_SIGNAL_SCRIPT and
# $SOULSHALE_STATUS_PROBE_SCRIPT.
for tool in signal:SOULSHALE_SIGNAL_SCRIPT status-probe:SOULSHALE_STATUS_PROBE_SCRIPT; do
    var=${tool#*:}
    if [ -n "${!var:-}" ]; then
        printf '%s\n' "${!var}" | write_if_changed "/usr/local/bin/soulshale-${tool%%:*}" 755
    else
        echo "no $var (run cargo xtask testserver provision): soulshale-${tool%%:*} unchanged"
    fi
done
install -d -m 700 /etc/soulshale
# The daily status report of the test server (soulshale-status-report, see below) reads this
# machine with its own key: $SOULSHALE_STATUS_READER may run soulshale-status-probe and nothing
# else; $SOULSHALE_STATUS_JUMP_KEY (the benchmark server in front of the mini-PC's tunnel) may only
# forward to that tunnel ($SOULSHALE_STATUS_JUMP_TO, host:port).
status_key() { # <authorized_keys line> <what>
    touch /root/.ssh/authorized_keys
    if ! grep -qxF "$1" /root/.ssh/authorized_keys; then
        sed -i '/ soulshale-status$/d' /root/.ssh/authorized_keys
        echo "$1" >> /root/.ssh/authorized_keys
        echo "updated /root/.ssh/authorized_keys ($2)"
    fi
}
install -d -m 700 /root/.ssh
if [ -n "${SOULSHALE_STATUS_READER:-}" ]; then
    status_key "restrict,command=\"/usr/local/bin/soulshale-status-probe\" $SOULSHALE_STATUS_READER" "status reader"
elif [ -n "${SOULSHALE_STATUS_JUMP_KEY:-}" ] && [ -n "${SOULSHALE_STATUS_JUMP_TO:-}" ]; then
    status_key "restrict,port-forwarding,permitopen=\"$SOULSHALE_STATUS_JUMP_TO\",command=\"/bin/false\" $SOULSHALE_STATUS_JUMP_KEY" "status reader's jump to the mini-PC"
fi

if [ "$role" = bench ]; then
echo "== autonomous benchmark series (soulshale-bench-auto, #232)"
# Runs the benchmark series of the newest green dev by itself, without anyone driving it from
# outside: `cargo xtask bench` runs here against this machine (SOULSHALE_BENCH_HOST=local, see
# the ssh shim). Builds with rustup in /opt/soulshale-bench-auto; reads the public repository and
# the GitHub API without credentials.
auto=/opt/soulshale-bench-auto
install -d "$auto" "$auto/home" "$auto/shim" /var/lib/soulshale-bench-auto
install -d -o soulshale -g soulshale /opt/soulshale/bench/auto /opt/soulshale/bench/auto/runs
if [ ! -x "$auto/cargo/bin/rustup" ]; then
    init=$(rustup_init)
    env HOME="$auto/home" RUSTUP_HOME="$auto/rustup" CARGO_HOME="$auto/cargo" \
        "$init" -y --quiet --no-modify-path --profile minimal --default-toolchain none
    rm -rf "$(dirname "$init")"
fi
write_if_changed "$auto/shim/ssh" 755 <<'EOF'
#!/bin/sh
# `ssh local <command>`, as `cargo xtask bench` and `loadtest` call it, runs the command here
# (soulshale-bench-auto, #232); every other host goes to the real ssh.
if [ "${1:-}" = local ]; then
    shift
    exec bash -c "$*"
fi
exec /usr/bin/ssh "$@"
EOF
write_if_changed /usr/local/bin/soulshale-bench-auto 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-bench-auto [status | run [--force [--every-night]] | tick]
# The benchmark series of the newest green dev (#232), without agents, one part per night (#896):
# - tick (soulshale-bench-auto.timer, every 10 minutes): resumes the unfinished run, or starts a
#   new one with the newest dev commit whose CI passed when no run has finished yet this night
#   (18:00-18:00 Europe/Berlin). A run measures only the next $sections_per_night sections of the
#   series (`sections` below, set in /etc/soulshale-bench-auto.conf), the next run the ones after
#   them, then from the start again; the next section is kept in
#   /var/lib/soulshale-bench-auto/next-section and moves on only when a run has finished, so a
#   night without a run (or with a commit that does not build) loses no section. A run builds
#   that commit (release-fast, nice, idle IO) in /opt/soulshale-bench-auto/src and then works
#   through its steps: the scenarios of its sections (`cargo xtask bench list`) on every server
#   one by one, the 1c1g section's scenarios under the 1c1g profile (#222), the load test
#   (`cargo xtask loadtest --steps 1000,2000,2500`: the load bots reach no more). Scenarios that scatter on this VM (spread, weak) run 3 times each, the
#   median counts (`bench --repeat`, #436). Everything holds the shared benchmark lock (`soulshale-bench lock`): a
#   build or step starts only when the lock is free. While a tick works on a run it reserves
#   the bench (/run/soulshale-bench.series): `soulshale-bench lock` lets only the series' own
#   steps through, everybody else waits until the run is done (a run that started earlier gets
#   the lock first, then the series waits for it). So a run is never split over two nights.
#   Every run also measures the scenarios of $every_night, whatever its sections.
# - run [--force [--every-night]]: starts a tick now (--force: a new run even when this code was
#   benchmarked; --every-night: a run of only the $every_night scenarios, which neither moves the
#   rotation on nor counts as the night's run).
# - status: the green dev commit, the last finished run, the current one, the sections and the lock.
# Results: /opt/soulshale/bench/auto/runs/<time>-<code commit>/ (results.json: the whole run as
# `cargo xtask bench` writes it; README.md, latest.json, history.json: rendered by `cargo xtask
# bench publish` with the history of the runs here, kept in /opt/soulshale/bench/auto/benchmarks;
# steps/ and logs/: raw, kept for the newest 30 runs; the 1c1g runs as results-1c1g.json,
# README-1c1g.md, latest-1c1g.json, history-1c1g.json with the history in benchmarks-1c1g), `latest` points to the newest finished run.
# Log: journalctl -u soulshale-bench-auto. Installed by scripts/testserver/provision.sh (role bench).
set -uo pipefail
repo=https://github.com/hthoene/soulshale.git
api=https://api.github.com/repos/hthoene/soulshale
home=/opt/soulshale-bench-auto
src=$home/src
state=/var/lib/soulshale-bench-auto
out=/opt/soulshale/bench/auto
lockfile=/run/soulshale-bench.lock
keep_raw=30
keep_days=365
suite_days=30
# 40 GiB, at most 40 % of the disk (the mini-PC has 49 GB).
target_max_kib=$(df -k --output=size / | tail -n 1 | awk '{ m = 40 * 1024 * 1024; s = int($1 * 0.4); print (s < m ? s : m) }')
loadtest_steps=1000,2000,2500
# Weak hardware (#222): these scenarios again under the 1c1g profile, kept apart from the rest.
weak_limits=1c1g
weak_scenarios=" startup dense flight farm redstone "
# Scenarios whose runs scatter on this VM (#436): measured 3 times, the median counts and a
# spread over 30 % marks the result unreliable (`cargo xtask bench --repeat`).
repeat_scenarios=" spread weak "
repeat_runs=3
# The sections of the series (#896), in the order the nights measure them: a name, then the
# scenarios of `cargo xtask bench list` it measures on all their servers; `1c1g` stands for the
# 1c1g steps ($weak_scenarios), `loadtest` for the load test and `*` for every scenario no other
# section names. Grouped by duration so that nights are about even (mini-PC, 12/2026: entities
# 1.5 h, dense 1.6 h, blocks 1.3 h, players 2 h, world 1.3 h, 1c1g 1.4 h, plus the build).
sections=(
    "entities mobs monsters villagers mobs-far items"
    "dense dense"
    "blocks redstone farm hoppers tnt fluids light"
    "players flight spread join-storm proxy loadtest"
    "world startup save pregen weak *"
    "1c1g 1c1g"
)
# Scenarios measured every night on top of the night's sections (#1361: Soulshale's chunk
# throughput and teleport arrival, gated against its last published nights; ~15 min).
every_night=" chunks "
# Sections per night; set in /etc/soulshale-bench-auto.conf (read at the start of every run).
sections_per_night=2
conf=/etc/soulshale-bench-auto.conf
# shellcheck disable=SC1090
[ -r "$conf" ] && . "$conf"

export HOME=$home/home RUSTUP_HOME=$home/rustup CARGO_HOME=$home/cargo
export PATH=$home/shim:$home/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export SOULSHALE_BENCH_HOST=local CARGO_TERM_COLOR=never

owner() { cat /run/soulshale-bench.owner 2> /dev/null; }
# The lock is free (taken and released at once).
bench_free() { (flock -n 8) 8>> "$lockfile"; }
# Somebody waits for the lock (a blocked flock on its inode).
waiting() {
    local ino
    ino=$(stat -c %i "$lockfile" 2> /dev/null) || return 1
    grep -- '-> FLOCK' /proc/locks | grep -q ":$ino "
}
xtask() { (cd "$src" && cargo run --locked -q -p xtask -- "$@"); }
# The night a time (epoch seconds) belongs to: 18:00 to 18:00 Europe/Berlin, named by its evening.
night_of() { TZ=Europe/Berlin date -d "@$(($1 - 18 * 3600))" +%F; }
# The sections of the next run, one per line: $sections_per_night of them from next-section on.
next_sections() {
    local n=${#sections[@]} k=$sections_per_night start=0 i next
    next=$(cat "$state/next-section" 2> /dev/null)
    for i in "${!sections[@]}"; do [ "${sections[i]%% *}" = "$next" ] && start=$i; done
    [[ $k =~ ^[1-9][0-9]*$ ]] || k=2
    [ "$k" -le "$n" ] || k=$n
    for ((i = 0; i < k; i++)); do echo "${sections[(start + i) % n]%% *}"; done
}
green() {
    curl -fsS -H 'Accept: application/vnd.github+json' \
        "$api/actions/workflows/ci.yml/runs?branch=dev&event=push&status=success&per_page=1" \
        | jq -r '.workflow_runs[0].head_sha // empty'
}

case "${1:-status}" in
    sections) next_sections; exit ;;
    status)
        echo "green dev:   $(green || echo '? (GitHub API unavailable)')"
        if [ -s "$state/last-code" ]; then
            echo "benchmarked: $(cut -c1-12 "$state/last-code"), finished $(date -u -d "@$(cat "$state/last-finished")" '+%F %H:%M UTC') ($(readlink "$out/latest"))"
        else
            echo "benchmarked: nothing yet"
        fi
        if [ -s "$state/current" ]; then
            dir=$(cat "$state/current")
            n=$(cat "$dir/steps.txt" 2> /dev/null | wc -l)
            d=$(cat "$dir/done.txt" 2> /dev/null | wc -l)
            echo "current run: ${dir##*/}, $d of $n steps done$( [ "$d" -lt "$n" ] && echo ", next: $(sed -n "$((d + 1))p" "$dir/steps.txt")")"
        else
            echo "current run: none"
        fi
        if [ -s "$state/current" ] && [ -s "$(cat "$state/current")/sections.txt" ]; then
            echo "sections:    $(paste -sd ' ' "$(cat "$state/current")/sections.txt") (this run)"
        fi
        echo "next run:    $(next_sections | paste -sd ' ') ($sections_per_night per night, $conf); last night with a run: $(cat "$state/last-night" 2> /dev/null || echo none)"
        [ -s "$state/failed-code" ] && echo "unbuildable: $(cut -c1-12 "$state/failed-code") (skipped until dev moves on)"
        if bench_free; then echo "bench lock:  free"; else echo "bench lock:  held by $(owner)"; fi
        echo "service:     $(systemctl is-active soulshale-bench-auto.service), next tick $(systemctl show -P NextElapseUSecRealtime soulshale-bench-auto.timer)"
        journalctl -q -u soulshale-bench-auto -n "${2:-15}" -o short-iso --no-pager
        exit 0
        ;;
    run)
        [ "${2:-}" = --force ] && touch "$state/force"
        [ "${2:-}" = --force ] && [ "${3:-}" = --every-night ] && touch "$state/force-every-night"
        systemctl start --no-block soulshale-bench-auto.service
        echo "started: soulshale-bench-auto status, journalctl -fu soulshale-bench-auto"
        exit 0
        ;;
    tick) ;;
    *)
        echo "usage: soulshale-bench-auto [status | run [--force [--every-night]] | tick]" >&2
        exit 2
        ;;
esac

install -d "$state" "$out/runs"
exec 9> "$state/lock"
flock -n 9 || { [ -z "${CHECK_PLAN:-}" ]; exit; }
if [ -n "${CHECK_PLAN:-}" ]; then
    [[ $CHECK_PLAN =~ ^[0-9a-f]{64}$ && $CHECK_SHA =~ ^[0-9a-f]{40}$ ]] || exit 2
    [ ! -s "$state/current" ] || { echo "unfinished series"; exit 1; }
fi
# The reservation of the bench for this tick (see `soulshale-bench lock`); it ends with the tick.
series=/run/soulshale-bench.series
echo $$ > "$series"
# The background work (`soulshale-bench yield`) is stopped while a tick works on a run and
# comes back when the tick ends and the lock is free.
trap '[ "$(cat "$series" 2> /dev/null)" = $$ ] && rm -f "$series"; exec 8>&-; soulshale-bench resume' EXIT
# Waits until runs that took the lock before the reservation are done.
wait_free() {
    local said=false
    until bench_free && ! waiting; do
        $said || echo "waiting for the bench: $(owner)"
        said=true
        sleep 30
    done
}

if [ ! -d "$src/.git" ]; then
    git clone --quiet "$repo" "$src" || { echo "cannot clone $repo"; exit 0; }
fi

# A new run when there is none to resume.
if [ ! -s "$state/current" ]; then
    sha=${CHECK_SHA:-$(green)}
    [ -n "$sha" ] || { echo "no green dev commit found (GitHub API unavailable?)"; exit 0; }
    git -C "$src" fetch --quiet origin dev || { echo "cannot fetch dev"; exit 0; }
    git -C "$src" merge-base --is-ancestor "$sha" origin/dev || exit 1
    code=$(git -C "$src" log -1 --format=%H "$sha" -- . ':(exclude)benchmarks')
    [ -n "$code" ] || { echo "${sha:0:12} is not on dev"; exit 0; }
    force=false
    if [ -e "$state/force" ] || [ -n "${CHECK_PLAN:-}" ]; then force=true; fi
    if ! $force; then
        [ "$code" = "$(cat "$state/failed-code" 2> /dev/null)" ] && exit 0
        # One run per night (#896), with the code of the day whether it changed or not.
        [ "$(night_of "$(date +%s)")" = "$(cat "$state/last-night" 2> /dev/null)" ] && exit 0
    fi
    wait_free
    dir=$out/runs/$(date -u +%Y%m%dT%H%M%SZ)-${code:0:12}
    [ ! -e "$dir" ] || exit 1
    install -d "$dir/steps" "$dir/logs"
    echo "$sha" > "$dir/sha"
    echo "$code" > "$dir/code"
    if [ -n "${CHECK_PLAN:-}" ]; then
        echo "$CHECK_PLAN" > "$dir/plan"
        tr ',' '\n' <<< "${CHECK_SECTIONS:?}" > "$dir/sections.txt"
        while read -r section; do grep -qxF "$section" "$dir/sections.txt" || exit 1; done < <(next_sections)
    elif [ -e "$state/force-every-night" ]; then
        # A section name no rotation knows: the run measures only $every_night.
        echo every-night > "$dir/sections.txt"
    else
        next_sections > "$dir/sections.txt"
    fi
    if [ -z "${CHECK_PLAN:-}" ]; then
        echo "$dir" > "$state/current"
        rm -f "$state/force" "$state/force-every-night"
    fi
    echo "new run ${dir##*/} for dev ${sha:0:12}, sections $(paste -sd ' ' "$dir/sections.txt")"
fi
soulshale-bench yield || { echo "the background work does not stop: no run now"; exit 0; }
[ -n "${CHECK_PLAN:-}" ] || dir=$(cat "$state/current")
sha=$(cat "$dir/sha")
code=$(cat "$dir/code")
id=${dir##*/}
stamp=${id%%-*}

# Builds the run's commit while holding the lock (the build would disturb a measurement);
# stops as soon as somebody waits for the lock, cargo goes on from there next time.
build() {
    exec 8>> "$lockfile"
    flock -n 8 || { exec 8>&-; return 2; }
    echo "soulshale-bench-auto: building ${code:0:12} (stops when you wait) since $(date -u '+%Y-%m-%d %H:%M UTC')" \
        > /run/soulshale-bench.owner
    if [ "$(du -sk "$src/target" 2> /dev/null | cut -f1)" -gt "$target_max_kib" ] 2> /dev/null; then
        rm -rf "$src/target"
    fi
    setsid nice -n 19 ionice -c 3 bash -ec '
        cd "$1"
        git checkout --quiet --force --detach "$2"
        rustup toolchain install --profile minimal > /dev/null
        cargo build --locked -q -p xtask
        cargo build --locked --profile release-fast -p loadbot -p soulshale -p soulshale-proxy
        cargo build --locked --profile release-fast -p soulshale-server --example chunk_bench
        # What `cargo xtask loadtest` builds (other features than with the proxy).
        cargo build --locked --profile release-fast -p loadbot -p soulshale
    ' build "$src" "$sha" > "$dir/logs/build.log" 2>&1 &
    local pid=$! rc
    while kill -0 "$pid" 2> /dev/null; do
        if waiting; then
            kill -TERM -- "-$pid" 2> /dev/null
            wait "$pid"
            exec 8>&-
            return 2
        fi
        sleep 5
    done
    wait "$pid"
    rc=$?
    exec 8>&-
    return "$rc"
}
while :; do
    wait_free
    started=$SECONDS
    build
    rc=$?
    [ "$rc" = 2 ] || break
done
case $rc in
    0) [ $((SECONDS - started)) -gt 30 ] && echo "built ${code:0:12} in $((SECONDS - started)) s" ;;
    *)
        echo "FAILED: ${code:0:12} does not build, see $dir/logs/build.log; skipped until dev moves on"
        tail -n 30 "$dir/logs/build.log"
        [ -z "${CHECK_PLAN:-}" ] || exit 1
        echo "$code" > "$state/failed-code"
        rm -f "$state/current"
        exit 1
        ;;
esac

# The steps of the run, fixed when it starts: those of its sections (a run without
# sections.txt, from before #896, measures all of them).
if [ ! -s "$dir/steps.txt" ]; then
    want=" * 1c1g loadtest "
    named="$every_night"
    if [ -s "$dir/sections.txt" ]; then
        want="$every_night"
        for s in "${sections[@]}"; do
            named+="${s#* } "
            grep -qx -- "${s%% *}" "$dir/sections.txt" && want+="${s#* } "
        done
    fi
    xtask bench list | while read -r name rest; do
        servers=$(sed -n 's/.*(\(.*\))$/\1/p' <<< "$rest" | tr -d ' ' | tr , ' ')
        if [[ $want == *" $name "* ]] || { [[ $want == *" * "* ]] && [[ $named != *" $name "* ]]; }; then
            for server in $servers; do echo "bench $name $server"; done
        fi
        if [[ $want == *" 1c1g "* ]] && [[ $weak_scenarios == *" $name "* ]]; then
            for server in $servers; do echo "weak $name $server"; done
        fi
    done > "$dir/steps.tmp.all" || exit 1
    # The 1c1g steps after the 4c8g ones.
    { grep '^bench ' "$dir/steps.tmp.all"; grep '^weak ' "$dir/steps.tmp.all"; } > "$dir/steps.tmp"
    rm -f "$dir/steps.tmp.all"
    [[ $want == *" loadtest "* ]] && echo loadtest >> "$dir/steps.tmp"
    mv "$dir/steps.tmp" "$dir/steps.txt"
    touch "$dir/done.txt"
fi
total=$(wc -l < "$dir/steps.txt")
evidence=$src/scripts/bench/series.py
finding() {
    echo "FINDING $id $*"
    soulshale-signal error bench bench "bench:$id:$1" "Benchmark $id: $1" "$*" </dev/null
}
invalidate() {
    finding invalid "Incomplete or inconsistent series. Run again from scratch."
    if [ -z "${CHECK_PLAN:-}" ]; then
        echo "$code" > "$state/failed-code"
        rm -f "$state/current"
    fi
    exit 1
}
[ "$total" -gt 0 ] || invalidate
# Old scheduled commits need their original runner until the new dev CI is green.
if [ -f "$evidence" ]; then
    if [ -n "${CHECK_PLAN:-}" ]; then
        echo "${CHECK_STEPS:?}  $dir/steps.txt" | sha256sum --quiet -c - || invalidate
    fi
    python3 "$evidence" begin "$dir" "$src" || invalidate
    if grep -qx 'bench proxy velocity' "$dir/steps.txt"; then
        wait_free
        xtask bench probe > "$dir/logs/probe.log" 2>&1 || {
            finding velocity "Reference preflight failed. See logs/probe.log"
            touch "$dir/probe.failed"
        }
    fi
elif [ -n "${CHECK_PLAN:-}" ]; then
    invalidate
fi
while :; do
    done_n=$(wc -l < "$dir/done.txt")
    [ "$done_n" -lt "$total" ] || break
    step=$(sed -n "$((done_n + 1))p" "$dir/steps.txt")
    wait_free
    started=$SECONDS
    epoch=$(date +%s)
    read -r kind name server <<< "$step"
    if [ "$kind" = bench ] || [ "$kind" = weak ]; then
        limits=()
        steps_dir=$dir/steps
        if [ "$kind" = weak ]; then
            limits=(--limits "$weak_limits")
            steps_dir=$dir/steps-$weak_limits
        fi
        # (only where the run's xtask knows --repeat)
        if [[ $repeat_scenarios == *" $name "* ]] && grep -q -- '"--repeat"' "$src/xtask/src/bench.rs"; then
            limits+=(--repeat "$repeat_runs")
        fi
        log=$dir/logs/$kind-$name-$server.log
        xtask bench "$name" --servers "$server" "${limits[@]}" > "$log" 2>&1
        rc=$?
        file=$(sed -n 's/^wrote \(.*\/results\.json\)$/\1/p' "$log" | tail -n 1)
        if [ -n "$file" ] && [ -f "$file" ]; then
            install -d "$steps_dir"
            cp "$file" "$steps_dir/$name-$server.json"
            rm -rf "$(dirname "$file")"
        fi
    else
        xtask loadtest --steps "$loadtest_steps" > "$dir/logs/loadtest.log" 2>&1
        rc=$?
    fi
    printf '%s\t%s\t%s\n' "$step" "$rc" "$((SECONDS - started))" >> "$dir/done.txt"
    if [ -f "$evidence" ]; then
        python3 "$evidence" event "$dir" "$step" "$rc" "$epoch" "$src" || finding "$step" "Check step result and exit $rc"
    fi
    echo "step $((done_n + 1))/$total $step: exit $rc after $((SECONDS - started)) s"
done

if [ -f "$evidence" ]; then
    python3 "$evidence" end "$dir" "$src" || invalidate
fi
if [ -n "${CHECK_PLAN:-}" ]; then
    [ ! -f "$dir/probe.failed" ] || invalidate
    for suffix in "" "-$weak_limits"; do
        [ -d "$dir/steps$suffix" ] || continue
        jq -s --arg date "$stamp" 'reduce .[] as $r ({}; . * $r) | .date = $date' \
            "$dir/steps$suffix"/*.json > "$dir/results$suffix.json" || invalidate
    done
    (cd "$dir" && sha256sum plan sha code sections.txt steps.txt done.txt inputs.json results*.json > complete) || invalidate
    echo "CHECKED $id"
    exit 0
fi
# The whole run: the steps merged into one results.json, rendered with the history kept here
# (`cargo xtask bench publish`); the 1c1g steps likewise into results-1c1g.json with their own
# history (benchmarks-1c1g), never mixed with the fixed profile.
render() { # <steps dir> <results file> <history dir> <copy suffix>
    jq -s --arg date "$stamp" 'reduce .[] as $r ({}; . * $r) | .date = $date' "$1"/*.json > "$2"
    [ -d "$3" ] || cp -a "$src/benchmarks" "$3"
    rsync -a --delete "$3/" "$src/benchmarks/"
    if xtask bench publish "$2" > "$dir/logs/publish$4.log" 2>&1; then
        rsync -a --delete "$src/benchmarks/" "$3/"
        cp "$3/README.md" "$dir/README$4.md"
        cp "$3/results/latest.json" "$dir/latest$4.json"
        cp "$3/results/history.json" "$dir/history$4.json"
    else
        echo "rendering $2 failed, see $dir/logs/publish$4.log"
    fi
    git -C "$src" checkout --quiet -- benchmarks
    git -C "$src" clean -fdq -- benchmarks
}
if compgen -G "$dir/steps/*.json" > /dev/null || compgen -G "$dir/steps-$weak_limits/*.json" > /dev/null; then
    if compgen -G "$dir/steps/*.json" > /dev/null; then
        render "$dir/steps" "$dir/results.json" "$out/benchmarks" ""
    fi
    if compgen -G "$dir/steps-$weak_limits/*.json" > /dev/null; then
        render "$dir/steps-$weak_limits" "$dir/results-$weak_limits.json" \
            "$out/benchmarks-$weak_limits" "-$weak_limits"
    fi
    ln -sfn "runs/$id" "$out/latest.tmp" && mv -T "$out/latest.tmp" "$out/latest"
    chown -R soulshale:soulshale "$dir"
    echo "finished ${id}: $(grep -c . "$dir/done.txt") steps, $(awk -F'\t' '$2 != 0' "$dir/done.txt" | wc -l) failed; results in $dir"
else
    echo "finished ${id} without results: every step failed, see $dir/logs"
fi
echo "$code" > "$state/last-code"
date +%s > "$state/last-finished"
[ "$(cat "$dir/sections.txt" 2> /dev/null)" = every-night ] \
    || night_of "$(date -u -d "${stamp:0:4}-${stamp:4:2}-${stamp:6:2} ${stamp:9:2}:${stamp:11:2}:${stamp:13:2}" +%s)" > "$state/last-night"
# The rotation goes on after the run's last section.
if [ -s "$dir/sections.txt" ]; then
    last=$(tail -n 1 "$dir/sections.txt")
    for i in "${!sections[@]}"; do
        if [ "${sections[i]%% *}" = "$last" ]; then
            echo "${sections[(i + 1) % ${#sections[@]}]%% *}" > "$state/next-section"
        fi
    done
fi
rm -f "$state/current"

# Bounded disk use: raw data of older runs, very old runs, raw per-server files of xtask bench.
ls -1d "$out"/runs/*/ 2> /dev/null | sort -r | tail -n +$((keep_raw + 1)) \
    | while read -r d; do rm -rf "$d/steps" "$d/steps-$weak_limits" "$d/logs"; done
find "$out/runs" -mindepth 1 -maxdepth 1 -type d -mtime +"$keep_days" -exec rm -rf {} +
find /opt/soulshale/bench/suite -mindepth 1 -maxdepth 1 -type d -mtime +"$suite_days" -exec rm -rf {} +
exit 0
EOF
# The one setting of the rotation (#896); provision writes it only when it is missing, so a value
# changed on the machine stays.
if [ ! -e /etc/soulshale-bench-auto.conf ]; then
    cat > /etc/soulshale-bench-auto.conf <<'EOF'
# soulshale-bench-auto (#896): how many sections of the benchmark series one night measures.
# The sections and their order: `sections` in /usr/local/bin/soulshale-bench-auto
# (scripts/testserver/provision.sh), now: entities dense blocks players world 1c1g. Each run takes
# the next ones, then the series starts again from the first; 6 measures the whole series
# (~10 h). Takes effect with the next run (`soulshale-bench-auto status` shows which ones).
sections_per_night=2
EOF
    echo "created /etc/soulshale-bench-auto.conf"
fi
write_if_changed /etc/systemd/system/soulshale-bench-auto.service <<'EOF'
[Unit]
Description=Benchmark series of the newest green dev when the bench is free (soulshale-bench-auto)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-bench-auto tick
# A whole series takes hours; the timer starts no second one while this runs.
TimeoutStartSec=infinity
EOF
write_if_changed /etc/systemd/system/soulshale-bench-auto.timer <<'EOF'
[Unit]
Description=Resume or start the benchmark series every 10 minutes (soulshale-bench-auto)
[Timer]
OnBootSec=5min
OnCalendar=*:0/10
AccuracySec=10s
[Install]
WantedBy=timers.target
EOF
install -d /etc/systemd/system/soulshale-bench-auto.timer.d
write_if_changed /etc/systemd/system/soulshale-bench-auto.timer.d/night-only.conf <<'EOF'
# The benchmark series only at night (03:00-06:59 Europe/Berlin); daytime is for short developer runs.
# Since #896 one run of a few sections per night: once it is done, the night's ticks end at once and
# the bench is free (the reservation /run/soulshale-bench.series lasts only while a tick works).
[Timer]
OnBootSec=
OnCalendar=
OnCalendar=*-*-* 03..06:00/10:00 Europe/Berlin
EOF
# Starts the background work again (`soulshale-bench resume`) when a benchmark ended without
# doing it (killed lock holder): only while the bench is free.
write_if_changed /etc/systemd/system/soulshale-bench-resume.service <<'EOF'
[Unit]
Description=Start the background work again when the bench is free (soulshale-bench resume)
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-bench resume
EOF
write_if_changed /etc/systemd/system/soulshale-bench-resume.timer <<'EOF'
[Unit]
Description=Start the background work again when the bench is free, every 10 minutes
[Timer]
OnBootSec=3min
OnCalendar=*:5/10
AccuracySec=10s
[Install]
WantedBy=timers.target
EOF
    systemctl daemon-reload
    systemctl enable --quiet --now soulshale-bench-resume.timer
    if [ "${SOULSHALE_BENCH_AUTO:-on}" = off ]; then
        # Stops only the timer: a series already running finishes its current tick.
        systemctl disable --quiet --now soulshale-bench-auto.timer
        echo "soulshale-bench-auto.timer off (the nightly series runs on another benchmark machine)"
    else
        systemctl enable --quiet --now soulshale-bench-auto.timer
    fi
    echo "== done (role bench)"
    exit 0
fi

echo "== proxy (soulshale-proxy on 30010; Paper with modern forwarding on 30011)"
for port in 30001 30002 30040; do
    install -d "/etc/systemd/system/soulshale@$port.service.d"
    write_if_changed "/etc/systemd/system/soulshale@$port.service.d/proxy.conf" <<'EOF'
[Service]
EnvironmentFile=/etc/soulshale-test/proxy-backend.env
EOF
done

echo "== Bedrock (UDP 30019 in front of Soulshale 30001)"
install -d /etc/systemd/system/soulshale@30001.service.d
write_if_changed /etc/systemd/system/soulshale@30001.service.d/bedrock.conf <<'EOF'
[Service]
Environment=SOULSHALE_BEDROCK__ENABLED=true
Environment=SOULSHALE_BEDROCK__PORT=30019
EOF

# Paper behind the proxy: offline mode in server.properties, identities from the proxy.
install -d -o minecraft -g minecraft /opt/paper-proxy /opt/paper-proxy/config
ln -sfn "$jar" /opt/paper-proxy/paper.jar
echo "eula=true" > /opt/paper-proxy/eula.txt
props=/opt/paper-proxy/server.properties
touch "$props"
set_prop() {
    if grep -q "^$1=" "$props"; then
        sed -i "s|^$1=.*|$1=$2|" "$props"
    else
        echo "$1=$2" >> "$props"
    fi
}
set_prop server-port 30011
set_prop online-mode false
set_prop white-list true
set_prop enforce-whitelist true
set_prop motd "Soulshale test: Paper behind the proxy"
set_prop enable-rcon true
set_prop rcon.port 25577
set_prop rcon.password "$rcon_password"
cp /opt/paper/whitelist.json /opt/paper/ops.json /opt/paper-proxy/
global=/opt/paper-proxy/config/paper-global.yml
[ -f "$global" ] || cp /opt/paper/config/paper-global.yml "$global"
sed -i "/^  velocity:/,/^  [a-z]/{s/^    enabled: .*/    enabled: true/;s/^    online-mode: .*/    online-mode: true/;s/^    secret: .*/    secret: '$secret'/}" "$global"
chown -R minecraft:minecraft /opt/paper-proxy
write_if_changed /etc/systemd/system/paper-proxy.service <<'EOF'
[Unit]
Description=Paper behind soulshale-proxy (modern forwarding, port 30011)
After=network-online.target
[Service]
User=minecraft
WorkingDirectory=/opt/paper-proxy
ExecStart=/usr/bin/java -Xms512M -Xmx1536M -jar paper.jar --nogui
Restart=always
RestartSec=5
[Install]
WantedBy=multi-user.target
EOF

install -d -o soulshale -g soulshale /opt/soulshale-proxy
install -m 600 -o soulshale -g soulshale /etc/soulshale-test/forwarding.secret \
    /opt/soulshale-proxy/forwarding.secret
proxy_config_changed=$(write_if_changed /opt/soulshale-proxy/proxy.toml <<'EOF'
# soulshale-proxy on the test server. Installed by scripts/testserver/provision.sh.
bind = "0.0.0.0:30010"
online-mode = true
motd = "Soulshale test: proxy (/server to switch)"
max-players = 100
forwarding-secret-file = "forwarding.secret"
try = ["soulshale", "import", "paper"]

[servers]
soulshale = "127.0.0.1:30001"
import = "127.0.0.1:30002"
paper = "127.0.0.1:30011"
# Plugin test server: not in `try`, players switch with /server plugins.
plugins = "127.0.0.1:30040"

[permissions]
server = ["*"]
glist = ["*"]

# Bedrock players join the proxy's network on UDP 30020.
[bedrock]
enabled = true
bind = "0.0.0.0:30020"
EOF
)
[ -z "$proxy_config_changed" ] || echo "$proxy_config_changed"
# The proxy's console (stdin) is a FIFO like the instances': `soulshale-console proxy <command>`.
proxy_socket_changed=$(write_if_changed /etc/systemd/system/soulshale-proxy-console.socket <<'EOF'
[Unit]
Description=Console FIFO of soulshale-proxy
[Socket]
ListenFIFO=/run/soulshale-console/proxy
SocketMode=0600
RemoveOnStop=true
Service=soulshale-proxy.service
EOF
)
proxy_service_changed=$(write_if_changed /etc/systemd/system/soulshale-proxy.service <<'EOF'
[Unit]
Description=soulshale-proxy on port 30010
After=network-online.target soulshale-proxy-console.socket
Wants=network-online.target
Requires=soulshale-proxy-console.socket
[Service]
User=soulshale
Group=soulshale
WorkingDirectory=/opt/soulshale-proxy
ExecStart=/opt/soulshale-proxy/soulshale-proxy
Sockets=soulshale-proxy-console.socket
StandardInput=socket
StandardOutput=journal
StandardError=journal
Environment=RUST_BACKTRACE=1
Restart=always
RestartSec=5
LimitNOFILE=65536
MemoryMax=1G
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/opt/soulshale-proxy
[Install]
WantedBy=multi-user.target
EOF
)
proxy_unit_changed=$proxy_socket_changed$proxy_service_changed
[ -z "$proxy_socket_changed" ] || echo "$proxy_socket_changed"
[ -z "$proxy_service_changed" ] || echo "$proxy_service_changed"
write_if_changed /usr/local/bin/soulshale-proxy-deploy 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-proxy-deploy < soulshale-proxy-binary
# Installs the binary as /opt/soulshale-proxy/soulshale-proxy and (re)starts the proxy.
# Only soulshale-autodeploy (SOULSHALE_DEPLOY_AUTO=1) deploys here: the proxy follows dev.
# Installed by scripts/testserver/provision.sh.
set -euo pipefail
if [ "${SOULSHALE_DEPLOY_AUTO:-}" != 1 ]; then
    echo "the proxy runs the newest green dev (soulshale-autodeploy): land on dev instead" >&2
    exit 2
fi
dir=/opt/soulshale-proxy
tmp=$(mktemp -p "$dir" .proxy.XXXXXX)
cat > "$tmp"
[ -s "$tmp" ] || { rm -f "$tmp"; echo "no binary on stdin" >&2; exit 2; }
chmod 755 "$tmp"
chown soulshale:soulshale "$tmp"
mv -f "$tmp" "$dir/soulshale-proxy"
systemctl enable --quiet soulshale-proxy.service
systemctl restart soulshale-proxy.service
sleep 1
systemctl --no-pager --lines=10 status soulshale-proxy.service || true
EOF

echo "== session recording (Soulshale 30001 and 30100, #152)"
# Every session of the players on 30001 and 30100 is recorded (world snapshot + packets) for
# replays against Vanilla (`cargo xtask parity replay 30001:latest`). soulshale-disk-guard prunes
# old sessions.
recording_ports=(30001 30100)
# soulshale-test2 copies the recordings for its nightly replay (#257) with its own key, which
# may only read them (rrsync -ro): /srv/soulshale-recordings/<port> is a read-only bind mount of
# the recordings of each recorded instance (rrsync refuses links out of its folder).
# `cargo xtask testserver provision` passes the key.
install -d -m 755 /srv/soulshale-recordings
for port in "${recording_ports[@]}"; do
    install -d -o soulshale -g soulshale "/opt/soulshale/$port" "/opt/soulshale/$port/recordings"
    [ -L "/srv/soulshale-recordings/$port" ] && rm "/srv/soulshale-recordings/$port"
    mount_unit=$(systemd-escape -p --suffix=mount "/srv/soulshale-recordings/$port")
    write_if_changed "/etc/systemd/system/$mount_unit" <<EOF
[Unit]
Description=Session recordings of Soulshale $port for the nightly replay (read-only)
[Mount]
What=/opt/soulshale/$port/recordings
Where=/srv/soulshale-recordings/$port
Type=none
Options=bind,ro
[Install]
WantedBy=multi-user.target
EOF
    systemctl daemon-reload
    systemctl enable --quiet --now "$mount_unit"
done
if [ -n "${SOULSHALE_RECORDINGS_READER:-}" ]; then
    reader="restrict,command=\"/usr/bin/rrsync -ro /srv/soulshale-recordings\" $SOULSHALE_RECORDINGS_READER"
    install -d -m 700 /root/.ssh
    touch /root/.ssh/authorized_keys
    if ! grep -qxF "$reader" /root/.ssh/authorized_keys; then
        sed -i '/ soulshale-test2-recordings$/d' /root/.ssh/authorized_keys
        echo "$reader" >> /root/.ssh/authorized_keys
        echo "updated /root/.ssh/authorized_keys (recordings reader)"
    fi
fi
install -d /etc/systemd/system/soulshale@30001.service.d
write_if_changed /etc/systemd/system/soulshale@30001.service.d/session-recording.conf <<'EOF'
[Service]
Environment=SOULSHALE_DEBUG__SESSION_RECORDING=true
EOF
systemctl daemon-reload

echo "== chunk generation test server (Soulshale 30030: flight, no movement checks)"
# Players fly fast through new terrain to test chunk generation and loading: the server never
# teleports them back ("moved too quickly": the game rules `player_movement_check` and
# `elytra_movement_check`, stored in the world) and never kicks them for flying (`allow-flight`).
install -d /etc/systemd/system/soulshale@30030.service.d
write_if_changed /etc/systemd/system/soulshale@30030.service.d/chunk-test.conf <<'EOF'
[Service]
Environment=SOULSHALE_MOVEMENT__WRONG_MOVEMENT_CHECK=false
EOF
install -d -o soulshale -g soulshale /opt/soulshale/30030
props30030=/opt/soulshale/30030/server.properties
[ -f "$props30030" ] || install -o soulshale -g soulshale -m 644 /dev/null "$props30030"
for kv in allow-flight=true view-distance=16 simulation-distance=10 spawn-protection=0; do
    grep -q "^${kv%%=*}=" "$props30030" && sed -i "s|^${kv%%=*}=.*|$kv|" "$props30030" \
        || echo "$kv" >> "$props30030"
done
for rule in player_movement_check elytra_movement_check; do
    soulshale-console 30030 gamerule "$rule" false \
        || echo "30030: run 'gamerule $rule false' on its console once it runs"
done

echo "== distant terrain test server (Soulshale 30060: Distant Horizons 3.4)"
# A world of its own for players with the Distant Horizons mod: profile balanced, no whitelist
# (soulshale-deploy), plugins on. soulshale-autodeploy installs plugins/soulshale-distant.soul of
# each dev build (docs/distant.md). The plugin only reads chunks that exist: pregenerate the area
# around spawn once (`soulshale-console 30060 soulshale pregen start spawn radius <blocks> shape
# circle`, then `soulshale pregen confirm`); a pregeneration goes on after restarts.
install -d /etc/systemd/system/soulshale@30060.service.d
write_if_changed /etc/systemd/system/soulshale@30060.service.d/distant.conf <<'EOF'
[Service]
Environment=SOULSHALE_PROFILE=balanced
Environment=SOULSHALE_PLUGINS__ENABLED=true
EOF
systemctl daemon-reload
install -d -o soulshale -g soulshale /opt/soulshale/30060 /opt/soulshale/30060/plugins
props30060=/opt/soulshale/30060/server.properties
[ -f "$props30060" ] || install -o soulshale -g soulshale -m 644 /dev/null "$props30060"
for kv in server-port=30060 online-mode=true white-list=false enforce-whitelist=false; do
    grep -q "^${kv%%=*}=" "$props30060" && sed -i "s|^${kv%%=*}=.*|$kv|" "$props30060" \
        || echo "$kv" >> "$props30060"
done

echo "== public test server (Soulshale 30100: friends, session recording, #375)"
# Public: no whitelist, survival, difficulty normal, a world of its own (random seed, Anvil), profile
# vanilla so its recorded sessions replay against Vanilla. The test accounts keep OP 4 (ops.json
# from Paper) but are not forced into creative mode here. Tighter limits than the other
# instances, so a crowd of players cannot starve them (2 cores, 1.5 GiB on this machine).
install -d /etc/systemd/system/soulshale@30100.service.d
write_if_changed /etc/systemd/system/soulshale@30100.service.d/public.conf <<'EOF'
[Service]
Environment=SOULSHALE_DEBUG__SESSION_RECORDING=true
# Session recordings need the world in Vanilla's region files.
Environment=SOULSHALE_STORAGE__WORLD_FORMAT=anvil
# A backup every day (Soulshale's backup.*), the newest 3 kept.
Environment=SOULSHALE_BACKUP__INTERVAL=1440
Environment=SOULSHALE_BACKUP__KEEP=3
# Replaces the unit's ExecStartPre (testserver-creative): nobody is forced into creative here.
ExecStartPre=
MemoryMax=1536M
MemorySwapMax=0
# Protected from reclaim (its code and world pages stay in memory when the machine runs short;
# the slices above it carry the same protection, see "load isolation") and the last one the
# OOM killer picks.
MemoryMin=1G
MemoryLow=1536M
OOMScoreAdjust=-600
CPUQuota=200%
CPUWeight=50
IOWeight=50
EOF
install -d -o soulshale -g soulshale /opt/soulshale/30100
props30100=/opt/soulshale/30100/server.properties
[ -f "$props30100" ] || install -o soulshale -g soulshale -m 644 /dev/null "$props30100"
for kv in white-list=false enforce-whitelist=false gamemode=survival force-gamemode=false \
    difficulty=normal view-distance=10 simulation-distance=10 spawn-protection=128 max-players=50; do
    grep -q "^${kv%%=*}=" "$props30100" && sed -i "s|^${kv%%=*}=.*|$kv|" "$props30100" \
        || echo "$kv" >> "$props30100"
done
# Two lines with legacy colour codes, escaped for server.properties (\u00A7 = section sign):
# "Soulshale Minecraft <version>" (the name bold yellow, the version grey) and
# "Survival world · resets every Monday" (green, the reset grey). Both fit the server list.
# The version is the running build's: soulshale-motd renders {mc} on every update.
write_if_changed /opt/soulshale/30100/motd.template <<'EOF'
\u00A7e\u00A7lSoulshale \u00A77Minecraft {mc}\n\u00A7aSurvival world \u00A77\u00B7 resets every Monday
EOF
soulshale-motd render /opt/soulshale/30100
# Configuration and data cache like 30001, without its test bot.
if [ ! -f /opt/soulshale/30100/soulshale.toml ] && [ -f /opt/soulshale/30001/soulshale.toml ]; then
    grep -v '^test-bots' /opt/soulshale/30001/soulshale.toml > /opt/soulshale/30100/soulshale.toml
    chown soulshale:soulshale /opt/soulshale/30100/soulshale.toml
fi
if [ ! -d /opt/soulshale/30100/cache ] && [ -d /opt/soulshale/30001/cache ]; then
    cp -a /opt/soulshale/30001/cache /opt/soulshale/30100/cache
fi
# Every player who joins gets a short info in chat (soulshale-join-notice@<port>, see below).
rm -rf /etc/soulshale-test/join-notice

echo "== terrain self-check (Soulshale 30001, 30002, 30030 and 30100, #367)"
# Every 32nd generated chunk is built a second time on its own and compared; a difference logs
# "Terrain self-check: chunk X, Z differs in N blocks". Costs about 1/32 of the terrain stage, only
# while chunks are generated. `soulshale-autodeploy status` counts the lines of the last 24 h.
# Takes effect with the next restart (the next deploy).
for port in 30001 30002 30030 30100; do
    install -d "/etc/systemd/system/soulshale@$port.service.d"
    write_if_changed "/etc/systemd/system/soulshale@$port.service.d/verify-terrain.conf" <<'EOF'
[Service]
Environment=SOULSHALE_VERIFY_TERRAIN=32
EOF
done
systemctl daemon-reload

echo "== 128-MiB test server (Soulshale 30128: a release build under a small machine's limits)"
# Deployed by hand (soulshale-deploy 30128 < release binary), not by soulshale-autodeploy. A real
# unit (soulshale@30128 with this drop-in, enabled below when the instance exists), so it comes
# back after a reboot: 128 MiB without swap, one CPU, low CPU weight; the rule profile comes from
# its soulshale.toml (the template's SOULSHALE_PROFILE is dropped).
install -d /etc/systemd/system/soulshale@30128.service.d
write_if_changed /etc/systemd/system/soulshale@30128.service.d/small.conf <<'EOF'
[Service]
Environment=
Environment=RUST_BACKTRACE=1
MemoryMax=128M
MemorySwapMax=0
CPUQuota=100%
CPUWeight=20
Restart=on-failure
EOF

echo "== no replay viewer (Soulshale 30101 and its recording library are removed)"
# The in-game replay viewer is gone: its instance, the library of recording copies (the
# originals stay in /opt/soulshale/<port>/recordings), its sync timer and the key that wrote the
# nightly's summaries into the library.
if [ -e /etc/systemd/system/soulshale-replays-sync.timer ] || [ -d /opt/soulshale/30101 ]; then
    for unit in soulshale-replays-sync.timer soulshale@30101.service soulshale-join-notice@30101.service \
        soulshale-footer@30101.timer soulshale-creative@30101.path; do
        systemctl disable --quiet --now "$unit" 2> /dev/null || true
    done
    rm -rf /etc/systemd/system/soulshale@30101.service.d /var/lib/soulshale-replays /opt/soulshale/30101
    rm -f /etc/systemd/system/soulshale-replays-sync.service \
        /etc/systemd/system/soulshale-replays-sync.timer /usr/local/bin/soulshale-replays-sync
    systemctl daemon-reload
fi
[ ! -f /root/.ssh/authorized_keys ] || sed -i '/ soulshale-test2-verdicts$/d' /root/.ssh/authorized_keys

echo "== no daily world resets (30100: weekly reset of the private deployment, daily backups)"
# The daily reset of 30100 is gone: its timer, units and script are removed. Earlier resets stay
# archived in /var/lib/soulshale-world-archive/30100/.
systemctl disable --quiet --now soulshale-world-reset@30100.timer 2> /dev/null || true
rm -rf /usr/local/bin/soulshale-world-reset /etc/systemd/system/soulshale-world-reset@.service \
    /etc/systemd/system/soulshale-world-reset@.timer /etc/systemd/system/soulshale-world-reset@30100.service.d
systemctl daemon-reload

echo "== join info (soulshale-join-notice@<port>: info in chat for every player who joins)"
# Soulshale has no join message setting yet: a watcher follows the instance's journal and sends
# the info with tellraw through the console: a framed header, aligned rows (version and dev
# commit, update time, profile and distances, the instance's hardware share), notices
# (recording with details on hover, how to report bugs) and the links as clickable words.
# All read when the player joins, so it is never stale; every line fits the chat width.
write_if_changed /usr/local/bin/soulshale-join-notice 755 <<'EOF'
#!/usr/bin/env python3
"""Usage: soulshale-join-notice <port> (soulshale-join-notice@<port>.service)

Sends a short welcome (tellraw) to every player who logs in to Soulshale instance <port>:
a framed header, label/value rows (version, update, profile, hardware), notices and the links.
Every line fits the default chat width (320 px; measured with the glyph widths below).
Installed by scripts/testserver/provision.sh."""
import json, os, re, subprocess, sys, threading, time
from pathlib import Path
from weakref import WeakValueDictionary

port = sys.argv[1] if len(sys.argv) > 1 else "30001"
unit = f"soulshale@{port}.service"
public = port == "30100"
LOGIN = re.compile(r"\]: ([.A-Za-z0-9_]{1,17})\[[^\]]*\] logged in with entity id ")
BACK = re.compile(r"\]: ([.A-Za-z0-9_]{1,17}) is back after the restart ")
WIDTH = 300  # px; the chat is 320 px wide at the default settings, the rest is slack
# Advance in px of the default font (glyph + 1 px); 6 for everything else in ASCII. Symbols
# outside it come from the Unicode font (9). Bold adds 1 px per character.
NARROW = {" ": 4, "!": 2, "'": 2, ",": 2, ".": 2, ":": 2, ";": 2, "|": 2, "i": 2, "`": 3,
          "l": 3, "\"": 4, "(": 4, ")": 4, "*": 4, "I": 4, "[": 4, "]": 4, "t": 4, "{": 4,
          "}": 4, "<": 5, ">": 5, "f": 5, "k": 5, "@": 7, "~": 7, "·": 2}


def px(text, bold=False):
    return sum(NARROW.get(c, 6 if ord(c) < 128 else 9) + bold for c in text)


def t(text, color="gray", **style):
    return {"text": text, "color": color, **style}


def gap(width, color="gray", strike=False):
    """Components of exactly `width` px of (struck-through) spaces."""
    width = max(width, 12)
    bold = width % 4  # 5 px spaces: 4a + 5b = width
    parts = [t(" " * ((width - 5 * bold) // 4), color, strikethrough=strike)]
    if bold:
        parts.append(t(" " * bold, color, bold=True, strikethrough=strike))
    return parts


def width_of(parts):
    return sum(px(p["text"], p.get("bold", False)) for p in parts)


def rule(middle):
    """A centred line: a gold rule on both sides of `middle` (components)."""
    side = (WIDTH - width_of(middle) - 2 * 4) // 2
    return gap(side, "gold", True) + [t(" ")] + middle + [t(" ")] + gap(side, "gold", True)


def show(prop):
    return subprocess.run(["systemctl", "show", unit, "-p", prop, "--value"],
                          capture_output=True, text=True).stdout.strip()


def resource_rows():
    """Use the tab list's cgroup metrics, sampled afresh just before sending."""
    root = Path("/sys/fs/cgroup")
    group = show("ControlGroup")
    if not group.endswith("/" + unit):
        return [("Usage", "unavailable")]
    directory = root / group.lstrip("/")

    def counter(file, key):
        fields = dict(line.split() for line in (directory / file).read_text().splitlines())
        return int(fields[key])

    try:
        inode = directory.stat().st_ino
        start = time.monotonic()
        before = counter("cpu.stat", "usage_usec")
        time.sleep(0.5)
        used = counter("cpu.stat", "usage_usec") - before
        elapsed = time.monotonic() - start
        memory = int((directory / "memory.current").read_text()) - counter("memory.stat", "inactive_file")
        limits, quotas = [], []
        current = directory
        while current != root:
            limit = (current / "memory.max").read_text().strip()
            quota, period = (current / "cpu.max").read_text().split()
            if limit != "max":
                limits.append(int(limit))
            if quota != "max":
                quotas.append(int(quota) / int(period))
            current = current.parent
        if directory.stat().st_ino != inode or used < 0 or memory < 0:
            return [("Usage", "unavailable")]
    except (OSError, KeyError, ValueError, ZeroDivisionError):
        return [("Usage", "unavailable")]
    ram = f"{memory / 2**20:.0f}"
    cores = used / 1e6 / elapsed
    cpu = "<0.01" if 0 < cores < 0.01 else f"{cores:.2f}"
    if limits:
        ram += f" / {min(limits) / 2**20:g}"
    if quotas:
        cpu += f" / {min(quotas):g}"
    return [("RAM", f"{ram} MiB"), ("CPU", f"{cpu} cores · Hold Tab for live usage")]


def props():
    out = {}
    try:
        for line in open(f"/opt/soulshale/{port}/server.properties"):
            k, _, v = line.strip().partition("=")
            out[k] = v
    except OSError:
        pass
    return out


def ago(seconds):
    m = int(seconds // 60)
    if m < 1:
        return "just now"
    if m < 60:
        return f"{m} min ago"
    if m < 48 * 60:
        return f"{m // 60} h ago"
    return f"{m // 1440} days ago"


def message():
    log = subprocess.run(["journalctl", "-q", "-u", unit, "-n", "3000", "-o", "cat"],
                         capture_output=True, text=True).stdout
    m = re.findall(r"Starting Soulshale (\S+) \(Minecraft [^,]+, (\w+)\)", log)
    version, sha = m[-1] if m else ("?", "?")
    try:
        mtime = os.path.getmtime(f"/opt/soulshale/{port}/soulshale")
        updated = time.strftime("%-d %b %H:%M UTC", time.gmtime(mtime)) + " · " + ago(time.time() - mtime)
    except OSError:
        updated = "?"
    env = show("Environment")
    profile = (re.findall(r"SOULSHALE_PROFILE=(\S+)", env) or ["balanced"])[-1]
    cpu = "CPU"
    for line in open("/proc/cpuinfo"):
        if line.startswith("model name"):
            cpu = line.split(":", 1)[1]
            cpu = re.sub(r"\(R\)|\(TM\)|CPU|@.*|\d+-Core Processor|Processor|^\s*(AMD|Intel)", "", cpu)
            cpu = " ".join(cpu.split())
            break
    p = props()
    dot = " · "

    rows = [("Version", f"{version}{dot}dev {sha}"),
            ("Updated", updated),
            ("Profile", f"{profile}{dot}view {p.get('view-distance', '10')}{dot}sim {p.get('simulation-distance', '10')}")]
    if public:
        rows.append(("Hardware", cpu))
        rows.extend(resource_rows())
    else:
        quota = show("CPUQuotaPerSecUSec")
        cores = float(quota[:-1]) if re.fullmatch(r"[\d.]+s", quota) else os.cpu_count()
        mem = show("MemoryMax")
        ram = f"{int(mem) / 2**30:g} GiB" if mem.isdigit() else "no limit"
        rows.append(("Hardware", f"{cpu}{dot}{cores:g} cores{dot}{ram}"))
    indent = 12
    label_w = max(px(label) for label, _ in rows) + 12
    header = ([t("Public test server", "gold", bold=True)] if public else
              [t("Soulshale", "gold", bold=True), t(" "), t("Test server", "gray")])
    lines = [rule(header)] if public else [[t("")], rule(header)]
    for label, value in rows:
        while px(value) > WIDTH - indent - label_w and len(value) > 4:
            value = value[:-2] + "…"
        lines.append(gap(indent) + [t(label, "gold")] + gap(label_w - px(label)) + [t(value, "white")])
    if not public:
        lines.append([t("")])
    notices = []
    if "SOULSHALE_DEBUG__SESSION_RECORDING=true" in env:
        hover = t("Your gameplay is recorded to replay it against Vanilla\nand find differences. "
                  "No chat, names, UUIDs or\naddresses are stored.", "gray")
        notices.append([t("● ", "red"), t("Sessions recorded anonymously", "gray", underlined=False,
                                               hover_event={"action": "show_text", "value": hover})])
    issues = "https://github.com/hthoene/soulshale/issues/new/choose"
    notices.append([t("✎ ", "aqua"), t("Found a bug? ", "gray"),
                    t("Report it on GitHub", "aqua", underlined=True,
                      click_event={"action": "open_url", "url": issues},
                      hover_event={"action": "show_text", "value": t(
                          "Opens GitHub issues – please add time, place and what happened",
                          "gray")})])
    for n in notices:
        lines.append(gap(indent) + n)

    def link(word, url):
        return t(word, "aqua", underlined=True,
                 click_event={"action": "open_url", "url": url},
                 hover_event={"action": "show_text", "value": t(url, "gray")})
    lines.append(rule([link("Website", "https://soulshale.org"), t(dot, "dark_gray"),
                       link("Docs", "https://docs.soulshale.org")]))
    if not public:
        lines.append([t("")])
    out = [""]
    for i, line in enumerate(lines):
        out += ([t("\n")] if i else []) + line
    return out, lines


pending = WeakValueDictionary()


def send(name):
    try:
        out, _ = message()
    except Exception as e:  # never stop the watcher
        print(f"join info for {name}: {e}", file=sys.stderr)
        return
    if public and pending.get(name) is not threading.current_thread():
        return
    payload = json.dumps(out, ensure_ascii=False, separators=(",", ":"))
    subprocess.run(["soulshale-console", port, f"tellraw {name} {payload}"], capture_output=True)


if __name__ == "__main__":
    journal = subprocess.Popen(["journalctl", "-q", "-f", "-n", "0", "-o", "cat", "-u", unit],
                               stdout=subprocess.PIPE, text=True)
    for line in journal.stdout:
        if public and (back := BACK.search(line)):
            timer = pending.pop(back.group(1), None)
            if timer:
                timer.cancel()
            continue
        m = LOGIN.search(line)
        if m:
            # The client shows chat once it has loaded the world.
            name = m.group(1)
            timer = threading.Timer(3, send, (name,))
            if public:
                if previous := pending.get(name):
                    previous.cancel()
                pending[name] = timer
            timer.start()
EOF
write_if_changed /etc/systemd/system/soulshale-join-notice@.service <<'EOF'
[Unit]
Description=Info in chat for players who join Soulshale instance %i
After=systemd-journald.service
[Service]
ExecStart=/usr/local/bin/soulshale-join-notice %i
Restart=always
RestartSec=10
MemoryMax=64M
[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
for port in 30001 30002 30030 30040 30060 30100; do
    systemctl enable --quiet "soulshale-join-notice@$port.service"
    systemctl restart "soulshale-join-notice@$port.service"
done

echo "== no tab-list footer helper (the plugin soulshale-tablist shows the numbers on 30100)"
# soulshale-footer@<port> set the footer through `/soulshale tablist`, which the server no
# longer has; the public server gets the plugin below instead.
for unit in $(systemctl list-unit-files --no-legend 'soulshale-footer@*' 2> /dev/null | awk '{print $1}') \
    $(systemctl list-units --all --no-legend 'soulshale-footer@*' 2> /dev/null | awk '{print $1}'); do
    systemctl disable --quiet --now "$unit" 2> /dev/null || true
done
if [ -e /etc/systemd/system/soulshale-footer@.timer ] || [ -e /usr/local/bin/soulshale-footer ]; then
    rm -f /usr/local/bin/soulshale-footer /etc/systemd/system/soulshale-footer@.service \
        /etc/systemd/system/soulshale-footer@.timer
    rm -rf /run/soulshale-footer
    systemctl daemon-reload
fi

echo "== public server plugins (Soulshale 30100: voice chat and tab-list numbers)"
# soulshale-autodeploy installs plugins/soulshale-<name>.soul of each dev build it brings to 30100
# (built by CI from plugins/soulshale-<name>): the voice chat for the Simple Voice Chat mod
# (docs/voice.md; UDP on the game port 30100, forwarded like TCP) and live RAM and CPU in the
# tab-list footer (docs/tablist.md). Neither makes a plugin intervention, so the recorded
# sessions stay comparable with Vanilla. They load with the next restart of 30100 (its update,
# or `soulshale-console 30100 "soulshale restart 0"`).
install -d -o soulshale -g soulshale /opt/soulshale/30100/plugins
write_if_changed /etc/systemd/system/soulshale@30100.service.d/plugins.conf <<'EOF'
[Service]
Environment=SOULSHALE_PLUGINS__ENABLED=true
EOF
systemctl daemon-reload
voice_config=/opt/soulshale/30100/plugins/soulshale-voice/config.toml
if [ ! -f "$voice_config" ]; then
    install -d -o soulshale -g soulshale "${voice_config%/*}"
    printf 'port = -1\n' > "$voice_config"
    chown soulshale:soulshale "$voice_config"
else
    sed -i 's/^port = .*/port = -1/' "$voice_config"
fi

echo "== server icon (the Soulshale logo, 64x64, on every Soulshale test instance)"
# Read at start: an instance shows it after its next restart (deploy). Not on the benchmark
# instance 30901 nor on the Paper servers.
base64 -d > /etc/soulshale-test/server-icon.png <<'EOF'
iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAHsklEQVR4nORba0wUVxQ+d3Z5BKsxUAvyKlqNBgpYo/6oLVrb1MXE
YNI2pvgA1EjqAwEDaFuJkQruIizaaittkcqjsYYoMVHaGHnUNtE2rZS4SVNtjWsNqOWHVgR3dm7PhV0yLCy7szOzu9TvB8ycnbn3
zpn7fffOuedy8JSDg6ccWvAR/j6/do5AoIodcxRyo1LrfwcfgICXce/Shsn9/z4pAaBbsXrbC6A8Hh8JfiZwz7RXah6CF+E1B1C6
lzN/90cmUCglQMLHvAZoD7bo/Zg3Z9cSslcAL8ArDjC3pC/Cjl6Nh8lu3tIJIGyO0TVeAZWhqgNun1sTTQmUYS1rsCqJdVHsENBA
KOyOXtFwG1SCKg6g51KDzFxYITZ+F9YQAnJAoQ+deCBG+MdAVpwfAIWhuANutaSnAeUq8H2/AAoC+8MNIMLOWF1jMygIxRxgPv9u
EoDmMJa4BNQEhXacvGQrNWzKdoC55Z1QoEFleLgJS/PSxGpo2AQY2BejO9ULMuCxA2jrUq15ICobC9iHxYSCT0B7KUBxzPLZn3o6
bHrkgFvfpqcQSo7h7XPBP9BJiZATu7yxAyRCkgO6L6TPtPCcAQ/fAv9EU4BWKIx4o/FPd29wywF3zq4MsWqn7KFA8lDdg8CPgaPF
AAFq1PAPSiJXnu1zdT1xURjBWdxqQgi+dRIDEwrUTCktxNnkSXxp1NlV4zrgztnNIULAo2vohziYgMDnvslZJiVErqzuc36NC9xu
WZuM7vsJDwNgYsGCD7cwWlffOd5FLsftwQII3QkTD/muHp7B7VHA3LLmDF6eBhMCtDlG17DKnSud9oCLhqQRQ13wQNA6xinwc7A2
sraKbRUZ050O204dgGGqwo6DL8Xbz6elsUgNYV61gP/Cwto41NYhHM6KiCdEKHR2g1MH4Md4kECF5kv6OZPtNsYpHFpywU+BkaYc
Me/1G56dbBWAfT06nbuML4KUzrKSoDqxKTa14SjjGPgZcKT6JlpX95nYFigE1KFXZo13n8tRAAtOazMkvSe2+aEeXNdaQrLEBmNW
BLaZuhRtdz9fD108kDAcz/MzPegXBJomnuxUbHguGd/cIXdudtcBARynOeOoBxjy2g6+x/bnVzSY7CeM95zA4ZDt3sRNSgAjzlEP
olPrjzHugY/A6o7R1X8htg3yHtvqbhmSIjhMD1r1idvENhv3roP3MYr3VVkR29zhvRiSQ1j4ZVgp1gPGPcZBPOwH72FM3uPXayVI
hCcxvFF6YOOg1/QAe+IWObwXw9Mg5ig9YFz0hh6wOmJ19cfFNqm8F8PjKC7Tg3ZD0g6xzQt6YHLkfWVm+A6pvBdDVhgbnVDednDe
Qvu5ynrA+D6C91WZEQtx+lsOMiA3jh8AgnC61Thvqt3AuMk4CgoDv9uzkGbDvcuYGTcVv1dOg8xAjRILGVHEInwtNjCOKqsHpAYn
XiPKI9CPdZIokAmlVnJ0beXJ+WKDjasmkA8TH6TZKjYYM6fno4N1oACUW8qiVO+oB/iP6YHL0PQ4GCxjxmu1w5rCeM/qAoWg5Fqe
1lEPGGcZd8FDOOU9US63SenFzFF6MMRdUgNSQaFaLd6LocZqrq5Nn1QgNtg4LEUPTHywdsQcA7t+gVK8F0Od5WwCpWI9sHHYXT1g
8bxRvMd5fimoALXW8z3WAwrcOrV5L4aaCQ2DesDWF+0Gmx587uwGXMM7Gqs7MRxvpIMm5XkvhtoZHWx+UCQ2oB7kwNh60NkdFjIi
4mzMDC9Sg/diqJ7SgsHT/RcN8xbbz53owUOealctWFA9HGM0ZkQuxnn+flAZ3sjp4TgQmi6Uzg2zGxz1gPF+RmrtTfv5J+ujwoAI
Td5on9MKNBxdj93vMiiDcK028JTYwPSAEjgGlHzsyHteY2XXhoMioJc5ga539qvLBIk2fcJqwnGKJEigon24pOC3cbu1MWP6B7ga
/RHIBDrSjH8L82p7ThLwMEHCjp/3RoY8CgnbIwDkIS/lpMgIAnApywqv/jDWj4z32PVZopOcrj+Aw6ZxUqCmJLv6jrwUGUd8X5Y4
k9cQA5GXJNUdqOUTXs43jcjvq9wYHcpZ+Wv4qiLAQ2CPbQKNUJhfc9ftJClJk4tXd3exgt9uP5CYQjnwNE0u4gmvZRx/XWwkVv6U
pw+Pb7yTo0JO3lf3JKfJedTVluzq6qB9XYk4xLE4vCeZmsvaDMnF9pOqjAh2vAwkAh3Wi3+2PYjrmZ/rwcMzyE6V/bEyPvQJrynD
hmxClZPi0EE96Lx2F6TyHpfoeWz5EdA83pf/5QPfpMo6oqP8xSQrJYdRJKUkS3dfNd0FKV0fr23nOD47t+a+fyRLO6KjPDHNSqEC
HeFWuvyv6AC3QOkN1J2d+cd7FM1NUHymlVLQ1Rwd/DgBG1zMNjuAfGAZQrFmSk+C0g/PoOqWmVZ9UjQhlKXSO90y47QHINGxuzdo
ecvunIbeibVlxhEd+vhFVtBU48LqqE1TYzmADWsgkM35J7pV3zTllQ0OKUWmK0sfd80nIGzE99rj/Er2G93IhjVvPDyD1zdOslVl
CwkqIRS2siiPrQcMTl8tnLW0qOb+/3PjpCMu6ZPm8ASqfkEHWK10S0Fdz1/gA/jMAf6Cp373+H8AAAD//xpT4zwAAAAGSURBVAMA
ckH2SDztaxcAAAAASUVORK5CYII=
EOF
for dir in /opt/soulshale/30[0-9][0-9][0-9]; do
    [ "${dir##*/}" = 30901 ] && continue
    cmp -s /etc/soulshale-test/server-icon.png "$dir/server-icon.png" \
        || install -o soulshale -g soulshale -m 644 /etc/soulshale-test/server-icon.png "$dir/server-icon.png"
done

echo "== plugin test server (Soulshale 30040: native example plugins and the Open Bukkit Layer, #192)"
# Profile balanced; the layer's JVM (libjvm of JDK 25) runs inside the server process. Only this
# instance has plugins/openbukkit: every other instance stays without JVM.
install -d /etc/systemd/system/soulshale@30040.service.d
write_if_changed /etc/systemd/system/soulshale@30040.service.d/plugins.conf <<'EOF'
[Service]
Environment=SOULSHALE_PROFILE=balanced
Environment=JAVA_HOME=/usr/lib/jvm/java-25-openjdk-amd64
# Room for the JVM next to the server.
MemoryMax=4G
EOF
install -d -o soulshale -g soulshale /opt/soulshale/30040 /opt/soulshale/30040/plugins
props30040=/opt/soulshale/30040/server.properties
[ -f "$props30040" ] || install -o soulshale -g soulshale -m 644 /dev/null "$props30040"
grep -q "^view-distance=" "$props30040" && sed -i "s|^view-distance=.*|view-distance=8|" "$props30040" \
    || echo "view-distance=8" >> "$props30040"
write_if_changed /usr/local/bin/soulshale-plugin 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-plugin <port> list
#        soulshale-plugin <port> add <url-or-path> [--no-restart]
#        soulshale-plugin <port> remove <name> [--no-restart]
#        soulshale-plugin <port> restart
# Manages the plugins of Soulshale instance <port> (/opt/soulshale/<port>/plugins). `add` takes a
# local path or an http(s) URL of
# - a Bukkit/Paper plugin (.jar with plugin.yml or paper-plugin.yml): plugins/<name>.jar, loaded by
#   the Open Bukkit Layer (plugins/openbukkit, only on 30040),
# - a native Soulshale plugin: a package file (.soul) or a directory with plugin.toml and the
#   library: plugins/<id>.soul or plugins/<id>/ (an existing config.toml is kept).
# `remove` takes a name of `list` and moves the plugin (with its data) to plugins/.removed/<time>/.
# Both restart the instance after a 10 s chat warning unless --no-restart is given.
# The example plugins on 30040 belong to soulshale-autodeploy: a removed one comes back with the
# next update of it. Installed by scripts/testserver/provision.sh.
set -euo pipefail
usage() { sed -n '2,5s/^# //p' "$0" >&2; exit 2; }
port=${1:-}
[[ "$port" =~ ^30[0-9]{3}$ ]] || usage
dir=/opt/soulshale/$port/plugins
[ -d "/opt/soulshale/$port" ] || { echo "no instance on $port" >&2; exit 1; }
restart=true
args=()
for a in "${@:2}"; do
    if [ "$a" = --no-restart ]; then restart=false; else args+=("$a"); fi
done
set -- "${args[@]}"

restart_instance() { # <reason>
    $restart || { echo "restart soulshale@$port to load the change: soulshale-plugin $port restart"; return; }
    if systemctl is-active --quiet "soulshale@$port"; then
        soulshale-console "$port" "say Restart in 10 seconds: $1" > /dev/null 2>&1 || true
        sleep 10
    fi
    systemctl restart "soulshale@$port"
    echo "restarted soulshale@$port"
}

# Prints "jar <name>" or "soul <id>" for a plugin file, from its manifest.
inspect() {
    python3 -I - "$1" <<'PY'
import re, sys, tomllib, zipfile
try:
    z = zipfile.ZipFile(sys.argv[1])
except zipfile.BadZipFile:
    sys.exit("not a .jar or .soul file")
names = set(z.namelist())
if "plugin.toml" in names:
    print("soul", tomllib.loads(z.read("plugin.toml").decode())["id"])
else:
    for m in ("paper-plugin.yml", "plugin.yml"):
        if m in names:
            n = re.search(r"^name:\s*['\"]?([^'\"\s#]+)", z.read(m).decode(), re.M)
            if n:
                print("jar", n.group(1))
                sys.exit()
    sys.exit("no plugin.toml, plugin.yml or paper-plugin.yml in the file")
PY
}

case "${1:-}" in
    list)
        install -d "$dir"
        for p in "$dir"/*; do
            [ -e "$p" ] || continue
            name=${p##*/}
            if [ -f "$p/plugin.toml" ]; then
                printf '%-24s native  %s\n' "$name" "$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$p/plugin.toml")"
            elif [[ "$name" == *.soul ]]; then
                printf '%-24s native  (package file)\n' "${name%.soul}"
            elif [[ "$name" == *.jar ]]; then
                printf '%-24s bukkit\n' "${name%.jar}"
            fi
        done
        ;;
    add)
        src=${2:?usage: soulshale-plugin <port> add <url-or-path>}
        tmp=$(mktemp -d)
        trap 'rm -rf "$tmp"' EXIT
        if [[ "$src" =~ ^https?:// ]]; then
            curl -fsSL -o "$tmp/download" "$src"
            src=$tmp/download
        fi
        install -d -o soulshale -g soulshale "$dir"
        if [ -d "$src" ]; then
            [ -f "$src/plugin.toml" ] || { echo "$src has no plugin.toml" >&2; exit 1; }
            id=$(python3 -I -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["id"])' "$src/plugin.toml")
            install -d -o soulshale -g soulshale "$dir/$id"
            for f in "$src"/*; do
                [ -f "$f" ] || continue
                [ "${f##*/}" = config.toml ] && [ -e "$dir/$id/config.toml" ] && continue
                install -o soulshale -g soulshale -m 644 "$f" "$dir/$id/"
            done
            name=$id
        else
            read -r kind name < <(inspect "$src")
            [ -n "${name:-}" ] || exit 1
            install -o soulshale -g soulshale -m 644 "$src" "$dir/$name.$kind"
        fi
        echo "added $name"
        restart_instance "plugin $name added"
        ;;
    remove)
        name=${2:?usage: soulshale-plugin <port> remove <name>}
        [[ "$name" =~ ^[A-Za-z0-9_.-]+$ && "$name" != .* ]] || { echo "bad name $name" >&2; exit 2; }
        found=()
        for p in "$dir/$name.jar" "$dir/$name.soul" "$dir/$name"; do
            [ -e "$p" ] && found+=("$p")
        done
        [ ${#found[@]} -gt 0 ] || { echo "no plugin $name in $dir" >&2; exit 1; }
        trash=$dir/.removed/$(date '+%Y%m%d-%H%M%S')
        install -d -o soulshale -g soulshale "$dir/.removed" "$trash"
        mv "${found[@]}" "$trash/"
        echo "removed $name (moved to $trash)"
        restart_instance "plugin $name removed"
        ;;
    restart)
        restart_instance "plugins changed"
        ;;
    *) usage ;;
esac
EOF

echo "== load isolation (test.slice: test, bot, measurement and replay load never starves 30100 and the free servers)"
# Without swap, anonymous memory is never reclaimed: when test load fills the machine, the kernel
# can only drop file pages, i.e. the code of the running servers, and every server hangs at once
# (12.12: arena, replays, measurement runs and an autodeploy round together, 30100 killed by its
# watchdog). So:
# - test.slice holds all test, bot, measurement, replay and arena work and ad-hoc runs
#   (soulshale-testrun): hard MemoryMax, lowest CPU and IO weight. The bot arena runs in its
#   child test-arena.slice (ARENA_SLICE in /etc/soulbot-arena.conf) and stops (not only freezes)
#   when the machine or this slice runs short of memory (ARENA_YIELD_MIN_AVAILABLE_MIB).
# - The public server 30100 (MemoryMin/Low in public.conf) and the free servers (soulshale.slice)
#   are protected from reclaim; their parent slices carry the same protection, since a child's
#   protection only counts as far as its parents have it (cgroup2 memory_recursiveprot).
# - Login sessions (user.slice) are capped too: heavy work started by hand belongs into
#   soulshale-testrun, not into an SSH session.
# Sized for 16 GiB without swap: test load at most 7 GiB, sessions 3 GiB, the rest for the
# servers. Existing units move into test.slice at their next restart.
write_if_changed /etc/systemd/system/test.slice <<'EOF'
[Unit]
Description=Test, bot, measurement and replay load (capped; the public and free servers come first)
Before=slices.target

[Slice]
MemoryHigh=6G
MemoryMax=7G
MemorySwapMax=0
CPUWeight=10
IOWeight=10
EOF
for unit in soulshale-replayer.service soulbot-watch-server.service soulbot-watch@.service; do
    install -d "/etc/systemd/system/$unit.d"
    write_if_changed "/etc/systemd/system/$unit.d/test-slice.conf" <<'EOF'
[Service]
Slice=test.slice
EOF
done
install -d /etc/systemd/system/system.slice.d /etc/systemd/system/system-soulshale.slice.d \
    /etc/systemd/system/soulshale.slice.d /etc/systemd/system/user.slice.d
# The protection of 30100 (MemoryMin=1G, MemoryLow=1536M) has to be there on every level above it.
for slice in system.slice system-soulshale.slice; do
    write_if_changed "/etc/systemd/system/$slice.d/protect-public.conf" <<'EOF'
[Slice]
MemoryMin=1G
MemoryLow=1536M
EOF
done
# The free servers (soulshale-hosted@*, started by soulshale-agent).
write_if_changed /etc/systemd/system/soulshale.slice.d/protect.conf <<'EOF'
[Slice]
MemoryMin=1G
MemoryLow=3G
EOF
write_if_changed /etc/systemd/system/user.slice.d/cap.conf <<'EOF'
[Slice]
MemoryHigh=2560M
MemoryMax=3G
MemorySwapMax=0
CPUWeight=20
EOF
# Ad-hoc runs (measurements, servers for a test, bots, replays): soulshale-testrun puts them into
# test.slice with their own memory cap.
write_if_changed /usr/local/bin/soulshale-testrun 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-testrun [--name <name>] [--mem <size>] [--bg] [--] <command> [<args>...]
# Runs a test, bot, measurement or replay command on this machine inside test.slice, the capped
# slice for all test load (see "load isolation" in provision.sh), so it can never starve the
# public server 30100 or the free servers. Every ad-hoc run on this machine goes through here.
#   --name  unit name testrun-<name>-<time> (default: the command's name)
#   --mem   hard memory cap of this run (default 2G, at most the slice's 7G; no swap)
#   --bg    a transient service in the background instead of a scope in the foreground; its
#           output goes to the journal (journalctl -u <unit>), stop it with systemctl stop <unit>
# The run gets the lowest CPU and IO priority and is the first one the OOM killer picks.
# Long-lived servers on 30000-30999 are unit files, not test runs.
set -euo pipefail
name= mem=2G bg=false
while [ $# -gt 0 ]; do
    case $1 in
        --name) name=$2; shift 2 ;;
        --mem) mem=$2; shift 2 ;;
        --bg) bg=true; shift ;;
        --) shift; break ;;
        -h | --help) sed -n '2,12p' "$0"; exit 0 ;;
        -*) echo "unknown option $1" >&2; exit 2 ;;
        *) break ;;
    esac
done
[ $# -gt 0 ] || { sed -n '2,12p' "$0" >&2; exit 2; }
[ -n "$name" ] || name=$(basename "$1")
name=$(printf '%s' "$name" | tr -c 'A-Za-z0-9_.-' '-')
unit="testrun-$name-$(date +%s)"
props=(--slice=test.slice -p MemoryMax="$mem" -p MemorySwapMax=0 -p CPUWeight=10 -p IOWeight=10)
if $bg; then
    systemd-run --unit="$unit" --collect --same-dir "${props[@]}" -p Nice=10 \
        -p IOSchedulingClass=idle -p OOMScoreAdjust=900 -- "$@"
    echo "started $unit.service (journalctl -u $unit, systemctl stop $unit)"
else
    exec systemd-run --scope --unit="$unit" --quiet "${props[@]}" -- \
        nice -n 10 ionice -c 3 choom -n 900 -- "$@"
fi
EOF
systemctl daemon-reload

echo "== auto-deploy of dev (soulshale-autodeploy: 30001, 30002, 30030, 30040, 30060, 30100, proxy 30010)"
# This machine compiles nothing (its CPUs belong to the servers): the CI workflow uploads the
# binaries of every dev push (artifact testserver-bin), soulshale-autodeploy downloads them.
# GitHub hands out workflow artifacts only with a token, also for a public repository: a
# read-only one (fine-grained, "Actions: read" on this repository only, or classic without any
# scope) goes by hand into /etc/soulshale-test/github-token (root, 600), never into a repository.
# Without it every round is skipped.
[ -f /etc/soulshale-test/github-token ] && chmod 600 /etc/soulshale-test/github-token
[ -f /etc/soulshale-test/github-token ] \
    || echo "  no /etc/soulshale-test/github-token: soulshale-autodeploy skips every round until it is there"
# The build user, toolchain, sources and target dir of the earlier on-machine builds.
rm -rf /opt/soulshale-build /etc/systemd/system/soulshale-autodeploy.service.d/memory.conf
id soulshale-build > /dev/null 2>&1 && userdel soulshale-build
install -d /var/lib/soulshale-autodeploy
write_if_changed /usr/local/bin/soulshale-autodeploy 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-autodeploy [run | status [<lines>]]
# run (soulshale-autodeploy.timer, every 30 minutes): takes the newest dev commit whose CI
# workflow passed (dev lands often, so the head itself is often still running or cancelled) and
# that has the artifact testserver-bin (job "Binary size": soulshale, soulshale-proxy, loadbot and the
# native example plugins, release-fast, plus openbukkit.txt). If it is newer than the deployed
# one, downloads it (SHA-256 checked against the artifact's digest, the commit against the
# run's) and, when the pinned Open Bukkit Layer release changed, that release's archive (SHA-256
# checked against openbukkit.txt, as plugins.openbukkit.auto-setup does), announces the restart
# in chat 10 s ahead, deploys 30001, 30002, 30030, 30040 (with its plugins), 30060, 30100 and
# the proxy on 30010 (only those whose binary or plugins changed; ports listed in
# /etc/soulshale-test/autodeploy-deferred get it staged instead) and rolls all of them back if
# one does not come up. Nothing is compiled here: without the token
# (/etc/soulshale-test/github-token) or when GitHub cannot be reached, the round is skipped and
# the next one tries again. A rolled back commit is not tried again; the next one is. A layer
# release that cannot be fetched keeps the previous layer.
# Log: /var/log/soulshale-autodeploy.log. Installed by scripts/testserver/provision.sh.
set -uo pipefail
api=https://api.github.com/repos/hthoene/soulshale
layer_releases=https://github.com/hthoene/open-bukkit-layer/releases/download
artifact=testserver-bin
target=x86_64-unknown-linux-gnu
tokenfile=/etc/soulshale-test/github-token
ports=(30001 30002 30030 30040 30060 30100)
declare -A motd=([30001]="Soulshale test: own worldgen" [30002]="Soulshale test: Paper world import"
    [30030]="Soulshale test: chunk generation, no movement checks"
    [30060]="Soulshale test: Distant Horizons 3.4 (distant terrain)"
    [30040]="Soulshale test: plugins (native + Open Bukkit Layer)")
# Instances without an entry keep the MOTD that provision.sh writes (30100: two coloured lines).
# The instance with plugins and the example plugins (directories in examples/) it gets.
plugin_port=30040
native_examples=(hello packets)
# The instances with first-party plugins of each build (plugins/soulshale-<name>.soul).
declare -A port_plugins=([30100]="tablist voice" [30060]="distant")
state=/var/lib/soulshale-autodeploy
incoming=$state/incoming
plugins_cur=$state/plugins-$plugin_port
plugins_new=$state/plugins-$plugin_port.new
logfile=/var/log/soulshale-autodeploy.log
start_timeout=120
sha=

log() {
    printf '%s %s %s\n' "$(date '+%F %T')" "${sha:0:12}" "$*" | tee -a "$logfile"
    case $* in
        FAILED:*) signal_failure "$*" ;;
    esac
}
# A failed or rolled back deploy goes to the signal inbox (soulshale-signal), one signal per
# commit, with this commit's lines of the log.
signal_failure() {
    command -v soulshale-signal > /dev/null || return 0
    local lines
    lines=$(mktemp --suffix=.log) || return 0
    grep -F " ${sha:0:12} " "$logfile" | tail -n 200 > "$lines"
    soulshale-signal --file "$lines" error deploy soulshale-autodeploy "deploy-failed:${sha:0:12}" \
        "Autodeploy of dev ${sha:0:7} failed on the test server" \
        "$1 (deployed before: ${deployed:-none})"
    rm -f "$lines"
}
# Test servers that would not come back after a reboot: every service listening on a TCP port in
# 30000-30999 must be an enabled unit file, not a transient (systemd-run) or disabled unit or a
# process in a login session. 30900/30901 only run during benchmarks; hosted servers are started
# by soulshale-agent; the weekly plugin start comparison runs short-lived test servers inside its
# timer's service.
unit_warnings() {
    local port pid unit state
    ss -Hltnp 2> /dev/null | awk '{print $4, $NF}' | while read -r addr proc; do
        port=${addr##*:}
        [[ "$port" =~ ^30[0-9]{3}$ ]] && [ "$port" != 30900 ] && [ "$port" != 30901 ] || continue
        pid=$(grep -o 'pid=[0-9]*' <<< "$proc" | head -n 1 | cut -d= -f2)
        [ -n "$pid" ] || continue
        unit=$(ps -o unit= -p "$pid" 2> /dev/null | tr -d ' ')
        echo "$port ${unit:-?}"
    done | sort -u -k2,2 | while read -r port unit; do
        case $unit in soulshale-hosted@* | testrun-* | soulshale-plugin-index.service) continue ;; esac
        state=$(systemctl is-enabled "$unit" 2> /dev/null)
        case $state in
            enabled | indirect | alias) ;;
            *) echo "port $port: $unit is ${state:-not a unit file}, it would not start after a reboot" ;;
        esac
    done
    # Ad-hoc runs (systemd-run) belong into the capped test.slice (soulshale-testrun).
    local f slice
    for f in /run/systemd/transient/*.service /run/systemd/transient/*.scope; do
        [ -e "$f" ] || continue
        unit=${f##*/}
        case $unit in session-*.scope) continue ;; esac
        slice=$(systemctl show -p Slice --value "$unit" 2> /dev/null)
        case $slice in test.slice | test-*.slice) continue ;; esac
        systemctl is-active --quiet "$unit" || continue
        echo "$unit runs outside test.slice ($slice): start ad-hoc runs with soulshale-testrun"
    done
}

case "${1:-run}" in
    status)
        echo "deployed: $(cat "$state/deployed" 2> /dev/null || echo none)"
        echo "Open Bukkit Layer: $(cat "$state/bukkit-deployed" 2> /dev/null || echo none)"
        [ -r "$tokenfile" ] || echo "no GitHub token in $tokenfile: every round is skipped"
        soulshale-disk-guard short 2> /dev/null || true
        # Terrain self-check (#367, drop-in verify-terrain.conf): mismatches of the last 24 h.
        checks=
        for port in 30001 30002 30030 30100; do
            checks+=" $port: $(journalctl -q -u "soulshale@$port" --since -24h -o cat 2> /dev/null |
                grep -c 'Terrain self-check')"
        done
        echo "terrain self-check mismatches (24 h):$checks"
        unit_warnings | sed 's/^/WARNING: /'
        soulshale-motd check | sed 's/^/ALERT: shown version: /'
        tail -n "${2:-15}" "$logfile" 2> /dev/null
        exit 0
        ;;
    run)
        unit_warnings | while read -r w; do log "WARNING: $w"; done
        # Every shown Minecraft version is the running build's (soulshale-motd): templates are
        # rendered again (also after a rollback or a hand edit), whatever still differs is an
        # alert in the log and the journal (priority err).
        soulshale-motd fix | while read -r w; do log "$w"; done
        soulshale-motd check | while read -r w; do
            log "ALERT: shown version: $w"
            logger -p user.err -t soulshale-autodeploy "ALERT: shown version: $w"
        done
        ;;
    *)
        echo "usage: soulshale-autodeploy [run | status [<lines>]]" >&2
        exit 2
        ;;
esac

install -d "$state"
exec 9> "$state/lock"
flock -n 9 || exit 0
# Never restarts during a benchmark (`soulshale-bench lock`): that would disturb its numbers.
# Skips this round while a run holds the lock and holds it while deploying.
exec 8>> /run/soulshale-bench.lock
flock -n 8 || exit 0
echo "soulshale-autodeploy since $(date -u '+%Y-%m-%d %H:%M UTC')" > /run/soulshale-bench.owner
[ -r "$tokenfile" ] || { echo "no GitHub token in $tokenfile: skipped (this machine builds nothing)" >&2; exit 0; }
trap 'rm -rf "$incoming"' EXIT

# GitHub's REST API with the token; the header comes from a builtin, so the token is in no
# command line. Downloads follow redirects; curl does not send the header to another host.
gh_api() { # <path> [<curl args>...]
    curl -fsSL --retry 3 --max-time 600 -H 'Accept: application/vnd.github+json' \
        -H @<(printf 'Authorization: Bearer %s\n' "$(< "$tokenfile")") "$api/$1" "${@:2}"
}
# The newest successful CI run of <query> with the artifact: "<commit> <artifact id> <digest>".
find_build() { # <query>
    local runs run found
    runs=$(gh_api "actions/workflows/ci.yml/runs?$1&status=success&per_page=10" \
        | jq -r '.workflow_runs[].id') || return 1
    for run in $runs; do
        found=$(gh_api "actions/runs/$run/artifacts?name=$artifact" | jq -r \
            '[.artifacts[] | select(.expired | not)][0] // empty
             | "\(.workflow_run.head_sha) \(.id) \(.digest // "-")"') || return 1
        [ -n "$found" ] && { echo "$found"; return 0; }
    done
    return 1
}

build=$(find_build "branch=dev&event=push") \
    || { echo "no green dev build with the artifact $artifact (GitHub unavailable?)" >&2; exit 0; }
read -r sha art digest <<< "$build"
# A branch in /etc/soulshale-autodeploy.ref is deployed instead while the green dev commit does
# not contain it yet (a change the servers need before it lands); then the file is removed. Its
# build comes from a manual run of the CI workflow on it (workflow_dispatch).
ref=$(cat /etc/soulshale-autodeploy.ref 2> /dev/null)
if [ -n "$ref" ]; then
    rsha=$(gh_api "branches/$ref" 2> /dev/null | jq -r '.commit.sha // empty')
    contained=$([ -n "$rsha" ] && gh_api "compare/$rsha...$sha" 2> /dev/null | jq -r '.status // empty')
    if [ -z "$rsha" ] || [ "$contained" = ahead ] || [ "$contained" = identical ]; then
        rm -f /etc/soulshale-autodeploy.ref
    elif build=$(find_build "head_sha=$rsha"); then
        read -r sha art digest <<< "$build"
    else
        echo "no CI build of $ref (${rsha:0:12}): run the CI workflow on it" >&2
        exit 0
    fi
fi
deployed=$(cat "$state/deployed" 2> /dev/null)
if [ "$sha" = "$deployed" ] || [ "$sha" = "$(cat "$state/skipped" 2> /dev/null)" ]; then
    exit 0
fi
# A re-run of an older commit's CI does not take the servers back.
if [ -n "$deployed" ]; then
    relation=$(gh_api "compare/$sha...$deployed" | jq -r '.status // empty') || exit 0
    [ "$relation" = ahead ] && exit 0
fi

log "downloading the build of dev"
started=$SECONDS
rm -rf "$incoming"
install -d -m 700 "$incoming" "$incoming/bin"
if ! gh_api "actions/artifacts/$art/zip" -o "$incoming/build.zip"; then
    log "download failed after $((SECONDS - started)) s, trying again next round"
    exit 0
fi
actual=sha256:$(sha256sum "$incoming/build.zip" | cut -d' ' -f1)
# zipfile checks every file's CRC while it unpacks.
if { [ "$digest" != - ] && [ "$digest" != "$actual" ]; } \
    || ! python3 -I -m zipfile -e "$incoming/build.zip" "$incoming/bin" \
    || [ "$(cat "$incoming/bin/commit" 2> /dev/null)" != "$sha" ]; then
    log "FAILED: the download does not match (digest $digest, got $actual, commit $(cat "$incoming/bin/commit" 2> /dev/null)); trying again next round"
    exit 1
fi
server_bin=$incoming/bin/soulshale
proxy_bin=$incoming/bin/soulshale-proxy
chmod 755 "$server_bin" "$proxy_bin"
if ! "$server_bin" --version > /dev/null 2>&1; then
    log "FAILED: the downloaded server does not run here; not tried again"
    echo "$sha" > "$state/skipped"
    exit 1
fi
log "downloaded in $((SECONDS - started)) s"

# The Open Bukkit Layer release this commit pins, when it is not the deployed one.
pins=$incoming/bin/openbukkit.txt
bver=$(sed -n 's/^version //p' "$pins")
layer_new=false
if [ -n "$bver" ] && [ "$bver" != "$(cat "$state/bukkit-deployed" 2> /dev/null)" ]; then
    file=openbukkit-$bver-$target.tar.gz
    bsum=$(awk -v f="$file" '$2 == f { print $1 }' "$pins")
    if [ -n "$bsum" ] && curl -fsSL --retry 3 --max-time 600 -o "$incoming/$file" "$layer_releases/v$bver/$file" \
        && [ "$(sha256sum "$incoming/$file" | cut -d' ' -f1)" = "$bsum" ] \
        && install -d "$incoming/layer" && tar -xzf "$incoming/$file" -C "$incoming/layer" \
        && [ -f "$incoming/layer/openbukkit/plugin.toml" ]; then
        layer_new=true
        log "fetched the Open Bukkit Layer $bver"
    else
        log "FAILED: Open Bukkit Layer $bver (download or SHA-256 against openbukkit.txt), keeping the previous one"
    fi
fi

# The plugins of $plugin_port: the previous set, the example plugins of this build and the layer.
rm -rf "$plugins_new"
mkdir -p "$plugins_new"
[ -d "$plugins_cur" ] && cp -a "$plugins_cur/." "$plugins_new/"
for ex in "${native_examples[@]}"; do
    dir=$incoming/bin/examples/$ex
    id=$(sed -n 's/^id = "\(.*\)"/\1/p' "$dir/plugin.toml")
    lib=$(sed -n 's/^library = "\(.*\)"/\1/p' "$dir/plugin.toml")
    rm -rf "${plugins_new:?}/$id"
    mkdir -p "$plugins_new/$id"
    cp "$dir/plugin.toml" "$dir/lib$lib.so" "$plugins_new/$id/"
    [ -f "$dir/config.toml" ] && cp "$dir/config.toml" "$plugins_new/$id/"
done
if $layer_new; then
    rm -rf "$plugins_new/openbukkit"
    cp -a "$incoming/layer/." "$plugins_new/"
fi

# Copies a staged plugin set into the instance: new files replace the old ones (a new inode, so
# a running server keeps its mapped libraries), a config.toml that exists is kept.
install_plugins() { # <staged dir>
    local dst=/opt/soulshale/$plugin_port/plugins f
    install -d -o soulshale -g soulshale "/opt/soulshale/$plugin_port" "$dst"
    (cd "$1" && find . -mindepth 1 -type d) | while read -r f; do
        install -d -o soulshale -g soulshale "$dst/$f"
    done
    (cd "$1" && find . -type f) | while read -r f; do
        [ "${f##*/}" = config.toml ] && [ -e "$dst/$f" ] && continue
        install -o soulshale -g soulshale -m 644 "$1/$f" "$dst/$f"
    done
}
# Installs this build's first-party plugin packages into <port> (new inode, so a running
# server keeps what it loaded); a build without them leaves the installed ones.
install_port_plugins() { # <port>
    local dst=/opt/soulshale/$1/plugins name src
    for name in ${port_plugins[$1]:-}; do
        src=$incoming/bin/plugins/soulshale-$name.soul
        [ -f "$src" ] || continue
        cmp -s "$src" "$dst/soulshale-$name.soul" && continue
        install -d -o soulshale -g soulshale "$dst"
        install -o soulshale -g soulshale -m 644 "$src" "$dst/.soulshale-$name.soul.tmp" \
            && mv -f "$dst/.soulshale-$name.soul.tmp" "$dst/soulshale-$name.soul" \
            && log "installed soulshale-$name.soul on $1 (loads with its next restart)"
    done
}
# Records what runs now.
# Ports listed in /etc/soulshale-test/autodeploy-deferred (one per line) are never restarted
# here: a deployed build is staged as soulshale.next in their folder, and their own updater
# installs it when nobody is on them.
deferred=" $(tr '\n' ' ' < /etc/soulshale-test/autodeploy-deferred 2> /dev/null) "
is_deferred() { [[ "$deferred" == *" $1 "* ]]; }
commit_state() {
    echo "$sha" > "$state/deployed"
    $layer_new && echo "$bver" > "$state/bukkit-deployed"
    # The deployed build's load bot, for the weekly plugin start comparison (soulshale-plugin-index).
    if [ -f "$incoming/bin/loadbot" ]; then install -m 755 "$incoming/bin/loadbot" "$state/loadbot"; fi
    rm -rf "$plugins_cur"
    mv "$plugins_new" "$plugins_cur"
    local port dir
    for port in "${ports[@]}"; do
        is_deferred "$port" || continue
        dir=/opt/soulshale/$port
        if cmp -s "$server_bin" "$dir/soulshale"; then
            rm -f "$dir/soulshale.next"
        elif ! cmp -s "$server_bin" "$dir/soulshale.next"; then
            install -o soulshale -g soulshale -m 755 "$server_bin" "$dir/.soulshale.next.tmp" \
                && mv -f "$dir/.soulshale.next.tmp" "$dir/soulshale.next" \
                && log "staged $dir/soulshale.next"
        fi
        install_port_plugins "$port"
    done
}

changed=()
for port in "${ports[@]}"; do
    is_deferred "$port" && continue
    if ! cmp -s "$server_bin" "/opt/soulshale/$port/soulshale"; then
        changed+=("$port")
    elif [ "$port" = "$plugin_port" ] && ! diff -rq "$plugins_new" "$plugins_cur" > /dev/null 2>&1; then
        changed+=("$port")
    fi
done
proxy_changed=false
cmp -s "$proxy_bin" /opt/soulshale-proxy/soulshale-proxy || proxy_changed=true
if [ ${#changed[@]} -eq 0 ] && ! $proxy_changed; then
    commit_state
    log "ok: binaries and plugins unchanged, nothing restarted"
    exit 0
fi

# Restarting the proxy disconnects the players of every server behind it.
msg="Restart in 10 seconds: update to dev ${sha:0:7}$($layer_new && echo ", Open Bukkit Layer $bver")"
if $proxy_changed; then
    for port in "${ports[@]}"; do
        is_deferred "$port" || soulshale-console "$port" "say $msg" > /dev/null 2>&1
    done
    paper-rcon --port 25577 "say $msg" > /dev/null 2>&1
else
    for port in "${changed[@]}"; do soulshale-console "$port" "say $msg" > /dev/null 2>&1; done
fi
sleep 10

# Installs a server binary (clean stop with save, start) and waits for "Done".
deploy_server() { # <port> <binary> <commit label>
    local port=$1 since
    since=$(date '+%F %T')
    SOULSHALE_DEPLOY_AUTO=1 SOULSHALE_DEPLOY_MOTD="${motd[$port]:+${motd[$port]} - dev $3}" \
        soulshale-deploy "$port" < "$2" > /dev/null 2>&1 || return 1
    for _ in $(seq "$start_timeout"); do
        journalctl -q -u "soulshale@$port" --since "$since" -o cat | grep -q 'Done (' && return 0
        sleep 1
    done
    return 1
}
deploy_proxy() { # <binary>
    SOULSHALE_DEPLOY_AUTO=1 soulshale-proxy-deploy < "$1" > /dev/null 2>&1 || return 1
    for _ in $(seq 30); do
        systemctl is-active --quiet soulshale-proxy && ss -Hltn 'sport = :30010' | grep -q . \
            && return 0
        sleep 1
    done
    return 1
}

# Staggered restarts: the next server starts only after the previous one settled (spawn chunks,
# its startup allocations) and the machine has memory to spare again, so a round never brings
# up all servers at once next to the test load.
settle() {
    local avail
    sleep 30
    for _ in $(seq 24); do
        avail=$(awk '/^MemAvailable:/ {print int($2 / 1024)}' /proc/meminfo)
        [ "${avail:-0}" -ge 2048 ] && return 0
        sleep 5
    done
    log "only ${avail} MiB available after waiting 2 min, deploying the next server anyway"
}

failed=
done_ports=()
for port in "${changed[@]}"; do
    [ ${#done_ports[@]} -gt 0 ] && settle
    cp -p "/opt/soulshale/$port/soulshale" "$state/prev-$port" 2> /dev/null || rm -f "$state/prev-$port"
    done_ports+=("$port")
    [ "$port" = "$plugin_port" ] && install_plugins "$plugins_new"
    install_port_plugins "$port"
    if ! deploy_server "$port" "$server_bin" "${sha:0:7}"; then
        failed="soulshale@$port did not start within $start_timeout s"
        journalctl -q -u "soulshale@$port" -n 30 -o cat --no-pager
        break
    fi
done
proxy_done=false
if [ -z "$failed" ] && $proxy_changed; then
    cp -p /opt/soulshale-proxy/soulshale-proxy "$state/prev-proxy" 2> /dev/null || rm -f "$state/prev-proxy"
    proxy_done=true
    if ! deploy_proxy "$proxy_bin"; then
        failed="soulshale-proxy did not listen on 30010 within 30 s"
        journalctl -q -u soulshale-proxy -n 30 -o cat --no-pager
    fi
fi

if [ -n "$failed" ]; then
    log "FAILED: $failed; rolling back to ${deployed:0:12}"
    echo "$sha" > "$state/skipped"
    for port in "${done_ports[@]}"; do
        if [ -f "$state/prev-$port" ]; then
            [ "$port" = "$plugin_port" ] && [ -d "$plugins_cur" ] && install_plugins "$plugins_cur"
            deploy_server "$port" "$state/prev-$port" "${deployed:0:7} (rollback)" \
                || log "rollback of soulshale@$port did not start either"
        fi
    done
    if $proxy_done && [ -f "$state/prev-proxy" ]; then
        deploy_proxy "$state/prev-proxy" || log "rollback of soulshale-proxy did not start either"
    fi
    rm -rf "$plugins_new"
    log "rolled back"
    exit 1
fi
commit_state
log "ok: deployed to ${changed[*]}$($proxy_changed && echo ' proxy')$($layer_new && echo " (Open Bukkit Layer $bver)")"
EOF
write_if_changed /etc/systemd/system/soulshale-autodeploy.service <<'EOF'
[Unit]
Description=Deploy the newest green dev to Soulshale 30001, 30002, 30030, 30040, 30060, 30100 and the proxy (soulshale-autodeploy)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-autodeploy run
TimeoutStartSec=1h
# Only downloads, checks and swaps (the binaries are built by CI): lowest CPU and IO priority,
# the servers and the hosting services keep theirs.
Nice=19
CPUWeight=1
IOSchedulingClass=idle
IOWeight=1
MemoryHigh=768M
MemoryMax=1G
EOF
write_if_changed /etc/systemd/system/soulshale-autodeploy.timer <<'EOF'
[Unit]
Description=Check for a new green dev every 30 minutes (soulshale-autodeploy)
[Timer]
# Off the full and half hour, where the hourly timers of this machine run.
OnCalendar=*:07/30
AccuracySec=10s
[Install]
WantedBy=timers.target
EOF

echo "== incidents (soulshale-incidents: crashes and suspicious disconnects)"
install -d -m 755 /var/lib/soulshale-incidents
write_if_changed /usr/local/bin/soulshale-incidents 755 <<'EOF'
#!/usr/bin/env python3
"""Crash and disconnect incidents of the Soulshale test servers.

Usage: soulshale-incidents watch | scan <since> [<until>] | list [<count>] | show <id> | signal-test
  watch  (soulshale-incidents.service) follows the journal of soulshale@*.service,
         soulshale-hosted@*.service (the free servers), soulshale-proxy.service and the hosting
         services (soulshale-agent, soulshale-hosting-*) and saves an incident bundle for every
         crash (panic, crashed world thread, watchdog shutdown, exit with an error, kill, OOM
         kill), every hang (the watchdog's "has not responded" warning, at most one per instance
         in 10 minutes), every ERROR line of a hosting service and every suspicious disconnect (a
         log line starting with "Suspicious disconnect", a player who loses the connection within
         10 s of logging in or with an error as reason; not on the load test instance 30901 and
         not on the free servers). Every incident but a disconnect also goes to the signal inbox
         (soulshale-signal, category server or hosting, one dedupe key per instance and kind of
         error), without player names or addresses.
  scan   the same for a past time range (journalctl --since/--until syntax)
  list   the newest incidents (default 20); "new" marks the first one of its signature
  show   the summary and the backtrace of an incident
  signal-test  sends one harmless info signal per category (server, hosting)
Bundles: /var/lib/soulshale-incidents/<id>/ with summary.txt, journal.log (the instance's
journal around the event), backtrace.txt, meta.json; index.tsv lists all incidents.
Retention: 60 days, at most 300 bundles. Installed by scripts/testserver/provision.sh.
"""
import hashlib
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone

ROOT = os.environ.get("SOULSHALE_INCIDENTS_DIR", "/var/lib/soulshale-incidents")
CURSOR = os.path.join(ROOT, ".cursor")
INDEX = os.path.join(ROOT, "index.tsv")
UNITS = ["-u", "soulshale@*.service", "-u", "soulshale-hosted@*.service", "-u", "soulshale-proxy.service",
         "-u", "soulshale-agent.service", "-u", "soulshale-hosting-*.service"]
AUTODEPLOYED = {
    "soulshale@30001.service",
    "soulshale@30002.service",
    "soulshale@30030.service",
    "soulshale@30040.service",
    "soulshale@30060.service",
    "soulshale@30100.service",
    "soulshale-proxy.service",
}
NO_DISCONNECT = {"soulshale@30901.service"}  # load test bots come and go
SETTLE = 30  # seconds after the last trigger line before the bundle is written
BEFORE = {"crash": 300, "disconnect": 120, "hang": 120, "error": 120}  # journal seconds before the first trigger
EARLY = 10  # a disconnect this soon after the login is suspicious
COOLDOWN = 600  # at most one disconnect incident per instance and player (one hang per instance) in this time
KEEP_DAYS, KEEP_MAX = 60, 300
MAX_LINES = 5000

LOG = re.compile(r"^\[\d\d:\d\d:\d\d\] \[(?P<thread>[^\]]+?)/(?P<level>[A-Z]+)\]: (?P<text>.*)$")
PANIC = re.compile(r"^thread '(?P<thread>[^']*)'(?: \(\d+\))? panicked at (?P<loc>.+?):?$")
FRAME = re.compile(r"^\s*\d+: (?P<sym><?soulshale\S*)")
LOGIN = re.compile(r"^(?P<name>\S+)\[(?P<addr>[^\]]*)\] logged in with entity id \d+ at \((?P<pos>[^)]*)\)")
LOST = re.compile(r"^(?P<name>\S+) (?:lost connection: (?P<reason>.*)|left the game)")
EXIT = re.compile(r"Main process exited, code=(?P<code>\w+), status=(?P<status>\S+)")
SUSPICIOUS = "Suspicious disconnect"
TRACING = re.compile(r"^\S+Z\s+ERROR (?P<target>[\w:]+): (?P<text>.*)$")
HANG = ("The server has not responded for", "A single server tick took")
WATCHDOG = "Considering it to be crashed"
SIGNAL = "/usr/local/bin/soulshale-signal"
IPV4 = re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b")
IPV6 = re.compile(r"(?<![\w:])[0-9a-fA-F]{0,4}(?::[0-9a-fA-F]{0,4}){2,7}(?![\w:])")
EMAIL = re.compile(r"[\w.+-]+@[\w-]+\.[\w.-]+")


def hosting(unit):
    return unit.startswith("soulshale-agent") or unit.startswith("soulshale-hosting-")


def instance_of(unit):
    name = unit.rsplit(".", 1)[0]
    if name.startswith("soulshale@"):
        return name.split("@", 1)[1]
    if name.startswith("soulshale-hosted@"):
        return "hosted-" + name.split("@", 1)[1]
    return name.removeprefix("soulshale-")


def message(entry):
    msg = entry.get("MESSAGE", "")
    if isinstance(msg, list):
        msg = bytes(msg).decode("utf-8", "replace")
    return msg or ""


def unit_of(entry):
    return entry.get("_SYSTEMD_UNIT") if entry.get("_PID") != "1" else entry.get("UNIT")


def iso(ts):
    return datetime.fromtimestamp(ts, timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")


def journal(args):
    out = subprocess.run(["journalctl", "--no-pager", "-q", *args], capture_output=True, text=True,
                         errors="replace")
    return out.stdout


class Watcher:
    def __init__(self):
        self.pending = {}  # key -> incident in the making
        self.last_pid = {}  # unit -> main pid
        self.logins = {}  # (unit, name) -> login time
        self.cooldown = {}  # (unit, name) -> time of the last disconnect incident
        self.hangs = {}  # unit -> time of the last hang incident

    def trigger(self, key, kind, unit, ts, line, **extra):
        inc = self.pending.get(key)
        if inc is None:
            inc = self.pending[key] = {"kind": kind, "unit": unit, "t0": ts, "pid": self.last_pid.get(unit),
                                       "triggers": [], **extra}
        inc["t1"] = ts
        inc["wall"] = time.time()
        if len(inc["triggers"]) < 20:
            inc["triggers"].append(line)

    def feed(self, entry):
        unit = unit_of(entry)
        if not unit:
            return
        ts = int(entry.get("__REALTIME_TIMESTAMP", "0")) / 1e6
        msg = message(entry)
        if entry.get("_PID") == "1":
            m = EXIT.search(msg)
            crashed = m and not (m["code"] == "exited" and m["status"].startswith("0/")) \
                and not (m["code"] == "killed" and m["status"] in ("15/TERM", "2/INT"))
            if crashed or "OOM killer" in msg:
                self.trigger((unit, "crash"), "crash", unit, ts, msg)
            return
        self.last_pid[unit] = entry.get("_PID")
        first = msg.split("\n", 1)[0]
        log = LOG.match(first)
        text = log["text"] if log else first
        quiet = unit in NO_DISCONNECT or unit.startswith("soulshale-hosted@") or hosting(unit)
        if PANIC.match(first) or "crashed; stopping the server" in text or text.startswith(WATCHDOG):
            self.trigger((unit, "crash"), "crash", unit, ts, first)
        elif hosting(unit):
            if m := TRACING.match(first):
                self.trigger((unit, "error", m["target"]), "error", unit, ts, first, target=m["target"])
        elif text.startswith(HANG):
            if (unit, "hang") in self.pending or ts - self.hangs.get(unit, -COOLDOWN) >= COOLDOWN:
                self.hangs[unit] = ts
                self.trigger((unit, "hang"), "hang", unit, ts, first)
        elif text.startswith(SUSPICIOUS) and not quiet:
            name = text[len(SUSPICIOUS):].lstrip(": ").split(" ", 1)[0]
            self.trigger((unit, "disconnect", name), "disconnect", unit, ts, first, player=name,
                         reason="suspicious")
        elif m := LOGIN.match(text):
            if not m["addr"].startswith("127.0.0.1"):
                self.logins[(unit, m["name"])] = ts
        elif (m := LOST.match(text)) and not quiet:
            login = self.logins.pop((unit, m["name"]), None)
            key = (unit, m["name"])
            early = login is not None and ts - login <= EARLY
            error = re.search(r"(?i)error|exception|invalid|decode", m["reason"] or "")
            if (early or error) and ts - self.cooldown.get(key, 0) > COOLDOWN:
                self.cooldown[key] = ts
                note = f" ({ts - login:.1f} s after the login)" if early else ""
                self.trigger((unit, "disconnect", m["name"]), "disconnect", unit, ts, first + note,
                             player=m["name"], reason=m["reason"] or "left the game")

    def flush(self, now_journal, force=False):
        for key, inc in list(self.pending.items()):
            if force or time.time() - inc["wall"] >= SETTLE or now_journal - inc["t1"] >= SETTLE:
                del self.pending[key]
                try:
                    collect(inc)
                except Exception as e:  # never stop watching because of one bundle
                    print(f"collecting {key} failed: {e!r}", file=sys.stderr)


def binary_of(unit):
    if unit == "soulshale-proxy.service":
        return "/opt/soulshale-proxy/soulshale-proxy"
    if unit.startswith("soulshale@"):
        return f"/opt/soulshale/{instance_of(unit)}/soulshale"
    return None


def deployed(unit):
    info = {}
    if unit in AUTODEPLOYED:
        try:
            with open("/var/lib/soulshale-autodeploy/deployed") as f:
                info["commit"] = f.read().strip()
        except OSError:
            pass
    path = binary_of(unit)
    if path is None:
        return info
    try:
        h = hashlib.sha256()
        with open(path, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                h.update(chunk)
        info["binary"] = path
        info["binary_sha256"] = h.hexdigest()
        info["binary_mtime"] = iso(os.stat(path).st_mtime)
    except OSError:
        pass
    return info


def backtraces(lines):
    """Panic blocks (message and backtrace) among the instance's own journal lines."""
    blocks, block = [], None
    for msg in lines:
        if PANIC.match(msg):
            block = [msg]
            blocks.append(block)
        elif block is not None:
            if LOG.match(msg) or len(block) > 400:
                block = None
            else:
                block.append(msg)
    return blocks


def signature(inc, blocks):
    if inc["kind"] == "disconnect":
        return f"disconnect: {inc['reason']}", ""
    if inc["kind"] == "hang":
        return "hang", (LOG.match(inc["triggers"][0]) or {"text": inc["triggers"][0]})["text"][:160]
    if inc["kind"] == "error":
        m = TRACING.match(inc["triggers"][0])
        return f"error in {inc['target']}", (m["text"] if m else inc["triggers"][0])[:160]
    if any(WATCHDOG in line for line in inc["triggers"]):
        return "watchdog shutdown (server hung)", ""
    if blocks:
        block = blocks[0]
        loc = PANIC.match(block[0])["loc"]
        if loc.startswith("/rustc/") or "/.cargo/" in loc:
            frame = next((m["sym"] for line in block if (m := FRAME.match(line))), None)
            if frame:
                loc = re.sub(r"::<.*$", "", frame)
        text = block[1] if len(block) > 1 and not block[1].startswith("stack backtrace") else ""
        return f"panic at {loc}", text[:160]
    for line in inc["triggers"]:
        if m := EXIT.search(line):
            return f"exit {m['code']} {m['status']}", ""
        if "OOM killer" in line:
            return "oom kill", ""
    return "crash", inc["triggers"][0][:160]


def players(inc, until):
    """Players online in the instance's process at the event, with their last world and login position."""
    if not inc["unit"].startswith(("soulshale@", "soulshale-hosted@")) or not inc["pid"]:
        return []
    text = journal([f"_SYSTEMD_UNIT={inc['unit']}", f"_PID={inc['pid']}", "--until", f"@{until:.0f}", "-o", "cat"])
    online = {}
    for line in text.splitlines():
        log = LOG.match(line)
        if not log:
            continue
        body = log["text"]
        if m := LOGIN.match(body):
            online[m["name"]] = {"name": m["name"], "address": m["addr"], "login_position": m["pos"],
                                 "login": line[1:9], "world": None}
        elif m := LOST.match(body):
            if m["name"] in online and m["name"] != inc.get("player"):
                del online[m["name"]]
        name = body.lstrip("[").split("[", 1)[0].split(" ", 1)[0].rstrip(":")
        if name in online and log["thread"].startswith("World "):
            online[name]["world"] = log["thread"][6:]
    if inc.get("player"):
        return [p for n, p in online.items() if n == inc["player"]]
    return list(online.values())


def collect(inc):
    os.makedirs(ROOT, exist_ok=True)
    t0, t1 = inc["t0"], inc["t1"]
    until = t1 + SETTLE
    entries = journal(["-u", inc["unit"], "--since", f"@{t0 - BEFORE[inc['kind']]:.0f}",
                       "--until", f"@{until:.0f}", "-o", "json"]).splitlines()[-MAX_LINES:]
    log_lines, own = [], []
    for raw in entries:
        try:
            e = json.loads(raw)
        except ValueError:
            continue
        ts = int(e.get("__REALTIME_TIMESTAMP", "0")) / 1e6
        msg = message(e)
        stamp = datetime.fromtimestamp(ts, timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3]
        log_lines.append(f"{stamp} {e.get('SYSLOG_IDENTIFIER', '?')}[{e.get('_PID', '?')}]: {msg}")
        if e.get("_PID") != "1":
            own.extend(msg.split("\n"))
    blocks = backtraces(own)
    sig, text = signature(inc, blocks)
    online = players(inc, until if inc["kind"] == "crash" else t1 + 1)
    info = deployed(inc["unit"])

    instance = instance_of(inc["unit"])
    base = f"{datetime.fromtimestamp(t0, timezone.utc):%Y%m%d-%H%M%S}-{instance}-{inc['kind']}"
    ident, n = base, 1
    while os.path.exists(os.path.join(ROOT, ident)):
        n += 1
        ident = f"{base}-{n}"
    seen = []
    if os.path.exists(INDEX):
        with open(INDEX) as f:
            seen = [line.rstrip("\n").split("\t") for line in f if line.strip()]
    earlier = [row[0] for row in seen if len(row) > 5 and row[5] == sig]

    tmp = os.path.join(ROOT, f".{ident}")
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    with open(os.path.join(tmp, "journal.log"), "w") as f:
        f.write("\n".join(log_lines) + "\n")
    if blocks:
        with open(os.path.join(tmp, "backtrace.txt"), "w") as f:
            f.write("\n\n".join("\n".join(b) for b in blocks) + "\n")
    commit = info.get("commit", "")
    meta = {"id": ident, "kind": inc["kind"], "unit": inc["unit"], "pid": inc["pid"], "time": iso(t0),
            "signature": sig, "message": text, "first_of_signature": not earlier,
            "earlier": earlier[-10:], "triggers": inc["triggers"], "players": online, **info}
    with open(os.path.join(tmp, "meta.json"), "w") as f:
        json.dump(meta, f, indent=2)
        f.write("\n")
    summary = [f"Incident {ident}",
               f"Time:      {iso(t0)}",
               f"Instance:  {inc['unit']} (pid {inc['pid'] or '?'})",
               f"Kind:      {inc['kind']}",
               f"Signature: {sig}" + (f"  ({text})" if text else ""),
               f"Seen:      " + (f"{len(earlier)} time(s) before, last {earlier[-1]}" if earlier else "first time"),
               f"Commit:    {commit or 'not an auto-deployed instance'}"
               + (f"; binary {info['binary']} from {info['binary_mtime']}" if "binary" in info else ""),
               "Players:   " + ("none logged" if not online else "")]
    for p in online:
        summary.append(f"  {p['name']} in {p['world'] or '?'}, logged in at {p['login']} UTC"
                       f" at ({p['login_position']})")
    summary.append("Trigger:")
    summary.extend(f"  {line}" for line in inc["triggers"][:10])
    if blocks:
        frames = [line.strip() for line in blocks[0] if FRAME.match(line)][:8]
        if frames:
            summary.append("Backtrace (Soulshale frames, full in backtrace.txt):")
            summary.extend(f"  {line}" for line in frames)
    summary.append("Files: summary.txt, journal.log, meta.json" + (", backtrace.txt" if blocks else ""))
    with open(os.path.join(tmp, "summary.txt"), "w") as f:
        f.write("\n".join(summary) + "\n")
    os.rename(tmp, os.path.join(ROOT, ident))
    with open(INDEX, "a") as f:
        f.write("\t".join([ident, iso(t0), inc["unit"], inc["kind"], commit[:12] or "-", sig,
                           "new" if not earlier else "seen", text.replace("\t", " ")]) + "\n")
    print(f"incident {ident}: {sig}", flush=True)
    if inc["kind"] != "disconnect":
        signal_incident(meta, instance, blocks, [p["name"] for p in online])
    prune()


def redact(text, names):
    text = EMAIL.sub("<address>", IPV4.sub("<address>", text))
    # An IPv6 address, not a time or a line:column (those have no "::", no a-f, few colons).
    text = IPV6.sub(lambda m: "<address>" if "::" in m[0] or re.search("[a-fA-F]", m[0])
                    or m[0].count(":") >= 5 else m[0], text)
    for name in names:
        if len(name) > 2:
            text = re.sub(rf"\b{re.escape(name)}\b", "<player>", text)
    return text


def send(args, attachment=None):
    """Runs soulshale-signal in the background: sending never holds up watching the journal."""
    def run():
        try:
            subprocess.run([SIGNAL, *(["--file", attachment] if attachment else []), *args],
                           timeout=120, capture_output=True)
        except (OSError, subprocess.SubprocessError) as e:
            print(f"signal failed: {e!r}", file=sys.stderr)
        finally:
            if attachment:
                shutil.rmtree(os.path.dirname(attachment), ignore_errors=True)
    if os.access(SIGNAL, os.X_OK):
        threading.Thread(target=run, daemon=True).start()


def signal_incident(meta, instance, blocks, names):
    """One signal per incident: no player names, no addresses (the bundle stays on this machine)."""
    kind, sig = meta["kind"], meta["signature"]
    category = "hosting" if hosting(meta["unit"]) else "server"
    severity = "warn" if kind == "hang" else "error"
    stable = re.sub(r":\d+(?::\d+)?$", "", sig)  # a panic keeps its key when its line moves
    key = "server:" + re.sub(r"[^\w:./-]+", "_", f"{instance}:{kind}:{stable}")[:180]
    names = [*names, *(t.split(" ", 1)[0] for t in meta["triggers"] if LOGIN.match(t))]
    lines = [f"**{kind}** on `{instance}` ({meta['unit']}), {meta['time']}",
             "",
             f"- signature: {redact(sig, names)}" + (f" ({redact(meta['message'], names)})" if meta["message"] else ""),
             f"- seen: {len(meta['earlier'])} time(s) before" if meta["earlier"] else "- seen: first time",
             f"- commit: {meta.get('commit') or 'not an auto-deployed instance'}",
             f"- incident: {meta['id']} (`soulshale-incidents show {meta['id']}` on the test server)"]
    frames = [line.strip() for line in (blocks[0] if blocks else []) if FRAME.match(line)][:8]
    if frames:
        lines += ["", "Soulshale frames:", "```", *frames, "```"]
    attachment = None
    if blocks:
        folder = tempfile.mkdtemp(prefix="incident-signal-")
        attachment = os.path.join(folder, "backtrace.txt")
        with open(attachment, "w") as f:
            f.write(redact("\n\n".join("\n".join(b) for b in blocks), names) + "\n")
    title = f"{kind.capitalize()} on {instance}: {redact(sig, names)}"[:200]
    send([severity, category, "soulshale-incidents", key, title, "\n".join(lines)], attachment)


def prune():
    ids = sorted(d for d in os.listdir(ROOT) if d[:1].isdigit())
    cutoff = datetime.fromtimestamp(time.time() - KEEP_DAYS * 86400, timezone.utc).strftime("%Y%m%d")
    for i, ident in enumerate(ids):
        if i < len(ids) - KEEP_MAX or ident[:8] < cutoff:
            shutil.rmtree(os.path.join(ROOT, ident), ignore_errors=True)


def run(args, follow):
    proc = subprocess.Popen(["journalctl", "--no-pager", "-o", "json", *UNITS, *args],
                            stdout=subprocess.PIPE, text=True, errors="replace")
    lines = queue.Queue()

    def reader():
        for line in proc.stdout:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=reader, daemon=True).start()
    w = Watcher()
    now, cursor, saved = 0.0, None, 0.0
    while True:
        try:
            line = lines.get(timeout=1)
        except queue.Empty:
            line = ""
        if line is None:
            break
        if line:
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            now = int(entry.get("__REALTIME_TIMESTAMP", "0")) / 1e6
            cursor = entry.get("__CURSOR", cursor)
            w.feed(entry)
        w.flush(now)
        # The cursor only moves on while nothing is pending: a restart replays an unsaved incident.
        if follow and cursor and not w.pending and time.time() - saved > 10:
            with open(CURSOR + ".tmp", "w") as f:
                f.write(cursor)
            os.replace(CURSOR + ".tmp", CURSOR)
            saved = time.time()
    w.flush(now, force=True)
    return proc.wait()


def rows():
    if not os.path.exists(INDEX):
        return []
    with open(INDEX) as f:
        return [r for r in (line.rstrip("\n").split("\t") for line in f) if len(r) >= 7
                and os.path.isdir(os.path.join(ROOT, r[0]))]


def main(argv):
    cmd = argv[1] if len(argv) > 1 else ""
    if cmd == "watch":
        os.makedirs(ROOT, exist_ok=True)
        cursor = open(CURSOR).read().strip() if os.path.exists(CURSOR) else ""
        if cursor and subprocess.run(["journalctl", "-q", "-n", "1", "--after-cursor", cursor],
                                     capture_output=True).returncode != 0:
            cursor = ""
        return run(["-f", *(["--after-cursor", cursor] if cursor else ["-n", "0"])], follow=True)
    if cmd == "scan" and len(argv) in (3, 4):
        return run(["--since", argv[2], *(["--until", argv[3]] if len(argv) == 4 else [])], follow=False)
    if cmd == "signal-test" and len(argv) == 2:
        for category in ("server", "hosting"):
            send(["info", category, "soulshale-incidents", f"signal-test:{category}",
                  f"signal test: {category}", "A harmless test of the incident signals; close it."])
        time.sleep(1)
        for t in threading.enumerate():
            if t is not threading.current_thread():
                t.join(130)
        return 0
    if cmd == "list" and len(argv) <= 3:
        for r in rows()[-int(argv[2] if len(argv) == 3 else 20):]:
            print(f"{r[0]:<36} {r[4]:<12} {r[6]:<4} {r[5]}" + (f"  ({r[7][:80]})" if len(r) > 7 and r[7] else ""))
        return 0
    if cmd == "show" and len(argv) == 3:
        d = os.path.join(ROOT, os.path.basename(argv[2]))
        if not os.path.isdir(d):
            print(f"no incident {argv[2]}", file=sys.stderr)
            return 1
        for name in ("summary.txt", "backtrace.txt"):
            if os.path.exists(os.path.join(d, name)):
                print(open(os.path.join(d, name)).read())
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
EOF
write_if_changed /etc/systemd/system/soulshale-incidents.service <<'EOF'
[Unit]
Description=Save crashes and suspicious disconnects of Soulshale and the proxy (soulshale-incidents)
After=systemd-journald.service
[Service]
ExecStart=/usr/local/bin/soulshale-incidents watch
Restart=always
RestartSec=10
Nice=10
CPUWeight=20
MemoryMax=256M
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/soulshale-incidents
[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --quiet paper.service paper-proxy.service
systemctl is-active --quiet paper.service || systemctl start paper.service
# Picks up a changed forwarding secret or properties.
systemctl restart paper-proxy.service
systemctl enable --quiet --now paper-creative.timer
for dir in /opt/soulshale/30[0-9][0-9][0-9]; do
    port=${dir##*/}
    case $port in
        30901) ;;
        # The public server forces nobody into creative mode.
        30100) systemctl disable --quiet --now "soulshale-creative@$port.path" 2> /dev/null || true ;;
        *) systemctl enable --quiet --now "soulshale-creative@$port.path" ;;
    esac
done
systemctl enable --quiet --now soulshale-autodeploy.timer
[ -x /opt/soulshale/30128/soulshale ] && systemctl enable --quiet soulshale@30128.service
# A new auto-deployed instance gets the deployed dev binary of 30001 right away, not only with
# the next green dev commit.
for port in 30100; do
    if [ ! -x "/opt/soulshale/$port/soulshale" ] && [ -x /opt/soulshale/30001/soulshale ] \
        && [ -s /var/lib/soulshale-autodeploy/deployed ]; then
        SOULSHALE_DEPLOY_AUTO=1 soulshale-deploy "$port" < /opt/soulshale/30001/soulshale
    fi
done
# A changed proxy unit needs a restart: only now when nobody is connected, otherwise at the next
# proxy deploy. A changed proxy.toml is reloaded in place.
if [ -n "$proxy_unit_changed" ] && systemctl is-active --quiet soulshale-proxy; then
    if ss -Htn state established '( sport = :30010 )' | grep -q .; then
        echo "soulshale-proxy unit changed: applies at the next proxy deploy (players online)"
    else
        systemctl restart soulshale-proxy
    fi
elif [ -n "$proxy_config_changed" ]; then
    soulshale-console proxy proxy reload || echo "proxy.toml changed: applies at the next proxy deploy"
fi
# Resumes from its saved journal cursor: nothing between two provisions is lost.
systemctl enable --quiet soulshale-incidents.service
systemctl restart soulshale-incidents.service

echo "== daily status report (soulshale-status-report: every unattended run's result as signals)"
# Once a day after the nightlies, scripts/nightly-status.sh of the newest dev reads every source
# (the GitHub nightly, the heavy nightly and the session replays on soulshale-test2, the
# benchmark series on the mini-PC, the bot arena here) as the user soulshale-status, whose SSH
# key may only run soulshale-status-probe there (installed by provisioning those machines, which
# fetches this key). Every red finding goes to the signal inbox under a stable dedupe key, then
# the whole report as one signal of its own. The machines' addresses come from
# `cargo xtask testserver provision` as host:port in $SOULSHALE_STATUS_HEAVY_ADDR,
# $SOULSHALE_STATUS_BENCH_ADDR and $SOULSHALE_STATUS_JUMP_ADDR (the mini-PC is reached through
# the benchmark server). `soulshale-status-report print` shows the report without sending.
dpkg -s gh > /dev/null 2>&1 || { apt-get update -q; apt-get install -y -q gh; }
status_home=/var/lib/soulshale-status
id soulshale-status > /dev/null 2>&1 ||
    useradd --system --home-dir "$status_home" --create-home --shell /usr/sbin/nologin soulshale-status
install -d -m 700 -o soulshale-status -g soulshale-status "$status_home" "$status_home/.ssh"
[ -f "$status_home/.ssh/id_ed25519" ] ||
    runuser -u soulshale-status -- ssh-keygen -q -t ed25519 -N '' -C soulshale-status -f "$status_home/.ssh/id_ed25519"
if [ -n "${SOULSHALE_STATUS_HEAVY_ADDR:-}" ] && [ -n "${SOULSHALE_STATUS_BENCH_ADDR:-}" ] \
    && [ -n "${SOULSHALE_STATUS_JUMP_ADDR:-}" ]; then
    write_if_changed "$status_home/.ssh/config" 600 << EOF
Host status-heavy
    HostName ${SOULSHALE_STATUS_HEAVY_ADDR%:*}
    Port ${SOULSHALE_STATUS_HEAVY_ADDR##*:}
Host status-jump
    HostName ${SOULSHALE_STATUS_JUMP_ADDR%:*}
    Port ${SOULSHALE_STATUS_JUMP_ADDR##*:}
Host status-bench
    HostName ${SOULSHALE_STATUS_BENCH_ADDR%:*}
    Port ${SOULSHALE_STATUS_BENCH_ADDR##*:}
    ProxyJump status-jump
Host *
    User root
    IdentityFile ~/.ssh/id_ed25519
    IdentitiesOnly yes
    BatchMode yes
    StrictHostKeyChecking accept-new
    ConnectTimeout 20
    LogLevel ERROR
EOF
    chown soulshale-status: "$status_home/.ssh/config"
else
    echo "no SOULSHALE_STATUS_*_ADDR (run cargo xtask testserver provision): status hosts unchanged"
fi
# Only scripts/ is checked out (sparse, without blobs elsewhere): the report needs the scripts and
# the divergence registry's file names, not the code.
if [ ! -d "$status_home/repo/.git" ]; then
    runuser -u soulshale-status -- git clone -q --filter=blob:none --no-checkout --branch dev \
        https://github.com/hthoene/soulshale.git "$status_home/repo"
    runuser -u soulshale-status -- git -C "$status_home/repo" sparse-checkout set scripts
fi
write_if_changed /usr/local/bin/soulshale-status-report 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-status-report [run | print]
# run (soulshale-status-report.timer, daily): scripts/nightly-status.sh of the newest dev as the
# user soulshale-status; every red finding goes to the signal inbox (soulshale-signal, one
# stable dedupe key per finding), then the whole report as one signal (info when green, warn
# when red). print: the report only, nothing is sent.
# Installed by scripts/testserver/provision.sh.
set -uo pipefail
home=/var/lib/soulshale-status
mode=${1:-run}
case $mode in run | print) ;; *) echo "usage: soulshale-status-report [run | print]" >&2; exit 2 ;; esac
out=$(mktemp -d) || exit 1
trap 'rm -rf "$out"' EXIT
chown soulshale-status: "$out"
# The read-only GitHub token of the auto-deploy, for the GitHub nightly's runs; it travels in
# the environment, never on a command line.
GH_TOKEN=$(cat /etc/soulshale-test/github-token 2> /dev/null)
export GH_TOKEN NIGHTLY_STATUS_HEAVY=status-heavy NIGHTLY_STATUS_BENCH=status-bench NIGHTLY_STATUS_ARENA=local
as_status() { runuser -u soulshale-status -- "$@"; }
cd "$home/repo" || exit 1
if ! as_status git fetch -q origin dev || ! as_status git checkout -qf --detach origin/dev; then
    [ "$mode" = run ] && soulshale-signal error nightly nightly-status nightly-status:update \
        "Daily status report cannot update its scripts" "git fetch/checkout of dev failed in $home/repo on the test server."
    exit 1
fi
as_status bash scripts/nightly-status.sh --signals "$out/signals.tsv" > "$out/report.txt" 2>&1
status=$?
if [ "$mode" = print ]; then
    cat "$out/report.txt"
    exit "$status"
fi
declare -A label=([github]="GitHub nightly" [heavy]="Heavy nightly" [replays]="Session replays"
    [bench]="Benchmark series" [arena]="Bot arena")
while IFS=$'\t' read -r category key source text; do
    [ -n "$key" ] || continue
    soulshale-signal --file "$out/report.txt" error "$category" "$source" "$key" \
        "${label[$source]:-$source}: ${text:0:150}" "$text"
    sleep 1 # the inbox takes at most 60 signals a minute
done < "$out/signals.tsv"
findings=$(grep -c . "$out/signals.tsv")
day=$(date -u +%F)
if [ "$status" = 0 ]; then
    severity=info title="Nightly status $day: green"
else
    severity=warn title="Nightly status $day: red, $findings finding(s)"
fi
{
    echo "Every unattended run's newest result (scripts/nightly-status.sh); each red finding has a signal of its own."
    echo
    echo '```'
    cat "$out/report.txt"
    echo '```'
} | soulshale-signal --file "$out/report.txt" "$severity" nightly nightly-status "nightly-status:$day" "$title" -
exit 0
EOF
write_if_changed /etc/systemd/system/soulshale-status-report.service <<'EOF'
[Unit]
Description=Daily status of every unattended run as signals (soulshale-status-report)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-status-report run
TimeoutStartSec=30min
Nice=10
EOF
# After the heavy nightly (from 00:30), the GitHub nightly (from 03:00) and the benchmark
# series' gate (morning). Persistent: a run missed while the machine was down comes after boot.
write_if_changed /etc/systemd/system/soulshale-status-report.timer <<'EOF'
[Unit]
Description=Daily status of every unattended run as signals, 11:00 Europe/Berlin
[Timer]
OnCalendar=*-*-* 11:00:00 Europe/Berlin
Persistent=true
[Install]
WantedBy=timers.target
EOF
systemctl daemon-reload
systemctl enable --quiet --now soulshale-status-report.timer

echo "== dev CI watch (soulshale-ci-watch: a red CI run of dev as a signal within 10 minutes)"
# The check that lands branches runs the tests, not every job of ci.yml: dev can turn red on
# GitHub (a portability build, the binary size) while every landing passes. Every 10 minutes
# scripts/dev-ci-status.sh of the newest dev (from the status report's clone above, as the user
# soulshale-status with the auto-deploy's read-only token) reads the newest finished CI run of
# dev; a red one goes to the signal inbox once per run under one dedupe key per red streak, the
# first green run after red as info. `soulshale-ci-watch print` shows the status without sending.
write_if_changed /usr/local/bin/soulshale-ci-watch 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-ci-watch [run | print]
# run (soulshale-ci-watch.timer, every 10 minutes): scripts/dev-ci-status.sh of the newest dev as
# the user soulshale-status; a red CI run of dev goes to the signal inbox (soulshale-signal) once
# per run, one dedupe key per red streak, and the first green run after red as info.
# print: the status only, nothing is sent. Installed by scripts/testserver/provision.sh.
set -uo pipefail
home=/var/lib/soulshale-status
sent=$home/ci-watch.sent
mode=${1:-run}
case $mode in run | print) ;; *) echo "usage: soulshale-ci-watch [run | print]" >&2; exit 2 ;; esac
work=$(mktemp -d) || exit 1
trap 'rm -rf "$work"' EXIT
install -d -o soulshale-status "$work/scripts"
cd "$home/repo" || exit 1
runuser -u soulshale-status -- git fetch -q origin dev 2> /dev/null || true
# Installed before the script landed on dev: nothing to watch with yet.
if [ "$(runuser -u soulshale-status -- git ls-tree --name-only origin/dev scripts/dev-ci-status.sh 2> /dev/null)" = "" ] \
    && runuser -u soulshale-status -- git rev-parse -q --verify origin/dev > /dev/null; then
    echo "scripts/dev-ci-status.sh is not on dev yet"
    exit 0
fi
if ! runuser -u soulshale-status -- git show origin/dev:scripts/dev-ci-status.sh > "$work/scripts/dev-ci-status.sh"; then
    [ "$mode" = run ] && soulshale-signal warn ci ci-watch ci-watch:script \
        "dev CI watch cannot read its script" "git show origin/dev:scripts/dev-ci-status.sh failed in $home/repo on the test server."
    exit 1
fi
chown -R soulshale-status: "$work"
# The token travels in the environment, never on a command line.
GH_TOKEN=$(cat /etc/soulshale-test/github-token 2> /dev/null)
export GH_TOKEN DEV_CI_REPO=hthoene/soulshale
runuser -u soulshale-status -- bash "$work/scripts/dev-ci-status.sh" --signal "$work/signal.tsv"
status=$?
[ "$mode" = print ] && exit "$status"
IFS=$'\t' read -r severity key run title text < "$work/signal.tsv" 2> /dev/null || exit 0
[ -n "$key" ] && [ "$run" != "$(cat "$sent" 2> /dev/null)" ] || exit 0
soulshale-signal "$severity" ci dev-ci "$key" "$title" "${text//\\n/$'\n'}"
echo "$run" > "$sent"
exit 0
EOF
write_if_changed /etc/systemd/system/soulshale-ci-watch.service <<'EOF'
[Unit]
Description=A red CI run of dev as a signal (soulshale-ci-watch)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-ci-watch run
TimeoutStartSec=5min
Nice=10
EOF
write_if_changed /etc/systemd/system/soulshale-ci-watch.timer <<'EOF'
[Unit]
Description=A red CI run of dev as a signal, every 10 minutes
[Timer]
OnCalendar=*:0/10
Persistent=true
[Install]
WantedBy=timers.target
EOF
systemctl daemon-reload
systemctl enable --quiet --now soulshale-ci-watch.timer

echo "== upstream watch (soulshale-upstream-watch: new Minecraft versions and a non-alpha Paper API as signals)"
# Every 3 hours scripts/upstream-watch.sh of the newest dev (from the status report's clone, as
# the user soulshale-status, state in its home) checks Mojang's version manifest and the Paper
# API of the Minecraft version in data/vanilla/version.toml; each new version and each Paper
# channel change to beta or stable goes to the signal inbox once. `soulshale-upstream-watch
# print` checks without sending (and without changing the state).
write_if_changed /usr/local/bin/soulshale-upstream-watch 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-upstream-watch [run | print]
# run (soulshale-upstream-watch.timer, every 3 hours): scripts/upstream-watch.sh of the newest dev
# as the user soulshale-status; its findings go to the signal inbox (soulshale-signal).
# print: the findings only, on a copy of the state, nothing is sent. Installed by
# scripts/testserver/provision.sh.
set -uo pipefail
home=/var/lib/soulshale-status
mode=${1:-run}
case $mode in run | print) ;; *) echo "usage: soulshale-upstream-watch [run | print]" >&2; exit 2 ;; esac
work=$(mktemp -d) || exit 1
trap 'rm -rf "$work"' EXIT
install -d -o soulshale-status "$work/scripts" "$work/data/vanilla"
install -d -o soulshale-status -m 700 "$home/upstream-watch"
cd "$home/repo" || exit 1
runuser -u soulshale-status -- git fetch -q origin dev 2> /dev/null || true
for file in scripts/upstream-watch.sh data/vanilla/version.toml; do
    runuser -u soulshale-status -- git show "origin/dev:$file" > "$work/$file" 2> /dev/null \
        || { echo "$file is not on dev yet"; exit 0; }
done
state=$home/upstream-watch
if [ "$mode" = print ]; then
    cp -a "$home/upstream-watch/." "$work/state" 2> /dev/null || install -d "$work/state"
    state=$work/state
fi
chown -R soulshale-status: "$work"
runuser -u soulshale-status -- env UPSTREAM_WATCH_STATE="$state" \
    timeout 5m bash "$work/scripts/upstream-watch.sh" --out "$work/signals.tsv"
[ "$mode" = print ] && exit 0
while IFS=$'\t' read -r severity key title text; do
    soulshale-signal "$severity" upstream upstream-watch "$key" "$title" "${text//\\n/$'\n'}"
done < "$work/signals.tsv" 2> /dev/null
exit 0
EOF
write_if_changed /etc/systemd/system/soulshale-upstream-watch.service <<'EOF'
[Unit]
Description=New Minecraft versions and a non-alpha Paper API as signals (soulshale-upstream-watch)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-upstream-watch run
TimeoutStartSec=10min
Nice=10
EOF
write_if_changed /etc/systemd/system/soulshale-upstream-watch.timer <<'EOF'
[Unit]
Description=New Minecraft versions and a non-alpha Paper API as signals, every 3 hours
[Timer]
OnCalendar=0/3:20
Persistent=true
[Install]
WantedBy=timers.target
EOF
systemctl daemon-reload
systemctl enable --quiet --now soulshale-upstream-watch.timer

echo "== plugin index (soulshale-plugin-index: weekly renewal of the layer's top-500 plugin list and internals scan)"
# Every Sunday 13:30 Berlin time (never in the night window 03:00-06:59) the Open Bukkit Layer's
# scripts/plugin-index-update.sh of its newest main runs as the user soulshale-plugins in
# test.slice: it renews the pinned list of the ~500 most downloaded plugins, downloads only the
# jars its persistent cache lacks (slowly, official APIs only), reruns the internals scan and
# compares with the last run. What changed (new/dropped plugins, new versions, new/closed gaps)
# and a cache over its cap go to the signal inbox; a failed run as an error with its log. Then
# its scripts/plugin-start-compare.sh starts every plugin that is new or got a new version since
# its last comparison once on Paper and once on Soulshale (the newest green dev of 30001 with the
# layer release it pins, the load bot of that build), one server at a time, with the plugins it
# needs from the cache, and compares enabled plugins, errors, exceptions and warnings: one signal
# per run with the ranked differences only Soulshale has (and what also fails on Paper). It starts
# no plugin after 02:30 Berlin time (the rest waits for the next week) and is stopped by 03:00. It
# never pushes. `soulshale-plugin-index print` runs it without sending. Cache and state in
# /var/lib/soulshale-plugins/.cache/soulshale, logs of the last run in /var/lib/soulshale-plugins/
# last.log and start.log, the comparison's report in repo/build/plugin-start/report.md.
plugins_home=/var/lib/soulshale-plugins
id soulshale-plugins > /dev/null 2>&1 ||
    useradd --system --home-dir "$plugins_home" --create-home --shell /usr/sbin/nologin soulshale-plugins
install -d -m 750 -o soulshale-plugins -g soulshale-plugins "$plugins_home"
if [ ! -d "$plugins_home/repo/.git" ]; then
    runuser -u soulshale-plugins -- git clone -q --branch main \
        https://github.com/hthoene/open-bukkit-layer.git "$plugins_home/repo"
fi
write_if_changed /usr/local/bin/soulshale-plugin-index 755 <<'EOF'
#!/usr/bin/env bash
# Usage: soulshale-plugin-index [run | print]
# run (soulshale-plugin-index.timer, weekly): scripts/plugin-index-update.sh of the Open Bukkit
# Layer's newest main as the user soulshale-plugins; what changed goes to the signal inbox
# (soulshale-signal, which never fails or hangs its caller). print: the same run, nothing is sent.
# Installed by scripts/testserver/provision.sh.
set -uo pipefail
home=/var/lib/soulshale-plugins
mode=${1:-run}
case $mode in run | print) ;; *) echo "usage: soulshale-plugin-index [run | print]" >&2; exit 2 ;; esac
hour=$(TZ=Europe/Berlin date +%-H)
if [ "$mode" = run ] && [ "$hour" -ge 3 ] && [ "$hour" -lt 7 ]; then
    echo "03:00-06:59 Berlin time belongs to the nightly runs; skipped until next week"
    exit 0
fi
cd "$home/repo" || exit 1
runuser -u soulshale-plugins -- git fetch -q origin main && runuser -u soulshale-plugins -- git checkout -q -f --detach origin/main
token=$(cat /etc/soulshale-test/github-token 2> /dev/null)
runuser -u soulshale-plugins -- env HOME="$home" GITHUB_TOKEN="$token" \
    timeout 8h bash scripts/plugin-index-update.sh > "$home/last.log" 2>&1
rc=$?
cat "$home/repo/build/plugin-index/summary.md" 2> /dev/null
signals() { # <source> <signals.tsv> <report>
    [ "$mode" = print ] && return 0
    while IFS=$'\t' read -r severity key title text; do
        timeout 120 soulshale-signal --file "$3" "$severity" plugins "$1" "$key" "$title" "${text//\\n/$'\n'}" || true
    done < "$2" 2> /dev/null
}
failed() { # <source> <log> <title>
    [ "$mode" = print ] && return 0
    timeout 120 soulshale-signal --file "$2" error plugins "$1" "$1:run-failed" "$3" "$(tail -n 20 "$2")" || true
}
if [ "$rc" -ne 0 ] && [ "$rc" -ne 3 ]; then
    failed plugin-index "$home/last.log" "Plugin index: the weekly run failed (exit $rc)"
    exit 0
fi
signals plugin-index "$home/repo/build/plugin-index/signals.tsv" "$home/repo/build/plugin-index/summary.md"

# The start comparison: the newest green dev (30001) with the layer release it pins and its load bot.
work=$home/start
rm -rf "$work"
install -d -o soulshale-plugins -g soulshale-plugins "$work"
layer=/var/lib/soulshale-autodeploy/plugins-30040/openbukkit
loadbot=/var/lib/soulshale-autodeploy/loadbot
if [ ! -x /opt/soulshale/30001/soulshale ] || [ ! -f "$layer/plugin.toml" ] || [ ! -x "$loadbot" ]; then
    echo "no Soulshale build, layer or load bot of the newest green dev yet" > "$home/start.log"
    failed plugin-start "$home/start.log" "Plugin start comparison: no Soulshale build, layer or load bot to compare with"
    exit 0
fi
install -o soulshale-plugins -m 755 /opt/soulshale/30001/soulshale "$loadbot" "$work/"
cp -r "$layer" "$work/openbukkit"
chown -R soulshale-plugins: "$work"
# No plugin starts after 02:30 Berlin time; the run ends by 03:00, before the nightly runs.
deadline=$(TZ=Europe/Berlin date -d 02:30 +%s)
[ "$deadline" -gt "$(date +%s)" ] || deadline=$((deadline + 86400))
runuser -u soulshale-plugins -- env HOME="$home" EULA=true SOULSHALE_BIN="$work/soulshale" LOADBOT_BIN="$work/loadbot" \
    timeout $((deadline - $(date +%s) + 1800)) bash scripts/plugin-start-compare.sh --layer "$work/openbukkit" \
    --deadline "$deadline" > "$home/start.log" 2>&1
crc=$?
cat "$home/repo/build/plugin-start/report.md" 2> /dev/null
rm -rf "$work"
if [ "$crc" -ne 0 ]; then
    failed plugin-start "$home/start.log" "Plugin start comparison: the weekly run failed (exit $crc)"
    exit 0
fi
signals plugin-start "$home/repo/build/plugin-start/signals.tsv" "$home/repo/build/plugin-start/report.md"
exit 0
EOF
write_if_changed /etc/systemd/system/soulshale-plugin-index.service <<'EOF'
[Unit]
Description=Weekly renewal of the Open Bukkit Layer's plugin index and internals scan, start comparison of new plugins (soulshale-plugin-index)
After=network-online.target
Wants=network-online.target
[Service]
Type=oneshot
ExecStart=/usr/local/bin/soulshale-plugin-index run
TimeoutStartSec=15h
Slice=test.slice
MemoryMax=4G
MemorySwapMax=0
Nice=10
IOSchedulingClass=idle
EOF
write_if_changed /etc/systemd/system/soulshale-plugin-index.timer <<'EOF'
[Unit]
Description=Weekly renewal of the Open Bukkit Layer's plugin index, Sundays 13:30 Berlin time
[Timer]
OnCalendar=Sun *-*-* 13:30:00 Europe/Berlin
Persistent=true
[Install]
WantedBy=timers.target
EOF
systemctl daemon-reload
systemctl enable --quiet --now soulshale-plugin-index.timer

echo "== players (whitelisted and OP 4 on Paper; copied into Soulshale instances on deploy)"
for _ in $(seq 60); do
    paper-rcon list > /dev/null 2>&1 && break
    sleep 2
done
echo "$players" | jq -r '.[].name' | while read -r name; do
    jq -e --arg n "$name" 'any(.[]; .name == $n)' /opt/paper/whitelist.json > /dev/null \
        || paper-rcon whitelist add "$name"
    jq -e --arg n "$name" 'any(.[]; .name == $n and .level == 4)' /opt/paper/ops.json > /dev/null \
        || paper-rcon op "$name"
done
echo "== done"
