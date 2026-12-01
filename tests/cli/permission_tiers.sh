#!/usr/bin/env bash
# Two kinds of card on the CLI (prd-permission-card-tiers-v1 §8.1):
#   k2 permission general on|off|status
#   k2 permission agent <workspace> [admin|general] on|off
#   k2 permission answers [--workspace <ws>] [--tier general|admin] [--tail N] [--json]
#   k2 permission answers verify [--json]
#
# What must hold:
#   - tiers off (the daemon's cardTiers off): every byte is today's. The
#     help has no tier lines, `general` / `answers` are today's unknown
#     command, `agent <ws> general on` is today's usage error, nothing new
#     is sent.
#   - tiers on: the help shows the tier lines, keyed on the family probe's
#     own body ("cardTiers": true), sending nothing but that probe; each verb
#     sends its one exact request.
#   - tiers on and admin cards off: the tier verbs still work (they never
#     call /cli/permission/* beyond the family probe); the admin verbs are
#     still today's unknown command.
#   - inside a K2 terminal the tier verbs are people only (exit 3).
#   - answers verify goes on from resume_after_seq; a broken record exits 1.
#
# How: a person's terminal outside K2 (the owner token and port on disk in
# a temp HOME) and a python stub daemon on a free loopback port. The stub
# reads its mode from a file on each request and logs every request. No
# real daemon, no ~/.k2, no network. Loud: every failure is named and the
# script exits 1.
# Run with: bash tests/cli/permission_tiers.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
for v in $(env | grep -E '^K[25](SO)?_' | cut -d= -f1); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-permission-tiers-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "${STUB_PID:-}" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

REQ_LOG="$WORK/requests.log"
: >"$REQ_LOG"
# mode: "<tiers on|off> <admin on|off> <verify script>"
mode() { printf '%s\n' "$*" >"$WORK/mode"; }
mode off on ok

python3 - "$WORK" <<'PYEOF' &
import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer
work = sys.argv[1]
ROWS = [
    {"seq": 1, "schema": 1, "row_id": "ca_1", "event": "answered", "at": 1764000001, "tier": "general", "kind": "choose",
     "action": None, "asked_by_kind": "agent", "asked_by_workspace_id": "p-billing", "approver_kind": "login",
     "approver_id": "u_1", "approver_name": "dana", "decision": "answered", "surface": "desktop", "place": "thread"},
    {"seq": 2, "schema": 1, "row_id": "ca_2", "event": "answered", "at": 1764000002, "tier": "admin", "kind": "permission",
     "action": "compute.use", "asked_by_kind": "agent", "asked_by_workspace_id": "p-ops", "approver_kind": "owner_token",
     "approver_id": "owner", "approver_name": None, "decision": "approved", "surface": "desktop", "place": "waiting_list"},
]
VERIFY = {
    "ok": [{"kind": "ok", "rows": 2, "total": 2, "broken_at": None, "missing_writes": 0, "last_anchor_seq": 1,
            "unanchored_rows": 1, "anchors": "checked", "resume_after_seq": None}],
    "resume": [{"kind": "incomplete", "rows": 1, "total": 2, "broken_at": None, "missing_writes": 0, "last_anchor_seq": None,
                "unanchored_rows": 0, "anchors": "checked", "resume_after_seq": 1},
               {"kind": "ok", "rows": 2, "total": 2, "broken_at": None, "missing_writes": 0, "last_anchor_seq": 2,
                "unanchored_rows": 0, "anchors": "checked", "resume_after_seq": None}],
    "broken": [{"kind": "broken", "rows": 2, "total": 2, "broken_at": 2, "missing_writes": 0, "last_anchor_seq": 1,
                "unanchored_rows": 1, "anchors": "checked", "resume_after_seq": None}],
}
class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def _send(self, code, obj):
        raw = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    def _handle(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode() if n else ""
        u = urllib.parse.urlparse(self.path)
        path, q = u.path, urllib.parse.parse_qs(u.query)
        with open(work + "/requests.log", "a") as f:
            f.write("%s %s %s %s\n" % (self.command, path, u.query, body))
        tiers, admin, verify = open(work + "/mode").read().split()
        if path == "/boot-status":
            feats = ["send-once"] + (["card-tiers-v1", "cards-general-v1", "card-answers-v1"] if tiers == "on" else [])
            return self._send(200, {"phase": "ready", "version": "0.46.19", "features": feats})
        if path == "/cli/permission/enabled":
            if admin != "on":
                return self._send(404, {"error": "unknown route"})
            out = {"enabled": True, "server": True, "cards": 2}
            if tiers == "on":
                out["cardTiers"] = True
            return self._send(200, out)
        if path.startswith("/cli/permission/"):
            return self._send(404, {"error": "unknown route"})
        if path == "/cli/settings/update":
            b = json.loads(body or "{}")
            return self._send(200, {"settings": {"generalCards": b.get("generalCards"), "permissionCards": admin == "on"}})
        if path == "/cli/agent-access/set":
            b = json.loads(body or "{}")
            if b.get("toggle") == "general_cards":
                return self._send(200, {"ok": True, "workspace": b.get("workspace"), "toggle": "general_cards", "agentsCanAskPerson": b.get("value")})
            return self._send(200, {"ok": True, "workspace": b.get("workspace"), "toggle": "permission_cards", "agentsCanRequestPermissions": b.get("value"), "message": "set"})
        if path == "/cli/cards/agents":
            return self._send(200, {"agents": [{"workspace": "p-billing", "handle": "billing", "name": "Billing", "general": True, "admin": False}],
                                    "cardTiers": tiers == "on", "generalCards": True, "permissionCards": admin == "on"})
        if path == "/cli/cards/answers":
            if verify == "refuse":
                return self._send(403, {"ok": False, "error": {"code": "cards_people_only", "hint": "people only: the owner or an admin"}})
            after = int((q.get("after_seq") or ["0"])[0])
            tier = (q.get("tier") or [None])[0]
            rows = [r for r in ROWS if r["seq"] > after and (tier is None or r["tier"] == tier)]
            return self._send(200, {"rows": rows, "next_after_seq": rows[-1]["seq"] if rows else after})
        if path == "/cli/cards/answers/verify":
            n = sum(1 for l in open(work + "/requests.log") if " /cli/cards/answers/verify " in l)
            script = VERIFY[verify]
            return self._send(200, script[min(n, len(script)) - 1])
        return self._send(200, {"ok": True})
    def do_GET(self):
        self._handle()
    def do_POST(self):
        self._handle()
srv = HTTPServer(("127.0.0.1", 0), H)
with open(work + "/port", "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
for _ in $(seq 1 50); do
    [ -s "$WORK/port" ] && break
    sleep 0.1
done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon never wrote its port" >&2; exit 1; }
PORT_NUM="$(cat "$WORK/port")"
export HOME="$WORK/home"
mkdir -p "$HOME/.k2" "$WORK/proj"
echo "$PORT_NUM" >"$HOME/.k2/heartbeat.port"
echo owner-token-for-test >"$HOME/.k2/heartbeat.token"
cd "$WORK/proj"

run() {
    : >"$REQ_LOG"
    set +e
    OUT="$("$K2" "$@" </dev/null 2>"$WORK/err")"
    RC=$?
    set -e
    ERR="$(cat "$WORK/err")"
}

show() { printf '%s\n' "$1" | sed 's/^/      | /' >&2; }
rc_is() { [ "$RC" -eq "$2" ] && ok "$1: exit $2" || { bad "$1: exit $RC (want $2)"; show "$OUT"; show "$ERR"; }; }
out_has() { case "$OUT" in *"$2"*) ok "$1: says \"$2\"" ;; *) bad "$1: stdout lacks \"$2\""; show "$OUT"; show "$ERR" ;; esac; }
out_lacks() { case "$OUT" in *"$2"*) bad "$1: stdout has \"$2\""; show "$OUT" ;; *) ok "$1: no \"$2\"" ;; esac; }
err_has() { case "$ERR" in *"$2"*) ok "$1: stderr says \"$2\"" ;; *) bad "$1: stderr lacks \"$2\""; show "$ERR" ;; esac; }
sent() { if grep -Eq -- "$2" "$REQ_LOG"; then ok "$1: sent $2"; else bad "$1: never sent $2"; sed 's/^/      | /' "$REQ_LOG" >&2; fi; }
not_sent() { if grep -Eq -- "$2" "$REQ_LOG"; then bad "$1: sent $2"; sed 's/^/      | /' "$REQ_LOG" >&2; else ok "$1: did not send $2"; fi; }
only_probe() {
    if grep -qvE '^GET /cli/permission/enabled ' "$REQ_LOG"; then
        bad "$1: sent more than the probe:"; sed 's/^/      | /' "$REQ_LOG" >&2
    else
        ok "$1: sent nothing but the probe"
    fi
}

echo "== tiers off, admin cards on: today's bytes =="
mode off on ok
run permission --help
BASE="$OUT"
rc_is "help" 0
out_lacks "help" "Two kinds of card"
only_probe "help"
run permission general status
rc_is "general status" 2
err_has "general status" "Error: unknown k2 permission command: general"
not_sent "general status" '/cli/cards/'
run permission answers
rc_is "answers" 2
err_has "answers" "Error: unknown k2 permission command: answers"
run permission agent billing general on
rc_is "agent general" 2
err_has "agent general" "Usage: k2 permission agent <workspace> on|off"
not_sent "agent general" '/cli/agent-access/set'

echo "== tiers off, admin cards off: the family is off (0.46.20: it says so) =="
mode off off ok
run permission general on
rc_is "general on" 3
err_has "general on" "Error: permission cards are off on this server"
not_sent "general on" '^POST '

echo "== tiers on, admin cards on =="
mode on on ok
run permission --help
rc_is "help" 0
case "$OUT" in "$BASE"*) ok "help: today's page first" ;; *) bad "help: today's page is not its start"; show "$OUT" ;; esac
out_has "help" "Two kinds of card"
out_has "help" "k2 permission general on|off|status"
out_has "help" "k2 permission answers verify"
out_lacks "help" "tamper-proof"
only_probe "help"
# `beta --help` runs no probe (the k5 binary sends nothing either), and the
# help never sends a request of its own: today's help, no tier lines.
run permission beta on --help
out_lacks "beta --help" "Two kinds of card"
only_probe "beta --help"

run permission general on
rc_is "general on" 0
sent "general on" '^POST /cli/settings/update  \{"generalCards":true\}$'
out_has "general on" "Agents can ask their person: on."
run permission general off
sent "general off" '^POST /cli/settings/update  \{"generalCards":false\}$'
run permission general status
rc_is "general status" 0
sent "general status" '^GET /cli/cards/agents '
out_has "general status" "Agents can ask their person (this server): on"
out_has "general status" "Can ask its person"
not_sent "general status" '/cli/settings/update'

run permission agent billing general off
rc_is "agent general off" 0
sent "agent general off" '^POST /cli/agent-access/set .*"toggle": "general_cards", "value": false'
out_has "agent general off" "billing can ask its person: off."
run permission agent billing admin on
sent "agent admin on" '^POST /cli/agent-access/set .*"toggle": "permission_cards", "value": true'
run permission agent billing on
sent "agent on (today's form)" '^POST /cli/agent-access/set .*"toggle": "permission_cards", "value": true'
run permission agent billing general maybe
rc_is "agent general maybe" 2

run permission answers
rc_is "answers" 0
sent "answers" '^GET /cli/cards/answers after_seq=0&limit=500 '
out_has "answers" "compute.use"
out_has "answers" "dana"
out_has "answers" "waiting_list/desktop"
run permission answers --tier admin --tail 1 --json
rc_is "answers --json" 0
sent "answers --tier" 'tier=admin'
printf '%s' "$OUT" | python3 -c 'import json,sys; v=json.load(sys.stdin); assert [r["row_id"] for r in v["rows"]] == ["ca_2"], v' \
    && ok "answers --json: the admin row only" || bad "answers --json: not the admin row only"
run permission answers --tier weird
rc_is "answers --tier weird" 2

run permission answers verify
rc_is "verify ok" 0
out_has "verify ok" "The record checks out: 2 rows"
out_has "verify ok" "1 later row is self-reported"
mode on on resume
run permission answers verify
rc_is "verify resume" 0
sent "verify resume" '^GET /cli/cards/answers/verify after_seq=1 '
mode on on broken
run permission answers verify
rc_is "verify broken" 1
out_has "verify broken" "BROKEN at row 2"
mode on on refuse
run permission answers
rc_is "answers refused" 3
err_has "answers refused" "cards_people_only"

echo "== tiers on, admin cards off: the tier verbs still work =="
mode on off ok
run permission general on
rc_is "general on" 0
sent "general on" '^POST /cli/settings/update  \{"generalCards":true\}$'
not_sent "general on" '^(GET|POST) /cli/permission/(request|status|list|pending|agents)'
run permission answers
rc_is "answers" 0
out_has "answers" "compute.use"
run permission agent billing general on
rc_is "agent general on" 0
sent "agent general on" '"toggle": "general_cards", "value": true'
run permission request compute.use --why x
rc_is "request (admin off)" 3
err_has "request (admin off)" "Error: permission cards are off on this server"
run permission agent billing admin on
rc_is "agent admin on (admin off)" 3
err_has "agent admin on (admin off)" "Error: permission cards are off on this server"

echo "== inside a K2 terminal: people only =="
mode on on ok
set +e
OUT="$(K2_PORT="$PORT_NUM" K2_HOOK_TOKEN=passport-test "$K2" permission general on </dev/null 2>"$WORK/err")"
RC=$?
set -e
ERR="$(cat "$WORK/err")"
rc_is "agent general on" 3
err_has "agent general on" "person_only"

echo ""
echo "permission_tiers: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
