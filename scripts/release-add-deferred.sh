RXT="$(mktemp "${TMPDIR:-/tmp}/rx-at-tag.XXXXXX")" || die "mktemp failed"
trap 'rm -f "$RXT"' EXIT
printf '%s\n' "$attag" > "$RXT"
s2="$(python3 -I "$ROOT/scripts/release-exceptions.py" leg "$V" "$LEG" --file "$RXT")" || die "the file at $TAG can't be read"
#!/usr/bin/env bash
# release-add-deferred.sh — add a deferred leg (scripts/release-exceptions.tsv)
# to a published release, FROM THE SAME TAG.
#
#   bash scripts/release-add-deferred.sh <version> <intel-mac|linux>
#
# STATUS: the checks before anything is built are here; the build, sign,
# upload and feed-merge steps are NOT built yet (planned; see the 0.47.3
# deferred-legs plan). After its checks this script stops with exit 3 and
# changes nothing. What it checks now:
#   - the leg is "deferred" for <version> in this checkout's committed
#     scripts/release-exceptions.tsv AND in the file at tag v<version>;
#   - the local tag v<version> and the tag on GitHub name the same commit,
#     and that commit is the release commit ("chore(release): v<version>");
#   - the checkout is clean (nothing uncommitted rides along).
# Planned order: a reviewed commit on main marks the row "adding" (the only
# state in which release-legs.yml lets a manual Linux workflow run for the
# tag, from the tag itself), then build, sign, upload, merge, then a commit
# marks it "done".
# Exit: 1 refused, 2 usage, 3 checks passed but the add-later steps are not
# built yet (nothing was built, signed, uploaded or changed).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=lib/release-repo.sh
source "$ROOT/scripts/lib/release-repo.sh"
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"
die() { echo "release-add-deferred: $*" >&2; exit 1; }
[ $# -eq 2 ] || { sed -n '5p' "$0" | sed 's/^# //' >&2; exit 2; }
V="${1#v}" LEG="$2" TAG="v${1#v}"
case "$LEG" in intel-mac|linux) ;; *) echo "release-add-deferred: the leg is intel-mac or linux (got '$LEG')" >&2; exit 2 ;; esac
[[ "$V" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] || { echo "release-add-deferred: $1 is not x.y.z (or x.y.z-rc.N)" >&2; exit 2; }

python3 -I "$ROOT/scripts/release-exceptions.py" committed >/dev/null || die "scripts/release-exceptions.tsv is not as committed (above)"
state="$(python3 -I "$ROOT/scripts/release-exceptions.py" leg "$V" "$LEG")" || die "scripts/release-exceptions.tsv can't be read (above)"
[ "$state" = deferred ] || die "$V's $LEG leg is '$state' in scripts/release-exceptions.tsv, not deferred: nothing to add"
git -C "$ROOT" diff --quiet HEAD -- && git -C "$ROOT" diff --cached --quiet \
    || die "the checkout has uncommitted changes: add a leg from a clean checkout"
tagc="$(git -C "$ROOT" rev-parse -q --verify "refs/tags/$TAG^{commit}")" || die "no local tag $TAG (git fetch --tags)"
remote="$(git -C "$ROOT" ls-remote origin "refs/tags/$TAG^{}" "refs/tags/$TAG" | awk '{print $1}' | head -n 1)"
[ -n "$remote" ] || die "origin has no tag $TAG"
rc="$(git -C "$ROOT" rev-parse -q --verify "$remote^{commit}" 2>/dev/null || true)"
[ "$rc" = "$tagc" ] || die "the local $TAG ($tagc) is not origin's ($remote): the leg is built from the published tag only"
[ "$(git -C "$ROOT" log -1 --format=%s "$tagc")" = "chore(release): $TAG" ] \
    || die "$TAG's commit $tagc is not the release commit (chore(release): $TAG)"
attag="$(git -C "$ROOT" show "$tagc:scripts/release-exceptions.tsv" 2>/dev/null)" || die "$TAG has no scripts/release-exceptions.tsv: it deferred nothing"
RXT="$(mktemp "${TMPDIR:-/tmp}/rx-at-tag.XXXXXX")" || die "mktemp failed"
trap 'rm -f "$RXT"' EXIT
printf '%s\n' "$attag" > "$RXT"
s2="$(python3 -I "$ROOT/scripts/release-exceptions.py" leg "$V" "$LEG" --file "$RXT")" || die "the file at $TAG can't be read"
[ "$s2" = deferred ] || die "at $TAG the $LEG leg is '$s2', not deferred: $TAG shipped it (or never deferred it)"
echo "release-add-deferred: $TAG ($tagc, $REPO): the $LEG leg is deferred, the tag is the release commit, the checkout is clean."
echo "release-add-deferred: the add-later steps (build from $TAG, sign, notarize, upload, merge into the manifests and feeds," >&2
echo "  extend the signer's ledger, mark the leg done) are NOT built yet: nothing was changed." >&2
exit 3
