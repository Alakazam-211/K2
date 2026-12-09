#!/bin/sh
# check-tag-line.sh's self-test: the honest line is clean, and each plant alone turns it red with
# exactly its finding(s): a cut parented on a twin (a commit with the release tree on the previous
# cut), a commit that is not a cut inside the line, a merge inside the line, a cut parented on
# the release commit, a release commit in the tag's history from before the root, a root that
# is not a public cut, and a local tag v0.26.0 naming another commit than the root given. Each case
# is a small git repo of empty-tree commits in a temporary folder, which is left in place (its
# path printed). POSIX sh and git only; no cargo.
set -eu
LC_ALL=C; export LC_ALL
HERE=$(cd "$(dirname "$0")" && pwd)
CHECK=$HERE/check-tag-line.sh
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE TAG_LINE_ROOT 2>/dev/null || true
TMP=$(mktemp -d "${TMPDIR:-/tmp}/test-check-tag-line.XXXXXX")
echo "test-check-tag-line: plant repo in $TMP (left in place)"
R=$TMP/repo
git init -q "$R"
g() { git -C "$R" -c user.name=plant -c user.email=plant@example.invalid -c commit.gpgsign=false "$@"; }
EMPTY=$(g hash-object -t tree -w /dev/null)
# mk SUBJECT [PARENT]...: a commit of the empty tree with those parents; prints its sha
mk() { s=$1; shift; a=; for p in "$@"; do a="$a -p $p"; done; g commit-tree "$EMPTY" $a -m "$s"; }
short() { g rev-parse --short=12 "$1"; }
CUT="release: public cut"

# the history before the root: main, and the old shape's last tag (a cut on a twin)
M0=$(mk "main: an earlier commit")
W0=$(mk "v0 (twin): the release tree on the cut before it" "$M0")
ROOT=$(mk "$CUT" "$W0")
# main after the root: its release commit, never in a tag's history
REL=$(mk "main: the release commit" "$M0")
# the honest line: two cuts, each on the one before it
CUT1=$(mk "$CUT" "$ROOT")
CUT2=$(mk "$CUT" "$CUT1")
# the plants
TWIN=$(mk "v2 (twin): the release tree on the previous cut" "$CUT1")
ON_TWIN=$(mk "$CUT" "$TWIN")
OTHER=$(mk "main: a commit that is not a cut" "$CUT1")
AFTER_OTHER=$(mk "$CUT" "$OTHER")
MERGE=$(mk "$CUT" "$CUT1" "$REL")
AFTER_MERGE=$(mk "$CUT" "$MERGE")
ON_REL=$(mk "$CUT" "$REL")

fails=0; n=0
ok() { echo "ok   $1"; }
no() { echo "FAIL $1: $2"; sed 's/^/     /' "$3"; fails=$((fails + 1)); }
# case LABEL EXIT FINDINGS ARG...: the check with ARGs exits EXIT, and its findings (every
# `check-tag-line: ` line but the clean and BLOCKED ones) are exactly the lines of FINDINGS; with
# EXIT 2, FINDINGS (when not empty) is a text the output must hold
case_() {
  lbl=$1; want=$2; exp=$3; shift 3; n=$((n + 1))
  out=$TMP/out.$n
  rc=0; (cd "$R" && sh "$CHECK" "$@") > "$out" 2>&1 || rc=$?
  if [ "$rc" -ne "$want" ]; then no "$lbl" "exit $rc, want $want" "$out"; return; fi
  if [ "$want" -eq 2 ]; then
    if [ -n "$exp" ] && ! grep -qF -- "$exp" "$out"; then no "$lbl" "no \"$exp\" in the output" "$out"; return; fi
    ok "$lbl: exit 2 ($(head -1 "$out"))"; return
  fi
  grep '^check-tag-line: ' "$out" | grep -v '^check-tag-line: \(clean\|BLOCKED\) (' > "$out.f" || true
  if [ -z "$exp" ]; then : > "$out.e"; else printf '%s\n' "$exp" > "$out.e"; fi
  if ! cmp -s "$out.e" "$out.f"; then no "$lbl" "findings differ from the expected" "$out"; return; fi
  ok "$lbl: exit $rc$( [ -s "$out.e" ] && printf ', %s finding(s): %s' "$(wc -l < "$out.e" | tr -d ' ')" "$(head -1 "$out.e")")"
}
LINE_NOT_CUT="is not a public cut: every commit after the root $(short "$ROOT") must be \`$CUT\`"
NOT_ANC="a public cut's only parent is the previous public cut, never a release commit"

# the honest line, green: at the tag, the cut before it, and the root itself
case_ "honest line, two cuts after the root" 0 "" --root "$ROOT" --not "$REL" "$CUT2"
grep -qxF "check-tag-line: clean ($(short "$CUT2"): 2 public cut(s) after the root $(short "$ROOT"), each parented on the one before it)" "$TMP/out.$n" \
  || no "honest line's clean line" "not the expected clean line" "$TMP/out.$n"
case_ "honest line, one cut after the root" 0 "" --root "$ROOT" --not "$REL" "$CUT1"
case_ "the root itself" 0 "" --root "$ROOT" "$ROOT"
# the root from the environment (a checkout with no tags)
n=$((n + 1)); out=$TMP/out.$n
rc=0; (cd "$R" && TAG_LINE_ROOT=$ROOT sh "$CHECK" "$CUT2") > "$out" 2>&1 || rc=$?
if [ "$rc" -eq 0 ] && grep -q '^check-tag-line: clean (' "$out"; then ok "TAG_LINE_ROOT names the root: clean"; else no "TAG_LINE_ROOT" "exit $rc" "$out"; fi

# plant: the cut parented on a twin (the earlier releases' shape), with and without naming it
case_ "plant: a cut on a twin" 1 "check-tag-line: line: $(short "$TWIN") (v2 (twin): the release tree on the previous cut) $LINE_NOT_CUT" \
  --root "$ROOT" --not "$REL" "$ON_TWIN"
case_ "plant: a cut on a twin, the twin named" 1 "check-tag-line: not-ancestor: $(short "$TWIN") (v2 (twin): the release tree on the previous cut) is in the history of $(short "$ON_TWIN"): $NOT_ANC
check-tag-line: line: $(short "$TWIN") (v2 (twin): the release tree on the previous cut) $LINE_NOT_CUT" \
  --root "$ROOT" --not "$TWIN" "$ON_TWIN"
# plant: a commit that is not a cut inside the line
case_ "plant: a non-cut commit in the line" 1 "check-tag-line: line: $(short "$OTHER") (main: a commit that is not a cut) $LINE_NOT_CUT" \
  --root "$ROOT" --not "$REL" "$AFTER_OTHER"
# plant: a merge inside the line (a cut subject, two parents); main's release commit comes in with it
case_ "plant: a merge in the line" 1 "check-tag-line: line: $(short "$MERGE") has 2 parents: a public cut has exactly one, the previous public cut" \
  --root "$ROOT" "$AFTER_MERGE"
case_ "plant: a merge in the line, the release commit named" 1 "check-tag-line: not-ancestor: $(short "$REL") (main: the release commit) is in the history of $(short "$AFTER_MERGE"): $NOT_ANC
check-tag-line: line: $(short "$MERGE") has 2 parents: a public cut has exactly one, the previous public cut" \
  --root "$ROOT" --not "$REL" "$AFTER_MERGE"
# plant: a cut on the release commit (the root not in its history at all)
case_ "plant: a cut on the release commit" 1 "check-tag-line: line: the root $(short "$ROOT") is not in the history of $(short "$ON_REL")" \
  --root "$ROOT" "$ON_REL"
# plant: the not-ancestor rule alone: a release commit from before the root, the line itself honest
case_ "plant: an older release commit in the history (not-ancestor alone)" 1 "check-tag-line: not-ancestor: $(short "$M0") (main: an earlier commit) is in the history of $(short "$CUT2"): $NOT_ANC" \
  --root "$ROOT" --not "$M0" "$CUT2"
# usage: no root (no tag here, none given), and a --not that is not a commit
case_ "no root: usage" 2 "" "$CUT2"
case_ "a --not that is not a commit: usage" 2 "" --root "$ROOT" --not 0000000000000000000000000000000000000001 "$CUT2"

# the root refused (exit 2): its subject not a public cut's (no tag here: that alone)
case_ "plant: a root that is not a public cut" 2 "check-tag-line: the root $M0 is not a public cut (its subject is \"main: an earlier commit\", not \`$CUT\`)" \
  --root "$M0" "$CUT2"
# a local tag ROOT_TAG: naming the root given, the root stands (and is the default); moved to another
# commit while TAG_LINE_ROOT names the real root, refused, that alone
g tag v0.26.0 "$ROOT"
case_ "the tag names the root given: clean" 0 "" --root "$ROOT" --not "$REL" "$CUT2"
case_ "the tag alone names the root: clean" 0 "" --not "$REL" "$CUT2"
g tag -f v0.26.0 "$CUT1" > /dev/null
n=$((n + 1)); out=$TMP/out.$n
rc=0; (cd "$R" && TAG_LINE_ROOT=$ROOT sh "$CHECK" --not "$REL" "$CUT2") > "$out" 2>&1 || rc=$?
want="check-tag-line: the root given ($ROOT) is not the commit the tag v0.26.0 names here ($CUT1): check both"
if [ "$rc" -eq 2 ] && grep -qxF "$want" "$out" && [ "$(wc -l < "$out" | tr -d ' ')" -eq 1 ]; then ok "plant: the tag moved, TAG_LINE_ROOT the real root: exit 2 ($want)"
else no "plant: the tag moved" "exit $rc, or not exactly the refusal" "$out"; fi
g tag -d v0.26.0 > /dev/null

echo "test-check-tag-line: $n cases, $fails failed"
[ "$fails" -eq 0 ]
