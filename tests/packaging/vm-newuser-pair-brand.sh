#!/usr/bin/env bash
# The clean-VM new-user pairing smoke (release Step 7.5) follows the brand.
#
# 1. The host (scripts/vm-newuser-pair-smoke.sh --guest-env, which stops
#    before any VM) gives the guest brand k5's names under K2_BRAND_DIR=
#    brand/k5 and brand k2's otherwise, and refuses a DMG or an exported
#    release brand that isn't the brand it read.
# 2. The guest (scripts/vm-newuser-pair-guest.sh) runs here against a fake
#    disk image, app and daemon: fake hdiutil, launchctl, pgrep, sudo, curl
#    and sleep on PATH; /Applications, /Volumes, /tmp and $HOME pointed into
#    a temp folder (the real ones, and this Mac's daemon, are never touched).
#    With the host's names, K5's fresh layout (~/.k5, ~/.k2 a link to it, no
#    ~/.k2so) passes under brand k5 and K2's (~/.k2, ~/.k2so a link) under
#    brand k2; the wrong layout, app, volume or bundle id fails.
#
# No VM, tart, ssh or cargo. Needs bun (brand-values), macOS (PlistBuddy,
# ditto). bash 3.2-safe: the guest runs under /bin/bash.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
HOST="$ROOT/scripts/vm-newuser-pair-smoke.sh"
GUEST="$ROOT/scripts/vm-newuser-pair-guest.sh"
pass=0
fail=0
ok() { pass=$((pass + 1)); }
bad() { echo "vm-newuser-pair-brand: FAILED: $*" >&2; fail=$((fail + 1)); }

[ "$(uname -s)" = Darwin ] || { echo "vm-newuser-pair-brand: FAILED: macOS only (PlistBuddy, ditto)" >&2; exit 1; }
[ -x /usr/libexec/PlistBuddy ] || { echo "vm-newuser-pair-brand: FAILED: no /usr/libexec/PlistBuddy" >&2; exit 1; }

/bin/bash -n "$HOST" || bad "bash -n $HOST"
/bin/bash -n "$GUEST" || bad "bash -n $GUEST"

# --- 0. tart never prunes, and every clone checks the disk first (12-09:
# a clone under low disk let tart's auto-prune delete the base VM) ---
# The tart commands the host runs (not comments, echoes or the PATH check).
tart_lines="$(grep -nE '(^|[^[:alnum:]_-])tart (clone|run|stop|delete|list|ip|set|pull)' "$HOST" | grep -vE '^[0-9]+:[[:space:]]*#|echo ' || true)"
first_tart="$(printf '%s\n' "$tart_lines" | head -1 | cut -d: -f1)"
prune_line="$(grep -n '^export TART_NO_AUTO_PRUNE=1$' "$HOST" | head -1 | cut -d: -f1)"
if [ -n "$prune_line" ] && [ -n "$first_tart" ] && [ "$prune_line" -lt "$first_tart" ]; then ok; else
  bad "TART_NO_AUTO_PRUNE=1 is not exported before the first tart command (export line '${prune_line:-none}', first tart line '${first_tart:-none}')"
fi
clones="$(printf '%s\n' "$tart_lines" | grep -E 'tart clone' || true)"
[ "$(printf '%s\n' "$clones" | grep -c .)" -ge 4 ] && ok || bad "expected the host's 4 tart clones, found: $clones"
while IFS= read -r c; do
  [ -n "$c" ] || continue
  n="${c%%:*}"
  # A forced clone has need_disk within the 2 lines above; the optional seed
  # clone is under its own free_gb test.
  if sed -n "$((n > 3 ? n - 3 : 1)),$((n - 1))p" "$HOST" | grep -qE 'need_disk |free_gb\)" -ge'; then ok; else
    bad "tart clone at line $n has no disk check just before it: ${c#*:}"
  fi
done <<EOF
$clones
EOF
# need_disk itself, lifted from the host and run with a stand-in free_gb.
disk_fns="$(awk '/^CLONE_FREE_GB=/{on=1} on{print} on && /^clone_need_gb\(\)/{fn=1} fn && /^}/{exit}' "$HOST")"
[ -n "$disk_fns" ] || bad "no disk-check functions in $HOST"
disk_try() { # <free GB> <need GB>: need_disk's exit code and output
  /bin/bash -c "$disk_fns"'
FREE="$1"
free_gb() { echo "$FREE"; }
need_disk "$2" "cloning base"' _ "$1" "$2" 2>&1
}
out="$(disk_try 9 10)" && bad "need_disk passed with 9 GB free of 10: $out" || ok
case "$out" in *"only 9 GB free on this Mac; cloning base needs at least 10 GB"*) ok ;; *) bad "need_disk's refusal: $out" ;; esac
out="$(disk_try 10 10)" && ok || bad "need_disk refused 10 GB free of 10: $out"
out="$(disk_try '' 10)" && bad "need_disk passed with no df answer: $out" || ok
out="$(/bin/bash -c "$disk_fns"'
clone_need_gb ghcr.io/cirruslabs/macos-sequoia-base:latest; clone_need_gb k2-newuser-base' 2>&1)"
[ "$out" = "50
10" ] && ok || bad "clone_need_gb (OCI pull, local clone): $out"

T="$(mktemp -d "${TMPDIR:-/tmp}/vm-pair-brand.XXXXXX")"
trap 'rm -rf "$T"' EXIT
touch "$T/K2_0.47.0_aarch64.dmg" "$T/K5_0.47.0_aarch64.dmg"

# --- 1. the host's names ---
host_env() { # <brand dir or ""> <dmg> [label]
  local dir="$1"; shift
  if [ -n "$dir" ]; then
    env -u K2RN_BRAND_ID K2_BRAND_DIR="$dir" /bin/bash "$HOST" --guest-env "$@"
  else
    env -u K2RN_BRAND_ID -u K2_BRAND_DIR /bin/bash "$HOST" --guest-env "$@"
  fi
}
K2_ENV="$(host_env "" "$T/K2_0.47.0_aarch64.dmg")"
K5_ENV="$(host_env brand/k5 "$T/K5_0.47.0_aarch64.dmg" 0.47.0)"
want_k2="K2_LABEL='0.47.0' K2_DMG_NAME='K2_0.47.0_aarch64.dmg' K2_VM_BRAND='k2' K2_VM_VOLUME='K2' K2_VM_APP='K2.app' K2_VM_DAEMON_APP='K2 Daemon.app' K2_VM_BUNDLE_ID='dev.k2.app' K2_VM_LAUNCHD_DAEMON='dev.k2.daemon' K2_VM_CLI='k2' K2_VM_HOME='.k2' K2_VM_HOME_LINK='.k2so' K2_VM_HOME_ABSENT='' K2_VM_K2SO_LEGACY='1'"
want_k5="K2_LABEL='0.47.0' K2_DMG_NAME='K5_0.47.0_aarch64.dmg' K2_VM_BRAND='k5' K2_VM_VOLUME='K5' K2_VM_APP='K5.app' K2_VM_DAEMON_APP='K5 Daemon.app' K2_VM_BUNDLE_ID='dev.k5.app' K2_VM_LAUNCHD_DAEMON='dev.k5.daemon' K2_VM_CLI='k5' K2_VM_HOME='.k5' K2_VM_HOME_LINK='.k2' K2_VM_HOME_ABSENT='.k2so' K2_VM_K2SO_LEGACY='0'"
[ "$K2_ENV" = "$want_k2" ] && ok || bad "brand k2's guest env: $K2_ENV"
[ "$K5_ENV" = "$want_k5" ] && ok || bad "brand k5's guest env: $K5_ENV"
# K2_BRAND_DIR as an absolute path: the same names.
K5_ABS_ENV="$(host_env "$ROOT/brand/k5" "$T/K5_0.47.0_aarch64.dmg" 0.47.0)"
[ "$K5_ABS_ENV" = "$want_k5" ] && ok || bad "brand k5 (absolute K2_BRAND_DIR) guest env: $K5_ABS_ENV"
# The label from the DMG's name, under either brand's stem.
case "$(host_env brand/k5 "$T/K5_0.47.0_aarch64.dmg")" in
  "K2_LABEL='0.47.0' "*) ok ;; *) bad "brand k5's label from K5_0.47.0_aarch64.dmg" ;;
esac
# A DMG of the other brand, or a release brand the smoke didn't read: refused.
if host_env brand/k5 "$T/K2_0.47.0_aarch64.dmg" 0.47.0 >/dev/null 2>&1; then bad "brand k5 took K2's DMG"; else ok; fi
if host_env "" "$T/K5_0.47.0_aarch64.dmg" 0.47.0 >/dev/null 2>&1; then bad "brand k2 took K5's DMG"; else ok; fi
if env -u K2_BRAND_DIR K2RN_BRAND_ID=k5 /bin/bash "$HOST" --guest-env "$T/K2_0.47.0_aarch64.dmg" >/dev/null 2>&1; then
  bad "release brand k5 with K2_BRAND_DIR unset: the smoke went on as brand k2"
else ok; fi

# --- 2. the guest, on fakes ---
FAKE="$T/fake"
mkdir -p "$FAKE"
cat >"$FAKE/hdiutil" <<'EOF'
#!/bin/bash
case "$1" in
  attach)
    vol="$FAKE_VOLUMES/$FAKE_VOL"
    mkdir -p "$vol" && cp -R "$FAKE_APP_SRC" "$vol/" || exit 1
    printf '/dev/disk9s1\tApple_HFS\t%s\n' "$vol" ;;
  detach)
    case "$2" in "$FAKE_VOLUMES"/*) rm -rf "$2" ;; esac ;;
esac
exit 0
EOF
cat >"$FAKE/launchctl" <<'EOF'
#!/bin/bash
echo "$*" >>"$FAKE_LOG/launchctl.log"
exit 0
EOF
printf '#!/bin/bash\nexit 1\n' >"$FAKE/pgrep"
printf '#!/bin/bash\nexit 1\n' >"$FAKE/pkill"
printf '#!/bin/bash\nexit 1\n' >"$FAKE/sudo"
printf '#!/bin/bash\nexec /bin/sleep 0.05\n' >"$FAKE/sleep"
cat >"$FAKE/curl" <<'EOF'
#!/bin/bash
out=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out="$2"; shift ;; esac
  shift
done
[ -n "$out" ] && printf '{"phase":"ready"}' >"$out"
printf '200'
EOF
chmod +x "$FAKE"/*

# make_app <dir> <app> <daemon app> <bundle id>: a fake app whose daemon
# makes the home layout $FAKE_LAYOUT names, writes daemon.port, and stays up.
make_app() {
  local app="$1/$2"
  mkdir -p "$app/Contents/Helpers/$3/Contents/MacOS"
  cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$4</string>
<key>CFBundleShortVersionString</key><string>0.47.0</string>
</dict></plist>
EOF
  cat >"$app/Contents/Helpers/$3/Contents/MacOS/k2-daemon" <<'EOF'
#!/bin/bash
case "$FAKE_LAYOUT" in
  k2) mkdir -p "$HOME/.k2"; ln -s "$HOME/.k2" "$HOME/.k2so"; d="$HOME/.k2" ;;
  k5) mkdir -p "$HOME/.k5"; ln -s "$HOME/.k5" "$HOME/.k2"; d="$HOME/.k5" ;;
  k5-and-k2so) mkdir -p "$HOME/.k5"; ln -s "$HOME/.k5" "$HOME/.k2"; ln -s "$HOME/.k5" "$HOME/.k2so"; d="$HOME/.k5" ;;
  k5-real-k2) mkdir -p "$HOME/.k5" "$HOME/.k2"; d="$HOME/.k5" ;;
  exits) exit 77 ;;
esac
echo 45123 >"$d/daemon.port"
exec /bin/sleep 30
EOF
  chmod +x "$app/Contents/Helpers/$3/Contents/MacOS/k2-daemon"
}
make_app "$T/src-k2" K2.app "K2 Daemon.app" dev.k2.app
make_app "$T/src-k5" K5.app "K5 Daemon.app" dev.k5.app
make_app "$T/src-k5-k2id" K5.app "K5 Daemon.app" dev.k2.app

RUN=0
# run_guest <guest env or ""> <volume> <app src> <layout> <dmg>: the guest's
# verdict line in $GOT; its report and the launchctl log stay in $LAST.
run_guest() {
  RUN=$((RUN + 1))
  LAST="$T/run$RUN"
  mkdir -p "$LAST/home/k2-gk-testdata" "$LAST/Applications" "$LAST/Volumes" "$LAST/tmp"
  touch "$LAST/home/k2-gk-testdata/$5"
  (
    unset K2_BRAND_DIR K2RN_BRAND_ID
    if [ -n "$1" ]; then eval "export $1"; else export K2_LABEL=0.47.0 K2_DMG_NAME="$5"; fi
    export HOME="$LAST/home" PATH="$FAKE:$PATH" \
      K2_VM_APPS_DIR="$LAST/Applications" K2_VM_VOLUMES_DIR="$LAST/Volumes" K2_VM_TMP="$LAST/tmp" \
      FAKE_VOLUMES="$LAST/Volumes" FAKE_VOL="$2" FAKE_APP_SRC="$3" FAKE_LAYOUT="$4" FAKE_LOG="$LAST"
    rc=0
    /bin/bash "$GUEST" >"$LAST/out.txt" 2>&1 || rc=$?
    echo "rc=$rc" >>"$LAST/out.txt"
  )
  GOT="$(grep -o 'VERDICT_[^ ]*' "$LAST/out.txt" | tail -1)"
}
expect() { # <want verdict> <what> <run_guest args...>
  local want="$1" what="$2"
  shift 2
  run_guest "$@"
  if [ "$GOT" = "VERDICT_0.47.0=$want" ]; then ok; else
    bad "$what: got '$GOT', want $want"
    sed 's/^/    /' "$LAST/out.txt" >&2
  fi
}

# Brand k5, as the host passes it: K5's fresh install pairs.
expect PASS "brand k5, K5's layout" "$K5_ENV" K5 "$T/src-k5/K5.app" k5 K5_0.47.0_aarch64.dmg
grep -q "ASSERT_OK: ~/.k5 exists" "$LAST/out.txt" && ok || bad "brand k5: no ~/.k5 assertion"
grep -q "ASSERT_OK: ~/.k2 is symlink -> $LAST/home/.k5" "$LAST/out.txt" && ok || bad "brand k5: no ~/.k2 link assertion"
grep -q "ASSERT_OK: no ~/.k2so" "$LAST/out.txt" && ok || bad "brand k5: no ~/.k2so-absent assertion"
grep -q "ASSERT_OK: app can read $LAST/home/.k2/daemon.port -> 45123" "$LAST/out.txt" && ok || bad "brand k5: port not read through ~/.k2"
grep -q "installed=$LAST/Applications/K5.app" "$LAST/out.txt" && ok || bad "brand k5: not installed as K5.app"
grep -q "daemon_bin=$LAST/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon" "$LAST/out.txt" && ok || bad "brand k5: daemon not from K5 Daemon.app"
[ "$(cat "$LAST/launchctl.log")" = "bootout gui/$(id -u)/dev.k5.daemon" ] && ok || bad "brand k5 launchctl: $(cat "$LAST/launchctl.log")"

# Brand k5's failures: K2's layout, a ~/.k2so, a real ~/.k2, K2's app or
# bundle id, a daemon that stops (F4's exit 77).
expect FAIL_PAIRING "brand k5, K2's layout" "$K5_ENV" K5 "$T/src-k5/K5.app" k2 K5_0.47.0_aarch64.dmg
expect FAIL_PAIRING "brand k5, a ~/.k2so made" "$K5_ENV" K5 "$T/src-k5/K5.app" k5-and-k2so K5_0.47.0_aarch64.dmg
expect FAIL_PAIRING "brand k5, a real ~/.k2" "$K5_ENV" K5 "$T/src-k5/K5.app" k5-real-k2 K5_0.47.0_aarch64.dmg
expect FAIL_PAIRING "brand k5, the daemon exits" "$K5_ENV" K5 "$T/src-k5/K5.app" exits K5_0.47.0_aarch64.dmg
expect FAIL_MOUNT "brand k5, K2's app in the image" "$K5_ENV" K5 "$T/src-k2/K2.app" k5 K5_0.47.0_aarch64.dmg
expect FAIL_BUNDLE_ID "brand k5, K2's bundle id" "$K5_ENV" K5 "$T/src-k5-k2id/K5.app" k5 K5_0.47.0_aarch64.dmg
# The volume under another name ("K5 1"): found from hdiutil's mount point.
expect PASS "brand k5, volume 'K5 1'" "$K5_ENV" "K5 1" "$T/src-k5/K5.app" k5 K5_0.47.0_aarch64.dmg

# Brand k2, as the host passes it and with no names at all (the defaults).
expect PASS "brand k2, K2's layout" "$K2_ENV" K2 "$T/src-k2/K2.app" k2 K2_0.47.0_aarch64.dmg
grep -q "ASSERT_OK: ~/.k2so is symlink -> $LAST/home/.k2" "$LAST/out.txt" && ok || bad "brand k2: no ~/.k2so link assertion"
grep -q "ASSERT_OK: app can read $LAST/home/.k2so/daemon.port -> 45123" "$LAST/out.txt" && ok || bad "brand k2: port not read through ~/.k2so"
grep -q "brand=" "$LAST/out.txt" && bad "brand k2's report gained the brand line" || ok
[ "$(cat "$LAST/launchctl.log")" = "bootout gui/$(id -u)/dev.k2.daemon
bootout gui/$(id -u)/com.k2so.daemon" ] && ok || bad "brand k2 launchctl: $(cat "$LAST/launchctl.log")"
expect PASS "no names (brand k2's defaults)" "" K2 "$T/src-k2/K2.app" k2 K2_0.47.0_aarch64.dmg
expect FAIL_PAIRING "brand k2, K5's layout" "$K2_ENV" K2 "$T/src-k2/K2.app" k5 K2_0.47.0_aarch64.dmg
expect FAIL_MOUNT "brand k2, K5's app in the image" "$K2_ENV" K5 "$T/src-k5/K5.app" k2 K2_0.47.0_aarch64.dmg

# A home name that is a path is refused before anything is removed.
expect FAIL_ARGS "a home name with a slash" "$K5_ENV K2_VM_HOME='../x'" K5 "$T/src-k5/K5.app" k5 K5_0.47.0_aarch64.dmg
expect FAIL_ARGS "an app name that is no .app" "$K5_ENV K2_VM_APP='K5'" K5 "$T/src-k5/K5.app" k5 K5_0.47.0_aarch64.dmg

echo "vm-newuser-pair-brand: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
