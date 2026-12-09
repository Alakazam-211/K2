#!/bin/bash
# A throwaway macOS VM for rehearsing the K2 0.46.20 -> K5 switch, on the
# release Mac (z3mbpZ). The Mac itself is never touched: everything K2 or
# K5 does happens inside a Tart guest.
#
#   seed [--force]          Make the golden image k2-k5-rehearsal-seed: clone
#                           k2-newuser-base, install the official K2 0.46.20
#                           (GitHub release v0.46.20, digest and notarization
#                           checked), seed realistic data through K2's own
#                           app, daemon and CLI, shut it down cleanly.
#   new <name> [--headless] [--no-app]
#                           Clone the seed to <name> and boot it. By default
#                           with a window on this Mac's screen (opened in the
#                           background: it never takes focus), and K2.app
#                           open inside the guest. --headless: no window
#                           (view it over Screen Sharing; the command prints
#                           how). --no-app: leave K2.app closed in the guest.
#   check <name>            Read the switch's results in the guest (read
#                           only): the homes, launchd jobs, keychain items
#                           (names only, never a value), the apps and the
#                           Trash, the command links, K5's progress record,
#                           last-switch-error.json, the daemon's /boot-status.
#   ssh <name> [command]    A shell (or one command) in the guest.
#   rm <name>               Stop and delete a clone (never the seed or a base).
#   list                    The rehearsal VMs.
#
# Rules it keeps: one VM running at a time (it refuses to start a second);
# about 4 CPUs and 6 GB for the guest; a free-disk check before each clone;
# no sudo on this Mac (sudo only inside the guest, whose admin has it
# without a password); nothing under this Mac's ~/.k2, ~/.k5, keychain,
# apps or daemons is read or written.
#
# The guest account is the base image's (the Cirrus image's admin account,
# as scripts/vm-newuser-pair-smoke.sh uses it): K2_VM_SSH_USER and
# K2_VM_SSH_PASS, default admin/admin. K5's switch asks for that account's
# login password (there is no Touch ID in a VM).
#
# The switch itself needs K5's successor note on the public feed, published
# only during a planned rehearsal window: this script never runs the switch,
# it only gets a guest to "K2 0.46.20, ready" and reads the result after.
#
# Env:
#   K2_REHEARSAL_DIR    this script's files on the host (~/k2-rehearsal):
#                       cache/ (the DMG), logs/
#   K2_REHEARSAL_BASE   the clean guest to start from (k2-newuser-base)
#   K2_REHEARSAL_SEED   the golden image's name (k2-k5-rehearsal-seed)
#   K2_REHEARSAL_CPU    guest CPUs (4)
#   K2_REHEARSAL_MEM_MB guest memory in MB (6144)
#   K2_VM_SSH_USER / K2_VM_SSH_PASS   the guest account (admin / admin)
#   (TART_NO_AUTO_PRUNE is always set: tart never deletes other VMs for room.)

set -euo pipefail

K2_VERSION="0.46.20"
REPO="Alakazam-211/K2"
DMG_NAME="K2_${K2_VERSION}_aarch64.dmg"
DMG_URL="https://github.com/${REPO}/releases/download/v${K2_VERSION}/${DMG_NAME}"
RELEASE_API="https://api.github.com/repos/${REPO}/releases/tags/v${K2_VERSION}"

WORK="${K2_REHEARSAL_DIR:-$HOME/k2-rehearsal}"
BASE="${K2_REHEARSAL_BASE:-k2-newuser-base}"
SEED="${K2_REHEARSAL_SEED:-k2-k5-rehearsal-seed}"
CPU="${K2_REHEARSAL_CPU:-4}"
MEM_MB="${K2_REHEARSAL_MEM_MB:-6144}"
SSH_USER="${K2_VM_SSH_USER:-admin}"
SSH_PASS="${K2_VM_SSH_PASS:-admin}"
# Never cloned over, stopped or deleted by `rm`.
PROTECTED="k2-newuser-base k2-gk-test"
# Free space (GB) a step needs on this Mac.
SEED_FREE_GB=15
NEW_FREE_GB=10

export PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
# Never let `tart clone` make room by deleting other VMs. Its automatic
# pruning removes the least recently used local VMs and caches when free
# space looks short for the clone's full disk size (50 GB here, though an
# APFS clone takes almost none): on 2026-12-09 it deleted k2-gk-test this
# way. need_disk below is the guard instead.
export TART_NO_AUTO_PRUNE=1

die() { echo "k2-k5-vm: $*" >&2; exit 1; }
say() { echo "== $*"; }

usage() {
  sed -n '2,/^# Env:/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
}

# ---------- host checks ----------

host_checks() {
  [ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || die "runs on an Apple Silicon Mac (the release Mac), not $(uname -s)/$(uname -m)"
  command -v tart >/dev/null || die "tart isn't installed (brew install cirruslabs/cli/tart)"
  command -v sshpass >/dev/null || die "sshpass isn't installed (brew install sshpass)"
  [ "$(id -u)" != 0 ] || die "don't run this as root: it needs no admin on this Mac"
  mkdir -p "$WORK/cache" "$WORK/logs"
}

valid_name() {
  case "$1" in
    ""|*[!A-Za-z0-9._-]*|.*|-*) die "a VM name is letters, digits, '.', '_' or '-' (got '$1')" ;;
  esac
}

vm_exists() { tart list --format json 2>/dev/null | /usr/bin/python3 -c '
import json, sys
name = sys.argv[1]
sys.exit(0 if any(v.get("Name") == name for v in json.load(sys.stdin)) else 1)' "$1"; }

vm_state() { tart list --format json 2>/dev/null | /usr/bin/python3 -c '
import json, sys
name = sys.argv[1]
for v in json.load(sys.stdin):
    if v.get("Name") == name:
        print(v.get("State", "")); break' "$1"; }

running_vms() { tart list --format json 2>/dev/null | /usr/bin/python3 -c '
import json, sys
print(" ".join(v["Name"] for v in json.load(sys.stdin) if v.get("Running") or v.get("State") == "running"))'; }

one_vm_at_a_time() {
  local r
  r="$(running_vms)"
  [ -z "$r" ] || die "a VM is already running ($r): one at a time on this Mac. Stop it first (k2-k5-vm.sh rm <name>, or tart stop <name>)"
}

free_gb() { df -g "$HOME" | awk 'NR==2 {print $4}'; }

need_disk() {
  local have
  have="$(free_gb)"
  [ "$have" -ge "$1" ] || die "only ${have} GB free on this Mac; $2 needs at least $1 GB"
  echo "   disk: ${have} GB free"
}

# ---------- guest access (as scripts/vm-newuser-pair-smoke.sh) ----------

ssh_opts=(
  -F /dev/null
  -o StrictHostKeyChecking=no
  -o UserKnownHostsFile=/dev/null
  -o LogLevel=ERROR
  -o IdentitiesOnly=yes
  -o PreferredAuthentications=keyboard-interactive,password
  -o PasswordAuthentication=yes
  -o KbdInteractiveAuthentication=yes
  -o GSSAPIAuthentication=no
  -o PubkeyAuthentication=no
  # OpenSSH 9.5+ hides keystroke timing; sshpass then loses the password
  # on some attempts (see vm-newuser-pair-smoke.sh).
  -o ObscureKeystrokeTiming=no
  -o NumberOfPasswordPrompts=1
  -o ConnectTimeout=10
)

IP=""
guest_ip() {
  local i
  IP=""
  for i in $(seq 1 60); do
    IP="$(tart ip "$1" 2>/dev/null || true)"
    [ -n "$IP" ] && return 0
    sleep 3
  done
  die "no IP for $1 after 3 minutes (log: $WORK/logs/$1.log)"
}

g() { SSHPASS="$SSH_PASS" sshpass -e ssh "${ssh_opts[@]}" "${SSH_USER}@${IP}" "$@"; }

# For a command that is safe to run twice: sshpass sometimes loses the
# password on one login right after others worked (exit 5, "Permission
# denied"); ssh exits 255 when it can't connect. Other exits are the
# command's own and are returned as they are.
g_retry() {
  local attempt rc
  for attempt in 1 2 3 4 5; do
    rc=0
    g "$@" || rc=$?
    case "$rc" in 5|255) echo "   guest login attempt $attempt failed; retrying" >&2; sleep 3 ;; *) return "$rc" ;; esac
  done
  return "$rc"
}

# Three logins in a row before going on: a guest still settling takes one
# and refuses the next (release Step 7.5's flake).
wait_ssh() {
  local streak=0 i
  for i in $(seq 1 80); do
    if g 'echo SSH_OK' 2>/dev/null | grep -q SSH_OK; then
      streak=$((streak + 1))
      [ "$streak" -ge 3 ] && { echo "   ssh ready ($IP)"; return 0; }
    else
      streak=0
    fi
    sleep 3
  done
  die "ssh to $SSH_USER@$IP never settled"
}

# Copy a host file into the guest through ssh (not scp: see the smoke).
put() {
  local src="$1" dest="$2" attempt
  for attempt in 1 2 3 4 5; do
    if g "mkdir -p \"\$(dirname '$dest')\" && cat > '$dest'" <"$src"; then
      return 0
    fi
    echo "   upload attempt $attempt failed; retrying" >&2
    sleep 3
  done
  die "couldn't copy $(basename "$src") into the guest"
}

boot_headless() {
  nohup tart run "$1" --no-graphics </dev/null >"$WORK/logs/$1.log" 2>&1 &
  disown || true
}

# A window on this Mac's screen, in the console user's session (tart.app
# through Launch Services), opened in the background so it never takes
# the person's focus. Only when this account owns the screen.
boot_window() {
  local app
  app="$(dirname "$(dirname "$(readlink -f "$(command -v tart)")")")/libexec/tart.app"
  [ -d "$app" ] || app="$(sed -n 's|^exec "\(.*\.app\)/Contents/MacOS/tart".*|\1|p' "$(command -v tart)")"
  [ -d "$app" ] || return 1
  [ "$(stat -f %Su /dev/console)" = "$(id -un)" ] || return 1
  open -g -n -a "$app" --stdout "$WORK/logs/$1.log" --stderr "$WORK/logs/$1.log" --args run "$1"
}

wait_stopped() {
  local i
  for i in $(seq 1 60); do
    [ "$(vm_state "$1")" = stopped ] && return 0
    sleep 3
  done
  return 1
}

clean_shutdown() {
  say "shutting $1 down"
  g 'sudo -n shutdown -h now' >/dev/null 2>&1 || true
  if ! wait_stopped "$1"; then
    echo "   no clean stop in 3 minutes; tart stop" >&2
    tart stop "$1" --timeout 60 || true
    wait_stopped "$1" || die "$1 won't stop"
  fi
  echo "   stopped"
}

# ---------- the DMG ----------

fetch_dmg() {
  local dmg="$WORK/cache/$DMG_NAME" want got
  want="$(curl -fsS -m 30 "$RELEASE_API" 2>/dev/null | /usr/bin/python3 -c '
import json, sys
for a in json.load(sys.stdin).get("assets", []):
    if a.get("name") == sys.argv[1]:
        print((a.get("digest") or "").removeprefix("sha256:")); break' "$DMG_NAME" 2>/dev/null || true)"
  if [ ! -f "$dmg" ]; then
    say "downloading $DMG_NAME (GitHub release v$K2_VERSION)"
    curl -fL --retry 3 -o "$dmg.part" "$DMG_URL"
    mv "$dmg.part" "$dmg"
  fi
  got="$(shasum -a 256 "$dmg" | awk '{print $1}')"
  if [ -n "$want" ]; then
    if [ "$got" != "$want" ]; then
      rm -f "$dmg"
      die "$DMG_NAME's sha256 is $got, the release says $want (removed; run seed again)"
    fi
    echo "   sha256 $got matches the release's digest"
  else
    echo "   sha256 $got (the release's digest couldn't be read; the guest's notarization check still runs)"
  fi
}

# ---------- the guest's half of seed ----------
# Runs as the guest's admin, in its home. Uses K2's own app, daemon and
# command; the secrets are fake test values and are never printed.
guest_seed_script() {
  cat <<'GUEST'
#!/bin/bash
set -uo pipefail
V="$1"; DMG="$2"
APP=/Applications/K2.app
CLI="$APP/Contents/Resources/_up_/cli/k2"
fail() { echo "SEED_FAIL: $*"; exit 1; }
ok() { echo "   $*"; }

echo "== guest: $(sw_vers -productName) $(sw_vers -productVersion), user $(id -un)"
[ ! -e "$APP" ] && [ ! -e "$HOME/.k2" ] && [ ! -e "$HOME/.k5" ] || fail "the base guest isn't clean (K2.app, ~/.k2 or ~/.k5 is there)"

echo "== install K2 $V"
spctl -a -t open --context context:primary-signature -v "$DMG" 2>&1 | sed 's/^/   /'
spctl -a -t open --context context:primary-signature "$DMG" 2>/dev/null || fail "the DMG's signature isn't accepted"
mnt="$(hdiutil attach -nobrowse -readonly "$DMG" | awk -F'\t' '$NF ~ /^\/Volumes\// {m=$NF} END {print m}' | sed 's/[[:space:]]*$//')"
[ -d "$mnt/K2.app" ] || fail "no K2.app on the DMG (mounted at '$mnt')"
ditto "$mnt/K2.app" "$APP" || fail "copy K2.app"
hdiutil detach "$mnt" -force >/dev/null
rm -f "$DMG"
got_v="$(defaults read "$APP/Contents/Info.plist" CFBundleShortVersionString)"
got_id="$(defaults read "$APP/Contents/Info.plist" CFBundleIdentifier)"
[ "$got_v" = "$V" ] || fail "K2.app is $got_v, not $V"
[ "$got_id" = dev.k2.app ] || fail "K2.app's id is $got_id"
codesign --verify --deep --strict "$APP" || fail "codesign --verify failed"
spctl -a -t exec -vv "$APP" 2>&1 | sed 's/^/   /'
spctl -a -t exec "$APP" 2>/dev/null || fail "Gatekeeper doesn't accept K2.app"
spctl -a -t exec -vv "$APP" 2>&1 | grep -q 'source=Notarized Developer ID' || fail "K2.app isn't notarized"
xcrun stapler validate "$APP" >/dev/null 2>&1 && ok "notarization ticket stapled" || fail "no stapled ticket"
spctl --status 2>/dev/null | sed 's/^/   gatekeeper (guest image setting): /'
ok "K2.app $got_v ($got_id)"

echo "== first launch (the app sets up its daemon, links and home)"
open -a "$APP" || fail "open K2.app"
port=""
for _ in $(seq 1 60); do
  if [ -s "$HOME/.k2/daemon.port" ]; then
    port="$(tr -d ' \n\r' < "$HOME/.k2/daemon.port")"
    phase="$(curl -s -m 3 "http://127.0.0.1:$port/boot-status" | /usr/bin/python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("phase",""), d.get("version",""))' 2>/dev/null)"
    [ "${phase%% *}" = ready ] && break
  fi
  sleep 2
done
[ "${phase:-}" = "ready $V" ] || fail "the daemon isn't ready on $V (got '${phase:-nothing}')"
ok "daemon ready: $phase (port $port)"
launchctl list | awk '$3 ~ /^dev\.k2\./ {print "   launchd: " $3 " pid " $1}'
for _ in $(seq 1 30); do [ -L "$HOME/.local/bin/k2" ] && break; sleep 1; done
[ -L "$HOME/.local/bin/k2" ] && ok "app linked ~/.local/bin/k2 -> $(readlink "$HOME/.local/bin/k2")" || ok "note: no ~/.local/bin/k2 link yet"
[ -L "$HOME/.k2so" ] && ok "~/.k2so -> $(readlink "$HOME/.k2so")"

echo "== /usr/local/bin/k2 (as Settings -> Install CLI does with admin)"
sudo -n ln -sfn "$CLI" /usr/local/bin/k2 || fail "link /usr/local/bin/k2"
ok "$(ls -l /usr/local/bin/k2 | awk '{print $3":"$4, $9, $10, $11}')"

echo "== workspaces"
k2() { "$CLI" "$@"; }
mkdir -p "$HOME/Workspaces" "$HOME/k2-agents"
k2 workspace create "$HOME/Workspaces/acme-site" >/dev/null || fail "workspace acme-site"
k2 workspace create "$HOME/Workspaces/field-notes" >/dev/null || fail "workspace field-notes"
k2 agent hire "$HOME/k2-agents/rita" --template general --name "Rita Rehearsal" >/dev/null || fail "hire the agent workspace"
printf '# Acme site\n\nLanding page copy, draft 2.\n' > "$HOME/Workspaces/acme-site/README.md"
printf '# Field notes\n\n- 2026-12 rehearsal seed note\n' > "$HOME/Workspaces/field-notes/notes.md"
k2 workspace list | sed 's/^/   /'
[ "$(k2 workspace list | grep -c '\[')" -ge 3 ] || fail "fewer than 3 workspaces"

echo "== messages"
sent=0
for ws in acme-site field-notes; do
  for text in "Rehearsal seed: please check the landing page copy." "Rehearsal seed: second message, with **markdown**."; do
    if k2 thread "$ws" "$text" >/dev/null 2>&1; then sent=$((sent + 1)); fi
  done
done
ok "$sent Thread message(s) from the owner (a workspace with no pinned chat yet takes none)"
[ "$sent" -ge 1 ] || fail "no Thread message landed"
(cd "$HOME/k2-agents/rita" && k2 inbox compose --title "Rehearsal seed task" --body "Test item seeded for the K2 to K5 switch rehearsal." >/dev/null) || fail "inbox item (rita)"
(cd "$HOME/Workspaces/field-notes" && k2 inbox compose --title "Field note 1" --body "Test inbox item for the rehearsal." >/dev/null) || fail "inbox item (field-notes)"
ok "2 inbox items (Rita Rehearsal, field-notes)"
k2 heartbeat remind "Rehearsal seed reminder (test)" --in 300d --workspace "$HOME/k2-agents/rita" >/dev/null || fail "reminder"
ok "1 reminder in 300 days (Rita Rehearsal)"

echo "== vault (fake test values)"
n=0
for pair in REHEARSAL_TEST_ONE:test-value-1 REHEARSAL_TEST_TWO:test-value-2 REHEARSAL_TEST_THREE:test-value-3; do
  printf %s "${pair#*:}" | k2 vault set "${pair%%:*}" >/dev/null || fail "vault set ${pair%%:*}"
  n=$((n + 1))
done
k2 vault status | sed -n '1,2p' | sed 's/^/   /'
k2 vault list | awk '{print "   " $1 "  " $2 "  v" substr($5,2)}'
[ "$(k2 vault list | grep -c '^REHEARSAL_TEST_')" = 3 ] || fail "the vault doesn't list the 3 test secrets"
for a in kek anchor; do
  security find-generic-password -s dev.k2.vault -a "$a" >/dev/null 2>&1 || fail "keychain dev.k2.vault/$a missing"
done
ok "keychain: dev.k2.vault kek + anchor present"

echo "== saved server (no credentials)"
osascript -e 'tell application id "dev.k2.app" to quit' >/dev/null 2>&1
for _ in $(seq 1 15); do pgrep -f "$APP/Contents/MacOS/k2\$" >/dev/null || break; sleep 1; done
printf '%s\n' '[{"id":"rehearsal-test-host","label":"Rehearsal test host","hostname":"rehearsal-test.invalid","username":"tester","port":443,"secure":true,"remember":false,"lastConnectedAt":null}]' > "$HOME/.k2/connect-hosts.json.tmp"
chmod 600 "$HOME/.k2/connect-hosts.json.tmp" && mv "$HOME/.k2/connect-hosts.json.tmp" "$HOME/.k2/connect-hosts.json"
ok "~/.k2/connect-hosts.json: Rehearsal test host (rehearsal-test.invalid, no token, not remembered)"

mkdir -p "$HOME/k2-rehearsal"
{
  echo "seeded_utc=$(date -u +%FT%TZ)"
  echo "k2_version=$V"
  echo "workspaces=acme-site field-notes Rita Rehearsal(agent, ~/k2-agents/rita)"
  echo "threads=$sent inbox=2 reminders=1 vault_test_secrets=3 saved_servers=1"
  echo "usr_local_bin_k2=$(readlink /usr/local/bin/k2)"
} > "$HOME/k2-rehearsal/seed-info.txt"
echo "SEED_OK"
GUEST
}

# ---------- the guest's half of check (read only) ----------
guest_check_script() {
  cat <<'GUEST'
#!/bin/bash
set -u
H="$HOME"
U="$(id -u)"
kind() {
  if [ -L "$1" ]; then echo "link -> $(readlink "$1")"
  elif [ -d "$1" ]; then echo "folder"
  elif [ -e "$1" ]; then echo "file"
  else echo "missing"; fi
}
js() { /usr/bin/python3 -c "$1" "$2" 2>/dev/null; }
appver() { defaults read "$1/Contents/Info.plist" CFBundleShortVersionString 2>/dev/null || echo '?'; }

echo "guest $(sw_vers -productVersion), user $(id -un), $(date -u +%FT%TZ)"

echo "== homes"
for p in .k2 .k5 .k2so; do printf '   ~/%-5s %s\n' "$p" "$(kind "$H/$p")"; done
k2r="$(cd -P "$H/.k2" 2>/dev/null && pwd -P)"; k5r="$(cd -P "$H/.k5" 2>/dev/null && pwd -P)"
if [ -L "$H/.k2" ] && [ -n "$k5r" ] && [ "$k2r" = "$k5r" ]; then
  echo "   READING home: ~/.k2 -> ~/.k5 (moved)"
elif [ -d "$H/.k2" ] && [ ! -L "$H/.k2" ] && [ ! -e "$H/.k5" ]; then
  echo "   READING home: ~/.k2 is K2's own folder, no ~/.k5 (not switched)"
else
  echo "   READING home: mixed"
fi
echo "   pending flag ~/.k2/takeover-pending.json: $(kind "$H/.k2/takeover-pending.json")"

echo "== launchd (gui/$U)"
k2_loaded=0; k5_daemon=""
for b in k2 k5; do
  for part in daemon menubar heartbeat deskd claude-auth; do
    l="dev.$b.$part"
    plist="$H/Library/LaunchAgents/$l.plist"
    pid="$(launchctl list 2>/dev/null | awk -v l="$l" '$3 == l {print $1}')"
    if [ -n "$pid" ]; then
      state="loaded, pid $pid"
      [ "$b" = k2 ] && k2_loaded=$((k2_loaded + 1))
      [ "$l" = dev.k5.daemon ] && k5_daemon="$pid"
    else
      state="not loaded"
    fi
    [ -e "$plist" ] || [ -n "$pid" ] || continue
    printf '   %-22s %-20s plist %s\n' "$l" "$state" "$(kind "$plist")"
  done
done
k2_plists="$(ls "$H/Library/LaunchAgents" 2>/dev/null | grep -c '^dev\.k2\.')"
if [ -n "$k5_daemon" ] && [ "$k5_daemon" != "-" ]; then echo "   READING dev.k5.daemon: running (pid $k5_daemon)"; else echo "   READING dev.k5.daemon: not running"; fi
if [ "$k2_loaded" = 0 ] && [ "$k2_plists" = 0 ]; then echo "   READING dev.k2.*: retired (none loaded, no plists)"; else echo "   READING dev.k2.*: $k2_loaded loaded, $k2_plists plist(s) (not retired)"; fi

echo "== keychain (names only; no value is read)"
for s in dev.k5.vault dev.k2.vault; do
  line=""
  for a in anchor kek kek.next k2-retire; do
    [ "$s" = dev.k2.vault ] && [ "$a" = k2-retire ] && continue
    if security find-generic-password -s "$s" -a "$a" >/dev/null 2>&1; then line="$line $a=present"; else line="$line $a=absent"; fi
  done
  echo "   $s:$line"
done
k5a=absent; k5k=absent; k5r=absent
security find-generic-password -s dev.k5.vault -a anchor >/dev/null 2>&1 && k5a=present
security find-generic-password -s dev.k5.vault -a kek >/dev/null 2>&1 && k5k=present
security find-generic-password -s dev.k5.vault -a k2-retire >/dev/null 2>&1 && k5r=present
echo "   READING dev.k5.vault anchor $k5a, kek $k5k; k2-retire $k5r"

echo "== apps"
for a in K2 K5; do
  if [ -d "/Applications/$a.app" ]; then echo "   /Applications/$a.app $(appver "/Applications/$a.app")"; else echo "   /Applications/$a.app missing"; fi
done
trash="$(ls -d "$H/.Trash/"K2*.app 2>/dev/null)"
if [ -n "$trash" ]; then
  printf '%s\n' "$trash" | while read -r t; do echo "   in the Trash: $(basename "$t") $(appver "$t")"; done
elif ! ls "$H/.Trash" >/dev/null 2>&1; then
  echo "   the Trash can't be listed over ssh (privacy setting)"
else
  echo "   no K2 app in the Trash"
fi
if [ -d /Applications/K2.app ]; then echo "   READING K2.app: still in /Applications"; elif [ -n "$trash" ]; then echo "   READING K2.app: trashed"; else echo "   READING K2.app: gone (not in the Trash)"; fi

echo "== command links"
for l in /usr/local/bin/k2 /usr/local/bin/k5 "$H/.local/bin/k2" "$H/.local/bin/k5" "$H/.local/bin/k2so"; do
  printf '   %-34s %s\n' "$l" "$(kind "$l")"
done
echo "   READING /usr/local/bin/k2: $(kind /usr/local/bin/k2)"

echo "== K5's journal folder (~/Library/Application Support/dev.k5.app)"
jd="$H/Library/Application Support/dev.k5.app"
echo "   folder: $(kind "$jd")"
j="$jd/takeover-progress.json"
if [ -f "$j" ]; then
  js 'import json,sys
d=json.load(open(sys.argv[1]))
print("   takeover-progress.json: finished=%s trashed=%s guard=%s steps=%d" % (d.get("finished"), d.get("trashed"), d.get("guard") or [], len(d.get("entries", []))))
for e in d.get("entries", []):
    print("     %-28s %s" % (e.get("step"), e.get("state")))' "$j" || echo "   takeover-progress.json: unreadable"
  echo "   READING progress record: $(js 'import json,sys; d=json.load(open(sys.argv[1])); print(("finished" if d.get("finished") else "NOT finished") + ", " + ("K2.app trashed" if d.get("trashed") else "K2.app not trashed"))' "$j")"
else
  echo "   READING progress record: none"
fi
echo "   handoff file: $(kind "$jd/k2-handoff.json")"
e="$jd/last-switch-error.json"
if [ -f "$e" ]; then
  js 'import json,sys
d=json.load(open(sys.argv[1]))
print("   READING last-switch-error.json: outcome=%s step=%s" % (d.get("outcome"), d.get("step")))
print("     error: %s" % d.get("error"))
for u in d.get("undo_errors") or d.get("undoErrors") or []: print("     undo: %s" % u)' "$e" || echo "   READING last-switch-error.json: present, unreadable"
else
  echo "   READING last-switch-error.json: none"
fi

echo "== daemon /boot-status"
found=""
for home in .k5 .k2; do
  # ~/.k2 as a link into ~/.k5 is the same daemon: read it once.
  [ "$home" = .k2 ] && [ -L "$H/.k2" ] && [ -n "$found" ] && continue
  pf="$H/$home/daemon.port"
  [ -s "$pf" ] || continue
  port="$(tr -d ' \n\r' < "$pf")"
  body="$(curl -s -m 5 "http://127.0.0.1:$port/boot-status")"
  if [ -n "$body" ]; then
    r="$(printf '%s' "$body" | /usr/bin/python3 -c 'import json,sys; d=json.load(sys.stdin); print("%s %s phase=%s" % (d.get("productName") or "?", d.get("version"), d.get("phase")))' 2>/dev/null)"
    echo "   ~/$home/daemon.port $port: ${r:-not JSON}"
    [ -z "$found" ] && found="$r"
  else
    echo "   ~/$home/daemon.port $port: no answer"
  fi
done
echo "   READING daemon: ${found:-no daemon answers}"
for p in k2-daemon; do pgrep -fl "/$p\$" 2>/dev/null | sed 's/^/   process: /'; done

echo "== summary"
if [ -L "$H/.k2" ] && [ -n "$k5_daemon" ] && [ "$k5_daemon" != "-" ] && [ "$k2_loaded" = 0 ]; then
  echo "   STATE: switched to K5"
elif [ -d "$H/.k2" ] && [ ! -L "$H/.k2" ] && [ ! -e "$H/.k5" ] && [ "$k2_loaded" -gt 0 ]; then
  echo "   STATE: K2 (not switched)"
else
  echo "   STATE: mixed (read the lines above)"
fi
GUEST
}

# run_guest_script <vm> <fn> [retry] [args…]: upload the script <fn> prints
# and run it. "retry" only for a read-only script (check): seed must never
# run twice.
run_guest_script() {
  local name="$1" fn="$2" runner=g; shift 2
  if [ "${1:-}" = retry ]; then runner=g_retry; shift; fi
  local tmp
  tmp="$(mktemp -t k2k5-guest)"
  "$fn" >"$tmp"
  put "$tmp" "/Users/$SSH_USER/k2-rehearsal/$fn.sh"
  rm -f "$tmp"
  "$runner" "bash ~/k2-rehearsal/$fn.sh $*"
}

# ---------- commands ----------

cmd_seed() {
  local force=0
  [ "${1:-}" = --force ] && force=1
  host_checks
  if vm_exists "$SEED"; then
    [ "$force" = 1 ] || die "$SEED is already there (seed --force makes it again)"
    [ "$(vm_state "$SEED")" = stopped ] || die "$SEED is running; stop it first"
    say "deleting the old $SEED (--force)"
    tart delete "$SEED"
  fi
  vm_exists "$BASE" || die "no base VM $BASE"
  [ "$(vm_state "$BASE")" = stopped ] || die "$BASE is running (release Step 7.5?): wait for it"
  one_vm_at_a_time
  need_disk "$SEED_FREE_GB" seed
  fetch_dmg

  say "cloning $BASE -> $SEED ($CPU CPUs, $MEM_MB MB)"
  tart clone "$BASE" "$SEED"
  tart set "$SEED" --cpu "$CPU" --memory "$MEM_MB"
  local ok=0
  # A failed seed leaves no half-made golden image behind.
  trap 'if [ "$ok" != 1 ]; then echo "seed failed: deleting $SEED (log: $WORK/logs/$SEED.log)" >&2; tart stop "$SEED" --timeout 30 >/dev/null 2>&1 || true; tart delete "$SEED" >/dev/null 2>&1 || true; fi' EXIT
  say "booting $SEED (no window)"
  boot_headless "$SEED"
  guest_ip "$SEED"
  wait_ssh
  say "copying the DMG into the guest"
  put "$WORK/cache/$DMG_NAME" "/Users/$SSH_USER/k2-rehearsal/$DMG_NAME"
  local out
  out="$(mktemp -t k2k5-seed)"
  run_guest_script "$SEED" guest_seed_script "$K2_VERSION" "~/k2-rehearsal/$DMG_NAME" 2>&1 | tee "$out" || true
  grep -q '^SEED_OK$' "$out" || { rm -f "$out"; die "seeding in the guest failed (above)"; }
  rm -f "$out"
  clean_shutdown "$SEED"
  ok=1
  trap - EXIT
  say "$SEED is ready (K2 $K2_VERSION, stopped)"
  tart list | awk -v n="$SEED" 'NR==1 || $2==n'
}

cmd_new() {
  local name="${1:-}" window=1 open_app=1
  valid_name "$name"; shift
  while [ $# -gt 0 ]; do
    case "$1" in
      --headless) window=0 ;;
      --no-app) open_app=0 ;;
      *) die "new: unknown option $1" ;;
    esac
    shift
  done
  host_checks
  case " $PROTECTED $SEED " in *" $name "*) die "$name is a base or the seed; pick another name" ;; esac
  vm_exists "$SEED" || die "no seed VM $SEED (run seed first)"
  [ "$(vm_state "$SEED")" = stopped ] || die "$SEED is running; stop it first"
  vm_exists "$name" && die "$name is already there (rm it first)"
  one_vm_at_a_time
  need_disk "$NEW_FREE_GB" "new"
  say "cloning $SEED -> $name"
  tart clone "$SEED" "$name"
  if [ "$window" = 1 ] && boot_window "$name"; then
    say "booting $name with a window on this Mac's screen (in the background: no focus taken)"
  else
    [ "$window" = 1 ] && echo "   no window: this account doesn't own the screen; booting headless"
    window=0
    say "booting $name (no window)"
    boot_headless "$name"
  fi
  guest_ip "$name"
  wait_ssh
  # The guest logs in by itself; launchd starts K2's daemon. Open the app
  # too, as on a Mac in daily use.
  local i phase=""
  for i in $(seq 1 40); do
    phase="$(g 'p=$(cat ~/.k2/daemon.port 2>/dev/null); [ -n "$p" ] && curl -s -m 3 http://127.0.0.1:$p/boot-status | /usr/bin/python3 -c "import json,sys; d=json.load(sys.stdin); print(d.get(\"phase\"), d.get(\"version\"))"' 2>/dev/null || true)"
    case "$phase" in ready*) break ;; esac
    sleep 3
  done
  echo "   K2 daemon: ${phase:-no answer}"
  if [ "$open_app" = 1 ]; then
    g_retry 'open -a /Applications/K2.app' && echo "   K2.app opened in the guest"
  fi
  view_help "$name" "$window"
}

view_help() {
  local name="$1" window="$2"
  cat <<EOF

$name is running at $IP (guest account: $SSH_USER; its login password is the base image's, K2_VM_SSH_PASS, needed for K5's switch confirm).

How to see and click in it:
EOF
  if [ "$window" = 1 ]; then
    echo "  - On this Mac (z3mbpZ): the Tart window titled '$name' (behind your other windows; Mission Control or the Dock's Tart icon)."
  fi
  cat <<EOF
  - From another Mac (e.g. z3mbp), Screen Sharing into the guest itself:
      ssh -N -L 5901:$IP:5900 z3mbpZ      # leave it running
      open vnc://localhost:5901           # sign in as $SSH_USER
  - A shell: $0 ssh $name
  - Read the results: $0 check $name
  - When done: $0 rm $name
EOF
}

with_running() {
  local name="$1"
  valid_name "$name"
  host_checks
  vm_exists "$name" || die "no VM $name"
  [ "$(vm_state "$name")" = running ] || die "$name isn't running (k2-k5-vm.sh new $name boots a fresh clone)"
  guest_ip "$name"
}

cmd_check() {
  local name="${1:-}"
  with_running "$name"
  say "check $name ($IP)"
  run_guest_script "$name" guest_check_script retry
}

cmd_ssh() {
  local name="${1:-}"
  with_running "$name"
  shift
  if [ $# -gt 0 ]; then g_retry "$@"; else SSHPASS="$SSH_PASS" sshpass -e ssh -t "${ssh_opts[@]}" "${SSH_USER}@${IP}"; fi
}

cmd_rm() {
  local name="${1:-}"
  valid_name "$name"
  host_checks
  case " $PROTECTED $SEED " in *" $name "*) die "won't delete $name (a base or the seed; seed --force makes the seed again)" ;; esac
  vm_exists "$name" || die "no VM $name"
  if [ "$(vm_state "$name")" != stopped ]; then
    say "stopping $name"
    tart stop "$name" --timeout 30 || true
    wait_stopped "$name" || die "$name won't stop"
  fi
  tart delete "$name"
  rm -f "$WORK/logs/$name.log"
  say "deleted $name"
}

cmd_list() {
  host_checks
  tart list
  echo "free disk: $(free_gb) GB"
}

sub="${1:-}"
[ $# -gt 0 ] && shift
case "$sub" in
  seed) cmd_seed "$@" ;;
  new) cmd_new "$@" ;;
  check) cmd_check "$@" ;;
  ssh) cmd_ssh "$@" ;;
  rm) cmd_rm "$@" ;;
  list) cmd_list ;;
  -h|--help|help|"") usage; [ -n "$sub" ] ;;
  *) usage >&2; exit 2 ;;
esac
