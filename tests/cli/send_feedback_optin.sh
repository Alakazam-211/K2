#!/usr/bin/env bash
# k2 send-feedback and the agent opt-in (0.46.17): the flags, the bodies they
# send, the read, and how the daemon's refusals map to exit codes.
#
#   * settings --agents off|cli|all (on = cli), --attach, --agent-diagnostics,
#     --enabled: each one's exact POST body; --attach with
#     --agent-diagnostics is a usage error before any request;
#   * a daemon older than 0.46.17 (no agentsAsked or attachParts): --agents
#     cli|all and --attach say it needs the update, exit 1, no POST; on and
#     off still work, with the old bodies;
#   * the plain read: what agents report, who answered and when (or "not
#     asked yet"), each part on or off; --json is the daemon's answer;
#   * send --scope cli|platform and --command: the body; --scope cli without
#     --command, a --command with a new line and a bad --scope are usage
#     errors (exit 2) before any request;
#   * the daemon's refusals: agents_off and scope_off exit 3 with the closing
#     line; command_required, bad_command and bad_scope exit 2;
#   * list and show print a row's scope; a row without one is as before;
#   * replies (0.46.19): the page (ticket, status, what was sent, each reply,
#     new ones, Still happening), --unread asks for unread only, --json is
#     the answer, --mark-read POSTs exactly the unread ids shown (and nothing
#     when none is unread), a stray word asks nothing; send --follows puts
#     follows in the body;
#   * 0.46.20: replies shows statuses and answers and offers the way on;
#     list and show print the makers' news; reply posts {id, text} (a word
#     or stdin), --json is the answer, a closed one exits 3, every usage
#     mistake exits 2 before any request, and reply --help never acts;
#   * the product name this part prints is the brand file's.
#
# The verbs here are bash in the k5 front too (send-feedback falls through).
# help, study and setup agent-reports, which k5 answers itself, are in
# send_feedback_optin_native.sh.
#
# Hermetic: a throwaway HOME, every K2_*/K2SO_*/K5_* var unset, a python
# stub daemon on loopback that logs every request. No real daemon.
#
#   bash tests/cli/send_feedback_optin.sh      (fails loudly on any miss)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

for v in $(env | grep -E '^(K2|K2SO|K5)_' | grep -v '^K5_CLI_UNDER_TEST=' | cut -d= -f1); do unset "$v"; done

SANDBOX="$(mktemp -d /tmp/k2sfo-XXXXXX)"
SANDBOX="$(cd "$SANDBOX" && pwd -P)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$SANDBOX"
}
trap cleanup EXIT

# The stub. $MODE: the settings the GET answers (new-off, new-on, old).
# $REFUSE: what POST send answers (ok, or a refusal code). Every request is
# logged as one line: METHOD PATH BODY.
cat > "$SANDBOX/stub.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlparse

LOG, PORTF, MODE, REFUSE = sys.argv[1:5]
PARTS = [
    {"id": "computer", "label": "Computer size and free space"},
    {"id": "k2-state", "label": "The names of settings that are on, and counts"},
    {"id": "agent-tools", "label": "Which AI tools are installed"},
    {"id": "recent-errors", "label": "Failure-looking lines from the last 24 hours"},
    {"id": "log-tail", "label": "The end of K2's log"},
]
COMMON = {"rememberDiagnostics": False, "canEdit": True, "canSend": True,
          "endpoint": "https://feedback.example.test", "contactAddress": "", "pending": 0,
          "service": {}, "ok": True}

def settings(mode):
    if mode == "old":
        v = {"enabled": True, "agents": True, "agentDiagnostics": False}
    elif mode == "new-on":
        v = {"enabled": True, "agents": True, "agentPlatform": True, "agentAttach": ["computer", "log-tail"],
             "agentDiagnostics": True, "agentScopes": ["cli", "platform"], "agentsAsked": True,
             "agentsAskedAt": 1763538000000, "agentsAskedBy": "owner", "attachParts": PARTS}
    else:
        v = {"enabled": True, "agents": False, "agentPlatform": False, "agentAttach": [],
             "agentDiagnostics": False, "agentScopes": [], "agentsAsked": False,
             "agentsAskedAt": None, "agentsAskedBy": None, "attachParts": PARTS}
    v.update(COMMON)
    return v

CANT = {"requestable": False, "where": "a person does this, in Settings"}
REFUSALS = {
    "agents_off": (403, {"ok": False, "error": "agents_off", "message": "Agents don't report K2 problems on this server: a person hasn't allowed it.", "permission": CANT}),
    "scope_off": (403, {"ok": False, "error": "scope_off", "message": "On this server agents report only K2 CLI problems (--scope cli, with the command you ran).", "permission": dict(CANT, feedback=True)}),
    "command_required": (400, {"ok": False, "error": "command_required", "message": "A cli report names the command you ran."}),
    "bad_command": (400, {"ok": False, "error": "bad_command", "message": "command is the one line you ran, at most 1000 bytes."}),
    "bad_scope": (400, {"ok": False, "error": "bad_scope", "message": "scope is cli or platform."}),
}

ROW = {"id": "pf_aaaaaaaaaaaaaaaaaaaaaa", "state": "sent", "category": "bug", "text": "help says --json",
       "createdAt": 1763538000000, "sentAt": 1763538001000, "remoteId": "r1", "sender": "agent in acme",
       "senderKind": "agent", "client": "cli", "mine": True, "scope": "cli"}
ROW2 = dict(ROW, id="pf_bbbbbbbbbbbbbbbbbbbbbb", text="a person's note", senderKind="person", scope=None)
REPLIES = {"ok": True, "unread": 1, "tickets": [{
    "ticketId": "t-1", "clientId": ROW["id"], "status": "fixed", "statusLine": "Fixed in 0.46.21", "closed": True,
    "canReply": False, "unread": 1,
    "feedback": {"id": ROW["id"], "text": "help says --json"},
    "replies": [
        {"replyId": "r-0", "kind": "reply", "createdAt": 1763538000000, "author": "Ada", "text": "Looking.", "status": "need_more_info", "statusLine": "Needs more from you", "unread": False},
        {"replyId": "r-1", "kind": "status", "createdAt": 1763538060000, "author": None, "text": None, "status": "fixed", "statusLine": "Fixed in 0.46.21", "unread": True},
    ],
    "answers": [
        {"messageId": "pfm_1", "createdAt": 1763538030000, "text": "0.46.20 on macOS\nevery time", "state": "sent"},
    ]}]}
# 0.46.20: the makers' news on list and show (ROW2: an open one that asks).
ROW2.update({"statusLine": "Needs more from you", "replyCount": 1, "unreadReplies": 1, "canReply": True,
             "closed": False, "ticketId": "t-2", "news": [
                 {"kind": "reply", "at": 1763538100000, "author": "Staff", "text": "Which version?", "unread": True},
                 {"kind": "answer", "at": 1763538200000, "author": "the owner", "text": "0.46.20", "state": "queued"},
                 {"kind": "status", "at": 1763538300000, "statusLine": "Needs more from you"}]})
REPLY_OK = {"ok": True, "id": ROW2["id"], "messageId": "pfm_cccccccccccccccccccccc", "state": "queued",
            "message": "Saved on this server; your answer goes to them as soon as it can."}

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a):
        pass
    def reply(self, status, obj):
        body = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)
    def handle_any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode("utf-8", "replace") if n else ""
        path = urlparse(self.path).path
        with open(LOG, "a") as f:
            f.write("%s %s %s\n" % (self.command, path, body))
        mode = open(MODE).read().strip()
        if path == "/cli/product-feedback/settings":
            return self.reply(200, settings(mode))
        if path == "/cli/product-feedback/send":
            r = open(REFUSE).read().strip()
            if r in REFUSALS:
                return self.reply(*REFUSALS[r])
            return self.reply(200, {"ok": True, "id": ROW["id"], "state": "queued"})
        if path == "/cli/product-feedback/show":
            q = urlparse(self.path).query
            return self.reply(200, {"ok": True, "item": ROW2 if ROW2["id"] in q else ROW})
        if path == "/cli/product-feedback/list":
            return self.reply(200, {"ok": True, "items": [ROW, ROW2], "all": False})
        if path == "/cli/product-feedback/replies":
            # unread=1: nothing unread here, so the page says so.
            if "unread=1" in urlparse(self.path).query:
                return self.reply(200, {"ok": True, "unread": 0, "tickets": []})
            if mode == "replies-read":
                read = json.loads(json.dumps(REPLIES))
                for r in read["tickets"][0]["replies"]:
                    r["unread"] = False
                return self.reply(200, read)
            return self.reply(200, REPLIES)
        if path == "/cli/product-feedback/replies/read":
            return self.reply(200, {"ok": True, "marked": 1, "unread": 0})
        if path == "/cli/product-feedback/reply":
            if mode == "reply-closed":
                return self.reply(409, {"ok": False, "error": "ticket_closed", "message": "Closed. If it still happens, send new feedback with --follows t-1."})
            return self.reply(200, REPLY_OK)
        return self.reply(404, {"ok": False, "error": "not_found", "message": "no such route in the stub: " + path})
    do_GET = handle_any
    do_POST = handle_any

srv = HTTPServer(("127.0.0.1", 0), H)
with open(PORTF, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PY

LOG="$SANDBOX/requests.log"
MODE="$SANDBOX/mode"
REFUSE="$SANDBOX/refuse"
: > "$LOG"
echo new-off > "$MODE"
echo ok > "$REFUSE"
python3 -I "$SANDBOX/stub.py" "$LOG" "$SANDBOX/port" "$MODE" "$REFUSE" &
STUB_PID=$!
for _ in $(seq 1 50); do [ -s "$SANDBOX/port" ] && break; sleep 0.1; done
[ -s "$SANDBOX/port" ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }
PORT="$(cat "$SANDBOX/port")"

# A person in a terminal outside K2: the owner credential on disk.
export HOME="$SANDBOX/home"
mkdir -p "$HOME/.k2" "$SANDBOX/ws"
echo "$PORT" > "$HOME/.k2/heartbeat.port"
echo owner-optin > "$HOME/.k2/heartbeat.token"
cd "$SANDBOX/ws"

pass=0
fail=0
ok() { pass=$((pass + 1)); }
bad() { echo "  FAIL: $*" >&2; fail=$((fail + 1)); }

# run <who> <args…>: who = person (owner token) | agent (a session passport
# over TCP). Sets OUT, ERR, RC; the request log starts empty.
run() {
    local who="$1"; shift
    : > "$LOG"
    set +e
    case "$who" in
        person) TZ=UTC "$K2" "$@" </dev/null >"$SANDBOX/out" 2>"$SANDBOX/err"; RC=$? ;;
        agent) TZ=UTC K2_PORT="$PORT" K2_HOOK_TOKEN=passport-optin "$K2" "$@" </dev/null >"$SANDBOX/out" 2>"$SANDBOX/err"; RC=$? ;;
    esac
    set -e
    OUT="$(cat "$SANDBOX/out")"
    ERR="$(cat "$SANDBOX/err")"
}

# The requests the last run made to one path, as "METHOD BODY" lines.
reqs() { awk -v p="$1" '$2 == p { print $1 " " substr($0, length($1) + length($2) + 3) }' "$LOG"; }
want_rc() { [ "$RC" = "$1" ] && ok || bad "$2: exit $RC, want $1 (stderr: $ERR)"; }
want_has() { case "$2" in *"$3"*) ok ;; *) bad "$1: missing $(printf %q "$3") in: $2" ;; esac; }
want_not() { case "$2" in *"$3"*) bad "$1: unexpected $(printf %q "$3") in: $2" ;; *) ok ;; esac; }
want_eq() { [ "$2" = "$3" ] && ok || bad "$1: got $(printf %q "$2"), want $(printf %q "$3")"; }
no_requests() { [ ! -s "$LOG" ] && ok || bad "$1: made requests: $(cat "$LOG")"; }
last_err_line() { printf '%s\n' "$ERR" | sed -e '/^$/d' | tail -1; }
S=/cli/product-feedback/settings

echo "== settings: each flag's body =="
run person send-feedback settings --agents off
want_rc 0 "--agents off"
want_eq "--agents off: one POST, agents false, nothing else" "$(reqs $S)" 'POST {"agents": false}'
run person send-feedback settings --agents cli
want_rc 0 "--agents cli"
want_eq "--agents cli: the version read, then agents on and platform off" "$(reqs $S)" "$(printf '%s\n%s' 'GET ' 'POST {"agents": true, "agentPlatform": false}')"
run person send-feedback settings --agents all
want_eq "--agents all: both on" "$(reqs $S | tail -1)" 'POST {"agents": true, "agentPlatform": true}'
run person send-feedback settings --agents on
want_eq "--agents on is cli on a new server" "$(reqs $S | tail -1)" 'POST {"agents": true, "agentPlatform": false}'
run person send-feedback settings --attach computer,log-tail
want_rc 0 "--attach ids"
want_eq "--attach ids: as typed" "$(reqs $S | tail -1)" 'POST {"agentAttach": "computer,log-tail"}'
run person send-feedback settings --attach none
want_eq "--attach none" "$(reqs $S | tail -1)" 'POST {"agentAttach": "none"}'
run person send-feedback settings --agents cli --attach all
want_eq "--agents cli --attach all: one write" "$(reqs $S | tail -1)" 'POST {"agents": true, "agentPlatform": false, "agentAttach": "all"}'
run person send-feedback settings --agent-diagnostics on
want_eq "--agent-diagnostics on: the older switch, no version read" "$(reqs $S)" 'POST {"agentDiagnostics": true}'
run person send-feedback settings --enabled off
want_eq "--enabled off" "$(reqs $S)" 'POST {"enabled": false}'

echo "== settings: usage mistakes ask nothing =="
run person send-feedback settings --attach computer --agent-diagnostics on
want_rc 2 "--attach with --agent-diagnostics"
want_has "--attach with --agent-diagnostics says not both" "$ERR" "not both"
no_requests "--attach with --agent-diagnostics"
run person send-feedback settings --agents sometimes
want_rc 2 "--agents sometimes"
want_has "--agents sometimes names the words" "$ERR" "off, cli or all"
no_requests "--agents sometimes"
run person send-feedback settings --attach ""
want_rc 2 "--attach with nothing"
no_requests "--attach with nothing"

echo "== settings: an older server =="
echo old > "$MODE"
for flags in "--agents cli" "--agents all" "--attach computer"; do
    # shellcheck disable=SC2086
    run person send-feedback settings $flags
    want_rc 1 "old server: $flags"
    want_eq "old server: $flags says it needs the update, in one line" "$ERR" \
        "This server's K2 is older: --agents cli|all and --attach need its update (k2 update). Nothing was changed."
    want_eq "old server: $flags reads the version and writes nothing" "$(reqs $S)" 'GET '
done
run person send-feedback settings --agents on
want_rc 0 "old server: --agents on"
want_eq "old server: --agents on is the old body" "$(reqs $S | tail -1)" 'POST {"agents": true}'
run person send-feedback settings --agents off
want_eq "old server: --agents off" "$(reqs $S)" 'POST {"agents": false}'
run person send-feedback settings
want_has "old server: the read keeps the old lines" "$OUT" "  agents:             on"
want_has "old server: the read keeps the old lines" "$OUT" "  agent diagnostics:  off"
want_not "old server: no opt-in lines" "$OUT" "answered:"

echo "== settings: the read =="
echo new-off > "$MODE"
run person send-feedback settings
want_rc 0 "read, not asked"
want_eq "read, not asked: the agent lines" "$(printf '%s\n' "$OUT" | sed -n '2,10p')" "  enabled:            on
  agents report:      nothing (off)
  answered:           not asked yet
  agents may attach:  (the versions always go)
    off  computer       Computer size and free space
    off  k2-state       The names of settings that are on, and counts
    off  agent-tools    Which AI tools are installed
    off  recent-errors  Failure-looking lines from the last 24 hours
    off  log-tail       The end of K2's log"
echo new-on > "$MODE"
run person send-feedback settings
want_has "read, answered: anything" "$OUT" "  agents report:      anything about K2"
want_has "read, answered: who and when" "$OUT" "  answered:           by the owner, 2025-11-19 07:40"
want_has "read, answered: a part on" "$OUT" "    on   computer       Computer size and free space"
want_has "read, answered: a part off" "$OUT" "    off  k2-state       The names of settings that are on, and counts"
want_has "read, answered: the last part on" "$OUT" "    on   log-tail       The end of K2's log"
run person send-feedback settings --json
want_rc 0 "read --json"
python3 - "$OUT" <<'PY' && ok || bad "settings --json is not the daemon's answer: $OUT"
import json, sys
v = json.loads(sys.argv[1])
assert v["agentsAskedBy"] == "owner" and v["agentAttach"] == ["computer", "log-tail"] and len(v["attachParts"]) == 5, v
PY

echo "== send: --scope and --command =="
run agent send-feedback "help says --json, the command refuses it" --scope cli --command "k2 msg list --json"
want_rc 0 "send --scope cli --command"
python3 - "$(reqs /cli/product-feedback/send)" <<'PY' && ok || bad "send body: $(reqs /cli/product-feedback/send)"
import json, sys
line = sys.argv[1]
assert line.startswith("POST "), line
b = json.loads(line[5:])
assert b["scope"] == "cli" and b["command"] == "k2 msg list --json" and b["text"].startswith("help says"), b
PY
run agent send-feedback "the Garden is slow" --scope platform
python3 - "$(reqs /cli/product-feedback/send)" <<'PY' && ok || bad "send --scope platform body: $(reqs /cli/product-feedback/send)"
import json, sys
b = json.loads(sys.argv[1][5:])
assert b["scope"] == "platform" and "command" not in b, b
PY
run person send-feedback "a person's note"
python3 - "$(reqs /cli/product-feedback/send)" <<'PY' && ok || bad "a person's send has no scope: $(reqs /cli/product-feedback/send)"
import json, sys
b = json.loads(sys.argv[1][5:])
assert "scope" not in b and "command" not in b, b
PY

echo "== send: usage mistakes ask nothing =="
run agent send-feedback "x" --scope cli
want_rc 2 "--scope cli without --command"
want_has "--scope cli without --command says so" "$ERR" "--command"
no_requests "--scope cli without --command"
run agent send-feedback "x" --scope cli --command "k2 a
k2 b"
want_rc 2 "--command with a new line"
want_has "--command with a new line says one line" "$ERR" "one line"
no_requests "--command with a new line"
run agent send-feedback "x" --scope everything
want_rc 2 "--scope everything"
no_requests "--scope everything"
run agent send-feedback "x" --scope cli --command "   "
want_rc 2 "--command blank"
no_requests "--command blank"

echo "== send: the daemon's refusals =="
# 0.46.18: the no-card feedback line follows the daemon's "feedback" flag
# (set while agents may report). agents_off: none, so an agent a person
# hasn't allowed is never pointed at send-feedback; scope_off (agents may
# report CLI problems): the line closes the refusal.
NO_CARD_FEEDBACK='If you think this should be possible, tell the K2 team: k2 send-feedback "<what you were trying to do>"'
for code in agents_off scope_off; do
    echo "$code" > "$REFUSE"
    run agent send-feedback "x" --scope platform
    want_rc 3 "$code"
    want_has "$code: the code on stderr" "$ERR" "\"error\": \"$code\""
    if [ "$code" = agents_off ]; then
        want_eq "$code: the closing line last" "$(last_err_line)" "It can't be requested."
        want_not "$code: no feedback line while agents may not report" "$ERR" "send-feedback \"<what"
    else
        want_eq "$code: the closing lines last" "$(printf '%s\n' "$ERR" | sed -e '/^$/d' | tail -2)" "It can't be requested."$'\n'"$NO_CARD_FEEDBACK"
    fi
done
for code in command_required bad_command bad_scope; do
    echo "$code" > "$REFUSE"
    run agent send-feedback "x" --scope cli --command "k2 msg list"
    want_rc 2 "$code"
    want_has "$code: the code on stderr" "$ERR" "\"error\": \"$code\""
done
echo ok > "$REFUSE"

echo "== list and show: the scope =="
run agent send-feedback list
want_rc 0 "list"
want_has "list: a row with a scope says it" "$OUT" "help says --json  (scope cli)"
row2="$(printf '%s\n' "$OUT" | grep pf_bbbb)"
want_not "list: a row without a scope is as before" "$row2" "scope"
run agent send-feedback show pf_aaaaaaaaaaaaaaaaaaaaaa
want_has "show: the scope line" "$OUT" "  scope:    cli"
run agent send-feedback show pf_bbbbbbbbbbbbbbbbbbbbbb
want_not "show: no scope line without one" "$OUT" "scope:"

echo "== replies =="
R=/cli/product-feedback/replies
run person send-feedback replies
want_rc 0 "replies"
want_eq "replies: the page" "$OUT" "t-1  Fixed in 0.46.21  your feedback pf_aaaaaaaaaaaaaaaaaaaaaa  (1 unread)
  you wrote: help says --json
  2025-11-19 07:40  Ada
    Looking.
  2025-11-19 07:41  status: Fixed in 0.46.21  (new)
  2025-11-19 07:40  you answered (sent)
    0.46.20 on macOS
    every time
  Still happening? k2 send-feedback \"<what you see now>\" --follows t-1"
want_eq "replies: one GET, nothing marked" "$(reqs $R; reqs $R/read)" "GET "
run person send-feedback replies --unread
want_rc 0 "replies --unread"
want_eq "replies --unread: the stub saw unread=1" "$OUT" "No unread replies from the K2 team."
run person send-feedback replies --json
want_rc 0 "replies --json"
python3 - "$OUT" <<'PY' && ok || bad "replies --json is the daemon's answer: $OUT"
import json, sys
v = json.loads(sys.argv[1])
assert v["tickets"][0]["ticketId"] == "t-1" and v["unread"] == 1
PY
run person send-feedback replies --mark-read
want_rc 0 "replies --mark-read"
want_eq "replies --mark-read: the unread one shown, by id" "$(reqs $R/read)" 'POST {"replyIds": ["r-1"]}'
echo replies-read > "$MODE"
run person send-feedback replies --mark-read
want_rc 0 "replies --mark-read, nothing unread"
want_eq "replies --mark-read, nothing unread: no POST" "$(reqs $R/read)" ""
echo new-off > "$MODE"
run agent send-feedback replies --mark-read
want_rc 0 "replies --mark-read as an agent"
want_eq "replies --mark-read as an agent: the same POST" "$(reqs $R/read)" 'POST {"replyIds": ["r-1"]}'
run person send-feedback replies all
want_rc 2 "replies: a stray word"
no_requests "replies: a stray word"
want_has "replies: a stray word names the usage" "$ERR" "send-feedback replies [--unread] [--mark-read] [--json]"
run person send-feedback "still broken" --follows t-1
want_rc 0 "send --follows"
python3 - "$(reqs /cli/product-feedback/send)" <<'PY' && ok || bad "send --follows: $(reqs /cli/product-feedback/send)"
import json, sys
b = json.loads(sys.argv[1].split(" ", 1)[1])
assert b["follows"] == "t-1" and b["text"] == "still broken", b
PY
run person send-feedback "still broken" --follows
want_rc 2 "send --follows with no ticket"
no_requests "send --follows with no ticket"

echo "== list and show: the makers' news (0.46.20) =="
run person send-feedback list
want_rc 0 "list with news"
want_has "list: the status by itself" "$OUT" "pf_bbbbbbbbbbbbbbbbbbbbbb  sent      bug    2025-11-19 07:40  a person's note
    status: Needs more from you
    replies: 1  (1 new)"
want_not "list: no status line without news" "$(printf '%s\n' "$OUT" | head -1)" "status:"
run person send-feedback show pf_bbbbbbbbbbbbbbbbbbbbbb
want_rc 0 "show with news"
want_has "show: the news, oldest first, and how to answer" "$OUT" "Status: Needs more from you
  2025-11-19 07:41  Staff  (new)
    Which version?
  2025-11-19 07:43  answer from the owner (queued)
    0.46.20
  2025-11-19 07:45  status: Needs more from you
Answer it: k2 send-feedback reply pf_bbbbbbbbbbbbbbbbbbbbbb \"<your answer>\""
run person send-feedback show pf_aaaaaaaaaaaaaaaaaaaaaa
want_not "show: no news, no status block" "$OUT" "Status:"

echo "== reply (0.46.20) =="
P=/cli/product-feedback/reply
# covers: send-feedback reply
run person send-feedback reply pf_bbbbbbbbbbbbbbbbbbbbbb "0.46.20 on macOS, é"
want_rc 0 "reply"
python3 - "$(reqs $P)" <<'PY' && ok || bad "reply: the body: $(reqs $P)"
import json, sys
method, body = sys.argv[1].split(" ", 1)
assert method == "POST", method
assert json.loads(body) == {"id": "pf_bbbbbbbbbbbbbbbbbbbbbb", "text": "0.46.20 on macOS, é"}, body
assert "\\u00e9" in body, "json.dumps: ASCII only"
PY
want_eq "reply: the line" "$OUT" "Saved on this server; your answer goes to them as soon as it can. (pfm_cccccccccccccccccccccc)
  Check it with: k2 send-feedback show pf_bbbbbbbbbbbbbbbbbbbbbb"
run agent send-feedback reply --json pf_bbbbbbbbbbbbbbbbbbbbbb "more"
want_rc 0 "reply --json as an agent"
python3 - "$OUT" <<'PY' && ok || bad "reply --json is the daemon's answer: $OUT"
import json, sys
v = json.loads(sys.argv[1])
assert v["messageId"] == "pfm_cccccccccccccccccccccc" and v["state"] == "queued", v
PY
set +e
printf 'line one\nline two\n' | TZ=UTC "$K2" send-feedback reply pf_bbbbbbbbbbbbbbbbbbbbbb - >"$SANDBOX/out" 2>"$SANDBOX/err"; RC=$?
set -e
want_rc 0 "reply from stdin"
want_eq "reply from stdin: the text as typed" "$(reqs $P | tail -1)" 'POST {"id": "pf_bbbbbbbbbbbbbbbbbbbbbb", "text": "line one\nline two"}'
echo reply-closed > "$MODE"
run person send-feedback reply pf_aaaaaaaaaaaaaaaaaaaaaa "thanks"
want_rc 3 "reply to a closed one"
want_has "reply to a closed one: the daemon's line" "$ERR" "ticket_closed"
echo new-off > "$MODE"
for words in "reply" "reply pf_bbbbbbbbbbbbbbbbbbbbbb" "reply pf_bbbbbbbbbbbbbbbbbbbbbb a b" "reply pf_bbbbbbbbbbbbbbbbbbbbbb --bogus"; do
    # shellcheck disable=SC2086
    run person send-feedback $words
    want_rc 2 "$words: a usage mistake"
    no_requests "$words"
    want_has "$words: the usage line" "$ERR" 'usage: k2 send-feedback reply <id> "<text>" (or - for stdin) [--json]'
done
run person send-feedback reply pf_bbbbbbbbbbbbbbbbbbbbbb "   "
want_rc 2 "reply: blank text"
no_requests "reply: blank text"
run person send-feedback reply --help
want_rc 0 "reply --help"
no_requests "reply --help never acts"
want_has "reply --help: the help page" "$OUT" 'k2 send-feedback reply <id> "<text>" [--json]'

echo "== the product name is the brand file's =="
brand="$(sed -n 's/^product = "\(.*\)"$/\1/p' "$PROJECT_ROOT/brand/k2/brand.toml")"
cli_name="$(sed -n 's/^_SF_PRODUCT="\(.*\)"$/\1/p' "$PROJECT_ROOT/cli/src/send-feedback.sh")"
[ -n "$brand" ] && ok || bad "no product name in brand/k2/brand.toml"
want_eq "_SF_PRODUCT is brand/k2/brand.toml's product" "$cli_name" "$brand"

echo
echo "send_feedback_optin: $pass passed, $fail failed"
[ "$fail" = 0 ]
