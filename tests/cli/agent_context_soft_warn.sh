#!/usr/bin/env bash
# `k2 agent context list` with the daemon's `softWarn: true` names the
# condition on stderr: the composed size and the 64 KiB soft limit, never a
# bare "warning: True" (agent feedback 187af6c8, 0.46.18). With no size in
# the answer it still names the limit; `softWarn: false` prints nothing.
#
# How: a python stub daemon on a free loopback port answers GET
# /cli/context/layers with the body in $WORK/reply. HOME is a temp dir, no
# real daemon, no network. Loud: every failure is named and the script
# exits 1.
# Run with: bash tests/cli/agent_context_soft_warn.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-ctx-soft-warn-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "${STUB_PID:-}" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
    hermetic_cli_cleanup
}
trap cleanup EXIT
mkdir -p "$WORK/proj/.k2"

python3 - "$WORK" <<'PYEOF' &
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
work = sys.argv[1]
class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def do_GET(self):
        body = open(work + "/reply", "rb").read()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
srv = HTTPServer(("127.0.0.1", 0), H)
with open(work + "/port", "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
for _ in $(seq 1 50); do
    [ -s "$WORK/port" ] && break
    sleep 0.1
done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon never wrote its port" >&2; exit 1; }
export K2_PORT="$(cat "$WORK/port")"
export K2_HOOK_TOKEN="owner-token-for-test"
export K2_PROJECT_PATH="$WORK/proj"
cd "$WORK/proj"

# row <label> <reply json> <want stderr>
row() {
    local label="$1" want="$3" rc
    printf '%s' "$2" >"$WORK/reply"
    set +e
    "$K2" agent context list </dev/null >"$WORK/out" 2>"$WORK/err"
    rc=$?
    set -e
    [ "$rc" -eq 0 ] && ok "$label: exit 0" || bad "$label: exit $rc"
    if [ "$(cat "$WORK/err")" = "$want" ]; then
        ok "$label: stderr"
    else
        bad "$label: stderr is"; sed 's/^/      | /' "$WORK/err" >&2
    fi
    grep -q 'True' "$WORK/err" && bad "$label: a bare True on stderr" || ok "$label: no bare True"
}

row "softWarn true with the size" \
    '{"ok":true,"softWarn":true,"composedBytes":90112,"pinned":[],"layers":[]}' \
    "warning: the composed context is 90112 bytes, over the 65536-byte soft limit (64 KiB): every session reads all of it (k2 agent context list shows the layers; k2 agent context off <id> turns one off)"
row "softWarn true, no size" \
    '{"ok":true,"softWarn":true,"pinned":[],"layers":[]}' \
    "warning: the composed context is over the 65536-byte soft limit (64 KiB): every session reads all of it (k2 agent context list shows the layers; k2 agent context off <id> turns one off)"
row "softWarn false" \
    '{"ok":true,"softWarn":false,"composedBytes":10,"pinned":[],"layers":[]}' \
    ""

echo "agent context soft warning: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
