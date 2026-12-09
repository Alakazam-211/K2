#!/bin/sh
# check-seeds: the fuzz seeds' manifest (crates/dwg-format/fuzz/seeds/MANIFEST.md) lists exactly
# the files in that folder, each with its size in bytes and its sha256. (That each seed is what
# the test builder writes is tests/seeds.rs's row.) POSIX sh, awk and a sha256 tool only.
#
#   scripts/check-seeds.sh [ROOT]     exit 0 clean, 1 findings, 2 usage
set -eu
ROOT=${1:-$(cd "$(dirname "$0")/.." && pwd)}
D="$ROOT/crates/dwg-format/fuzz/seeds"
M="$D/MANIFEST.md"
[ -f "$M" ] || { echo "check-seeds: no $M" >&2; exit 2; }
sha() {
  if command -v sha256sum > /dev/null 2>&1; then sha256sum "$1" | cut -c1-64
  else shasum -a 256 "$1" | cut -c1-64; fi
}
bad=0
# the manifest's rows: | `NAME` | SIZE | `SHA256` |
ROWS=$(awk -F'|' '/^\| `[^`]+` \| [0-9]+ \| `[0-9a-f]{64}` \|/ { gsub(/[` ]/, "", $2); gsub(/ /, "", $3); gsub(/[` ]/, "", $4); print $2, $3, $4 }' "$M")
listed=$(printf '%s\n' "$ROWS" | awk 'NF { print $1 }' | sort)
present=$(cd "$D" && ls | grep -v '^MANIFEST\.md$' | sort)
if [ "$listed" != "$present" ]; then
  echo "check-seeds: the manifest's files and the folder's differ:"
  printf '%s\n' "$listed" > /tmp/check-seeds-listed.$$; printf '%s\n' "$present" > /tmp/check-seeds-present.$$
  diff /tmp/check-seeds-listed.$$ /tmp/check-seeds-present.$$ || true
  rm -f /tmp/check-seeds-listed.$$ /tmp/check-seeds-present.$$
  bad=1
fi
n=0
printf '%s\n' "$ROWS" | { while read -r name size want; do
  [ -n "$name" ] || continue
  f="$D/$name"
  [ -f "$f" ] || continue
  have_size=$(wc -c < "$f" | tr -d ' ')
  have_sha=$(sha "$f")
  [ "$have_size" = "$size" ] || { echo "check-seeds: $name: size $have_size, the manifest says $size"; echo bad > /tmp/check-seeds-bad.$$; }
  [ "$have_sha" = "$want" ] || { echo "check-seeds: $name: sha256 $have_sha, the manifest says $want"; echo bad > /tmp/check-seeds-bad.$$; }
done; }
[ -f /tmp/check-seeds-bad.$$ ] && { rm -f /tmp/check-seeds-bad.$$; bad=1; }
n=$(printf '%s\n' "$present" | grep -c . || true)
[ $bad = 0 ] && { echo "check-seeds: clean ($n seeds, each size and sha256 as the manifest says)"; exit 0; }
echo "check-seeds: findings"; exit 1
