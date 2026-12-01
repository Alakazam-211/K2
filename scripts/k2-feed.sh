#!/usr/bin/env bash
# k2-feed.sh — K2's fixed update feed (0.46.20). bash 3.2-safe.
#
# K2's updaters read the release tag k2-feed, never releases/latest
# (brand/k2: [package] update_feed and [feeds] daemon name its latest.json
# and daemon-latest.json). K5 (0.47.0) is a new app released from the same
# repo and signed with K2's own update keys; a K2 install reaches it through
# Upgrade to K5, never as an update. So each K2 release copies its feed
# files onto k2-feed, and nothing else ever writes there.
#
#   bash scripts/k2-feed.sh publish <version> [--repo <owner/name>]
#   bash scripts/k2-feed.sh check <version> [--repo <owner/name>]
#   bash scripts/k2-feed.sh local <dir> <version>
#
# publish  Downloads latest.json, daemon-latest.json and the release's
#          SHA256SUMS-*.txt from v<version>, checks them (local), and
#          refuses to move the feed backwards: when the feed already names a
#          newer K2 version it says so and changes nothing. Creates the
#          k2-feed release when it isn't there (a prerelease, never
#          "Latest"), uploads the files with --clobber, then downloads them
#          back from k2-feed and compares them byte for byte.
# check    The feed's files are v<version>'s, byte for byte (exit 1 if not).
# local    The checks alone, on files in <dir> (release.sh's dry run and the
#          tests): both manifests name <version>, <version> is a K2 version
#          (below 0.47.0, K2_OTHER_PRODUCT_FROM), and this checkout's brand
#          is k2.
#
# A build of another brand (K2_BRAND_DIR, e.g. brand/k5) never writes the
# K2 feed: publish says so and exits 0 with nothing changed.
#
# Exit: 0 done (or nothing to do), 1 refused or failed, 2 usage.
# Tests: tests/packaging/k2-feed.sh (a gh stand-in first on PATH).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
# shellcheck source=scripts/lib/release-repo.sh
source "$HERE/lib/release-repo.sh"

# The first version that is not K2's (k2_client::update_gate).
K2_OTHER_PRODUCT_FROM="0.47.0"
# The files the feed carries (the SUMS files when the release has them).
FEED_FILES="latest.json daemon-latest.json"

die() { echo "k2-feed: $*" >&2; exit 1; }
usage() { sed -n '12,14p' "$0" | sed 's/^# //' >&2; exit 2; }

# The brand's id and app feed URL, from the brand file this checkout builds.
brand_value() {
    node "$ROOT/scripts/brand-values.mjs" shell | sed -n "s/^$1='\\(.*\\)'\$/\\1/p"
}

# feed_tag <app feed URL>: the tag in https://github.com/<o>/<n>/releases/download/<tag>/latest.json.
feed_tag() {
    printf '%s\n' "$1" | sed -n 's#^https://github\.com/[^/][^/]*/[^/][^/]*/releases/download/\([A-Za-z0-9._-][A-Za-z0-9._-]*\)/latest\.json$#\1#p'
}

# ver_ge <a> <b>: a (x.y.z) is b or above.
ver_ge() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        split(a, x, "."); split(b, y, ".")
        for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 0; if (x[i] + 0 < y[i] + 0) exit 1 }
        exit 0
    }'
}

# manifest_version <file>: the top-level "version" of a JSON file.
manifest_version() {
    python3 -I -c 'import json,sys; v=json.load(open(sys.argv[1])).get("version"); print(v if isinstance(v,str) else "")' "$1"
}

# check_local <dir> <version>: the checks publish runs before uploading.
check_local() {
    local dir="$1" v="$2" f got id
    case "$v" in
        [0-9]*.[0-9]*.[0-9]*) ;;
        *) die "not a version: '$v' (x.y.z)" ;;
    esac
    printf '%s\n' "$v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "not a version: '$v' (x.y.z)"
    if ver_ge "$v" "$K2_OTHER_PRODUCT_FROM"; then
        die "$v is not a K2 version ($K2_OTHER_PRODUCT_FROM and above is another product's, K5): the K2 feed carries K2 releases only"
    fi
    id="$(brand_value BRAND_ID)"
    [ "$id" = k2 ] || die "this checkout builds brand '$id', not k2: only a K2 release writes the K2 feed"
    for f in $FEED_FILES; do
        [ -f "$dir/$f" ] || die "$f is missing from v$v"
        got="$(manifest_version "$dir/$f")" || die "$f is not JSON"
        [ "$got" = "$v" ] || die "$f names version '$got', not $v"
    done
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
case "$cmd" in
    local)
        [ $# -eq 2 ] || usage
        id="$(brand_value BRAND_ID)"
        if [ "$id" != k2 ]; then
            echo "k2-feed: brand '$id' is not K2; the K2 feed is left alone"
            exit 0
        fi
        check_local "$1" "$2"
        echo "k2-feed: the files in $1 are K2 v$2's feed"
        exit 0 ;;
    publish|check) ;;
    *) usage ;;
esac
VERSION="${1:-}"
[ -n "$VERSION" ] || usage
shift
VERSION="${VERSION#v}"
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"
while [ $# -gt 0 ]; do
    case "$1" in
        --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
        *) usage ;;
    esac
done

ID="$(brand_value BRAND_ID)"
if [ "$ID" != k2 ]; then
    echo "k2-feed: brand '$ID' is not K2; the K2 feed is left alone"
    exit 0
fi
FEED_URL="$(brand_value BRAND_UPDATE_FEED)"
TAG="$(feed_tag "$FEED_URL")"
[ -n "$TAG" ] || die "brand/k2's update_feed is not a GitHub release file (…/releases/download/<tag>/latest.json): $FEED_URL"
case "$TAG" in
    v[0-9]*) die "the feed tag $TAG looks like a release tag; K2's feed is a tag of its own" ;;
esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-feed.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
REL="$WORK/release"
FEED="$WORK/feed"
mkdir -p "$REL" "$FEED"

# The release's files: the two manifests, and its SUMS files.
gh release download "v$VERSION" -R "$REPO" -p latest.json -p daemon-latest.json -p 'SHA256SUMS-*.txt' -D "$REL" --clobber \
    || die "couldn't download v$VERSION's feed files from $REPO"
FILES=""
for f in "$REL"/*; do
    [ -f "$f" ] && FILES="$FILES $(basename "$f")"
done

if [ "$cmd" = check ]; then
    gh release download "$TAG" -R "$REPO" -p latest.json -p daemon-latest.json -p 'SHA256SUMS-*.txt' -D "$FEED" --clobber \
        || die "couldn't download the $TAG feed from $REPO"
    bad=0
    for f in $FILES; do
        if [ -f "$FEED/$f" ] && cmp -s "$REL/$f" "$FEED/$f"; then
            echo "  ✓ $TAG/$f is v$VERSION's"
        else
            echo "  ✗ $TAG/$f is not v$VERSION's" >&2
            bad=1
        fi
    done
    exit "$bad"
fi

check_local "$REL" "$VERSION"

# Never backwards: a feed that names a newer K2 version stays as it is.
if gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
    if gh release download "$TAG" -R "$REPO" -p latest.json -D "$FEED" --clobber 2>/dev/null && [ -f "$FEED/latest.json" ]; then
        now="$(manifest_version "$FEED/latest.json" || true)"
        if [ -n "$now" ] && [ "$now" != "$VERSION" ] && ver_ge "$now" "$VERSION"; then
            echo "k2-feed: $TAG already names v$now, newer than v$VERSION; nothing changed"
            exit 0
        fi
        rm -f "$FEED/latest.json"
    fi
else
    echo "k2-feed: creating the $TAG release (a prerelease, never Latest)"
    gh release create "$TAG" -R "$REPO" --prerelease --latest=false --title "K2 update feed" \
        --notes "K2's update feed: the newest K2 release's latest.json, daemon-latest.json and SHA256SUMS (scripts/k2-feed.sh). K2 installs read these files; this is not a release to download." \
        || die "couldn't create the $TAG release on $REPO"
fi

up=()
for f in $FILES; do up+=("$REL/$f"); done
gh release upload "$TAG" -R "$REPO" --clobber "${up[@]}" || die "couldn't upload v$VERSION's feed files to $TAG"

# Read them back.
rm -rf "$FEED"; mkdir -p "$FEED"
gh release download "$TAG" -R "$REPO" -p latest.json -p daemon-latest.json -p 'SHA256SUMS-*.txt' -D "$FEED" --clobber \
    || die "couldn't read the $TAG feed back"
for f in $FILES; do
    cmp -s "$REL/$f" "$FEED/$f" || die "$TAG/$f is not what was uploaded"
done
echo "k2-feed: $TAG now carries v$VERSION ($(echo $FILES)); K2 installs read $FEED_URL"
