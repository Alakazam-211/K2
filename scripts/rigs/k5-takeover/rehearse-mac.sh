#!/usr/bin/env bash
# K5 takeover rehearsal on the release Mac (handover PRD v2 §21), first
# pass: a dry run that reads and changes nothing.
#
#   scripts/rigs/k5-takeover/rehearse-mac.sh --dry-run [/Applications/K5.app]
#
# What it does (read only):
#   1. the facts a takeover acts on: K2.app's version, ~/.k2 (a real folder?),
#      ~/.k5 (must not be there, or be an empty leftover), K2's LaunchAgents,
#      the k2/k5 links, K5's journal folder, open files under ~/.k2 held by
#      K5's processes (D3: none may be open when K5's daemon starts);
#   2. the engine's own preflight with nothing written
#      (crates/k2-client/examples/takeover_dry_run.rs, built with brand k5):
#      the plan for this account, the multi-user guard, the steps.
#
# Nothing here writes, moves, stops or starts anything, and it never reads
# a keychain item or ~/.k2's secrets. The live run (Touch ID, the signed
# K5 RC with its receiver, kill-at-each-step on the VM rig) needs the owner
# present and a window on the release Mac: PRD §21's list, not this script.
#
# The engine binary: $TAKEOVER_DRY_RUN_BIN, or built here with cargo (on the
# release Mac only; never on the M5).
set -euo pipefail

mode="${1:-}"
app="${2:-/Applications/K5.app}"
if [ "$mode" != "--dry-run" ]; then
  echo "usage: $0 --dry-run [/Applications/K5.app]" >&2
  echo "Only the dry run is scripted; the live run follows the PRD's section 21 with the owner present." >&2
  exit 2
fi
if [ "$(uname -s)" != "Darwin" ]; then
  echo "This rehearsal is for the release Mac." >&2
  exit 2
fi

# The home from the user record, as the engine finds it (never $HOME).
home="$(dscl . -read "/Users/$(id -un)" NFSHomeDirectory | awk '{print $2}')"
echo "== account $(id -un) (uid $(id -u)), home from the user record: $home"
[ "$home" = "${HOME:-}" ] || echo "   note: \$HOME is ${HOME:-unset}; the engine ignores it"

kind() {
  if [ -L "$1" ]; then echo "link -> $(readlink "$1")"
  elif [ -d "$1" ]; then echo "folder"
  elif [ -e "$1" ]; then echo "file"
  else echo "missing"; fi
}

echo "== K2"
k2_app=/Applications/K2.app
if [ -d "$k2_app" ]; then
  echo "   K2.app $(defaults read "$k2_app/Contents/Info.plist" CFBundleShortVersionString 2>/dev/null || echo '?')"
else
  echo "   K2.app: not in /Applications"
fi
echo "   ~/.k2: $(kind "$home/.k2")"
echo "   ~/.k5: $(kind "$home/.k5")"
echo "   pending flag: $(kind "$home/.k2/takeover-pending.json")"
for label in dev.k2.daemon dev.k2.menubar dev.k2.heartbeat dev.k2.deskd dev.k2.claude-auth; do
  plist="$home/Library/LaunchAgents/$label.plist"
  loaded=no
  launchctl print "gui/$(id -u)/$label" >/dev/null 2>&1 && loaded=yes
  echo "   $label: plist $(kind "$plist"), loaded $loaded"
done
for link in "$home/.local/bin/k2" "$home/.local/bin/k5" "$home/.local/bin/k2so" /usr/local/bin/k2 /usr/local/bin/k5; do
  echo "   $link: $(kind "$link")"
done

echo "== K5"
if [ -d "$app" ]; then
  echo "   $app $(defaults read "$app/Contents/Info.plist" CFBundleShortVersionString 2>/dev/null || echo '?')"
  codesign -dv "$app" 2>&1 | grep -E '^(Identifier|TeamIdentifier|Runtime Version)=' | sed 's/^/   /' || true
else
  echo "   $app: not there (the dry run still checks K2's side)"
fi
jdir="$home/Library/Application Support/dev.k5.app"
echo "   journal folder: $(kind "$jdir")$( [ -d "$jdir" ] && stat -f ' mode %Lp owner %Su' "$jdir")"
echo "   progress record: $(kind "$jdir/takeover-progress.json")"
echo "   handoff file: $(kind "$jdir/k2-handoff.json")"

echo "== D3: files under ~/.k2 open in K5's processes (must be none when K5's daemon starts)"
k5_pids="$(pgrep -f "$app/Contents/MacOS/" 2>/dev/null || true)"
if [ -n "$k5_pids" ]; then
  for pid in $k5_pids; do
    lsof -p "$pid" -Fn 2>/dev/null | sed -n 's/^n//p' | grep -E "^$home/\.k[25](/|$)" | sed "s/^/   pid $pid: /" || true
  done
else
  echo "   K5 isn't running"
fi

echo "== the engine's preflight (nothing written)"
bin="${TAKEOVER_DRY_RUN_BIN:-}"
if [ -z "$bin" ]; then
  root="$(cd "$(dirname "$0")/../../.." && pwd)"
  echo "   building the dry-run binary with brand k5 (release Mac only)"
  (cd "$root" && K2_BRAND_DIR="$root/brand/k5" cargo build -q -p k2-client --example takeover_dry_run)
  bin="$root/target/debug/examples/takeover_dry_run"
fi
"$bin" --dry-run "$app"
