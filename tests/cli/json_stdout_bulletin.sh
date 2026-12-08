#!/usr/bin/env bash
# --json verbs print the daemon's JSON alone on stdout, also while today's
# Org Chart bulletin is unread: the CLI's own line about it ("K2 bulletin for
# <day> is unread: …") goes to stderr. 0.47.0's release read
# `k2 compute nodes --json` with stderr mixed in and got "Extra data: line 2
# column 1"; release-gates.sh now reads stdout alone, and this keeps the CLI's
# side of that contract: stdout parses as one JSON value, whole.
#
# The daemon is a stub that adds `"bulletin":{"day":…,"unread":true,"key":…}`
# to every answer, as the daemon does for an agent. The CLI runs with a clean
# environment (env -i, a temp HOME), so it can only reach the stub.
# Run with: bash tests/cli/json_stdout_bulletin.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }
PY="$(command -v python3)" || { echo "FAIL: python3 is required" >&2; exit 1; }

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-json-bulletin-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT
mkdir -p "$WORK/tmp"

cat >"$WORK/stub.py" <<'PY'
import json, os
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlsplit
KEY_FILE = os.environ["KEY_FILE"]
BULLETIN = lambda: {"day": "2026-12-07", "unread": True, "key": open(KEY_FILE).read().strip()}
NODE = {"name": "k2n7-vin", "os": "linux", "arch": "x86_64", "online": True, "state": "active",
        "offer": {}, "grant": {}, "host": {"distro": "ubuntu"}}
ANSWERS = {
    "/cli/compute/nodes": lambda: {"nodes": [NODE], "allowNodes": [], "ticketSupported": False, "waitingCodes": []},
    "/cli/compute/nodes/info": lambda: dict(NODE, node="k2n7-vin"),
    "/cli/compute/status": lambda: {"nodes": [NODE], "controller": {}, "jobs": []},
}
class H(BaseHTTPRequestHandler):
    def _answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        path = urlsplit(self.path).path
        make = ANSWERS.get(path)
        if make is None:
            body, code = {"ok": False, "error": {"code": "not_found", "hint": path}}, 404
        else:
            body, code = make(), 200
        body["bulletin"] = BULLETIN()
        data = json.dumps(body, separators=(",", ":")).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        self._answer()
    def do_POST(self):
        self._answer()
    def log_message(self, *_a):
        pass
HTTPServer(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
PY
PORT="$("$PY" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
KEY_FILE="$WORK/key"
echo cafe0001 >"$KEY_FILE"
KEY_FILE="$KEY_FILE" PORT="$PORT" "$PY" "$WORK/stub.py" &
STUB_PID=$!
up=0
for _i in $(seq 1 50); do
    if curl -s --connect-timeout 1 -o /dev/null "http://127.0.0.1:${PORT}/up"; then up=1; break; fi
    sleep 0.1
done
[ "$up" = 1 ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }

mkdir -p "$WORK/home/.k2"
printf '%s' "owner-tok-4e1a" >"$WORK/home/.k2/heartbeat.token"
chmod 600 "$WORK/home/.k2/heartbeat.token"
printf '%s' "$PORT" >"$WORK/home/.k2/heartbeat.port"

PYDIR="$(dirname "$PY")"
# The product and command names are the brand's (K2/k2, K5/k5): either.
is_bulletin() { [[ "$1" =~ ^K[25]\ bulletin\ for\ 2026-12-07\ is\ unread:\ k[25]\ organization\ bulletin$ ]]; }
n=0
# json_verb <label> <k2 args…>: exit 0, stdout one JSON value (whole), the
# bulletin line on stderr alone. Each run gets a new key, so the line's
# 30-minute stamp never hides it.
json_verb() {
    local label="$1" out err rc
    shift
    n=$((n + 1))
    printf 'cafe%04x\n' "$n" >"$KEY_FILE"
    set +e
    out="$(cd "$WORK" && env -i PATH="$PYDIR:/usr/bin:/bin" HOME="$WORK/home" TMPDIR="$WORK/tmp" "$K2_CLI" "$@" 2>"$WORK/err" </dev/null)"
    rc=$?
    set -e
    err="$(cat "$WORK/err")"
    if [ "$rc" = 0 ]; then ok "$label: exit 0"; else bad "$label: exit $rc" "$err"; fi
    if printf '%s' "$out" | "$PY" -c 'import json,sys; v=json.loads(sys.stdin.read()); sys.exit(0 if isinstance(v, dict) and v.get("bulletin", {}).get("unread") is True else 1)' 2>"$WORK/perr"; then
        ok "$label: stdout parses as one JSON value, whole (the daemon's, bulletin field and all)"
    else
        bad "$label: stdout is not one JSON value" "$(cat "$WORK/perr" | tail -1); stdout: $(printf %q "$out" | head -c 300)"
    fi
    if is_bulletin "$err"; then ok "$label: the bulletin line is on stderr, alone"; else bad "$label: stderr" "$(printf %q "$err")"; fi
}

echo "== --json with an unread bulletin pending =="
json_verb "compute nodes --json" compute nodes --json
json_verb "compute info <node> --json" compute info k2n7-vin --json

echo "== without --json the bulletin line is still stderr's (stdout is the table) =="
printf 'cafe%04x\n' 999 >"$KEY_FILE"
set +e
out="$(cd "$WORK" && env -i PATH="$PYDIR:/usr/bin:/bin" HOME="$WORK/home" TMPDIR="$WORK/tmp" "$K2_CLI" compute nodes 2>"$WORK/err" </dev/null)"
rc=$?
set -e
[ "$rc" = 0 ] && printf '%s\n' "$out" | grep -q "k2n7-vin" && ! printf '%s\n' "$out" | grep -q "bulletin" \
    && ok "compute nodes: the table on stdout, no bulletin line in it" || bad "compute nodes (rc=$rc)" "$(printf %q "$out")"
is_bulletin "$(cat "$WORK/err")" && ok "compute nodes: the bulletin line on stderr" || bad "compute nodes: stderr" "$(cat "$WORK/err")"

echo
echo "json_stdout_bulletin: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
