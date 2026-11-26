#!/usr/bin/env bash
# Who may make a sign-in install a missing AI tool, against a real daemon.
#
#   cargo build -p k2-ptyd --bins && cargo build -p k2-daemon
#   bash tests/compute/llm_install_gate_bite.sh
#   k2 compute run --sha <c> --os linux --mem 40G -- bash -c 'cargo build -p k2-ptyd --bins && cargo build -p k2-daemon && bash tests/compute/llm_install_gate_bite.sh'
#
# A k2-daemon from this checkout's target/ under a throwaway HOME
# (tests/cli/_sandbox_daemon.sh), with:
#   - Claude missing: K2_TEST_AGENT_SHIM_DIR names an empty folder, so the
#     login terminal finds no `claude`;
#   - a fake installer: the daemon's login-shell PATH (a SHELL that only
#     prints it) starts with a folder holding a fake `curl`. The real
#     install command (`curl … | bash`, ensure_cli's fixed table) then runs
#     the fake, which writes a marker file and prints a script that exits 3.
#     Nothing is downloaded and nothing is installed; no test seam or
#     production switch is used.
# Rows:
#   app      an App guest's own session pass: wallet add for claude
#            -> 409 cli_not_installed, "The App's owner needs to install Claude first."
#   member   a Member login: llm accounts add for claude -> 403 admin_required
#   none     the marker never appeared after both
#   owner    the owner token (the positive control): 200 installing, the
#            fake installer runs (marker), the sign-in ends failed with the
#            plain words, and the installer's output is in the daemon log only
# Prints an RC line per step; exits 1 if any step is not as expected.
set -o pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
FAIL=0
rc_line() { # name rc [why]
    echo "RC $1=$2${3:+ ($3)}"
    [ "$2" = 0 ] || FAIL=1
}

W="$(mktemp -d "${TMPDIR:-/tmp}/k2-install-bite.XXXXXX")"
MARK="$W/installer-ran"
mkdir -p "$W/bin" "$W/shims" "$W/app"

# The fake curl: a marker, then a script for `bash` that fails with output
# that names this folder (it must reach the daemon log, never a person).
cat >"$W/bin/curl" <<SH
#!/bin/sh
printf '%s\n' "\$*" >>'$MARK'
printf 'echo "fake-installer-output in $W" >&2; exit 3\n'
SH
chmod 755 "$W/bin/curl"
# The login shell the daemon asks for its PATH: only the marked PATH.
cat >"$W/login-shell" <<SH
#!/bin/sh
printf '__K2_LOGIN_PATH_BEGIN__%s__K2_LOGIN_PATH_END__' '$W/bin:/usr/bin:/bin'
SH
chmod 755 "$W/login-shell"
for d in /usr/local/bin /opt/homebrew/bin /usr/bin /bin; do
    [ -x "$d/claude" ] && echo "note: $d/claude exists on this node; the owner row needs it absent"
done

# The sandbox daemon inherits these. The script keeps its own K2_* out of
# the daemon, as every sandbox daemon test does.
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
export K2_TEST_AGENT_SHIM_DIR="$W/shims"
export SHELL="$W/login-shell"
export PATH="/usr/bin:/bin"
# shellcheck source=../cli/_sandbox_daemon.sh
source "$ROOT/tests/cli/_sandbox_daemon.sh"
set +e +u
sandbox_daemon_start
rc=$?; rc_line daemon-start "$rc"
[ "$rc" = 0 ] || { echo "RC overall=1"; exit 1; }

BASE="http://127.0.0.1:${K2SO_PORT}"
OWNER="$K2SO_TOKEN"
# req METHOD PATH [JSON] -> CODE, BODY
req() {
    local args=(-sS -o "$W/body" -w '%{http_code}' -X "$1")
    [ -n "${3:-}" ] && args+=(-H 'Content-Type: application/json' --data "$3")
    CODE="$(curl "${args[@]}" "$BASE$2")"
    BODY="$(cat "$W/body")"
}
field() { python3 -c 'import json,sys
v = json.loads(sys.argv[1])
for k in sys.argv[2].split("."):
    v = v[int(k)] if isinstance(v, list) else (v or {}).get(k)
print(v if isinstance(v, str) else json.dumps(v))' "$BODY" "$1" 2>/dev/null; }
step() { # name want-code -> rc line from CODE
    if [ "$CODE" = "$2" ]; then rc_line "$1" 0; else rc_line "$1" 1 "got $CODE: $BODY"; fi
}

echo "== an App and its guest"
APP="bite-app-0001"
DB="$SANDBOX_HOME/.k2/k2.db"
[ -f "$DB" ] || DB="$(ls "$SANDBOX_HOME"/.k2/*.db 2>/dev/null | head -n 1)"
kill "$SANDBOX_DAEMON_PID" 2>/dev/null; wait "$SANDBOX_DAEMON_PID" 2>/dev/null
python3 - "$DB" "$APP" "$W/app" <<'PY'
import sqlite3, sys, time
db = sqlite3.connect(sys.argv[1])
now = int(time.time())
db.execute("INSERT INTO projects (id, name, path, handle) VALUES ('bite-ws', 'bite-ws', ?, 'bite-ws')", (sys.argv[3],))
db.execute(
    "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired, created_at, updated_at, kind, skin_root) "
    "VALUES (?, 'bite-ws', 'biteapp', 'true', ?, 47991, 'local', 'stopped', ?, ?, 'cmd', '')",
    (sys.argv[2], sys.argv[3], now, now),
)
db.commit()
PY
rc=$?; rc_line app-row "$rc"
sandbox_daemon_restart daemon2.log
rc=$?; rc_line daemon-restart "$rc"
[ "$rc" = 0 ] || { echo "RC overall=1"; exit 1; }
BASE="http://127.0.0.1:${K2SO_PORT}"
OWNER="$K2SO_TOKEN"
LOG="$SANDBOX_HOME/daemon2.log"

req POST "/cli/app/wallet/settings?token=$OWNER" "{\"app\":\"$APP\",\"enabled\":true}"
step wallet-on 200
req POST "/cli/skin/users?token=$OWNER" "{\"username\":\"gina\",\"app\":\"$APP\"}"
step guest-add 200
req POST "/cli/skin/users/password?token=$OWNER" '{"username":"gina","password":"owner-temp-1"}'
step guest-password 200
req POST /cli/skin/login "{\"username\":\"gina\",\"password\":\"owner-temp-1\",\"app\":\"$APP\"}"
if [ "$CODE" = 403 ]; then
    req POST /cli/skin/password/reset "{\"token\":\"$(field changeToken)\",\"password\":\"gina-own-pass-1\"}"
    step guest-own-password 200
    req POST /cli/skin/login "{\"username\":\"gina\",\"password\":\"gina-own-pass-1\",\"app\":\"$APP\"}"
fi
step guest-login 200
PASS="$(field token)"
case "$PASS" in k2skn_*) rc_line guest-pass 0 ;; *) rc_line guest-pass 1 "no session pass: $BODY" ;; esac

echo "== F1: an App guest's own sign-in never installs"
req POST "/cli/skin/wallet/add?token=$PASS" '{"provider":"claude","label":"mine"}'
step app-refused 409
[ "$(field error.code)" = cli_not_installed ] && rc_line app-code 0 || rc_line app-code 1 "$BODY"
[ "$(field error.hint)" = "The App's owner needs to install Claude first." ] && rc_line app-words 0 || rc_line app-words 1 "$BODY"

echo "== F4: a Member's sign-in never installs"
req POST "/cli/users/add?token=$OWNER" '{"username":"mia","password":"password123","mustChangePassword":false}'
step member-add 200
req POST /cli/auth/login '{"username":"mia","password":"password123"}'
step member-login 200
MEMBER="$(field token)"
req POST "/cli/llm/accounts/add?token=$MEMBER" '{"tool":"claude","label":"Mia","mode":"other_device"}'
step member-refused 403
[ "$(field error.code)" = admin_required ] && rc_line member-code 0 || rc_line member-code 1 "$BODY"
[ "$(field error.hint)" = "Ask an Admin to install Claude." ] && rc_line member-words 0 || rc_line member-words 1 "$BODY"

sleep 3
if [ -e "$MARK" ]; then rc_line no-install 1 "the installer ran: $(cat "$MARK")"; else rc_line no-install 0; fi

echo "== positive control: the owner token's sign-in reaches the installer"
req POST "/cli/llm/accounts/add?token=$OWNER" '{"tool":"claude","label":"Owner","mode":"other_device"}'
step owner-add 200
[ "$(field login.state)" = installing ] && rc_line owner-installing 0 || rc_line owner-installing 1 "$BODY"
LOGIN_ID="$(field login.loginId)"
state=""
for _ in $(seq 1 150); do
    req GET "/cli/llm/accounts/login/status?loginId=$LOGIN_ID&token=$OWNER"
    state="$(field login.state)"
    [ "$(field login.done)" = true ] && break
    sleep 0.2
done
if [ -e "$MARK" ]; then rc_line owner-installer-ran 0; else rc_line owner-installer-ran 1 "no marker; last: $BODY"; fi
[ "$state" = failed ] && rc_line owner-failed 0 || rc_line owner-failed 1 "$BODY"
case "$(field login.error)" in
    *"could not install Claude. Ask an Admin to check the server log.") rc_line owner-plain-words 0 ;;
    *) rc_line owner-plain-words 1 "$BODY" ;;
esac
case "$BODY" in *fake-installer-output*|*"$W"*) rc_line owner-no-detail 1 "$BODY" ;; *) rc_line owner-no-detail 0 ;; esac
if grep -q 'fake-installer-output' "$LOG"; then rc_line detail-in-log 0; else rc_line detail-in-log 1 "not in the daemon log"; fi

rm -rf "$W"
echo "RC overall=$FAIL"
exit $FAIL
