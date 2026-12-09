#!/bin/sh
# The self-test of scripts/check-marks.sh: the format crate's package files copied to a fresh
# folder, read clean as they are; then each planted change, alone on its own fresh copy, must be
# refused; then neither script may hold a mark itself. The marks are put together from pieces
# here too, so this file holds none. POSIX sh only. Exit 0 when the clean copy passes, every plant
# is refused and both scripts are free of marks.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
CRATE=crates/dwg-format
cad=cad
COMPANY="Aut""odesk"
PROGRAM="Auto""CAD"
SHORT="a""$cad"
# the trademark line, as the README carries it (its opening words name no mark)
LINE=$(grep '^DWG is a trademark of' "$REPO/$CRATE/README.md")
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
fresh() {
  rm -rf "$TMP/r"; mkdir -p "$TMP/r/$CRATE" "$TMP/r/scripts"
  cp "$HERE/check-marks.sh" "$TMP/r/scripts/"
  (cd "$REPO/$CRATE" && cp Cargo.toml README.md CHANGELOG.md SECURITY.md PROVENANCE.md LICENSE-MIT LICENSE-APACHE "$TMP/r/$CRATE/" && cp -R src "$TMP/r/$CRATE/")
}
run() { sh "$TMP/r/scripts/check-marks.sh" "$TMP/r" > "$TMP/out" 2>&1; }
fail=0
fresh
if run; then echo "check-marks self-test: the package files as they are: clean"; else
  echo "check-marks self-test: the package files as they are: NOT clean"; cat "$TMP/out"; fail=1; fi
plant() { # NAME FILE: FILE (under the crate) holds the planted change; it must be refused, by name
  if run; then echo "plant $1: NOT refused"; fail=1
  elif grep -q "$2" "$TMP/out"; then echo "plant $1: refused ($2)"
  else echo "plant $1: refused, but not naming $2"; cat "$TMP/out"; fail=1; fi
}
R=$TMP/r/$CRATE/README.md
fresh; printf '%s\n' "- Reads drawings of $PROGRAM 2018." >> "$TMP/r/$CRATE/CHANGELOG.md"; plant SecondMentionInChangelog CHANGELOG.md
fresh; printf '%s\n' "$LINE" >> "$TMP/r/$CRATE/CHANGELOG.md"; plant TrademarkLineOutsideReadme CHANGELOG.md
fresh; sed '/^DWG is a trademark of/s/\.$/. Compatible./' "$R" > "$TMP/x" && mv "$TMP/x" "$R"; plant TrademarkLineChanged README.md
fresh; printf '%s\n' "$LINE" >> "$R"; plant TrademarkLineTwice README.md
fresh; grep -v '^DWG is a trademark of' "$R" > "$TMP/x" && mv "$TMP/x" "$R"; plant TrademarkLineMissing README.md
fresh; printf '%s\n' "// as $SHORT writes it" >> "$TMP/r/$CRATE/src/lib.rs"; plant ShortNameInSource src/lib.rs
fresh; sed "s/^description = \"Reads DWG files/description = \"Reads $COMPANY DWG files/" "$TMP/r/$CRATE/Cargo.toml" > "$TMP/x" && mv "$TMP/x" "$TMP/r/$CRATE/Cargo.toml"; plant CompanyInDescription Cargo.toml
# --package: a package unpacked and its list (as `cargo package --list` writes it, stdout only)
pkg() {
  rm -rf "$TMP/p"; mkdir -p "$TMP/p"
  (cd "$REPO/$CRATE" && cp Cargo.toml README.md CHANGELOG.md SECURITY.md PROVENANCE.md LICENSE-MIT LICENSE-APACHE "$TMP/p/" && cp -R src "$TMP/p/")
  (cd "$TMP/p" && find . -type f | sed 's|^\./||' | sort) > "$TMP/list"
}
prun() { sh "$HERE/check-marks.sh" --package "$TMP/p" "$TMP/list" > "$TMP/out" 2>&1; }
pplant() { # NAME TEXT: the planted list must be refused, its finding naming TEXT
  if prun; then echo "plant $1: NOT refused"; fail=1
  elif grep -qF "$2" "$TMP/out"; then echo "plant $1: refused ($2)"
  else echo "plant $1: refused, but not naming $2"; cat "$TMP/out"; fail=1; fi
}
pkg
if prun; then echo "check-marks self-test: a package and its list: clean"; else
  echo "check-marks self-test: a package and its list: NOT clean"; cat "$TMP/out"; fail=1; fi
# the old capture: cargo's stderr (its warning) in the list, so lines that are no file name
pkg; { printf '%s\n' "warning: manifest has no documentation, homepage or repository" "  |" "  = note: see the manifest's package metadata"; cat "$TMP/list"; } > "$TMP/x" && mv "$TMP/x" "$TMP/list"; pplant OldCaptureWithStderr "listed, but not a file here: warning:"
pkg; printf '%s\n' "src/not_packaged.rs" >> "$TMP/list"; pplant ListedEntryMissing "listed, but not a file here: src/not_packaged.rs"
# neither script holds a mark (case-insensitive; the short name as a whole word)
lc=$(printf '%s' "$COMPANY" | tr 'A-Z' 'a-z'); lp=$(printf '%s' "$PROGRAM" | tr 'A-Z' 'a-z')
held=$(cat "$HERE/check-marks.sh" "$HERE/test-check-marks.sh" | tr 'A-Z' 'a-z' | grep -cE "$lc|$lp|(^|[^a-z0-9_])$SHORT([^a-z0-9_]|\$)" || true)
if [ "$held" = 0 ]; then echo "check-marks self-test: the two scripts hold no mark (0 lines)"; else
  echo "check-marks self-test: the two scripts hold a mark on $held lines"; fail=1; fi
[ $fail = 0 ] && echo "check-marks self-test: ok (the clean copy and a clean package pass, 9 plants refused alone, the scripts hold no mark)" || echo "check-marks self-test: FAIL"
exit $fail
