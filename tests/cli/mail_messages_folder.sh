#!/usr/bin/env bash
# `k2 mail messages` names the folder each result came from (0.47.6): a
# search with --query looks in every folder, and the daemon puts the
# folder on each message it found outside a one-folder read. The plain
# line ends " · in <folder>"; a message without one prints as before.
# The flags pass through as given (--folder, --query). No live daemon: a
# stub answers on loopback and logs the request line.
# Run with: bash tests/cli/mail_messages_folder.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"

[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }

pass=0
fail=0

assert_contains() {
    local label="$1" hay="$2" needle="$3"
    if <<<"$hay" grep -Fq -- "$needle"; then
        echo "  PASS: $label"
        pass=$((pass + 1))
    else
        echo "  FAIL: $label: missing '$needle' in: $hay" >&2
        fail=$((fail + 1))
    fi
}

assert_absent() {
    local label="$1" hay="$2" needle="$3"
    if <<<"$hay" grep -Fq -- "$needle"; then
        echo "  FAIL: $label: unexpected '$needle' in: $hay" >&2
        fail=$((fail + 1))
    else
        echo "  PASS: $label"
        pass=$((pass + 1))
    fi
}

WORKDIR="$(mktemp -d -t k2-mail-folder-XXXXXX)"
STUB_PID=""
# On any exit (an early failure too): stop the stub, remove the folder,
# and keep the test's own exit status.
cleanup() {
    local rc=$?
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORKDIR"
    exit "$rc"
}
trap cleanup EXIT

python3 - "$WORKDIR" >/dev/null 2>&1 <<'PY' &
import json, os, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

root = sys.argv[1]

class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        return
    def do_GET(self):
        with open(os.path.join(root, "requests.log"), "a") as f:
            f.write(self.path + "\n")
        if "query=nothing" in self.path:
            # A linked IMAP inbox with no All Mail folder: only its Inbox
            # was searched, and nothing was found.
            body = json.dumps({"ok": True, "count": 0, "messages": [], "searchedFolders": [
                {"address": "me@example.com", "folder": "INBOX",
                 "note": "Only the Inbox was searched: this mailbox has no All Mail folder"}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        body = json.dumps({"ok": True, "count": 2, "messages": [
            {"id": "m_one", "address": "me@example.com",
             "from": {"name": "Supplier", "address": "sales@example.net"},
             "subject": "Quote 1142", "date": "2026-12-01T10:00:00Z",
             "unread": True, "hasAttachment": False, "threadId": None,
             "folder": "Inbox/Quotes"},
            {"id": "m_two", "address": "me@example.com",
             "from": {"name": None, "address": "ops@example.org"},
             "subject": "Plain", "date": "2026-12-01T09:00:00Z",
             "unread": False, "hasAttachment": False, "threadId": None},
        ]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

httpd = HTTPServer(("127.0.0.1", 0), H)
# Written whole, then renamed: the test never reads a half-written port.
with open(os.path.join(root, "port.tmp"), "w") as f:
    f.write(str(httpd.server_address[1]))
os.replace(os.path.join(root, "port.tmp"), os.path.join(root, "port"))
httpd.serve_forever()
PY
STUB_PID=$!
for _ in $(seq 1 100); do
    [ -s "$WORKDIR/port" ] && break
    sleep 0.05
done
[ -s "$WORKDIR/port" ] || { echo "FAIL: stub never bound" >&2; exit 1; }
PORT_NUM="$(cat "$WORKDIR/port")"

# Nothing from the caller's session (K5_*/K2_* ports, hook sockets, tokens)
# reaches the CLI: only the stub.
RUN=(env -i PATH="$PATH" HOME="$WORKDIR" K2_PORT="$PORT_NUM" K2_HOOK_TOKEN=fake K2_PROJECT_PATH="$WORKDIR")

echo "== a search result names its folder =="
out="$("${RUN[@]}" "$K2_CLI" mail messages --query "quote 1142" 2>&1)"
one="$(<<<"$out" grep -F 'm_one' || true)"
two="$(<<<"$out" grep -F 'm_two' || true)"
assert_contains "the found message is listed" "$one" "m_one"
assert_contains "the found message's line ends with its folder" "$one" " · UNREAD · in Inbox/Quotes"
assert_contains "the message without a folder is listed" "$two" "m_two"
assert_absent "a message without a folder has no folder part" "$two" " · in "
assert_contains "the query went to the daemon" "$(cat "$WORKDIR/requests.log")" "query=quote+1142"
assert_absent "no folder was sent with a bare search" "$(cat "$WORKDIR/requests.log")" "folder="

echo "== --folder narrows it, and passes the name as typed =="
: > "$WORKDIR/requests.log"
"${RUN[@]}" "$K2_CLI" mail messages --folder "Inbox/Quotes" --query x >/dev/null 2>&1
assert_contains "the folder went to the daemon" "$(cat "$WORKDIR/requests.log")" "folder=Inbox%2FQuotes"

echo "== a search that stayed in the Inbox says so, also when it finds nothing =="
out="$("${RUN[@]}" "$K2_CLI" mail messages --query nothing 2>&1)"
assert_contains "nothing found" "$out" "No messages matching the filters."
assert_contains "the note names the inbox and says only its Inbox was searched" "$out" "note:     me@example.com: Only the Inbox was searched: this mailbox has no All Mail folder"

echo "== --json carries the field as the daemon sent it =="
out="$("${RUN[@]}" "$K2_CLI" mail messages --query x --json 2>&1)"
assert_contains "json folder" "$out" '"folder":"Inbox/Quotes"'

echo ""
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
