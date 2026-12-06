#!/usr/bin/env bash
# k2 vault ssh-key new|import|list|public and k2 vault ssh-config
# (vault-ssh-passport): what each sends, what it prints, and import's file:
# the key rides the request body (never an argument), and the file is
# removed only after the daemon said ok, and only with --remove-file.
#
# A stub daemon (python3 http.server) on loopback records every request and
# answers it. No real daemon, no ~/.k2, no keychain: HOME is a throwaway dir.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
expect_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got $(printf %q "$2") want $(printf %q "$3"))"; fi; }

SANDBOX="$(mktemp -d /tmp/k2sk-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$SANDBOX"
}
trap cleanup EXIT

cat > "$SANDBOX/stub.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlparse, parse_qs

LOG, PORTFILE = sys.argv[1], sys.argv[2]
PUB = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStubStubStubStubStubStubStubStubStubStubStu fleet"
KEY = {"ok": True, "name": "FLEET", "publicKey": PUB, "fingerprint": "SHA256:stubfp", "agentSocket": "/run/k2/k2-ssh-x/agent.sock", "use": "plain ssh signs with it"}

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def answer(self, body):
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        q.pop("token", None)
        with open(LOG, "a") as f:
            f.write(json.dumps({"method": self.command, "path": u.path, "query": q, "body": body}, sort_keys=True) + "\n")
        code, obj = 200, None
        if u.path in ("/cli/vault/ssh-key/new", "/cli/vault/ssh-key/import"):
            if (body or {}).get("name") == "REFUSED":
                code, obj = 400, {"error": {"code": "bad_value", "hint": "this doesn't read as an ssh private key"}}
            else:
                obj = KEY
        elif u.path == "/cli/vault/ssh-key/public":
            obj = KEY
        elif u.path == "/cli/vault/ssh-key/bind":
            h = (body or {}).get("hosts") or []
            obj = {"ok": True, "name": (body or {}).get("name"), "hosts": h if h else "any"}
        elif u.path == "/cli/vault/ssh-key/list":
            obj = {"keys": [{"name": "FLEET", "fingerprint": "SHA256:stubfp", "scope": {"kind": "workspace"}, "lastUse": {"at": "2026-12-06T00:40:00Z", "by": "job:w/deploy", "host": "ssh:SHA256:h"}, "hosts": ["k2e-*", "10.0.0.0/8"]}], "agentSocket": "/run/k2/k2-ssh-x/agent.sock"}
        elif u.path == "/cli/vault/ssh-config":
            obj = {"mode": "auto", "on": True, "why": "on: an agent's own environment", "file": "/h/.ssh/config.d/k2-vault.conf", "included": True, "keys": 1}
        elif u.path == "/cli/vault/ssh-config/set":
            obj = {"mode": (body or {}).get("mode"), "on": False, "why": "off: a person turned it off"}
        else:
            code, obj = 404, {"error": {"code": "not_found", "hint": u.path}}
        b = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)
    def do_GET(self):
        self.answer(None)
    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        self.answer(json.loads(self.rfile.read(n) or b"{}"))

srv = HTTPServer(("127.0.0.1", 0), H)
with open(PORTFILE, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PY

LOG="$SANDBOX/requests.jsonl"
: > "$LOG"
export HOME="$SANDBOX/h"
mkdir -p "$HOME/.k2"
python3 "$SANDBOX/stub.py" "$LOG" "$SANDBOX/port" &
STUB_PID=$!
for _ in $(seq 1 50); do [ -s "$SANDBOX/port" ] && break; sleep 0.1; done
[ -s "$SANDBOX/port" ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }
printf '%s' "$(cat "$SANDBOX/port")" > "$HOME/.k2/heartbeat.port"
printf '%s' "owner-test-token" > "$HOME/.k2/heartbeat.token"
cd "$SANDBOX"

last() { tail -1 "$LOG"; }
field() { python3 -c 'import json,sys; v=json.loads(sys.argv[1]); print(json.dumps(eval(sys.argv[2]), sort_keys=True))' "$1" "$2"; }
run() {
    set +e
    "$@" </dev/null >"$SANDBOX/out" 2>"$SANDBOX/err"
    RC=$?
    set -e
}

echo "== ssh-key new =="
# covers: vault ssh-key new
run "$K2" vault ssh-key new FLEET --comment fleet@akzm
expect_eq "new exits 0" "$RC" 0
expect_eq "new prints the public line" "$(cat "$SANDBOX/out")" "$(python3 -c 'print("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStubStubStubStubStubStubStubStubStubStubStu fleet")')"
grep -q 'SHA256:stubfp' "$SANDBOX/err" && ok "new says the fingerprint" || bad "no fingerprint: $(cat "$SANDBOX/err")"
expect_eq "new sends the name and comment, no value" "$(field "$(last)" '[v["method"], v["path"], v["body"]["name"], v["body"]["comment"], "valueB64" in v["body"]]')" '["POST", "/cli/vault/ssh-key/new", "FLEET", "fleet@akzm", false]'
# covers: vault ssh-key new --json
run "$K2" vault ssh-key new FLEET --json
expect_eq "new --json prints the answer" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["fingerprint"])' "$SANDBOX/out")" "SHA256:stubfp"

echo "== ssh-key import =="
printf -- '-----BEGIN OPENSSH PRIVATE KEY-----\nstub-private-body-line\n-----END OPENSSH PRIVATE KEY-----\n' > "$SANDBOX/id_test"
want_b64="$(python3 -c 'import base64,sys; print(base64.b64encode(open(sys.argv[1],"rb").read()).decode())' "$SANDBOX/id_test")"
# covers: vault ssh-key import
run "$K2" vault ssh-key import OLD --from "$SANDBOX/id_test"
expect_eq "import exits 0" "$RC" 0
expect_eq "import sends the file's bytes in the body" "$(field "$(last)" '[v["path"], v["body"]["name"], v["body"]["valueB64"]]')" "[\"/cli/vault/ssh-key/import\", \"OLD\", \"$want_b64\"]"
[ -f "$SANDBOX/id_test" ] && ok "without --remove-file (no terminal) the file stays" || bad "the file went without --remove-file"
grep -q 'still there' "$SANDBOX/err" && ok "import says the file is still there" || bad "no word on the file: $(cat "$SANDBOX/err")"
grep -q 'stub-private-body-line' "$SANDBOX/out" "$SANDBOX/err" && bad "the private key was printed" || ok "the private key is never printed"
# A refusal: the file stays, whatever the flag.
run "$K2" vault ssh-key import REFUSED --from "$SANDBOX/id_test" --remove-file
[ "$RC" != 0 ] && ok "a refused import fails ($RC)" || bad "a refused import exited 0"
[ -f "$SANDBOX/id_test" ] && ok "a refused import never removes the file" || bad "the file went after a refusal"
# covers: vault ssh-key import --json
run "$K2" vault ssh-key import OLD --from "$SANDBOX/id_test" --json
expect_eq "import --json prints the answer" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["name"])' "$SANDBOX/out")" "FLEET"
run "$K2" vault ssh-key import OLD --from "$SANDBOX/id_test" --remove-file
expect_eq "import --remove-file exits 0" "$RC" 0
[ ! -e "$SANDBOX/id_test" ] && ok "--remove-file removes it after the ok" || bad "the file is still there"
ln -s "$SANDBOX/nowhere" "$SANDBOX/link"
run "$K2" vault ssh-key import OLD --from "$SANDBOX/link" --remove-file
expect_eq "a link is refused" "$RC" 2
run "$K2" vault ssh-key import OLD
expect_eq "import needs --from" "$RC" 2
run "$K2" vault ssh-key import OLD --value abc
expect_eq "a key is never an argument" "$RC" 2
grep -q value_on_argv "$SANDBOX/err" && ok "value_on_argv" || bad "no value_on_argv: $(cat "$SANDBOX/err")"

echo "== ssh-key list / public =="
# covers: vault ssh-key list
run "$K2" vault ssh-key list
expect_eq "list exits 0" "$RC" 0
grep -q 'FLEET .*SHA256:stubfp' "$SANDBOX/out" && ok "list: name and fingerprint" || bad "list: $(cat "$SANDBOX/out")"
grep -q 'job:w/deploy' "$SANDBOX/out" && ok "list: the last use" || bad "list: no last use"
grep -q 'passport agent: /run/k2/k2-ssh-x/agent.sock' "$SANDBOX/out" && ok "list: the socket" || bad "list: no socket"
# covers: vault ssh-key list --json
run "$K2" vault ssh-key list --json
expect_eq "list --json prints the answer" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["keys"][0]["name"])' "$SANDBOX/out")" "FLEET"
# covers: vault ssh-key public --json
run "$K2" vault ssh-key public FLEET --json
expect_eq "public --json prints the answer" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["fingerprint"])' "$SANDBOX/out")" "SHA256:stubfp"
# covers: vault ssh-key public
run "$K2" vault ssh-key public FLEET --scope server
expect_eq "public exits 0" "$RC" 0
expect_eq "public asks by name and scope" "$(field "$(last)" '[v["method"], v["path"], v["query"]["name"], v["query"]["scope"]]')" '["GET", "/cli/vault/ssh-key/public", "FLEET", "server"]'
run "$K2" vault ssh-key list --from x
expect_eq "a flag the verb doesn't take is refused" "$RC" 2
before="$(wc -l < "$LOG")"
run "$K2" vault ssh-key --help
expect_eq "help exits 0" "$RC" 0
grep -q 'ssh-key new NAME' "$SANDBOX/out" && ok "help prints the page" || bad "help: $(head -3 "$SANDBOX/out")"
expect_eq "help sends nothing" "$(wc -l < "$LOG")" "$before"
run "$K2" vault ssh-key frob
expect_eq "an unknown ssh-key verb" "$RC" 2

echo "== ssh-key bind =="
run "$K2" vault ssh-key list
grep -q 'FLEET .*k2e-\*,10.0.0.0/8' "$SANDBOX/out" && ok "list: the bound hosts" || bad "list: no hosts: $(cat "$SANDBOX/out")"
# covers: vault ssh-key bind
run "$K2" vault ssh-key bind FLEET --hosts 'k2e-*, 10.0.0.0/8'
expect_eq "bind exits 0" "$RC" 0
expect_eq "bind sends the patterns" "$(field "$(last)" '[v["method"], v["path"], v["body"]["name"], v["body"]["hosts"]]')" '["POST", "/cli/vault/ssh-key/bind", "FLEET", ["k2e-*", "10.0.0.0/8"]]'
expect_eq "bind says what it signs for" "$(cat "$SANDBOX/out")" "FLEET: signs only for k2e-*, 10.0.0.0/8"
# covers: vault ssh-key bind --json
run "$K2" vault ssh-key bind FLEET --any --json
expect_eq "bind --any sends no patterns" "$(field "$(last)" 'v["body"]["hosts"]')" '[]'
expect_eq "bind --any --json prints the answer" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["hosts"])' "$SANDBOX/out")" "any"
run "$K2" vault ssh-key bind FLEET --any --hosts x
expect_eq "--hosts and --any together are refused" "$RC" 2
run "$K2" vault ssh-key bind FLEET
expect_eq "bind needs --hosts or --any" "$RC" 2

echo "== ssh-config =="
# covers: vault ssh-config
run "$K2" vault ssh-config
expect_eq "ssh-config exits 0" "$RC" 0
expect_eq "ssh-config reads the state" "$(field "$(last)" '[v["method"], v["path"]]')" '["GET", "/cli/vault/ssh-config"]'
grep -q '^on (mode auto)' "$SANDBOX/out" && ok "ssh-config: on, and why" || bad "ssh-config: $(cat "$SANDBOX/out")"
# covers: vault ssh-config --json
run "$K2" vault ssh-config --json
expect_eq "ssh-config --json prints the answer" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["mode"])' "$SANDBOX/out")" "auto"
run "$K2" vault ssh-config off
expect_eq "ssh-config off exits 0" "$RC" 0
expect_eq "ssh-config off sends the mode" "$(field "$(last)" '[v["method"], v["path"], v["body"]["mode"]]')" '["POST", "/cli/vault/ssh-config/set", "off"]'
run "$K2" vault ssh-config maybe
expect_eq "a mode that isn't one" "$RC" 2

echo
echo "vault_ssh_key: $pass passed, $fail failed"
[ "$fail" = 0 ]
