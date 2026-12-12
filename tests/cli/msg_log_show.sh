#!/usr/bin/env bash
# 0.47.5: `k2 msg log` and `k2 msg show` (read-only, this workspace's own
# messages):
#   - log sends GET /cli/msg/log with only the filters given, in order, and
#     prints one line per message (id, time, dir, state, other side,
#     summary), "No messages." when none, and a hint when older ones match;
#   - show sends GET /cli/msg/show?id=…, prints the daemon's view rows and
#     then the text;
#   - --json prints the daemon's answer as JSON;
#   - not found exits 4, refused exits 3, a bad filter exits 2 (the
#     daemon's usage), and a word the verb doesn't take exits 2 with
#     nothing sent; --help prints the usage and sends nothing;
#   - `k2 msg -- log "text"` still sends to a workspace named log.
#
# No real daemon: a stub HTTP server records each request. HOME is
# sandboxed. Never touches the real ~/.k2.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }

pass=0
fail=0
assert_eq() {
    if [ "$2" = "$3" ]; then echo "  PASS: $1"; pass=$((pass + 1))
    else echo "  FAIL: $1 (got=$(printf %q "$2") want=$(printf %q "$3"))" >&2; fail=$((fail + 1)); fi
}
assert_contains() {
    if <<<"$2" grep -Fq -- "$3"; then echo "  PASS: $1"; pass=$((pass + 1))
    else echo "  FAIL: $1 (missing $(printf %q "$3") in $(printf %q "$2"))" >&2; fail=$((fail + 1)); fi
}

WORK="$(mktemp -d -t k2-msg-log-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then kill "$STUB_PID" 2>/dev/null || true; wait "$STUB_PID" 2>/dev/null || true; fi
    rm -rf "$WORK"
}
trap cleanup EXIT

export HOME="$WORK/home"
mkdir -p "$HOME/.k2" "$WORK/ws"
LOG="$WORK/requests.jsonl"
: >"$LOG"

cat >"$WORK/stub.py" <<'PY'
import json, os
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlsplit, parse_qs

LOG = os.environ["LOG"]
ROWS = [
    {"id": "m_AAAAAAAAA1", "time": "2026-12-11 16:06:13Z", "dir": "out", "state": "typed_in_busy",
     "peer": "ops", "summary": "Need a review of hold/x"},
    {"id": "m_AAAAAAAAA2", "time": "2026-12-11 16:05:02Z", "dir": "in", "state": "typed_in",
     "peer": "ada::box.example", "summary": ""},
]

class H(BaseHTTPRequestHandler):
    def _send(self, code, body):
        raw = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _handle(self, body_bytes=b""):
        u = urlsplit(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query, keep_blank_values=True).items()}
        if body_bytes:
            q.update({k: v[0] for k, v in parse_qs(body_bytes.decode(), keep_blank_values=True).items()})
        with open(LOG, "a") as f:
            f.write(json.dumps({"path": u.path, "q": q}) + "\n")
        if u.path == "/cli/msg/log":
            if q.get("workspace") == "other":
                self._send(403, {"ok": False, "error": {"code": "forbidden", "hint": "an agent reads its own workspace's messages only"}})
            elif q.get("since") == "soon":
                self._send(400, {"ok": False, "error": {"code": "usage", "hint": "--since takes a UTC time"}})
            elif q.get("with") == "nobody":
                self._send(200, {"ok": True, "items": [], "more": False})
            elif q.get("with") == "pane":
                # The agent pane's hold states (written from 0.47.6).
                self._send(200, {"ok": True, "more": False, "items": [
                    {"id": "m_AAAAAAAAB%d" % i, "time": "2026-12-11 17:00:0%dZ" % i, "dir": "out", "state": st,
                     "peer": "ops", "summary": ""}
                    for i, st in enumerate(["held_in_pane", "waiting_in_turn", "accepted", "refused", "later_state", "held_at_prompt"])]})
            else:
                self._send(200, {"ok": True, "items": ROWS, "more": q.get("limit") == "2"})
        elif u.path == "/cli/msg/show":
            if q.get("id") == "m_AAAAAAAAA1":
                self._send(200, {"ok": True, "id": "m_AAAAAAAAA1", "state": "typed_in_busy",
                                 "view": [["id", "m_AAAAAAAAA1"], ["state", "typed_in_busy: queued by its CLI"],
                                          ["session", "sess-1"], ["attempts", "1"]],
                                 "text": "Can you review hold/x?\nSecond line"})
            else:
                self._send(404, {"ok": False, "error": {"code": "not_found", "hint": "no message %s to or from this workspace" % q.get("id")}})
        elif u.path == "/cli/workspace/msg":
            self._send(200, {"success": True, "target_session_id": "s", "attempts": 1, "reason": None, "hint": None})
        else:
            self._send(200, {})

    def do_GET(self):
        self._handle()

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        self._handle(self.rfile.read(n))

    def log_message(self, *_a):
        pass

HTTPServer(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
PY

PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
echo "$PORT" >"$HOME/.k2/heartbeat.port"
echo "fake-token" >"$HOME/.k2/heartbeat.token"
chmod 600 "$HOME/.k2/heartbeat.token"
LOG="$LOG" PORT="$PORT" python3 "$WORK/stub.py" &
STUB_PID=$!
up=0
for _i in $(seq 1 40); do
    if curl -s -o /dev/null --connect-timeout 1 "http://127.0.0.1:${PORT}/cli/x"; then up=1; break; fi
    sleep 0.05
done
[ "$up" = "1" ] || { echo "FAIL: stub server did not start" >&2; exit 1; }

run_k2() {
    env -u K2_HOOK_SOCK -u K2SO_HOOK_SOCK -u K2SO_PORT -u K2SO_HOOK_TOKEN -u K2SO_PROJECT_PATH \
        -u K2_CELL -u K2_PRIMARY -u K2_SESSION_ID -u K2_PANE_ID -u K2_TAB_ID \
        HOME="$HOME" K2_HOST=127.0.0.1 K2_PORT="$PORT" K2_HOOK_TOKEN="fake-token" \
        K2_PROJECT_PATH="$WORK/ws" \
        "$K2_CLI" "$@"
}
# The query keys of the last request to $1, sorted, and one value.
keys_for() {
    grep "\"path\": \"$1\"" "$LOG" | tail -n 1 | python3 -c 'import json,sys; print(",".join(sorted(json.loads(sys.stdin.read())["q"])))'
}
last_for() {
    grep "\"path\": \"$1\"" "$LOG" | tail -n 1 | python3 -c 'import json,sys; d=json.loads(sys.stdin.read())["q"]; k=sys.argv[1]; print(d[k] if k in d else "<absent>")' "$2"
}
count_for() {
    grep -c "\"path\": \"$1\"" "$LOG" || true
}
run_rc() {
    set +e
    OUT="$(run_k2 "$@" 2>"$WORK/err")"
    RC=$?
    set -e
    ERR="$(cat "$WORK/err")"
}

echo "== msg log: one line each, newest first =="
run_rc msg log
assert_eq "log exit" "$RC" "0"
assert_eq "only the folder is sent" "$(keys_for /cli/msg/log)" "project"
assert_eq "the rows" "$OUT" "m_AAAAAAAAA1  2026-12-11 16:06:13Z  out   typed_in_busy  ops  Need a review of hold/x
m_AAAAAAAAA2  2026-12-11 16:05:02Z  in    typed_in       ada::box.example"

echo "== msg log: the filters ride as given =="
run_rc msg log --with ops --since 2026-12-11T16:00:00Z --dir in --limit 2 --workspace ws1
assert_eq "filters exit" "$RC" "0"
assert_eq "every filter is sent" "$(keys_for /cli/msg/log)" "dir,limit,project,since,with,workspace"
for kv in with=ops since=2026-12-11T16:00:00Z dir=in limit=2 workspace=ws1; do
    assert_eq "sent ${kv%%=*}" "$(last_for /cli/msg/log "${kv%%=*}")" "${kv#*=}"
done
assert_contains "older ones hint" "$OUT" "Older ones match too: --limit N (up to 500) or --since <time>."

echo "== msg log: none =="
run_rc msg log --with nobody
assert_eq "none exit" "$RC" "0"
assert_eq "none line" "$OUT" "No messages."

echo "== msg log --json =="
run_rc msg log --json
assert_eq "json exit" "$RC" "0"
assert_eq "json is the answer" "$(printf '%s' "$OUT" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d["items"][0]["id"], d["items"][0]["state"])')" "m_AAAAAAAAA1 typed_in_busy"

echo "== msg log: refusals =="
run_rc msg log --workspace other
assert_eq "another workspace: exit 3" "$RC" "3"
assert_eq "refusal line" "$ERR" "Error: forbidden: an agent reads its own workspace's messages only"
run_rc msg log --since soon
assert_eq "bad time: exit 2" "$RC" "2"
assert_contains "bad time line" "$ERR" "Error: usage: --since takes a UTC time"
before="$(count_for /cli/msg/log)"
run_rc msg log ops
assert_eq "stray word: exit 2" "$RC" "2"
assert_contains "stray word line" "$ERR" "msg log: unknown word 'ops'"
run_rc msg log --since
assert_eq "missing value: exit 2" "$RC" "2"
assert_contains "missing value line" "$ERR" "msg log: --since needs a value"
run_rc msg log --help
assert_eq "help exit" "$RC" "0"
assert_contains "help usage" "$OUT" "msg log [--with <workspace|agent::host>] [--since <time>] [--dir in|out] [--limit N] [--json]"
assert_contains "help states" "$OUT" "typed_in_busy"
assert_eq "nothing sent for usage lines or help" "$(count_for /cli/msg/log)" "$before"

echo "== msg show: the view, then the text =="
run_rc msg show m_AAAAAAAAA1
assert_eq "show exit" "$RC" "0"
assert_eq "show sends the id" "$(last_for /cli/msg/show id)" "m_AAAAAAAAA1"
assert_eq "show output" "$OUT" "id        m_AAAAAAAAA1
state     typed_in_busy: queued by its CLI
session   sess-1
attempts  1

Can you review hold/x?
Second line"
run_rc msg show --json m_AAAAAAAAA1
assert_eq "show --json" "$(printf '%s' "$OUT" | python3 -c 'import json,sys; print(json.load(sys.stdin)["text"].splitlines()[0])')" "Can you review hold/x?"

echo "== msg show: missing, and usage =="
run_rc msg show m_NOSUCHMSG0
assert_eq "missing: exit 4" "$RC" "4"
assert_eq "missing line" "$ERR" "Error: not_found: no message m_NOSUCHMSG0 to or from this workspace"
before="$(count_for /cli/msg/show)"
run_rc msg show
assert_eq "no id: exit 2" "$RC" "2"
assert_contains "no id line" "$ERR" "msg show <m_…> [--json]  (the id in [from … · m_…], or from"
run_rc msg show a b
assert_eq "two ids: exit 2" "$RC" "2"
run_rc msg show a -x
assert_eq "a flag: exit 2" "$RC" "2"
assert_contains "a flag line" "$ERR" "(unknown flag -x)"
assert_eq "nothing sent for usage lines" "$(count_for /cli/msg/show)" "$before"

echo "== msg log: the agent pane's hold states read as plain words =="
run_rc msg log --with pane
assert_eq "pane exit" "$RC" "0"
assert_eq "pane rows" "$OUT" "m_AAAAAAAAB0  2026-12-11 17:00:00Z  out   held in the agent's pane  ops
m_AAAAAAAAB1  2026-12-11 17:00:01Z  out   waiting for the agent's turn  ops
m_AAAAAAAAB2  2026-12-11 17:00:02Z  out   accepted by the agent  ops
m_AAAAAAAAB3  2026-12-11 17:00:03Z  out   refused by the agent  ops
m_AAAAAAAAB4  2026-12-11 17:00:04Z  out   later_state    ops
m_AAAAAAAAB5  2026-12-11 17:00:05Z  out   waiting for a permission prompt to be answered  ops"

echo "== a workspace named log is still reachable after -- =="
run_rc msg --from tester -- log "hello there"
assert_eq "send exit" "$RC" "0"
assert_eq "sent to the workspace named log" "$(last_for /cli/workspace/msg workspace)" "log"

echo
echo "msg_log_show: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
