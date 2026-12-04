#!/usr/bin/env bash
# `k2 home-group list|add` (0.47.1, prd-hire-placement-v1) against a stub
# daemon that records every request (route, JSON body, credential).
#
#   1. list is one GET /cli/agents/home-groups; add is one POST
#      /cli/agents/home-groups/add {group, workspace[, dryRun]}, a path
#      made absolute, a handle sent as typed (the daemon resolves both);
#   2. a person (the owner token, outside K2) and an agent (its passport,
#      inside K2) send the same; the daemon's refusal is exit 3 with its
#      code, not found / ambiguous / no Home groups exit 4;
#   3. -h or --help prints the home-group help and sends nothing; after
#      `--` a word is a name;
#   4. usage errors exit 2 and send nothing.
#
# Hermetic: HOME is a temp dir, every K2_*/K5_* variable is unset, the
# daemon is a python stub on a free loopback port. Loud.
# Run with: bash tests/cli/home_group_cli.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

for v in $(env | grep -oE '^K[25](SO)?_[A-Z0-9_]+' || true); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
check_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }
check_has() { if grep -Fq -- "$3" <<<"$2"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }

WORK="$(mktemp -d -t k2-home-group-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

OWNER="owner-token-hg-test"
PASSPORT="passport-hg-test"
mkdir -p "$WORK/home/.k2" "$WORK/proj"
printf '%s\n' "$OWNER" >"$WORK/home/.k2/heartbeat.token"
chmod 600 "$WORK/home/.k2/heartbeat.token"
REQ="$WORK/reqs.jsonl"
: >"$REQ"

python3 - "$WORK" "$PASSPORT" <<'PYEOF' &
import json, os, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

work, passport = sys.argv[1], sys.argv[2]
GROUPS = [{"id": "h-work", "name": "Work"}, {"id": "h-labs", "name": "Alakazam Labs"}]

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def _go(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n).decode() if n else ""
        u = urllib.parse.urlparse(self.path)
        auth = self.headers.get("Authorization") or ""
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        with open(os.path.join(work, "reqs.jsonl"), "a") as f:
            f.write(json.dumps({"m": self.command, "p": u.path, "body": raw,
                                "who": "agent" if tok == passport else "owner" if tok else "none"}) + "\n")
        p = u.path
        status, out = 200, {"ok": True}
        empty = os.path.exists(os.path.join(work, "empty"))
        if p == "/cli/agents/home-groups" and self.command == "GET":
            out = {"ok": True, "person": "owner", "groups": [] if empty else GROUPS, "focusGroupsOn": True}
        elif p == "/cli/agents/home-groups/add" and self.command == "POST":
            body = json.loads(raw or "{}")
            g, ws = body.get("group"), body.get("workspace")
            if ws == "not-mine":
                # What the daemon's walls map adds for an agent with cards on.
                cmd = "k2 permission request home-groups.add target=not-mine group=%s person=owner --why \"<what you need it for>\"" % g
                status, out = 403, {"ok": False, "error": {"code": "home_group_needs_person",
                                    "hint": "only an agent you hired yourself", "target": "not-mine", "group": g, "person": "owner"},
                                    "permission": {"action": "home-groups.add", "command": cmd, "approvers": "owner"}}
            elif empty:
                status, out = 409, {"ok": False, "error": {"code": "no_home_groups", "hint": "no Home groups yet"}}
            elif g == "W":
                status, out = 409, {"ok": False, "error": {"code": "ambiguous", "hint": "'W' matches Work, Alakazam Labs"}}
            elif g not in ("Work", "h-work", "-dash"):
                status, out = 404, {"ok": False, "error": {"code": "not_found", "hint": "no Home group matches %r" % g}}
            else:
                out = {"ok": True, "group": {"id": "h-work", "name": "Work"}, "workspace": "scout",
                       "changed": ws != "already"}
                if body.get("dryRun"):
                    out = {"ok": True, "dryRun": True, "group": {"id": "h-work", "name": "Work"}, "workspace": "scout"}
        else:
            status, out = 404, {"error": "route not found: " + p}
        b = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)
    do_GET = _go
    do_POST = _go

srv = HTTPServer(("127.0.0.1", 0), H)
with open(os.path.join(work, "port"), "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
for _ in $(seq 1 100); do [ -s "$WORK/port" ] && break; sleep 0.05; done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon never wrote its port" >&2; exit 1; }
PORT="$(cat "$WORK/port")"

person() { env -i HOME="$WORK/home" PATH="$PATH" K2_HOST=127.0.0.1 K2_PORT="$PORT" "$K2_CLI" "$@"; }
agent() {
    env -i HOME="$WORK/home" PATH="$PATH" K2_HOST=127.0.0.1 K2_PORT="$PORT" \
        K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$WORK/no-such.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" "$@"
}
run() {
    : >"$REQ"
    set +e
    OUT="$(cd "$WORK/proj" && "$@" </dev/null 2>"$WORK/err")"
    RC=$?
    set -e
    ERR="$(cat "$WORK/err")"
}
# The requests the last run sent, the session's passport check left out.
sent() { python3 -c '
import json, sys
for l in open(sys.argv[1]):
    r = json.loads(l)
    if r["p"] == "/cli/whoami":
        continue
    print(r["who"], r["m"], r["p"], r["body"])' "$REQ"; }
nothing_sent() { if [ -n "$(sent)" ]; then bad "$1: sent: $(sent | tr '\n' '|')"; else ok "$1: sent nothing"; fi; }

echo "== list =="
# covers: home-group
run person home-group
check_eq "bare noun: exit 0" "$RC" 0
check_has "bare noun: the names" "$OUT" "Alakazam Labs"
check_eq "bare noun: one GET" "$(sent)" "owner GET /cli/agents/home-groups "
# covers: home-group --json
run person home-group list --json
check_eq "--json: the daemon's answer" "$(python3 -c 'import json,sys; d=json.loads(sys.argv[1]); print(d["person"], [g["name"] for g in d["groups"]])' "$OUT")" "owner ['Work', 'Alakazam Labs']"
# native: home-groups
run person home-groups ls
check_eq "home-groups ls: exit 0" "$RC" 0
check_has "home-groups ls lists" "$OUT" "Work"
run agent home-group list
check_eq "an agent lists: exit 0 ($ERR)" "$RC" 0
check_eq "an agent's list rides its passport" "$(sent)" "agent GET /cli/agents/home-groups "
touch "$WORK/empty"
run person home-group
check_has "none yet: says where they are made" "$OUT" "No Home groups yet."
rm -f "$WORK/empty"

echo "== add: the route and the body =="
run person home-group add Work scout
check_eq "add: exit 0" "$RC" 0
check_eq "add: the body, the handle as typed" "$(sent)" 'owner POST /cli/agents/home-groups/add {"group": "Work", "workspace": "scout"}'
check_has "add: says so" "$OUT" "scout is in Home group Work now."
run agent home-group add Work ./scout
check_eq "an agent's add: exit 0 ($ERR)" "$RC" 0
check_eq "an agent's add: its passport, the path made absolute" "$(sent)" \
    "agent POST /cli/agents/home-groups/add {\"group\": \"Work\", \"workspace\": \"$(cd "$WORK/proj" && pwd -P)/scout\"}"
run person home-group add Work already
check_has "already there: says so" "$OUT" "scout is in Home group Work already."
run person home-group add Work scout --dry-run
check_eq "--dry-run: dryRun sent" "$(sent)" 'owner POST /cli/agents/home-groups/add {"group": "Work", "workspace": "scout", "dryRun": true}'
check_has "--dry-run: says so" "$OUT" "DRY RUN: scout would go in Home group Work."
run person home-group add Work scout --json
check_eq "add --json: the daemon's answer" "$(python3 -c 'import json,sys; d=json.loads(sys.argv[1]); print(d["changed"], d["group"]["id"])' "$OUT")" "True h-work"

echo "== refusals and look-ups =="
run agent home-group add Work not-mine
check_eq "not its hire: exit 3" "$RC" 3
check_has "not its hire: the code" "$ERR" "Error (home_group_needs_person): only an agent you hired yourself"
check_has "not its hire: the Ask line" "$ERR" "Ask with: k2 permission request home-groups.add target=not-mine group=Work person=owner"
check_eq "the Ask line once" "$(grep -c '^Ask with: ' <<<"$ERR")" 1
run person home-group add Nope scout
check_eq "no such group: exit 4" "$RC" 4
check_has "no such group: the hint" "$ERR" "no Home group matches 'Nope'"
run person home-group add W scout
check_eq "two match: exit 4" "$RC" 4
touch "$WORK/empty"
run person home-group add Work scout --json
check_eq "none yet: exit 4" "$RC" 4
check_eq "none yet, JSON: the code" "$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["error"]["code"])' "$ERR")" "no_home_groups"
rm -f "$WORK/empty"

echo "== help, --, usage =="
for args in "home-group --help" "home-group -h" "home-group add -h" "home-group add Work scout --help"; do
    # shellcheck disable=SC2086
    run person $args
    check_eq "$args: exit 0" "$RC" 0
    check_has "$args: the help" "$OUT" "Home groups: a person's groups on Home"
    nothing_sent "$args"
done
run person home-group add -- -dash scout
check_eq "after --, a name: exit 0 ($ERR)" "$RC" 0
check_eq "after --, a name: sent as typed" "$(sent)" 'owner POST /cli/agents/home-groups/add {"group": "-dash", "workspace": "scout"}'
run person home-group add -- -h scout
check_eq "after --, -h is a name: not help" "$(sent | wc -l | tr -d ' ')" 1
for args in "home-group add Work" "home-group add" "home-group list extra" "home-group list --dry-run" "home-group nope" "home-group add Work scout --bogus"; do
    # shellcheck disable=SC2086
    run person $args
    check_eq "$args: exit 2" "$RC" 2
    check_has "$args: usage" "$ERR" "Error (usage)"
    nothing_sent "$args"
done

echo ""
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
