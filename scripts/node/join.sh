#!/bin/sh
# Join this machine to a @@PRODUCT@@ server's compute with a join link
# (prd-compute-join-links-v1 §4.1). The server serves this file at
# /cli/compute/join.sh with its own address filled in; it holds no secret.
#
#   curl -fsSL @@SERVER@@/cli/compute/join.sh | sudo sh -s -- XXXXX-XXXXX.0123456789abcdef [--leave-homes]
#
# --leave-homes (the link's "home folders: leave as they are") answers the
# setup's home question with --no-private-home; without it, --private-home
# (chmod 700 the people's home folders, so jobs can't read them).
#
# What it does, as root:
#   1. checks the join code's shape;
#   2. asks the server which k2-node build to use for this OS and CPU, and
#      the SHA-256 the server checked (the release signature, with the
#      root-helper key);
#   3. downloads that build into a private temp folder and refuses it unless
#      its SHA-256 matches;
#   4. collects what this machine says about itself (hostname, OS, CPUs,
#      memory, free disk, missing tools) for the owner's approval card;
#   5. runs `k2-node setup`, which installs the node and joins; the code goes
#      in on stdin from a file only root can read, never on a command line.
# The machine then waits for the owner's approval.
set -eu

SERVER="@@SERVER@@"
TOOLS="cc gcc make cmake cargo rustc python3 pkg-config clang git"

say() { printf '%s\n' "$*"; }
die() { printf 'join: %s\n' "$*" >&2; exit 1; }

CODE="${1:-}"
HOME_FLAG="--private-home"
case "${2:-}" in
    "") ;;
    --leave-homes) HOME_FLAG="--no-private-home" ;;
    *) die "unknown option: $2 (the line takes the code, then optionally --leave-homes)" ;;
esac
[ -n "$CODE" ] || die "pass the join code: curl -fsSL $SERVER/cli/compute/join.sh | sudo sh -s -- <code>"
case "$CODE" in
    [0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z]-[0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z].[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;;
    *) die "that doesn't look like a join code (XXXXX-XXXXX.0123456789abcdef); copy the whole line again" ;;
esac
[ "$(id -u)" = "0" ] || die "run it with sudo: curl -fsSL $SERVER/cli/compute/join.sh | sudo sh -s -- <code>"

case "$(uname -s)" in
    Linux) OS=linux ;;
    Darwin) OS=macos ;;
    *) die "this machine's OS ($(uname -s)) can't be a compute node yet (Linux and macOS on Apple silicon can)" ;;
esac
case "$(uname -m)" in
    x86_64|amd64) ARCH=x86_64 ;;
    aarch64|arm64) ARCH=aarch64 ;;
    *) die "no k2-node build for this CPU ($(uname -m))" ;;
esac
[ "$OS/$ARCH" != "macos/x86_64" ] || die "no k2-node build for Intel Macs; Macs with Apple silicon can join"

command -v curl >/dev/null 2>&1 || die "curl is needed"
if command -v sha256sum >/dev/null 2>&1; then
    sha() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
    sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    die "sha256sum or shasum is needed to check the download"
fi

TMP="$(mktemp -d)"
chmod 700 "$TMP"
trap 'rm -rf "$TMP"' EXIT INT TERM

# 2. Which build, and the SHA-256 the server checked.
INFO="$(curl -fsS "$SERVER/cli/compute/join/node?os=$OS&arch=$ARCH")" \
    || die "the server couldn't say which k2-node to use for $OS-$ARCH (see above); try again in a minute"
field() { printf '%s' "$INFO" | tr ',{}' '\n\n\n' | sed -n "s/^ *\"$1\" *: *\"\\([^\"]*\\)\".*/\\1/p" | head -n 1; }
URL="$(field url)"
WANT="$(field sha256)"
VERSION="$(field version)"
[ -n "$URL" ] && [ -n "$WANT" ] || die "the server's answer had no build for $OS-$ARCH: $INFO"
case "$URL" in https://*) ;; *) die "refusing a k2-node download that isn't https: $URL" ;; esac

# 3. Download and check.
say "Downloading k2-node $VERSION for $OS-$ARCH…"
curl -fsSL -o "$TMP/k2-node" "$URL" || die "download failed: $URL"
GOT="$(sha "$TMP/k2-node")"
[ "$GOT" = "$WANT" ] || die "the download's SHA-256 ($GOT) isn't the one the server checked ($WANT); refusing it"
chmod 755 "$TMP/k2-node"

# 4. What this machine says about itself (shown on the owner's card as
#    the machine's own word, unverified until approval).
clip() { printf '%s' "$1" | tr -d '\n\r' | cut -c1-64; }
HOSTNAME_FULL="$(clip "$(hostname 2>/dev/null || uname -n)")"
NAME="$(hostname -s 2>/dev/null || uname -n)"
NAME="$(printf '%s' "$NAME" | tr 'A-Z' 'a-z' | tr -c 'a-z0-9-' '-' | sed 's/--*/-/g; s/^-//; s/-$//' | cut -c1-32)"
[ -n "$NAME" ] || NAME="node"
if [ "$OS" = linux ]; then
    OSV="$(. /etc/os-release 2>/dev/null && printf '%s' "${PRETTY_NAME:-}")"
    CPUS="$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN)"
    MEM_MB="$(awk '/^MemTotal:/ {printf "%d", $2/1024}' /proc/meminfo 2>/dev/null)"
    DISK_GB="$(df -Pk /var 2>/dev/null | awk 'NR==2 {printf "%d", $4/1048576}')"
else
    OSV="macOS $(sw_vers -productVersion 2>/dev/null)"
    CPUS="$(sysctl -n hw.ncpu 2>/dev/null)"
    MEM_MB="$(( $(sysctl -n hw.memsize 2>/dev/null || echo 0) / 1048576 ))"
    DISK_GB="$(df -Pk /Library 2>/dev/null | awk 'NR==2 {printf "%d", $4/1048576}')"
fi
MISSING=""
OK=0
for t in $TOOLS; do
    if command -v "$t" >/dev/null 2>&1; then OK=$((OK + 1)); else MISSING="${MISSING:+$MISSING,}$t"; fi
done

# 5. Install and join. The code reaches k2-node on stdin only.
umask 077
printf '%s\n' "$CODE" > "$TMP/code"
HUMAN="${SUDO_USER:-}"
set -- setup "$HOME_FLAG" --controller "$SERVER" --enroll - --name "$NAME" \
    --label "join.hostname=$HOSTNAME_FULL" \
    --label "join.os=$OS" \
    --label "join.os_version=$(clip "$OSV")" \
    --label "join.arch=$ARCH" \
    --label "join.cpus=$(clip "$CPUS")" \
    --label "join.mem_mb=$(clip "$MEM_MB")" \
    --label "join.disk_free_gb=$(clip "$DISK_GB")" \
    --label "join.tools_ok=$OK" \
    --label "join.tools_missing=$(clip "$MISSING")"
if [ -n "$HUMAN" ] && [ "$HUMAN" != root ]; then
    set -- "$@" --human "$HUMAN"
fi
say "Joining $SERVER as $NAME…"
"$TMP/k2-node" "$@" < "$TMP/code" || die "k2-node setup failed (above). Nothing was approved on the server."
say ""
say "This machine asked to join $SERVER (the name it got is in k2-node's line above)."
say "It waits for the owner's approval: the Compute page, or @@CLI@@ compute node approve <name>."
