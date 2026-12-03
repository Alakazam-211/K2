#!/usr/bin/env bash
# k2-feed.sh — K2's fixed update feed (0.46.20). bash 3.2-safe.
#
# K2's updaters read the release tag k2-feed, never releases/latest
# (brand/k2: [package] update_feed and [feeds] daemon name its latest.json
# and daemon-latest.json). K5 (0.47.0) is a new app released from the same
# repo and signed with K2's own update keys; a K2 install reaches it through
# Upgrade to K5, never as an update. So each K2 release copies its feed
# files onto k2-feed, and nothing else ever writes there. The scripts people
# run are there too: …/releases/download/k2-feed/install-daemon.sh and
# …/releases/download/k2-feed/provision-k2-server.sh.
#
#   bash scripts/k2-feed.sh publish <version> [--repo <owner/name>] [--installer <file>] [--provision <file>]
#   bash scripts/k2-feed.sh check <version> [--repo <owner/name>]
#   bash scripts/k2-feed.sh latest [--repo <owner/name>]
#   bash scripts/k2-feed.sh local <dir> <version>
#   bash scripts/k2-feed.sh preflight <version>
#   bash scripts/k2-feed.sh brand
#   bash scripts/k2-feed.sh watch [--repo <owner/name>]
#
# publish    Downloads latest.json, daemon-latest.json and the release's
#            SHA256SUMS-*.txt from v<version>, takes the installer and the
#            provisioning script (each <file> given, else scripts/<name> at
#            tag v<version>),
#            checks them (local), and refuses to move the feed backwards:
#            when the feed already names a newer K2 version it says so and
#            changes nothing. Creates the k2-feed release when it isn't there
#            (a prerelease, never "Latest"), uploads the files with
#            --clobber, then downloads them back from k2-feed and compares
#            them byte for byte.
#            A feed that already carries the K5 note (scripts/k2-successor.sh)
#            for this same version keeps it: the note goes onto the new
#            copies (its signature names the manifests' version, unchanged).
# check      The feed's files are v<version>'s, byte for byte (exit 1 if
#            not); the two manifests may also carry the K5 note and nothing
#            else (k2-successor.sh status checks its signature).
# latest     The repo's releases/latest (what installs before 0.46.20 read)
#            is a K2 release, below 0.47.0, and the same version the K2 feed
#            names (exit 1 if not). Any brand's release runs it: a K5
#            release must leave releases/latest on the last K2.
# local      The checks alone, on files in <dir> (release.sh's dry run and
#            the tests): both manifests name <version>, <version> is a K2
#            version (below 0.47.0, K2_OTHER_PRODUCT_FROM), this checkout's
#            brand is k2, and an install-daemon.sh or provision-k2-server.sh
#            there reads the K2 feed.
# preflight  release.sh's Step 0: a brand-k2 release of 0.47.0 or above is
#            refused (K5 is built from brand/k5).
# brand      Prints this checkout's brand id (K2_BRAND_DIR, else k2).
# watch      The daily guard (0.47.0 H10; the Steward's item 3, a second
#            watch beside K2 Web's relwatch): releases/latest is the last
#            K2 release (brand/k2-bridge-version.txt), published (not a
#            draft or prerelease); the k2-feed release is a prerelease;
#            both feed manifests name that version; a K5 note on the feed,
#            if any, verifies (scripts/k2-successor.sh status). Exit 0 all
#            good, 1 a check failed (FAIL lines), 3 a check couldn't run
#            (GitHub API or network; CHECK-ERROR lines). Any brand runs it.
#            scripts/release-guard-watch.sh runs it from a K2 heartbeat
#            and raises the card.
#
# A build of another brand (K2_BRAND_DIR, e.g. brand/k5) never writes the
# K2 feed: publish and local say so and exit 0 with nothing changed.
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
# The manifests the feed carries (the SUMS files too, when the release has them).
FEED_FILES="latest.json daemon-latest.json"
INSTALLER="install-daemon.sh"
PROVISION="provision-k2-server.sh"
# How often, and how far apart, `latest` asks again (GitHub's Latest can lag
# a just-made release by a few seconds).
LATEST_TRIES="${K2_FEED_LATEST_TRIES:-6}"
LATEST_WAIT="${K2_FEED_LATEST_WAIT:-10}"

die() { echo "k2-feed: $*" >&2; exit 1; }
usage() { sed -n '12,18p' "$0" | sed 's/^# //' >&2; exit 2; }

# brand_value <NAME> [brand dir]: one value from the brand file this
# checkout builds (or the brand dir given).
brand_value() {
    if [ -n "${2:-}" ]; then
        K2_BRAND_DIR="$2" node "$ROOT/scripts/brand-values.mjs" shell | sed -n "s/^$1='\\(.*\\)'\$/\\1/p"
    else
        node "$ROOT/scripts/brand-values.mjs" shell | sed -n "s/^$1='\\(.*\\)'\$/\\1/p"
    fi
}

# feed_tag <app feed URL>: the tag in https://github.com/<o>/<n>/releases/download/<tag>/latest.json.
feed_tag() {
    printf '%s\n' "$1" | sed -n 's#^https://github\.com/[^/][^/]*/[^/][^/]*/releases/download/\([A-Za-z0-9._-][A-Za-z0-9._-]*\)/latest\.json$#\1#p'
}

# k2_feed: sets FEED_URL and TAG from brand/k2's update_feed (whatever brand
# this checkout builds: the K2 feed is brand k2's).
k2_feed() {
    FEED_URL="$(brand_value BRAND_UPDATE_FEED brand/k2)"
    TAG="$(feed_tag "$FEED_URL")"
    [ -n "$TAG" ] || die "brand/k2's update_feed is not a GitHub release file (…/releases/download/<tag>/latest.json): $FEED_URL"
    case "$TAG" in
        v[0-9]*) die "the feed tag $TAG looks like a release tag; K2's feed is a tag of its own" ;;
    esac
}

# ver_ge <a> <b>: a (x.y.z) is b or above.
ver_ge() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        sub(/^v/, "", a); sub(/[-+].*$/, "", a)
        split(a, x, "."); split(b, y, ".")
        for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 0; if (x[i] + 0 < y[i] + 0) exit 1 }
        exit 0
    }'
}

# manifest_version <file>: the top-level "version" of a JSON file.
manifest_version() {
    python3 -I -c 'import json,sys; v=json.load(open(sys.argv[1])).get("version"); print(v if isinstance(v,str) else "")' "$1"
}

# installer_ok <file>: a K2 installer whose default manifest is the K2 feed's.
installer_ok() {
    local want
    want="DEFAULT_LATEST_URL=\"${FEED_URL%/latest.json}/daemon-latest.json\""
    head -n 1 "$1" | grep -q '^#!' || die "$INSTALLER is not a script"
    grep -qxF "$want" "$1" || die "$INSTALLER doesn't read the K2 feed (no $want line): not K2's installer for this feed"
}

# provision_ok <file>: K2's provisioning script, taking its installer and
# manifest from the K2 feed.
provision_ok() {
    local want
    want="K2_FEED_BASE=\"${FEED_URL%/latest.json}\""
    head -n 1 "$1" | grep -q '^#!' || die "$PROVISION is not a script"
    grep -qxF "$want" "$1" || die "$PROVISION doesn't read the K2 feed (no $want line): not K2's provisioning script for this feed"
}

# check_local <dir> <version>: the checks publish runs before uploading.
check_local() {
    local dir="$1" v="$2" f got id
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
    if [ -f "$dir/$INSTALLER" ]; then installer_ok "$dir/$INSTALLER"; fi
    if [ -f "$dir/$PROVISION" ]; then provision_ok "$dir/$PROVISION"; fi
}

# gh_json <field...> < JSON: the fields, space-separated (python's str: True/False/None).
gh_json() {
    python3 -I -c 'import json,sys; d=json.load(sys.stdin); print(" ".join(str(d.get(k)) for k in sys.argv[1:]))' "$@"
}

# watch <repo>: the daily guard (see the header). One line per check;
# returns 0, 1 (a check failed) or 3 (a check couldn't run).
watch() {
    local repo="$1" want out rc failed=0 cerr=0 w f got note=0
    want="$(grep -v '^[[:space:]]*#' "$ROOT/brand/k2-bridge-version.txt" | grep -v '^[[:space:]]*$' | head -n 1 | tr -d ' ')"
    printf '%s\n' "$want" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "FAIL: brand/k2-bridge-version.txt names no x.y.z"; return 1; }
    w="$(mktemp -d "${TMPDIR:-/tmp}/k2-feed-watch.XXXXXX")"
    # 1. releases/latest: what installs before 0.46.20 read.
    out="$(gh api "repos/$repo/releases/latest" 2>&1)"; rc=$?
    if [ "$rc" -ne 0 ]; then
        if printf '%s' "$out" | grep -qiE '404|Not Found'; then
            echo "FAIL: $repo has no Latest release (installs before 0.46.20 read it; it must be v$want)"; failed=1
        else
            echo "CHECK-ERROR: couldn't read $repo's releases/latest: $(printf '%s' "$out" | head -c 160)"; cerr=1
        fi
    else
        got="$(printf '%s' "$out" | gh_json tag_name draft prerelease 2>/dev/null)" || got="unreadable"
        if [ "$got" = "v$want False False" ]; then
            echo "OK: releases/latest is v$want, the last K2 release"
        else
            echo "FAIL: releases/latest is '$got' (tag, draft, prerelease), not v$want published: installs before 0.46.20 read it. Fix: gh release edit v$want -R $repo --latest"; failed=1
        fi
    fi
    # 2. The K2 feed's release: a prerelease, never Latest.
    out="$(gh api "repos/$repo/releases/tags/$TAG" 2>&1)"; rc=$?
    if [ "$rc" -ne 0 ]; then
        if printf '%s' "$out" | grep -qiE '404|Not Found'; then
            echo "FAIL: $repo has no $TAG release (0.46.20 and later K2 installs read it)"; failed=1
        else
            echo "CHECK-ERROR: couldn't read the $TAG release: $(printf '%s' "$out" | head -c 160)"; cerr=1
        fi
    else
        got="$(printf '%s' "$out" | gh_json draft prerelease 2>/dev/null)" || got="unreadable"
        if [ "$got" = "False True" ]; then
            echo "OK: $TAG is a published prerelease (never Latest)"
        else
            echo "FAIL: $TAG is '$got' (draft, prerelease), not a published prerelease"; failed=1
        fi
    fi
    # 3. Its manifests name the last K2 release; 4. a K5 note on them verifies.
    if ! gh release download "$TAG" -R "$repo" -p latest.json -p daemon-latest.json -D "$w" --clobber >/dev/null 2>"$w/err"; then
        echo "CHECK-ERROR: couldn't download the $TAG manifests: $(head -c 160 "$w/err")"; cerr=1
    else
        for f in latest.json daemon-latest.json; do
            if [ ! -f "$w/$f" ]; then
                echo "FAIL: $TAG has no $f"; failed=1; continue
            fi
            got="$(manifest_version "$w/$f" 2>/dev/null)" || got="unreadable"
            if [ "$got" = "$want" ]; then
                echo "OK: $TAG/$f names $want"
            else
                echo "FAIL: $TAG/$f names '$got', not the last K2 release $want"; failed=1
            fi
            if python3 -I -c 'import json,sys; sys.exit(0 if "successor" in json.load(open(sys.argv[1])) else 1)' "$w/$f" 2>/dev/null; then
                note=1
            fi
        done
        if [ "$note" -eq 1 ]; then
            out="$(bash "$HERE/k2-successor.sh" status --repo "$repo" 2>&1)"; rc=$?
            if [ "$rc" -eq 0 ]; then
                echo "OK: the K5 note on $TAG verifies"
            else
                echo "FAIL: the K5 note on $TAG doesn't verify, or the manifests differ from v$want beyond it: $(printf '%s' "$out" | grep -E 'k2-successor:|✗' | head -n 2 | tr '\n' ' ')"; failed=1
            fi
        else
            echo "OK: no K5 note on $TAG"
        fi
    fi
    rm -rf "$w"
    [ "$failed" -eq 0 ] || return 1
    [ "$cerr" -eq 0 ] || return 3
    return 0
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"
case "$cmd" in
    brand)
        [ $# -eq 0 ] || usage
        id="$(brand_value BRAND_ID)"
        [ -n "$id" ] || die "can't read this checkout's brand id (scripts/brand-values.mjs shell)"
        echo "$id"
        exit 0 ;;
    preflight)
        [ $# -eq 1 ] || usage
        id="$(brand_value BRAND_ID)"
        [ -n "$id" ] || die "can't read this checkout's brand id (scripts/brand-values.mjs shell)"
        if [ "$id" = k2 ] && ver_ge "${1#v}" "$K2_OTHER_PRODUCT_FROM"; then
            die "refusing a K2 release of ${1#v}: $K2_OTHER_PRODUCT_FROM and above is K5, a new app built from brand/k5 (K2_BRAND_DIR=brand/k5); K2's releases stay below it"
        fi
        exit 0 ;;
    local)
        [ $# -eq 2 ] || usage
        id="$(brand_value BRAND_ID)"
        if [ "$id" != k2 ]; then
            echo "k2-feed: brand '$id' is not K2; the K2 feed is left alone"
            exit 0
        fi
        k2_feed
        check_local "$1" "$2"
        echo "k2-feed: the files in $1 are K2 v$2's feed"
        exit 0 ;;
    latest)
        while [ $# -gt 0 ]; do
            case "$1" in
                --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
                *) usage ;;
            esac
        done
        k2_feed
        WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-feed.XXXXXX")"
        trap 'rm -rf "$WORK"' EXIT
        gh release download "$TAG" -R "$REPO" -p latest.json -D "$WORK" --clobber \
            || die "couldn't read the $TAG feed from $REPO"
        feed="$(manifest_version "$WORK/latest.json")" || die "the $TAG feed's latest.json is not JSON"
        [ -n "$feed" ] || die "the $TAG feed's latest.json names no version"
        i=1
        while :; do
            latest="$(gh api "repos/$REPO/releases/latest" --jq .tag_name)" || die "couldn't read $REPO's releases/latest"
            [ "${latest#v}" = "$feed" ] && break
            [ "$i" -lt "$LATEST_TRIES" ] || break
            i=$((i + 1))
            sleep "$LATEST_WAIT"
        done
        if ver_ge "${latest#v}" "$K2_OTHER_PRODUCT_FROM"; then
            die "$REPO's releases/latest is $latest, another product's release: installs before 0.46.20 read it and would take it. Mark the last K2 release (v$feed) Latest: gh release edit v$feed -R $REPO --latest"
        fi
        [ "${latest#v}" = "$feed" ] \
            || die "$REPO's releases/latest is $latest, but the K2 feed ($TAG) names v$feed: the two must name the same K2 release"
        echo "k2-feed: releases/latest is $latest, the K2 feed's version"
        exit 0 ;;
    watch)
        while [ $# -gt 0 ]; do
            case "$1" in
                --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
                *) usage ;;
            esac
        done
        k2_feed
        set +e
        watch "$REPO"
        rc=$?
        set -e
        exit "$rc" ;;
    publish|check) ;;
    *) usage ;;
esac
VERSION="${1:-}"
[ -n "$VERSION" ] || usage
shift
VERSION="${VERSION#v}"
INSTALLER_SRC=""
PROVISION_SRC=""
while [ $# -gt 0 ]; do
    case "$1" in
        --repo) [ $# -ge 2 ] || usage; REPO="$2"; shift 2 ;;
        --installer) [ "$cmd" = publish ] && [ $# -ge 2 ] || usage; INSTALLER_SRC="$2"; shift 2 ;;
        --provision) [ "$cmd" = publish ] && [ $# -ge 2 ] || usage; PROVISION_SRC="$2"; shift 2 ;;
        *) usage ;;
    esac
done

ID="$(brand_value BRAND_ID)"
if [ "$ID" != k2 ]; then
    echo "k2-feed: brand '$ID' is not K2; the K2 feed is left alone"
    exit 0
fi
k2_feed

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
        elif [ -f "$FEED/$f" ] && case "$f" in latest.json|daemon-latest.json) true ;; *) false ;; esac \
            && python3 -I "$HERE/lib/successor-feed.py" same "$REL/$f" "$FEED/$f" 2>/dev/null; then
            echo "  ✓ $TAG/$f is v$VERSION's, with the K5 note (bash scripts/k2-successor.sh status checks it)"
        else
            echo "  ✗ $TAG/$f is not v$VERSION's" >&2
            bad=1
        fi
    done
    exit "$bad"
fi

# The installer and the provisioning script: the file given (release.sh:
# the tree it releases), else the one at the release's tag.
take_script() { # <name> <file given, or "">
    if [ -n "$2" ]; then
        cp "$2" "$REL/$1" || die "can't read $2"
    else
        git -C "$ROOT" show "v$VERSION:scripts/$1" >"$REL/$1" 2>/dev/null \
            || die "can't read scripts/$1 at tag v$VERSION (or pass it as a file)"
    fi
    FILES="$FILES $1"
}
take_script "$INSTALLER" "$INSTALLER_SRC"
take_script "$PROVISION" "$PROVISION_SRC"

check_local "$REL" "$VERSION"

# Never backwards: a feed that names a newer K2 version stays as it is.
if gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
    if gh release download "$TAG" -R "$REPO" -p latest.json -p daemon-latest.json -D "$FEED" --clobber 2>/dev/null && [ -f "$FEED/latest.json" ]; then
        now="$(manifest_version "$FEED/latest.json" || true)"
        if [ -n "$now" ] && [ "$now" != "$VERSION" ] && ver_ge "$now" "$VERSION"; then
            echo "k2-feed: $TAG already names v$now, newer than v$VERSION; nothing changed"
            exit 0
        fi
        # The K5 note (scripts/k2-successor.sh) on this same version stays:
        # its signature names the version, so it holds on the new copies.
        for f in $FEED_FILES; do
            [ -f "$FEED/$f" ] || continue
            if [ "$(python3 -I "$HERE/lib/successor-feed.py" carry "$FEED/$f" "$REL/$f")" = carried ]; then
                echo "k2-feed: $f keeps the K5 note the feed carries"
            fi
        done
        rm -f "$FEED/latest.json" "$FEED/daemon-latest.json"
    fi
else
    echo "k2-feed: creating the $TAG release (a prerelease, never Latest)"
    gh release create "$TAG" -R "$REPO" --prerelease --latest=false --title "K2 update feed" \
        --notes "K2's update feed: the newest K2 release's latest.json, daemon-latest.json, SHA256SUMS, install-daemon.sh and provision-k2-server.sh (scripts/k2-feed.sh). K2 installs read these files; this is not a release to download." \
        || die "couldn't create the $TAG release on $REPO"
fi

up=()
for f in $FILES; do up+=("$REL/$f"); done
gh release upload "$TAG" -R "$REPO" --clobber "${up[@]}" || die "couldn't upload v$VERSION's feed files to $TAG"

# Read them back.
rm -rf "$FEED"; mkdir -p "$FEED"
gh release download "$TAG" -R "$REPO" -p latest.json -p daemon-latest.json -p 'SHA256SUMS-*.txt' -p "$INSTALLER" -p "$PROVISION" -D "$FEED" --clobber \
    || die "couldn't read the $TAG feed back"
for f in $FILES; do
    cmp -s "$REL/$f" "$FEED/$f" || die "$TAG/$f is not what was uploaded"
done
echo "k2-feed: $TAG now carries v$VERSION ($(echo $FILES)); K2 installs read $FEED_URL"
