#!/bin/bash
# Host orchestrator: clean Tart macOS VM new-user pairing smoke.
#
# Installs the given signed DMG on a fresh Sequoia guest (no prior K2 / no
# ~/.k2*), starts the bundled k2-daemon, and asserts the 0.40.35+ pairing
# contract:
#   - ~/.k2 exists
#   - ~/.k2so is a symlink → ~/.k2  (missing on 0.40.33/34 fresh installs)
#   - daemon.port readable via ~/.k2so (thin-client path)
#   - GET /boot-status on that port returns HTTP 200
#
# This is the check that would have failed on 0.40.33/34 while upgrades and
# Gatekeeper-only tests still looked green.
#
# Usage:
#   scripts/vm-newuser-pair-smoke.sh <dmg-path> [version-label]
#   scripts/vm-newuser-pair-smoke.sh --guest-env <dmg-path> [version-label]
#       print the guest's environment (the names below) and stop: no VM
#       (tests/packaging/vm-newuser-pair-brand.sh).
#
# The brand: K2_BRAND_DIR (else brand/k2), read through
# scripts/lib/release-names.sh (k2rn_load) and scripts/brand-values.mjs,
# as release.sh reads it. The guest gets the brand's names (the DMG's
# volume, the app, the daemon's helper app, the bundle id, the launchd
# label, the command's name) and the home a fresh install makes:
#   - brand k2: ~/.k2, with the ~/.k2so link (the K2SO-era names);
#   - brand k5 (the takeover on: K5's home move): ~/.k5, with ~/.k2 a link
#     to it (k2_client::home_move fresh_init), and no ~/.k2so;
#   - any other brand: its [machine] home, no link, no ~/.k2so.
#
# Example:
#   scripts/vm-newuser-pair-smoke.sh target/release/bundle/dmg/K2_0.40.54_aarch64.dmg 0.40.54
#
# Requirements (Apple Silicon macOS host):
#   - tart (brew install cirruslabs/cli/tart)
#   - sshpass (brew install sshpass)
#   - First run pulls ghcr.io/cirruslabs/macos-sequoia-base (~25GB compressed)
#
# Escape (loud): K2_SKIP_VM_PAIRING_SMOKE=1
#   Skips the gate. Prefer fixing tart/setup over skipping on release machines.
#
# Env:
#   K2_VM_BASE_IMAGE   — local tart image name or OCI ref
#                        default: k2-newuser-base, else pull sequoia-base
#   K2_VM_SSH_USER     — default admin
#   K2_VM_SSH_PASS     — default admin (cirruslabs image)
#   K2_VM_KEEP=1       — leave the ephemeral VM after a failure (debug)

set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
GUEST_SCRIPT="$PROJECT_DIR/scripts/vm-newuser-pair-guest.sh"

if [ "${K2_SKIP_VM_PAIRING_SMOKE:-}" = "1" ]; then
  echo "WARNING: K2_SKIP_VM_PAIRING_SMOKE=1 — skipping clean-VM new-user pairing smoke." >&2
  echo "WARNING: This gate catches fresh-install ~/.k2so pairing regressions (0.40.33/34)." >&2
  echo "WARNING: Only skip when tart is unavailable; do not skip on release cut machines." >&2
  exit 0
fi

PRINT_GUEST_ENV=0
if [ "${1:-}" = "--guest-env" ]; then
  PRINT_GUEST_ENV=1
  shift
fi
DMG_PATH="${1:-}"
LABEL="${2:-}"
if [ -z "$DMG_PATH" ]; then
  echo "Usage: $0 <dmg-path> [version-label]" >&2
  exit 2
fi
if [ ! -f "$DMG_PATH" ]; then
  echo "FATAL: DMG not found: $DMG_PATH" >&2
  exit 1
fi
DMG_PATH="$(cd "$(dirname "$DMG_PATH")" && pwd)/$(basename "$DMG_PATH")"
DMG_NAME="$(basename "$DMG_PATH")"

# --- the brand's names (release.sh's reader) ---
# release.sh exports the brand it loaded (K2RN_BRAND_ID): the smoke must
# test that one, not brand k2 because K2_BRAND_DIR didn't reach it.
RELEASE_BRAND_ID="${K2RN_BRAND_ID:-}"
# shellcheck source=scripts/lib/release-names.sh
source "$PROJECT_DIR/scripts/lib/release-names.sh"
k2rn_load "$PROJECT_DIR" "${LABEL:-0.0.0}" || exit 1
if [ -n "$RELEASE_BRAND_ID" ] && [ "$RELEASE_BRAND_ID" != "$K2RN_BRAND_ID" ]; then
  echo "FATAL: the smoke read brand $K2RN_BRAND_ID ($K2RN_BRAND_DIR), the release is brand $RELEASE_BRAND_ID: set K2_BRAND_DIR" >&2
  exit 1
fi
case "$DMG_NAME" in
  "${K2RN_STEM}_"*) ;;
  *)
    echo "FATAL: $DMG_NAME is not brand ${K2RN_BRAND_ID}'s disk image (${K2RN_STEM}_<version>_<arch>.dmg); K2_BRAND_DIR names the brand ($K2RN_BRAND_DIR)" >&2
    exit 1 ;;
esac
# What brand-values prints that release-names doesn't keep: the daemon's
# launchd label and the [machine] home. Read as data, never evaluated.
BRAND_VALUES="$(cd "$PROJECT_DIR" && K2_BRAND_DIR="$K2RN_BRAND_DIR" bun scripts/brand-values.mjs shell)" || {
  echo "FATAL: the brand in $K2RN_BRAND_DIR can't be read (scripts/brand-values.mjs shell)" >&2
  exit 1
}
brand_value() {
  printf '%s\n' "$BRAND_VALUES" | sed -n "s/^$1='\([^']*\)'\$/\1/p" | head -1
}
VM_LAUNCHD_DAEMON="$(brand_value BRAND_LAUNCHD_DAEMON)"
VM_MACHINE_HOME="$(brand_value BRAND_HOME)"
if [ -z "$VM_LAUNCHD_DAEMON" ] || [ -z "$VM_MACHINE_HOME" ]; then
  echo "FATAL: brand $K2RN_BRAND_ID ($K2RN_BRAND_DIR) has no BRAND_LAUNCHD_DAEMON or BRAND_HOME (scripts/brand-values.mjs shell)" >&2
  exit 1
fi
# The takeover (K5's home move, k2_brand::bridge::RECEIVE): brand k5 with
# [install] takeover = true. Only that build makes ~/.k5 on a fresh machine.
VM_TAKEOVER=0
BRAND_TOML="$K2RN_BRAND_DIR/brand.toml"
case "$BRAND_TOML" in /*) ;; *) BRAND_TOML="$PROJECT_DIR/$BRAND_TOML" ;; esac
if [ ! -f "$BRAND_TOML" ]; then
  echo "FATAL: no brand file at $BRAND_TOML" >&2
  exit 1
fi
if [ "$K2RN_BRAND_ID" = k5 ] && awk '
    /^[[:space:]]*\[/ { sec = $0; gsub(/[[:space:]]/, "", sec); next }
    sec == "[install]" && /^[[:space:]]*takeover[[:space:]]*=[[:space:]]*true([[:space:]]|#|$)/ { found = 1 }
    END { exit found ? 0 : 1 }' "$BRAND_TOML"; then
  VM_TAKEOVER=1
fi
# The K2SO-era names (k2_brand ids::K2SO_LEGACY: the dev.k2 id prefix).
VM_LEGACY=0
case "$K2RN_BUNDLE_ID" in dev.k2.*) VM_LEGACY=1 ;; esac
if [ "$VM_TAKEOVER" = 1 ]; then
  # k2_client::paths::K5_HOME_DIR_NAME; the old name links to it.
  VM_HOME=".k5"
  VM_HOME_LINK="$VM_MACHINE_HOME"
  VM_HOME_ABSENT=".k2so"
elif [ "$VM_LEGACY" = 1 ]; then
  VM_HOME="$VM_MACHINE_HOME"
  VM_HOME_LINK=".k2so"
  VM_HOME_ABSENT=""
else
  VM_HOME="$VM_MACHINE_HOME"
  VM_HOME_LINK=""
  VM_HOME_ABSENT=".k2so"
fi
# The DMG's volume is the product (tauri's productName): /Volumes/K5.
VM_VOLUME="$K2RN_PRODUCT"

if [ -z "$LABEL" ]; then
  # K2_0.40.54_aarch64.dmg → 0.40.54 ; K2_0.40.54-test_aarch64.dmg → 0.40.54-test
  LABEL="$(echo "$DMG_NAME" | sed -E "s/^${K2RN_STEM}_//; s/_aarch64\\.dmg\$//; s/\\.dmg\$//")"
fi

# The guest's environment, single-quoted into the remote command. None of
# these is a secret (the SSH password stays with sshpass, as before); a
# value holding a quote or a backslash is refused, never escaped.
GUEST_ENV=""
for kv in \
  "K2_LABEL=$LABEL" \
  "K2_DMG_NAME=$DMG_NAME" \
  "K2_VM_BRAND=$K2RN_BRAND_ID" \
  "K2_VM_VOLUME=$VM_VOLUME" \
  "K2_VM_APP=$K2RN_APP" \
  "K2_VM_DAEMON_APP=$K2RN_DAEMON_APP" \
  "K2_VM_BUNDLE_ID=$K2RN_BUNDLE_ID" \
  "K2_VM_LAUNCHD_DAEMON=$VM_LAUNCHD_DAEMON" \
  "K2_VM_CLI=$K2RN_CLI" \
  "K2_VM_HOME=$VM_HOME" \
  "K2_VM_HOME_LINK=$VM_HOME_LINK" \
  "K2_VM_HOME_ABSENT=$VM_HOME_ABSENT" \
  "K2_VM_K2SO_LEGACY=$VM_LEGACY"
do
  case "$kv" in
    *\'*|*\\*) echo "FATAL: a quote in the guest's value ${kv%%=*}: $kv" >&2; exit 1 ;;
  esac
  GUEST_ENV="${GUEST_ENV:+$GUEST_ENV }${kv%%=*}='${kv#*=}'"
done
if [ "$PRINT_GUEST_ENV" = 1 ]; then
  printf '%s\n' "$GUEST_ENV"
  exit 0
fi

if [ ! -f "$GUEST_SCRIPT" ]; then
  echo "FATAL: guest script missing: $GUEST_SCRIPT" >&2
  exit 1
fi

if [ "$(uname -s)" != "Darwin" ] || [ "$(uname -m)" != "arm64" ]; then
  echo "FATAL: clean-VM pairing smoke requires Apple Silicon macOS (got $(uname -s)/$(uname -m))." >&2
  echo "       Install tart on an arm64 Mac, or set K2_SKIP_VM_PAIRING_SMOKE=1 knowingly." >&2
  exit 1
fi

export PATH="/opt/homebrew/bin:/usr/local/bin:${PATH:-}"
# Never let `tart clone` make room by deleting other VMs. Its automatic
# pruning removes the least recently used local VMs and caches when free
# space looks short for the clone's full disk size (though an APFS clone
# takes almost none): on 2026-12-09 it deleted the base VM k2-gk-test that
# way. need_disk below is the guard instead (as scripts/rehearsal/k2-k5-vm.sh).
export TART_NO_AUTO_PRUNE=1
# Free space (GB) on this Mac before a clone of a local VM, and before one
# that pulls the OCI base (~25 GB compressed, more unpacked).
CLONE_FREE_GB=10
PULL_FREE_GB=50
free_gb() { /bin/df -g "$HOME" | awk 'NR==2 {print $4}'; }
need_disk() { # <GB> <what>
  local have
  have="$(free_gb)"
  case "$have" in ''|*[!0-9]*) echo "FATAL: can't read the free disk space on this Mac (df -g $HOME)" >&2; exit 1 ;; esac
  if [ "$have" -lt "$1" ]; then
    echo "FATAL: only ${have} GB free on this Mac; $2 needs at least $1 GB. Free some space (tart prune is NOT run for you)." >&2
    exit 1
  fi
  echo "  disk: ${have} GB free"
}
# GB a clone from $1 needs: an OCI ref pulls first.
clone_need_gb() {
  case "$1" in
    ghcr.io/*|*/*:*) echo "$PULL_FREE_GB" ;;
    *) echo "$CLONE_FREE_GB" ;;
  esac
}
if ! command -v tart >/dev/null 2>&1; then
  echo "FATAL: tart not found on PATH." >&2
  echo "       brew tap cirruslabs/cli && brew install cirruslabs/cli/tart" >&2
  exit 1
fi
if ! command -v sshpass >/dev/null 2>&1; then
  echo "FATAL: sshpass not found on PATH (needed for guest SSH)." >&2
  echo "       brew install sshpass" >&2
  exit 1
fi

SSH_USER="${K2_VM_SSH_USER:-admin}"
SSH_PASS="${K2_VM_SSH_PASS:-admin}"
BASE_PREFERRED="${K2_VM_BASE_IMAGE:-}"
OCI_DEFAULT="ghcr.io/cirruslabs/macos-sequoia-base:latest"
LOCAL_BASE="k2-newuser-base"
# Ephemeral name — deleted after run
VM_NAME="k2-pair-smoke-$$"
HOST_REPORT="/tmp/k2-newuser-pair-host-${LABEL}-$$.txt"
: > "$HOST_REPORT"

ssh_opts=(
  -F /dev/null
  -o StrictHostKeyChecking=no
  -o UserKnownHostsFile=/dev/null
  -o IdentitiesOnly=yes
  -o PreferredAuthentications=keyboard-interactive,password
  -o PasswordAuthentication=yes
  -o KbdInteractiveAuthentication=yes
  -o GSSAPIAuthentication=no
  -o PubkeyAuthentication=no
  # OpenSSH 9.5+ hides keystroke timing by default. sshpass then loses
  # the password on some attempts: "SSH ready" and the next login is
  # Permission denied. mac-q is OpenSSH 10.3.
  -o ObscureKeystrokeTiming=no
  -o NumberOfPasswordPrompts=1
  -o ConnectTimeout=10
)

# The ready loop can succeed and the very next login still be refused.
ssh_retry() {
  local attempt
  for attempt in 1 2 3 4 5; do
    if ssh_to "$@"; then
      return 0
    fi
    echo "  guest ssh attempt ${attempt} failed; retrying" >&2
    sleep 3
  done
  return 1
}

ssh_to() {
  sshpass -p "$SSH_PASS" ssh "${ssh_opts[@]}" "${SSH_USER}@${IP}" "$@"
}

# Do NOT use scp. OpenSSH 9+/10 scp speaks SFTP; sshpass + PubkeyAuthentication=no
# are honored by `ssh` but often ignored by `scp`, which then tries publickey
# first and dies: "Permission denied (publickey,password,keyboard-interactive)".
# 0.40.108's smoke passed this hop; 0.40.109 died on it with the same script.
# Stream through the already-working ssh_to instead.
put_guest() {
  local src="$1"
  local dest_dir="$2"
  local base attempt
  base="$(basename "$src")"
  for attempt in 1 2 3 4 5; do
    if sshpass -p "$SSH_PASS" ssh "${ssh_opts[@]}" "${SSH_USER}@${IP}" \
      "mkdir -p ${dest_dir} && cat > ${dest_dir}/${base}" <"$src"; then
      return 0
    fi
    echo "  guest upload attempt ${attempt} failed; retrying" >&2
    sleep 3
  done
  return 1
}
get_guest() {
  local remote_path="$1"
  local dest="$2"
  local attempt
  for attempt in 1 2 3 4 5; do
    if sshpass -p "$SSH_PASS" ssh "${ssh_opts[@]}" "${SSH_USER}@${IP}" \
      "cat ${remote_path}" >"$dest"; then
      return 0
    fi
    echo "  guest download attempt ${attempt} failed; retrying" >&2
    sleep 3
  done
  return 1
}

cleanup() {
  local rc=$?
  # A TERM or Ctrl-C now must not cut the VM's stop and delete short
  # (release.sh stops a background smoke with TERM).
  trap '' TERM INT
  if [ -n "${IP:-}" ]; then
    ssh_to 'pkill -x k2-daemon 2>/dev/null; pkill -x k2so-daemon 2>/dev/null; true' 2>/dev/null || true
  fi
  if [ "${K2_VM_KEEP:-}" = "1" ] && [ "$rc" -ne 0 ]; then
    echo "K2_VM_KEEP=1 — leaving VM '$VM_NAME' for debug (tart stop/delete when done)." >&2
    return
  fi
  tart stop "$VM_NAME" 2>/dev/null || true
  sleep 1
  tart delete "$VM_NAME" 2>/dev/null || true
}
trap cleanup EXIT
# TERM / Ctrl-C end the script through cleanup (EXIT), never around it.
trap 'exit 143' TERM
trap 'exit 130' INT

echo ""
echo "═══════════════════════════════════════════════════"
echo "  Clean-VM new-user pairing smoke"
echo "  label=$LABEL"
echo "  dmg=$DMG_PATH"
echo "═══════════════════════════════════════════════════"

# Resolve base image
BASE=""
if [ -n "$BASE_PREFERRED" ]; then
  BASE="$BASE_PREFERRED"
elif tart list 2>/dev/null | awk '{print $2}' | grep -qx "$LOCAL_BASE"; then
  BASE="$LOCAL_BASE"
elif tart list 2>/dev/null | awk '{print $2}' | grep -qx "k2-gk-test"; then
  BASE="k2-gk-test"
else
  BASE="$OCI_DEFAULT"
fi
echo "  base=$BASE"

echo "  cloning ephemeral VM $VM_NAME ..."
# Stop base if it is a local name (not an OCI ref)
case "$BASE" in
  ghcr.io/*|*/*:*) ;; # OCI
  *) tart stop "$BASE" 2>/dev/null || true ;;
esac

need_disk "$(clone_need_gb "$BASE")" "cloning $BASE"
if ! tart clone "$BASE" "$VM_NAME" 2>/tmp/tart-clone-err.txt; then
  echo "  clone from $BASE failed — ensuring durable base $LOCAL_BASE from $OCI_DEFAULT ..."
  cat /tmp/tart-clone-err.txt >&2 || true
  tart stop "$LOCAL_BASE" 2>/dev/null || true
  if ! tart list 2>/dev/null | awk '{print $2}' | grep -qx "$LOCAL_BASE"; then
    need_disk "$PULL_FREE_GB" "pulling $OCI_DEFAULT"
    tart clone "$OCI_DEFAULT" "$LOCAL_BASE"
  fi
  BASE="$LOCAL_BASE"
  need_disk "$CLONE_FREE_GB" "cloning $BASE"
  tart clone "$BASE" "$VM_NAME"
fi

# Prefer a durable local base for the next run (faster than OCI pull)
if ! tart list 2>/dev/null | awk '{print $2}' | grep -qx "$LOCAL_BASE"; then
  if tart list 2>/dev/null | awk '{print $2}' | grep -qx "$VM_NAME"; then
    # Optional: skipped (never forced) when the disk is short.
    if [ "$(free_gb)" -ge "$CLONE_FREE_GB" ] 2>/dev/null; then
      echo "  seeding durable base $LOCAL_BASE ..."
      tart clone "$VM_NAME" "$LOCAL_BASE" 2>/dev/null || true
    else
      echo "  not seeding $LOCAL_BASE: under ${CLONE_FREE_GB} GB free"
    fi
  fi
fi

echo "  starting $VM_NAME (no graphics) ..."
nohup tart run "$VM_NAME" --no-graphics >/tmp/tart-run-${VM_NAME}.log 2>&1 &
sleep 10

IP=""
for _ in $(seq 1 60); do
  IP=$(tart ip "$VM_NAME" 2>/dev/null || true)
  if [ -n "$IP" ]; then break; fi
  sleep 3
done
if [ -z "$IP" ]; then
  echo "FATAL: no IP for VM $VM_NAME (see /tmp/tart-run-${VM_NAME}.log)" >&2
  exit 1
fi
echo "  IP=$IP"

# Wait for *stable* guest SSH. Cirrus/tart guests often accept one login
# while still settling; a single success followed by an immediate recheck
# was flaking release Step 7.5 (log: "SSH ready" then FATAL on next hop).
# Require 3 consecutive OK probes before proceeding — no single-shot
# recheck that can fail under set -o pipefail.
SSH_OK_STREAK=0
SSH_ERR_LOG="/tmp/k2-vm-ssh-err-$$.txt"
: >"$SSH_ERR_LOG"
for _ in $(seq 1 60); do
  if out=$(ssh_to 'echo SSH_OK' 2>>"$SSH_ERR_LOG") && printf '%s' "$out" | grep -q SSH_OK; then
    SSH_OK_STREAK=$((SSH_OK_STREAK + 1))
    if [ "$SSH_OK_STREAK" -ge 3 ]; then
      echo "  SSH ready (stable ×${SSH_OK_STREAK})"
      break
    fi
  else
    SSH_OK_STREAK=0
  fi
  sleep 3
done
if [ "$SSH_OK_STREAK" -lt 3 ]; then
  echo "FATAL: SSH to guest failed (user=$SSH_USER @ ${IP}). Cirrus images use admin/admin." >&2
  echo "       Last ssh/sshpass errors (if any):" >&2
  tail -20 "$SSH_ERR_LOG" >&2 || true
  exit 1
fi
rm -f "$SSH_ERR_LOG"

# Clean slate on guest
CLEAN_HOMES='~/.k2 ~/.k2so'
[ "$VM_HOME" = .k2 ] || [ "$VM_HOME" = .k2so ] || CLEAN_HOMES="$CLEAN_HOMES ~/$VM_HOME"
ssh_retry "rm -rf ~/k2-gk-testdata $CLEAN_HOMES 2>/dev/null; mkdir -p ~/k2-gk-testdata; true"
GUEST_APP="'/Applications/$K2RN_APP'"
ssh_retry "test ! -e $GUEST_APP || (sudo -n rm -rf $GUEST_APP 2>/dev/null; rm -rf $GUEST_APP 2>/dev/null); true"

echo "  copying DMG + guest script (via ssh, not scp) ..."
put_guest "$GUEST_SCRIPT" '$HOME/k2-gk-testdata'
put_guest "$DMG_PATH" '$HOME/k2-gk-testdata'

echo "  running guest pairing assertions ..."
set +e
ssh_retry "chmod +x ~/k2-gk-testdata/vm-newuser-pair-guest.sh; \
  export $GUEST_ENV K2_TEST_DIR=\$HOME/k2-gk-testdata; \
  bash ~/k2-gk-testdata/vm-newuser-pair-guest.sh; echo GUEST_EXIT=\$?" \
  2>&1 | tee "$HOST_REPORT"
GUEST_RC=0
if grep -q 'GUEST_EXIT=0' "$HOST_REPORT"; then
  GUEST_RC=0
elif grep -q 'VERDICT_.*=PASS' "$HOST_REPORT"; then
  GUEST_RC=0
else
  GUEST_RC=1
fi
set -e

# Pull guest report if present
get_guest "\$HOME/k2-newuser-${LABEL}.txt" "/tmp/k2-newuser-guest-${LABEL}.txt" 2>/dev/null || true

if [ "$GUEST_RC" -ne 0 ]; then
  echo "" >&2
  echo "FATAL: clean-VM new-user pairing smoke FAILED for $LABEL" >&2
  echo "       This is the 0.40.33/34 class of regression (fresh install cannot pair)." >&2
  echo "       Host log: $HOST_REPORT" >&2
  if [ -f "/tmp/k2-newuser-guest-${LABEL}.txt" ]; then
    echo "       Guest log: /tmp/k2-newuser-guest-${LABEL}.txt" >&2
    grep -E 'ASSERT_|VERDICT_' "/tmp/k2-newuser-guest-${LABEL}.txt" >&2 || true
  fi
  exit 1
fi

echo "  ✓ clean-VM new-user pairing smoke PASSED for $LABEL"
exit 0
