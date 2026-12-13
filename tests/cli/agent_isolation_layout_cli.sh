#!/usr/bin/env bash
# Agent Isolation M2 B4: `k2 agent isolation layout on|off|status`. Help and
# usage errors send nothing (exit 0 / 2); status prints the report. Since
# 0.47.0 (a075864855, 0ec6b2f6ce) `on` takes no owner check, the role
# decides: the CLI asks nothing on the vault socket. An older server that
# still answers vault_presence_required gets `on` again with no token, from
# a terminal outside K2 only; a refusal exits 3. A local stand-in daemon
# (TCP) and vault socket log each request. No real daemon, no ~/.k2.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
source "$ROOT/tests/cli/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }

STAND_DIR="$(mktemp -d -t k2-iso-layout-XXXXXX)"
PIDS=()
cleanup() {
    for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; done
    rm -rf "$STAND_DIR"
    hermetic_cli_cleanup
}
trap cleanup EXIT

cat >"$STAND_DIR/daemon.py" <<'PY'
import http.server, json, os, socketserver, sys, threading
log_path, port_path, sock_path = sys.argv[1], sys.argv[2], sys.argv[3]
# server_kind: "new" (0.47.0+: on is applied, the role decides) or "old"
# (asks vault_presence_required on the first `on`, applies the next one).
kind_path = os.path.join(os.path.dirname(log_path), "server_kind")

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
        status, out = 404, {"error": {"code": "not_found", "hint": path}}
        if path == "/cli/agent-isolation/layout":
            mode = b.get("mode")
            if mode == "status":
                status, out = 200, {"ok": True, "placing": True, "setting": "on", "whyOff": None,
                                    "busPolicy": "active", "delegation": "pending-full-restart",
                                    "fullRestart": {"needed": True, "endsSessions": 3, "command": "sudo systemctl stop k2-daemon.service"},
                                    "boxKind": "server", "openAgents": "open agents are not fenced; only fenced sessions are held",
                                    "nft": {"state": "stale", "mode": "log", "why": ["k2agents.slice/k2agents-open.slice was re-made since the table loaded (inode 7 then, 9 now)"]},
                                    "layout": {"ready": True, "p1": "refused", "pidMax": 4194304,
                                               "scopes": [{"kind": "fenced"}, {"kind": "open"}], "survivors": []}}
            elif mode == "on":
                kind = open(kind_path).read().strip()
                asked = os.path.exists(kind_path + ".asked")
                if kind == "old" and not asked:
                    open(kind_path + ".asked", "w").close()
                    status, out = 403, {"error": {"code": "vault_presence_required", "hint": "run k2 agent isolation layout on yourself"},
                                        "confirm": {"action": "isolation-layout", "secretId": "layout:on"}}
                else:
                    status, out = 200, {"ok": True, "changed": True, "placing": True,
                                        "appliesTo": "new sessions get a scope at their next start",
                                        "nft": {"state": "logging", "mode": "log", "why": []}}
            elif mode == "off":
                status, out = 409, {"error": {"code": "fenced_scopes_live", "hint": "1 fenced agent session(s) run in a scope"}}
        elif path == "/cli/vault/confirm/start":
            status, out = 200, {"methods": ["terminal"], "confirmText": "turn on a root-owned scope for every agent session on this server"}
        elif path == "/cli/vault/confirm/finish":
            ok = b.get("action") == "isolation-layout" and b.get("secretId") == "layout:on" and b.get("method") == "terminal"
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

class UnixH(H):
    pass

class UnixServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

vault = UnixServer(sock_path, UnixH)
threading.Thread(target=vault.serve_forever, daemon=True).start()
srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
open(port_path, "w").write(str(srv.server_address[1]))
srv.serve_forever()
PY
mkdir -p "$HOME/.k2"
python3 -I "$STAND_DIR/daemon.py" "$STAND_DIR/requests.log" "$STAND_DIR/port" "$HOME/.k2/vault.sock" &
PIDS+=($!)
for _ in $(seq 1 50); do [ -s "$STAND_DIR/port" ] && [ -S "$HOME/.k2/vault.sock" ] && break; sleep 0.1; done
[ -s "$STAND_DIR/port" ] || fail "the stand-in daemon did not start"
[ -S "$HOME/.k2/vault.sock" ] || fail "the stand-in vault socket did not start"
export K2_PORT="$(cat "$STAND_DIR/port")"
# The owner's terminal outside K2: no passport, the owner token on disk.
unset K2_HOOK_TOKEN
printf 'owner-token' >"$HOME/.k2/heartbeat.token"

run() {
    set +e
    OUT="$("$CLI" "$@" 2>"$STAND_DIR/stderr" </dev/null)"
    RC=$?
    ERR="$(cat "$STAND_DIR/stderr")"
    set -e
}

# ── help and usage send nothing ─────────────────────────────────────
: >"$STAND_DIR/requests.log"
run agent isolation layout --help
[ "$RC" -eq 0 ] || fail "layout --help exits 0, got $RC: $ERR"
grep -qF "k2 agent isolation layout on|off|status [--json]" <<<"$OUT" || fail "the help names layout: $OUT"
for args in "agent isolation layout" "agent isolation layout maybe" "agent isolation layout on off" "agent isolation layout on --frob"; do
    # shellcheck disable=SC2086
    run $args
    [ "$RC" -eq 2 ] || fail "k2 $args is a usage error (exit 2), got $RC: $ERR"
done
[ ! -s "$STAND_DIR/requests.log" ] || fail "help and usage sent requests: $(cat "$STAND_DIR/requests.log")"

# ── status ──────────────────────────────────────────────────────────
run agent isolation layout status
[ "$RC" -eq 0 ] || fail "status exits 0, got $RC: $ERR"
grep -q "^Agent scopes: on (the owner's setting: on)" <<<"$OUT" || fail "status line: $OUT"
grep -q "live scopes: 2 (1 fenced)" <<<"$OUT" || fail "live scopes: $OUT"
grep -qF "bus policy: active; the daemon unit's delegation: pending-full-restart" <<<"$OUT" || fail "bus policy and delegation: $OUT"
grep -qF "full restart needed (ends 3 agent session(s)): sudo systemctl stop k2-daemon.service" <<<"$OUT" || fail "full restart: $OUT"
grep -q "^  box: server$" <<<"$OUT" || fail "box kind: $OUT"
grep -q "^  open agents are not fenced; only fenced sessions are held$" <<<"$OUT" || fail "open agents line: $OUT"
grep -q "^  agents table (log-only, drops nothing): stale$" <<<"$OUT" || fail "the agents table's state: $OUT"
grep -q "^    k2agents.slice/k2agents-open.slice was re-made since the table loaded (inode 7 then, 9 now)$" <<<"$OUT" || fail "why it's stale: $OUT"
grep -q '^POST /cli/agent-isolation/layout {"mode": "status"}$' "$STAND_DIR/requests.log" || fail "status is a POST with mode status: $(cat "$STAND_DIR/requests.log")"
run agent isolation layout status --json
[ "$RC" -eq 0 ] && python3 -c 'import json,sys; v=json.loads(sys.argv[1]); assert v["placing"] is True, v' "$OUT" || fail "--json: $OUT"

# ── on: the role decides, no owner check (0.47.0) ───────────────────
on_server() { printf '%s' "$1" >"$STAND_DIR/server_kind"; rm -f "$STAND_DIR/server_kind.asked"; : >"$STAND_DIR/requests.log"; }
on_server new
run agent isolation layout on
[ "$RC" -eq 0 ] || fail "on exits 0 with no owner check, got $RC: $OUT $ERR"
grep -q "^Agent scopes are on: new sessions get a scope" <<<"$OUT" || fail "on's line: $OUT"
grep -q "^  agents table (log-only, drops nothing): logging$" <<<"$OUT" || fail "on says the agents table's state: $OUT"
[ "$(cat "$STAND_DIR/requests.log")" = 'POST /cli/agent-isolation/layout {"mode": "on"}' ] || fail "on sends one request:
$(cat "$STAND_DIR/requests.log")"
grep -q "You are approving" <<<"$ERR" && fail "on asks nothing: $ERR"

# ── an older server asks the check: on again with no token, nothing asked ─
on_server old
run agent isolation layout on
[ "$RC" -eq 0 ] || fail "on exits 0 against an older server, got $RC: $OUT $ERR"
grep -q "^Agent scopes are on: new sessions get a scope" <<<"$OUT" || fail "on's line (older server): $OUT"
grep -q "confirm/" "$STAND_DIR/requests.log" && fail "on asks no check on the vault socket: $(cat "$STAND_DIR/requests.log")"
python3 - "$STAND_DIR/requests.log" <<'PY' || fail "on's requests (older server): $(cat "$STAND_DIR/requests.log")"
import json, sys
lines = open(sys.argv[1]).read().splitlines()
assert len(lines) == 2, lines
for l in lines:
    assert l.startswith("POST /cli/agent-isolation/layout "), l
bodies = [json.loads(l.split(" ", 2)[2]) for l in lines]
assert bodies[0] == {"mode": "on"}, bodies[0]
assert bodies[1].get("mode") == "on" and not bodies[1].get("confirmToken"), bodies[1]
assert set(bodies[1]) <= {"mode", "confirmToken"}, bodies[1]
PY
grep -q "You are approving" <<<"$ERR" && fail "on asks nothing (older server): $ERR"

# ── a refusal exits 3 with its code ─────────────────────────────────
run agent isolation layout off
[ "$RC" -eq 3 ] && grep -q "fenced_scopes_live" <<<"$ERR" || fail "off refused: exit 3, got $RC: $ERR"

# ── in a K2 session (a passport), an older server's refusal stands ──
on_server old
K2_HOOK_TOKEN=passport run agent isolation layout on
[ "$RC" -eq 3 ] && grep -q "vault_presence_required" <<<"$ERR" || fail "a passport's on is refused, exit 3: $RC $ERR"
grep -q "confirm/" "$STAND_DIR/requests.log" && fail "a session never asks the owner check: $(cat "$STAND_DIR/requests.log")"
[ "$(grep -c . "$STAND_DIR/requests.log")" = 1 ] || fail "a session's on is not sent again: $(cat "$STAND_DIR/requests.log")"

echo "PASS: agent_isolation_layout_cli"
