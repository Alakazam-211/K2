#!/bin/sh
# check-marks: fail when a published file of the format crate (crates/dwg-format) names a
# vendor's company or product (the company, its CAD program, or that program's short name as a
# word), except the one trademark line its README carries. "DWG" is the file type's name and
# isn't checked here. POSIX sh, grep, awk and a sha256 tool only.
#
# This script holds no mark itself: each is put together from pieces when it runs, and the one
# line allowed is known by its sha256 (of the line's text, without its newline), never by its
# text. scripts/test-check-marks.sh checks that neither script holds a mark.
#
#   scripts/check-marks.sh [ROOT [FILE...]]
#   scripts/check-marks.sh --package DIR LIST
#
# ROOT: the repo root (default: this script's repo). FILEs: the files to read, paths from ROOT
# (default: the crate's package files: Cargo.toml, README.md, CHANGELOG.md, SECURITY.md,
# PROVENANCE.md, the licences and src/). A listed FILE that isn't a file is a finding.
# --package: DIR is the crate's package unpacked (what a publish uploads), LIST its
# `cargo package --list` (stdout only): every entry of LIST is read from DIR, and an entry DIR
# doesn't hold (a line that is no file name, such as a warning cargo wrote to stderr) is a
# finding.
# The README must carry the line exactly once; any other mention, in any file, is a finding.
# Exit 0 clean, 1 findings (each printed as PATH:LINE: TEXT), 2 usage.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
LIST=$(mktemp); HITS=$(mktemp); OUT=$(mktemp)
trap 'rm -f "$LIST" "$HITS" "$OUT"' EXIT
if [ "${1:-}" = --package ]; then
  [ $# = 3 ] && [ -d "$2" ] && [ -f "$3" ] || { echo "usage: check-marks.sh --package DIR LIST" >&2; exit 2; }
  cp "$3" "$LIST"
  cd "$2"
  CRATE=.
  README=README.md
  given=1
else
  ROOT=${1:-$(cd "$HERE/.." && pwd)}
  [ -d "$ROOT" ] || { echo "check-marks: no directory $ROOT" >&2; exit 2; }
  [ $# -gt 0 ] && shift
  cd "$ROOT"
  CRATE=crates/dwg-format
  README=$CRATE/README.md
  given=0
  if [ $# -gt 0 ]; then
    for f in "$@"; do printf '%s\n' "$f"; done > "$LIST"
    given=1
  else
    for f in Cargo.toml README.md CHANGELOG.md SECURITY.md PROVENANCE.md LICENSE-MIT LICENSE-APACHE; do
      printf '%s\n' "$CRATE/$f"
    done > "$LIST"
    find "$CRATE/src" -type f -name '*.rs' | sort >> "$LIST"
  fi
fi
# the marks, lower case, from pieces: the company, its program, the program's short name
cad=cad
COMPANY="aut""odesk"
PROGRAM="auto""$cad"
SHORT="a""$cad"
MARKS="$COMPANY|$PROGRAM|(^|[^a-z0-9_])$SHORT([^a-z0-9_]|\$)"
# the one line allowed (the Steward's wording), by its sha256
LINE_SHA=17287a34c12c04ca520670870cfa7c759eee2e4799df790b450ae99fa2d0b468
sha() {
  if command -v sha256sum > /dev/null 2>&1; then printf '%s' "$1" | sha256sum | cut -c1-64
  else printf '%s' "$1" | shasum -a 256 | cut -c1-64; fi
}
: > "$HITS"
: > "$OUT"
readme_read=0
while IFS= read -r f; do
  if [ ! -f "$f" ]; then
    # a listed entry that isn't a file of the tree or the package is a finding, never skipped
    [ $given = 1 ] && printf 'check-marks: listed, but not a file here: %s\n' "$f" >> "$OUT"
    continue
  fi
  [ "$f" = "$README" ] && readme_read=1
  # each line naming a mark, as PATH TAB LINE TAB TEXT
  awk -v f="$f" -v marks="$MARKS" 'tolower($0) ~ marks { print f "\t" NR "\t" $0 }' "$f" >> "$HITS"
done < "$LIST"
allowed=0
TAB=$(printf '\t')
while IFS="$TAB" read -r f n text; do
  if [ "$f" = "$README" ] && [ "$(sha "$text")" = "$LINE_SHA" ]; then
    allowed=$((allowed + 1))
  else
    printf '%s:%s: %s\n' "$f" "$n" "$text" >> "$OUT"
  fi
done < "$HITS"
bad=0
if [ -s "$OUT" ]; then cat "$OUT"; bad=1; fi
if [ $readme_read = 0 ]; then
  echo "check-marks: $README is not among the files read"
  bad=1
elif [ $allowed != 1 ]; then
  echo "check-marks: $README carries the trademark line $allowed times; it must carry it exactly once, verbatim"
  bad=1
fi
if [ $bad = 1 ]; then
  echo "check-marks: findings"
  exit 1
fi
echo "check-marks: clean ($(grep -c . "$LIST") files listed, the trademark line once)"
