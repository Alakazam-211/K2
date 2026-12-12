#!/usr/bin/env bash
# release-promote.sh — make a held release live (0.47.5). bash 3.2-safe.
#
#   bash scripts/release-promote.sh <version> [--dry-run]
#   bash scripts/release-promote.sh <version> --record
#
# A release.sh run with K2_RELEASE_HOLD=1 builds, signs, notarizes and
# uploads everything to the GitHub release v<version> (published, not
# Latest) and holds every step that makes it visible, with a record in
#   ${K2_RELEASE_AUDIT_DIR:-~/k2-release-audit}/<version>/hold/hold.json
# This does exactly those held steps, as that run would have done them,
# from the record, in release.sh's order:
#   1. the R2 web publish (Step 8.6): the web client the run built and kept
#      (hold/web), uploaded as it is: app/<version>/, the loader,
#      app/current.json (publish-web-bundles.sh --prepared; best effort as
#      in release.sh, fatal with K2_REQUIRE_WEB_PUBLISH=1). Not when the run
#      would have skipped it (a maintenance line, K2_SKIP_WEB_PUBLISH=1);
#   2. GitHub's Latest (Step 9): `gh release edit v<version> --latest` only
#      when the run would have made it Latest (brand k2 on its newest line,
#      or K2_RELEASE_MAKE_LATEST=1); then the updater manifests are read at
#      releases/latest (Step 10). A K5 release is never Latest:
#      releases/latest stays the last K2 release, which K2 installs before
#      0.46.20 read; nothing is changed;
#   3. the K2 update feed (Step 10.65, brand k2): k2-feed.sh publish (the
#      installer and provisioning script from the tag), then for every
#      brand the releases/latest check (k2-feed.sh latest);
#   4. K5's feeds (Step 10.8, brand k5): k5-feed.sh dl (every file on
#      dl.k5.dev, then the two pointers, only once K2's successor note is
#      live; exit 4 otherwise), k5-feed.sh github (the k5-feed tag), then
#      k5-feed.sh complete (release-complete.json) only when everything is
#      green (the run's record, and this run's own steps).
# Nothing is signed here: every update-key signature (the manifests' U1/U2,
# the disk image's .sig2, the successor block) was made in the held run and
# is in the release's files. No held step signs anything today: the K5
# pointers go up unsigned (release.sh passes no --pointer-sigs), Latest, R2
# and release-complete.json are not signed.
#
# Before any of it, and again after (nothing runs when a check fails):
#   - the record is a real run's (not a dry run's) and the tag, locally and
#     on origin, is the commit the run tagged;
#   - the version has no deferred legs (scripts/release-exceptions.tsv);
#   - no newer release of the same product (K2 below 0.47.0, K5 from it)
#     is on the repo: promoting would move Latest, current.json or the
#     pointers backwards;
#   - the release is published and its assets are the held ones: the same
#     names, sizes and sha256 (GitHub's digests); its manifests are the
#     saved ones byte for byte; the kept web client is the recorded one.
#     One difference is accepted: the Arch package arrived after the hold
#     (arch-package.yml is not waited for) and SHA256SUMS-linux-x86_64.txt
#     only gained its line, with GitHub's digest; linux-sums.sh check must
#     then pass. Anything else refuses: nothing is published.
# Safe to run again: every step is idempotent (the same bytes again; Latest
# already set; release-complete.json already there is left as it is), and a
# run that stopped part way is finished by running it again.
#
# --dry-run  every check, then each step's own dry run where it has one
#            (publish-web-bundles.sh, k5-feed.sh) or "[dry] would: ...".
# --record   after a fix by hand on the release (a re-run Windows or Linux
#            signing, a late package): the release's assets, manifests and
#            SHA256SUMS files become the held ones. Prints what changed.
#            Publishes nothing.
#
# Environment: K2_RELEASE_AUDIT_DIR (default ~/k2-release-audit),
#   K2_REQUIRE_WEB_PUBLISH=1, R2 credentials as publish-web-bundles.sh reads
#   them, K5_DL_TOKEN_FILE (k5-feed.sh dl). K2_BRAND_DIR, when set, must be
#   the held run's.
# Exit: 0 promoted (or the dry run passed), 1 refused or a step failed,
#   2 usage, 4 the K5 pointers are held for K2's successor note (everything
#   else is done; run again once the note is live).
# Tests: tests/packaging/release-hold.sh.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"

die() { echo "release-promote: $*" >&2; exit 1; }
usage() { sed -n '4,5p' "$0" | sed 's/^# //' >&2; exit 2; }
py() { python3 -I "$HERE/lib/release-hold.py" "$@"; }
step() { echo ""; echo "── $* ──"; }

VERSION=""
DRY=0
RECORD=0
while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) DRY=1; shift ;;
        --record) RECORD=1; shift ;;
        -h|--help) usage ;;
        -*) usage ;;
        *) [ -z "$VERSION" ] || usage; VERSION="${1#v}"; shift ;;
    esac
done
[ -n "$VERSION" ] || usage
[ "$DRY" = 0 ] || [ "$RECORD" = 0 ] || usage
printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "release-promote: not a version: $VERSION" >&2; exit 2; }

HOLD_DIR="${K2_RELEASE_AUDIT_DIR:-$HOME/k2-release-audit}/$VERSION/hold"
HOLD="$HOLD_DIR/hold.json"
[ -f "$HOLD" ] || die "no held release for $VERSION ($HOLD is missing): only release.sh with K2_RELEASE_HOLD=1 makes one"
hv() { py get "$HOLD" "$1"; }
[ "$(hv schema)" = k2-release-hold/1 ] || die "$HOLD is not a hold record (schema '$(hv schema)')"
[ "$(hv dry)" = false ] || die "$HOLD is a dry run's record (release.sh --dry-run): nothing of it was published"
[ "$(hv version)" = "$VERSION" ] || die "$HOLD is for $(hv version), not $VERSION"

TAG="$(hv tag)"
REPO="$(hv repo)"
BRAND="$(hv brand)"
BRAND_DIR="$(hv brand_dir)"
COMMIT="$(hv commit)"
LATEST_INTENT="$(hv latest.intent)"
MAINT="$(hv latest.maintenance)"
WEB_INTENT="$(hv web.intent)"
WEB_REASON="$(hv web.reason)"
WEB_HELD="$(hv web.held)"
WEB_DIGEST="$(hv web.digest)"
WEB_PRUNE="$(hv web.prune)"
K2_FEED_INTENT="$(hv k2_feed.intent)"
K5_FEEDS_INTENT="$(hv k5_feeds.intent)"
NOT_GREEN="$(hv not_green)"
ARCH_ASSET="$(hv arch.asset)"
ARCH_LATE="$( { [ "$(hv arch.pending)" = true ] || [ "$(hv arch.failed)" = true ]; } && echo 1 || echo 0)"
MANIFESTS="$(hv manifests)"
[ "$TAG" = "v$VERSION" ] || die "the record's tag is '$TAG'"
printf '%s\n' "$COMMIT" | grep -Eq '^[0-9a-f]{40}$' || die "the record names no release commit ('$COMMIT')"
case "$LATEST_INTENT" in latest|not-latest) ;; *) die "the record's latest.intent is '$LATEST_INTENT'" ;; esac

# The brand's scripts (k5-feed.sh, k2-feed.sh) read K2_BRAND_DIR: the held run's.
if [ -n "${K2_BRAND_DIR:-}" ] && [ "${K2_BRAND_DIR%/}" != "${BRAND_DIR%/}" ]; then
    die "K2_BRAND_DIR is $K2_BRAND_DIR, but $VERSION was released from $BRAND_DIR (unset it: promote sets it)"
fi
export K2_BRAND_DIR="$BRAND_DIR"
export K2_RELEASE_REPO="$REPO"
cd "$ROOT"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-promote.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

echo "═══════════════════════════════════════════════════"
echo "  Promote the held release $TAG ($REPO, brand $BRAND)$([ "$DRY" = 1 ] && echo ' — DRY RUN')$([ "$RECORD" = 1 ] && echo ' — RECORD')"
echo "  held $(hv held_at), commit ${COMMIT:0:12}; record $HOLD"
[ ! -f "$HOLD_DIR/promoted.json" ] || echo "  promoted before at $(py get "$HOLD_DIR/promoted.json" promoted_at): running every step again (each is idempotent)"
echo "═══════════════════════════════════════════════════"

# ── Checks ──
step "Checks"
tagc="$(git rev-parse -q --verify "refs/tags/$TAG^{commit}")" || die "no local tag $TAG (git fetch --tags)"
[ "$tagc" = "$COMMIT" ] || die "the local tag $TAG is $tagc, but the held run tagged $COMMIT"
remote="$(git ls-remote origin "refs/tags/$TAG^{}" "refs/tags/$TAG" | awk '{print $1}' | head -n 1)"
[ -n "$remote" ] || die "origin has no tag $TAG"
rc_commit="$(git rev-parse -q --verify "$remote^{commit}" 2>/dev/null || true)"
[ "$rc_commit" = "$COMMIT" ] || die "origin's tag $TAG ($remote) is not the commit the held run tagged ($COMMIT)"
echo "  ✓ $TAG is ${COMMIT:0:12} here and on origin"
deferred="$(python3 -I "$ROOT/scripts/release-exceptions.py" shell "$VERSION" | sed -n "s/^K2RX_DEFERRED='\\(.*\\)'\$/\\1/p")" \
    || die "scripts/release-exceptions.tsv can't be read (above)"
[ -z "$deferred" ] || die "$VERSION has deferred legs ($deferred, scripts/release-exceptions.tsv): its feeds move once every leg is added"
newer="$(gh api --paginate "repos/$REPO/releases?per_page=100" --jq '.[] | select(.draft | not) | .tag_name' | py newer --version "$VERSION")" \
    || die "couldn't list $REPO's releases"
[ -z "$newer" ] || die "a newer release of the same product is out ($(echo $newer)): promoting $TAG now would move Latest, the web client or the feeds backwards"
echo "  ✓ no newer release of the same product on $REPO"

# snapshot_check <label>: the release as it is now vs the held record.
# Sets LATE_ARCH=1 when only the Arch package arrived late (validated).
LATE_ARCH=0
snapshot_check() {
    local rc=0
    py snapshot --repo "$REPO" --tag "$TAG" --out "$WORK/now.json" || die "couldn't read $TAG from $REPO"
    rm -rf "$WORK/sums-now"; mkdir -p "$WORK/sums-now"
    if [ "$ARCH_LATE" = 1 ] && [ -n "$ARCH_ASSET" ] && grep -q '"name": "SHA256SUMS-linux-x86_64.txt"' "$WORK/now.json"; then
        gh release download "$TAG" -R "$REPO" -p SHA256SUMS-linux-x86_64.txt -D "$WORK/sums-now" --clobber \
            || die "couldn't read $TAG's SHA256SUMS-linux-x86_64.txt"
        py compare "$HOLD_DIR/assets.json" "$WORK/now.json" --arch-asset "$ARCH_ASSET" \
            --sums-held "$HOLD_DIR/sums" --sums-now "$WORK/sums-now" || rc=$?
    else
        py compare "$HOLD_DIR/assets.json" "$WORK/now.json" || rc=$?
    fi
    case "$rc" in
        0) ;;
        3) LATE_ARCH=1 ;;
        *) die "$1: $TAG's assets are not the held ones (above): nothing was published. If a fix by hand changed them on purpose: bash scripts/release-promote.sh $VERSION --record" ;;
    esac
}

if [ "$RECORD" = 1 ]; then
    step "Record: $TAG's assets as they are now become the held ones"
    py snapshot --repo "$REPO" --tag "$TAG" --out "$WORK/now.json" || die "couldn't read $TAG from $REPO"
    [ "$(py get "$WORK/now.json" draft)" = false ] || die "$TAG is a draft: nothing recorded"
    if [ -f "$HOLD_DIR/assets.json" ]; then
        py compare "$HOLD_DIR/assets.json" "$WORK/now.json" && echo "  (nothing changed)" || true
    else
        echo "  (the held run recorded no assets: its Step 10.9 stopped part way)"
    fi
    mkdir -p "$WORK/m" "$WORK/s"
    for m in $MANIFESTS; do
        gh release download "$TAG" -R "$REPO" -p "$m" -D "$WORK/m" --clobber || die "couldn't read $TAG's $m"
    done
    if grep -q '"name": "SHA256SUMS' "$WORK/now.json"; then
        gh release download "$TAG" -R "$REPO" -p 'SHA256SUMS*' -D "$WORK/s" --clobber || die "couldn't read $TAG's SHA256SUMS files"
    fi
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    mkdir -p "$HOLD_DIR/history/$stamp"
    for f in assets.json manifests sums; do
        [ ! -e "$HOLD_DIR/$f" ] || cp -R "$HOLD_DIR/$f" "$HOLD_DIR/history/$stamp/"
    done
    rm -rf "$HOLD_DIR/manifests" "$HOLD_DIR/sums"
    cp -R "$WORK/m" "$HOLD_DIR/manifests"
    cp -R "$WORK/s" "$HOLD_DIR/sums"
    cp "$WORK/now.json" "$HOLD_DIR/assets.json"
    py write "$HOLD" recorded_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "  ✓ recorded: $(grep -c '"name"' "$HOLD_DIR/assets.json") assets, the manifests and SHA256SUMS files (the previous record: $HOLD_DIR/history/$stamp)"
    echo "  The run's not-green list is unchanged ($( [ -n "$NOT_GREEN" ] && echo "$NOT_GREEN" || echo none)): promote writes release-complete.json only when it is empty."
    exit 0
fi

[ -f "$HOLD_DIR/assets.json" ] || die "the record has no assets.json (the held run's Step 10.9 stopped part way): check $TAG by hand, then bash scripts/release-promote.sh $VERSION --record"
snapshot_check "before promoting"
mkdir -p "$WORK/manifests"
for m in $MANIFESTS; do
    gh release download "$TAG" -R "$REPO" -p "$m" -D "$WORK/manifests" --clobber || die "couldn't read $TAG's $m"
    cmp -s "$WORK/manifests/$m" "$HOLD_DIR/manifests/$m" || die "$TAG's $m is not the one the held run saved ($HOLD_DIR/manifests/$m): nothing was published"
done
echo "  ✓ $TAG's manifests ($MANIFESTS) are the saved ones, byte for byte"
if [ "$WEB_INTENT" = publish ] && [ "$WEB_HELD" = true ]; then
    [ "$(py tree-digest "$HOLD_DIR/web")" = "$WEB_DIGEST" ] || die "the kept web client ($HOLD_DIR/web) is not the one recorded: nothing was published"
    echo "  ✓ the kept web client is the recorded one"
fi
# A late Arch package: Step 10.6's check, now (it was not green when held).
if [ "$LATE_ARCH" = 1 ] || printf ' %s ' $NOT_GREEN | grep -Eq ' (arch|arch-pending|linux-sums) '; then
    if bash "$ROOT/scripts/linux-sums.sh" check "$VERSION"; then
        NOT_GREEN="$(printf '%s\n' $NOT_GREEN | grep -Ev '^(arch|arch-pending|linux-sums)$' | tr '\n' ' ' || true)"
        echo "  ✓ every Linux package has its SHA256SUMS line now (linux-sums.sh check)"
    elif [ "$LATE_ARCH" = 1 ]; then
        die "the Arch package that arrived after the hold fails linux-sums.sh check (above): nothing was published"
    fi
fi

FAILED=""
fail_step() { FAILED="${FAILED:+$FAILED }$1"; }
would() { echo "  [dry] would: $*"; }

# ── 1. R2 web publish (Step 8.6) ──
step "1. R2 web publish (release.sh Step 8.6)"
if [ "$WEB_INTENT" != publish ]; then
    echo "  not this release's: the held run would have skipped it (${WEB_REASON:-skipped}); R2 is left as it is"
elif [ "$WEB_HELD" != true ]; then
    echo "  ⚠ the held run built no web client (its Step 8.6 failed): publish it by hand: bash scripts/publish-web-bundles.sh $VERSION" >&2
    [ "${K2_REQUIRE_WEB_PUBLISH:-0}" != 1 ] || die "K2_REQUIRE_WEB_PUBLISH=1 and there is no held web client"
    fail_step web
else
    args=("$VERSION" --prepared --skip-if-no-creds)
    [ "$WEB_PRUNE" != true ] || args+=(--prune)
    [ "$DRY" = 0 ] || args+=(--dry-run)
    set +e
    K2_WEB_OUT_DIR="$HOLD_DIR/web" bash "$ROOT/scripts/publish-web-bundles.sh" "${args[@]}"
    web_rc=$?
    set -e
    if [ "$web_rc" -ne 0 ]; then
        [ "${K2_REQUIRE_WEB_PUBLISH:-0}" != 1 ] || die "the web publish failed (rc=$web_rc) and K2_REQUIRE_WEB_PUBLISH=1"
        echo "  WARNING: the web publish failed (rc=$web_rc); re-run: bash scripts/release-promote.sh $VERSION" >&2
        fail_step web
    fi
fi

# ── 2. GitHub's Latest (Steps 9 and 10) ──
step "2. GitHub's Latest (release.sh Steps 9 and 10)"
if [ "$LATEST_INTENT" = latest ]; then
    cur="$(gh api "repos/$REPO/releases/latest" --jq .tag_name 2>/dev/null || true)"
    if [ "$cur" = "$TAG" ]; then
        echo "  ✓ $TAG is already Latest"
    elif [ "$DRY" = 1 ]; then
        would "gh release edit $TAG -R $REPO --latest (releases/latest is ${cur:-none} now)"
    else
        gh release edit "$TAG" -R "$REPO" --latest >/dev/null || die "couldn't mark $TAG Latest"
        i=1
        while :; do
            cur="$(gh api "repos/$REPO/releases/latest" --jq .tag_name 2>/dev/null || true)"
            [ "$cur" != "$TAG" ] || break
            [ "$i" -lt "${K2_PROMOTE_LATEST_TRIES:-6}" ] || die "$TAG was marked Latest, but releases/latest still says ${cur:-nothing}"
            i=$((i + 1)); sleep "${K2_PROMOTE_LATEST_WAIT:-10}"
        done
        echo "  ✓ $TAG is Latest"
        # Step 10: the updaters' endpoints now serve this version.
        for m in $MANIFESTS; do
            ok=""
            for _ in $(seq 1 "${K2_PROMOTE_VERIFY_TRIES:-8}"); do
                if curl -fsSL --max-time 20 "https://github.com/$REPO/releases/latest/download/$m" 2>/dev/null \
                    | grep -q "\"version\"[[:space:]]*:[[:space:]]*\"${VERSION}\""; then ok=1; break; fi
                sleep "${K2_PROMOTE_VERIFY_WAIT:-15}"
            done
            if [ -n "$ok" ]; then echo "  ✓ releases/latest/download/$m names $VERSION"
            else echo "  ✗ releases/latest/download/$m does not name $VERSION yet (GitHub lag? re-run promote)" >&2; fail_step manifests; fi
        done
    fi
else
    echo "  not this release's: brand $BRAND$([ "$MAINT" = true ] && echo ", a maintenance line") is never Latest here (releases/latest is what K2 installs before 0.46.20 read); nothing is changed"
fi

# ── 3. The K2 update feed, and the releases/latest check (Step 10.65) ──
step "3. K2's update feed and releases/latest (release.sh Step 10.65)"
if [ "$K2_FEED_INTENT" = publish ]; then
    if [ "$DRY" = 1 ]; then
        would "bash scripts/k2-feed.sh publish $VERSION --repo $REPO (latest.json, daemon-latest.json, SHA256SUMS, and install-daemon.sh + provision-k2-server.sh at $TAG onto k2-feed)"
    elif ! bash "$ROOT/scripts/k2-feed.sh" publish "$VERSION" --repo "$REPO"; then
        echo "  ✗ K2's feed NOT updated (above); re-run: bash scripts/release-promote.sh $VERSION" >&2
        fail_step k2-feed
    fi
else
    echo "  k2-feed is K2's feed, not brand $BRAND's: nothing to do"
fi
if [ "$BRAND" = k2 ] && [ "$MAINT" = true ] && [ "$LATEST_INTENT" = not-latest ]; then
    cur="$(gh api "repos/$REPO/releases/latest" --jq .tag_name 2>/dev/null || true)"
    if [ "$cur" = "$TAG" ]; then echo "  ✗ releases/latest is $TAG, a maintenance release that is not Latest" >&2; fail_step releases-latest
    else echo "  ✓ releases/latest is ${cur:-none}, not $TAG (a maintenance release that is not Latest)"; fi
elif [ "$DRY" = 1 ] && [ "$K2_FEED_INTENT" = publish ]; then
    would "bash scripts/k2-feed.sh latest --repo $REPO (after the feed moved)"
elif ! bash "$ROOT/scripts/k2-feed.sh" latest --repo "$REPO"; then
    echo "  ✗ releases/latest is not the K2 feed's K2 release (above): installs before 0.46.20 read it" >&2
    fail_step releases-latest
fi

# ── 4. K5's feeds (Step 10.8) ──
NOTE_HELD=0
step "4. K5's feeds (release.sh Step 10.8)"
if [ "$K5_FEEDS_INTENT" = publish ]; then
    dryarg=()
    [ "$DRY" = 0 ] || dryarg=(--dry-run)
    k5rc=0
    bash "$ROOT/scripts/k5-feed.sh" dl "$VERSION" --repo "$REPO" ${dryarg[@]+"${dryarg[@]}"} || k5rc=$?
    if [ "$k5rc" -eq 4 ]; then
        NOTE_HELD=1
        echo "  ⏸ dl.k5.dev's pointers and k5-feed are held for K2's successor note (k5-feed.sh exit 4): publish the note, let its notBefore pass, then run promote again"
    else
        [ "$k5rc" -eq 0 ] || fail_step dl.k5.dev
        bash "$ROOT/scripts/k5-feed.sh" github "$VERSION" --repo "$REPO" ${dryarg[@]+"${dryarg[@]}"} || fail_step k5-feed
    fi
    green="$(printf '%s ' $NOT_GREEN $FAILED)"
    if bash "$ROOT/scripts/k5-feed.sh" check-complete "$VERSION" --repo "$REPO" >/dev/null 2>&1; then
        echo "  ✓ release-complete.json is already on $TAG: left as it is"
    elif [ -n "${green// /}" ]; then
        echo "  release-complete.json NOT written (not green: ${green% }); the partner train waits. When fixed: bash scripts/k5-feed.sh complete $VERSION --commit $COMMIT"
        fail_step "release-complete.json"
    else
        bash "$ROOT/scripts/k5-feed.sh" complete "$VERSION" --commit "$COMMIT" --repo "$REPO" ${dryarg[@]+"${dryarg[@]}"} \
            || fail_step release-complete.json
    fi
else
    echo "  K5's feeds are brand k5's, not brand $BRAND's: nothing to do"
fi

# ── After: nothing but promote's own release-complete.json changed ──
step "After"
if [ "$DRY" = 0 ]; then
    snapshot_check "after promoting"
    echo "  ✓ $TAG's assets are still the held ones"
fi

echo ""
echo "═══════════════════════════════════════════════════"
if [ "$DRY" = 1 ]; then
    echo "  [dry] promote $TAG: every check passed; nothing was published.$([ -n "$FAILED" ] && echo " Would not be complete: $FAILED")"
    [ -z "$FAILED" ] || exit 1
    exit 0
fi
if [ -n "$FAILED" ]; then
    echo "  ✗ $TAG promoted only in part: $FAILED (above). Fix, then run again: bash scripts/release-promote.sh $VERSION"
    exit 1
fi
if [ "$NOTE_HELD" = 1 ]; then
    echo "  ⏸ $TAG is promoted except K5's pointers (held for K2's successor note). Run again once the note is live."
    exit 4
fi
py write "$HOLD_DIR/promoted.json" promoted_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)" tag="$TAG" commit="$COMMIT" \
    late_arch:="$([ "$LATE_ARCH" = 1 ] && echo true || echo false)"
echo "  ✓ $TAG is live: $([ "$WEB_INTENT" = publish ] && echo "R2 web, ")$([ "$LATEST_INTENT" = latest ] && echo "Latest, ")$([ "$K2_FEED_INTENT" = publish ] && echo "k2-feed, ")$([ "$K5_FEEDS_INTENT" = publish ] && echo "dl.k5.dev + k5-feed + release-complete.json")"
echo "═══════════════════════════════════════════════════"
