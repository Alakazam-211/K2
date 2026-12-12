#!/usr/bin/env bash
# A password never goes over plain http to another computer, from a flag,
# a prompt or a pipe (security fix). With K2_HOST a name or address that
# isn't loopback as written (x.localhost here: curl sends it to loopback,
# where the stub is), every command below that sends a password, PIN, API
# key or secret value to the daemon is refused BEFORE it asks or reads,
# typed at a terminal or piped:
#   Error: a password never goes over plain http:// to another computer; use K2_HOST=https://<name> (got: http://x.localhost:<port>)
# as the last stderr line, exit 2, the prompt never shown, the typed line
# never read, and nothing sent after the point where the prompt would be.
# K2_PLAIN_HTTP_OK=1 and a tailnet host don't lift it (the password-flag
# rule is the same; tests/cli/connect_base_and_proxy.sh holds its rows).
# Loopback (K2_HOST unset) still prompts and the typed value reaches the
# stub; so does an https K2_HOST where the prompt comes before any TCP
# request (an https K2_HOST can't reach this plain stub, so the PIN and
# pair-phone prompts, which follow a request, have loopback rows only).
#
# Not refused (K2's ruling): the prompts whose answer goes only to this
# computer's vault socket, never over http: the vault confirms (vault
# password, K2 Connect password, owner login password), k2 vault send
# --stdin, vault confirm-password set and vault restore. With the same
# plain-http K2_HOST they still prompt, the value reaches the vault socket
# and the daemon stub gets nothing at all.
#
# stdin is a pty (so the CLI asks a person), echo off; stdout and stderr
# are files. For a row that must be refused the typed line is already
# waiting in it; for a row that reads, it is typed when the prompt shows
# (a hidden prompt drops what was typed before it). After the run the
# driver reads what is left in the pty: the whole typed line means the
# CLI read nothing.
#
# Refused (cli/src):
#   migrate.sh        vault set, vault rotate (the value goes to the daemon)
#   app-auth.sh       notifications email relay add (relay password)
#   connect.sh        publish visibility ... pin (PIN)
#   llm.sh            llm tokens add-key (API token)
#   users-phones.sh   users pair-phone (login password)
#   clone.sh          users add, users set-password (a login's password)
#   talk-and-workspace.sh  workspace api-key --key-stdin, api-key create
#                     --key-stdin (LLM API keys)
# Each one that reads a pipe has a piped row too.
# Exempt (vault socket only): job.sh (the plan confirm), vault.sh (the
# confirm; send --stdin's value), migrate.sh (confirm-password set,
# restore).
#
# Hermetic: throwaway HOME, every K2_*/K5_*/K2SO_* var unset, stub daemon
# (loopback TCP) and stub vault socket. Opens ports: run it on K2 Compute.
#
#   bash tests/cli/password_prompt_plain_http.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
PY="$(command -v python3)" || { echo "FAIL: python3 required" >&2; exit 1; }
command -v curl >/dev/null || { echo "FAIL: curl required" >&2; exit 1; }

for v in $(env | grep -E '^(K2|K5|K2SO)_' | cut -d= -f1); do unset "$v"; done
unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY all_proxy ALL_PROXY no_proxy NO_PROXY PYTHONPATH

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

# Short: the vault socket path must fit a sun_path.
W="$(mktemp -d /tmp/k2pw-XXXXXX)"
PIDS=()
cleanup() {
    for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done
    rm -rf "$W"
}
trap cleanup EXIT

export HOME="$W/home"
KH="$HOME/.k2"
mkdir -p "$KH" "$W/proj" "$W/backup" "$W/bin"
: >"$W/backup/vault.db"

# ── The stubs: stub.py NAME tcp PORTFILE | NAME unix SOCKPATH. Each logs
# every request (method, path, body) to $W/log-NAME.jsonl. $W/scn.json
# (read on every request) sets the vault knobs: placements (vault show),
# methods and login (confirm/start); no methods is the old vault password.
cat >"$W/stub.py" <<'PYEOF'
import http.server, json, os, socketserver, sys, threading
name, kind, addr = sys.argv[1], sys.argv[2], sys.argv[3]
W = os.path.dirname(os.path.abspath(__file__))
LOG = os.path.join(W, "log-%s.jsonl" % name)
lock = threading.Lock()

def scn():
    try:
        with open(os.path.join(W, "scn.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}

def answer(path, body, s):
    if path == "/cli/vault/show":
        return {"secret": {"id": "sec-1", "name": "API_KEY"}, "placements": s.get("placements", [])}
    if path == "/cli/vault/confirm/start":
        return {"methods": s.get("methods", ["vault-password"]), "login": s.get("login", ""), "expiresIn": 60}
    if path == "/cli/vault/confirm/finish":
        return {"token": "VT-1"}
    if path == "/cli/vault/status":
        return {"confirmPassword": False}
    if path == "/cli/vault/restore":
        return {"vaultId": "vault-1", "secrets": 1, "previous": "/tmp/old.db"}
    if path == "/cli/vault/reveal":
        return {"valueB64": "dmFsdWU="}
    if path == "/cli/vault/systemd-cred":
        return {"confirmText": "Seal API_KEY v1 into acme.service", "version": 1, "authorIsPerson": True,
                "helperReady": True, "allowed": True, "plan": {"secret": "API_KEY", "unit": "acme.service",
                "credPath": "/etc/credstore.encrypted/API_KEY.cred", "readAs": "$CREDENTIALS_DIRECTORY/API_KEY"}}
    if path == "/cli/vault/set":
        return {"created": True, "secret": {"name": "API_KEY", "latestVersion": 1}, "ref": "k2v:API_KEY", "use": "-"}
    if path == "/cli/auth/device/pair-code":
        if "password" in body:
            return {"code": "123456", "qr": {}, "expiresInSecs": 60}
        return {"error": {"code": "password_required", "hint": "type your password again to make a pairing code"}}
    if path == "/cli/publish/visibility":
        if "pin" in body:
            return {"ok": True, "site": {"label": "acme", "visibility": "pin"}}
        return {"ok": True, "check": True}
    if path == "/cli/notifications/email/relay/add":
        return {"relay": {"id": "r1", "host": "smtp.example.test", "port": 587, "tls": "starttls", "fromDomain": "example.test"}, "next": "-"}
    if path == "/cli/workspace/resolve":
        return {"path": "/w/ws1"}
    if path == "/cli/workspace/api-key":
        return {"keySet": True}
    return {"ok": True, "success": True}

class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b""
        path = self.path.split("?", 1)[0]
        with lock, open(LOG, "a") as f:
            f.write(json.dumps({"method": self.command, "path": path,
                                "body": raw.decode("utf-8", "replace")}) + "\n")
        try:
            body = json.loads(raw) if raw.strip() else {}
        except ValueError:
            body = {}
        if not isinstance(body, dict):
            body = {}
        data = json.dumps(answer(path, body, scn())).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = do_PUT = do_DELETE = _any
    def log_message(self, *a):
        pass
    def address_string(self):
        return "stub"

if kind == "tcp":
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    with open(addr + ".tmp", "w") as f:
        f.write(str(srv.server_address[1]))
    os.rename(addr + ".tmp", addr)
else:
    class U(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
        daemon_threads = True
    srv = U(addr, H)
    open(os.path.join(W, "vault-ready"), "w").close()
srv.serve_forever()
PYEOF

"$PY" "$W/stub.py" daemon tcp "$W/port" & PIDS+=("$!")
"$PY" "$W/stub.py" vault unix "$KH/vault.sock" & PIDS+=("$!")
for _ in $(seq 1 100); do
    [ -s "$W/port" ] && [ -f "$W/vault-ready" ] && break
    sleep 0.1
done
[ -s "$W/port" ] && [ -f "$W/vault-ready" ] || { echo "FAIL: a stub never came up" >&2; exit 1; }
DPORT="$(cat "$W/port")"
OWNER="owner-pwprompt-1111"
printf '%s\n' "$DPORT" >"$KH/heartbeat.port"
printf '%s\n' "$OWNER" >"$KH/heartbeat.token"
printf '%s\n' "$OWNER" >"$KH/daemon.token"
chmod 600 "$KH/heartbeat.token" "$KH/daemon.token"

# Unresolvable https hosts: curl gives up quickly (the last
# --connect-timeout and --max-time win).
REAL_CURL="$(command -v curl)"
printf '#!/bin/sh\nexec "%s" "$@" --connect-timeout 2 --max-time 3\n' "$REAL_CURL" >"$W/bin/curl"
chmod +x "$W/bin/curl"

# ── The pty driver: ptyrun.py W STEPS -- cmd…
# STEPS "-": stdin is a pty with echo off and $W/typed already waiting in
# it. "pipe": stdin is a pipe holding $W/typed, its writer closed (what
# is left in it after the run was not read). Else a JSON list of [text, bytes]: each time the text shows on
# stderr, the bytes are typed (for Python's getpass, which flushes what
# was typed before it asks). The
# command runs in a new session with no controlling terminal (its leader is
# a small wrapper that waits for it). stdout to $W/out, stderr to $W/err;
# what the command left unread in the pty to $W/unread. Exits with the
# command's code (128+N for signal N), or 124 when it never finished in
# 30 s (killed; the rows then fail).
cat >"$W/ptyrun.py" <<'PYEOF'
import json, os, subprocess, sys, termios, time
W = sys.argv[1]
pipe = sys.argv[2] == "pipe"
steps = [] if sys.argv[2] in ("-", "pipe") else json.loads(sys.argv[2])
cmd = sys.argv[sys.argv.index("--") + 1:]
wrap = [sys.executable, "-c", """
import os, sys
pid = os.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
_, st = os.waitpid(pid, 0)
sys.exit(os.WEXITSTATUS(st) if os.WIFEXITED(st) else 128 + os.WTERMSIG(st))
"""] + cmd
if pipe:
    s, w = os.pipe()
    with open(os.path.join(W, "typed"), "rb") as f:
        os.write(w, f.read())
    os.close(w)
else:
    m, s = os.openpty()
    a = termios.tcgetattr(s)
    a[3] &= ~termios.ECHO
    termios.tcsetattr(s, termios.TCSANOW, a)
    if not steps:
        with open(os.path.join(W, "typed"), "rb") as f:
            os.write(m, f.read())
with open(os.path.join(W, "out"), "wb") as out, open(os.path.join(W, "err"), "wb") as err:
    p = subprocess.Popen(wrap, stdin=s, stdout=out, stderr=err, preexec_fn=os.setsid)
    end = time.time() + 30
    timed_out = False
    seen = 0
    while p.poll() is None:
        if steps:
            with open(os.path.join(W, "err"), "rb") as f:
                shown = f.read()
            at = shown.find(steps[0][0].encode(), seen)
            if at >= 0:
                seen = at + len(steps[0][0])
                os.write(m, steps.pop(0)[1].encode())
        if time.time() > end:
            os.killpg(p.pid, 9)
            p.wait()
            timed_out = True
            break
        time.sleep(0.05)
os.set_blocking(s, False)
left = b""
while True:
    try:
        chunk = os.read(s, 65536)
    except (BlockingIOError, OSError):
        break
    if not chunk:
        break
    left += chunk
with open(os.path.join(W, "unread"), "wb") as f:
    f.write(left)
if timed_out:
    sys.stderr.write("ptyrun: the command never finished (30 s)\n")
    sys.exit(124)
sys.exit(p.returncode)
PYEOF

# ── Helpers
SECRET="pw-PWPROMPT-typed-5555"
SECRET_B64="$(printf '%s' "$SECRET" | "$PY" -c 'import base64,sys; print(base64.b64encode(sys.stdin.buffer.read()).decode())')"
want_line() { printf 'Error: a password never goes over plain http:// to another computer; use K2_HOST=https://<name> (got: %s)' "$1"; }
WANT="$(want_line "http://x.localhost:$DPORT")"

# run [ENV=V…] -- ARGS…: the CLI with the pty as stdin and $W/typed
# waiting in it. Sets RC, OUT, ERR, UNREAD (what it left unread).
# at_prompt TEXT…: STEPS that type the secret line at each TEXT as it
# shows. A row where the CLI reads types at the prompt, as a person does:
# a hidden prompt drops what was typed before it shows (as getpass does).
# A row that must be refused keeps the line typed ahead, so "nothing was
# read" means the CLI never got as far as the prompt.
at_prompt() {
    "$PY" -c 'import json, sys; print(json.dumps([[t, sys.argv[1] + "\n"] for t in sys.argv[2:]]))' "$SECRET" "$@"
}
TYPED_LINES=1
STEPS=-
run() {
    local -a envs=(K2_PROJECT_PATH="$W/proj")
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    rm -f "$W"/log-*.jsonl "$W/out" "$W/err" "$W/unread"
    : >"$W/typed"
    local i
    for i in $(seq 1 "$TYPED_LINES"); do printf '%s\n' "$SECRET" >>"$W/typed"; done
    RC=0
    env "${envs[@]}" "$PY" "$W/ptyrun.py" "$W" "$STEPS" -- "$K2" "$@" || RC=$?
    OUT="$(cat "$W/out")"
    ERR="$(cat "$W/err")"
    UNREAD="$(tr -d '\r' <"$W/unread")"
}
scn() { printf '%s' "$1" >"$W/scn.json"; }
# reqs: "NAME METHOD path" per request, both stubs.
reqs() {
    local n
    for n in daemon vault; do
        [ -f "$W/log-$n.jsonl" ] || continue
        "$PY" -c '
import json, sys
for l in open(sys.argv[1]):
    r = json.loads(l); print(sys.argv[2], r["method"], r["path"])' "$W/log-$n.jsonl" "$n"
    done
}
# secret_sent: true when the typed value (or its base64) reached a stub.
secret_sent() { cat "$W"/log-*.jsonl 2>/dev/null | grep -Fq -e "$SECRET" -e "$SECRET_B64"; }

# refused LABEL WANT_RC PROMPT WANT_REQS: the prompt was never shown, the
# typed line was never read, the last stderr line is the refusal, the exit
# code is WANT_RC, the stubs got exactly WANT_REQS (newline-separated, may
# be empty) and never the typed value.
refused() {
    local label="$1" want_rc="$2" prompt="$3" want_reqs="$4" got_reqs last
    [ "$RC" != 124 ] || bad "$label: never finished (stderr: $(printf %q "$ERR"))"
    [ "$RC" = "$want_rc" ] && ok "$label: exit $want_rc" || bad "$label: exit $RC, want $want_rc (stderr: $(printf %q "$ERR"))"
    last="$(printf '%s\n' "$ERR" | tail -n 1)"
    [ "$last" = "$WANT" ] && ok "$label: the refusal line" || bad "$label: last stderr line $(printf %q "$last"), want $(printf %q "$WANT")"
    case "$ERR" in
        *"$prompt"*) bad "$label: the prompt was shown: $(printf %q "$ERR")" ;;
        *) ok "$label: the prompt was never shown" ;;
    esac
    if [ "$UNREAD" = "$(tr -d '\r' <"$W/typed")" ]; then
        ok "$label: nothing was read from the terminal"
    else
        bad "$label: the CLI read from the terminal (left: $(printf %q "$UNREAD"))"
    fi
    got_reqs="$(reqs)"
    [ "$got_reqs" = "$want_reqs" ] && ok "$label: only the requests before the prompt" || bad "$label: requests $(printf %q "$got_reqs"), want $(printf %q "$want_reqs")"
    if secret_sent; then bad "$label: the typed value was sent"; else ok "$label: the typed value was not sent"; fi
}
# prompted LABEL PROMPT [ROUTE]: the prompt was shown, no refusal, the
# typed line was read, and (with ROUTE "NAME path") the typed value
# reached that stub route.
prompted() {
    local label="$1" prompt="$2" route="${3:-}"
    [ "$RC" != 124 ] && ok "$label: finished" || bad "$label: never finished (stderr: $(printf %q "$ERR"))"
    case "$ERR" in
        *"$prompt"*) ok "$label: the prompt was shown" ;;
        *) bad "$label: no prompt (exit $RC, stderr: $(printf %q "$ERR"))" ;;
    esac
    case "$ERR" in
        *"a password never goes over plain http"*) bad "$label: refused: $(printf %q "$ERR")" ;;
        *) ok "$label: not refused" ;;
    esac
    [ -z "$UNREAD" ] && ok "$label: the typed line was read" || bad "$label: left unread: $(printf %q "$UNREAD")"
    if [ -n "$route" ]; then
        local n="${route%% *}" p="${route#* }"
        if [ -f "$W/log-$n.jsonl" ] && "$PY" -c '
import json, sys
for l in open(sys.argv[1]):
    r = json.loads(l)
    if r["path"] == sys.argv[2] and (sys.argv[3] in r["body"] or sys.argv[4] in r["body"]):
        sys.exit(0)
sys.exit(1)' "$W/log-$n.jsonl" "$p" "$SECRET" "$SECRET_B64"; then
            ok "$label: the typed value reached $route"
        else
            bad "$label: the typed value never reached $route ($(reqs | tr '\n' ';'))"
        fi
    fi
}

# piped LABEL ROUTE: stdin a pipe: no refusal, the pipe was read and the
# value reached ROUTE ("NAME path").
piped() {
    local label="$1" route="$2" n p
    n="${route%% *}"; p="${route#* }"
    [ "$RC" != 124 ] && ok "$label: finished" || bad "$label: never finished (stderr: $(printf %q "$ERR"))"
    case "$ERR" in
        *"a password never goes over plain http"*) bad "$label: refused: $(printf %q "$ERR")" ;;
        *) ok "$label: not refused" ;;
    esac
    [ -z "$UNREAD" ] && ok "$label: the pipe was read" || bad "$label: left unread: $(printf %q "$UNREAD")"
    if [ -f "$W/log-$n.jsonl" ] && "$PY" -c '
import json, sys
for l in open(sys.argv[1]):
    r = json.loads(l)
    if r["path"] == sys.argv[2] and (sys.argv[3] in r["body"] or sys.argv[4] in r["body"]):
        sys.exit(0)
sys.exit(1)' "$W/log-$n.jsonl" "$p" "$SECRET" "$SECRET_B64"; then
        ok "$label: the piped value reached $route"
    else
        bad "$label: the piped value never reached $route ($(reqs | tr '\n' ';'))"
    fi
}

PLAIN=(K2_HOST=x.localhost)
HTTPS=(K2_HOST=https://k2-lan.example.test PATH="$W/bin:$PATH")

# curl must send x.localhost to loopback here, or the rows mean nothing.
rm -f "$W"/log-*.jsonl
"$REAL_CURL" -s -o /dev/null --max-time 5 --noproxy '*' "http://x.localhost:$DPORT/probe" || true
if [ "$(reqs)" = "daemon GET /probe" ]; then ok "curl sends x.localhost to loopback"; else bad "curl did not send x.localhost to the stub: $(reqs | tr '\n' ';')"; fi

# unasked LABEL WANT_RC WANT_ERR WANT_REQS: no password prompt, the typed
# line never read and never sent, exit WANT_RC, WANT_ERR on stderr, and
# exactly WANT_REQS, none of them the daemon's.
unasked() {
    local label="$1" want_rc="$2" want_err="$3" want_reqs="$4" got_reqs
    [ "$RC" = "$want_rc" ] && ok "$label: exit $want_rc" || bad "$label: exit $RC, want $want_rc (stderr: $(printf %q "$ERR"))"
    case "$ERR" in *assword*": ") bad "$label: a password prompt was shown: $(printf %q "$ERR")" ;; *) ok "$label: no password prompt" ;; esac
    case "$ERR" in *"$want_err"*) ok "$label: says ${want_err:-nothing more}" ;; *) bad "$label: stderr lacks '$want_err': $(printf %q "$ERR")" ;; esac
    if [ "$UNREAD" = "$(tr -d '\r' <"$W/typed")" ]; then ok "$label: nothing was read from the terminal"; else bad "$label: the CLI read from the terminal (left: $(printf %q "$UNREAD"))"; fi
    if secret_sent; then bad "$label: the typed value was sent"; else ok "$label: the typed value was not sent"; fi
    got_reqs="$(reqs)"
    [ "$got_reqs" = "$want_reqs" ] && ok "$label: only its own requests, to the vault socket" || bad "$label: requests $(printf %q "$got_reqs"), want $(printf %q "$want_reqs")"
}

# exempt LABEL PROMPT ROUTE: with the plain-http K2_HOST, the prompt was
# shown, no refusal, the typed line was read, the value reached the vault
# socket's ROUTE and the daemon stub got no request at all.
exempt() {
    local label="$1" prompt="$2" route="$3"
    prompted "$label" "$prompt" "vault $route"
    if [ -s "$W/log-daemon.jsonl" ]; then bad "$label: the daemon (K2_HOST) got $(reqs | grep '^daemon' | tr '\n' ';')"; else ok "$label: the daemon (K2_HOST) got nothing"; fi
}

# Since 0.47.0 a confirm takes a person's own sign-in password, never the
# vault password, and a rollback takes none (_vault_confirm_removed). The
# commands here still take one.
echo "== exempt: the vault plan confirm (job.sh; vault systemd-cred, Linux only) =="
CRED=(vault systemd-cred API_KEY --unit acme.service)
if [ "$(uname -s)" = Linux ]; then
    scn '{"methods": ["owner-login-password"], "login": "admin"}'
    STEPS="$(at_prompt 'Sign-in password for owner login admin: ')"; run "${PLAIN[@]}" -- "${CRED[@]}"; STEPS=-
    exempt "plan confirm, owner login password, remote plain http" 'Sign-in password for owner login admin: ' /cli/vault/confirm/finish
    scn '{"methods": ["connect-password"]}'
    STEPS="$(at_prompt 'Your sign-in password: ')"; run "${PLAIN[@]}" -- "${CRED[@]}"; STEPS=-
    exempt "plan confirm, Connect password, remote plain http" 'Your sign-in password: ' /cli/vault/confirm/finish
else
    run "${PLAIN[@]}" -- "${CRED[@]}"
    unasked "plan confirm off Linux" 2 "linux_only: " ""
fi

echo "== exempt: the vault confirm (vault.sh; vault reveal) =="
scn '{"methods": ["owner-login-password"], "login": "admin"}'
STEPS="$(at_prompt 'Sign-in password for owner login admin: ')"; run "${PLAIN[@]}" -- vault reveal API_KEY; STEPS=-
exempt "confirm, owner login password, remote plain http" 'Sign-in password for owner login admin: ' /cli/vault/confirm/finish
scn '{"methods": ["vault-password"]}'
run "${PLAIN[@]}" -- vault reveal API_KEY
unasked "confirm where only the vault password is offered" 3 "no_confirm_method: " "vault GET /cli/vault/show
vault POST /cli/vault/confirm/start"

echo "== a rollback takes no confirm: no password is asked for =="
scn '{"methods": ["owner-login-password"], "login": "admin"}'
run "${PLAIN[@]}" -- vault rollback API_KEY --to 1
unasked "rollback, remote plain http" 0 "" "vault GET /cli/vault/show
vault POST /cli/vault/rollback"

echo "== exempt: a value for vault send --stdin (vault.sh) =="
scn '{}'
STEPS="$(at_prompt 'Value (not shown): ')"; run "${PLAIN[@]}" -- vault send API_KEY --to agent-a --stdin; STEPS=-
exempt "vault send --stdin value, remote plain http" 'Value (not shown): ' /cli/vault/send

echo "== exempt: a new vault password (migrate.sh; vault confirm-password set) =="
scn '{}'
TYPED_LINES=3
# Your own sign-in password first, then the new one twice (0.47.0).
STEPS="$(at_prompt "Your sign-in password (your Owner login's): " 'New vault password (' 'New vault password, again: ')"; run "${PLAIN[@]}" -- vault confirm-password set; STEPS=-
exempt "new vault password, remote plain http" 'New vault password (' /cli/vault/confirm-password/set
case "$ERR" in *"Your sign-in password (your Owner login's): "*) ok "new vault password: your own sign-in password is asked for first" ;; *) bad "new vault password: no sign-in prompt: $(printf %q "$ERR")" ;; esac
TYPED_LINES=1

echo "== exempt: recovery words (migrate.sh; vault restore) =="
scn '{}'
STEPS="$(at_prompt 'Recovery words')"; run "${PLAIN[@]}" -- vault restore --from "$W/backup"; STEPS=-
exempt "recovery words, remote plain http" 'Recovery words' /cli/vault/restore

echo "== migrate.sh: a secret value for the daemon (vault set, vault rotate) =="
P='Value (not shown): '
run "${PLAIN[@]}" -- vault set API_KEY
refused "vault set value" 2 "$P" ""
STEPS=pipe; run "${PLAIN[@]}" -- vault set API_KEY; STEPS=-
refused "vault set value, piped" 2 "$P" ""
STEPS="$(at_prompt "$P")"; run -- vault set API_KEY; STEPS=-
prompted "vault set value, loopback" "$P" "daemon /cli/vault/set"
STEPS=pipe; run -- vault set API_KEY; STEPS=-
piped "vault set value, piped, loopback" "daemon /cli/vault/set"
STEPS="$(at_prompt "$P")"; run "${HTTPS[@]}" -- vault set API_KEY; STEPS=-
prompted "vault set value, https" "$P"
# K2_PLAIN_HTTP_OK=1 and a tailnet host don't lift it.
run "${PLAIN[@]}" K2_PLAIN_HTTP_OK=1 -- vault set API_KEY
refused "vault set value, K2_PLAIN_HTTP_OK=1" 2 "$P" ""
WANT_SAVED="$WANT"
WANT="$(want_line "http://box.tail1234.ts.net:$DPORT")"
run K2_HOST=box.tail1234.ts.net -- vault set API_KEY
refused "vault set value, a tailnet host" 2 "$P" ""
WANT="$WANT_SAVED"
STEPS=pipe; run "${PLAIN[@]}" -- vault rotate API_KEY; STEPS=-
refused "vault rotate value, piped" 2 "$P" ""
STEPS=pipe; run -- vault rotate API_KEY; STEPS=-
piped "vault rotate value, piped, loopback" "daemon /cli/vault/rotate"

echo "== app-auth.sh: a relay password (notifications email relay add) =="
P='Relay password'
RELAY=(notifications email relay add --host smtp.example.test --username u1 --from-domain example.test)
run "${PLAIN[@]}" -- "${RELAY[@]}"
refused "relay password" 2 "$P" ""
STEPS=pipe; run "${PLAIN[@]}" -- "${RELAY[@]}"; STEPS=-
refused "relay password, piped" 2 "$P" ""
STEPS=pipe; run -- "${RELAY[@]}"; STEPS=-
piped "relay password, piped, loopback" "daemon /cli/notifications/email/relay/add"
STEPS="$(at_prompt "$P")"; run -- "${RELAY[@]}"; STEPS=-
prompted "relay password, loopback" "$P" "daemon /cli/notifications/email/relay/add"
STEPS="$(at_prompt "$P")"; run "${HTTPS[@]}" -- "${RELAY[@]}"; STEPS=-
prompted "relay password, https" "$P"

echo "== connect.sh: a site PIN (publish visibility ... pin) =="
P='PIN for acme'
TYPED_LINES=2
run "${PLAIN[@]}" -- publish visibility acme pin
refused "site PIN" 2 "$P" "daemon POST /cli/publish/visibility"
TYPED_LINES=1
STEPS=pipe; run "${PLAIN[@]}" -- publish visibility acme pin; STEPS=-
refused "site PIN, piped" 2 "$P" "daemon POST /cli/publish/visibility"
STEPS=pipe; run -- publish visibility acme pin; STEPS=-
piped "site PIN, piped, loopback" "daemon /cli/publish/visibility"
TYPED_LINES=2
STEPS="$(at_prompt "PIN for acme" 'The same PIN again: ')"; run -- publish visibility acme pin; STEPS=-
prompted "site PIN, loopback" "$P" "daemon /cli/publish/visibility"
TYPED_LINES=1

echo "== llm.sh: an API token (llm tokens add-key) =="
P='Paste the API token: '
run "${PLAIN[@]}" -- llm tokens add-key claude work
refused "llm API token" 2 "$P" ""
STEPS=pipe; run "${PLAIN[@]}" -- llm tokens add-key claude work; STEPS=-
refused "llm API token, piped" 2 "$P" ""
STEPS=pipe; run -- llm tokens add-key claude work; STEPS=-
piped "llm API token, piped, loopback" "daemon /cli/llm/accounts/add-key"
STEPS="$(at_prompt "$P")"; run -- llm tokens add-key claude work; STEPS=-
prompted "llm API token, loopback" "$P" "daemon /cli/llm/accounts/add-key"
STEPS="$(at_prompt "$P")"; run "${HTTPS[@]}" -- llm tokens add-key claude work; STEPS=-
prompted "llm API token, https" "$P"

echo "== users-phones.sh: a login password (users pair-phone) =="
P='Password for your login: '
run "${PLAIN[@]}" -- users pair-phone
refused "login password" 2 "$P" "daemon POST /cli/auth/device/pair-code"
STEPS=pipe; run "${PLAIN[@]}" -- users pair-phone; STEPS=-
refused "login password, piped" 2 "$P" "daemon POST /cli/auth/device/pair-code"
STEPS=pipe; run -- users pair-phone; STEPS=-
piped "login password, piped, loopback" "daemon /cli/auth/device/pair-code"
STEPS="$(at_prompt "$P")"; run -- users pair-phone; STEPS=-
prompted "login password, loopback" "$P" "daemon /cli/auth/device/pair-code"

echo "== clone.sh: a login's password (users add, users set-password) =="
# getpass: with no terminal to open it reads the pty on stdin.
P='Password: '
TYPED_LINES=2
run "${PLAIN[@]}" -- users add bob
refused "users add password" 2 "$P" ""
# getpass flushes what was typed before it asks: type at each prompt.
GP="[[\"Password: \", \"$SECRET\\n\"], [\"Confirm password: \", \"$SECRET\\n\"]]"
STEPS="$GP"; run -- users add bob; STEPS=-
prompted "users add password, loopback" "$P" "daemon /cli/users/add"
STEPS="$GP"; run "${HTTPS[@]}" -- users add bob; STEPS=-
prompted "users add password, https" "$P"
run "${PLAIN[@]}" -- users set-password bob
refused "users set-password password" 2 "$P" ""
STEPS="$GP"; run -- users set-password bob; STEPS=-
prompted "users set-password password, loopback" "$P" "daemon /cli/users/set-password"
TYPED_LINES=1

echo "== talk-and-workspace.sh: LLM API keys (workspace api-key, api-key create) =="
P='Paste the API key: '
run "${PLAIN[@]}" -- workspace api-key ws1 --key-stdin
refused "workspace API key" 2 "$P" ""
STEPS=pipe; run "${PLAIN[@]}" -- workspace api-key ws1 --key-stdin; STEPS=-
refused "workspace API key, piped" 2 "$P" ""
STEPS=pipe; run -- workspace api-key ws1 --key-stdin; STEPS=-
piped "workspace API key, piped, loopback" "daemon /cli/workspace/api-key"
STEPS="$(at_prompt "$P")"; run -- workspace api-key ws1 --key-stdin; STEPS=-
prompted "workspace API key, loopback" "$P" "daemon /cli/workspace/api-key"
STEPS="$(at_prompt "$P")"; run "${HTTPS[@]}" -- workspace api-key ws1 --key-stdin; STEPS=-
prompted "workspace API key, https" "$P"
P='Paste the LLM API key: '
run "${PLAIN[@]}" -- api-key create --label mon --key-stdin
refused "api-key LLM key" 2 "$P" ""
STEPS=pipe; run "${PLAIN[@]}" -- api-key create --label mon --key-stdin; STEPS=-
refused "api-key LLM key, piped" 2 "$P" ""
STEPS=pipe; run -- api-key create --label mon --key-stdin; STEPS=-
piped "api-key LLM key, piped, loopback" "daemon /cli/api-keys/create"
STEPS="$(at_prompt "$P")"; run -- api-key create --label mon --key-stdin; STEPS=-
prompted "api-key LLM key, loopback" "$P" "daemon /cli/api-keys/create"
STEPS="$(at_prompt "$P")"; run "${HTTPS[@]}" -- api-key create --label mon --key-stdin; STEPS=-
prompted "api-key LLM key, https" "$P"

echo
echo "password_prompt_plain_http: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
