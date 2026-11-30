#!/usr/bin/env bash
# k2 daemon survive on|off against a stub daemon (0.46.20). Since 0.46.5 an
# unset terminal.ptyd means on, so `survive on` from unset (or on, or auto)
# changes nothing for running sessions and says so; only from off do the
# sessions already running stop at the next restart. `on` reads the setting
# first (GET /cli/settings/get), then POSTs /cli/settings/update; `off`
# only POSTs. A setting it can't read says what holds either way.
# Never touches the real ~/.k2 or the running daemon (HOME is a temp dir).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
assert_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }

WORK="$(mktemp -d -t k2-daemon-survive-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT
for v in $(env | grep -oE '^K2(SO)?_[A-Z0-9_]+'); do unset "$v"; done

export HOME="$WORK/home"
mkdir -p "$HOME/.k2"
PREV_FILE="$WORK/prev"   # the GET's answer body
LOG_FILE="$WORK/log"

cat >"$WORK/stub.py" <<'PY'
import json, os
from http.server import BaseHTTPRequestHandler, HTTPServer
class H(BaseHTTPRequestHandler):
    def _send(self, code, data):
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        path = self.path.split("?")[0]
        with open(os.environ["LOG_FILE"], "a") as f:
            f.write("GET %s\n" % path)
        if path == "/cli/settings/get":
            self._send(200, open(os.environ["PREV_FILE"], "rb").read())
        else:
            self._send(200, b'{"phase":"ready","version":"0.0.0-test"}')
    def do_POST(self):
        path = self.path.split("?")[0]
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with open(os.environ["LOG_FILE"], "a") as f:
            f.write("POST %s\n" % path)
        want = json.loads(body or b"{}").get("terminal", {}).get("ptyd")
        self._send(200, json.dumps({"terminal": {"ptyd": want}}).encode())
    def log_message(self, *_a):
        pass
HTTPServer(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
PY

PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
printf '{}' >"$PREV_FILE"
PREV_FILE="$PREV_FILE" LOG_FILE="$LOG_FILE" PORT="$PORT" python3 "$WORK/stub.py" &
STUB_PID=$!
for _i in $(seq 1 50); do
    curl -sf --connect-timeout 1 "http://127.0.0.1:${PORT}/boot-status" >/dev/null 2>&1 && break
    sleep 0.1
done
printf '%s\n' "$PORT" >"$HOME/.k2/daemon.port"

run() { : >"$LOG_FILE"; rc=0; out="$(env HOME="$HOME" K2_PORT="$PORT" K2_HOOK_TOKEN=test-token "$K2_CLI" daemon survive "$@" 2>&1)" || rc=$?; }
requests() { tr '\n' ';' <"$LOG_FILE"; }

ON="Agents keep running through updates and restarts: on."
SAME="Nothing changes for running sessions: they already run under k2-ptyd."
FROM_OFF="New agent sessions run under k2-ptyd; sessions already running stop at the next restart."
UNKNOWN="New agent sessions run under k2-ptyd; any session started while this was off stops at the next restart."

for prev in '{}' '{"terminal":{}}' '{"terminal":{"ptyd":"on"}}' '{"terminal":{"ptyd":"auto"}}'; do
    printf '%s' "$prev" >"$PREV_FILE"
    run on
    assert_eq "on from $prev: exit 0" "$rc" "0"
    assert_eq "on from $prev: nothing changes for running sessions" "$out" "$(printf '%s\n%s' "$ON" "$SAME")"
    assert_eq "on from $prev: reads, then writes" "$(requests)" "GET /cli/settings/get;POST /cli/settings/update;"
done
for prev in '{"terminal":{"ptyd":"off"}}' '{"terminal":{"ptyd":" OFF "}}'; do
    printf '%s' "$prev" >"$PREV_FILE"
    run on
    assert_eq "on from $prev: running sessions stop at the next restart" "$out" "$(printf '%s\n%s' "$ON" "$FROM_OFF")"
done
for prev in 'nope' '{"error":"owner only"}' '[1]'; do
    printf '%s' "$prev" >"$PREV_FILE"
    run on
    assert_eq "on, setting unreadable ($prev): exit 0" "$rc" "0"
    assert_eq "on, setting unreadable ($prev): what holds either way" "$out" "$(printf '%s\n%s' "$ON" "$UNKNOWN")"
done
run off
assert_eq "off: exit 0" "$rc" "0"
assert_eq "off: the line" "$out" "Agents keep running through updates and restarts: off. New sessions stop with the daemon."
assert_eq "off: no read, one write" "$(requests)" "POST /cli/settings/update;"

echo ""
echo "daemon_survive_switch: $pass passed, $fail failed"
[ "$fail" = 0 ]
