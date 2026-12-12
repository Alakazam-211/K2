#!/usr/bin/env bash
# phone-web-off: `k2 users pair-phone | phones | unpair-phone` against a real
# sandbox daemon (temp HOME, never ~/.k2), plus the QR drawing against a
# one-shot stub that returns a known matrix.
#
# Needs a built daemon: cargo build -p k2-daemon (see _sandbox_daemon.sh).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

# BUILD_DAEMON=1 builds the daemon first (a fresh K2 Compute checkout).
if [ "${BUILD_DAEMON:-0}" = "1" ]; then
    (cd "$PROJECT_ROOT" && cargo build -p k2-daemon)
fi

# The agent's CLI for section 2's passport: a stand-in that keeps its
# environment in a file and waits.
SHIM_DIR="$(mktemp -d -t k2-pair-shim-XXXXXX)"
cat >"$SHIM_DIR/claude" <<EOF
#!/bin/sh
case "\$1" in --version|-v|version) echo "0.0.0-shim"; exit 0 ;; esac
env >"$SHIM_DIR/claude.env"
exec cat
EOF
chmod +x "$SHIM_DIR/claude"
export K2_TEST_AGENT_SHIM_DIR="$SHIM_DIR"

# shellcheck source=_sandbox_daemon.sh
source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
trap '_sandbox_daemon_cleanup; rm -rf "$SHIM_DIR"' EXIT

fail=0
pass() { echo "  PASS: $1"; }
bad() { echo "  FAIL: $1" >&2; fail=1; }
contains() { if grep -Fq -- "$2" <<<"$3"; then pass "$1"; else bad "$1 (missing '$2' in: ${3:0:400})"; fi; }

k2() { HOME="$SANDBOX_HOME" K2SO_PORT="$K2SO_PORT" K2SO_TOKEN="$K2SO_TOKEN" "$K2" "$@"; }

printf 'password123\n' | k2 users add mobile --role member --password-stdin --keep-password >/dev/null

# 1. The owner token with no linked login and no --user: refused, exit 3.
set +e
out="$(k2 users pair-phone 2>&1)"; rc=$?
set -e
[ "$rc" = 3 ] && pass "no linked login exits 3" || bad "no linked login exit $rc: $out"
contains "the hint says how to link a login" "Your account" "$out"
contains "the code is named" "owner_login_not_linked" "$out"

# 2. 0.47.0 (as in 0.46.19): the owner token pairs a phone for any login
#    it names.
set +e
out="$(k2 users pair-phone --user mobile 2>&1)"; rc=$?
set -e
[ "$rc" = 0 ] && pass "the owner token pairs a phone for a login it names" || bad "owner token --user exit $rc: $out"
contains "the code is for that login" "Pairing code for mobile: K2P-" "$out"

#    An agent's passport can't, for the same login on the same server:
#    refused, exit 3, no code.
AGENT_WS="$SANDBOX_HOME/work/pair-agent"
mkdir -p "$SANDBOX_HOME/work"
k2 agent hire "$AGENT_WS" --name "Pairing agent" --json >"$SANDBOX_HOME/hire.json" 2>&1 || bad "hire the agent: $(cat "$SANDBOX_HOME/hire.json")"
k2 agent restart "$AGENT_WS" --harness claude --json >"$SANDBOX_HOME/restart.json" 2>&1 || bad "start the agent: $(cat "$SANDBOX_HOME/restart.json")"
for _ in $(seq 1 100); do grep -q '_HOOK_TOKEN=' "$SHIM_DIR/claude.env" 2>/dev/null && break; sleep 0.1; done
passport="$(sed -n 's/^K[25]_HOOK_TOKEN=//p' "$SHIM_DIR/claude.env" | head -1)"
session_id="$(sed -n 's/^K[25]_SESSION_ID=//p' "$SHIM_DIR/claude.env" | head -1)"
if [ -z "$passport" ] || [ -z "$session_id" ]; then echo "FAIL: the agent's session has no passport" >&2; exit 1; fi
as_agent() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_HOST=127.0.0.1 K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$passport" \
        K2_SESSION_ID="$session_id" K2_HOOK_SOCK="$SHIM_DIR/not-a-socket.sock" K2_PROJECT_PATH="$AGENT_WS" "$K2" "$@"
}
set +e
out="$(as_agent whoami 2>&1)"; rc=$?
set -e
[ "$rc" = 0 ] && pass "the passport is live (whoami)" || bad "whoami with the passport exit $rc: $out"
for words in "--user mobile" ""; do
    set +e
    # shellcheck disable=SC2086 # words, split on purpose
    out="$(as_agent users pair-phone $words 2>&1)"; rc=$?
    set -e
    [ "$rc" = 3 ] && pass "an agent's passport can't pair a phone ($words): exit 3" || bad "agent pair-phone $words exit $rc: $out"
    if grep -q 'K2P-' <<<"$out"; then bad "an agent got a pairing code: $out"; else pass "no code for the agent ($words)"; fi
done

#    The login pairs itself from its own sign-in (its password typed
#    again), on the daemon route the Companion and the CLI use.
session="$(curl -sS -X POST "http://127.0.0.1:${K2SO_PORT}/cli/auth/login" -H 'Content-Type: application/json' \
    --data-raw '{"username":"mobile","password":"password123"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')"
json="$(curl -sS -X POST "http://127.0.0.1:${K2SO_PORT}/cli/auth/device/pair-code" -H 'Content-Type: application/json' \
    -H "Authorization: Bearer ${session}" --data-raw '{"password":"password123"}')"
#    A login still pairs only itself: naming anyone else's is refused.
printf 'password123\n' | k2 users add other --role member --password-stdin --keep-password >/dev/null
out="$(curl -sS -X POST "http://127.0.0.1:${K2SO_PORT}/cli/auth/device/pair-code" -H 'Content-Type: application/json' \
    -H "Authorization: Bearer ${session}" --data-raw '{"user":"other","password":"password123"}')"
contains "a login naming someone else's is refused" "own_sign_in_required" "$out"
contains "that refusal says it can't be requested" "It can't be requested." "$out"
code="$(python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["ok"] is True and d["user"]=="mobile", d; print(d["code"])' "$json")"

# 3. Redeem it like the phone would, then list and unpair.
curl -sS -X POST "http://127.0.0.1:${K2SO_PORT}/cli/auth/device/pair" -H 'Content-Type: application/json' \
    --data-raw "{\"code\":\"${code}\",\"device\":{\"id\":\"cli-test-1\",\"name\":\"Bad\\u202Ename\"}}" >"$SANDBOX_HOME/pair.json"
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["ok"] is True, d; assert d["device"]["name"]=="Badname", d' "$SANDBOX_HOME/pair.json" \
    && pass "the phone pairs; the name loses its bidi character" || bad "pair: $(cat "$SANDBOX_HOME/pair.json")"
out="$(k2 users phones)"
contains "phones lists it" "Badname" "$out"
contains "phones names the login" "mobile" "$out"
contains "phones names the minter" "user:mobile" "$out"
if grep -Fq "paired from the owner token" <<<"$out"; then bad "a login's own pairing is listed for review: $out"; else pass "a login's own pairing needs no review"; fi
id="$(k2 users phones --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["devices"][0]["id"])')"
out="$(k2 users unpair-phone "$id")"
contains "unpair-phone ends it" "Unpaired phone $id" "$out"
out="$(k2 users phones)"
contains "nothing left" "No paired phones." "$out"
set +e
out="$(k2 users unpair-phone "$id" 2>&1)"; rc=$?
set -e
[ "$rc" = 3 ] && pass "unpairing again exits 3" || bad "unpair again exit $rc: $out"
set +e
k2 users unpair-phone >/dev/null 2>&1; rc=$?
set -e
[ "$rc" = 2 ] && pass "unpair-phone without an id is usage (2)" || bad "usage exit $rc"

# 4. The QR is drawn from the daemon's matrix (stub returns a 2x2 test
#    matrix: dark top-left and bottom-right).
stub_port_file="$SANDBOX_HOME/stub.port"
python3 - "$stub_port_file" <<'PY' &
import http.server, json, sys
body = json.dumps({"ok": True, "code": "K2P-AAAAA-BBBBB-CCCCC-DDDDD", "user": "mobile",
                   "expiresAt": "2026-10-24T00:10:00Z", "expiresInSecs": 600, "host": "oona.k2.dev",
                   "pairUrl": "https://oona.k2.dev/pair#K2P-AAAAA-BBBBB-CCCCC-DDDDD",
                   "qr": {"size": 2, "rows": ["10", "01"]}}).encode()
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def log_message(self, *a):
        pass
s = http.server.HTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1], "w").write(str(s.server_address[1]))
s.handle_request()
PY
stub_pid=$!
for _ in $(seq 1 50); do [ -s "$stub_port_file" ] && break; sleep 0.1; done
out="$(HOME="$SANDBOX_HOME" K2SO_PORT="$(cat "$stub_port_file")" K2SO_TOKEN="$K2SO_TOKEN" "$K2" users pair-phone --user mobile)"
wait "$stub_pid" || true
contains "prints the link" "Link: https://oona.k2.dev/pair#K2P-AAAAA-BBBBB-CCCCC-DDDDD" "$out"
# 2x2 + 2-module quiet zone = 6 wide, 3 text rows. Light = ink (dark
# terminal): row pair 0 (quiet) full; row pair 1 = rows 0,1 of the matrix.
want_mid="$(printf '\xe2\x96\x88\xe2\x96\x88\xe2\x96\x84\xe2\x96\x80\xe2\x96\x88\xe2\x96\x88')"
contains "the matrix is drawn with half blocks" "$want_mid" "$out"

# 5. 0.46.20: phones paired from the owner token without this computer's
#    own check are listed for review (a stub answers the list).
stub_port_file="$SANDBOX_HOME/stub2.port"
python3 - "$stub_port_file" <<'PY' &
import http.server, json, sys
dev = lambda i, u, n, by, again, gf=False: {"id": i, "username": u, "deviceId": "d-" + i, "name": n, "createdAt": "2026-11-01T10:00:00Z",
                                 "expiresAt": "2026-12-01T10:00:00Z", "maxExpiresAt": "2027-04-30T10:00:00Z", "pairedBy": by,
                                 "pairedWithPresence": not again, "pairAgain": again, "grandfathered": gf,
                                 "lastUsedAt": "2026-11-20T10:00:00Z", "current": False}
body = json.dumps({"ok": True, "pairAs": {"user": None, "needsPassword": False},
                   "devices": [dev("s-old", "ada", "Old phone", "owner-token", True),
                               dev("s-boss", "boss", "Boss phone", "owner-token", False, True),
                               dev("s-own", "bob", "Own phone", "user:bob", False)]}).encode()
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def log_message(self, *a):
        pass
s = http.server.HTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1], "w").write(str(s.server_address[1]))
s.handle_request()
PY
stub_pid=$!
for _ in $(seq 1 50); do [ -s "$stub_port_file" ] && break; sleep 0.1; done
out="$(HOME="$SANDBOX_HOME" K2SO_PORT="$(cat "$stub_port_file")" K2SO_TOKEN="$K2SO_TOKEN" "$K2" users phones)"
wait "$stub_pid" || true
contains "the review line counts them" "2 phone(s) paired from the owner token before this update, to review:" "$out"
contains "the review lists the kept phone" "  s-boss  boss  Boss phone  paired 2026-11-01  last used about 2026-11-20  kept automatically after this update" "$out"
contains "the review lists the waiting phone" "  s-old  ada  Old phone  paired 2026-11-01  last used about 2026-11-20  needs keep for chat, calls and remote desktop" "$out"
contains "the review says how" "Keep one: k2 users phones keep <id>." "$out"
if grep -Fq "  s-own  bob  Own phone" <<<"$out"; then bad "a login's own pairing is in the review: $out"; else pass "a login's own pairing is not in the review"; fi
set +e
k2 users phones keep >/dev/null 2>&1; rc=$?
set -e
[ "$rc" = 2 ] && pass "phones keep without an id is usage (2)" || bad "keep usage exit $rc"

[ "$fail" = 0 ] || { echo "users_pair_phone: FAILED" >&2; exit 1; }
echo "users_pair_phone: OK"
