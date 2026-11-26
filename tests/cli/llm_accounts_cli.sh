#!/usr/bin/env bash
# k2 llm tokens — LLM subscriptions and API tokens (`k2 llm accounts` is
# a working alias; both nouns are covered).
#
#   1. No daemon: help text; usage errors exit 2; the tool catalog maps
#      `llm` to the locked `id` tool `llm-accounts`; schema and daily help
#      list it.
#   2. A stub daemon: list (human + --json passthrough), status, usage;
#      switch / next / rename / remove are POSTs with JSON bodies; the owner
#      (outside K2) sends the disk owner token; a K2 terminal (fake cell)
#      sends the SCOPED passport, never the owner token; 403 owner_only →
#      exit 3 with the hint; 404 → 4; 409 → 1.
#   3. The add flow: the stub reports the sign-in page and a device code,
#      then asks for a pasted code; the code is read from stdin, reaches the
#      stub's login/input, never appears in the CLI's output; signed_in →
#      exit 0 with the "make it active" offer.
#   4. Pins + API keys: pin / unpin bodies (scope, scopeId, tool, id), the
#      pins listing, list shows "pinned to" and "billed per token";
#      add-key reads the key from stdin only — it reaches the stub in the
#      JSON body and never appears in the CLI's output or any child's argv;
#      a key given as an argument is refused before anything is sent;
#      a K2 terminal gets 403 owner_only → exit 3; 409 pinned_active → 1.
# Fake values only (example.test, made-up ids).
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
assert_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }
assert_contains() { if <<<"$2" grep -Fq -- "$3"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }
assert_absent() { if <<<"$2" grep -Fq -- "$3"; then bad "$1 (unexpected $(printf %q "$3"))"; else ok "$1"; fi; }

WORK="$(mktemp -d -t k2-llm-accounts-cli-XXXXXX)"
STUB_PID=""
cleanup() {
    [ -n "$STUB_PID" ] && kill "$STUB_PID" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT

# Never inherit a session's identity from the caller.
for v in $(env | grep -oE '^K2(SO)?_[A-Z0-9_]+'); do unset "$v"; done

# ── 1. no daemon ─────────────────────────────────────────────────────
echo "== help + usage (no daemon) =="
HOME1="$WORK/home1"
mkdir -p "$HOME1"
nod() { env HOME="$HOME1" K2_PORT=1 K2_HOOK_TOKEN=test-token "$K2_CLI" "$@"; }
capture_nod() {
    set +e
    out="$(nod "$@" 2>&1)"
    rc=$?
    set -e
}

capture_nod llm tokens --help
assert_eq "llm tokens --help exit 0" "$rc" "0"
assert_contains "help: list" "$out" "k2 llm tokens list [--tool <tool>] [--json]"
assert_contains "help: add" "$out" "k2 llm tokens add <tool> <label> [--device]        add a subscription"
assert_contains "help: add-key" "$out" "k2 llm tokens add-key <tool> <label>               add an API token"
assert_contains "help: switch" "$out" "k2 llm tokens switch <tool> <label>                use this token as the server default"
assert_contains "help: next" "$out" "k2 llm tokens next <tool>"
assert_contains "help: pin wording" "$out" "use this token for a workspace"
assert_contains "help: alias line" "$out" "\`k2 llm accounts …\` is the same command (alias)."
assert_contains "help: every session" "$out" "Changing the server"
assert_contains "help: read-only" "$out" "Agents and K2 terminals are read-only"
assert_contains "help: study" "$out" "k2 study llm-tokens"
assert_absent "help: no wallet word" "$out" "wallet"
assert_absent "help: no pool word" "$out" "pool"
tokens_help="$out"
capture_nod llm accounts --help
assert_eq "alias: llm accounts --help exit 0" "$rc" "0"
assert_eq "alias: llm accounts --help is the same help" "$out" "$tokens_help"
set +e
out="$(env HOME="$HOME1" "$K2_CLI" llm tokens --help 2>&1)"; rc=$?
set -e
assert_eq "help needs no daemon" "$rc" "0"
set +e
out="$(env HOME="$HOME1" "$K2_CLI" llm accounts --help 2>&1)"; rc=$?
set -e
assert_eq "alias help needs no daemon" "$rc" "0"
set +e
out="$(env HOME="$HOME1" "$K2_CLI" llm 2>&1)"; rc=$?
set -e
assert_eq "bare k2 llm prints help, no daemon" "$rc" "0"
assert_contains "bare k2 llm help text" "$out" "LLM tokens: subscriptions and API tokens"
capture_nod help llm
assert_contains "k2 help llm" "$out" "k2 llm tokens list"

capture_nod llm tokens frobnicate
assert_eq "unknown verb exit 2" "$rc" "2"
assert_contains "unknown verb points at tokens help" "$out" "k2 llm tokens --help"
capture_nod llm accounts frobnicate
assert_eq "alias: unknown verb exit 2" "$rc" "2"
capture_nod llm frobnicate
assert_eq "unknown llm noun exit 2" "$rc" "2"
assert_contains "unknown noun points at tokens help" "$out" "k2 llm tokens --help"
capture_nod llm tokens add claude
assert_eq "add without a label exit 2" "$rc" "2"
assert_contains "add usage says tokens" "$out" "usage: k2 llm tokens add <tool> <label> [--device]"
capture_nod llm tokens add gemini work
assert_eq "add on a tool without subscriptions exit 2" "$rc" "2"
assert_contains "says which tools" "$out" "claude, codex, grok"
assert_contains "says subscriptions" "$out" "gemini has no subscriptions yet"
capture_nod llm tokens add nosuch work
assert_eq "unknown tool exit 2" "$rc" "2"
capture_nod llm tokens switch claude
assert_eq "switch without a label exit 2" "$rc" "2"
capture_nod llm tokens list --bogus
assert_eq "unknown flag exit 2" "$rc" "2"
capture_nod llm tokens rename claude a
assert_eq "rename without new label exit 2" "$rc" "2"
capture_nod llm accounts rename claude a
assert_eq "alias: rename without new label exit 2" "$rc" "2"

eval "$(sed -n '/^# BEGIN_CLI_TOOL_POLICY/,/^# END_CLI_TOOL_POLICY/p' "$K2_CLI")"
assert_eq "catalog: llm tool id" "$(_cli_tool_id_for_verb llm)" "llm-accounts"
assert_eq "catalog: llm-accounts is an id tool" "$(_cli_tool_default_mode llm-accounts)" "id"
if _cli_tool_is_locked llm-accounts; then ok "catalog: llm-accounts is locked"; else bad "catalog: llm-accounts is locked"; fi

schema="$(env HOME="$HOME1" "$K2_CLI" --schema)"
# On stdin: the schema is over Linux's 128 KiB limit for one argv string.
printf '%s' "$schema" | python3 -c '
import json, sys
d = json.load(sys.stdin)
names = {c["name"] for c in d["commands"]}
for n in ("llm tokens list", "llm tokens status", "llm tokens usage", "llm tokens add", "llm tokens switch", "llm tokens next",
          "llm tokens add-key", "llm tokens pin", "llm tokens unpin", "llm tokens pins", "llm tokens for"):
    assert n in names, n
assert not any(n.startswith("llm accounts") for n in names), sorted(n for n in names if n.startswith("llm"))
' && ok "schema lists llm tokens verbs" || bad "schema llm tokens verbs"
help_daily="$(sed -n '/^cmd_help_v2_daily() {/,/^}/p' "$K2_CLI")"
assert_contains "daily help lists llm tokens" "$help_daily" "llm tokens list"

# ── 2. stub daemon ───────────────────────────────────────────────────
echo "== stub daemon =="
OWNER="owner-disk-token-llmacc"
SCOPED="sess77.scoped-secret-llmacc"
PASTED="PASTE-ME-4242-CODE"
HOME2="$WORK/home2"
mkdir -p "$HOME2/.k2"
echo "$OWNER" > "$HOME2/.k2/heartbeat.token"
chmod 600 "$HOME2/.k2/heartbeat.token"

python3 - "$WORK" "$SCOPED" <<'PYEOF' &
import json, os, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

work, scoped = sys.argv[1], sys.argv[2]
POST_ONLY = {"add", "login", "login/input", "login/cancel", "switch", "next", "rename", "remove", "refresh",
             "pin", "unpin", "add-key", "clear-default", "for/refresh"}
FOR = {"address": "builder/2", "workspaceId": "proj-1", "sessionKey": "tab-p2", "sidecar": True, "conversationId": "conv-2",
       "live": True, "tool": "claude", "accountId": "acc_personal", "label": "personal", "kind": "subscription",
       "source": "pinned", "pinScope": "workspace", "usageFrom": "token", "maxPercent": 42, "updatedAt": "2026-10-24T11:00:00Z",
       "state": "ok", "airgap": False,
       "windows": [{"label": "Session", "used": 0.41496, "usedPercent": 41.5, "resetsAt": "2099-01-01T00:00:00Z", "chip": True},
                   {"label": "Weekly", "used": 0.2, "usedPercent": 20.0, "resetsAt": "2099-01-07T00:00:00Z", "chip": True}],
       "nextStart": {"accountId": "acc_key", "source": "pinned"}}
state = {"polls": 0, "input": None, "label": None}

EXPIRED_NOTE = ("Its access token expired on 2026-11-16 11:02 UTC. Its sign-in is still good: "
                "Claude renews it by itself the next time it runs on this token. Nothing to do.")

def acct(i, label, active, st="signed_in", tool="claude"):
    return {"id": i, "tool": tool, "label": label, "active": active, "state": st, "detail": None,
            "email": "person@example.test", "org": None, "plan": "max", "expiresAt": None,
            "refreshedAt": None, "lastUsedAt": None, "createdAt": 1, "createdBy": "owner",
            "usage": {"harness": tool, "plan": "max", "windows": [{"label": "Session", "used": 0.42, "resetsAt": "2026-10-07T12:00:00Z"},
                                                               {"label": "Weekly", "used": 0.1, "resetsAt": "2026-10-10T12:00:00Z"}],
                      "checkedAt": "2026-10-07T10:00:00Z", "status": ""} if active else None,
            "usageCheckedAt": None,
            # The server default's access token expired on a good sign-in
            # (a field report); the others are fine.
            "access": "expired" if active else "fine",
            "accessNote": EXPIRED_NOTE if active else None}

LIST = {"tools": [
    {"tool": "claude", "display": "Claude", "supported": True, "activeId": "acc_work", "loginMethod": "temp_home",
     "switchedAt": 1760000000, "switchedBy": "owner-token",
     "accounts": [acct("acc_work", "work", True), acct("acc_personal", "personal", False)]},
    {"tool": "codex", "display": "Codex", "supported": True, "activeId": None, "loginMethod": "temp_home", "accounts": []},
    {"tool": "grok", "display": "Grok", "supported": True, "activeId": None, "loginMethod": "temp_home", "accounts": []},
    {"tool": "gemini", "display": "Gemini", "supported": True, "subscription": False, "apiKeys": True, "activeId": None,
     "loginMethod": None, "accounts": []},
    {"tool": "cursor", "display": "Cursor Agent", "supported": False, "subscription": False, "apiKeys": False,
     "activeId": None, "loginMethod": None, "accounts": []},
], "logins": [], "airgap": False, "switchNote": "Changing the server default token affects every chat that uses Server default on this server."}
KEY_ACCT = dict(acct("acc_key", "metered", False), kind="api_key", billedPerToken=True, usage=None)
PIN_WS = {"scopeKind": "workspace", "scopeId": "proj-1", "tool": "claude", "accountId": "acc_personal", "label": "builder"}
LIST["tools"][0]["accounts"][1]["pinnedTo"] = [PIN_WS]
LIST["tools"][0]["accounts"][1]["inUse"] = True
LIST["tools"][0]["accounts"].append(KEY_ACCT)
LIST["tools"][0]["pins"] = [PIN_WS]

def login(st, **kw):
    base = {"loginId": "login_1", "accountId": "acc_new", "tool": "claude", "label": "fresh", "mode": "other_device",
            "method": "temp_home", "state": st, "url": None, "code": None, "error": None, "screen": [],
            "startedAt": 1, "done": False, "banner": None, "offerMakeActive": False}
    base.update(kw)
    return {"login": base}

class H(BaseHTTPRequestHandler):
    def _go(self, method):
        length = int(self.headers.get("Content-Length", 0) or 0)
        body = self.rfile.read(length) if length else b""
        parsed = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(parsed.query)
        # k2 sends its credential as an Authorization: Bearer header only.
        auth = self.headers.get("Authorization") or ""
        token = auth[len("Bearer "):] if auth.startswith("Bearer ") else ""
        rec = {"method": method, "path": parsed.path, "token": token,
               "query": {k: v[0] for k, v in q.items()}, "body": body.decode("utf-8", "replace")}
        with open(os.path.join(work, "reqs.jsonl"), "a") as f:
            f.write(json.dumps(rec) + "\n")
        verb = parsed.path[len("/cli/llm/accounts/"):] if parsed.path.startswith("/cli/llm/accounts/") else None
        b = json.loads(body) if body else {}
        status, out = 200, {}
        if verb is None:
            status, out = 404, {"error": "route not found"}
        elif verb in POST_ONLY and method != "POST":
            status, out = 405, {"error": "POST required"}
        elif verb in POST_ONLY and token == scoped:
            status, out = 403, {"error": {"code": "owner_only", "hint": "Change tokens on Settings → Language Models → Subs / Tokens, or run k2 from a terminal outside K2."}}
        elif verb == "list":
            out = LIST
        elif verb == "status":
            key = rec["query"].get("id")
            if key in ("work", "acc_work"):
                out = {"account": acct("acc_work", "work", True)}
            else:
                status, out = 404, {"error": {"code": "not_found", "hint": "no such login: " + str(key)}}
        elif verb == "usage":
            out = {"rows": [{"accountId": "acc_work", "tool": "claude", "label": "work", "active": True,
                             "usage": acct("acc_work", "work", True)["usage"]}]}
        elif verb == "switch":
            out = {"switch": {"tool": "claude", "from": "acc_work", "to": b.get("id"), "savedOutgoing": True,
                              "refreshed": False, "alreadyActive": False, "fromLabel": "work", "toLabel": "personal",
                              "profileSwapped": True,
                              "adopted": [{"tool": "claude", "id": "acc_out", "label": "someone@example.test",
                                           "account": "someone@example.test", "created": True, "notify": True,
                                           "foundIn": "live", "foundUnder": "work", "sameAccountAs": None}],
                              "needsSignIn": ["work"]},
                   "warnings": ["personal is at 100% of its Weekly limit until 2026-10-10T12:00:00Z"],
                   "account": acct(b.get("id"), "personal", True)}
        elif verb == "next":
            if b.get("tool") == "grok":
                status, out = 404, {"error": {"code": "no_next", "hint": "no other signed-in grok login"}}
            else:
                out = {"switch": {"tool": "claude", "from": "acc_work", "to": "acc_personal", "savedOutgoing": True,
                                  "refreshed": False, "alreadyActive": False}, "account": acct("acc_personal", "personal", True)}
        elif verb == "rename":
            if b.get("label") == "dup":
                status, out = 409, {"error": {"code": "duplicate_label", "hint": "a login named \"dup\" already exists"}}
            else:
                out = {"account": acct(b.get("id"), b.get("label"), False)}
        elif verb == "remove":
            out = {"removed": {"id": b.get("id"), "movedTo": "/tmp/x"}}
        elif verb == "clear-default":
            out = {"cleared": {"tool": b.get("tool"), "cleared": "acc_work", "clearedLabel": "work",
                               "nowDefault": None, "nowDefaultLabel": None}}
        elif verb == "refresh":
            out = {"accounts": [acct("acc_work", "work", True)]}
        elif verb in ("add", "login"):
            state["polls"] = 0
            state["input"] = None
            state["label"] = b.get("label")
            out = {"account": acct("acc_new", "fresh", False, "signing_in"), "login": login("signing_in")["login"]}
        elif verb == "login/status":
            state["polls"] += 1
            if state["label"] == "install-fails":
                out = login("failed", done=True,
                            error="The server could not install Claude. Ask an Admin to check the server log.")
            elif state["label"] == "needs-install" and state["polls"] <= 2:
                out = login("installing")
            elif state["label"] == "slow-install":
                out = login("installing")
            elif state["input"] is not None:
                out = login("signed_in", done=True, offerMakeActive=True)
            elif state["polls"] == 1:
                out = login("waiting_for_browser", url="https://signin.example.test/authorize?x=1", code="WXYZ-1234")
            else:
                out = login("waiting_for_code", url="https://signin.example.test/authorize?x=1", code="WXYZ-1234",
                            screen=["Paste code here if prompted >"])
        elif verb == "login/input":
            state["input"] = b.get("text")
            out = {"ok": True}
        elif verb == "login/cancel":
            out = login("cancelled", done=True)
        elif verb == "pins":
            out = {"pins": [PIN_WS]}
        elif verb == "pin":
            if b.get("id") == "acc_work":
                status, out = 409, {"error": {"code": "pinned_active", "hint": "work is the server default claude token; pick Server default"}}
            else:
                out = {"pin": {"scopeKind": b.get("scope"), "scopeId": b.get("scopeId"), "tool": b.get("tool"),
                               "accountId": b.get("id"), "label": b.get("scopeId")},
                       "note": "This chat's Claude history will stay with this subscription."}
        elif verb == "unpin":
            out = {"unpinned": b.get("scopeId") != "nothing-here"}
        elif verb == "add-key":
            out = {"account": dict(KEY_ACCT, tool=b.get("tool"), label=b.get("label"))}
        elif verb == "for":
            if rec["query"].get("addr") == "nobody":
                status, out = 404, {"error": {"code": "not_found", "hint": "no agent nobody on this server"}}
            else:
                out = FOR
        elif verb == "for/refresh":
            out = dict(FOR, refreshed=False, reason="rate_limited", retryAfterSecs=37)
        else:
            status, out = 404, {"error": {"code": "not_found", "hint": "no route"}}
        data = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self._go("GET")

    def do_POST(self):
        self._go("POST")

    def log_message(self, *a):
        pass

srv = HTTPServer(("127.0.0.1", 0), H)
with open(os.path.join(work, "stub.port"), "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
disown "$STUB_PID" 2>/dev/null || true
for _ in $(seq 1 100); do [ -s "$WORK/stub.port" ] && break; sleep 0.05; done
STUB_PORT="$(cat "$WORK/stub.port")"

# The owner outside K2: disk owner token, no cell.
owner() { env HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_LLMA_POLL_SECS=0.1 "$K2_CLI" "$@"; }
# A K2 terminal (agent or shell tab): the session passport.
cell() {
    env HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_HOOK_TOKEN="$SCOPED" \
        K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" "$@"
}
last() { tail -n 1 "$WORK/reqs.jsonl" | python3 -c "import json,sys; print(json.load(sys.stdin)[sys.argv[1]])" "$1"; }
last_body() { tail -n 1 "$WORK/reqs.jsonl" | python3 -c "import json,sys; print(json.dumps(json.loads(json.load(sys.stdin)['body']), sort_keys=True))"; }

out="$(owner llm tokens list)"
assert_contains "list: tool heading" "$out" "Claude:"
assert_contains "list: active mark" "$out" "* work"
assert_contains "list: usage summary" "$out" "Session 42% · Weekly 10%"
assert_contains "list: usage age" "$out" "Weekly 10% (never checked)"
assert_contains "list: default since" "$out" "Claude: (server default since "
assert_contains "list: default set by" "$out" " by owner-token)"
assert_contains "list: idle login" "$out" "personal"
assert_contains "list: empty tool" "$out" "Codex: no tokens (add a subscription: k2 llm tokens add codex <label>)"
assert_contains "list: api-key-only tool" "$out" "Gemini: no API tokens (add one: k2 llm tokens add-key gemini <label>)"
assert_contains "list: unsupported tool" "$out" "Cursor Agent: no tokens yet"
assert_contains "list: used by" "$out" "used by: workspace builder (in use)"
assert_contains "list: api token marker" "$out" "API token · billed per token"
assert_contains "list: star legend" "$out" "* = the server default token."
assert_contains "list: an expired access token has its own state" "$out" "* work                 access_expired max"
assert_contains "list: and says who renews it" "$out" "      Its access token expired on 2026-11-16 11:02 UTC. Its sign-in is still good: Claude renews it by itself the next time it runs on this token. Nothing to do."
assert_contains "list: a fine token stays signed_in" "$out" "  personal             signed_in    max"
assert_contains "list: every session note" "$out" "Changing the server default token affects every chat that uses Server default on this server."
assert_absent "list: no wallet word" "$out" "wallet"
assert_eq "list is a GET" "$(last method)" "GET"
assert_eq "list path" "$(last path)" "/cli/llm/accounts/list"
assert_eq "owner sends the disk owner token" "$(last token)" "$OWNER"
tokens_list="$out"

# The `accounts` alias runs the same command against the same routes.
out="$(owner llm accounts list)"
assert_eq "alias: llm accounts list prints the same" "$out" "$tokens_list"
assert_eq "alias: list path" "$(last path)" "/cli/llm/accounts/list"
out="$(owner llm account list)"
assert_eq "alias: llm account list prints the same" "$out" "$tokens_list"
out="$(owner llm token list)"
assert_eq "alias: llm token list prints the same" "$out" "$tokens_list"
out="$(owner llm accounts switch claude personal)"
assert_contains "alias: switch works" "$out" "claude: server default is now personal"
assert_eq "alias: switch is a POST" "$(last method)" "POST"
assert_eq "alias: switch path" "$(last path)" "/cli/llm/accounts/switch"
assert_eq "alias: switch body" "$(last_body)" '{"id": "acc_personal"}'

json_out="$(owner llm tokens list --json)"
python3 -c 'import json,sys; v=json.loads(sys.argv[1]); assert v["tools"][0]["activeId"]=="acc_work", v' "$json_out" \
    && ok "list --json passes the body through" || bad "list --json passthrough"
out="$(owner llm tokens list --tool codex)"
assert_absent "list --tool filters" "$out" "Claude:"

out="$(owner llm tokens status claude work)"
assert_contains "status: label + server default" "$out" "claude work (server default)"
assert_contains "status: state" "$out" "signed_in"
assert_contains "status: access" "$out" "  access   expired — Its access token expired on 2026-11-16 11:02 UTC."
assert_eq "status sends id" "$(tail -n 1 "$WORK/reqs.jsonl" | python3 -c 'import json,sys; print(json.load(sys.stdin)["query"]["id"])')" "work"
set +e
owner llm tokens status claude missing >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "status unknown → exit 4" "$rc" "4"
assert_contains "status 404 hint" "$(cat "$WORK/err")" "not_found"

out="$(owner llm tokens usage)"
assert_contains "usage row" "$out" "Session 42%"

out="$(owner llm tokens switch claude personal)"
assert_contains "switch says server default" "$out" "claude: server default is now personal (was work)"
assert_contains "switch warns about a used-up token" "$out" "WARN: personal is at 100% of its Weekly limit until 2026-10-10T12:00:00Z"
assert_absent "switch: profile swapped, no note" "$out" "Note: ~/.claude.json"
assert_contains "switch names an outside sign-in it saved" "$out" 'Saved a sign-in made outside K2 (someone@example.test) as the new token "someone@example.test"; the token "work" was left as it was.'
assert_contains "switch names a token that needs signing in again" "$out" '"work" held another account'"'"'s sign-in; it needs signing in again (k2 llm tokens login claude "work").'

assert_contains "switch says every chat" "$out" "every chat that uses Server default on this server"
assert_eq "switch is a POST" "$(last method)" "POST"
assert_eq "switch path" "$(last path)" "/cli/llm/accounts/switch"
assert_eq "switch body is the resolved id" "$(last_body)" '{"id": "acc_personal"}'

out="$(owner llm tokens next claude)"
assert_contains "next switches" "$out" "server default is now personal"
assert_eq "next body" "$(last_body)" '{"tool": "claude"}'
set +e
owner llm tokens next grok >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "next with nothing to switch to → exit 4" "$rc" "4"
assert_contains "no_next hint" "$(cat "$WORK/err")" "no_next"

owner llm tokens rename claude personal "home use" >/dev/null
assert_eq "rename body" "$(last_body)" '{"id": "acc_personal", "label": "home use"}'
set +e
owner llm tokens rename claude personal dup >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "rename duplicate → exit 1 (409)" "$rc" "1"
assert_contains "duplicate hint" "$(cat "$WORK/err")" "duplicate_label"

owner llm tokens remove claude personal >/dev/null
assert_eq "remove path" "$(last path)" "/cli/llm/accounts/remove"
assert_eq "remove body" "$(last_body)" '{"id": "acc_personal"}'
set +e
owner llm tokens remove claude nobody >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "remove unknown label → exit 4" "$rc" "4"

# Smoke r6: the server default API token goes with --clear-default, and
# clear-default leaves a tool with no default.
owner llm tokens remove claude personal --clear-default >/dev/null
assert_eq "remove --clear-default body" "$(last_body)" '{"clearDefault": true, "id": "acc_personal"}'
out="$(owner llm tokens clear-default claude)"
assert_eq "clear-default path" "$(last path)" "/cli/llm/accounts/clear-default"
assert_eq "clear-default body" "$(last_body)" '{"tool": "claude"}'
assert_contains "clear-default says it" "$out" "claude server default cleared (was work)"

owner llm tokens refresh --usage >/dev/null
assert_eq "refresh body" "$(last_body)" '{"usage": true}'

# Every POST the CLI made carried a JSON body and no route was GET'd that
# is POST-only.
python3 - "$WORK/reqs.jsonl" <<'PY' && ok "no POST-only route was ever a GET" || bad "a POST-only route was sent as GET"
import json, sys
post_only = {"add", "login", "login/input", "login/cancel", "switch", "next", "rename", "remove", "refresh",
             "pin", "unpin", "add-key", "clear-default", "for/refresh"}
for line in open(sys.argv[1]):
    r = json.loads(line)
    verb = r["path"][len("/cli/llm/accounts/"):]
    if verb in post_only:
        assert r["method"] == "POST", r
        json.loads(r["body"])
PY

echo "== K2 terminal: passport, read-only =="
out="$(cell llm tokens list)"
assert_contains "passport list works" "$out" "* work"
assert_eq "passport list sends the scoped token" "$(last token)" "$SCOPED"
assert_absent "never the owner token" "$(tail -n 1 "$WORK/reqs.jsonl")" "$OWNER"
set +e
cell llm tokens switch claude personal >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "passport switch → exit 3" "$rc" "3"
assert_contains "owner_only hint" "$(cat "$WORK/err")" "owner_only: Change tokens on Settings → Language Models → Subs / Tokens, or run k2 from a terminal outside K2."
assert_eq "passport mutation sent the scoped token" "$(last token)" "$SCOPED"
assert_absent "passport mutation never the owner token" "$(tail -n 1 "$WORK/reqs.jsonl")" "$OWNER"

# ── 3. add flow ──────────────────────────────────────────────────────
echo "== add: sign-in page, device code, pasted code =="
set +e
out="$(printf '%s\n' "$PASTED" | owner llm tokens add claude fresh --device 2>"$WORK/err")"; rc=$?
set -e
err_text="$(cat "$WORK/err")"
assert_eq "add exit 0 on signed_in" "$rc" "0"
assert_contains "prints the sign-in page" "$out" "Open this page to sign in: https://signin.example.test/authorize?x=1"
assert_contains "prints the device code" "$out" "Enter this code on that page: WXYZ-1234"
assert_eq "sign-in page printed once" "$(printf '%s\n' "$out" | grep -c 'Open this page')" "1"
assert_contains "prompts for the code" "$err_text" "Paste the code:"
assert_contains "signed in line" "$out" "Signed in: claude subscription 'fresh'."
assert_contains "make-default offer" "$out" "It is not the server default. To use it now: k2 llm tokens switch claude 'fresh'"
assert_absent "pasted code never in stdout" "$out" "$PASTED"
assert_absent "pasted code never in stderr" "$err_text" "$PASTED"
python3 - "$WORK/reqs.jsonl" "$PASTED" <<'PY' && ok "add body + login/input carries the pasted code" || bad "add/login input bodies"
import json, sys
reqs = [json.loads(l) for l in open(sys.argv[1])]
adds = [r for r in reqs if r["path"] == "/cli/llm/accounts/add"]
assert adds and json.loads(adds[-1]["body"]) == {"tool": "claude", "label": "fresh", "mode": "other_device"}, adds[-1:]
inputs = [r for r in reqs if r["path"] == "/cli/llm/accounts/login/input"]
assert len(inputs) == 1, inputs
assert json.loads(inputs[0]["body"]) == {"loginId": "login_1", "text": sys.argv[2]}, inputs
assert inputs[0]["method"] == "POST"
# The code never travels in a query string.
assert all(sys.argv[2] not in r["path"] and sys.argv[2] not in json.dumps(r["query"]) for r in reqs)
PY

echo "== add: no code on stdin cancels =="
set +e
out="$(owner llm tokens add claude fresh </dev/null 2>"$WORK/err")"; rc=$?
set -e
assert_eq "empty code → exit 1" "$rc" "1"
assert_contains "says cancelled" "$(cat "$WORK/err")" "cancelled"
assert_eq "cancel was posted" "$(last path)" "/cli/llm/accounts/login/cancel"
assert_eq "add without --device asks for this computer" \
    "$(grep '/cli/llm/accounts/add' "$WORK/reqs.jsonl" | tail -n 1 | python3 -c 'import json,sys; print(json.loads(json.load(sys.stdin)["body"])["mode"])')" "this_computer"

echo "== add: the server installs the tool first =="
set +e
out="$(printf '%s\n' "$PASTED" | owner llm tokens add claude needs-install --device 2>"$WORK/err")"; rc=$?
set -e
assert_eq "install then sign-in: exit 0" "$rc" "0"
assert_contains "says it is installing" "$out" "Installing claude... this can take a few minutes."
assert_eq "the installing line is printed once" "$(printf '%s\n' "$out" | grep -c 'Installing claude')" "1"
assert_contains "then the sign-in page" "$out" "Open this page to sign in: https://signin.example.test/authorize?x=1"

echo "== add: stopping while the server installs says the install goes on =="
env HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_LLMA_POLL_SECS=0.1 "$K2_CLI" llm tokens add claude slow-install --device \
    </dev/null >"$WORK/slow.out" 2>"$WORK/slow.err" &
slow_pid=$!
for _ in $(seq 1 100); do grep -q 'Installing claude' "$WORK/slow.out" 2>/dev/null && break; sleep 0.1; done
assert_contains "installing shown first" "$(cat "$WORK/slow.out")" "Installing claude... this can take a few minutes."
kill -TERM "$slow_pid"
set +e
wait "$slow_pid"; rc=$?
set -e
assert_eq "stopped: exit 130" "$rc" "130"
assert_contains "says cancelled" "$(cat "$WORK/slow.err")" "cancelled"
assert_contains "the install goes on" "$(cat "$WORK/slow.err")" "Cancelling stops the sign-in; an install that already started finishes on its own."
assert_eq "cancel was posted" "$(last path)" "/cli/llm/accounts/login/cancel"

echo "== add: a failed install prints the server's words =="
set +e
out="$(owner llm tokens add claude install-fails --device </dev/null 2>"$WORK/err")"; rc=$?
set -e
assert_eq "failed install: exit 1" "$rc" "1"
assert_contains "the server's words" "$(cat "$WORK/err")" "sign-in failed: The server could not install Claude. Ask an Admin to check the server log."

# ── 4. pins + API keys ───────────────────────────────────────────────
echo "== pins =="
capture_nod llm tokens pin claude personal
assert_eq "pin without a scope exit 2" "$rc" "2"
capture_nod llm tokens pin --workspace a --session b claude personal
assert_eq "pin with both scopes exit 2" "$rc" "2"
capture_nod llm tokens pin --workspace a claude
assert_eq "pin without a label exit 2" "$rc" "2"
capture_nod llm tokens unpin --session x
assert_eq "unpin without a tool exit 2" "$rc" "2"
capture_nod llm tokens pin --workspace a cursor x
assert_eq "pin on a tool without a wallet exit 2" "$rc" "2"

out="$(owner llm tokens pin --workspace builder claude personal)"
assert_eq "pin is a POST" "$(last method)" "POST"
assert_eq "pin path" "$(last path)" "/cli/llm/accounts/pin"
assert_eq "pin body (workspace)" "$(last_body)" '{"id": "acc_personal", "scope": "workspace", "scopeId": "builder", "tool": "claude"}'
assert_contains "pin prints the result" "$out" "workspace builder now uses claude token personal"
assert_contains "pin prints the note" "$out" "This chat's Claude history will stay with this subscription."
owner llm tokens pin --session tab-42 claude personal >/dev/null
assert_eq "pin body (session)" "$(last_body)" '{"id": "acc_personal", "scope": "session", "scopeId": "tab-42", "tool": "claude"}'
set +e
owner llm tokens pin --workspace builder claude work >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "pin the pool's live login → exit 1 (409)" "$rc" "1"
assert_contains "pinned_active hint" "$(cat "$WORK/err")" "pinned_active: work is the server default claude token"

out="$(owner llm tokens unpin --workspace builder claude)"
assert_eq "unpin path" "$(last path)" "/cli/llm/accounts/unpin"
assert_eq "unpin body" "$(last_body)" '{"scope": "workspace", "scopeId": "builder", "tool": "claude"}'
assert_contains "unpin says Server default" "$out" "workspace builder claude: back to Server default"
out="$(owner llm tokens unpin --session nothing-here claude)"
assert_contains "unpin with no token of its own" "$out" "chat nothing-here has no claude token of its own (it uses Server default)"

out="$(owner llm tokens pins)"
assert_eq "pins is a GET" "$(last method)" "GET"
assert_contains "pins row" "$out" "workspace"
assert_contains "pins row label → login label" "$out" "builder"
assert_contains "pins row login" "$out" "-> personal"
json_out="$(owner llm tokens pins --json)"
python3 -c 'import json,sys; v=json.loads(sys.argv[1]); assert v["pins"][0]["accountId"]=="acc_personal", v' "$json_out" \
    && ok "pins --json passes the body through" || bad "pins --json passthrough"
out="$(cell llm tokens pins)"
assert_contains "pins works from a K2 terminal" "$out" "-> personal"
assert_eq "passport pins sends the scoped token" "$(grep '/cli/llm/accounts/pins' "$WORK/reqs.jsonl" | tail -n 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')" "$SCOPED"
set +e
cell llm tokens pin --workspace builder claude personal >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "passport pin → exit 3" "$rc" "3"
assert_contains "passport pin owner_only" "$(cat "$WORK/err")" "owner_only:"

echo "== for: the token one chat runs on =="
capture_nod llm tokens for
assert_eq "for without an agent exit 2" "$rc" "2"
capture_nod llm tokens for a b
assert_eq "for with two agents exit 2" "$rc" "2"
out="$(owner llm tokens for builder/2)"
assert_eq "for is a GET" "$(last method)" "GET"
assert_eq "for path" "$(last path)" "/cli/llm/accounts/for"
assert_eq "for sends addr" "$(tail -n 1 "$WORK/reqs.jsonl" | python3 -c 'import json,sys; print(json.load(sys.stdin)["query"]["addr"])')" "builder/2"
assert_contains "for: token and why" "$out" "builder/2: claude token personal (set for its workspace)"
assert_contains "for: chip number + windows" "$out" "usage: 42% (Session 42% · Weekly 20%)"
assert_contains "for: read at" "$out" "read at 2026-10-24T11:00:00Z"
assert_contains "for: next start" "$out" "from its next start: acc_key (pinned)"
json_out="$(owner llm tokens for builder/2 --json)"
python3 -c 'import json,sys; v=json.loads(sys.argv[1]); assert v["maxPercent"]==42 and v["source"]=="pinned", v' "$json_out" \
    && ok "for --json passes the body through" || bad "for --json passthrough"
out="$(cell llm tokens for builder/2)"
assert_contains "for works from a K2 terminal" "$out" "usage: 42%"
assert_eq "passport for sends the scoped token" "$(last token)" "$SCOPED"
out="$(owner llm tokens for builder/2 --refresh)"
assert_eq "for --refresh is a POST" "$(last method)" "POST"
assert_eq "for --refresh path" "$(last path)" "/cli/llm/accounts/for/refresh"
assert_eq "for --refresh body" "$(last_body)" '{"addr": "builder/2"}'
assert_contains "for --refresh: rate limited" "$out" "not re-read: read less than a minute ago (try in 37s)"
set +e
cell llm tokens for builder/2 --refresh >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "passport for --refresh → exit 3" "$rc" "3"
set +e
owner llm tokens for nobody >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "for unknown agent → exit 4" "$rc" "4"
assert_contains "for 404 hint" "$(cat "$WORK/err")" "not_found"

echo "== add-key =="
API_KEY="sk-fake-K2TEST-0123456789abcdef"
# Log every curl / python3 argv the CLI starts.
WRAP="$WORK/wrap"
mkdir -p "$WRAP"
for prog in curl python3; do
    real="$(command -v "$prog")"
    printf '#!/bin/sh\nprintf "%%s\\n" "%s $*" >> "%s/argv.log"\nexec "%s" "$@"\n' "$prog" "$WORK" "$real" > "$WRAP/$prog"
    chmod 755 "$WRAP/$prog"
done
: > "$WORK/argv.log"
nreq_before="$(wc -l < "$WORK/reqs.jsonl")"
set +e
out="$(printf '%s\n' "$API_KEY" | env PATH="$WRAP:$PATH" HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" "$K2_CLI" llm tokens add-key gemini metered 2>"$WORK/err")"; rc=$?
set -e
err_text="$(cat "$WORK/err")"
assert_eq "add-key exit 0" "$rc" "0"
assert_contains "add-key says billed per token" "$out" "billed per token"
assert_contains "add-key says API token" "$out" "added gemini API token 'metered'"
assert_absent "key never in stdout" "$out" "$API_KEY"
assert_absent "key never in stderr" "$err_text" "$API_KEY"
[ -s "$WORK/argv.log" ] && ok "argv wrappers saw the children" || bad "argv wrappers saw nothing"
assert_absent "key never on any child's argv" "$(cat "$WORK/argv.log")" "$API_KEY"
# The request to the add-key route itself: since 0.46.11 the CLI asks
# /cli/first-run/status afterwards (the Meet K5 hint), so the last request
# is no longer this one.
addkey_req="$(tail -n +"$((nreq_before + 1))" "$WORK/reqs.jsonl" | grep -F '"/cli/llm/accounts/add-key"' || true)"
assert_eq "add-key made one request to its route" "$(printf '%s' "$addkey_req" | grep -c .)" "1"
assert_eq "add-key is a POST" "$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['method'])" "$addkey_req")" "POST"
assert_eq "add-key path" "$(python3 -c "import json,sys; print(json.loads(sys.argv[1])['path'])" "$addkey_req")" "/cli/llm/accounts/add-key"
assert_eq "add-key body carries the key" "$(python3 -c "import json,sys; print(json.dumps(json.loads(json.loads(sys.argv[1])['body']), sort_keys=True))" "$addkey_req")" "{\"key\": \"$API_KEY\", \"label\": \"metered\", \"tool\": \"gemini\"}"
python3 - "$WORK/reqs.jsonl" "$API_KEY" <<'PY' && ok "key only ever in the add-key JSON body" || bad "key leaked outside the add-key body"
import json, sys
for line in open(sys.argv[1]):
    r = json.loads(line)
    if sys.argv[2] in line:
        assert r["path"] == "/cli/llm/accounts/add-key" and r["method"] == "POST", r
        assert sys.argv[2] not in r["path"] and sys.argv[2] not in json.dumps(r["query"]) and sys.argv[2] not in r["token"], r
PY

set +e
printf '%s\n' "$API_KEY" | owner llm tokens add-key claude k2 "$API_KEY" >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "key as an argument → exit 2" "$rc" "2"
assert_contains "says stdin" "$(cat "$WORK/err")" "read from stdin, never an argument"
set +e
owner llm tokens add-key claude k2 </dev/null >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "no key on stdin → exit 2" "$rc" "2"
nreq_after="$(grep -c 'add-key' "$WORK/reqs.jsonl")"
assert_eq "refused add-keys sent nothing" "$nreq_after" "1"
capture_nod llm tokens add-key cursor x
assert_eq "add-key on a tool without keys exit 2" "$rc" "2"
set +e
printf '%s\n' "$API_KEY" | cell llm tokens add-key claude k3 >/dev/null 2>"$WORK/err"; rc=$?
set -e
assert_eq "passport add-key → exit 3" "$rc" "3"
assert_contains "passport add-key owner_only" "$(cat "$WORK/err")" "owner_only:"
assert_absent "owner_only error never echoes the key" "$(cat "$WORK/err")" "$API_KEY"
python3 - "$WORK/reqs.jsonl" <<'PY' && ok "no request carried a token in its query" || bad "a request carried a token in its query"
import json, sys
for line in open(sys.argv[1]):
    r = json.loads(line)
    assert "token" not in r["query"], r
PY
: "$nreq_before"

echo ""
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
