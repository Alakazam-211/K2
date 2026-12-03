#!/usr/bin/env bash
# In a session, `k2 agent hire` acts as the agent: every request carries the
# session's passport, never the owner token from disk (0.46.17).
#
# `agent hire` is an Open verb, so inside a K2 terminal the CLI's Open-verb
# rule reads the owner token from disk. In a session (the K2_HOOK_SOCK
# marker) the hire sends the passport on every request instead, and only to
# the routes a passport may use: the hire core (POST /cli/agents/hire, which
# also takes the name, the --agent preset as typed and catalog context),
# project membership, connections, the agent's own messages and the App
# handover. The daemon resolves the preset (id, label or command word), so
# a label goes as typed and a preset it doesn't have is its usage refusal,
# exit 2. A step only the owner's routes take (--mode other than custom,
# --enabled, --color, --focus-group none, a --context path, --launch with no
# template, --context with a template) is refused before anything is sent,
# as is a session with no passport. With "Let this agent hire agents"
# off, the hire core's refusal ends with its card line. A refusal of the
# hire itself (here: a folder the agent didn't hire) ends the run cleanly:
# exit 3, nothing sent after it. Outside a session the owner token is sent
# to the same routes as before. In and out of a session, the hire core's own
# done steps count as a change ("changed": true), and a session hire with a
# catalog --context and no --agent finishes.
# 0.47.1: the hire covers placing the agent it made, so --focus-group
# <group> (the shared list, then the assign by the core's new id) and
# --home-group <group> (the person's Home groups, then the add by path)
# ride the passport too, and a dry run without them ends with the line to
# ask the person which (the focus group only while focus groups are on).
#
# Nothing is installed: the daemon is a stub that logs each request's
# method, path, query, body, Bearer header and transport, and answers a
# passport only on the routes the real daemon admits one on. The CLI runs
# with a clean environment (`env -i`, a temp HOME whose .k2 holds a
# readable owner token), so it can only reach the stub.
# Run with: bash tests/cli/agent_hire_session_passport.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }
PY="$(command -v python3)" || { echo "FAIL: python3 is required for the stub daemon" >&2; exit 1; }

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
assert_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }
assert_contains() { case "$2" in *"$3"*) ok "$1" ;; *) bad "$1 (no $(printf %q "$3") in $(printf %q "$2"))" ;; esac; }
assert_lacks() { case "$2" in *"$3"*) bad "$1 ($(printf %q "$3") found in $(printf %q "$2"))" ;; *) ok "$1" ;; esac; }

WORK="$(mktemp -d -t k2-hire-passport-XXXXXX)"
STUB_PID=""
# A Unix socket path must be short (about 100 bytes): its own folder.
SOCK_DIR="$(mktemp -d /tmp/k2hp-XXXXXX)"
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK" "$SOCK_DIR"
}
trap cleanup EXIT

OWNER="owner-tok-5e7a10"
PASSPORT="sess77.passport3c9f"
PRESET_ID="b0a1c2d3-e4f5-6789-abcd-ef0123456002"
LOG_FILE="$WORK/requests"
MODE_FILE="$WORK/stub-mode"
SOCK="$SOCK_DIR/cell.sock"
EXISTING="$WORK/hired-by-someone-else"

cat >"$WORK/stub.py" <<'PY'
import json, os, socketserver, threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

LOG_FILE = os.environ["LOG_FILE"]
MODE_FILE = os.environ["MODE_FILE"]
OWNER = os.environ["OWNER"]
PASSPORT = os.environ["PASSPORT"]
EXISTING = os.environ["EXISTING"]
WS_PATH = os.environ["WS_PATH"]
REFUSED = '{"error":"Invalid or missing auth token"}'
# The hire's routes a passport is admitted on (session_token.rs
# is_agent_verb). Any other route answers a passport the daemon's 403.
AGENT_ROUTES = {"/cli/agents/hire", "/cli/connections", "/cli/workspace/msg", "/cli/app/handover",
                "/cli/project-group/show", "/cli/project-group/add-member",
                # 0.47.1: the shared list (a TCP read), the assign and the
                # Home groups (the daemon checks the hire record).
                "/cli/focus-groups/list", "/cli/focus-groups/assign",
                "/cli/agents/home-groups", "/cli/agents/home-groups/add"}
ASK = 'k2 permission request agents.hire --why "<what you need it for>"'

def mode():
    try:
        return open(MODE_FILE).read().strip()
    except OSError:
        return ""

def hire(who, body):
    if who == "agent" and mode() in ("switch-off", "switch-off-old"):
        # The hint names the command and the product: the server's own are
        # zz and Globex Desk; its template beside it (white-label C5),
        # unless the daemon is older (switch-off-old).
        t = "Ask your human to turn on 'Let this agent hire agents' (or run {cli} agent access set ws1 agents_hire on as the owner, from outside {product})."
        e = {"code": "hire_off", "hint": t.replace("{cli}", "zz").replace("{product}", "Globex Desk")}
        if mode() == "switch-off":
            e["hintTemplate"] = t
        return 403, {"ok": False, "error": e, "permission": {"action": "agents.hire", "command": ASK}}
    if who == "agent" and body.get("path") == EXISTING:
        return 403, {"ok": False, "error": {"code": "not_your_hire", "hint": "that folder is a workspace this agent didn't hire"}}
    if body.get("preset") == "No Such Tool":
        return 400, {"ok": False, "error": {"code": "usage",
                     "hint": "preset No Such Tool no longer exists on this server; pick one of: claude (b0a1c2d3-e4f5-6789-abcd-ef0123456001)"}}
    if body.get("dryRun") and not body.get("template"):
        out = {"ok": True, "dryRun": True, "hire": "allowed"}
        if body.get("preset") == "Cursor Agent":
            out["preset"] = "b0a1c2d3-e4f5-6789-abcd-ef0123456006"
        return 200, out
    if body.get("template"):
        launch = body.get("launch") is True
        return 200, {"ok": True, "path": body.get("path"), "id": "w_tpl", "changed": True, "created": True,
                     "rows": [{"step": "role", "status": "done", "target": "ROLE.md"}],
                     "template": {"id": "general", "version": "1"}, "permissions": {}, "questions": [],
                     "helloDelivered": launch, "onboardQueued": launch and bool(body.get("onboard"))}
    steps = [{"step": "create-dir", "status": "done"}, {"step": "register-workspace", "status": "done"},
             {"step": "write-persona", "status": "done"}]
    if body.get("name"):
        steps.append({"step": "set-name", "status": "done"})
    if body.get("preset"):
        steps.append({"step": "set-default-agent", "status": "done"})
    return 200, {"ok": True, "path": body.get("path"), "id": "w_new", "changed": True, "created": True, "steps": steps}

def answer(path, method, query, who, body):
    if path == "/cli/agents/hire" and method == "POST":
        return hire(who, body)
    if path == "/cli/project-group/show":
        return 200, {"ok": True, "id": "g_ops", "name": "Ops", "members": []}
    if path == "/cli/project-group/add-member":
        return 200, {"ok": True, "becamePoc": True}
    if path == "/cli/connections":
        if "action=resolve" in query:
            return 200, {"ok": True, "kind": "local", "path": "/srv/peer"}
        # An add names the workspace whose connection it is (0.47.5): the
        # one `project=` named. The daemon before it made a passport's add
        # the agent's own and named none (connect-old); connect-own names
        # the agent's own; connect-refused is the 0.47.5 daemon's refusal
        # of a workspace the agent didn't hire.
        made = (parse_qs(query).get("project") or [""])[0]
        if mode() == "connect-refused":
            return 403, {"ok": False, "error": {"code": "own_workspace_only",
                         "hint": "an agent changes the connections of its own workspace or of an agent it hired"}}
        if mode() == "connect-old":
            return 200, {"ok": True, "success": True}
        if mode() == "connect-own":
            made = WS_PATH
        return 200, {"ok": True, "success": True, "workspace": {"path": made}}
    if path == "/cli/workspace/msg":
        return 200, {"success": True}
    if path == "/cli/focus-groups/list":
        return 200, [{"id": "f_labs", "name": "Alakazam Labs"}, {"id": "f_ops", "name": "Ops"}]
    if path == "/cli/focus-groups/assign":
        return 200, {"ok": True}
    if path == "/cli/agents/home-groups" and method == "GET":
        return 200, {"ok": True, "person": "owner", "focusGroupsOn": mode() != "fg-off",
                     "groups": [{"id": "h_work", "name": "Work"}, {"id": "h_home", "name": "Home"}]}
    if path == "/cli/agents/home-groups/add" and method == "POST":
        return 200, {"ok": True, "changed": True, "group": {"id": body.get("group"), "name": "Work"},
                     "workspace": "scout"}
    if path == "/cli/presets/list":
        return 200, [{"id": "b0a1c2d3-e4f5-6789-abcd-ef0123456006", "label": "Cursor Agent", "command": "cursor-agent", "enabled": True},
                     {"id": "b0a1c2d3-e4f5-6789-abcd-ef0123456002", "label": "Codex", "command": "codex --yolo", "enabled": True}]
    if path == "/cli/agent/conf":
        return 404, {"error": {"code": "not_found", "hint": "no agent there"}}
    if path == "/cli/workspace/set":
        return 200, {"ok": True, "actions": [{"field": "agent_mode", "status": "skipped"}]}
    if path in ("/cli/workspace/set-agent-display-name", "/cli/workspace/ensure-canonical-session"):
        return 200, {"success": True, "session_id": "s-1"}
    return 404, {"error": "route not found"}

def handler(via):
    class H(BaseHTTPRequestHandler):
        def _send(self, code, obj):
            data = (obj if isinstance(obj, str) else json.dumps(obj)).encode()
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def _answer(self, method, raw):
            u = urlsplit(self.path)
            auth = self.headers.get("Authorization")
            with open(LOG_FILE, "a") as f:
                f.write(json.dumps({"via": via, "method": method, "path": u.path, "query": u.query, "auth": auth,
                                    "body": raw.decode("utf-8", "replace")}) + "\n")
            if u.path == "/boot-status":
                return self._send(200, {"view": "full", "phase": "ready", "features": ["send-once"]})
            if auth == "Bearer " + PASSPORT:
                who = "agent"
            elif via == "tcp" and auth == "Bearer " + OWNER:
                who = "owner"
            else:
                return self._send(403, REFUSED)
            if who == "agent" and u.path not in AGENT_ROUTES:
                return self._send(403, REFUSED)
            try:
                body = json.loads(raw) if raw else {}
            except ValueError:
                body = {}
            code, obj = answer(u.path, method, u.query, who, body if isinstance(body, dict) else {})
            return self._send(code, obj)

        def do_GET(self):
            self._answer("GET", b"")

        def do_POST(self):
            n = int(self.headers.get("Content-Length") or 0)
            self._answer("POST", self.rfile.read(n))

        def log_message(self, *_a):
            pass
    return H

class U(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True
    def get_request(self):
        conn, _ = super().get_request()
        return conn, ("uds", 0)

class T(socketserver.ThreadingMixIn, HTTPServer):
    daemon_threads = True

u = U(os.environ["SOCK_PATH"], handler("uds"))
threading.Thread(target=u.serve_forever, daemon=True).start()
T(("127.0.0.1", int(os.environ["PORT"])), handler("tcp")).serve_forever()
PY

WS="$WORK/ws"
mkdir -p "$WS/.k2" "$EXISTING"
PORT="$("$PY" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
: >"$LOG_FILE"
: >"$MODE_FILE"
LOG_FILE="$LOG_FILE" MODE_FILE="$MODE_FILE" PORT="$PORT" SOCK_PATH="$SOCK" OWNER="$OWNER" PASSPORT="$PASSPORT" \
    EXISTING="$EXISTING" WS_PATH="$WORK/ws" "$PY" "$WORK/stub.py" &
STUB_PID=$!
up=0
for _i in $(seq 1 50); do
    if [ -S "$SOCK" ] && curl -s --connect-timeout 1 -o /dev/null "http://127.0.0.1:${PORT}/boot-status"; then up=1; break; fi
    sleep 0.1
done
[ "$up" = 1 ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }

# The owner token on disk, readable, as in a K2 terminal on the owner's box.
FAKE_HOME="$WORK/home"
mkdir -p "$FAKE_HOME/.k2"
printf '%s' "$OWNER" >"$FAKE_HOME/.k2/heartbeat.token"
chmod 600 "$FAKE_HOME/.k2/heartbeat.token"
printf '%s' "$PORT" >"$FAKE_HOME/.k2/heartbeat.port"

SESSION=(K2_HOOK_SOCK="$SOCK" K2_HOOK_TOKEN="$PASSPORT")

run() { # env words..., then --, then the k2 args
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    : >"$LOG_FILE"
    set +e
    out="$(cd "$WS" && env -i PATH="/usr/bin:/bin" HOME="$FAKE_HOME" K2_HOME="$FAKE_HOME/.k2" \
        K2_PROJECT_PATH="$WS" ${envs[@]+"${envs[@]}"} "$K2_CLI" "$@" 2>"$WORK/err" </dev/null)"
    rc=$?
    err="$(cat "$WORK/err")"
    set -e
}
# field <name>: that field of every logged /cli/ request, one per line.
field() {
    "$PY" -c 'import json, sys
for line in open(sys.argv[1]):
    r = json.loads(line)
    if r.get("path", "").startswith("/cli/"):
        print(r.get(sys.argv[2]))' "$LOG_FILE" "$1"
}
# body_of <path>: the JSON body of the first logged request to that path.
body_of() {
    "$PY" -c 'import json, sys
for line in open(sys.argv[1]):
    r = json.loads(line)
    if r.get("path") == sys.argv[2]:
        print(r.get("body")); break' "$LOG_FILE" "$1"
}
query_of() {
    "$PY" -c 'import json, sys
for line in open(sys.argv[1]):
    r = json.loads(line)
    if r.get("path") == sys.argv[2]:
        print(r.get("query")); break' "$LOG_FILE" "$1"
}
requests() { grep -c '"path": "/cli/' "$LOG_FILE" || true; }
owner_never_sent() { # label
    if grep -Fq -- "$OWNER" "$LOG_FILE"; then
        bad "$1: the owner token was sent ($(grep -F -- "$OWNER" "$LOG_FILE" | head -n 1))"
    else
        ok "$1: the owner token is in no header, query or body"
    fi
}
all_passport() { # label
    local a others
    others="$(field auth | grep -vxF "Bearer $PASSPORT" || true)"
    a="$(field auth | grep -cxF "Bearer $PASSPORT" || true)"
    if [ -z "$others" ] && [ "$a" -gt 0 ]; then
        ok "$1: every request ($a) carried the passport"
    else
        bad "$1: a request without the passport: $(printf %q "$others")"
    fi
}
OWNER_ROUTES="/cli/agent/conf /cli/presets/list /cli/context/layers /cli/context/add /cli/projects/list /cli/projects/update /cli/workspace/set /cli/workspace/set-agent-display-name /cli/workspace/ensure-canonical-session"
no_owner_routes() { # label
    local p hit=""
    for p in $OWNER_ROUTES; do
        if field path | grep -qxF "$p"; then hit="$hit $p"; fi
    done
    if [ -z "$hit" ]; then ok "$1: no request to an owner-only route"; else bad "$1: owner-only routes asked:$hit"; fi
}

echo "== in a session: the whole hire rides the passport =="
run "${SESSION[@]}" -- agent hire "$WORK/scout" --name "Scout Two" --agent "$PRESET_ID" \
    --context wiki:hygiene --project Ops --connect peer --onboard "welcome aboard" --db-access off --json
assert_eq "session hire: exit 0 ($err)" "$rc" "0"
owner_never_sent "session hire"
all_passport "session hire"
no_owner_routes "session hire"
core="$(body_of /cli/agents/hire)"
assert_eq "session hire: the core gets the name" "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1]).get("name"))' "$core")" "Scout Two"
assert_eq "session hire: the core gets the exact preset id" "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1]).get("preset"))' "$core")" "$PRESET_ID"
assert_eq "session hire: the core gets the catalog context" "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1]).get("context"))' "$core")" "['wiki:hygiene']"
paths="$(field path | tr '\n' ' ')"
assert_contains "session hire: project membership asked" "$paths" "/cli/project-group/add-member"
assert_contains "session hire: the connection asked" "$(field query | tr '\n' ' ')" "action=add"
mq="$(query_of /cli/workspace/msg)"
assert_contains "session hire: the onboard message is the agent's own" "$mq" "from=ws"
assert_lacks "session hire: the onboard message is not from the owner" "$mq" "from=owner"
for s in set-name set-default-agent seed-context join-project connect onboard; do
    st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(",".join(a["status"] for a in d["actions"] if a["step"]==sys.argv[2]))' "$out" "$s")"
    assert_eq "session hire: step $s" "$st" "done"
done
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print([a["step"] for a in d["actions"] if a["step"] in ("set-mode","launch")])' "$out")"
assert_eq "session hire: no mode write and no launch route" "$st" "[]"
# The connection is the hire's: the add names the hired folder (0.47.5).
cq="$("$PY" -c 'import json, sys
from urllib.parse import parse_qs
for line in open(sys.argv[1]):
    r = json.loads(line)
    if r.get("path") == "/cli/connections" and "action=add" in r.get("query", ""):
        print(parse_qs(r["query"])["project"][0]); break' "$LOG_FILE")"
assert_eq "session hire: the add is for the hired folder" "$cq" "$WORK/scout"

# connect_status: the connect step's "status code" from the JSON in $out.
connect_status() {
    "$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(" ".join("%s %s" % (a["status"], (a.get("error") or {}).get("code", "-")) for a in d["actions"] if a["step"]=="connect"))' "$out"
}

echo "== in a session: the connect line names the hired agent =="
run "${SESSION[@]}" -- agent hire "$WORK/scout-text" --name "Scout Text" --connect peer
assert_eq "connect line: exit 0 ($err)" "$rc" "0"
assert_contains "connect line: done, for the hired agent" "$out" "connect: Scout Text to peer (bidirectional)"
case "$(printf '%s\n' "$out" | grep 'connect: ' | sed 's/^ *//')" in
    "[done]"*) ok "connect line: [done]" ;;
    *) bad "connect line: not [done]: $(printf %q "$out")" ;;
esac

echo "== in a session: a connection made for the agent's own workspace is a failure =="
# The 0.46.17 to 0.47.4 daemon made a passport's add the agent's own and
# named no workspace: the hire printed [done] and the new agent had no
# connection. The CLI now fails that step, naming whose it was.
for m in connect-old connect-own; do
    printf '%s' "$m" >"$MODE_FILE"
    run "${SESSION[@]}" -- agent hire "$WORK/scout-$m" --name "Scout Old" --connect peer --json
    : >"$MODE_FILE"
    assert_eq "$m: exit 1" "$rc" "1"
    assert_eq "$m: the connect step failed" "$(connect_status)" "failed wrong_workspace"
    hint="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print([a for a in d["actions"] if a["step"]=="connect"][0]["error"]["hint"])' "$out")"
    assert_contains "$m: the hint names the hired agent and the fix" "$hint" "not for Scout Old, which can't use it; from Scout Old, run: k2 connections add peer"
done
assert_contains "connect-own: the hint names whose it was" "$hint" "made for $WORK/ws,"
printf 'connect-old' >"$MODE_FILE"
run "${SESSION[@]}" -- agent hire "$WORK/scout-old-text" --name "Scout Old" --connect peer
: >"$MODE_FILE"
assert_eq "connect-old, text: exit 1" "$rc" "1"
cline="$(printf '%s\n' "$out" | grep 'connect: ' | sed 's/^ *//')"
case "$cline" in
    "[FAILED]"*"connect: Scout Old to peer (bidirectional)  (wrong_workspace: "*) ok "connect-old, text: the FAILED connect line" ;;
    *) bad "connect-old, text: want a FAILED connect line, got $(printf %q "$cline")" ;;
esac
assert_lacks "connect-old, text: no [done] connect line" "$cline" "[done]"
assert_contains "connect-old, text: says it was this agent's own" "$out$err" "made for this agent's own workspace"

echo "== in a session: the daemon's refusal of a workspace the agent didn't hire =="
printf 'connect-refused' >"$MODE_FILE"
run "${SESSION[@]}" -- agent hire "$WORK/scout-refused" --name "Scout R" --connect peer --json
: >"$MODE_FILE"
assert_eq "connect refused: exit 3" "$rc" "3"
assert_eq "connect refused: the connect step failed" "$(connect_status)" "failed own_workspace_only"

echo "== in a session: catalog --context with no --agent =="
# The core's own done steps and the stacked context both count as a change.
# (A regression here read the last core step, which is None with no --agent:
# a TypeError.)
run "${SESSION[@]}" -- agent hire "$WORK/scribe" --name Scribe --context wiki:hygiene --json
assert_eq "context, no --agent: exit 0 ($err)" "$rc" "0"
assert_lacks "context, no --agent: no traceback" "$err" "Traceback"
owner_never_sent "context, no --agent"
all_passport "context, no --agent"
assert_eq "context, no --agent: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
core="$(body_of /cli/agents/hire)"
assert_eq "context, no --agent: the core gets the context and no preset" \
    "$("$PY" -c 'import json,sys; b=json.loads(sys.argv[1]); print(b.get("context"), b.get("preset"), b.get("name"))' "$core")" "['wiki:hygiene'] None Scribe"
assert_eq "context, no --agent: ok and changed" \
    "$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(d["ok"], d["changed"])' "$out")" "True True"
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(",".join("%s=%s" % (a["step"], a["status"]) for a in d["actions"] if a["step"] in ("create-dir","register-workspace","set-name","set-default-agent","seed-context")))' "$out")"
assert_eq "context, no --agent: steps" "$st" "create-dir=done,register-workspace=done,set-name=done,seed-context=done"
run "${SESSION[@]}" -- agent hire "$WORK/scribe2" --name Scribe --context wiki:hygiene
assert_eq "context, no --agent, text: exit 0 ($err)" "$rc" "0"
assert_lacks "context, no --agent, text: no traceback" "$err" "Traceback"
assert_contains "context, no --agent, text: the context line" "$out" "[done]         context: catalog wiki:hygiene"
last="$(printf '%s\n' "$out" | tail -n 1)"
case "$last" in
    "Scribe: "*" change(s) applied.") ok "context, no --agent, text: changes applied ($last)" ;;
    *) bad "context, no --agent, text: last line $(printf %q "$last")" ;;
esac

echo "== in a session: a template hire's launch and onboard are the hire core's =="
run "${SESSION[@]}" -- agent hire "$WORK/writer" --template worker --name Quill --launch --onboard "hi there" --json
assert_eq "template hire: exit 0 ($err)" "$rc" "0"
owner_never_sent "template hire"
all_passport "template hire"
no_owner_routes "template hire"
assert_eq "template hire: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
core="$(body_of /cli/agents/hire)"
assert_eq "template hire: launch and onboard in the core body" \
    "$("$PY" -c 'import json,sys; b=json.loads(sys.argv[1]); print(b.get("launch"), b.get("onboard"), b.get("name"))' "$core")" "True hi there Quill"
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(",".join("%s=%s" % (a["step"], a["status"]) for a in d["actions"] if a["step"] in ("launch","hello","onboard","set-name")))' "$out")"
assert_eq "template hire: steps" "$st" "set-name=done,launch=done,hello=done,onboard=done"

echo "== in a session: a dry run asks the hire core with the passport =="
run "${SESSION[@]}" -- agent hire "$WORK/dry" --name Dry --dry-run --json
assert_eq "dry run: exit 0 ($err)" "$rc" "0"
owner_never_sent "dry run"
all_passport "dry run"
assert_eq "dry run: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
assert_eq "dry run: the core is asked a dry run" "$(body_of /cli/agents/hire)" '{"dryRun": true}'

echo "== in a session: a person's steps are refused, nothing sent =="
REFUSALS=(
    "--mode manager|--mode manager"
    "--enabled false|--enabled"
    "--color #112233|--color"
    "--focus-group None|--focus-group None"
    "--context ./notes/brief.md|--context ./notes/brief.md (a path)"
    "--launch|--launch (with no --template)"
    "--template worker --context wiki:hygiene|--context wiki:hygiene (with --template)"
)
for row in "${REFUSALS[@]}"; do
    flags="${row%%|*}"
    named="${row#*|}"
    # shellcheck disable=SC2086
    run "${SESSION[@]}" -- agent hire "$WORK/refused" $flags
    assert_eq "refused $flags: exit 3" "$rc" "3"
    assert_eq "refused $flags: no request" "$(requests)" "0"
    assert_contains "refused $flags: names the step" "$err" "these steps are a person's: $named. Nothing was sent."
    assert_contains "refused $flags: where a person does it" "$err" "Settings → Workspaces / Agents → the agent"
done

echo "== in a session: the hire places what it made (0.47.1) =="
run "${SESSION[@]}" -- agent hire "$WORK/placed" --name Placed --focus-group "alakazam" --home-group work --json
assert_eq "placed: exit 0 ($err)" "$rc" "0"
owner_never_sent "placed"
all_passport "placed"
no_owner_routes "placed"
assert_eq "placed: the requests, in order" "$(field path | tr '\n' ' ')" \
    "/cli/focus-groups/list /cli/agents/home-groups /cli/agents/hire /cli/focus-groups/assign /cli/agents/home-groups/add "
assert_eq "placed: the assign names the core's new id" "$(body_of /cli/focus-groups/assign)" '{"projectId": "w_new", "focusGroupId": "f_labs"}'
assert_eq "placed: the Home group add names the folder and the group's id" "$(body_of /cli/agents/home-groups/add)" \
    "{\"workspace\": \"$WORK/placed\", \"group\": \"h_work\"}"
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(",".join("%s=%s:%s" % (a["step"], a["status"], a["group"]) for a in d["actions"] if a["step"] in ("assign-focus-group","place-home-group")))' "$out")"
assert_eq "placed: both steps done" "$st" "assign-focus-group=done:Alakazam Labs,place-home-group=done:Work"
run "${SESSION[@]}" -- agent hire "$WORK/placed2" --name Placed --home-group nope
assert_eq "unknown Home group: exit 4" "$rc" "4"
assert_eq "unknown Home group: nothing hired" "$(field path | tr '\n' ' ')" "/cli/agents/home-groups "
assert_contains "unknown Home group: names the groups" "$err" "no Home group matches 'nope': there are Work, Home (ask your person which)"

echo "== a dry run says what to ask the person first (0.47.1) =="
run "${SESSION[@]}" -- agent hire "$WORK/dryask" --name Dry --dry-run
assert_eq "dry ask: exit 0 ($err)" "$rc" "0"
assert_contains "dry ask: the line (focus groups not known)" "$out" \
    "  ask your person: which focus group (if focus groups are on) and which Home group? Then --focus-group <group> --home-group <group>."
run "${SESSION[@]}" -- agent hire "$WORK/dryask" --name Dry --dry-run --json
assert_eq "dry ask, JSON: ask" "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1]).get("ask"))' "$out")" "['focus-group', 'home-group']"
run "${SESSION[@]}" -- agent hire "$WORK/dryask" --name Dry --dry-run --focus-group Ops
assert_contains "dry ask, focus given: only the Home group" "$out" "  ask your person: which Home group? Then --home-group <group>."
printf 'fg-off' >"$MODE_FILE"
run "${SESSION[@]}" -- agent hire "$WORK/dryask" --name Dry --dry-run --home-group Work --json
assert_eq "dry ask, focus groups off, Home given: nothing to ask" \
    "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1]).get("ask"))' "$out")" "None"
: >"$MODE_FILE"
run "${SESSION[@]}" -- agent hire "$WORK/placed3" --name Placed --home-group Work
assert_lacks "a real hire: no ask line" "$out" "ask your person"

echo "== in a session: --agent goes to the hire core as typed =="
run "${SESSION[@]}" -- agent hire "$WORK/labelled" --agent "Cursor Agent" --json
assert_eq "preset label: exit 0 ($err)" "$rc" "0"
owner_never_sent "preset label"
all_passport "preset label"
no_owner_routes "preset label"
assert_eq "preset label: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
assert_eq "preset label: the core gets the label as typed" \
    "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1]).get("preset"))' "$(body_of /cli/agents/hire)")" "Cursor Agent"
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(",".join(a["status"] for a in d["actions"] if a["step"]=="set-default-agent"))' "$out")"
assert_eq "preset label: step set-default-agent" "$st" "done"
run "${SESSION[@]}" -- agent hire "$WORK/nosuch" --agent "No Such Tool" --onboard "hi"
assert_eq "unknown preset: exit 2, the daemon's usage" "$rc" "2"
owner_never_sent "unknown preset"
assert_eq "unknown preset: only the hire core asked, nothing after" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
assert_contains "unknown preset: the daemon's list" "$err" "preset No Such Tool no longer exists on this server; pick one of: claude ("
real_err="$err"

echo "== in a session: a dry run checks --agent as the hire does =="
run "${SESSION[@]}" -- agent hire "$WORK/drylabel" --agent "Cursor Agent" --dry-run --json
assert_eq "dry label: exit 0 ($err)" "$rc" "0"
all_passport "dry label"
assert_eq "dry label: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
assert_eq "dry label: the core is asked with the label" "$(body_of /cli/agents/hire)" '{"dryRun": true, "preset": "Cursor Agent"}'
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(" ".join("%s|%s|%s" % (a["status"], a["label"], a["preset"]) for a in d["actions"] if a["step"]=="set-default-agent"))' "$out")"
assert_eq "dry label: the plan shows the resolved id" "$st" "pending|Cursor Agent|b0a1c2d3-e4f5-6789-abcd-ef0123456006"
run "${SESSION[@]}" -- agent hire "$WORK/nosuch" --agent "No Such Tool" --dry-run
assert_eq "dry unknown preset: exit 2, as the hire" "$rc" "2"
assert_eq "dry unknown preset: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
assert_eq "dry unknown preset: the hire's own error line" "$(printf '%s\n' "$err" | tail -n 1)" "$(printf '%s\n' "$real_err" | tail -n 1)"

echo "== in a session with no passport: nothing sent =="
run K2_HOOK_SOCK="$SOCK" -- agent hire "$WORK/nopass" --name Nope
assert_eq "no passport: exit 3" "$rc" "3"
assert_eq "no passport: no request" "$(requests)" "0"
owner_never_sent "no passport"
assert_contains "no passport: says so" "$err" "this session has no passport, so nothing was sent."

echo "== in a session, hiring off: the card line =="
printf 'switch-off' >"$MODE_FILE"
run "${SESSION[@]}" -- agent hire "$WORK/off" --name Off
: >"$MODE_FILE"
assert_eq "hiring off: exit 3" "$rc" "3"
owner_never_sent "hiring off"
all_passport "hiring off"
assert_eq "hiring off: only the hire core asked" "$(field path | sort -u | tr '\n' ' ')" "/cli/agents/hire "
assert_contains "hiring off: the refusal" "$err" "hire_off"
assert_eq "hiring off: the card line, last" "$(printf '%s\n' "$err" | tail -n 1)" 'Ask with: k2 permission request agents.hire --why "<what you need it for>"'
assert_contains "hiring off: the hint with this CLI's names" "$err" "(or run k2 agent access set ws1 agents_hire on as the owner, from outside K2)."
assert_lacks "hiring off: not the server's command" "$err" "zz agent"
assert_lacks "hiring off: not the server's product" "$err" "Globex Desk"
printf 'switch-off-old' >"$MODE_FILE"
run "${SESSION[@]}" -- agent hire "$WORK/off" --name Off
: >"$MODE_FILE"
assert_eq "hiring off, no template: exit 3" "$rc" "3"
assert_contains "hiring off, no template: the hint as sent" "$err" "(or run zz agent access set ws1 agents_hire on as the owner, from outside Globex Desk)."

echo "== in a session: the daemon refuses a folder the agent didn't hire =="
run "${SESSION[@]}" -- agent hire "$EXISTING" --name Taken --onboard "hello"
assert_eq "not its hire: exit 3" "$rc" "3"
owner_never_sent "not its hire"
all_passport "not its hire"
assert_eq "not its hire: nothing sent after the refusal" "$(field path | tr '\n' ' ')" "/cli/agents/hire "
assert_contains "not its hire: the daemon's words" "$err" "that folder is a workspace this agent didn't hire"
assert_contains "not its hire: the code" "$err" "not_your_hire"

echo "== outside a session: the owner token, as before =="
run -- agent hire "$WORK/owner-hire" --name Owned --json
assert_eq "owner hire: exit 0 ($err)" "$rc" "0"
assert_lacks "owner hire: no passport" "$(cat "$LOG_FILE")" "$PASSPORT"
others="$(field auth | grep -vxF "Bearer $OWNER" || true)"
assert_eq "owner hire: every request carried the owner token" "$others" ""
paths="$(field path | tr '\n' ' ')"
for p in /cli/agent/conf /cli/agents/hire /cli/workspace/set /cli/workspace/set-agent-display-name; do
    assert_contains "owner hire: asks $p" "$paths" "$p"
done

echo "== outside a session: the owner token's connect is the hire's, as before =="
# The owner's add was always the named workspace's; an older daemon that
# names none is still believed. One that names another workspace is not.
for m in "" connect-old; do
    printf '%s' "$m" >"$MODE_FILE"
    run -- agent hire "$WORK/owner-connect${m:+-$m}" --name Owned --connect peer --json
    : >"$MODE_FILE"
    assert_eq "owner connect ${m:-new}: exit 0 ($err)" "$rc" "0"
    assert_eq "owner connect ${m:-new}: done" "$(connect_status)" "done -"
done
printf 'connect-own' >"$MODE_FILE"
run -- agent hire "$WORK/owner-connect-own" --name Owned --connect peer --json
: >"$MODE_FILE"
assert_eq "owner connect, another workspace named: exit 1" "$rc" "1"
assert_eq "owner connect, another workspace named: failed" "$(connect_status)" "failed wrong_workspace"

echo "== outside a session: the core's own steps count as a change =="
# The stub's settings write answers the mode as already set, so the hire
# core's done steps are the only change.
run -- agent hire "$WORK/owner-bare" --json
assert_eq "bare owner hire: exit 0 ($err)" "$rc" "0"
assert_eq "bare owner hire: ok and changed" \
    "$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(d["ok"], d["changed"])' "$out")" "True True"
st="$("$PY" -c 'import json,sys; d=json.loads(sys.argv[1]); print(",".join("%s=%s" % (a["step"], a["status"]) for a in d["actions"] if a["step"] in ("create-dir","register-workspace","set-mode")))' "$out")"
assert_eq "bare owner hire: steps" "$st" "create-dir=done,register-workspace=done,set-mode=skipped"

echo "== outside a session: a preset's label still hires, and its id is saved =="
run -- agent hire "$WORK/owner-label" --agent "cursor agent" --json
assert_eq "owner label: exit 0 ($err)" "$rc" "0"
assert_contains "owner label: the preset list asked" "$(field path | tr '\n' ' ')" "/cli/presets/list"
assert_eq "owner label: the id is saved, not the label" \
    "$("$PY" -c 'import json,sys; print(json.loads(sys.argv[1])["fields"].get("default_agent"))' "$(body_of /cli/workspace/set)")" \
    "b0a1c2d3-e4f5-6789-abcd-ef0123456006"
run -- agent hire "$WORK/owner-nosuch" --agent "No Such Tool"
assert_eq "owner unknown preset: exit 2, usage" "$rc" "2"
assert_eq "owner unknown preset: only the preset list asked, nothing written" "$(field path | tr '\n' ' ')" "/cli/presets/list "
assert_contains "owner unknown preset: usage, with the server's presets" "$err" \
    '"code": "usage", "hint": "preset No Such Tool no longer exists on this server; pick one of: cursor-agent (b0a1c2d3-e4f5-6789-abcd-ef0123456006), codex (b0a1c2d3-e4f5-6789-abcd-ef0123456002)"'

echo
echo "agent_hire_session_passport: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
