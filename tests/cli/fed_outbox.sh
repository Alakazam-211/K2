#!/usr/bin/env bash
# `k2 fed outbox` (0.47.1, field report 12-06: one stuck message held 63):
#   - the summary shows each peer's head message: its id, who it is for,
#     its tries and refusals, and its last error;
#   - `outbox dead` lists every dead letter (when, peer, to, id, reason);
#   - `outbox drop <id>` is one POST of {"id"} to /cli/federation/outbox/drop
#     with the owner token (a person) or the passport (a session): exit 0
#     dropped, 3 owner_only (the card's Ask with: closes it), 2 a usage
#     mistake, 1 anything else; no id is a usage line and sends nothing;
#   - in a session `outbox` and `outbox dead` stay the owner's (exit 3,
#     nothing sent); an unknown outbox word is a usage line, exit 2.
#
# A stub daemon logs every request line, its Authorization header and its
# body. No real daemon, no real home.
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env

T="$(cd "$(mktemp -d -t k2-fed-outbox-XXXXXX)" && pwd -P)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$T"
    hermetic_cli_cleanup
}
trap cleanup EXIT
pass=0
die() { echo "FAIL: $*" >&2; [ -f "$T/requests.log" ] && sed 's/^/  request: /' "$T/requests.log" >&2; exit 1; }
ok() { pass=$((pass + 1)); }

OWNER="owner-token-fed-outbox"
SESSION="sess-abc.passport1"
HEAD="5678efgh-0000-4000-8000-000000000002"
DEAD="1234abcd-0000-4000-8000-000000000001"

cat > "$T/stub.py" <<'PY'
import http.server, json, sys
log, portfile, owner, head, dead = sys.argv[1:6]
OUTBOX = {
    "peers": [{
        "fingerprint": "ab" * 32, "label": "far", "subdomain": "far",
        "queued": 63, "oldest_age_secs": 7200,
        "head": {"msg_uuid": head, "to": "sam", "age_secs": 7200, "tries": 7, "refusals": 7,
                 "last_error": "2xx but undelivered: spawn_failed", "last_try_at": "2026-12-07T10:00:00+00:00"},
        "dead": 1,
        "dead_letters": [{"msg_uuid": dead, "reason": "not delivered: workspace_not_found",
                          "dead_at": "2026-12-07T09:00:00+00:00", "to": "Sam"}],
    }],
    "total_queued": 63, "total_dead": 1,
}
class H(http.server.BaseHTTPRequestHandler):
    def _go(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode() if n else ""
        auth = self.headers.get("Authorization") or ""
        with open(log, "a") as f:
            f.write(self.command + " " + self.path + " " + auth + " " + body + "\n")
        status, out = 200, {}
        if self.path == "/cli/federation/outbox":
            out = OUTBOX
        elif self.path == "/cli/federation/outbox/drop":
            want = json.loads(body or "{}").get("id", "")
            if auth != "Bearer " + owner:
                status, out = 403, {"ok": False, "error": {"code": "owner_only", "hint": "taking a message out of the federation outbox is the server owner's or an Admin's"}}
            elif want == "nope1234":
                status, out = 404, {"ok": False, "error": {"code": "not_found", "hint": "no queued message nope1234"}}
            elif len(want) < 8:
                status, out = 400, {"ok": False, "error": {"code": "bad_id", "hint": "'" + want + "' is not a message id"}}
            else:
                out = {"ok": True, "dropped": head, "peer": "ab" * 32, "to": "sam", "queued": 62,
                       "hint": "dropped; the 62 message(s) behind it to that server go now"}
        data = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = _go
    def log_message(self, *a):
        pass
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
with open(portfile, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PY
python3 "$T/stub.py" "$T/requests.log" "$T/stub.port" "$OWNER" "$HEAD" "$DEAD" &
STUB_PID=$!
for _ in $(seq 1 100); do [ -s "$T/stub.port" ] && break; sleep 0.05; done
[ -s "$T/stub.port" ] || die "the stub daemon did not start"
STUB_PORT="$(cat "$T/stub.port")"

WS="$T/ws"
mkdir -p "$WS/.k2" "$HOME/.k2"
printf '%s\n' "$OWNER" > "$HOME/.k2/daemon.token"

# fed <session|person> <args...>: sets RC, OUT, ERR; leaves requests.log.
fed() {
    local who="$1"; shift
    : > "$T/requests.log"
    local -a envs=(K2_PORT="$STUB_PORT" K2_PROJECT_PATH="$WS")
    [ "$who" = session ] && envs+=(K2_HOOK_TOKEN="$SESSION")
    RC=0
    OUT="$(env -u K2_HOOK_TOKEN -u K2SO_HOOK_TOKEN -u K2_HOOK_SOCK -u K2SO_HOOK_SOCK -u K2SO_PORT \
        "${envs[@]}" bash "$K2_CLI" fed "$@" 2>"$T/stderr")" || RC=$?
    ERR="$(cat "$T/stderr")"
}
sent_nothing() { [ ! -s "$T/requests.log" ] || die "$1: a request was sent"; ok; }
sent_line() { # sent_line <case> <exact log line>
    grep -qxF -- "$2" "$T/requests.log" || die "$1: wanted the request: $2"
    [ "$(wc -l < "$T/requests.log" | tr -d ' ')" = 1 ] || die "$1: more than one request"
    ok
}

# ── The summary: the head's tries and last error.
fed person outbox
[ "$RC" = 0 ] || die "outbox: exit $RC ($ERR)"
ok
want="far: 63 queued (oldest 7200s), 1 dead-lettered
  head 5678efgh… to sam: 7 tries, 7 refused, last error: 2xx but undelivered: spawn_failed
  dead 1234abcd… — not delivered: workspace_not_found
total queued: 63"
[ "$OUT" = "$want" ] || die "outbox: printed: $OUT"
ok
sent_line "outbox" "GET /cli/federation/outbox Bearer $OWNER "

# ── Every dead letter.
fed person outbox dead
[ "$RC" = 0 ] || die "outbox dead: exit $RC ($ERR)"
ok
want="2026-12-07T09:00:00+00:00  far  to Sam  $DEAD
    not delivered: workspace_not_found"
[ "$OUT" = "$want" ] || die "outbox dead: printed: $OUT"
ok
sent_line "outbox dead" "GET /cli/federation/outbox Bearer $OWNER "

# ── drop, as the owner: one POST of the id.
fed person outbox drop 5678efgh
[ "$RC" = 0 ] || die "drop: exit $RC ($ERR)"
ok
[ "$OUT" = "dropped $HEAD (to sam): dropped; the 62 message(s) behind it to that server go now" ] || die "drop: printed: $OUT"
ok
sent_line "drop" "POST /cli/federation/outbox/drop Bearer $OWNER {\"id\": \"5678efgh\"}"

fed person outbox drop nope1234
[ "$RC" = 1 ] || die "drop not found: exit $RC ($ERR)"
ok
[ "$ERR" = "k2 fed outbox drop: no queued message nope1234" ] || die "drop not found: $ERR"
ok

fed person outbox drop abc
[ "$RC" = 2 ] || die "drop bad id: exit $RC ($ERR)"
ok

fed person outbox drop
[ "$RC" = 2 ] || die "drop no id: exit $RC"
ok
case "$ERR" in "usage: k2 fed outbox drop <id>"*) ok ;; *) die "drop no id: $ERR" ;; esac
sent_nothing "drop no id"

fed person outbox nonsense
[ "$RC" = 2 ] || die "outbox nonsense: exit $RC"
ok
[ "$ERR" = "usage: k2 fed outbox [dead | drop <id>]" ] || die "outbox nonsense: $ERR"
ok
sent_nothing "outbox nonsense"

# ── In a session: the list stays the owner's; drop goes with the passport
#    and the daemon's owner_only is exit 3.
for args in "outbox" "outbox dead"; do
    # shellcheck disable=SC2086
    fed session $args
    [ "$RC" = 3 ] || die "$args, session: exit $RC ($ERR)"
    ok
    sent_nothing "$args, session"
done
fed session outbox drop 5678efgh
[ "$RC" = 3 ] || die "drop, session: exit $RC ($ERR)"
ok
case "$ERR" in "k2 fed outbox drop: taking a message out of the federation outbox is the server owner's or an Admin's"*) ok ;; *) die "drop, session: $ERR" ;; esac
sent_line "drop, session" "POST /cli/federation/outbox/drop Bearer $SESSION {\"id\": \"5678efgh\"}"

echo "fed_outbox: $pass passed"
