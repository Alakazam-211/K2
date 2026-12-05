#!/usr/bin/env bash
# The root helper's installer as this build's brand ships it, written to OUT:
#
#   bash scripts/brand/root-helper-copy.sh OUT
#
# The brand is K2_BRAND_DIR's (unset: brand/k2), as scripts/brand-values.mjs
# reads it. The pattern is scripts/brand/shell-copy.sh's: the committed file
# is brand k2's, byte for byte, and a brand that needs its own gets a copy
# made from it at release time, never a second file in the tree.
#
# Every brand but k5: scripts/install-root-helper.sh as it is (brand k2,
# k5-preview and partners: no change from before).
#
# Brand k5 (ours, releases on its own download host, the brands
# crates/k2-client/src/update_fallback.rs ENABLED names): the same script
# with its release files fetched from the brand's [feeds] downloads
# (dl.k5.dev, <base>/v<version>/<file>) first, and the GitHub release
# (https://github.com/<release repo>/releases/download/v<version>/<file>,
# the same file name) only when the download host gives no answer: no
# connection, TLS or timeout error, a body that broke off, HTTP 404 or 5xx.
# Any other answer, or a payload that fails the minisign or sha256 check,
# is refused and never asks GitHub. update_fallback.rs's rule
# (fallback_for_with, FetchFail::from_status, fallback_redirect_allowed,
# is_fallback_url), in shell. The minisign and sha256 checks are the
# script's own, untouched. K2_RELEASE_BASE, when set, wins as before, with
# no fallback.
#
# The copy is made by exact replacements, each of which must match the
# source exactly once (else this fails, writes nothing): the header's curl
# line, the RELEASE_BASE default, the block after `fetch() { … }`, the three
# release fetches (fetch → fetch_release), and the provenance line. The
# output depends only on the tree, so release.sh (Step 9) and
# daemon-binaries.yml (the tag's upload job) make the same bytes, and
# scripts/k5-feed.sh refuses a K5 release whose install-root-helper.sh is
# anything else. Test: tests/packaging/root-helper-k5-fallback.sh.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ "$#" = 1 ] && [ -n "$1" ] || { echo "usage: root-helper-copy.sh OUT" >&2; exit 2; }
OUT="$1"
SRC="$ROOT/scripts/install-root-helper.sh"
[ -f "$SRC" ] || { echo "root-helper-copy: no $SRC" >&2; exit 2; }
# shellcheck source=scripts/lib/release-repo.sh
source "$ROOT/scripts/lib/release-repo.sh"

dir="${K2_BRAND_DIR:-brand/k2}"
case "$dir" in /*) ;; *) dir="$ROOT/$dir" ;; esac
[ -f "$dir/brand.toml" ] || { echo "root-helper-copy: no brand file $dir/brand.toml" >&2; exit 2; }
# brand_toml <table|""> <key>: a string value of the brand file ("" = top
# level), read without a TOML library, as scripts/k5-feed.sh reads it.
brand_toml() {
    awk -v t="$1" -v k="$2" '
        BEGIN { sect = "" }
        /^[[:space:]]*\[/ { sect = $0; gsub(/[[:space:]]/, "", sect); next }
        (t == "" && sect == "") || (t != "" && sect == "[" t "]") {
            line = $0; sub(/^[[:space:]]*/, "", line)
            if (index(line, k " ") == 1 || index(line, k "=") == 1) {
                if (match(line, /"[^"]*"/)) { print substr(line, RSTART + 1, RLENGTH - 2); exit }
            }
        }' "$dir/brand.toml"
}
BRAND_ID="$(brand_toml "" id)"
DOWNLOADS="$(brand_toml feeds downloads)"
DOWNLOADS="${DOWNLOADS%/}"
[ -n "$BRAND_ID" ] || { echo "root-helper-copy: $dir/brand.toml has no id" >&2; exit 2; }

mkdir -p "$(dirname "$OUT")"
case "$BRAND_ID:$DOWNLOADS" in
    k5:https://github.com/*|k5:) ;;
    k5:https://*)
        TMP_OUT="$(mktemp "$(dirname "$OUT")/.root-helper-copy.XXXXXX")"
        trap 'rm -f "$TMP_OUT"' EXIT
        python3 -I - "$SRC" "$TMP_OUT" "$DOWNLOADS" "$K2_RELEASE_REPO_DEFAULT" "$K2_RELEASE_REPO_NAMES" <<'PY'
import re, sys
src, out, dl, repo, names = sys.argv[1:]
text = open(src, encoding="utf-8").read()

def once(old, new, count=1):
    global text
    n = text.count(old)
    if n != count:
        sys.exit("root-helper-copy: %r occurs %d times in scripts/install-root-helper.sh, not %d: the brand k5 copy can't be made" % (old, n, count))
    text = text.replace(old, new)

# The header's install line names where brand k5's copy lives.
m = re.findall(r"^#   curl -fsSL https://github\.com/[^/]+/[^/]+/releases/download/v<version>/install-root-helper\.sh \\$", text, re.M)
if len(m) != 1:
    sys.exit("root-helper-copy: the header's curl line is not there exactly once")
once(m[0], "#   curl -fsSL --proto '=https' --proto-redir '=https' %s/v<version>/install-root-helper.sh \\" % dl)

# The default base: the brand's download host.
m = re.findall(r'^RELEASE_BASE="\$\{K2_RELEASE_BASE:-[^}]*\}"$', text, re.M)
if len(m) != 1:
    sys.exit("root-helper-copy: the RELEASE_BASE line is not there exactly once")
once(m[0], 'RELEASE_BASE="${K2_RELEASE_BASE:-%s}"' % dl)

FETCH = 'fetch() { curl -fsSL --retry 3 --retry-delay 2 -o "$2" "$1"; }\n'
BLOCK = r'''
# ── Brand k5: the download host first, the GitHub release as the fallback ──
# This copy was made by scripts/brand/root-helper-copy.sh for brand k5
# (brand k2's is scripts/install-root-helper.sh as committed). A release
# file is fetched from RELEASE_BASE (@DL@), <base>/v<version>/<file>.
# Only when that host gives no answer (no connection, TLS or timeout error,
# a body that broke off, HTTP 404 or 5xx) is the same file fetched from the
# GitHub release, https://github.com/@REPO@/releases/download/v<version>/<file>.
# Any other answer is refused, and so is a payload that fails the minisign
# or sha256 check below: neither ever asks GitHub. The GitHub fetch follows
# redirects one hop at a time, https only, and only to the release repo's
# download paths (any of its names) or GitHub's asset hosts. The rule of the
# app's and daemon's updaters (crates/k2-client/src/update_fallback.rs).
# K2_RELEASE_BASE, when set, wins: no fallback for a base the person named.
K2_FALLBACK_REPO="@REPO@"
K2_FALLBACK_REPO_NAMES="@NAMES@"
K2_FALLBACK_ORIGIN="https://github.com"
K2_FALLBACK_ASSET_ORIGINS="https://objects.githubusercontent.com https://release-assets.githubusercontent.com"
K2_FALLBACK_MAX_REDIRS=5
K2_FETCH_PROTO="=https"
K2_FALLBACK_BASE=""
FB_DL_N=0
FB_GH_N=0
FB_SOURCES=""
if [ -z "${K2_RELEASE_BASE:-}" ]; then
	# Hermetic tests only (ignored unless K2_INSTALL_ROOT is set): local
	# stand-ins for the download host, GitHub and its asset host, on http.
	if [ -n "$DEST_ROOT" ] && [ -n "${K2_TEST_DL_BASE:-}${K2_TEST_GITHUB_ORIGIN:-}${K2_TEST_GITHUB_ASSET_ORIGIN:-}" ]; then
		RELEASE_BASE="${K2_TEST_DL_BASE:-$RELEASE_BASE}"
		K2_FALLBACK_ORIGIN="${K2_TEST_GITHUB_ORIGIN:-$K2_FALLBACK_ORIGIN}"
		K2_FALLBACK_ASSET_ORIGINS="${K2_TEST_GITHUB_ASSET_ORIGIN:-$K2_FALLBACK_ASSET_ORIGINS}"
		K2_FETCH_PROTO="=http,https"
	fi
	K2_FALLBACK_BASE="$K2_FALLBACK_ORIGIN/$K2_FALLBACK_REPO/releases/download"
fi

# fb_tag_ok <tag>: a release tag, v<digit>… (never latest or a feed tag).
fb_tag_ok() { [[ "$1" =~ ^v[0-9][A-Za-z0-9.-]*$ ]]; }
# fb_segment_ok <name>: one path segment with nothing to resolve.
fb_segment_ok() { [[ "$1" =~ ^[A-Za-z0-9._+-]+$ ]] && [ "$1" != . ] && [ "$1" != .. ]; }

# fb_url_ok <url>: one the fallback fetches or follows a redirect to: on
# GitHub's asset hosts, or <origin>/<a repo name>/releases/download/<tag>/<file>
# with <tag> a release tag or k5-feed, and no query or fragment. Each origin
# ends at its host, so a port, a name before an @, http or another host
# never matches.
fb_url_ok() {
	local u="$1" o r rest tail tag file
	for o in $K2_FALLBACK_ASSET_ORIGINS; do
		case "$u" in "$o"/*) return 0 ;; esac
	done
	case "$u" in "$K2_FALLBACK_ORIGIN"/*) ;; *) return 1 ;; esac
	rest="${u#"$K2_FALLBACK_ORIGIN"/}"
	case "$rest" in *[?#]*) return 1 ;; esac
	for r in $K2_FALLBACK_REPO_NAMES; do
		case "$rest" in "$r/releases/download/"*) ;; *) continue ;; esac
		tail="${rest#"$r/releases/download/"}"
		tag="${tail%%/*}"
		file="${tail#*/}"
		[ "$tag/$file" = "$tail" ] || continue
		{ fb_tag_ok "$tag" || [ "$tag" = k5-feed ]; } && fb_segment_ok "$file" && return 0
	done
	return 1
}

# fb_where <url>: its scheme and host, printable characters only.
fb_where() {
	local w
	case "$1" in
		*://*) w="${1#*://}"; w="${1%%://*}://${w%%[/?#]*}" ;;
		*) w="${1%%[/?#]*}" ;;
	esac
	printf '%s' "$w" | LC_ALL=C tr -cd '[:graph:]'
}

# fb_dl_fetch <url> <file>: GET from the download host. 0: an answer to
# take (2xx; the checks below still decide); 1: no answer (a curl failure,
# HTTP 404 or 5xx); 2: an answer, refused (any other status). FB_WHY says
# which.
fb_dl_fetch() {
	local code rc=0
	code="$(curl -q -sS -L --proto "$K2_FETCH_PROTO" --proto-redir "$K2_FETCH_PROTO" --max-redirs 10 \
		--retry 3 --retry-delay 2 --connect-timeout 20 -o "$2" -w '%{http_code}' "$1" 2>"$TMP/fb.err")" || rc=$?
	if [ "$rc" != 0 ]; then
		FB_WHY="no answer (curl exit $rc: $(head -c 200 "$TMP/fb.err" | tr '\n' ' '))"
		return 1
	fi
	case "$code" in
		2[0-9][0-9]) return 0 ;;
		404|5[0-9][0-9]) FB_WHY="HTTP $code"; return 1 ;;
		*) FB_WHY="HTTP $code"; return 2 ;;
	esac
}

# fb_github_fetch <url> <file>: GET from the GitHub release, each redirect
# followed only after fb_url_ok, at most K2_FALLBACK_MAX_REDIRS. 1: curl
# failed (its line on stderr); 2: refused (nothing was sent there).
fb_github_fetch() {
	local u="$1" f="$2" n=0 next
	fb_url_ok "$u" || { log "ERROR: $(fb_where "$u") is not the release repo's GitHub release; nothing was sent there"; return 2; }
	while :; do
		next="$(curl -q --no-location --proto "$K2_FETCH_PROTO" -fsS --retry 3 --retry-delay 2 --connect-timeout 20 \
			-o "$f" -w '%{redirect_url}' "$u")" || return 1
		[ -n "$next" ] || return 0
		n=$((n + 1))
		if [ "$n" -gt "$K2_FALLBACK_MAX_REDIRS" ]; then
			log "ERROR: GitHub redirected more than $K2_FALLBACK_MAX_REDIRS times (the last to $(fb_where "$next")); stopped there"
			return 2
		fi
		if ! fb_url_ok "$next"; then
			log "ERROR: GitHub redirected to $(fb_where "$next"), which is not the release repo or GitHub's asset hosts; nothing was sent there"
			return 2
		fi
		u="$next"
	done
}

# fetch_release <url> <file>: a release file. With K2_RELEASE_BASE set,
# exactly fetch. Else the download host, and only when it gives no answer,
# the same file from the GitHub release. A refused answer stops the install.
fetch_release() {
	local url="$1" f="$2" rest tag file gh rc=0
	if [ -z "$K2_FALLBACK_BASE" ]; then
		fetch "$url" "$f"
		return
	fi
	fb_dl_fetch "$url" "$f" || rc=$?
	case "$rc" in
		0)
			FB_DL_N=$((FB_DL_N + 1))
			log "fetched ${url##*/} from $(fb_where "$url")"
			return 0 ;;
		2)
			die "$url answered $FB_WHY: refused. Only no answer (no connection, HTTP 404 or 5xx) falls back to the GitHub release; nothing was installed." ;;
	esac
	rest="${url#"$RELEASE_BASE"/}"
	tag="${rest%%/*}"
	file="${rest#*/}"
	if [ "$rest" = "$url" ] || [ "$tag/$file" != "$rest" ] || ! fb_tag_ok "$tag" || ! fb_segment_ok "$file"; then
		log "$url: $FB_WHY, and it is not a release file this can fetch from GitHub"
		return 1
	fi
	gh="$K2_FALLBACK_BASE/$tag/$file"
	log "$(fb_where "$url") gave no answer for $file ($FB_WHY); fetching the same file from the GitHub release: $gh"
	rm -f "$f"
	fb_github_fetch "$gh" "$f" || { log "the GitHub fallback failed too: $gh"; return 1; }
	FB_GH_N=$((FB_GH_N + 1))
	log "fetched $file from the GitHub release (fallback)"
}
'''
BLOCK = BLOCK.replace("@DL@", dl).replace("@REPO@", repo).replace("@NAMES@", names)
once(FETCH, FETCH + BLOCK)

for suffix in ['"', '.sig"', '.sha256"']:
    once('\tfetch "$URL%s "$TMP/$ASSET' % suffix, '\tfetch_release "$URL%s "$TMP/$ASSET' % suffix)

once('\tPROVENANCE="release v${VERSION} ${ASSET} (minisign + sha256 verified)"\n',
     '\tif [ "$FB_GH_N" -gt 0 ] && [ "$FB_DL_N" -gt 0 ]; then FB_SOURCES="from $(fb_where "$RELEASE_BASE") and the GitHub release (fallback)"\n'
     '\telif [ "$FB_GH_N" -gt 0 ]; then FB_SOURCES="from the GitHub release (fallback: $(fb_where "$RELEASE_BASE") gave no answer)"\n'
     '\telif [ "$FB_DL_N" -gt 0 ]; then FB_SOURCES="from $(fb_where "$RELEASE_BASE")"; fi\n'
     '\tPROVENANCE="release v${VERSION} ${ASSET} (minisign + sha256 verified${FB_SOURCES:+; $FB_SOURCES})"\n')

open(out, "w", encoding="utf-8").write(text)
PY
        bash -n "$TMP_OUT" || { echo "root-helper-copy: the brand k5 copy does not parse" >&2; exit 1; }
        chmod 0755 "$TMP_OUT"
        mv -f "$TMP_OUT" "$OUT"
        trap - EXIT
        echo "root-helper-copy: wrote brand k5's copy ($DOWNLOADS first, the GitHub release $K2_RELEASE_REPO_DEFAULT as the fallback) to $OUT"
        exit 0 ;;
esac
cp "$SRC" "$OUT"
chmod 0755 "$OUT"
echo "root-helper-copy: wrote brand $BRAND_ID's copy (scripts/install-root-helper.sh as it is) to $OUT"
