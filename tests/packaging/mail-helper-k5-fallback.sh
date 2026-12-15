#!/usr/bin/env bash
# Brand k5's install-mail-helper.sh (scripts/brand/mail-helper-copy.sh):
# the wrapper fetches install-root-helper.sh from the brand's download host
# (dl.k5.dev) first, and from the GitHub release only when that host gives
# no answer (no connection, HTTP 404 or 5xx): the same rule and the same
# text as brand k5's install-root-helper.sh (scripts/brand/root-helper-copy.sh,
# scripts/brand/release-fallback.block). Brand k2's copy is
# scripts/install-mail-helper.sh byte for byte, and the root installer
# copy is unchanged by the shared block.
#
# Hermetic: no root, no network. The fetched install-root-helper.sh is a
# stand-in that prints its arguments; three local python http servers stand
# in for the download host, github.com and GitHub's asset host
# (K2_TEST_DL_BASE, K2_TEST_GITHUB_ORIGIN, K2_TEST_GITHUB_ASSET_ORIGIN, read
# only with K2_INSTALL_ROOT); each logs every request, so "GitHub was never
# asked" is checked, not assumed.
#
#   bash tests/packaging/mail-helper-k5-fallback.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
command -v python3 >/dev/null || { echo "FAIL: python3 is needed (the stand-in servers)" >&2; exit 1; }
command -v curl >/dev/null || { echo "FAIL: curl is needed" >&2; exit 1; }

pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-mh-k5-fallback.XXXXXX")"
PIDS=()
cleanup() {
	for p in ${PIDS[@]+"${PIDS[@]}"}; do { kill "$p"; wait "$p"; } 2>/dev/null || true; done
	rm -rf "$WORK"
}
trap cleanup EXIT
V=0.47.1

# ── the copies ──────────────────────────────────────────────────────
mkdir -p "$WORK/k2" "$WORK/k5"
K2COPY="$WORK/k2/install-mail-helper.sh"
K5COPY="$WORK/k5/install-mail-helper.sh"
bash "$ROOT/scripts/brand/mail-helper-copy.sh" "$K2COPY" >/dev/null
K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/brand/mail-helper-copy.sh" "$K5COPY" >/dev/null

echo "== brand k2's copy is scripts/install-mail-helper.sh, byte for byte =="
cmp -s "$K2COPY" "$ROOT/scripts/install-mail-helper.sh" || fail "brand k2's copy differs"
for b in k5-preview xy; do
	K2_BRAND_DIR="brand/$b" bash "$ROOT/scripts/brand/mail-helper-copy.sh" "$WORK/$b.sh" >/dev/null
	cmp -s "$WORK/$b.sh" "$ROOT/scripts/install-mail-helper.sh" || fail "brand $b's copy differs (only brand k5 gets the fallback)"
done
ok "brand k2 (and k5-preview, xy): the committed wrapper unchanged"
K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/brand/mail-helper-copy.sh" "$WORK/k5-again.sh" >/dev/null
cmp -s "$K5COPY" "$WORK/k5-again.sh" || fail "brand k5's copy is not the same bytes twice"
ok "brand k5's copy: the same bytes every time (release.sh and daemon-binaries.yml agree)"

echo "== brand k5's copy changes only where it fetches from =="
diff "$K2COPY" "$K5COPY" | grep '^<' >"$WORK/removed.txt" || true
cat >"$WORK/want-removed.txt" <<'EOF'
< BASE="${K2_RELEASE_BASE:-https://github.com/AlakazamLabs/K5/releases/download}"
< curl -fsSL --retry 3 --retry-delay 2 -o "$TMP/install-root-helper.sh" "$BASE/v$VERSION/install-root-helper.sh" \
EOF
cmp -s "$WORK/removed.txt" "$WORK/want-removed.txt" || fail "brand k5's copy drops other lines than the two it replaces:
$(diff "$WORK/want-removed.txt" "$WORK/removed.txt")"
grep -qx 'BASE="${K2_RELEASE_BASE:-https://dl.k5.dev/k5/releases/download}"' "$K5COPY" || fail "brand k5's default base is not dl.k5.dev"
grep -qx 'K2_FALLBACK_REPO="AlakazamLabs/K5"' "$K5COPY" || fail "brand k5's fallback repo"
grep -qF 'fetch_release "$RELEASE_BASE/v$VERSION/install-root-helper.sh" "$TMP/install-root-helper.sh"' "$K5COPY" || fail "brand k5's copy doesn't fetch through fetch_release"
! grep -q '@[A-Z]*@' "$K5COPY" || fail "a placeholder is left in brand k5's copy: $(grep -n '@[A-Z]*@' "$K5COPY")"
bash -n "$K5COPY" || fail "brand k5's copy does not parse"
ok "two lines replaced (the base, the download); the rest of the wrapper is the same text"

echo "== the fetch block is the root installer copy's, the same text =="
K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/brand/root-helper-copy.sh" "$WORK/rh-k5.sh" >/dev/null
blk() { sed -n '/^K2_FALLBACK_REPO=/,/^fetch_release() {/p' "$1"; }
[ -n "$(blk "$K5COPY")" ] && [ "$(blk "$K5COPY")" = "$(blk "$WORK/rh-k5.sh")" ] \
	|| fail "the fallback code differs from install-root-helper.sh's brand k5 copy: $(diff <(blk "$WORK/rh-k5.sh") <(blk "$K5COPY") | head -20)"
grep -qx 'RELEASE_BASE="${K2_RELEASE_BASE:-https://dl.k5.dev/k5/releases/download}"' "$WORK/rh-k5.sh" \
	|| fail "brand k5's install-root-helper.sh does not default to K5's own feed (dl.k5.dev)"
ok "fb_url_ok, fb_dl_fetch, fb_github_fetch: the root installer copy's code; its RELEASE_BASE is K5's own feed"

# ── the stand-in installer and the three servers ────────────────────
mkdir -p "$WORK/rel"
printf '#!/usr/bin/env bash\necho "STAND-IN install-root-helper.sh ran with: $*"\n' >"$WORK/rel/install-root-helper.sh"
cat >"$WORK/stub.py" <<'PY'
import json, os, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
routes_file, log_file, port_file = sys.argv[1:4]
lock = threading.Lock()
class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def do_GET(self):
        with lock:
            with open(log_file, "a") as f:
                f.write("GET %s\n" % self.path)
            try:
                routes = json.load(open(routes_file))
            except FileNotFoundError:
                routes = {}
        r = routes.get(self.path, {"status": 404})
        body = open(r["file"], "rb").read() if "file" in r else b""
        self.send_response(r["status"])
        if "location" in r:
            self.send_header("Location", r["location"])
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
s = ThreadingHTTPServer(("127.0.0.1", 0), H)
open(port_file + ".tmp", "w").write(str(s.server_address[1]))
os.replace(port_file + ".tmp", port_file)
s.serve_forever()
PY
start() {
	python3 -I "$WORK/stub.py" "$WORK/$1.routes" "$WORK/$1.log" "$WORK/$1.port" &
	PIDS+=($!)
	local i=0
	while [ ! -s "$WORK/$1.port" ]; do
		i=$((i + 1)); [ "$i" -lt 100 ] || fail "the $1 stand-in did not start"
		sleep 0.1
	done
}
start dl; start gh; start assets
DLP="$(cat "$WORK/dl.port")"; GHP="$(cat "$WORK/gh.port")"; ASP="$(cat "$WORK/assets.port")"
DOWN_PORT="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
F=install-root-helper.sh
DLBASE="http://127.0.0.1:$DLP/k5/releases/download"
DL_URL="/k5/releases/download/v$V/$F"
GH_URL="/AlakazamLabs/K5/releases/download/v$V/$F"
routes() { printf '%s\n' "$2" >"$WORK/$1.routes"; }
serve() { printf '{"%s": {"status": 200, "file": "%s"}}' "$1" "$WORK/rel/$F"; }
answer() { printf '{"%s": {"status": %s}}' "$1" "$2"; }
goto() { printf '{"%s": {"status": 302, "location": "%s"}}' "$1" "$2"; }

run() { # run [VAR=value...]: brand k5's wrapper, alone in its folder; sets out, rc
	: >"$WORK/dl.log"; : >"$WORK/gh.log"; : >"$WORK/assets.log"
	set +e
	out="$(env K2_INSTALL_ROOT="$WORK/dest" K2_TEST_DL_BASE="$DLBASE" K2_TEST_GITHUB_ORIGIN="http://127.0.0.1:$GHP" \
		K2_TEST_GITHUB_ASSET_ORIGIN="http://127.0.0.1:$ASP" "$@" bash "$K5COPY" --version "$V" --user k2 2>&1)"
	rc=$?
	set -e
}
gets() { grep -c '^GET ' "$WORK/$1.log" || true; }
show() { printf '%s\n' "$out" | sed 's/^/    | /' >&2; }
ran() {
	[ "$rc" -eq 0 ] || { show; fail "$1: exit $rc"; }
	<<<"$out" grep -qF "STAND-IN install-root-helper.sh ran with: --version $V --user k2" || { show; fail "$1: the fetched installer did not run with the arguments"; }
}
refused() {
	[ "$rc" -ne 0 ] || { show; fail "$1: expected a refusal, got exit 0"; }
	! <<<"$out" grep -q "STAND-IN" || { show; fail "$1: the installer ran"; }
}

echo "== dl answers 200: the installer from dl, GitHub never asked =="
routes dl "$(serve "$DL_URL")"; routes gh "$(serve "$GH_URL")"
run
ran "dl 200"
[ "$(gets dl)" = 1 ] && [ "$(gets gh)" = 0 ] && [ "$(gets assets)" = 0 ] || fail "dl 200: dl $(gets dl), gh $(gets gh), assets $(gets assets)"
<<<"$out" grep -qF "fetched $F from http://127.0.0.1:$DLP" || { show; fail "dl 200: no 'fetched from' line"; }
ok "dl 200: from dl only; GitHub never asked"

for code in 404 503; do
	echo "== dl answers $code: the same file from the GitHub release =="
	routes dl "$(answer "$DL_URL" "$code")"; routes gh "$(serve "$GH_URL")"
	run
	ran "dl $code"
	grep -qx "GET $GH_URL" "$WORK/gh.log" || fail "dl $code: GitHub never asked for $F: $(cat "$WORK/gh.log")"
	<<<"$out" grep -qF "gave no answer for $F (HTTP $code)" || { show; fail "dl $code: no fallback line"; }
	ok "dl $code: from GitHub's v$V, the installer ran"
done

echo "== dl unreachable: from the GitHub release through its asset host =="
routes gh "$(goto "$GH_URL" "http://127.0.0.1:$ASP/blob")"; routes assets "$(serve /blob)"
run K2_TEST_DL_BASE="http://127.0.0.1:$DOWN_PORT/k5/releases/download"
ran "dl unreachable"
[ "$(gets gh)" = 1 ] && [ "$(gets assets)" = 1 ] || fail "dl unreachable: gh $(gets gh), assets $(gets assets)"
ok "dl unreachable: GitHub, then its asset host; the installer ran"

for code in 403 401 410; do
	echo "== dl answers $code: refused, GitHub never asked =="
	routes dl "$(answer "$DL_URL" "$code")"; routes gh "$(serve "$GH_URL")"
	run
	refused "dl $code"
	[ "$(gets gh)" = 0 ] || fail "dl $code: GitHub was asked"
	<<<"$out" grep -qF "answered HTTP $code: refused" || { show; fail "dl $code: no refusal line"; }
	ok "dl $code: refused, the installer never ran"
done

echo "== GitHub redirects off the release repo: refused, nothing sent there =="
routes dl "$(answer "$DL_URL" 404)"; routes gh "$(goto "$GH_URL" "http://127.0.0.1:$DLP/elsewhere/$F")"
run
refused "redirect off"
<<<"$out" grep -qF "which is not the release repo or GitHub's asset hosts" || { show; fail "redirect off: no refusal line"; }
! grep -q "/elsewhere/" "$WORK/dl.log" || fail "redirect off: the redirect was followed"
ok "a redirect elsewhere: refused before anything is sent there"

echo "== K2_RELEASE_BASE set: that base only, no fallback =="
mkdir -p "$WORK/mirror/v$V"
run K2_RELEASE_BASE="http://127.0.0.1:$DLP/mirror"
refused "K2_RELEASE_BASE 404"
[ "$(gets gh)" = 0 ] || fail "K2_RELEASE_BASE: GitHub was asked"
grep -qx "GET /mirror/v$V/$F" "$WORK/dl.log" || fail "K2_RELEASE_BASE: the named base was not asked: $(cat "$WORK/dl.log")"
routes dl "$(serve "/mirror/v$V/$F")"
run K2_RELEASE_BASE="http://127.0.0.1:$DLP/mirror"
ran "K2_RELEASE_BASE 200"
ok "a base the person names wins: asked alone, no GitHub fallback"

echo "== beside install-root-helper.sh: that file runs, nothing is fetched =="
cp "$K5COPY" "$WORK/rel/install-mail-helper.sh"
: >"$WORK/dl.log"; : >"$WORK/gh.log"
set +e
out="$(env K2_INSTALL_ROOT="$WORK/dest" K2_TEST_DL_BASE="$DLBASE" bash "$WORK/rel/install-mail-helper.sh" --version "$V" --user k2 2>&1)"
rc=$?
set -e
ran "beside"
[ "$(gets dl)" = 0 ] && [ "$(gets gh)" = 0 ] || fail "beside: something was fetched"
ok "a wrapper beside the installer runs it (as brand k2's)"

echo
echo "mail-helper-k5-fallback: $pass passed, 0 failed"
