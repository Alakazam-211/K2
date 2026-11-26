#!/bin/sh
# A release's public cut of this pack, on its release branch: remove what the tag leaves out
# (fuzz/, the fuzz crate, and scripts/oracle/, a test checker: tooling no host builds or runs)
# and write PUBLIC-CUT, the marker scripts/check.sh reads: the one tree the fuzz crate may be
# missing from. It stages the change and commits nothing; commit it as
# `release: cut without fuzz/ and scripts/oracle/`. Never on main.
#
#   scripts/release-cut.sh     exit 0: staged; 2: refused (main, already a cut, nothing to cut)
set -eu
cd "$(dirname "$0")/.."
BRANCH=$(git symbolic-ref -q --short HEAD || true)
case $BRANCH in
  main|master) echo "release-cut: refusing to cut on $BRANCH: the cut lives on a release branch only" >&2; exit 2 ;;
esac
[ ! -f PUBLIC-CUT ] || { echo "release-cut: PUBLIC-CUT is here already: the tree is a cut" >&2; exit 2; }
[ -f fuzz/Cargo.toml ] || { echo "release-cut: no fuzz/Cargo.toml: nothing to leave out" >&2; exit 2; }
[ -d scripts/oracle ] || { echo "release-cut: no scripts/oracle/: nothing to leave out" >&2; exit 2; }
git rm -r -q fuzz scripts/oracle
printf '%s\n' "This tree is a release's public cut: it leaves out fuzz/ (the fuzz crate) and" \
  "scripts/oracle/ (a test checker), which the main branch carries. scripts/check.sh reads this" \
  "file: the fuzz crate may be missing only where it is." > PUBLIC-CUT
git add PUBLIC-CUT
echo "release-cut: staged (fuzz/ and scripts/oracle/ removed, PUBLIC-CUT added); commit it as: release: cut without fuzz/ and scripts/oracle/"
