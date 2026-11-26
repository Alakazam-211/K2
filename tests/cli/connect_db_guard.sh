#!/usr/bin/env bash
# 0.46.19 (connect-db-guard-v1): `k2 connect login` and `logout` check that
# an account server which is not the Supabase project is ours before a
# password or token goes to it: GET <base>/auth/v1/health must answer 200
# from that very host (no redirect followed), with `X-K2-DB: 1` and a GoTrue
# health body. A failure is one line naming the host and what failed, exit 1,
# and nothing else is sent anywhere (never the Supabase default instead). A
# 401 or 403 runs the check again. `login` asks this computer's daemon for
# the account server first (GET /cli/tunnel/account-db); K2_CONNECT_DB_URL in
# the command's own environment still wins.
#
# The words are k2_client::account_db's, which the daemon and the k5 binary
# use; this runs against either CLI (K5_CLI_UNDER_TEST, see
# _cli_under_test.sh). The account server is an https stand-in on loopback
# with a throwaway CA (SSL_CERT_FILE); a recording proxy takes anything that
# would leave this computer, and must see nothing.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
source "$ROOT/tests/cli/_hermetic_cli.sh"
hermetic_cli_env
unset K2_AIRGAP K2_CONNECT_DB_URL
mkdir -p "$HOME/.k2"

PASS=0 FAIL=0
ok() { PASS=$((PASS + 1)); echo "ok $*"; }
bad() { FAIL=$((FAIL + 1)); echo "FAIL: $*" >&2; }

W="$(mktemp -d -t k2-db-guard-XXXXXX)"
PIDS=()
cleanup() {
    for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; done
    rm -rf "$W"
    hermetic_cli_cleanup
}
trap cleanup EXIT

# A throwaway CA and a certificate for 127.0.0.1 signed by it.
cat >"$W/ca.cnf" <<'CNF'
[req]
distinguished_name = dn
x509_extensions = v3_ca
prompt = no
[dn]
CN = k2 connect-db-guard test CA
[v3_ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
CNF
cat >"$W/leaf.ext" <<'EXT'
subjectAltName = IP:127.0.0.1
basicConstraints = CA:FALSE
keyUsage = digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
EXT
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$W/ca.key" -out "$W/ca.pem" -days 2 -config "$W/ca.cnf" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -keyout "$W/leaf.key" -out "$W/leaf.csr" -subj "/CN=127.0.0.1" 2>/dev/null
openssl x509 -req -in "$W/leaf.csr" -CA "$W/ca.pem" -CAkey "$W/ca.key" -CAcreateserial \
    -out "$W/leaf.pem" -days 2 -extfile "$W/leaf.ext" 2>/dev/null
export SSL_CERT_FILE="$W/ca.pem"

# The account server stand-in. W/mode says how /auth/v1/health answers
# (404 | nomark | notgotrue | redirect | ok | ok-then-404); the list answers
# [] (W/list = 401 makes it 401). Each request: "METHOD PATH AUTH=set|none"
# in W/acct.log (never a token).
cat >"$W/acct.py" <<'PY'
import http.server, json, os, ssl, sys
d = sys.argv[1]
HEALTH = {"version": "v2.170.0", "name": "GoTrue", "description": "GoTrue is a user registration and authentication API"}
class H(http.server.BaseHTTPRequestHandler):
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        with open(os.path.join(d, "acct.log"), "a") as f:
            f.write("%s %s AUTH=%s\n" % (self.command, self.path.split("?")[0],
                    "set" if self.headers.get("Authorization") else "none"))
        mode = open(os.path.join(d, "mode")).read().strip()
        path = self.path.split("?")[0]
        status, headers, body = 200, {}, b"{}"
        if path == "/auth/v1/health":
            if mode == "ok-then-404":
                n = int(open(os.path.join(d, "health-count")).read() or 0) + 1
                open(os.path.join(d, "health-count"), "w").write(str(n))
                mode = "ok" if n == 1 else "404"
            if mode == "404":
                status, body = 404, b"not found"
                headers["X-K2-DB"] = "1"
            elif mode == "nomark":
                body = json.dumps(HEALTH).encode()
            elif mode == "notgotrue":
                headers["X-K2-DB"] = "1"
                body = b'{"ok": true}'
            elif mode == "redirect":
                status, body = 302, b""
                headers["Location"] = "https://evil.example/auth/v1/health"
            else:
                headers["X-K2-DB"] = "1"
                body = json.dumps(HEALTH).encode()
        elif path == "/rest/v1/subdomains":
            listed = open(os.path.join(d, "list")).read().strip()
            if listed == "401":
                status, body = 401, b'{"message":"JWT expired"}'
            elif listed == "row":
                body = b'[{"label":"acme","status":"active","tunnel_token":"tun-guard-test"}]'
            else:
                body = b"[]"
        elif path == "/rest/v1/rpc/claim_subdomain":
            status, body = 401, b'{"message":"JWT expired"}'
        self.send_response(status)
        for k, v in headers.items():
            self.send_header(k, v)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = _any
    def log_message(self, *a):
        pass
srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(os.path.join(d, "leaf.pem"), os.path.join(d, "leaf.key"))
srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
open(os.path.join(d, "acct.port.tmp"), "w").write(str(srv.server_address[1]))
os.rename(os.path.join(d, "acct.port.tmp"), os.path.join(d, "acct.port"))
srv.serve_forever()
PY

# The daemon stand-in (plain http, loopback): /cli/tunnel/account-db answers
# W/daemon.json; each request "METHOD PATH AUTH=<the Authorization header>"
# in W/daemon.log.
cat >"$W/daemon.py" <<'PY'
import http.server, os, sys
d = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with open(os.path.join(d, "daemon.log"), "a") as f:
            f.write("%s %s AUTH=%s\n" % (self.command, self.path, self.headers.get("Authorization", "")))
        body = open(os.path.join(d, "daemon.json"), "rb").read()
        self.send_response(200 if self.path == "/cli/tunnel/account-db" else 404)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_POST = do_GET
    def log_message(self, *a):
        pass
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
open(os.path.join(d, "daemon.port.tmp"), "w").write(str(srv.server_address[1]))
os.rename(os.path.join(d, "daemon.port.tmp"), os.path.join(d, "daemon.port"))
srv.serve_forever()
PY

# Anything that would leave this computer: one line per connection.
cat >"$W/proxy.py" <<'PY'
import os, socket, sys
d = sys.argv[1]
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen(8)
open(os.path.join(d, "proxy.port.tmp"), "w").write(str(s.getsockname()[1]))
os.rename(os.path.join(d, "proxy.port.tmp"), os.path.join(d, "proxy.port"))
while True:
    c, _ = s.accept()
    c.settimeout(5)
    try:
        line = c.recv(4096).split(b"\r\n")[0].decode("latin-1")
    except Exception:
        line = "(nothing)"
    with open(os.path.join(d, "proxy.log"), "a") as f:
        f.write(line + "\n")
    c.close()
PY

echo ok >"$W/mode"; echo 200 >"$W/list"; : >"$W/acct.log"; : >"$W/daemon.log"; : >"$W/proxy.log"
echo '{}' >"$W/daemon.json"
for s in acct daemon proxy; do
    python3 -I "$W/$s.py" "$W" &
    PIDS+=("$!")
done
for s in acct daemon proxy; do
    for _ in $(seq 1 100); do [ -s "$W/$s.port" ] && break; sleep 0.05; done
    [ -s "$W/$s.port" ] || { echo "FAIL: the $s stand-in did not start" >&2; exit 1; }
done
P="$(cat "$W/acct.port")"
DB="https://127.0.0.1:$P"
DPORT="$(cat "$W/daemon.port")"
export https_proxy="http://127.0.0.1:$(cat "$W/proxy.port")" HTTPS_PROXY="http://127.0.0.1:$(cat "$W/proxy.port")"
export no_proxy="127.0.0.1,localhost" NO_PROXY="127.0.0.1,localhost"

# run MODE [env...] -- words: one CLI run, the token on stdin.
run() {
    local mode="$1"; shift
    echo "$mode" >"$W/mode"; echo 0 >"$W/health-count"
    : >"$W/acct.log"; : >"$W/daemon.log"
    rm -f "$HOME/.k2/connect-account.json"
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    RC=0
    OUT="$(printf 'jwt-guard-test\n' | env "${envs[@]}" "$CLI" "$@" 2>"$W/err")" || RC=$?
    ERR="$(cat "$W/err")"
    LAST="$(tail -n 1 "$W/err")"
}

expect() {
    local label="$1" got="$2" want="$3"
    if [ "$got" = "$want" ]; then ok "$label"; else bad "$label: got '$got', want '$want'"; fi
}

line() { printf 'Error: the account server 127.0.0.1:%s failed its check: %s. Nothing was sent to it.' "$P" "$1"; }

refused() {
    local label="$1" mode="$2" why="$3"
    run "$mode" K2_CONNECT_DB_URL="$DB" -- connect login --token-stdin --subdomain acme
    expect "$label: exit" "$RC" 1
    expect "$label: the line" "$LAST" "$(line "$why")"
    expect "$label: only the check reached it" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none"
    [ ! -e "$HOME/.k2/connect-account.json" ] && ok "$label: no session saved" || bad "$label: a session was saved"
}

# covers: connect login
refused "a 404 (what the wildcard answers)" 404 "it answered HTTP 404, not 200"
refused "a 200 with no X-K2-DB" nomark "its answer has no X-K2-DB: 1 header"
refused "a body that is not GoTrue's" notgotrue "its answer is not an account server health check"
refused "a redirect to another host" redirect "it redirects to another host (evil.example)"

# The real shape: the token goes to that host, and only there.
run ok K2_CONNECT_DB_URL="$DB" -- connect login --token-stdin --subdomain acme
expect "the real shape: exit" "$RC" 1
expect "the real shape: the check passed, the list answered" "$LAST" "Buy one at https://k2.dev/dashboard then re-run: k2 connect login"
expect "the real shape: the check, then the list with the token" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none
GET /rest/v1/subdomains AUTH=set"

# A 401 checks again; its failure is the line.
echo 401 >"$W/list"
run ok-then-404 K2_CONNECT_DB_URL="$DB" -- connect login --token-stdin --subdomain acme
echo 200 >"$W/list"
expect "a 401, then a failed check: exit" "$RC" 1
expect "a 401, then a failed check: the line" "$LAST" "Error: the account server 127.0.0.1:$P refused the request and now fails its check: it answered HTTP 404, not 200."
expect "a 401, then a failed check: the requests" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none
GET /rest/v1/subdomains AUTH=set
GET /auth/v1/health AUTH=none"

# A 401 from the claim RPC checks again too; its failure is the line, and
# nothing is bound (the daemon stand-in is reachable, so the claim is made).
echo row >"$W/list"
echo '{}' >"$W/daemon.json"
run ok-then-404 K2_PORT="$DPORT" K2_HOOK_TOKEN=tok-guard-test K2_CONNECT_DB_URL="$DB" -- connect login --token-stdin --subdomain acme
echo 200 >"$W/list"
expect "a claim 401, then a failed check: exit" "$RC" 1
expect "a claim 401, then a failed check: the line" "$LAST" "Error: the account server 127.0.0.1:$P refused the request and now fails its check: it answered HTTP 404, not 200."
expect "a claim 401, then a failed check: the requests" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none
GET /rest/v1/subdomains AUTH=set
POST /rest/v1/rpc/claim_subdomain AUTH=set
GET /auth/v1/health AUTH=none"
expect "a claim 401, then a failed check: nothing asked of the daemon" "$(cat "$W/daemon.log")" ""

# A password is never asked for (nor sent) when the check fails.
run 404 K2_CONNECT_DB_URL="$DB" -- connect login --email me@example.test --subdomain acme
expect "password: exit" "$RC" 1
expect "password: the line" "$LAST" "$(line "it answered HTTP 404, not 200")"
case "$ERR" in *password*) bad "password: it was asked for: $ERR" ;; *) ok "password: never asked" ;; esac
expect "password: only the check reached it" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none"

# The daemon's answer: asked first when the environment names no server.
printf '{"url":"%s","source":"served","kind":"served","guardRequired":true}' "$DB" >"$W/daemon.json"
run 404 K2_PORT="$DPORT" K2_HOOK_TOKEN=tok-guard-test -- connect login --token-stdin --subdomain acme
expect "the daemon's server: exit" "$RC" 1
case "$ERR" in
    *"connect: account server $DB (served to the daemon by the relay list)"*) ok "the daemon's server: its line" ;;
    *) bad "the daemon's server: no line naming it: $ERR" ;;
esac
expect "the daemon's server: the check's line" "$LAST" "$(line "it answered HTTP 404, not 200")"
expect "the daemon was asked" "$(cat "$W/daemon.log")" "GET /cli/tunnel/account-db AUTH=Bearer tok-guard-test"
expect "the daemon's server: only the check reached it" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none"

# K2_CONNECT_DB_URL in the command's environment wins; the daemon isn't asked.
run 404 K2_PORT="$DPORT" K2_HOOK_TOKEN=tok-guard-test K2_CONNECT_DB_URL="$DB" -- connect login --token-stdin --subdomain acme
expect "the environment wins: the daemon was not asked" "$(cat "$W/daemon.log")" ""
expect "the environment wins: exit" "$RC" 1

# Up to here nothing left this computer: a failed check never falls back
# to the Supabase project.
expect "no fallback: nothing reached the network" "$(cat "$W/proxy.log")" ""

# An answer the CLI can't take is no answer: the old order, here the
# default (the Supabase project needs no check; the recording proxy stands
# in for the network, so nothing leaves this computer).
echo '{"url":"https://db.example.test"}' >"$W/daemon.json"
run 404 K2_PORT="$DPORT" K2_HOOK_TOKEN=tok-guard-test -- connect login --token-stdin --subdomain acme
case "$ERR" in *"account server https://db.example.test"*) bad "no source: the daemon's url was used: $ERR" ;; *) ok "no source: the daemon's answer is not taken" ;; esac
expect "no source: the stand-in was not called" "$(cat "$W/acct.log")" ""
grep -q '^CONNECT ttgcalfrzzgkxnfepkiu.supabase.co:443 ' "$W/proxy.log" \
    && ok "no source: the default, as with no daemon" || bad "no source: not the default: $(cat "$W/proxy.log")"
: >"$W/proxy.log"

# covers: connect logout
# Logout sends the saved token only to a server that passes the check; a
# failure sends nothing and says nothing.
printf '{"access_token":"acc-guard-test","refresh_token":"r","email":"me@example.test"}' >"$HOME/.k2/connect-account.json"
echo 404 >"$W/mode"; : >"$W/acct.log"
RC=0; K2_CONNECT_DB_URL="$DB" "$CLI" connect logout >/dev/null 2>"$W/err" </dev/null || RC=$?
expect "logout, a failed check: exit 0" "$RC" 0
expect "logout, a failed check: no logout sent" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none"
[ ! -e "$HOME/.k2/connect-account.json" ] && ok "logout: the session is cleared" || bad "logout: the session is still there"
printf '{"access_token":"acc-guard-test","refresh_token":"r","email":"me@example.test"}' >"$HOME/.k2/connect-account.json"
echo ok >"$W/mode"; : >"$W/acct.log"
RC=0; K2_CONNECT_DB_URL="$DB" "$CLI" connect logout >/dev/null 2>"$W/err" </dev/null || RC=$?
expect "logout, a passed check: the logout goes there" "$(cat "$W/acct.log")" "GET /auth/v1/health AUTH=none
POST /auth/v1/logout AUTH=set"

# Nothing ever left this computer (no fallback to the Supabase project).
expect "logout: nothing reached the network" "$(cat "$W/proxy.log")" ""

echo "connect_db_guard: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
