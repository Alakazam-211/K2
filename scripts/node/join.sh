#!/bin/sh
# Join this machine to a @@PRODUCT@@ server's compute with a join link
# (prd-compute-join-links-v1 §4.1). The server serves this file at
# /cli/compute/join.sh with its own address filled in; it holds no secret.
#
#   curl -fsSL --proto '=https' '@@SERVER@@/cli/compute/join.sh' | sudo sh [-s -- --leave-homes]
#
# The join code is never on a command line (sh's argv is world-readable in
# /proc, sudo logs its COMMAND=, shells keep history) or in the environment
# (`sudo VAR=… sh` puts it in sudo's argv and log). It comes from one of two
# places:
#   - K2_JOIN_CODE_FILE: a file only its owner can read (chmod 600), for
#     headless installs: sudo K2_JOIN_CODE_FILE=/root/join-code sh
#   - otherwise the terminal (/dev/tty), with echo off: stdin is this script.
# K2_JOIN_CODE (the code itself in the environment) is refused, never read.
#
# --leave-homes (the link's "home folders: leave as they are") answers the
# setup's home question with --no-private-home; without it, --private-home
# (chmod 700 the people's home folders, so jobs can't read them).
#
# What it does, as root:
#   1. reads the join code (above) and checks its shape;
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

SERVER='@@SERVER@@'
TOOLS="cc gcc make cmake cargo rustc python3 pkg-config clang git"

say() { printf '%s\n' "$*"; }
die() { printf '%s\n' "$*" >&2; exit 1; }
# The machine's words (K2 Design's spec §6): plain, no internal names.
CANT="This machine can't join yet"
EVERY_OS="Linux, and Macs with Apple silicon, can join."

HOME_FLAG="--private-home"
case "${1:-}" in
    "") ;;
    --leave-homes) HOME_FLAG="--no-private-home" ;;
    # A join code on the command line is refused, never used: it would sit
    # in argv, sudo's log and the shell's history.
    *-*.*) die "The join code doesn't go on the command line. Run the line as it is; it asks for the code." ;;
    *) die "Unknown option: $1. Copy the line again from the Compute page." ;;
esac
[ "$#" -le 1 ] || die "Unknown option: $2. Copy the line again from the Compute page."
CODE=""
# The code itself in the environment is refused, never read: set on sudo's
# command line it sits in argv and sudo's log.
[ -z "${K2_JOIN_CODE+set}" ] || die "K2_JOIN_CODE isn't read: the code doesn't go in the environment. Run the line as it is (it asks for the code), or put the code in a file only root can read and run: sudo K2_JOIN_CODE_FILE=/root/join-code sh"
if [ -n "${K2_JOIN_CODE_FILE:-}" ]; then
    [ -f "$K2_JOIN_CODE_FILE" ] || die "K2_JOIN_CODE_FILE names no file: $K2_JOIN_CODE_FILE"
    # Group or others may read it: refused (chmod 600 first).
    [ -z "$(find "$K2_JOIN_CODE_FILE" -prune \( -perm -040 -o -perm -004 \) 2>/dev/null)" ] \
        || die "Others can read $K2_JOIN_CODE_FILE: chmod 600 it first."
    CODE="$(head -n 1 "$K2_JOIN_CODE_FILE" | tr -d ' \r\n')"
elif (: < /dev/tty) 2>/dev/null; then
    printf 'Join code (from the Compute page; it stays hidden as you paste): ' > /dev/tty
    # Echo comes back however the prompt ends: Ctrl-C, a kill, a hang-up or
    # a normal read (else the terminal stays silent after an interrupt).
    trap 'stty echo < /dev/tty 2>/dev/null' EXIT
    trap 'stty echo < /dev/tty 2>/dev/null; printf "\n" > /dev/tty; exit 130' INT TERM HUP
    stty -echo < /dev/tty 2>/dev/null || true
    IFS= read -r CODE < /dev/tty || CODE=""
    stty echo < /dev/tty 2>/dev/null || true
    trap - EXIT INT TERM HUP
    printf '\n' > /dev/tty
    CODE="$(printf '%s' "$CODE" | tr -d ' \r\n')"
else
    die "No terminal to ask for the join code. Put it in a file only root can read and run: sudo K2_JOIN_CODE_FILE=/root/join-code sh"
fi
[ -n "$CODE" ] || die "That isn't a whole join code. Copy it again from the Compute page."
case "$CODE" in
    [0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z]-[0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z][0-9A-Za-z].[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;;
    *) die "That isn't a whole join code. Copy it again from the Compute page." ;;
esac
[ "$(id -u)" = "0" ] || die "Run it with sudo: joining sets the machine up as root."

case "$(uname -s)" in
    Linux) OS=linux ;;
    Darwin) OS=macos ;;
    *) die "$CANT: $(uname -s) isn't supported. $EVERY_OS" ;;
esac
case "$(uname -m)" in
    x86_64|amd64) ARCH=x86_64 ;;
    aarch64|arm64) ARCH=aarch64 ;;
    *) die "$CANT: its CPU ($(uname -m)) isn't supported. $EVERY_OS" ;;
esac
[ "$OS/$ARCH" != "macos/x86_64" ] || die "$CANT: Intel Macs aren't supported. $EVERY_OS"
OS_WORD=Linux
[ "$OS" = linux ] || OS_WORD=macOS
say "Checking this machine: $OS_WORD, $ARCH"

command -v curl >/dev/null 2>&1 || die "$CANT: it needs curl."
if command -v sha256sum >/dev/null 2>&1; then
    sha() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
    sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    die "$CANT: it needs sha256sum or shasum to check the download."
fi

TMP="$(mktemp -d)"
chmod 700 "$TMP"
trap 'rm -rf "$TMP"' EXIT INT TERM

# 2. Which build, and the SHA-256 the server checked.
INFO="$(curl -fsS --proto '=https' "$SERVER/cli/compute/join/node?os=$OS&arch=$ARCH")" \
    || die "Couldn't join $SERVER: it can't offer the job runner for this machine right now (above). Try again later."
field() { printf '%s' "$INFO" | tr ',{}' '\n\n\n' | sed -n "s/^ *\"$1\" *: *\"\\([^\"]*\\)\".*/\\1/p" | head -n 1; }
URL="$(field url)"
WANT="$(field sha256)"
VERSION="$(field version)"
[ -n "$URL" ] && [ -n "$WANT" ] || die "Couldn't join $SERVER: it named no job runner for this machine. Try again later."
case "$URL" in https://*) ;; *) die "Couldn't join $SERVER: it named a download that isn't https, so nothing was installed." ;; esac

# 3. Download and check.
curl -fsSL --proto '=https' -o "$TMP/k2-node" "$URL" || die "The download didn't finish, so nothing was installed. Try again later."
GOT="$(sha "$TMP/k2-node")"
# The SHA-256 must be the one the server checked (its release signature).
[ "$GOT" = "$WANT" ] || die "The download didn't match the server's checksum, so nothing was installed. Try again later."
say "Getting the job runner $VERSION from $SERVER… checksum matches"
chmod 755 "$TMP/k2-node"

# 4. What this machine says about itself (shown on the owner's card as
#    the machine's own word, unverified until approval).
clip() { printf '%s' "$1" | tr -d '\n\r' | cut -c1-64; }
HOSTNAME_FULL="$(clip "$(hostname 2>/dev/null || uname -n)")"
# The node name from the hostname, by the server's own rule
# (k2_node_proto::names::from_hostname): the domain part dropped (as
# hostname -s does); lowercase; _ and spaces to -; the rest dropped; one -
# at a time, none at the ends; at most 32. The
# server adds a short suffix if the name is taken, and says which.
# BEGIN node_name
node_name() {
    # The domain part goes first, as hostname -s does (Box_A.local = Box_A).
    printf '%s' "${1%%.*}" | LC_ALL=C tr 'A-Z' 'a-z' | LC_ALL=C tr '_' '-' | LC_ALL=C tr '[:space:]' '-' \
        | LC_ALL=C tr -cd 'a-z0-9-' | sed 's/--*/-/g; s/^-//' | cut -c1-32 | sed 's/-*$//'
}
# END node_name
NAME="$(node_name "$(hostname -s 2>/dev/null || uname -n)")"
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
say "Asking to join…"
if ! "$TMP/k2-node" "$@" < "$TMP/code" > "$TMP/joined" 2>&1; then
    cat "$TMP/joined" >&2
    die "Couldn't join $SERVER: the reason is above."
fi
# k2-node's first line: "Enrolled as <name> (<pending|active>). Code: <6 digits>".
GOT="$(sed -n 's/^Enrolled as \([a-z0-9-]*\) (\([a-z]*\))\. Code: \(.*\)$/\1 \2 \3/p' "$TMP/joined" | head -n 1)"
GOT_NAME="${GOT%% *}"
GOT_REST="${GOT#* }"
GOT_STATE="${GOT_REST%% *}"
GOT_SAS="${GOT_REST#* }"
say ""
if [ -z "$GOT" ]; then
    cat "$TMP/joined"
    say "Joined $SERVER. Unless the link approves machines by itself, this machine waits for the owner's approval."
elif [ "$GOT_STATE" = active ]; then
    say "Joined $SERVER as $GOT_NAME. It can take jobs now."
else
    say "Joined $SERVER as $GOT_NAME (waiting for the owner's approval)"
    say "Code on this machine: $GOT_SAS"
fi
