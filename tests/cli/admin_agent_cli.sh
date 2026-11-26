#!/usr/bin/env bash
# `k2 admin-agent` (the K5 Admin Agent's people verbs). Off (the stand-in
# daemon's /boot-status lists no admin-agents-v1 and its beta status is 409
# admin_agents_not_available, as every daemon in this build): every verb is
# today's unknown command, byte for byte what an unknown word prints, and
# `k2 study admin-agent` is an unknown topic. On: the verbs reach their
# routes; `on` answered vault_presence_required asks this computer's owner
# check over the vault socket and sends again with its token; inside a K2
# terminal the people's verbs refuse (exit 3) and send nothing. No real
# daemon, no ~/.k2.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
source "$ROOT/tests/cli/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }

STAND_DIR="$(mktemp -d -t k2-admin-agent-XXXXXX)"
PIDS=()
cleanup() {
    for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; done
    rm -rf "$STAND_DIR"
    hermetic_cli_cleanup
}
trap cleanup EXIT

cat >"$STAND_DIR/daemon.py" <<'PY'
import http.server, json, os, socketserver, sys, threading
log_path, port_path, sock_path, on_path = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]

def log(line):
    with open(log_path, "a") as f:
        f.write(line + "\n")

class H(http.server.BaseHTTPRequestHandler):
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode() if n else ""
        b = json.loads(body) if body.startswith("{") else {}
        path = self.path.split("?")[0]
        log("%s %s %s" % (self.command, path, json.dumps(b, sort_keys=True)))
        on = os.path.exists(on_path)
        status, out = 404, {"error": {"code": "not_found", "hint": path}}
        off = (409, {"ok": False, "error": {"code": "admin_agents_not_available", "hint": "Not available on this server yet."}})
        if path == "/boot-status":
            status, out = 200, {"ready": True, "features": ["cards-v3"] + (["admin-agents-v1"] if on else [])}
        elif not on and path.startswith("/cli/admin-agent/"):
            status, out = off
        elif path == "/cli/admin-agent/beta":
            status, out = 200, {"ok": True, "on": True, "available": True}
        elif path == "/cli/admin-agent/list":
            status, out = 200, {"ok": True, "on": True, "agents": [{"workspace": "kessel", "direct": []}]}
        elif path == "/cli/admin-agent/switch":
            if b.get("mode") == "on" and b.get("confirmToken") == "tok-1":
                status, out = 200, {"ok": True, "workspace": "kessel", "on": True, "changed": True, "direct": []}
            elif b.get("mode") == "on":
                status, out = 403, {"ok": False, "error": {"code": "vault_presence_required", "hint": "run k2 admin-agent on yourself"},
                                    "confirm": {"action": "admin-agent", "secretId": "7c9e6679-7425-40de-944b-e07fc1f90ae7:on"}}
            else:
                status, out = 200, {"ok": True, "workspace": "kessel", "on": False, "changed": True}
        elif path == "/cli/vault/confirm/start":
            status, out = 200, {"methods": ["owner-login-password"], "login": "rosa", "confirmText": "make kessel an admin agent"}
        elif path == "/cli/vault/confirm/finish":
            ok = b.get("action") == "admin-agent" and b.get("secretId") == "7c9e6679-7425-40de-944b-e07fc1f90ae7:on" and b.get("method") == "owner-login-password"
            status, out = (200, {"token": "tok-1", "expiresIn": 60}) if ok else (400, {"error": {"code": "bad_action", "hint": "x"}})
        raw = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    do_GET = do_POST = _any
    def log_message(self, *a):
        pass
    def address_string(self):
        return "local"

class UnixServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

vault = UnixServer(sock_path, H)
threading.Thread(target=vault.serve_forever, daemon=True).start()
srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
open(port_path, "w").write(str(srv.server_address[1]))
srv.serve_forever()
PY
mkdir -p "$HOME/.k2"
python3 -I "$STAND_DIR/daemon.py" "$STAND_DIR/requests.log" "$STAND_DIR/port" "$HOME/.k2/vault.sock" "$STAND_DIR/on" &
PIDS+=($!)
for _ in $(seq 1 50); do [ -s "$STAND_DIR/port" ] && [ -S "$HOME/.k2/vault.sock" ] && break; sleep 0.1; done
[ -s "$STAND_DIR/port" ] || fail "the stand-in daemon did not start"
[ -S "$HOME/.k2/vault.sock" ] || fail "the stand-in vault socket did not start"
export K2_PORT="$(cat "$STAND_DIR/port")"
# The owner's terminal outside K2: no passport, the owner token on disk.
unset K2_HOOK_TOKEN K2_HOOK_SOCK
printf 'owner-token' >"$HOME/.k2/heartbeat.token"

run() {
    set +e
    OUT="$("$CLI" "$@" 2>"$STAND_DIR/stderr" </dev/null)"
    RC=$?
    ERR="$(cat "$STAND_DIR/stderr")"
    set -e
}

# ── off: today's unknown command, byte for byte ─────────────────────
run no-such-word-here
want_out="$OUT"; want_err="${ERR/no-such-word-here/admin-agent}"; want_rc="$RC"
for args in "admin-agent" "admin-agent --help" "admin-agent beta on" "admin-agent beta status" "admin-agent on kessel" "admin-agent off kessel" "admin-agent list"; do
    : >"$STAND_DIR/requests.log"
    # shellcheck disable=SC2086
    run $args
    [ "$RC" = "$want_rc" ] || fail "off: k2 $args exits $want_rc like an unknown word, got $RC"
    [ "$OUT" = "$want_out" ] || fail "off: k2 $args stdout differs from an unknown word's"
    [ "$ERR" = "$want_err" ] || fail "off: k2 $args stderr differs from an unknown word's: $ERR"
    if grep -v -E '^GET (/boot-status|/cli/admin-agent/beta) ' "$STAND_DIR/requests.log" | grep -q .; then
        fail "off: k2 $args sent more than its probes: $(cat "$STAND_DIR/requests.log")"
    fi
done
run study admin-agent
[ "$RC" -eq 2 ] && grep -qF "unknown study topic 'admin-agent'" <<<"$ERR" || fail "off: the study topic is unknown: $RC $ERR"
run study list
grep -q "admin-agent" <<<"$OUT" && fail "off: the study list names it: $OUT"

# ── on ──────────────────────────────────────────────────────────────
touch "$STAND_DIR/on"
run admin-agent --help
[ "$RC" -eq 0 ] && grep -qF "k2 admin-agent beta on|off|status [--json]" <<<"$OUT" || fail "on: the help: $RC $OUT $ERR"
run admin-agent beta status
[ "$RC" -eq 0 ] && grep -qF "Admin agents are on on this server." <<<"$OUT" || fail "on: beta status: $RC $OUT $ERR"
run admin-agent list
[ "$RC" -eq 0 ] && grep -qF "  kessel" <<<"$OUT" || fail "on: list: $RC $OUT $ERR"
: >"$STAND_DIR/requests.log"
set +e
OUT="$(printf 'rosas own pw 12\n' | K2_VAULT_PASSWORD_STDIN=1 "$CLI" admin-agent on kessel 2>"$STAND_DIR/stderr")"; RC=$?
ERR="$(cat "$STAND_DIR/stderr")"
set -e
[ "$RC" -eq 0 ] && grep -qF "kessel is an admin agent now." <<<"$OUT" || fail "on: the owner check then on: $RC $OUT $ERR"
grep -qF '"confirmToken": "tok-1"' "$STAND_DIR/requests.log" || fail "on: sent again with the token: $(cat "$STAND_DIR/requests.log")"
run admin-agent off kessel
[ "$RC" -eq 0 ] && grep -qF "kessel is not an admin agent any more." <<<"$OUT" || fail "on: off: $RC $OUT $ERR"
run admin-agent maybe
[ "$RC" -eq 2 ] || fail "on: an unknown verb is a usage error: $RC"

# ── inside a K2 terminal: people's verbs refuse, sending nothing ────
: >"$STAND_DIR/requests.log"
set +e
OUT="$(K2_HOOK_TOKEN=sess.secret "$CLI" admin-agent on kessel 2>"$STAND_DIR/stderr" </dev/null)"; RC=$?
ERR="$(cat "$STAND_DIR/stderr")"
set -e
[ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "in a K2 terminal: refused: $RC $ERR"
if grep -E '^POST ' "$STAND_DIR/requests.log" | grep -q .; then fail "in a K2 terminal: it sent a change: $(cat "$STAND_DIR/requests.log")"; fi

echo "PASS admin_agent_cli"
