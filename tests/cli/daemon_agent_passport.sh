#!/usr/bin/env bash
# `k2 daemon restart --sessions`, `restart --host <url>` and `stop` /
# `restart` with no systemd unit, in an agent's session: the request
# carries the session's passport, never the owner token from disk.
# Stand-in service managers only (tests/cli/_daemon_stand_ins.sh): no row
# can reach a real systemctl, launchctl, loginctl, journalctl or sudo.
#
# In an agent's session (K5_HOOK_TOKEN / K2_HOOK_TOKEN set), daemon
# lifecycle verbs send the session's passport and never read
# daemon.token; the daemon decides. A plain owner shell (no passport)
# sends daemon.token.
#
# Each row checks the exit, the requests sent, and every request's
# Authorization header; the owner tokens are readable on disk throughout.
# Run with: bash tests/cli/daemon_agent_passport.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
. "$SCRIPT_DIR/_daemon_stand_ins.sh"
for v in $(env | grep -oE '^K[25](SO)?_[A-Z0-9_]+' || true); do
    [ "$v" = K5_CLI_UNDER_TEST ] || unset "$v"
done
ds_setup

PASSPORT="sessA.secret7272"
HB_OWNER="owner-hb-8181"
# A cell socket path nothing listens on: an id tool first asks the daemon
# whether the passport is still good (GET /cli/whoami, with the passport).
SOCK="$DS_WORK/cell.sock"
nl=$'\n'
PROBE="GET /cli/whoami${nl}"

# A fresh row whose owner tokens (daemon.token and heartbeat.token) are
# readable, answering <reply>.
fresh() {
    ds_reset
    printf '%s\n' "$HB_OWNER" >"$DS_K2HOME/heartbeat.token"
    printf '%s' "$1" >"$DS_WORK/reply"
}

# sent <label> <rc> <requests> <bearer>: the exit, the requests (one
# "METHOD path" a line) and that every request carried exactly <bearer>
# and no owner token went out or was printed.
sent() {
    local label="$1" want_rc="$2" want_reqs="$3" bearer="$4" n line
    eq "$label: exit" "$RC" "$want_rc"
    eq "$label: requests" "$(sed 's/ *$//' "$DS_REQS")" "$want_reqs"
    n="$(grep -c '' "$DS_REQS" || true)"
    eq "$label: one header a request" "$(grep -c '' "$DS_AUTH" || true)" "$n"
    while IFS= read -r line; do
        eq "$label: Authorization" "$line" "Bearer $bearer"
    done <"$DS_AUTH"
    if [ "$bearer" = "$PASSPORT" ]; then
        if grep -qE "$DS_TOKEN|$HB_OWNER" "$DS_AUTH"; then
            bad "$label: an owner token went out in an agent's session"
        else
            ok "$label: no owner token went out"
        fi
    fi
    case "$OUT$ERR" in
        *"$DS_TOKEN"*|*"$HB_OWNER"*) bad "$label: an owner token printed" ;;
        *) ok "$label: no owner token printed" ;;
    esac
}

AGENT="K2_PORT=$DS_PORT K2_HOOK_TOKEN=$PASSPORT K2_HOOK_SOCK=$SOCK"
AGENT_NO_SOCK="K2_PORT=$DS_PORT K5_HOOK_TOKEN=$PASSPORT"
OWNER_SHELL="K2_PORT=$DS_PORT"

echo "== an agent's session sends its passport =="
fresh '{"restarting":true,"endAgents":true}'
DS_CONN="$AGENT" ds_run restart --sessions
sent "agent: restart --sessions" 0 "${PROBE}POST /cli/daemon/restart" "$PASSPORT"

fresh '{"restarting":true,"endAgents":true}'
DS_CONN="$AGENT_NO_SOCK" ds_run restart --sessions
sent "agent (K5_HOOK_TOKEN, no cell socket): restart --sessions" 0 "POST /cli/daemon/restart" "$PASSPORT"

fresh '{"stopping":true}'
DS_CONN="$AGENT" ds_run stop
sent "agent: stop, no unit" 0 "${PROBE}POST /cli/daemon/stop" "$PASSPORT"

fresh '{"restarting":true}'
DS_CONN="$AGENT" ds_run restart
sent "agent: restart, no unit" 0 "${PROBE}POST /cli/daemon/restart" "$PASSPORT"

fresh '{"restarting":true,"phase":"ready","version":"9.9.9"}'
DS_CONN="$AGENT" ds_run restart --host "http://127.0.0.1:$DS_PORT" --wait
sent "agent: restart --host --wait" 0 "${PROBE}POST /cli/daemon/restart${nl}GET /boot-status" "$PASSPORT"

fresh '{"error":"owner_only"}'
DS_CONN="$AGENT" ds_run restart --sessions
sent "agent: restart --sessions, the daemon refuses" 1 "${PROBE}POST /cli/daemon/restart" "$PASSPORT"

echo "== a plain owner shell still sends daemon.token =="
fresh '{"restarting":true,"endAgents":true}'
DS_CONN="$OWNER_SHELL" ds_run restart --sessions
sent "owner: restart --sessions" 0 "POST /cli/daemon/restart" "$DS_TOKEN"

fresh '{"restarting":true}'
DS_CONN="$OWNER_SHELL" ds_run restart --host "http://127.0.0.1:$DS_PORT"
sent "owner: restart --host" 0 "POST /cli/daemon/restart" "$DS_TOKEN"

echo
echo "daemon_agent_passport: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
