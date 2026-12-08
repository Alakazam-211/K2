#!/usr/bin/env bash
# The install-mail-helper.sh wrapper as this build's brand ships it, written
# to OUT (Steward 12-04, 0.47.1 first: brand k5's still fetched from GitHub):
#
#   bash scripts/brand/mail-helper-copy.sh OUT
#
# scripts/brand/root-helper-copy.sh's pattern and rule, for the one-train
# wrapper that runs the root helper's installer (prd-k2-root-helper-v1
# §11.1, RH23). The committed file is brand k2's, byte for byte: every brand
# but k5 gets scripts/install-mail-helper.sh as it is.
#
# Brand k5: the same wrapper with install-root-helper.sh (brand k5's own
# copy, which the release attaches) fetched from the brand's [feeds]
# downloads (dl.k5.dev, <base>/v<version>/install-root-helper.sh) first,
# and from the GitHub release only when the download host gives no answer
# (no connection, TLS or timeout error, a body that broke off, HTTP 404 or
# 5xx). Any other answer is refused and never asks GitHub. The fetch rule is
# the root installer copy's, the same text (scripts/brand/release-fallback.block),
# which is update_fallback.rs's rule in shell. K2_RELEASE_BASE, when set,
# wins as before, with no fallback. A wrapper beside install-root-helper.sh
# still runs that file, unchanged.
#
# Made by exact replacements, each of which must match the source exactly
# once (else this fails, writes nothing): the BASE default, the block after
# the scratch folder's trap, and the installer's download. The output
# depends only on the tree, so release.sh (Step 9) and daemon-binaries.yml
# (the tag's upload job) attach the same bytes.
# Test: tests/packaging/mail-helper-k5-fallback.sh.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ "$#" = 1 ] && [ -n "$1" ] || { echo "usage: mail-helper-copy.sh OUT" >&2; exit 2; }
OUT="$1"
SRC="$ROOT/scripts/install-mail-helper.sh"
[ -f "$SRC" ] || { echo "mail-helper-copy: no $SRC" >&2; exit 2; }
# shellcheck source=scripts/lib/release-repo.sh
source "$ROOT/scripts/lib/release-repo.sh"

dir="${K2_BRAND_DIR:-brand/k2}"
case "$dir" in /*) ;; *) dir="$ROOT/$dir" ;; esac
[ -f "$dir/brand.toml" ] || { echo "mail-helper-copy: no brand file $dir/brand.toml" >&2; exit 2; }
# brand_toml <table|""> <key>: as scripts/brand/root-helper-copy.sh reads it.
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
[ -n "$BRAND_ID" ] || { echo "mail-helper-copy: $dir/brand.toml has no id" >&2; exit 2; }

mkdir -p "$(dirname "$OUT")"
case "$BRAND_ID:$DOWNLOADS" in
    k5:https://github.com/*|k5:) ;;
    k5:https://*)
        TMP_OUT="$(mktemp "$(dirname "$OUT")/.mail-helper-copy.XXXXXX")"
        trap 'rm -f "$TMP_OUT"' EXIT
        python3 -I - "$SRC" "$TMP_OUT" "$DOWNLOADS" "$K2_RELEASE_REPO_DEFAULT" "$K2_RELEASE_REPO_NAMES" \
            "$ROOT/scripts/brand/release-fallback.block" <<'PY'
import re, sys
src, out, dl, repo, names, block_file = sys.argv[1:]
text = open(src, encoding="utf-8").read()

def once(old, new):
    global text
    n = text.count(old)
    if n != 1:
        sys.exit("mail-helper-copy: %r occurs %d times in scripts/install-mail-helper.sh, not once: the brand k5 copy can't be made" % (old, n))
    text = text.replace(old, new)

# The default base: the brand's download host.
m = re.findall(r'^BASE="\$\{K2_RELEASE_BASE:-[^}]*\}"$', text, re.M)
if len(m) != 1:
    sys.exit("mail-helper-copy: the BASE line is not there exactly once")
once(m[0], 'BASE="${K2_RELEASE_BASE:-%s}"' % dl)

# What the block needs (the root installer's own names), then the block.
TRAP = "trap 'rm -rf \"$TMP\"' EXIT\n"
PRE = r'''
# ── Brand k5's copy (scripts/brand/mail-helper-copy.sh) ──
# What the fetch block below uses, as the root installer names them.
log() { printf '[install-mail-helper] %s\n' "$*" >&2; }
die() { printf '[install-mail-helper] ERROR: %s\n' "$*" >&2; exit 1; }
fetch() { curl -fsSL --retry 3 --retry-delay 2 -o "$2" "$1"; }
RELEASE_BASE="$BASE"
DEST_ROOT="${K2_INSTALL_ROOT:-}"
'''
with open(block_file, encoding="utf-8") as f:
    block = "\n" + f.read().split("# ---- block ----\n", 1)[1]
block = (block.replace("@MAKER@", "scripts/brand/mail-helper-copy.sh")
              .replace("@SOURCE@", "scripts/install-mail-helper.sh")
              .replace("@CHECKS@", "# Any other answer is refused and never asks GitHub (the installer it runs\n"
                       "# checks the helper's minisign and sha256 itself). ")
              .replace("@DL@", dl).replace("@REPO@", repo).replace("@NAMES@", names))
once(TRAP, TRAP + PRE + block)

# The installer's download: the download host first, GitHub only on no answer.
once('curl -fsSL --retry 3 --retry-delay 2 -o "$TMP/install-root-helper.sh" "$BASE/v$VERSION/install-root-helper.sh" \\\n',
     'fetch_release "$RELEASE_BASE/v$VERSION/install-root-helper.sh" "$TMP/install-root-helper.sh" \\\n')

open(out, "w", encoding="utf-8").write(text)
PY
        bash -n "$TMP_OUT" || { echo "mail-helper-copy: the brand k5 copy does not parse" >&2; exit 1; }
        chmod 0755 "$TMP_OUT"
        mv -f "$TMP_OUT" "$OUT"
        trap - EXIT
        echo "mail-helper-copy: wrote brand k5's copy ($DOWNLOADS first, the GitHub release $K2_RELEASE_REPO_DEFAULT as the fallback) to $OUT"
        exit 0 ;;
esac
cp "$SRC" "$OUT"
chmod 0755 "$OUT"
echo "mail-helper-copy: wrote brand $BRAND_ID's copy (scripts/install-mail-helper.sh as it is) to $OUT"
