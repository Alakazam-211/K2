#!/usr/bin/env bash
# A verb that skips the connection check and still calls this machine's
# daemon checks for a port first, as every other verb does: with an owner
# token on disk but no port (none set, no heartbeat.port), `k2 explain
# <kit id>` prints one line and exits 2, and nothing is sent.
#
#   K2's server isn't set up on this machine (no port on disk); start it first
#
# The line is k5's for the same case (crates/k5-cli/src/families/explain.rs,
# no_port_line), so both CLIs answer alike.
#
# How "nothing is sent" is seen: a fake curl first on PATH logs every call
# (its arguments and the config it reads on stdin, where the Authorization
# line goes) and refuses it (exit 7). A stub daemon on a real port logs
# every request it gets. The control row puts that port in heartbeat.port
# and runs with the real curl: the same command reaches the stub with the
# owner token, so the stub and the log do see a send when there is one.
#
# A session whose cell socket refuses the call, with no port: the call
# tries the socket only, and never loopback TCP with an empty port.
#
# HOME is a temp dir with a known owner token; never the real ~/.k2. The
# CLI runs under env -i, so no K2_* setting of this shell reaches it.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"

T="$(cd "$(mktemp -d -t k2-noport-XXXXXX)" && pwd -P)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$T"
}
trap cleanup EXIT

pass=0
die() {
    echo "FAIL: $*" >&2
    [ -s "$T/curl.log" ] && sed 's/^/  curl: /' "$T/curl.log" >&2
    [ -s "$T/requests.log" ] && sed 's/^/  request: /' "$T/requests.log" >&2
    exit 1
}
ok() { echo "  PASS: $*"; pass=$((pass + 1)); }

OWNER="owner-token-on-disk-noport"
PASSPORT="sess-noport.passport1"
LINE="K2's server isn't set up on this machine (no port on disk); start it first"
H="$T/home"
WS="$T/ws"
mkdir -p "$H/.k2" "$WS" "$T/bin"
printf '%s' "$OWNER" >"$H/.k2/heartbeat.token"

# The fake curl: logs the call and its stdin config, then refuses it.
cat >"$T/bin/curl" <<EOF
#!/usr/bin/env bash
{
    printf 'ARGS:'; printf ' %s' "\$@"; printf '\n'
    for a in "\$@"; do
        case "\$a" in -K|--config) sed 's/^/CFG: /' ;; esac
    done
} >>"$T/curl.log"
echo "curl: (7) Failed to connect: Connection refused" >&2
exit 7
EOF
chmod +x "$T/bin/curl"

# The stub daemon: logs each request with its Authorization header and
# answers the kit's explain.
cat >"$T/stub.py" <<'PY'
import http.server, json, os, sys
log, portfile = sys.argv[1], sys.argv[2]
class H(http.server.BaseHTTPRequestHandler):
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        with open(log, "a") as f:
            f.write("%s %s auth=%s\n" % (self.command, self.path, self.headers.get("Authorization") or ""))
        body = json.dumps({"exit": 0, "stdout": "kit page\n"}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = _any
    def log_message(self, *a):
        pass
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
with open(portfile + ".tmp", "w") as f:
    f.write(str(srv.server_address[1]))
os.rename(portfile + ".tmp", portfile)
srv.serve_forever()
PY
: >"$T/requests.log"
python3 -I "$T/stub.py" "$T/requests.log" "$T/stub.port" &
STUB_PID=$!
for _ in $(seq 1 100); do [ -s "$T/stub.port" ] && break; sleep 0.05; done
[ -s "$T/stub.port" ] || die "the stub daemon did not start"

# run <path> <env assignments...> -- <k2 args...>: the CLI with no K2
# identity, HOME the temp home, PATH as given. Sets OUT, ERR and RC.
run() {
    local path="$1"; shift
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    : >"$T/curl.log"
    : >"$T/requests.log"
    set +e
    OUT="$(cd "$WS" && env -i PATH="$path" HOME="$H" TMPDIR="$T" ${envs[@]+"${envs[@]}"} \
        "$K2_CLI" "$@" 2>"$T/stderr")"
    RC=$?
    set -e
    ERR="$(cat "$T/stderr")"
}

nothing_sent() { # nothing_sent <case>: no curl call, no request, no token printed
    [ ! -s "$T/curl.log" ] || die "$1: curl was called"
    [ ! -s "$T/requests.log" ] || die "$1: the stub got a request"
    case "$OUT$ERR" in *"$OWNER"*) die "$1: the owner token is in the output" ;; esac
}

refused() { # refused <case>: the line on stderr, exit 2, stdout empty, nothing sent
    [ "$RC" = 2 ] || die "$1: exit $RC (want 2): stdout=$OUT stderr=$ERR"
    [ -z "$OUT" ] || die "$1: stdout not empty: $OUT"
    [ "$ERR" = "$LINE" ] || die "$1: stderr is not the line: $ERR"
    nothing_sent "$1"
    ok "$1"
}

FAKE="$T/bin:$PATH"

echo "k2 explain <kit id>, an owner token on disk, no port"
run "$FAKE" -- explain MPC-E001
refused "explain MPC-E001"
run "$FAKE" -- explain mpce-1 --json
refused "explain mpce-1 --json"
run "$FAKE" -- explain --json MPCE-E002
refused "explain --json MPCE-E002"
mv "$H/.k2/heartbeat.token" "$H/.k2/daemon.token"
run "$FAKE" -- explain MPC-E001
mv "$H/.k2/daemon.token" "$H/.k2/heartbeat.token"
refused "explain MPC-E001, daemon.token only"
run "$FAKE" K2_PORT= -- explain MPC-E001
refused "explain MPC-E001, K2_PORT set and empty"

echo "k2 postal send and route, an owner token on disk, no port"
run "$FAKE" -- postal send bo::home.postal.bot "hello there"
refused "postal send"
run "$FAKE" -- postal route inbox
refused "postal route inbox"
run "$FAKE" -- postal route --clear
refused "postal route --clear"
run "$FAKE" -- postal route
[ "$RC" = 2 ] || die "postal route (no target): exit $RC: $ERR"
case "$ERR" in "Usage: k2 postal route"*) ;; *) die "postal route (no target): not the usage line: $ERR" ;; esac
nothing_sent "postal route (no target)"
ok "postal route (no target): its usage line first, nothing sent"

echo "a refusal id needs no daemon and still answers with no port"
run "$FAKE" -- explain
[ "$RC" = 0 ] || die "explain (the list): exit $RC: $ERR"
case "$OUT" in "Refusal ids by area."*) ;; *) die "explain (the list): $OUT" ;; esac
nothing_sent "explain (the list)"
ok "explain (the list), no port"

echo "a session whose cell socket refuses, no port: the socket only"
SOCK="$T/cell.sock"
python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$SOCK"
[ -S "$SOCK" ] || die "no socket file at $SOCK"
run "$FAKE" K2_HOOK_SOCK="$SOCK" K2_HOOK_TOKEN="$PASSPORT" -- explain MPC-E001
[ "$RC" != 0 ] || die "session, socket refused: exit 0: $OUT"
[ -s "$T/curl.log" ] || die "session, socket refused: the socket was not tried"
if grep '^ARGS:' "$T/curl.log" | grep -qv -- '--unix-socket'; then
    die "session, socket refused: a call went over TCP"
fi
if grep -q "$OWNER" "$T/curl.log"; then die "session, socket refused: the owner token was handed to curl"; fi
[ ! -s "$T/requests.log" ] || die "session, socket refused: the stub got a request"
case "$ERR" in *"$LINE"*) ;; *) die "session, socket refused: no line: $ERR" ;; esac
ok "session, socket refused, no port: no TCP call"

echo "control: with heartbeat.port, the same command reaches the daemon"
cp "$T/stub.port" "$H/.k2/heartbeat.port"
run "$PATH" -- explain MPC-E001
rm -f "$H/.k2/heartbeat.port"
[ "$RC" = 0 ] && [ "$OUT" = "kit page" ] || die "control: exit $RC: stdout=$OUT stderr=$ERR"
grep -qx "GET /cli/kit/explain?id=MPC-E001 auth=Bearer $OWNER" "$T/requests.log" \
    || die "control: no GET /cli/kit/explain with the owner token"
ok "control: one GET /cli/kit/explain with the owner token"
cp "$T/stub.port" "$H/.k2/heartbeat.port"
run "$FAKE" -- explain MPC-E001
rm -f "$H/.k2/heartbeat.port"
# bash's call goes through curl (the fake one logs it); a CLI with its own
# transport reaches the stub. Either way one of the two watchers sees it.
if grep -q '/cli/kit/explain' "$T/curl.log"; then
    grep -q "Bearer $OWNER" "$T/curl.log" || die "control: the fake curl saw the call but no owner token"
    ok "control: the fake curl logs the call it refuses"
else
    grep -qx "GET /cli/kit/explain?id=MPC-E001 auth=Bearer $OWNER" "$T/requests.log" \
        || die "control, fake curl first: neither the fake curl nor the stub saw the call"
    ok "control: the stub sees the call (not through curl)"
fi

echo "no_port_sends_nothing: $pass passed"
