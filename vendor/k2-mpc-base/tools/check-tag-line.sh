#!/bin/sh
# The public cut's tag line: a release tag's history holds public cuts only, back to the line's
# root, each cut's one parent the cut before it. A host squashes a tag (git subtree pull
# --squash), and the squash's message lists the subject of every commit between the cut it
# last pulled and the new one: on this line that is the new cut alone, `release: public cut`.
#
#   tools/check-tag-line.sh [--root COMMIT] [--not COMMIT]... TAG
#
# TAG       the commit to check: a release tag, or HEAD at its cut (the cut's gate, part tag-line).
# --root    the line's root: the last tag made the earlier way (its cut parented on a copy of the
#           release tree), the first cut every later cut descends from. Default: the commit the
#           tag ROOT_TAG names (below), or TAG_LINE_ROOT from the environment; a checkout with
#           no tags (a compute job's) passes it, and the cut's gate always does. It never changes.
#           Refused (exit 2): a root whose subject is not `release: public cut` (its parents are
#           not read: the root was made the earlier way), and a root given here while a tag
#           ROOT_TAG in this checkout names another commit.
# --not     a commit that must not be in TAG's history: the pre-cut release commit the cut was
#           made from, and the release commit main takes (repeatable).
# Checks (each finding one `check-tag-line: ...` line naming the commit):
#   not-ancestor  for each --not COMMIT, `git merge-base --is-ancestor COMMIT TAG` is false;
#   line          the root is TAG or an ancestor of it, and from TAG back to the root every
#                 commit's subject is `release: public cut` and it has exactly one parent, the
#                 walk ending at the root; `git rev-list ROOT..TAG` holds exactly the commits
#                 walked. The walk stops at the first commit that breaks it.
# Exit 0 (`check-tag-line: clean (...)`), 1 with findings (`check-tag-line: BLOCKED (...)`),
# 2 on usage or a commit that can't be read. POSIX sh and git only.
set -u
LC_ALL=C; export LC_ALL
ROOT_TAG=v0.26.0
CUT_SUBJECT="release: public cut"

usage() { echo "usage: tools/check-tag-line.sh [--root COMMIT] [--not COMMIT]... TAG" >&2; exit 2; }
ROOT=${TAG_LINE_ROOT:-}; NOTS=; TAG=
while [ $# -gt 0 ]; do
  case $1 in
    --root) [ $# -ge 2 ] || usage; ROOT=$2; shift ;;
    --not) [ $# -ge 2 ] || usage; NOTS="$NOTS $2"; shift ;;
    -*) usage ;;
    *) [ -z "$TAG" ] || usage; TAG=$1 ;;
  esac
  shift
done
[ -n "$TAG" ] || usage
git rev-parse --git-dir > /dev/null 2>&1 || { echo "check-tag-line: not in a git checkout" >&2; exit 2; }

# commit X: X's full sha, or exit 2 naming what couldn't be read
commit() {
  c=$(git rev-parse -q --verify "$1^{commit}" 2>/dev/null) || { echo "check-tag-line: $2 $1 is not a commit here" >&2; exit 2; }
  printf '%s\n' "$c"
}
T=$(commit "$TAG" "the tag") || exit 2
if [ -z "$ROOT" ]; then
  ROOT=$(git rev-parse -q --verify "refs/tags/$ROOT_TAG^{commit}" 2>/dev/null) \
    || { echo "check-tag-line: no root: the tag $ROOT_TAG isn't here (a checkout without tags): pass --root or set TAG_LINE_ROOT" >&2; exit 2; }
else
  ROOT=$(commit "$ROOT" "the root") || exit 2
  # a root given while the tag names another commit: one of them is wrong, so neither is used
  if TR=$(git rev-parse -q --verify "refs/tags/$ROOT_TAG^{commit}" 2>/dev/null) && [ "$TR" != "$ROOT" ]; then
    echo "check-tag-line: the root given ($ROOT) is not the commit the tag $ROOT_TAG names here ($TR): check both" >&2; exit 2
  fi
fi
# the root is a public cut by its subject (its parents are not read: it was made the earlier way)
RS=$(git log -1 --format=%s "$ROOT")
if [ "$RS" != "$CUT_SUBJECT" ]; then
  echo "check-tag-line: the root $ROOT is not a public cut (its subject is \"$RS\", not \`$CUT_SUBJECT\`)" >&2; exit 2
fi
N=0
bad() { echo "check-tag-line: $*"; N=$((N + 1)); }
short() { git rev-parse --short=12 "$1"; }

# not-ancestor
for x in $NOTS; do
  xs=$(commit "$x" "--not") || exit 2
  if git merge-base --is-ancestor "$xs" "$T"; then
    bad "not-ancestor: $(short "$xs") ($(git log -1 --format=%s "$xs")) is in the history of $(short "$T"): a public cut's only parent is the previous public cut, never a release commit"
  fi
done

# line
WALKED=0
if [ "$T" != "$ROOT" ] && ! git merge-base --is-ancestor "$ROOT" "$T"; then
  bad "line: the root $(short "$ROOT") is not in the history of $(short "$T")"
else
  c=$T
  while [ "$c" != "$ROOT" ]; do
    set -- $(git rev-list --parents -n 1 "$c")
    shift
    s=$(git log -1 --format=%s "$c")
    if [ "$s" != "$CUT_SUBJECT" ]; then
      bad "line: $(short "$c") ($s) is not a public cut: every commit after the root $(short "$ROOT") must be \`$CUT_SUBJECT\`"
      break
    fi
    if [ $# -ne 1 ]; then
      bad "line: $(short "$c") has $# parents: a public cut has exactly one, the previous public cut"
      break
    fi
    WALKED=$((WALKED + 1))
    c=$1
  done
  if [ "$N" -eq 0 ]; then
    n=$(git rev-list --count "$ROOT..$T")
    [ "$n" -eq "$WALKED" ] || bad "line: $n commits from the root to $(short "$T"), $WALKED of them on the walk"
  fi
fi

if [ "$N" -eq 0 ]; then
  echo "check-tag-line: clean ($(short "$T"): $WALKED public cut(s) after the root $(short "$ROOT"), each parented on the one before it)"
  exit 0
fi
echo "check-tag-line: BLOCKED ($N finding(s) at $(short "$T"))"
exit 1
