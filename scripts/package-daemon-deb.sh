#!/bin/bash
# package-daemon-deb.sh — build the standalone k2-daemon and package it
# as a Debian .deb for Linux hosts (headless servers, the K2 Cloud
# fleet, and Linux desktops that want the daemon without the app).
#
# Layout:
#   /usr/bin/k2-daemon                          — the daemon binary
#   /usr/bin/k5-cli                             — the k5 command's program,
#                                                 beside the daemon; off by
#                                                 default (only the owner's
#                                                 "New k5 command (Beta)"
#                                                 switch runs it)
#   /usr/lib/systemd/user/k2-daemon.service     — systemd USER unit
#   /usr/lib/systemd/user/k2-daemon-home.service — creates ~/.k2 first
#   /usr/lib/tmpfiles.d/k2-x11.conf             — /tmp/.X11-unix kept for
#                                                 the virtual desktop
#                                                 (packaging/linux; postinst
#                                                 makes it now)
#   /usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md — third-party licence
#                                                 notices (resources/)
#   /usr/share/doc/k2-daemon/LICENSE.md         — K2's own licence
#
# The unit mirrors the macOS launchd agent (dev.k2.daemon, see
# crates/k2-client/src/wake.rs `DaemonPlist::canonical`): plain
# `k2-daemon` with no args, start on login (WantedBy=default.target ≙
# RunAtLoad), restart on crash (Restart=always ≙ KeepAlive), stdout /
# stderr appended to ~/.k2/daemon.stdout.log / daemon.stderr.log.
# k2-daemon-home.service creates ~/.k2 first: systemd opens those log
# files before any command in the daemon unit.
#
# Deliberately NOT auto-enabled on install — the user (or provisioning
# script) opts in:
#   systemctl --user daemon-reload
#   systemctl --user enable --now k2-daemon
# (On headless boxes run `loginctl enable-linger <user>` first so the
# user manager exists without an interactive login.)
#
# Run from any repo checkout on a Linux box:
#   scripts/package-daemon-deb.sh
# Output: dist/k2-daemon_<version>_<arch>.deb
#
# Two steps, so tests/packaging/linux-brand-deb.sh can pack stand-in
# programs (source this file, then call the second):
#   k2_daemon_deb_build   build and check the three programs (sets BIN,
#                         NODE_BIN, K5_BIN, VERSION, ARCH)
#   k2_daemon_deb_pack <daemon> <node> <k5-cli> <version> <arch> <out-dir>
#                         stage them, the units and DEBIAN/control, and
#                         build <out-dir>/<package>_<version>_<arch>.deb
# Their bodies keep the left margin: tests read the heredocs at column 0.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

k2_daemon_deb_build() {
cd "$PROJECT_DIR"

if [ "$(uname -s)" != "Linux" ]; then
    echo "package-daemon-deb: FATAL — .deb packaging must run on a Linux host" >&2
    exit 1
fi
for tool in cargo dpkg-deb dpkg; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "package-daemon-deb: FATAL — missing tool: $tool" >&2
        exit 1
    }
done

# Version from Cargo metadata (no jq dependency: cargo pkgid prints
# `path+file:///…#k2-daemon@0.40.30`). Arch from dpkg itself.
VERSION="$(cargo pkgid -p k2-daemon | sed 's/.*[@#]//')"
ARCH="$(dpkg --print-architecture)"
case "$VERSION" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *)
        echo "package-daemon-deb: FATAL — could not parse k2-daemon version (got '$VERSION')" >&2
        exit 1
        ;;
esac

# Pre-packaged Gmail OAuth must be baked at compile time (option_env!).
# shellcheck source=scripts/require-mail-oauth-build-env.sh
. "$(cd "$(dirname "$0")" && pwd)/require-mail-oauth-build-env.sh"
# Source repo .env if present (same keys as release.sh).
_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -f "$_ROOT/.env" ]; then
    set -a
    # shellcheck disable=SC1091
    . "$_ROOT/.env"
    set +a
fi
# Gmail required OOTB; Microsoft only warns loudly unless K2_REQUIRE_MICROSOFT_OAUTH=1.
require_mail_oauth_build_env

echo "package-daemon-deb: building k2-daemon v$VERSION ($ARCH, release)"
# k2-ptyd P84: the daemon embeds the PTY host (no separate /usr/bin file).
# shellcheck source=scripts/linux-ptyd-embed.sh
. "$_ROOT/scripts/linux-ptyd-embed.sh"
k2_ptyd_build_for_embed
# The remote desktop helper rides inside the daemon the same way
# (prd-remote-desktop-tab-v1 D3; no separate /usr/bin file).
k2_deskd_build_for_embed
cargo build --release -p k2-daemon --bin k2-daemon
cargo build --release -p k2-node --bin k2-node
cargo build --release -p k5-cli --bin k5-cli
BIN="${CARGO_TARGET_DIR:-target}/release/k2-daemon"
NODE_BIN="${CARGO_TARGET_DIR:-target}/release/k2-node"
K5_BIN="${CARGO_TARGET_DIR:-target}/release/k5-cli"
[ -x "$BIN" ] || { echo "package-daemon-deb: FATAL — $BIN missing after build" >&2; exit 1; }
assert_daemon_oauth_not_placeholder "$BIN"
assert_daemon_embeds_ptyd "$BIN"
assert_daemon_embeds_deskd "$BIN"
case "$(uname -m)" in
    x86_64 | amd64) K5_KIND=linux-x86_64 ;;
    aarch64 | arm64) K5_KIND=linux-aarch64 ;;
    *) echo "package-daemon-deb: FATAL — no k5-cli check for $(uname -m)" >&2; exit 1 ;;
esac
python3 -I scripts/lib/check-k5-cli.py "$K5_BIN" cli/k2 "$K5_KIND"
}

k2_daemon_deb_pack() {
BIN="$1"
NODE_BIN="$2"
K5_BIN="$3"
VERSION="$4"
ARCH="$5"
OUT_DIR="$6"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
PKGROOT="$STAGE/k2-daemon_${VERSION}_${ARCH}"

install -D -m 0755 "$BIN" "$PKGROOT/usr/bin/k2-daemon"
# Compute nodes: installed, never enabled (k2 compute local enable).
install -D -m 0755 "$NODE_BIN" "$PKGROOT/usr/bin/k2-node"
# The k5 command's program, where k2-client's cli_install looks for it
# (beside the daemon). Off by default.
install -D -m 0755 "$K5_BIN" "$PKGROOT/usr/bin/k5-cli"
# Licence notices (they must ship in every package): the binaries
# above carry third-party code (the PostgreSQL parser, SQLite, ...) whose
# licences want their notices shipped with it.
# scripts/check-third-party-notices.sh checks the built .deb below.
install -D -m 0644 "$PROJECT_DIR/resources/THIRD-PARTY-NOTICES.md" \
    "$PKGROOT/usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md"
install -D -m 0644 "$PROJECT_DIR/LICENSE.md" "$PKGROOT/usr/share/doc/k2-daemon/LICENSE.md"
install -d "$PKGROOT/usr/lib/systemd/user"
cat > "$PKGROOT/usr/lib/systemd/user/k2-daemon.service" <<'UNIT'
# k2-daemon systemd USER unit — Linux twin of the macOS launchd agent
# dev.k2.daemon (RunAtLoad=true, KeepAlive=true, logs under ~/.k2/).
#
# systemd opens StandardOutput= before any command in this unit, so the
# log directory has to exist already. k2-daemon-home.service creates it.
#
# Enable per-user, after installing the k2-daemon package:
#   systemctl --user daemon-reload
#   systemctl --user enable --now k2-daemon
# Headless boxes need a lingering user manager first:
#   loginctl enable-linger <user>
[Unit]
Description=K2 daemon — AI workspace orchestration backend
Documentation=https://k2.dev
After=network.target k2-daemon-home.service
Requires=k2-daemon-home.service

[Service]
Type=simple
ExecStart=/usr/bin/k2-daemon
Restart=always
RestartSec=2
# 77: this computer runs K5 now (k2_client::takeover_marker): stopped for
# good, never restarted. A clean exit (0) still restarts: updates use it.
RestartPreventExitStatus=77
# Agents run in this unit's cgroup. The default OOMPolicy=stop turns one
# OOM-killed agent into a stop + restart of the whole daemon; continue lets
# only that process die. (The stage H drop-in carries the same line.)
OOMPolicy=continue
# KillMode=process (k2-ptyd, prd-k2-ptyd-v1 P87): a stop, restart or crash
# signals only the daemon. k2-ptyd, the agents it hosts, frpc and Apps live
# on in the unit's cgroup and the next daemon adopts them; an explicit stop
# ends the agents itself (the daemon reads the systemd stop job). With
# control-group a restart would kill every agent. Runtime stage H's drop-in
# (<unit>.d/k2-handoff.conf) carries the same line, plus NotifyAccess=main
# and ExecReload=SIGUSR2 for the no-downtime systemctl reload.
KillMode=process
# A hand-off successor (systemctl reload) is not systemd's child: systemd
# can't wait for it and would SIGKILL it at stop/restart, skipping its
# graceful shutdown (k2-ptyd: a stop must end agents, a restart keeps
# them). systemd waits for its own ExecStop: SIGTERM the main process
# and wait until it is gone. The daemon hands off only with this line.
ExecStop=/bin/sh -c 'kill -TERM "$$MAINPID" 2>/dev/null; while kill -0 "$$MAINPID" 2>/dev/null; do sleep 0.2; done' k2-wait-mainpid
# The unit's own runtime dir (/run/k2; XDG_RUNTIME_DIR/k2 for a user unit)
# holds frpc.toml and agents' secret files: systemd-logind deletes
# /run/user/<uid> and the user's /dev/shm files when their last login
# session ends. Preserve keeps it across restarts (frpc and agents outlive
# the daemon process). (The stage H drop-in carries the same lines.)
RuntimeDirectory=k2
RuntimeDirectoryMode=0700
RuntimeDirectoryPreserve=yes
StandardOutput=append:%h/.k2/daemon.stdout.log
StandardError=append:%h/.k2/daemon.stderr.log

[Install]
WantedBy=default.target
UNIT
chmod 0644 "$PKGROOT/usr/lib/systemd/user/k2-daemon.service"
cat > "$PKGROOT/usr/lib/systemd/user/k2-daemon-home.service" <<'HOME'
# Creates ~/.k2 before k2-daemon opens its log files.
# The daemon unit uses StandardOutput=append:%h/.k2/..., and systemd
# opens that path before it runs any command in that unit.
[Unit]
Description=Create ~/.k2 for the K2 daemon logs
Before=k2-daemon.service
# Never while ~/.k5 exists: K5's switch, or a Move back stopped part-way,
# keeps the data there, and an empty ~/.k2 beside it would start K2 on
# nothing.
ConditionPathExists=!%h/.k5

[Service]
Type=oneshot
ExecStart=/bin/mkdir -p %h/.k2
RemainAfterExit=yes
HOME
chmod 0644 "$PKGROOT/usr/lib/systemd/user/k2-daemon-home.service"

# The X socket folder the virtual desktop's Xvfb needs, kept from boot and
# through Ubuntu's daily tmp clean (packaging/linux/k2-x11.conf says why).
install -D -m 0644 "$PROJECT_DIR/packaging/linux/k2-x11.conf" "$PKGROOT/usr/lib/tmpfiles.d/k2-x11.conf"

INSTALLED_SIZE=$(( ($(du -sb "$PKGROOT" | cut -f1) + 1023) / 1024 ))
install -d "$PKGROOT/DEBIAN"
# Make it now, not only at the next boot. A box without systemd-tmpfiles
# (or a link at that path, which tmpfiles refuses) never fails the
# install: the daemon asks the root helper for the folder when a desktop
# starts (desktop x11-dir).
cat > "$PKGROOT/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ] && command -v systemd-tmpfiles >/dev/null 2>&1; then
    systemd-tmpfiles --create /usr/lib/tmpfiles.d/k2-x11.conf || true
fi
exit 0
POSTINST
chmod 0755 "$PKGROOT/DEBIAN/postinst"
cat > "$PKGROOT/DEBIAN/control" <<CONTROL
Package: k2-daemon
Version: $VERSION
Section: devel
Priority: optional
Architecture: $ARCH
Maintainer: Alakazam Labs <hello@alakazamlabs.com>
Homepage: https://k2.dev
Installed-Size: $INSTALLED_SIZE
Description: K2 daemon - AI workspace orchestration backend
 Headless backend for K2 by Alakazam Labs. Owns workspaces, terminal
 PTYs, agents, and the local HTTP/WebSocket API that the K2 app, CLI,
 and mobile companion connect to.
 .
 Not started automatically. Enable the bundled systemd user unit:
   systemctl --user daemon-reload
   systemctl --user enable --now k2-daemon
 On headless machines run 'loginctl enable-linger <user>' first.
CONTROL

# Another brand (K2_BRAND_DIR set, not brand k2): the same package under its
# name (k5-daemon provides, replaces and conflicts k2-daemon), its unit swap
# and its text, from these files (packaging/linux-brand.py). With no
# K2_BRAND_DIR nothing here runs: brand k2's package is the one above.
DEB_NAME="k2-daemon"
if [ -n "${K2_BRAND_DIR:-}" ] && [ "$(python3 -I "$PROJECT_DIR/packaging/linux-brand.py" id)" != "k2" ]; then
    DEB_NAME="$(python3 -I "$PROJECT_DIR/packaging/linux-brand.py" deb "$PKGROOT")"
fi

mkdir -p "$OUT_DIR"
OUT="$OUT_DIR/${DEB_NAME}_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$PKGROOT" "$OUT"
bash "$PROJECT_DIR/scripts/check-third-party-notices.sh" --deb "$OUT"
echo "package-daemon-deb: built $OUT"
dpkg-deb --info "$OUT"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    k2_daemon_deb_build
    k2_daemon_deb_pack "$BIN" "$NODE_BIN" "$K5_BIN" "$VERSION" "$ARCH" "$PROJECT_DIR/dist"
fi
