#!/usr/bin/env bash
# Tests for scripts/brand/k2dev-report.py on a stand-in corpus, with the
# repo's rules file (scripts/brand/k2dev-classes.tsv): one contacted and
# visible k2.dev string, one identifier-only (hidden: it is in the
# --schema form), one unclassified, and one a keep row lets through. It
# checks the counts, the classes, the keep listing, that K2DEV_RULE=report
# passes and that K2DEV_RULE=block fails on it.
# Text files only: no CLI, no daemon, no cargo.
# Run: bash tests/garden/k2dev-report.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
R="$HERE/scripts/brand/k2dev-report.py"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
unset K2DEV_RULE
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }

C="$T/corpus"
mkdir -p "$C"
printf '%s\n' 'Sign in first: https://connect.k2.dev/login.' 'Then open your k2.dev account.' > "$C/connect+login.out"
printf '%s\n' '{"builder": "https://k2.dev/compute/builder/v1/owner/<fp>"}' > "$C/--schema.out"
printf '%s\n' 'nothing here' 'Try newthing.k2.dev too' > "$C/study+new.out"
: > "$C/study+new.err"
# A keep file with a k2.dev keep row (2), a row that has nothing to do with
# k2.dev (3), and a debt row whose line names k2.dev (4).
K="$T/keep.txt"
printf '# a test keep file\nkeep\t(?<![A-Za-z0-9_])k2\\.dev(?![A-Za-z0-9_-])\tour zone\nkeep\t\\.k2so\tthe old home\ndebt\tb\tThen open your k2.dev account.\n' > "$K"

want='k2.dev report: 4 strings in 3 forms; contacted 1 (visible 1), identifier-only 2 (visible 1); unclassified 1'
run() { rc=0; out="$(python3 "$R" --keep "$K" "$@" 2> "$T/err")" || rc=$?; err="$(cat "$T/err")"; }

# report (the default): passes, prints the summary first, writes the file.
run --out "$C/k2dev-report.txt" "$C"
[ "$rc" = 0 ] || die "report: rc $rc: $err"; ok
[ "$(printf '%s\n' "$out" | sed -n 1p)" = "$want" ] || die "the summary: $(printf '%s\n' "$out" | sed -n 1p)"; ok
[ "$(sed -n 1p "$C/k2dev-report.txt")" = "$want" ] || die "the file's first line: $(sed -n 1p "$C/k2dev-report.txt")"; ok

# Every string with its form, line and classes.
row() { local IFS=$'\t'; grep -qxF -- "$*" "$C/k2dev-report.txt" || die "no row: $*: $(cat "$C/k2dev-report.txt")"; ok; }
rule_of() { awk -F'\t' -v s="$1" '$1 == "string" && $5 ~ s { print NR; exit }' "$HERE/scripts/brand/k2dev-classes.tsv"; }
connect="$(rule_of 'sign-in edge')"; prov="$(rule_of 'provenance id')"; prose="$(rule_of 'zone named in prose')"
[ -n "$connect" ] && [ -n "$prov" ] && [ -n "$prose" ] || die "the rules file lacks a row this test reads ($connect, $prov, $prose)"; ok
row connect+login.out 1 https://connect.k2.dev/login contacted visible "$connect" 2
row connect+login.out 2 k2.dev identifier visible "$prose" 2,4
row --schema.out 1 'https://k2.dev/compute/builder/v1/owner/<fp>' identifier hidden "$prov" 2
row study+new.out 2 newthing.k2.dev UNCLASSIFIED UNCLASSIFIED - 2
grep -qxF "$(printf 'UNCLASSIFIED\tnewthing.k2.dev\t1\tstudy+new.out:2')" "$C/k2dev-report.txt" || die "the unclassified list: $out"; ok

# The keep file's k2.dev rows, listed with their row numbers; row 3 is not one.
printf '%s\n' "$out" | grep -qF "== The keep file's k2.dev rows" || die "no keep heading: $out"; ok
printf '%s\n' "$out" | grep -q "^row 2	keep	4 places	" || die "keep row 2: $out"; ok
printf '%s\n' "$out" | grep -q "^row 4	debt	1 places	Then open your k2.dev account.	debt for judge b$" || die "debt row 4: $out"; ok
printf '%s\n' "$out" | grep -q "^row 3	" && die "row 3 names no k2.dev and covers none: $out"; ok

# The forms ranked by contacted plus visible places.
printf '%s\n' "$out" | grep -A1 '^== Forms by contacted' | grep -qx "$(printf 'connect+login.out\t1\t2\t1\t2')" || die "the top form: $out"; ok

# A second run skips its own report file in the corpus: the same counts.
run --out "$C/k2dev-report.txt" "$C"
[ "$rc" = 0 ] && [ "$(printf '%s\n' "$out" | sed -n 1p)" = "$want" ] || die "a second run read its own report: $out"; ok

# block: fails on the contacted, the visible and the unclassified string.
K2DEV_RULE=block run "$C"
[ "$rc" = 1 ] || die "block passed: $out $err"; ok
case "$err" in *"BLOCKED: 3 k2.dev strings a non-ours build may not print (contacted 1, unclassified 1, visible 1)"*) ok ;; *) die "block: $err" ;; esac
[ "$(printf '%s\n' "$out" | sed -n 1p)" = "$want" ] || die "block's summary: $out"; ok
run --mode block "$C"
[ "$rc" = 1 ] || die "--mode block passed"; ok
K2DEV_RULE=report run "$C"
[ "$rc" = 0 ] || die "K2DEV_RULE=report: rc $rc: $err"; ok
# block passes when every string is an identifier only a program reads.
mkdir -p "$T/hidden"
cp "$C/--schema.out" "$T/hidden/"
K2DEV_RULE=block run "$T/hidden"
[ "$rc" = 0 ] || die "block on a hidden id: rc $rc: $err"; ok
case "$out" in *"block: no contacted, visible or unclassified k2.dev string"*) ok ;; *) die "block on a hidden id: $out" ;; esac

# Refused: another mode, a bad rules row, a missing corpus.
K2DEV_RULE=warn run "$C"
[ "$rc" = 1 ] && case "$err" in *"the mode is report or block"*) true ;; *) false ;; esac || die "K2DEV_RULE=warn: $err"; ok
printf 'string\tk2\\.dev\tcontacted\tshown\tbad class\n' > "$T/bad.tsv"
run --rules "$T/bad.tsv" "$C"
[ "$rc" = 1 ] && case "$err" in *"not a string or form row"*) true ;; *) false ;; esac || die "a bad rules row: $err"; ok
run "$T/nope"
[ "$rc" = 1 ] && case "$err" in *"usage:"*) true ;; *) false ;; esac || die "a missing corpus: $err"; ok

# The repo's keep file reads, and its k2.dev zone row is listed by number.
printf 'see k2.dev\n' > "$T/hidden/zone.out"
rc=0; out="$(python3 "$R" "$T/hidden")" || rc=$?
[ "$rc" = 0 ] || die "the repo's keep file: rc $rc"; ok
n="$(grep -nF 'k2\.dev' "$HERE/scripts/brand/output-keep.txt" | sed -n 1p | cut -d: -f1)"
[ -n "$n" ] && printf '%s\n' "$out" | grep -q "^row $n	keep	" || die "the repo's k2.dev keep row ($n) is not listed: $out"; ok

echo "k2.dev report tests: $pass passed"
