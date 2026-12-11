#!/usr/bin/env bash
# k2 hostchat recording install: the wait on the job the daemon accepted,
# against a stub daemon whose GET /cli/sew/recording answers are scripted.
#
# A new hosted server's provisioning saw `recording install` exit 3 about
# 4 s in while the daemon's job went on to install the recorder: the first
# poll read no progress (the daemon set it only once the first step began)
# and the wait took that for the end. The daemon now names the job in its
# answer and in progress.job; the wait ends only on that job's done or
# error.
#
# Covers:
#   1. No progress, then running, then done (all this job's): exit 0, not 3,
#      and it polled until done.
#   2. An earlier job's done, then this job's: it waits for its own.
#   3. This job's error: exit 3, the job's reason as the last stderr line.
#   4. An older daemon (no job in its answer): empty progress is pending,
#      then done: exit 0.
#   5. The job never shows (about 30 s of nothing): exit 3 with
#      recording_job_not_seen, not a bare exit.
# Fake values only. Never touches the real ~/.k2.
# cli-parity-timeout: 1200

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
assert_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }
assert_contains() { if grep -Fq -- "$3" <<<"$2"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }
assert_absent() { if grep -Fq -- "$3" <<<"$2"; then bad "$1 (unexpected $(printf %q "$3"))"; else ok "$1"; fi; }

WORK="$(mktemp -d -t k2-rec-wait-XXXXXX)"
STUB_PID=""
cleanup() {
    [ -n "$STUB_PID" ] && kill "$STUB_PID" 2>/dev/null || true
    rm -rf "$WORK"
}
trap cleanup EXIT

for v in $(env | grep -oE '^K(2|5)(SO)?_[A-Z0-9_]+'); do [ "$v" = "K5_CLI_UNDER_TEST" ] || unset "$v"; done

OWNER="owner-disk-token-recwait"
HOME2="$WORK/home"
mkdir -p "$HOME2/.k2"
echo "$OWNER" > "$HOME2/.k2/heartbeat.token"
chmod 600 "$HOME2/.k2/heartbeat.token"

# The stub: POST /cli/sew/recording/install answers $WORK/answer; each
# GET /cli/sew/recording answers the next line of $WORK/polls (the last
# line again once they run out). Every request goes to $WORK/reqs.jsonl.
python3 - "$WORK" "$OWNER" <<'PYEOF' &
import json, os, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

work, owner = sys.argv[1], sys.argv[2]

class H(BaseHTTPRequestHandler):
    def _go(self, method):
        length = int(self.headers.get("Content-Length", 0) or 0)
        body = self.rfile.read(length) if length else b""
        p = urllib.parse.urlparse(self.path).path
        auth = self.headers.get("Authorization") or ""
        with open(os.path.join(work, "reqs.jsonl"), "a") as f:
            f.write(json.dumps({"method": method, "path": p, "owner": auth == "Bearer " + owner}) + "\n")
        status, data = 200, None
        if method == "POST" and p == "/cli/sew/recording/install":
            data = open(os.path.join(work, "answer")).read().strip()
        elif method == "GET" and p == "/cli/sew/recording":
            polls = [l for l in open(os.path.join(work, "polls")).read().splitlines() if l.strip()]
            n_path = os.path.join(work, "polled")
            n = int(open(n_path).read()) if os.path.exists(n_path) else 0
            open(n_path, "w").write(str(n + 1))
            data = polls[min(n, len(polls) - 1)]
        else:
            status, data = 404, json.dumps({"error": "route not found"})
        raw = data.encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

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

owner() { env HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" "$K2_CLI" "$@" </dev/null; }
run() {
    set +e
    out="$("$@" 2>"$WORK/err")"; rc=$?
    err="$(cat "$WORK/err")"
    set -e
}
# scenario <POST answer> <poll answer>...: a fresh script and request log.
scenario() {
    printf '%s\n' "$1" > "$WORK/answer"; shift
    printf '%s\n' "$@" > "$WORK/polls"
    rm -f "$WORK/polled" "$WORK/reqs.jsonl"
}
polls() { if [ -f "$WORK/polled" ]; then cat "$WORK/polled"; else echo 0; fi; }
last_err_line() { printf '%s\n' "$err" | grep -v '^$' | tail -1; }

echo "== 1. no progress yet, then running, then done =="
scenario '{"ok":true,"state":"installing","job":"job-a"}' \
    '{"ok":true,"installed":false,"enabled":false,"flags":{"app_recording":true},"progress":null}' \
    '{"ok":true,"installed":false,"enabled":false,"flags":{"app_recording":true},"progress":{"step":"install","result":"running","at":5,"job":"job-a"}}' \
    '{"ok":true,"installed":true,"enabled":false,"version":{"recorder":"0.9.0"},"flags":{"app_recording":true},"progress":{"step":null,"result":"done","at":44,"job":"job-a"}}'
run owner hostchat recording install
assert_eq "null, running, done: exit 0 (was 3)" "$rc" "0"
assert_eq "it polled until done" "$(polls)" "3"
assert_contains "the status says installed, recording off" "$out" "recording:       off"
assert_contains "the recorder's version" "$out" "recorder:        0.9.0"
assert_eq "nothing on stderr" "$err" ""
if grep -q '"owner": false' "$WORK/reqs.jsonl"; then bad "every request carries the owner token"; else ok "every request carries the owner token"; fi

echo "== 2. an earlier job's done is not this job's =="
scenario '{"ok":true,"state":"installing","job":"job-b"}' \
    '{"ok":true,"installed":true,"enabled":false,"progress":{"step":null,"result":"done","at":1,"job":"job-old"}}' \
    '{"ok":true,"installed":true,"enabled":false,"progress":{"step":"queued","result":"running","at":2,"job":"job-b"}}' \
    '{"ok":true,"installed":true,"enabled":false,"progress":{"step":null,"result":"done","at":9,"job":"job-b"}}'
run owner hostchat recording install
assert_eq "stale done, then its own: exit 0" "$rc" "0"
assert_eq "it waited past the earlier job's done" "$(polls)" "3"

echo "== 3. this job's error: exit 3 with the reason =="
scenario '{"ok":true,"state":"installing","job":"job-c"}' \
    '{"ok":true,"installed":false,"enabled":false,"progress":{"step":"stage","result":"running","at":3,"job":"job-c"}}' \
    '{"ok":true,"installed":false,"enabled":false,"progress":{"step":"install","result":"error","error":"model_does_not_fit: 4787 > 4404; models that fit: none","at":9,"job":"job-c"},"lastError":"model_does_not_fit: 4787 > 4404; models that fit: none"}'
run owner hostchat recording install
assert_eq "error: exit 3" "$rc" "3"
assert_eq "it polled until the error" "$(polls)" "2"
assert_contains "the reason is the last stderr line" "$(last_err_line)" "model_does_not_fit: 4787 > 4404; models that fit: none"
assert_contains "the reason's code" "$(last_err_line)" '"error": "model_does_not_fit"'
run owner hostchat recording install --json
assert_eq "error --json: exit 3" "$rc" "3"
assert_contains "error --json: the reason on stderr too" "$(last_err_line)" "model_does_not_fit"

echo "== 4. an older daemon: no job, empty progress is pending =="
scenario '{"ok":true,"state":"installing"}' \
    '{"ok":true,"installed":false,"enabled":false,"progress":null}' \
    '{"ok":true,"installed":false,"enabled":false,"progress":{"step":"stage","result":"running","at":3}}' \
    '{"ok":true,"installed":true,"enabled":false,"progress":{"step":null,"result":"done","at":44}}'
run owner hostchat recording install
assert_eq "older daemon, null first: exit 0" "$rc" "0"
assert_eq "older daemon: polled until done" "$(polls)" "3"

echo "== 5. the job never shows: a clear failure =="
scenario '{"ok":true,"state":"installing","job":"job-e"}' \
    '{"ok":true,"installed":false,"enabled":false,"progress":{"step":null,"result":"done","at":1,"job":"job-old"}}'
run owner hostchat recording install
assert_eq "never seen: exit 3" "$rc" "3"
assert_eq "it waited out the grace (16 polls, about 30 s)" "$(polls)" "16"
assert_contains "never seen: named" "$(last_err_line)" '"error":"recording_job_not_seen"'
assert_contains "never seen: what to run" "$(last_err_line)" "hostchat recording status"

echo
echo "hostchat recording wait: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
