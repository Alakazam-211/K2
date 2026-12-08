#!/usr/bin/env bash
# k2 sudo and k2 server-login (0.47.1, prd-agent-toolchains-v1): the CLI
# side of an agent's root commands. A stub daemon answers the routes'
# shapes and logs each request (method, path, query, body) and the
# credential it came with. Each guard has a bite here:
#   - help, bare and -h never send anything (and need no daemon);
#   - sudo's words go to the daemon as typed (it parses them), with the
#     folder; the command's output goes to the right stream and its exit
#     code is the CLI's; 124 out of time, 130 stopped;
#   - a root command that isn't an install: exit 3 and the daemon's
#     "Ask with: k2 permission request sudo.run …" line; a fenced agent's
#     refusal: exit 3 and no line;
#   - a long run answers "running": long-poll on status (wait=25), the
#     result; TERM while it runs stops it (cancel with its id, 130);
#   - piped text reaches tee; over 64 KiB is refused for tee before any
#     request and dropped for apt-get; a silent open pipe never hangs;
#   - through the shim (SUDO_SHIM=1) `log` is a command to run, never the
#     CLI's own log verb;
#   - pass-through runs /usr/bin/sudo with the same words (-V: no password);
#   - in a K2 session sudo sends the session's passport, never the owner
#     token on disk, and with no passport it is refused (exit 3);
#   - server-login: on needs --yes (no request without it), sends
#     {"on":true,"confirm":"yes"}; off names files K2 didn't write; status
#     prints "on (set outside K2: …)".
# Hermetic: HOME is a temp dir; no real daemon, no ~/.k2.
# Not bash-only: the k5 binary hands sudo and server-login to the shell
# whole (exec), so scripts/cli-parity.sh runs this on both and every
# request and exit here is the same.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }
[ -x /usr/bin/sudo ] || { echo "FAIL: /usr/bin/sudo is required (the pass-through case runs sudo -V)" >&2; exit 1; }

WORK="$(mktemp -d -t k2-sudo-cli-XXXXXX)"
STUB_PID=""
DONE=0
cleanup() {
    local rc=$?
    # Every way out but the end of the script (a set -e or set -u stop, a
    # stub that never started) is a failure, whatever $? the shell left.
    if [ "$DONE" != 1 ] && [ "$rc" = 0 ]; then
        echo "FAIL: sudo_cli stopped early" >&2
        rc=1
    fi
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
    exit "$rc"
}
trap cleanup EXIT
mkdir -p "$WORK/home/.k2"
printf 'owner-tok-77aa' > "$WORK/home/.k2/heartbeat.token"

python3 -I -c '
import json, os, sys, time, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer
work = sys.argv[1]
def cap(s):
    return {"head": s, "tail": "", "dropped": 0}
def done(exit=0, out="", err="", **kw):
    d = {"status": "done", "id": "rr_00000000000000aa", "kind": "packages", "approval": "install",
         "exit": exit, "timedOut": False, "stopped": False, "stdout": cap(out), "stderr": cap(err), "notices": []}
    d.update(kw)
    return d
RUNNING = {"longinstall": "rr_0000000000000001", "hang": "rr_0000000000000003", "brokeninstall": "rr_0000000000000004"}
polls = {}
class H(BaseHTTPRequestHandler):
    def _reply(self, code, obj):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def _log(self, body):
        u = urllib.parse.urlparse(self.path)
        with open(os.path.join(work, "requests.log"), "a") as f:
            f.write("%s %s?%s %s\n" % (self.command, u.path, u.query, body))
        with open(os.path.join(work, "tokens.log"), "a") as f:
            f.write((self.headers.get("Authorization") or "-") + "\n")
        return u.path, urllib.parse.parse_qs(u.query)
    def do_GET(self):
        path, q = self._log("")
        if path == "/cli/sudo/status":
            rid = q.get("id", [""])[0]
            n = polls.get(rid, 0)
            polls[rid] = n + 1
            time.sleep(0.2)
            if rid == RUNNING["longinstall"] and n >= 1:
                return self._reply(200, done(0, "installed\n"))
            if rid == RUNNING["brokeninstall"]:
                return self._reply(502, {"status": "refused", "code": "root_run_failed", "message": "the root helper refused it"})
            return self._reply(200, {"status": "running", "id": rid, "kind": "packages", "approval": "install"})
        if path == "/cli/sudo/log":
            # auth_audit rows, as the daemon keeps them.
            return self._reply(200, {"rows": [
                {"ts": "2026-12-03T10:00:00.000Z", "event": "agent-sudo", "user": "agent:scientist", "outcome": "done",
                 "detail": {"workspace": "scientist", "argv": "apt-get install -y gcc", "cwd": "/", "kind": "packages", "approval": "install", "exit": 0}},
                {"ts": "2026-12-03T10:01:00.000Z", "event": "agent-sudo", "user": "agent:scientist", "outcome": "refused",
                 "detail": {"workspace": "scientist", "argv": "systemctl restart nginx", "cwd": "/", "why": "sudo_needs_person"}},
                {"ts": "2026-12-03T10:02:00.000Z", "event": "server-login", "user": "owner-token", "outcome": "ok",
                 "detail": {"change": "agents-nopasswd", "on": False}}]})
        if path == "/cli/sudo/whoami":
            return self._reply(200, {"fenced": True, "root": "none", "nopasswd": "off", "helper": True})
        if path == "/cli/server-login/status":
            return self._reply(200, {"user": "k2", "passwordSet": True, "inVault": True, "sudoRule": True,
                                     "nopasswd": "on-outside", "nopasswdOutside": ["/etc/sudoers.d/90-cloud-init-users"], "helper": True})
        return self._reply(404, {"code": "not_found", "message": path})
    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode()
        path, q = self._log(body)
        b = json.loads(body or "{}")
        if path == "/cli/sudo/run":
            args = b.get("args") or []
            words = [a for a in args if not a.startswith("-") or a == "-V"]
            w = words[0] if words else ""
            if w == "-V":
                return self._reply(200, {"status": "passthrough", "notices": ["sudo: the owner turned on sudo without a password; logged"]})
            if w in RUNNING:
                return self._reply(200, {"status": "running", "id": RUNNING[w], "kind": "packages", "approval": "install"})
            if w == "useradd":
                return self._reply(403, {"status": "refused", "code": "sudo_needs_person", "message": "useradd isn\u0027t an install, so it needs a person",
                                         "permission": {"requestable": True, "tail": "permission request sudo.run argv=\u0027useradd bob\u0027 --why WHY"}})
            if w == "fenced":
                return self._reply(403, {"status": "refused", "code": "no_root_fenced", "message": "This agent is fenced; root is off",
                                         "permission": {"rule": True, "where": "the owner turns this agent\u0027s fence off"}})
            if w == "false7":
                return self._reply(200, done(7, "", "it failed\n"))
            if w == "slow":
                return self._reply(200, done(None, timedOut=True))
            if w == "stopme":
                return self._reply(200, done(None, stopped=True))
            if w == "big":
                return self._reply(200, done(0, stdout={"head": "HEAD", "tail": "TAIL", "dropped": 100}))
            if w == "tee":
                return self._reply(200, done(0, "got %d bytes\n" % len(b.get("stdin", ""))))
            return self._reply(200, done(0, "ran %s\n" % w, "note from %s\n" % w))
        if path == "/cli/sudo/cancel":
            return self._reply(200, {"ok": True, "id": b.get("id")})
        if path == "/cli/server-login/agents-nopasswd":
            if b.get("on") and self.headers.get("Authorization") == "Bearer passport-owner-tab":
                return self._reply(403, {"ok": False, "code": "vault_presence_required",
                                         "message": "letting agents use sudo without a password needs a user check first",
                                         "warning": "Agents will have full control of this server.",
                                         "confirm": {"action": "agents-nopasswd", "secretId": "agents-nopasswd:on"}})
            if b.get("on"):
                return self._reply(200, {"user": "k2", "passwordSet": True, "inVault": True, "sudoRule": False, "nopasswd": "on", "helper": True})
            return self._reply(200, {"user": "k2", "passwordSet": True, "inVault": True, "sudoRule": False, "nopasswd": "on-outside",
                                     "nopasswdOutside": ["/etc/sudoers.d/90-cloud-init-users"], "stillGrantedBy": ["/etc/sudoers.d/90-cloud-init-users"], "helper": True})
        if path in ("/cli/server-login/setup", "/cli/server-login/rotate"):
            return self._reply(200, {"user": "k2", "passwordSet": True, "inVault": True, "sudoRule": bool(b.get("sudoRule")), "nopasswd": "off", "helper": True,
                                     "message": "A new password for k2 is in your vault as SERVER_LOGIN."})
        return self._reply(404, {"code": "not_found", "message": path})
    def log_message(self, *a):
        pass
s = HTTPServer(("127.0.0.1", 0), H)
open(os.path.join(work, "port.tmp"), "w").write(str(s.server_port))
os.rename(os.path.join(work, "port.tmp"), os.path.join(work, "port"))
s.serve_forever()
' "$WORK" &
STUB_PID=$!
for _ in $(seq 1 100); do [ -f "$WORK/port" ] && break; sleep 0.05; done
[ -f "$WORK/port" ] || { echo "FAIL: the stub daemon didn't start" >&2; exit 1; }
PORT="$(cat "$WORK/port")"

# Outside a K2 session: the owner token on disk.
k2() { env -i PATH="$PATH" HOME="$WORK/home" K2_PORT="$PORT" "$K2_CLI" "$@"; }
# In an agent's session: the session marker and its passport.
k2s() { env -i PATH="$PATH" HOME="$WORK/home" K2_PORT="$PORT" K2_HOOK_SOCK="$WORK/no.sock" K2_HOOK_TOKEN=passport-9f1 "$K2_CLI" "$@"; }
# The shim: as k2s, with SUDO_SHIM=1.
k2shim() { env -i PATH="$PATH" HOME="$WORK/home" K2_PORT="$PORT" K2_HOOK_SOCK="$WORK/no.sock" K2_HOOK_TOKEN=passport-9f1 K2_SUDO_SHIM=1 "$K2_CLI" sudo "$@"; }

fail=0
pass() { echo "  PASS: $1"; }
bad() { echo "  FAIL: $1" >&2; fail=1; }
nreq() { if [ -f "$WORK/requests.log" ]; then wc -l < "$WORK/requests.log" | tr -d ' '; else echo 0; fi; }
last_req() { tail -1 "$WORK/requests.log"; }
last_tok() { tail -1 "$WORK/tokens.log"; }

# ── help never sends ────────────────────────────────────────────────
before="$(nreq)"
out="$(k2 sudo --help)"; case "$out" in *"run a command as root, for an agent"*) pass "--help prints the page" ;; *) bad "--help: $out" ;; esac
# covers: sudo
out="$(k2 sudo)"; case "$out" in *"run a command as root"*) pass "bare prints the page" ;; *) bad "bare: $out" ;; esac
out="$(k2shim -h)"; case "$out" in *"run a command as root"*) pass "sudo -h through the shim prints the page" ;; *) bad "shim -h: $out" ;; esac
out="$(k2 server-login --help)"; case "$out" in *"this server's own user login"*) pass "server-login --help" ;; *) bad "server-login --help: $out" ;; esac
[ "$(nreq)" = "$before" ] && pass "help sent nothing" || bad "help sent a request: $(last_req)"
out="$(env -i PATH="$PATH" HOME="$WORK/home" K2_PORT=1 "$K2_CLI" sudo --help)" && pass "help needs no daemon" || bad "help without a daemon failed"

# ── an install that ran ─────────────────────────────────────────────
set +e
out="$(cd /tmp && k2s sudo apt-get install -y gcc 2>"$WORK/err")"; rc=$?
set -e
[ "$rc" = 0 ] && pass "exit 0" || bad "install exit $rc"
[ "$out" = "ran apt-get" ] && pass "stdout to stdout" || bad "stdout: $out"
case "$(cat "$WORK/err")" in *"note from apt-get"*) pass "stderr to stderr" ;; *) bad "stderr: $(cat "$WORK/err")" ;; esac
case "$(last_req)" in 'POST /cli/sudo/run? {"args": ["apt-get", "install", "-y", "gcc"], "shim": false, "cwd": "'*'tmp"}') pass "args as typed, the folder, no stdin from a terminal-less empty stdin" ;; *) bad "run request: $(last_req)" ;; esac
[ "$(last_tok)" = "Bearer passport-9f1" ] && pass "a session sends its passport" || bad "credential: $(last_tok)"

set +e
k2s sudo false7 >/dev/null 2>&1; rc=$?
k2s sudo slow >/dev/null 2>"$WORK/err"; rc2=$?
k2s sudo stopme >/dev/null 2>&1; rc3=$?
set -e
[ "$rc" = 7 ] && pass "the command's exit code" || bad "false7 exit $rc"
[ "$rc2" = 124 ] && pass "out of time is 124" || bad "slow exit $rc2"
case "$(cat "$WORK/err")" in *"ran out of time"*) pass "out of time says so" ;; *) bad "slow stderr: $(cat "$WORK/err")" ;; esac
[ "$rc3" = 130 ] && pass "stopped is 130" || bad "stopme exit $rc3"
out="$(k2s sudo big 2>"$WORK/err")"
[ "$out" = "HEADTAIL" ] && pass "head and tail on stdout" || bad "big stdout: $out"
case "$(cat "$WORK/err")" in *"100 bytes of output not kept"*) pass "the gap is on stderr" ;; *) bad "big stderr: $(cat "$WORK/err")" ;; esac

# ── refused ──────────────────────────────────────────────────────────
set +e
k2s sudo fenced >/dev/null 2>"$WORK/err"; rc=$?
set -e
[ "$rc" = 3 ] && pass "fenced exits 3" || bad "fenced exit $rc"
case "$(cat "$WORK/err")" in *"This agent is fenced; root is off"*"[no_root_fenced]"*) pass "fenced says why" ;; *) bad "fenced: $(cat "$WORK/err")" ;; esac
[ "$(cat "$WORK/err")" = "sudo: This agent is fenced; root is off [no_root_fenced]" ] && pass "fenced: the message only (no Ask with, no It can't be requested)" || bad "fenced stderr: $(cat "$WORK/err")"
set +e
k2s sudo useradd bob >/dev/null 2>"$WORK/err"; rc=$?
set -e
[ "$rc" = 3 ] && pass "a root command that isn't an install exits 3" || bad "useradd exit $rc"
[ "$(tail -1 "$WORK/err")" = "Ask with: k2 permission request sudo.run argv='useradd bob' --why WHY" ] && pass "it ends with the sudo.run line" || bad "useradd stderr: $(cat "$WORK/err")"

# ── no passport in a session: locked ─────────────────────────────────
before="$(nreq)"
set +e
env -i PATH="$PATH" HOME="$WORK/home" K2_PORT="$PORT" K2_HOOK_SOCK="$WORK/no.sock" "$K2_CLI" sudo apt-get update >/dev/null 2>&1; rc=$?
set -e
[ "$rc" = 3 ] && pass "no passport in a session: exit 3" || bad "no passport exit $rc"
[ "$(nreq)" = "$before" ] && pass "and nothing sent (never the owner token)" || bad "sent: $(last_req) $(last_tok)"

# ── a long run ───────────────────────────────────────────────────────
set +e
out="$(k2s sudo longinstall 2>"$WORK/err")"; rc=$?
set -e
[ "$rc" = 0 ] && [ "$out" = "installed" ] && pass "running, then its output and exit" || bad "longinstall exit $rc: $out $(cat "$WORK/err")"
case "$(grep -c 'GET /cli/sudo/status?id=rr_0000000000000001&wait=25' "$WORK/requests.log")" in 2) pass "long-polls status with wait=25" ;; *) bad "status polls: $(grep -c 'sudo/status' "$WORK/requests.log")" ;; esac
grep -q 'sudo/cancel' "$WORK/requests.log" && bad "a run that ended was cancelled" || pass "a run that ends is never cancelled"
set +e
k2s sudo brokeninstall >/dev/null 2>"$WORK/err"; rc=$?
set -e
[ "$rc" = 1 ] && [ "$(cat "$WORK/err")" = "sudo: the root helper refused it [root_run_failed]" ] && pass "a 502 from status: its words, exit 1" || bad "brokeninstall exit $rc: $(cat "$WORK/err")"

# TERM while it runs: it is stopped.
# exec: $! is the CLI itself, not a subshell around it.
( exec env -i PATH="$PATH" HOME="$WORK/home" K2_PORT="$PORT" K2_HOOK_SOCK="$WORK/no.sock" K2_HOOK_TOKEN=passport-9f1 "$K2_CLI" sudo hang >/dev/null 2>"$WORK/err" ) &
pid=$!
for _ in $(seq 1 100); do grep -q 'sudo/status?id=rr_0000000000000003' "$WORK/requests.log" 2>/dev/null && break; sleep 0.05; done
sleep 0.3
kill -TERM "$pid"
set +e
wait "$pid"; rc=$?
set -e
[ "$rc" = 130 ] && pass "stopped: exit 130" || bad "stop exit $rc"
grep -q 'POST /cli/sudo/cancel? {"id":"rr_0000000000000003"}' "$WORK/requests.log" && pass "stop sends cancel with the id" || bad "no cancel: $(tail -3 "$WORK/requests.log")"

# ── stdin ────────────────────────────────────────────────────────────
out="$(printf 'deb https://x stable main\n' | k2s sudo tee /etc/apt/sources.list.d/x.list)"
[ "$out" = "got 26 bytes" ] && pass "piped text reaches tee" || bad "tee: $out"
runs() { grep -c 'POST /cli/sudo/run' "$WORK/requests.log" || true; }
before="$(runs)"
set +e
head -c 70000 /dev/zero | tr '\0' 'a' | k2s sudo tee /etc/apt/sources.list.d/x.list >/dev/null 2>"$WORK/err"; rc=$?
set -e
[ "$rc" = 1 ] && [ "$(runs)" = "$before" ] && pass "over 64 KiB for tee: refused, nothing run" || bad "big tee exit $rc, $(last_req | cut -c1-80)"
case "$(cat "$WORK/err")" in *"over 64 KiB"*) pass "over 64 KiB says why" ;; *) bad "big tee stderr: $(cat "$WORK/err")" ;; esac
head -c 70000 /dev/zero | tr '\0' 'a' | k2s sudo apt-get install -y gcc >/dev/null 2>&1
case "$(last_req)" in *'"stdin"'*) bad "over 64 KiB for apt-get was sent" ;; *'"args": ["apt-get"'*) pass "over 64 KiB for apt-get: dropped" ;; *) bad "apt-get big: $(last_req | cut -c1-120)" ;; esac
t0=$SECONDS
k2s sudo apt-get update < <(sleep 6) >/dev/null 2>&1
[ $((SECONDS - t0)) -lt 5 ] && pass "a silent open pipe doesn't hang" || bad "silent pipe took $((SECONDS - t0)) s"

# ── the shim's words ─────────────────────────────────────────────────
k2shim log >/dev/null 2>&1
case "$(last_req)" in 'POST /cli/sudo/run? {"args": ["log"], "shim": true,'*) pass "through the shim, log is a command to run" ;; *) bad "shim log: $(last_req)" ;; esac
# covers: sudo log
out="$(k2s sudo log)"
case "$(last_req)" in "GET /cli/sudo/log?limit=50 ") pass "k2 sudo log reads the log" ;; *) bad "sudo log: $(last_req)" ;; esac
want="2026-12-03T10:00:00.000Z  scientist  packages  exit 0  apt-get install -y gcc
2026-12-03T10:01:00.000Z  scientist    refused (sudo_needs_person)  systemctl restart nginx
2026-12-03T10:02:00.000Z  owner-token  server-login agents-nopasswd  ok"
[ "$out" = "$want" ] && pass "the log's rows, from the audit detail" || bad "log rows: $out"
k2s sudo -- log >/dev/null 2>&1
case "$(last_req)" in 'POST /cli/sudo/run? {"args": ["--", "log"]'*) pass "k2 sudo -- log runs a command named log" ;; *) bad "-- log: $(last_req)" ;; esac
# covers: sudo whoami
out="$(k2s sudo whoami)"
case "$out" in *"no root (this agent is fenced"*) pass "whoami says fenced: no root" ;; *) bad "whoami: $out" ;; esac

# ── --json prints the daemon's answer as it came ─────────────────────
# covers: sudo log --json
out="$(k2s sudo log --json)"
[ "$(last_req)" = "GET /cli/sudo/log?limit=50 " ] && pass "log --json reads the log" || bad "log --json request: $(last_req)"
case "$out" in '{"rows": [{"ts": "2026-12-03T10:00:00.000Z", "event": "agent-sudo"'*) pass "log --json: the body" ;; *) bad "log --json: $out" ;; esac
# covers: sudo whoami --json
out="$(k2s sudo whoami --json)"
[ "$out" = '{"fenced": true, "root": "none", "nopasswd": "off", "helper": true}' ] && pass "whoami --json: the body" || bad "whoami --json: $out"
# covers: server-login status --json
out="$(k2 server-login status --json)"
case "$out" in '{"user": "k2", "passwordSet": true,'*'"nopasswdOutside": ["/etc/sudoers.d/90-cloud-init-users"]'*) pass "status --json: the body" ;; *) bad "status --json: $out" ;; esac
# covers: server-login setup --json
out="$(k2 server-login setup --json)"
[ "$(last_req)" = 'POST /cli/server-login/setup? {"sudoRule":false}' ] && pass "setup with no rule sends sudoRule false" || bad "setup --json request: $(last_req)"
case "$out" in '{"user": "k2", "passwordSet": true, "inVault": true, "sudoRule": false,'*) pass "setup --json: the body" ;; *) bad "setup --json: $out" ;; esac
# covers: server-login rotate
out="$(k2 server-login rotate)"
[ "$(last_req)" = 'POST /cli/server-login/rotate? {}' ] && pass "rotate sends {}" || bad "rotate request: $(last_req)"
case "$out" in *"A new password for k2 is in your vault as SERVER_LOGIN."*) pass "rotate says where the password is" ;; *) bad "rotate: $out" ;; esac
# covers: server-login rotate --json
out="$(k2 server-login rotate --json)"
case "$out" in '{"user": "k2",'*'"message": "A new password for k2 is in your vault as SERVER_LOGIN."}') pass "rotate --json: the body" ;; *) bad "rotate --json: $out" ;; esac
# covers: server-login agents-nopasswd --json
out="$(k2 server-login agents-nopasswd off --json)"
[ "$(last_req)" = 'POST /cli/server-login/agents-nopasswd? {"on":false}' ] && pass "off --json sends on false" || bad "off --json request: $(last_req)"
case "$out" in '{'*'"stillGrantedBy": ["/etc/sudoers.d/90-cloud-init-users"]'*) pass "off --json: the body, stillGrantedBy in it" ;; *) bad "off --json: $out" ;; esac

# ── pass-through ─────────────────────────────────────────────────────
set +e
out="$(k2s sudo -V 2>"$WORK/err")"; rc=$?
set -e
# Under no_new_privs (a K2 Compute job) the real sudo refuses before it
# reads its words, with its own line: that line proves it ran just as well.
if grep -qE '^NoNewPrivs:[[:space:]]+1$' /proc/self/status 2>/dev/null; then
    case "$(cat "$WORK/err")" in *'sudo: The "no new privileges" flag is set'*) pass "pass-through runs /usr/bin/sudo (no_new_privs here: sudo's own refusal)" ;; *) bad "pass-through under no_new_privs ($rc): $out $(cat "$WORK/err")" ;; esac
else
    case "$out" in *"Sudo version"*) pass "pass-through runs /usr/bin/sudo with the same words" ;; *) bad "pass-through ($rc): $out $(cat "$WORK/err")" ;; esac
fi
case "$(cat "$WORK/err")" in *"logged"*) pass "pass-through prints the notice" ;; *) bad "pass-through notice: $(cat "$WORK/err")" ;; esac

# ── server-login ─────────────────────────────────────────────────────
before="$(nreq)"
set +e
# covers: server-login agents-nopasswd
k2 server-login agents-nopasswd on >/dev/null 2>"$WORK/err"; rc=$?
set -e
[ "$rc" = 1 ] && [ "$(nreq)" = "$before" ] && pass "on without --yes: the warning, nothing sent" || bad "on without --yes: exit $rc"
case "$(cat "$WORK/err")" in *"full control of this server"*"Fenced agents still have no root"*) pass "the warning" ;; *) bad "warning: $(cat "$WORK/err")" ;; esac
k2 server-login agents-nopasswd on --yes >/dev/null
case "$(last_req)" in 'POST /cli/server-login/agents-nopasswd? {"on":true,"confirm":"yes"}') pass "on --yes sends confirm yes" ;; *) bad "on --yes: $(last_req)" ;; esac
[ "$(last_tok)" = "Bearer owner-tok-77aa" ] && pass "outside a session: the owner token" || bad "owner credential: $(last_tok)"
out="$(k2 server-login agents-nopasswd off)"
case "$out" in *"Still on: /etc/sudoers.d/90-cloud-init-users gives k2 sudo without a password. K2 didn't write it and won't change it"*) pass "off names a file K2 didn't write" ;; *) bad "off: $out" ;; esac
# covers: server-login status
out="$(k2 server-login status)"
case "$out" in *"agents' sudo  : on (set outside K2: /etc/sudoers.d/90-cloud-init-users)"*) pass "status: on (set outside K2)" ;; *) bad "status: $out" ;; esac
case "$out" in *"set, kept in the owner's vault (SERVER_LOGIN)"*) pass "status: the password is in the vault" ;; *) bad "status password: $out" ;; esac
# covers: server-login setup
k2 server-login setup --sudo-rule >/dev/null
case "$(last_req)" in 'POST /cli/server-login/setup? {"sudoRule":true}') pass "setup --sudo-rule" ;; *) bad "setup: $(last_req)" ;; esac
set +e
k2 server-login rotate --yes >/dev/null 2>&1; rc=$?
set -e
[ "$rc" = 2 ] && pass "--yes only goes with agents-nopasswd" || bad "rotate --yes exit $rc"
set +e
k2s server-login setup >/dev/null 2>&1
set -e
[ "$(last_tok)" = "Bearer passport-9f1" ] && pass "server-login in a session sends the passport (the daemon refuses an agent)" || bad "server-login credential: $(last_tok)"
# A K2 shell tab an Owner login opened: the daemon asks for that login's
# own check, which a K2 tab can't give (the vault socket refuses it): one
# request, the refusal, and where to turn it on instead.
before="$(nreq)"
set +e
env -i PATH="$PATH" HOME="$WORK/home" K2_PORT="$PORT" K2_HOOK_SOCK="$WORK/no.sock" K2_HOOK_TOKEN=passport-owner-tab "$K2_CLI" server-login agents-nopasswd on --yes >/dev/null 2>"$WORK/err"; rc=$?
set -e
[ "$rc" = 3 ] && pass "an Owner login's tab: exit 3, nothing changed" || bad "owner tab exit $rc: $(cat "$WORK/err")"
sent="$(tail -n +"$((before + 1))" "$WORK/requests.log" | grep -c 'POST /cli/server-login/agents-nopasswd' || true)"
[ "$sent" = 1 ] && grep -qx 'Bearer passport-owner-tab' "$WORK/tokens.log" && pass "an Owner login's tab: one change request, with the tab's passport (no confirm retry)" || bad "owner tab requests: $(tail -n +"$((before + 1))" "$WORK/requests.log")"
case "$(cat "$WORK/err")" in *"acts as the Owner login that opened it"*"Settings → General"*) pass "an Owner login's tab is told where to turn it on" ;; *) bad "owner tab note: $(cat "$WORK/err")" ;; esac
case "$(cat "$WORK/err")" in *"needs a user check first"*) pass "an Owner login's tab: the daemon's refusal is shown" ;; *) bad "owner tab refusal: $(cat "$WORK/err")" ;; esac

DONE=1
if [ "$fail" != 0 ]; then
    echo "FAIL: sudo_cli" >&2
    exit 1
fi
echo "PASS: sudo_cli"
