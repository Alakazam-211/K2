#!/usr/bin/env bash
# k2 compute run --secret and the vault.grant-compute card (0.46.20): CLI
# shapes against a tiny stub daemon on loopback (python3 http.server). No
# real daemon, no ~/.k2, no keychain: HOME is a throwaway dir.
#
# Covers: `--secret NAME` sends {"name": NAME} (and `NAME=VAR` its env);
# secret_not_granted with the daemon's permission object exits 3, keeps the
# owner's command in the error line and ends with "Ask with: k2 permission
# request vault.grant-compute node=<node> secret=NAME --why …" (and the
# envName= form); never a value on any line. `k2 study permissions` lists
# the card. (The daemon's own tests pin the refusal's fields and the
# mapping from the refused body to the line.)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
expect_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got $(printf %q "$2") want $(printf %q "$3"))"; fi; }
expect_has() { if grep -Fq -- "$3" <<<"$2"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }
expect_not() { if grep -Fq -- "$3" <<<"$2"; then bad "$1 (found $(printf %q "$3"))"; else ok "$1"; fi; }

SANDBOX="$(mktemp -d /tmp/k2gcc-cli-XXXXXX)"
STUB_PID=""
cleanup() {
    [ -n "$STUB_PID" ] && kill "$STUB_PID" 2>/dev/null || true
    rm -rf "$SANDBOX"
}
trap cleanup EXIT

cat > "$SANDBOX/stub.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlparse

LOG = sys.argv[1]

def refusal(body):
    s = (body.get("secrets") or [{}])[0]
    name, env = s.get("name"), s.get("env")
    params = {"node": "rig4", "secret": name}
    tail = "permission request vault.grant-compute"
    if env:
        params["envName"] = env
        tail += " envName=" + env
    tail += " node=rig4 secret=%s --why \"<what you need it for>\"" % name
    hint = ("%s isn't granted to workspace builder's compute jobs on 'rig4'. Only a person can grant it: ask your owner on a card "
            "(the line below; the owner allows it at the desktop), or ask them to run: k2 vault grant %s --scope ws:builder "
            "--to compute:builder/rig4 --as env --env-name %s" % (name, name, env or name))
    err = {"code": "secret_not_granted", "hint": hint, "secret": name, "node": "rig4"}
    if env:
        err["envName"] = env
    return {"error": err, "permission": {"action": "vault.grant-compute", "params": params, "approvers": "owner", "command": "k2 " + tail, "tail": tail}}

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def reply(self, code, obj):
        b = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)
    def do_GET(self):
        return self.reply(404, {"error": {"code": "not_found", "hint": self.path}})
    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(n) or b"{}")
        u = urlparse(self.path)
        with open(LOG, "a") as f:
            f.write(json.dumps({"path": u.path, "body": body}) + "\n")
        if u.path == "/cli/compute/run":
            return self.reply(403, refusal(body))
        return self.reply(404, {"error": {"code": "not_found", "hint": u.path}})

srv = HTTPServer(("127.0.0.1", 0), H)
with open(sys.argv[2], "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PY

LOG="$SANDBOX/requests.jsonl"
: > "$LOG"
python3 "$SANDBOX/stub.py" "$LOG" "$SANDBOX/port" &
STUB_PID=$!
for _ in $(seq 1 50); do [ -s "$SANDBOX/port" ] && break; sleep 0.1; done
PORT="$(cat "$SANDBOX/port")"

export HOME="$SANDBOX/home"
mkdir -p "$HOME/.k2"
printf '%s' "$PORT" > "$HOME/.k2/heartbeat.port"
printf '%s' "owner-test-token" > "$HOME/.k2/heartbeat.token"
cd "$SANDBOX"

last_secrets() { tail -1 "$LOG" | python3 -c 'import json,sys; v=json.load(sys.stdin); print(json.dumps(v["body"].get("secrets"), sort_keys=True))'; }

echo "== secret_not_granted: exit 3, ends with the card's line =="
set +e
err="$("$K2" compute run rig4 --no-source --workspace builder --secret STAGING_KEY -- true 2>&1 >/dev/null)"; rc=$?
set -e
expect_eq "the request went" "$(tail -1 "$LOG" | python3 -c 'import json,sys; print(json.load(sys.stdin)["path"])')" "/cli/compute/run"
expect_eq "it named the secret" "$(last_secrets)" '[{"name": "STAGING_KEY"}]'
expect_eq "exits 3" "$rc" "3"
expect_has "the code" "$err" "secret_not_granted"
expect_has "the owner's command stays" "$err" "k2 vault grant STAGING_KEY --scope ws:builder --to compute:builder/rig4 --as env"
expect_eq "it ends with the ask" "$(printf '%s\n' "$err" | tail -1)" "Ask with: k2 permission request vault.grant-compute node=rig4 secret=STAGING_KEY --why \"<what you need it for>\""
expect_not "never \"It can't be requested.\"" "$err" "It can't be requested."

echo "== another env name: the card names it =="
set +e
err="$("$K2" compute run rig4 --no-source --workspace builder --secret STAGING_KEY=DEPLOY_TOKEN -- true 2>&1 >/dev/null)"; rc=$?
set -e
expect_eq "it named the env" "$(last_secrets)" '[{"env": "DEPLOY_TOKEN", "name": "STAGING_KEY"}]'
expect_eq "exits 3" "$rc" "3"
expect_eq "it ends with the ask, envName too" "$(printf '%s\n' "$err" | tail -1)" "Ask with: k2 permission request vault.grant-compute envName=DEPLOY_TOKEN node=rig4 secret=STAGING_KEY --why \"<what you need it for>\""

echo "== the study page lists the card =="
# The page is reached only while cards are on; the bash function holds it.
page="$(sed -n '/^_study_page_permissions() {$/,/^}$/p' "$CLI_BASH_SOURCE")"
expect_has "study: the section" "$page" "## A secret for your compute jobs"
expect_has "study: the line" "$page" "k2 permission request vault.grant-compute node=<node> secret=NAME --why"
expect_has "study: the owner at the desktop" "$page" "allows it at the desktop"

echo ""
echo "compute_secret_card_cli: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
