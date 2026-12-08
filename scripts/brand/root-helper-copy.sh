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
# line, the RELEASE_BASE default, the block after `fetch() { … }` (the text
# of scripts/brand/release-fallback.block, which brand k5's
# install-mail-helper.sh carries too: scripts/brand/mail-helper-copy.sh), the three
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
import os, re, sys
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
with open(os.path.join(os.path.dirname(src), "brand", "release-fallback.block"), encoding="utf-8") as f:
    BLOCK = "\n" + f.read().split("# ---- block ----\n", 1)[1]
BLOCK = BLOCK.replace("@MAKER@", "scripts/brand/root-helper-copy.sh").replace("@SOURCE@", "scripts/install-root-helper.sh").replace(
    "@CHECKS@", "# Any other answer is refused, and so is a payload that fails the minisign\n# or sha256 check below: neither ever asks GitHub. ")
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
