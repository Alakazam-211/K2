#!/usr/bin/env bash
# Brand k5's install-root-helper.sh (scripts/brand/root-helper-copy.sh):
# the payload comes from the brand's download host (dl.k5.dev) first, and
# from the GitHub release only when that host gives no answer (no
# connection, HTTP 404 or 5xx), the rule of
# crates/k2-client/src/update_fallback.rs. Brand k2's copy is
# scripts/install-root-helper.sh byte for byte.
#
# Hermetic: no root, no network, nothing installed for real. The script
# runs with K2_INSTALL_ROOT (every destination under a temp dir) and the
# PATH shims of tests/cli/install_root_helper.sh (id, uname, install, stat,
# visudo, sudo, runuser, minisign: a .sig "verifies" when it carries
# GOOD-SIG for the test key). Three local python http servers stand in for
# the download host, github.com and GitHub's asset host
# (K2_TEST_DL_BASE, K2_TEST_GITHUB_ORIGIN, K2_TEST_GITHUB_ASSET_ORIGIN, read
# only with K2_INSTALL_ROOT); each logs every request, so "GitHub was never
# asked" is checked, not assumed. The real-address redirect rule
# (fb_url_ok) is checked on its own against github.com URLs.
#
#   bash tests/packaging/root-helper-k5-fallback.sh [--base <ref>]
#
# --base <ref>: also require scripts/install-root-helper.sh (brand k2's
# copy) to be byte for byte the file at <ref> (a missing ref fails).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BASE_REF=""
while [ $# -gt 0 ]; do
	case "$1" in
		--base) [ $# -ge 2 ] || { echo "usage: $0 [--base <ref>]" >&2; exit 2; }; BASE_REF="$2"; shift 2 ;;
		*) echo "usage: $0 [--base <ref>]" >&2; exit 2 ;;
	esac
done
command -v python3 >/dev/null || { echo "FAIL: python3 is needed (the stand-in servers)" >&2; exit 1; }
command -v curl >/dev/null || { echo "FAIL: curl is needed" >&2; exit 1; }

pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

# The test process only: no K2_* from the calling shell reaches the script.
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-rh-k5-fallback.XXXXXX")"
PIDS=()
cleanup() {
	for p in ${PIDS[@]+"${PIDS[@]}"}; do { kill "$p"; wait "$p"; } 2>/dev/null || true; done
	rm -rf "$WORK"
}
trap cleanup EXIT

# ── the copies ──────────────────────────────────────────────────────
K2COPY="$WORK/k2/install-root-helper.sh"
K5COPY="$WORK/k5/install-root-helper.sh"
bash "$ROOT/scripts/brand/root-helper-copy.sh" "$K2COPY" >/dev/null
K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/brand/root-helper-copy.sh" "$K5COPY" >/dev/null

echo "== brand k2's copy is scripts/install-root-helper.sh, byte for byte =="
cmp -s "$K2COPY" "$ROOT/scripts/install-root-helper.sh" || fail "brand k2's copy differs from scripts/install-root-helper.sh"
for b in k5-preview xy; do
	K2_BRAND_DIR="brand/$b" bash "$ROOT/scripts/brand/root-helper-copy.sh" "$WORK/$b.sh" >/dev/null
	cmp -s "$WORK/$b.sh" "$ROOT/scripts/install-root-helper.sh" || fail "brand $b's copy differs (only brand k5 gets the fallback)"
done
ok "brand k2 (and k5-preview, xy): the committed script unchanged"
if [ -n "$BASE_REF" ]; then
	git -C "$ROOT" cat-file -e "$BASE_REF:scripts/install-root-helper.sh" 2>/dev/null || fail "--base $BASE_REF: no scripts/install-root-helper.sh at that ref"
	git -C "$ROOT" show "$BASE_REF:scripts/install-root-helper.sh" >"$WORK/base.sh"
	cmp -s "$WORK/base.sh" "$K2COPY" || fail "brand k2's install-root-helper.sh differs from $BASE_REF's"
	ok "brand k2's install-root-helper.sh is $BASE_REF's, byte for byte"
fi
K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/brand/root-helper-copy.sh" "$WORK/k5-again.sh" >/dev/null
cmp -s "$K5COPY" "$WORK/k5-again.sh" || fail "brand k5's copy is not the same bytes twice"
ok "brand k5's copy: the same bytes every time (release.sh and daemon-binaries.yml agree)"

echo "== brand k5's copy changes only where it fetches from =="
diff "$K2COPY" "$K5COPY" | grep '^<' >"$WORK/removed.txt" || true
# A plain heredoc into a file: bash 3.2 mangles a backslash-newline in a
# heredoc inside $( ).
cat >"$WORK/want-removed.txt" <<'EOF'
< #   curl -fsSL https://github.com/Alakazam-211/K2/releases/download/v<version>/install-root-helper.sh \
< RELEASE_BASE="${K2_RELEASE_BASE:-https://github.com/Alakazam-211/K2/releases/download}"
< 	fetch "$URL" "$TMP/$ASSET" || die "download failed: $URL — the root helper ships from v$ROOT_HELPER_FROM. Update the daemon (k2 update) or pass --version / --file."
< 	fetch "$URL.sig" "$TMP/$ASSET.sig" || die "download failed: $URL.sig"
< 	fetch "$URL.sha256" "$TMP/$ASSET.sha256" || die "download failed: $URL.sha256"
< 	PROVENANCE="release v${VERSION} ${ASSET} (minisign + sha256 verified)"
EOF
cmp -s "$WORK/removed.txt" "$WORK/want-removed.txt" || fail "brand k5's copy drops other lines of the script than the six it replaces:
$(diff "$WORK/want-removed.txt" "$WORK/removed.txt")"
grep -qx 'RELEASE_BASE="${K2_RELEASE_BASE:-https://dl.k5.dev/k5/releases/download}"' "$K5COPY" || fail "brand k5's default base is not dl.k5.dev"
grep -qx 'K2_FALLBACK_REPO="Alakazam-211/K2"' "$K5COPY" || fail "brand k5's fallback repo"
for l in 'fetch_release "$URL" "$TMP/$ASSET"' 'fetch_release "$URL.sig"' 'fetch_release "$URL.sha256"'; do
	grep -qF "$l" "$K5COPY" || fail "brand k5's copy lacks: $l"
done
bash -n "$K5COPY" || fail "brand k5's copy does not parse"
ok "six lines replaced (header, base, three fetches, provenance); every check, key and step is the same text"

echo "== the redirect rule, at GitHub's real addresses (update_fallback.rs is_fallback_url, fallback_redirect_allowed) =="
FNS="$WORK/fns.sh"
sed -n '/^K2_FALLBACK_REPO=/,/^# fb_where /p' "$K5COPY" >"$FNS"
grep -q '^fb_url_ok()' "$FNS" || fail "fb_url_ok not found in brand k5's copy"
url_ok() { (DEST_ROOT="" K2_RELEASE_BASE="" TMP="$WORK"; source "$FNS"; fb_url_ok "$1"); }
for u in \
	"https://github.com/Alakazam-211/K2/releases/download/v0.47.0/k2-root-helper-linux-x86_64" \
	"https://github.com/AlakazamLabs/K5/releases/download/v0.47.0/k2-root-helper-linux-x86_64.sig" \
	"https://github.com/AlakazamLabs/K5/releases/download/k5-feed/latest.json" \
	"https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sp=r&sig=x" \
	"https://objects.githubusercontent.com/github-production-release-asset-2e65be/1/2"; do
	url_ok "$u" || fail "fb_url_ok refused $u"
done
for u in \
	"http://github.com/Alakazam-211/K2/releases/download/v0.47.0/x" \
	"https://github.com:8443/Alakazam-211/K2/releases/download/v0.47.0/x" \
	"https://evil@github.com/Alakazam-211/K2/releases/download/v0.47.0/x" \
	"https://github.com.evil.example/Alakazam-211/K2/releases/download/v0.47.0/x" \
	"https://github.com/Someone/Fork/releases/download/v0.47.0/x" \
	"https://github.com/Alakazam-211/K2/releases/latest/download/x" \
	"https://github.com/Alakazam-211/K2/releases/download/latest/x" \
	"https://github.com/Alakazam-211/K2/releases/download/k2-feed/latest.json" \
	"https://github.com/Alakazam-211/K2/releases/download/v0.47.0/x?y=1" \
	"https://github.com/Alakazam-211/K2/releases/download/v0.47.0/a/b" \
	"https://github.com/Alakazam-211/K2/releases/download/v0.47.0/.." \
	"https://github.com/Alakazam-211/K2/archive/v0.47.0.tar.gz" \
	"http://release-assets.githubusercontent.com/x" \
	"https://release-assets.githubusercontent.com:444/x" \
	"https://dl.k5.dev/k5/releases/download/v0.47.0/x"; do
	if url_ok "$u"; then fail "fb_url_ok let through $u"; fi
done
ok "only the release repo's download paths (either name; a v-tag or k5-feed) and GitHub's asset hosts, https, no port or name"

# ── shims (tests/cli/install_root_helper.sh's) ──────────────────────
SHIMS="$WORK/shims"
mkdir -p "$SHIMS"
REAL_INSTALL="$(command -v install)"
REAL_STAT="$(command -v stat)"
cat >"$SHIMS/id" <<'SH'
#!/bin/sh
if [ "${1:-}" = "-u" ]; then echo 0; exit 0; fi
exit 0
SH
cat >"$SHIMS/uname" <<'SH'
#!/bin/sh
case "${1:-}" in -s) echo Linux ;; -m) echo x86_64 ;; *) echo Linux ;; esac
SH
cat >"$SHIMS/install" <<SH
#!/bin/sh
args=""
while [ \$# -gt 0 ]; do
    case "\$1" in
        -o|-g) shift 2 ;;
        *) args="\$args
\$1"; shift ;;
    esac
done
IFS='
'
# shellcheck disable=SC2086
exec "$REAL_INSTALL" \$args
SH
cat >"$SHIMS/stat" <<SH
#!/bin/sh
if [ "\$1" = "-c" ]; then
    mode=\$("$REAL_STAT" -c '%a' "\$3" 2>/dev/null || "$REAL_STAT" -f '%Lp' "\$3")
    echo "root:root \$mode"
    exit 0
fi
exec "$REAL_STAT" "\$@"
SH
cat >"$SHIMS/visudo" <<'SH'
#!/bin/sh
exit 0
SH
for t in sudo runuser; do
	printf '#!/bin/sh\necho "%s must not run in the hermetic test" >&2\nexit 99\n' "$t" >"$SHIMS/$t"
done
cat >"$SHIMS/minisign" <<'SH'
#!/bin/sh
sig=""; pub=""
while [ $# -gt 0 ]; do
    case "$1" in -x) sig="$2"; shift 2 ;; -p) pub="$2"; shift 2 ;; *) shift ;; esac
done
grep -q "^RWTESTKEY\$" "$pub" || exit 1
grep -q GOOD-SIG "$sig" || exit 1
sed -n 's/^trusted comment: //p' "$sig"
SH
if ! command -v sha256sum >/dev/null 2>&1; then
	printf '#!/bin/sh\nexec shasum -a 256 "$@"\n' >"$SHIMS/sha256sum"
fi
chmod +x "$SHIMS"/*
export PATH="$SHIMS:$PATH"
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

# ── the release files: good, a bad signature, a bad sha256 ──────────
V=0.47.0
A="k2-root-helper-linux-x86_64"
make_release() { # make_release <dir> <sig GOOD-SIG|BAD-SIG> <sha good|bad>
	local d="$1"
	mkdir -p "$d"
	{ printf '\177ELF'; printf 'padding\0'; printf 'K2_ROOT_HELPER_BUILD v=%s proto=4 arch=x86_64;' "$V"; printf '\0tail'; } >"$d/$A"
	printf 'untrusted comment: test\n%s\ntrusted comment: file:%s version:%s protocol:4\nGLOBAL\n' "$2" "$A" "$V" >"$d/$A.sig"
	if [ "$3" = good ]; then (cd "$d" && sha "$A" >"$A.sha256"); else printf '%064d  %s\n' 0 "$A" >"$d/$A.sha256"; fi
}
make_release "$WORK/rel/good" GOOD-SIG good
make_release "$WORK/rel/badsig" BAD-SIG good
make_release "$WORK/rel/badsha" GOOD-SIG bad

# ── three stand-in servers: dl, github, assets ──────────────────────
cat >"$WORK/stub.py" <<'PY'
import json, sys, threading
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
        body = b""
        if "file" in r:
            body = open(r["file"], "rb").read()
        self.send_response(r["status"])
        if "location" in r:
            self.send_header("Location", r["location"])
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
s = ThreadingHTTPServer(("127.0.0.1", 0), H)
open(port_file + ".tmp", "w").write(str(s.server_address[1]))
import os; os.replace(port_file + ".tmp", port_file)
s.serve_forever()
PY
start() { # start <name>: sets <NAME>_PORT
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
DL_PATH="/k5/releases/download/v$V"
GH_PATH="/Alakazam-211/K2/releases/download/v$V"
GH_PATH2="/AlakazamLabs/K5/releases/download/v$V"
DLBASE="http://127.0.0.1:$DLP/k5/releases/download"

# routes <server> <json>: what the server answers from now on.
routes() { printf '%s\n' "$2" >"$WORK/$1.routes"; }
# files <prefix> <dir>: the three files at <prefix>/<name>, 200.
files() {
	python3 -I -c 'import json,sys; p,d,a=sys.argv[1:]; print(json.dumps({"%s/%s%s" % (p,a,s): {"status":200,"file":"%s/%s%s" % (d,a,s)} for s in ("",".sig",".sha256")}))' "$1" "$2" "$A"
}
# status <prefix> <code>: every one of the three answers <code>.
status() {
	python3 -I -c 'import json,sys; p,c,a=sys.argv[1:]; print(json.dumps({"%s/%s%s" % (p,a,s): {"status":int(c)} for s in ("",".sig",".sha256")}))' "$1" "$2" "$A"
}
# redirect <prefix> <to-prefix>: each of the three answers 302 to <to-prefix>/<name>.
redirect() {
	python3 -I -c 'import json,sys; p,t,a=sys.argv[1:]; print(json.dumps({"%s/%s%s" % (p,a,s): {"status":302,"location":"%s/%s%s" % (t,a,s)} for s in ("",".sig",".sha256")}))' "$1" "$2" "$A"
}
merge() { python3 -I -c 'import json,sys; m={}; [m.update(json.loads(x)) for x in sys.argv[1:]]; print(json.dumps(m))' "$@"; }

N=0
run() { # run [VAR=value...]: brand k5's copy into a fresh dest; sets out, rc, DEST
	N=$((N + 1))
	DEST="$WORK/box$N"
	: >"$WORK/dl.log"; : >"$WORK/gh.log"; : >"$WORK/assets.log"
	set +e
	out="$(env K2_INSTALL_ROOT="$DEST" K2_ROOT_HELPER_TEST_PUBKEYS=RWTESTKEY \
		K2_TEST_DL_BASE="$DLBASE" K2_TEST_GITHUB_ORIGIN="http://127.0.0.1:$GHP" \
		K2_TEST_GITHUB_ASSET_ORIGIN="http://127.0.0.1:$ASP" "$@" \
		bash "$K5COPY" --version "$V" 2>&1)"
	rc=$?
	set -e
}
gets() { grep -c '^GET ' "$WORK/$1.log" || true; }
show() { printf '%s\n' "$out" | sed 's/^/    | /' >&2; }
installed_good() {
	[ "$rc" -eq 0 ] || { show; fail "$1: exit $rc"; }
	cmp -s "$WORK/rel/good/$A" "$DEST/usr/local/libexec/k2-root-helper" || { show; fail "$1: the installed helper is not the release's bytes"; }
	<<<"$out" grep -q "minisign + sha256 verified" || { show; fail "$1: no verified provenance"; }
}
nothing_installed() {
	[ "$rc" -ne 0 ] || { show; fail "$1: expected a refusal, got exit 0"; }
	[ ! -e "$DEST/usr/local/libexec/k2-root-helper" ] || fail "$1: a helper was installed"
	[ ! -e "$DEST/etc/sudoers.d/k2-root-helper" ] || fail "$1: sudoers was written"
}

echo "== dl answers 200 with a good payload: installed from dl, GitHub never asked =="
routes dl "$(files "$DL_PATH" "$WORK/rel/good")"
routes gh "$(files "$GH_PATH" "$WORK/rel/good")"
run
installed_good "dl 200"
[ "$(gets dl)" = 3 ] || fail "dl 200: dl asked $(gets dl) times, want 3"
[ "$(gets gh)" = 0 ] && [ "$(gets assets)" = 0 ] || fail "dl 200: GitHub was asked: $(cat "$WORK/gh.log" "$WORK/assets.log")"
<<<"$out" grep -qF "fetched $A from http://127.0.0.1:$DLP" || { show; fail "dl 200: no 'fetched from' line"; }
<<<"$out" grep -qF "minisign + sha256 verified; from http://127.0.0.1:$DLP)" || { show; fail "dl 200: provenance does not name dl"; }
ok "dl 200: from dl only, minisign + sha256 checked, GitHub never asked"

for code in 404 500 503; do
	echo "== dl answers $code: the payload from the GitHub release, checks pass =="
	routes dl "$(status "$DL_PATH" "$code")"
	routes gh "$(files "$GH_PATH" "$WORK/rel/good")"
	run
	installed_good "dl $code"
	# 404 is asked once a file; 5xx is a transient error curl retries (--retry 3).
	[ "$(gets dl)" -ge 3 ] || fail "dl $code: dl asked $(gets dl) times"
	for s in "" .sig .sha256; do
		grep -qx "GET $GH_PATH/$A$s" "$WORK/gh.log" || fail "dl $code: GitHub never asked for $A$s: $(cat "$WORK/gh.log")"
	done
	<<<"$out" grep -qF "gave no answer for $A (HTTP $code)" || { show; fail "dl $code: no fallback line"; }
	<<<"$out" grep -qF "fetched $A from the GitHub release (fallback)" || { show; fail "dl $code: no fallback fetch line"; }
	<<<"$out" grep -qF "from the GitHub release (fallback: http://127.0.0.1:$DLP gave no answer)" || { show; fail "dl $code: provenance"; }
	ok "dl $code: the same three files from GitHub's v$V, verified, installed"
done

echo "== dl unreachable: the payload from the GitHub release, through its asset host =="
routes gh "$(redirect "$GH_PATH" "http://127.0.0.1:$ASP/blob")"
routes assets "$(files /blob "$WORK/rel/good")"
run K2_TEST_DL_BASE="http://127.0.0.1:$DOWN_PORT/k5/releases/download"
installed_good "dl unreachable"
[ "$(gets gh)" = 3 ] && [ "$(gets assets)" = 3 ] || fail "dl unreachable: gh $(gets gh), assets $(gets assets) requests"
<<<"$out" grep -qF "gave no answer for $A (no answer (curl exit 7" || { show; fail "dl unreachable: the reason"; }
ok "dl unreachable: GitHub's release, redirected to its asset host, verified, installed"

echo "== dl answers another status (403): refused, GitHub never asked =="
routes dl "$(status "$DL_PATH" 403)"
routes gh "$(files "$GH_PATH" "$WORK/rel/good")"
run
nothing_installed "dl 403"
[ "$(gets gh)" = 0 ] && [ "$(gets assets)" = 0 ] || fail "dl 403: GitHub was asked"
<<<"$out" grep -qF "answered HTTP 403: refused" || { show; fail "dl 403: the reason"; }
ok "dl 403: refused, nothing installed, GitHub never asked"

echo "== dl serves a payload that fails a check: refused, the fallback never asked =="
for bad in badsig badsha; do
	routes dl "$(files "$DL_PATH" "$WORK/rel/$bad")"
	routes gh "$(files "$GH_PATH" "$WORK/rel/good")"
	run
	nothing_installed "dl $bad"
	[ "$(gets gh)" = 0 ] && [ "$(gets assets)" = 0 ] || fail "dl $bad: GitHub was asked: $(cat "$WORK/gh.log")"
	case "$bad" in
		badsig) <<<"$out" grep -qF "MINISIGN VERIFICATION FAILED" || { show; fail "dl badsig: not the minisign refusal"; } ;;
		badsha) <<<"$out" grep -qF "SHA256 MISMATCH" || { show; fail "dl badsha: not the sha256 refusal"; } ;;
	esac
	ok "dl $bad: refused by the script's own check, nothing installed, GitHub never asked"
done

echo "== the fallback's redirects =="
routes dl "$(status "$DL_PATH" 404)"
routes gh "$(merge "$(redirect "$GH_PATH" "http://127.0.0.1:$GHP$GH_PATH2")" "$(files "$GH_PATH2" "$WORK/rel/good")")"
run
installed_good "redirect to the repo's other name"
grep -qx "GET $GH_PATH2/$A" "$WORK/gh.log" || fail "the other repo name was not followed: $(cat "$WORK/gh.log")"
ok "a redirect to the repo's other name (AlakazamLabs/K5) is followed"
routes gh "$(redirect "$GH_PATH" "http://127.0.0.1:$DLP/elsewhere")"
run
nothing_installed "redirect off GitHub"
! grep -q elsewhere "$WORK/dl.log" || fail "the off-GitHub redirect was contacted: $(cat "$WORK/dl.log")"
<<<"$out" grep -qF "which is not the release repo or GitHub's asset hosts; nothing was sent there" || { show; fail "redirect off GitHub: the reason"; }
ok "a redirect anywhere else is refused before that address is contacted"
routes gh "$(redirect "$GH_PATH" "http://127.0.0.1:$GHP/Someone/Fork/releases/download/v$V")"
run
nothing_installed "redirect to a fork"
! grep -q Someone "$WORK/gh.log" || fail "the fork was contacted"
ok "a redirect to another repo on GitHub is refused too"
routes gh "$(status "$GH_PATH" 404)"
run
nothing_installed "dl and GitHub 404"
<<<"$out" grep -qF "the GitHub fallback failed too" && <<<"$out" grep -qF "download failed:" || { show; fail "both 404: the reason"; }
ok "dl and GitHub both 404: refused, nothing installed"

echo "== per file, as the updaters: the .sig from GitHub when dl has only the binary =="
routes dl "$(merge "$(status "$DL_PATH" 404)" "$(files "$DL_PATH" "$WORK/rel/good" | python3 -I -c 'import json,sys; m=json.load(sys.stdin); print(json.dumps({k:v for k,v in m.items() if not k.endswith((".sig",".sha256"))}))')")"
routes gh "$(files "$GH_PATH" "$WORK/rel/good")"
run
installed_good "mixed"
! grep -qx "GET $GH_PATH/$A" "$WORK/gh.log" && grep -qx "GET $GH_PATH/$A.sig" "$WORK/gh.log" || fail "mixed: $(cat "$WORK/gh.log")"
<<<"$out" grep -qF "from http://127.0.0.1:$DLP and the GitHub release (fallback)" || { show; fail "mixed: provenance"; }
ok "the binary from dl, the .sig and .sha256 from GitHub, checked together"

echo "== K2_RELEASE_BASE named: it wins, no fallback =="
routes dl "$(status "$DL_PATH" 404)"
routes gh "$(files "$GH_PATH" "$WORK/rel/good")"
run K2_RELEASE_BASE="$DLBASE"
nothing_installed "K2_RELEASE_BASE"
[ "$(gets dl)" = 1 ] || fail "K2_RELEASE_BASE: dl asked $(gets dl) times"
[ "$(gets gh)" = 0 ] || fail "K2_RELEASE_BASE: GitHub was asked"
<<<"$out" grep -qF "download failed: $DLBASE/v$V/$A" || { show; fail "K2_RELEASE_BASE: the reason"; }
mkdir -p "$WORK/mirror/v$V"; cp "$WORK/rel/good/"* "$WORK/mirror/v$V/"
run K2_RELEASE_BASE="file://$WORK/mirror"
installed_good "K2_RELEASE_BASE file://"
[ "$(gets dl)" = 0 ] && [ "$(gets gh)" = 0 ] || fail "file:// mirror: a server was asked"
<<<"$out" grep -qF "(minisign + sha256 verified)" || { show; fail "file:// mirror: provenance changed"; }
ok "K2_RELEASE_BASE: used as named (file:// too), never the fallback"

echo ""
echo "PASS: brand k5's root-helper installer fallback ($pass checks)"
