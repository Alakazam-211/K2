#!/bin/bash
# Guest-side new-user install + daemon pairing smoke.
#
# Catches the 0.40.33/0.40.34 class of bug: fresh install creates ~/.k2 but
# omits the ~/.k2so → ~/.k2 compat symlink, so the thin client (hardcoded
# ~/.k2so/daemon.port) never pairs with the daemon.
#
# The names follow the brand the DMG was built for (the host,
# scripts/vm-newuser-pair-smoke.sh, reads them from the brand file and
# passes them in). Unset, every name is brand k2's, as this script always
# spelled them. A fresh install's layout:
#   - brand k2: ~/.k2 a real folder, ~/.k2so a link to it (the client's
#     pairing path);
#   - brand k5 (K5's home move, k2_client::home_move fresh_init): ~/.k5 a
#     real folder, ~/.k2 a link to it (what K5's k2_home() resolves), and
#     no ~/.k2so (only the brand that owns the K2SO-era names makes one).
#
# Invoked by scripts/vm-newuser-pair-smoke.sh over SSH. Env:
#   K2_LABEL     — version label for reports (e.g. 0.40.54)
#   K2_DMG_NAME  — basename of the DMG under ~/k2-gk-testdata/
#   K2_VM_BRAND           brand id, for the report (k2)
#   K2_VM_VOLUME          the DMG's volume name, the product (K2)
#   K2_VM_APP             the app folder (K2.app)
#   K2_VM_DAEMON_APP      the daemon's helper app (K2 Daemon.app)
#   K2_VM_BUNDLE_ID       the app's CFBundleIdentifier (dev.k2.app)
#   K2_VM_LAUNCHD_DAEMON  the daemon's launchd label (dev.k2.daemon)
#   K2_VM_CLI             the command's name, for the report (k2)
#   K2_VM_HOME            the home folder a fresh install makes (.k2)
#   K2_VM_HOME_LINK       the link to it a fresh install makes, the
#                         client's pairing path (.k2so; "" for none)
#   K2_VM_HOME_ABSENT     a name a fresh install must NOT make ("" for none)
#   K2_VM_K2SO_LEGACY     1: the K2SO-era names too (k2so-daemon, the
#                         com.k2so.daemon label); 0 for any other brand
#   K2_VM_APPS_DIR, K2_VM_VOLUMES_DIR, K2_VM_TMP — /Applications, /Volumes,
#                         /tmp; only tests/packaging/vm-newuser-pair-brand.sh
#                         points them elsewhere.
#
# Exit 0 = PASS, non-zero = FAIL (pairing or install).

set +e
LABEL="${K2_LABEL:?K2_LABEL required}"
DMG_NAME="${K2_DMG_NAME:?K2_DMG_NAME required}"
DIR="${K2_TEST_DIR:-$HOME/k2-gk-testdata}"
DMG="$DIR/$DMG_NAME"
REPORT="$HOME/k2-newuser-${LABEL}.txt"
: > "$REPORT"
log() { echo "$@" | tee -a "$REPORT"; }

BRAND="${K2_VM_BRAND:-k2}"
VOL="${K2_VM_VOLUME:-K2}"
APP="${K2_VM_APP:-K2.app}"
DAEMON_APP="${K2_VM_DAEMON_APP:-K2 Daemon.app}"
BUNDLE_ID="${K2_VM_BUNDLE_ID:-dev.k2.app}"
LAUNCHD_DAEMON="${K2_VM_LAUNCHD_DAEMON:-dev.k2.daemon}"
CLI="${K2_VM_CLI:-k2}"
HOME_NAME="${K2_VM_HOME:-.k2}"
LINK_NAME="${K2_VM_HOME_LINK-.k2so}"
ABSENT_NAME="${K2_VM_HOME_ABSENT-}"
LEGACY="${K2_VM_K2SO_LEGACY:-1}"
APPS="${K2_VM_APPS_DIR:-/Applications}"
VOLUMES="${K2_VM_VOLUMES_DIR:-/Volumes}"
TMPD="${K2_VM_TMP:-/tmp}"

# Every name here is joined to $HOME or a folder and some are rm -rf'd: a
# home name is ".<letters>", an app "<name>.app", never a path.
bad_names=""
for n in "$HOME_NAME" "$LINK_NAME" "$ABSENT_NAME"; do
  [ -n "$n" ] || continue
  case "$n" in
    .|..|*/*|[!.]*|.*[!A-Za-z0-9._-]*) bad_names="$bad_names [$n]" ;;
  esac
done
[ -n "$HOME_NAME" ] || bad_names="$bad_names [home empty]"
for n in "$VOL" "$APP" "$DAEMON_APP"; do
  case "$n" in
    ""|.|..|*/*) bad_names="$bad_names [$n]" ;;
  esac
done
case "$APP" in *.app) ;; *) bad_names="$bad_names [$APP]" ;; esac
case "$DAEMON_APP" in *.app) ;; *) bad_names="$bad_names [$DAEMON_APP]" ;; esac
case "$LEGACY" in 0|1) ;; *) bad_names="$bad_names [legacy $LEGACY]" ;; esac
if [ -n "$bad_names" ]; then
  log "VERDICT_${LABEL}=FAIL_ARGS"
  log "bad names:$bad_names"
  exit 1
fi

log "=== NEW-USER PAIRING smoke: $LABEL ==="
log "utc: $(date -u)"
log "os: $(sw_vers -productVersion) $(uname -m)"
log "home=$HOME"
if [ "$BRAND" != k2 ]; then
  log "brand=$BRAND volume=$VOL app=$APP daemon_app=$DAEMON_APP bundle_id=$BUNDLE_ID launchd=$LAUNCHD_DAEMON cli=$CLI"
  log "brand_home=~/$HOME_NAME link=${LINK_NAME:+~/$LINK_NAME} absent=${ABSENT_NAME:+~/$ABSENT_NAME}"
fi

# --- preconditions: truly clean home state ---
# shellcheck disable=SC2009
pgrep -x k2-daemon >/dev/null 2>&1 && kill "$(pgrep -x k2-daemon)" 2>/dev/null
if [ "$LEGACY" = 1 ]; then
  pgrep -x k2so-daemon >/dev/null 2>&1 && kill "$(pgrep -x k2so-daemon)" 2>/dev/null
fi
launchctl bootout "gui/$(id -u)/$LAUNCHD_DAEMON" 2>/dev/null
if [ "$LEGACY" = 1 ]; then
  launchctl bootout "gui/$(id -u)/com.k2so.daemon" 2>/dev/null
fi
HOME_PATHS=("$HOME/$HOME_NAME")
[ -n "$LINK_NAME" ] && HOME_PATHS+=("$HOME/$LINK_NAME")
[ -n "$ABSENT_NAME" ] && HOME_PATHS+=("$HOME/$ABSENT_NAME")
rm -rf "${HOME_PATHS[@]}" 2>/dev/null
sleep 1

left=""
for p in "${HOME_PATHS[@]}"; do
  if [ -e "$p" ] || [ -L "$p" ]; then left=1; fi
done
if [ -n "$left" ]; then
  log "WARN: could not fully clear home state"
  ls -la "${HOME_PATHS[@]}" 2>&1 | tee -a "$REPORT"
fi
log "precheck: home state cleared (or best-effort)"

if [ -d "$APPS/$APP" ]; then
  if sudo -n true 2>/dev/null; then
    sudo rm -rf "$APPS/$APP"
  else
    rm -rf "$APPS/$APP" 2>/dev/null
  fi
fi

if [ ! -f "$DMG" ]; then
  log "VERDICT_${LABEL}=FAIL_MISSING_DMG"
  log "missing: $DMG"
  exit 1
fi
log "dmg_sha=$(shasum -a 256 "$DMG" | awk '{print $1}')"

# --- install from DMG ---
MNT="$VOLUMES/$VOL"
hdiutil detach "$MNT" -force >/dev/null 2>&1
hdiutil attach -nobrowse -readonly "$DMG" >"$TMPD/k2-pair-attach.txt" 2>&1
log "attach_rc=$?"
if [ ! -d "$MNT/$APP" ]; then
  # The volume took another name (a second "K5 1" beside a stale mount):
  # use the mount point hdiutil printed, when the app is there.
  got="$(awk -F'\t' '$NF ~ /^\// {m=$NF} END {print m}' "$TMPD/k2-pair-attach.txt" 2>/dev/null | sed 's/[[:space:]]*$//')"
  if [ -n "$got" ] && [ -d "$got/$APP" ]; then
    log "mount=$got (not $MNT)"
    MNT="$got"
  fi
fi
if [ ! -d "$MNT/$APP" ]; then
  log "VERDICT_${LABEL}=FAIL_MOUNT"
  log "missing: $MNT/$APP"
  cat "$TMPD/k2-pair-attach.txt" | tee -a "$REPORT"
  exit 1
fi
if ! ditto "$MNT/$APP" "$APPS/$APP" 2>"$TMPD/k2-pair-ditto.err"; then
  if sudo -n true 2>/dev/null; then
    sudo ditto "$MNT/$APP" "$APPS/$APP" 2>>"$TMPD/k2-pair-ditto.err"
  fi
fi
hdiutil detach "$MNT" -force >/dev/null 2>&1
if [ ! -d "$APPS/$APP" ]; then
  log "VERDICT_${LABEL}=FAIL_INSTALL"
  cat "$TMPD/k2-pair-ditto.err" 2>/dev/null | tee -a "$REPORT"
  exit 1
fi
log "installed=$APPS/$APP"
/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' \
  "$APPS/$APP/Contents/Info.plist" 2>/dev/null | tee -a "$REPORT"

# The app installed is the brand's (K5 is a new app beside K2, never K2's id).
GOT_ID="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' \
  "$APPS/$APP/Contents/Info.plist" 2>/dev/null)"
if [ "$GOT_ID" != "$BUNDLE_ID" ]; then
  log "VERDICT_${LABEL}=FAIL_BUNDLE_ID"
  log "bundle_id=$GOT_ID (want $BUNDLE_ID)"
  exit 1
fi

DAEMON=""
DAEMON_CANDIDATES=("$APPS/$APP/Contents/Helpers/$DAEMON_APP/Contents/MacOS/k2-daemon")
if [ "$LEGACY" = 1 ]; then
  # Before 0.43.2 the daemon sat beside the app's own binary; before 0.40.0
  # it was k2so-daemon. Brand k2's history only.
  DAEMON_CANDIDATES+=("$APPS/$APP/Contents/MacOS/k2-daemon" "$APPS/$APP/Contents/MacOS/k2so-daemon")
fi
for c in "${DAEMON_CANDIDATES[@]}"; do
  if [ -x "$c" ]; then DAEMON="$c"; break; fi
done
log "daemon_bin=$DAEMON"
if [ -z "$DAEMON" ]; then
  log "VERDICT_${LABEL}=FAIL_NO_DAEMON_BIN"
  exit 1
fi

# --- start bundled daemon (migrate_home runs at boot; no GUI app) ---
"$DAEMON" >"$TMPD/k2-daemon-stdout.log" 2>"$TMPD/k2-daemon-stderr.log" &
DPID=$!
log "daemon_pid=$DPID"
sleep 4

PORT_FILES=("$HOME/$HOME_NAME/daemon.port" "$HOME/$HOME_NAME/heartbeat.port")
[ -n "$LINK_NAME" ] && PORT_FILES+=("$HOME/$LINK_NAME/daemon.port" "$HOME/$LINK_NAME/heartbeat.port")
PORT_FILE=""
for _ in $(seq 1 20); do
  for f in "${PORT_FILES[@]}"; do
    if [ -f "$f" ] && [ -s "$f" ]; then
      PORT_FILE="$f"
      break 2
    fi
  done
  sleep 1
done
log "port_file_found=$PORT_FILE"
log "home_layout:"
ls -la "$HOME/$HOME_NAME" 2>&1 | head -25 | tee -a "$REPORT"
[ -n "$LINK_NAME" ] && ls -la "$HOME/$LINK_NAME" 2>&1 | head -10 | tee -a "$REPORT"

FAIL=0

if [ ! -d "$HOME/$HOME_NAME" ]; then
  log "ASSERT_FAIL: ~/$HOME_NAME missing after daemon start"
  FAIL=1
elif [ -L "$HOME/$HOME_NAME" ]; then
  log "ASSERT_FAIL: ~/$HOME_NAME is a link ($(ls -ld "$HOME/$HOME_NAME")), not the home's own folder"
  FAIL=1
else
  log "ASSERT_OK: ~/$HOME_NAME exists"
fi

# Compat symlink — missing on 0.40.33/34 fresh installs (brand k2); K5's
# old-name link ~/.k2 → ~/.k5 (brand k5).
if [ -n "$LINK_NAME" ]; then
  if [ -L "$HOME/$LINK_NAME" ]; then
    target=$(readlink "$HOME/$LINK_NAME")
    log "ASSERT_OK: ~/$LINK_NAME is symlink -> $target"
    if [ ! -d "$HOME/$LINK_NAME" ]; then
      log "ASSERT_FAIL: ~/$LINK_NAME symlink is broken"
      FAIL=1
    elif [ -d "$HOME/$HOME_NAME" ] && \
      [ "$(cd -P "$HOME/$LINK_NAME" 2>/dev/null && pwd -P)" != "$(cd -P "$HOME/$HOME_NAME" 2>/dev/null && pwd -P)" ]; then
      log "ASSERT_FAIL: ~/$LINK_NAME does not lead to ~/$HOME_NAME"
      FAIL=1
    fi
  else
    if [ -e "$HOME/$LINK_NAME" ]; then
      log "ASSERT_FAIL: ~/$LINK_NAME exists but is NOT a symlink ($(ls -ld "$HOME/$LINK_NAME"))"
    elif [ "$LEGACY" = 1 ]; then
      log "ASSERT_FAIL: ~/$LINK_NAME missing entirely (0.40.33/34 fresh-install regression class)"
    else
      log "ASSERT_FAIL: ~/$LINK_NAME missing entirely (a fresh install links it to ~/$HOME_NAME)"
    fi
    FAIL=1
  fi
fi

# A name this brand never makes (brand k5: ~/.k2so is K2's, K2SO-era).
if [ -n "$ABSENT_NAME" ]; then
  if [ -e "$HOME/$ABSENT_NAME" ] || [ -L "$HOME/$ABSENT_NAME" ]; then
    log "ASSERT_FAIL: ~/$ABSENT_NAME exists ($(ls -ld "$HOME/$ABSENT_NAME")); a fresh $BRAND install never makes it"
    FAIL=1
  else
    log "ASSERT_OK: no ~/$ABSENT_NAME"
  fi
fi

# Thin-client path: port via the link (brand k2: ~/.k2so, what the app
# historically resolved; brand k5: ~/.k2, what K5's k2_home() resolves on a
# fresh machine), else the home itself.
CLIENT_NAME="${LINK_NAME:-$HOME_NAME}"
APP_PORT=""
for f in "$HOME/$CLIENT_NAME/daemon.port" "$HOME/$CLIENT_NAME/heartbeat.port"; do
  if [ -f "$f" ] && [ -s "$f" ]; then
    APP_PORT=$(tr -d ' \n\r' < "$f")
    log "ASSERT_OK: app can read $f -> $APP_PORT"
    break
  fi
done
if [ -z "$APP_PORT" ]; then
  log "ASSERT_FAIL: no daemon/heartbeat port readable via ~/$CLIENT_NAME/* (client pairing path)"
  for f in "$HOME/$HOME_NAME/daemon.port" "$HOME/$HOME_NAME/heartbeat.port"; do
    if [ -f "$f" ]; then
      log "  note: exists under canonical $f = $(tr -d ' \n\r' < "$f")"
    fi
  done
  FAIL=1
fi

if [ -n "$APP_PORT" ]; then
  CODE=$(curl -sS -m 5 -o "$TMPD/k2-bs.json" -w "%{http_code}" \
    "http://127.0.0.1:${APP_PORT}/boot-status" 2>/dev/null)
  BODY=$(head -c 400 "$TMPD/k2-bs.json" 2>/dev/null)
  log "boot_status_http=$CODE body=$BODY"
  if [ "$CODE" = "200" ]; then
    log "ASSERT_OK: /boot-status HTTP 200 via app pairing port"
    if echo "$BODY" | grep -qiE '"phase"[[:space:]]*:[[:space:]]*"ready"|ready'; then
      log "ASSERT_OK: boot-status reports ready (or compatible)"
    fi
  else
    log "ASSERT_FAIL: /boot-status not healthy via app port (http=$CODE)"
    FAIL=1
  fi
fi

if kill -0 "$DPID" 2>/dev/null; then
  log "ASSERT_OK: daemon process still running"
else
  log "ASSERT_FAIL: daemon exited early"
  log "stderr: $(tail -40 "$TMPD/k2-daemon-stderr.log" 2>/dev/null)"
  log "stdout: $(tail -40 "$TMPD/k2-daemon-stdout.log" 2>/dev/null)"
  FAIL=1
fi

kill "$DPID" 2>/dev/null
sleep 1
kill -9 "$DPID" 2>/dev/null

if [ "$FAIL" -eq 0 ]; then
  log "VERDICT_${LABEL}=PASS"
  exit 0
fi
log "VERDICT_${LABEL}=FAIL_PAIRING"
exit 1
