#!/usr/bin/env bash
# release-promote.sh — make a held release live (0.47.5). bash 3.2-safe.
#
#   bash scripts/release-promote.sh <version> [--dry-run]
#   bash scripts/release-promote.sh <version> --record
#   bash scripts/release-promote.sh <version> --clear <not-green entry>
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
#      in release.sh, fatal with K2_REQUIRE_WEB_PUBLISH=1). A maintenance
#      line's run uploads app/<version>/ only (web.intent app-only:
#      --app-only, the loader and app/current.json left as they are). Not
#      when the run would have skipped it (K2_SKIP_WEB_PUBLISH=1);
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
#      k5-feed.sh beta (the k5-beta-feed tag, so installs with "Get beta
#      updates" on move onto the release too; K2_BETA_FEED=0 skips it), then
#      k5-feed.sh complete (release-complete.json) only when everything is
#      green (the run's record, and this run's own steps). A release
#      candidate is refused before any of it: its one feed, the beta feed,
#      moved in its own release.sh run.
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
# --clear <entry>
#            takes one entry off the held run's not-green list, only once it
#            checks out on the release as it is now (the check below for that
#            entry; the release must still be the held one, so --record a fix
#            by hand first). Publishes nothing. The previous record is kept
#            in hold/history/. An entry with no check here can't be cleared.
#              arch, arch-pending, linux-sums  linux-sums.sh check (all three)
#              releases-latest                 k2-feed.sh latest
#              manifests                       every held manifest at the tag
#                                              names this version
#              signatures                      latest.json's darwin-* U1 + U2
#                                              and daemon-latest.json's macos-*
#                                              .sig2 verify (sign-updater.sh)
#              windows                         latest.json has windows-x86_64,
#                                              its U1 + U2 verify
#              linux-daemons                   every k2-daemon-linux-<arch>:
#                                              .sig (U1), .sig2 (U2), k5-cli
#                                              .sig2, daemon-latest.json's entry
#              root-helper, k2-node, app-engine  every file of the family has a
#                                              .sig that verifies with the root-
#                                              helper public key, naming the file
#                                              and this version
#
# Not green: a held run that recorded anything not green (hold.json
# not_green: a failed signer, a manifest check, Windows, the Arch package
# still building, ...) is NOT promoted, dry run or not, and nothing is
# published: dl.k5.dev is write-once, so an incomplete SHA256SUMS or an
# unsigned file uploaded there could never be replaced. The Arch entries
# clear themselves when the late package passes linux-sums.sh check; every
# other entry needs --clear.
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
usage() { sed -n '4,6p' "$0" | sed 's/^# //' >&2; exit 2; }
py() { python3 -I "$HERE/lib/release-hold.py" "$@"; }
step() { echo ""; echo "── $* ──"; }

VERSION=""
DRY=0
RECORD=0
CLEAR=""
while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) DRY=1; shift ;;
        --record) RECORD=1; shift ;;
        --clear) [ $# -ge 2 ] && [ -n "$2" ] && [ -z "$CLEAR" ] || usage; CLEAR="$2"; shift 2 ;;
        -h|--help) usage ;;
        -*) usage ;;
        *) [ -z "$VERSION" ] || usage; VERSION="${1#v}"; shift ;;
    esac
done
[ -n "$VERSION" ] || usage
[ "$DRY" = 0 ] || [ "$RECORD" = 0 ] || usage
[ -z "$CLEAR" ] || { [ "$DRY" = 0 ] && [ "$RECORD" = 0 ]; } || usage
if printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*$'; then
    echo "release-promote: $VERSION is a release candidate (a test release): it is never promoted (no Latest, no feed, no web publish). Release ${VERSION%%-*} itself." >&2
    exit 2
fi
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
    echo "  The run's not-green list is unchanged ($( [ -n "$NOT_GREEN" ] && echo "$NOT_GREEN" || echo none)): promote refuses while it isn't empty; take each fixed entry off with: bash scripts/release-promote.sh $VERSION --clear <entry>"
    exit 0
fi

# ── Not-green entries: the check that clears each (--clear) ──
# Each reads the release as it is now (the snapshot in $WORK/now.json that
# snapshot_check just took) and prints why it fails. 0 = the entry checks out.
asset_names() { python3 -I -c 'import json,sys; [print(a["name"]) for a in json.load(open(sys.argv[1]))["assets"]]' "$WORK/now.json"; }
has_asset() { printf '%s\n' "$1" | grep -qxF -- "$2"; }
fetch_assets() { # <dir> <name>...
    local d="$1" a; shift
    local -a pats=()
    for a in "$@"; do pats+=(-p "$a"); done
    mkdir -p "$d"
    gh release download "$TAG" -R "$REPO" "${pats[@]}" -D "$d" --clobber >/dev/null \
        || { echo "  ✗ couldn't download $* from $TAG" >&2; return 1; }
    for a in "$@"; do [ -s "$d/$a" ] || { echo "  ✗ $a came down empty from $TAG" >&2; return 1; }; done
}
APP_MANIFEST=""
for m in $MANIFESTS; do [ "$m" = daemon-latest.json ] || { APP_MANIFEST="$m"; break; }; done

# The update key's checks (U1 the bridge key, U2 the source tree's
# UPDATER_KEYS), in a subshell so nothing of sign-updater.sh stays.
updater_verify() { # u1|u2 <file> <sig> <asset>
    ( # shellcheck source=scripts/lib/sign-updater.sh
      source "$ROOT/scripts/lib/sign-updater.sh"
      case "$1" in
          u1) k2u_verify_u1 "$2" "$3" "$4" ;;
          u2) k2u_verify_u2 "$2" "$3" "$4" "$VERSION" ;;
      esac )
}

# verify_app_platforms <prefix> <dir>: every <prefix>* platform in the app
# manifest (at the tag) points at this release's asset, and its U1
# `signature` and every U2 `k2_signatures` value verify on those bytes.
verify_app_platforms() {
    local prefix="$1" d="$2" names line plat asset n
    [ -n "$APP_MANIFEST" ] || { echo "  ✗ the record names no app manifest (${MANIFESTS:-none})" >&2; return 1; }
    names="$(asset_names)"
    fetch_assets "$d" "$APP_MANIFEST" || return 1
    n=0
    while IFS=$'\t' read -r plat asset; do
        [ -n "$plat" ] || continue
        has_asset "$names" "$asset" || { echo "  ✗ $APP_MANIFEST $plat names $asset, which is not on $TAG" >&2; return 1; }
        fetch_assets "$d/f" "$asset" || return 1
        updater_verify u1 "$d/f/$asset" "$d/$plat.u1" "$asset" || { echo "  ✗ $plat: the U1 signature does not verify" >&2; return 1; }
        for s in "$d/$plat".u2.*; do
            updater_verify u2 "$d/f/$asset" "$s" "$asset" || { echo "  ✗ $plat: a U2 signature (k2_signatures) does not verify" >&2; return 1; }
        done
        echo "  ✓ $APP_MANIFEST $plat: $asset, U1 + U2 verify"
        n=$((n + 1))
    done < <(python3 -I - "$d/$APP_MANIFEST" "$prefix" "$d" "https://github.com/$REPO/releases/download/$TAG/" "$VERSION" <<'PY'
import json, sys
m, prefix, d, base, version = sys.argv[1:6]
doc = json.load(open(m))
if doc.get("version") != version:
    sys.exit("%s says version %r, not %s" % (m, doc.get("version"), version))
for plat, e in sorted((doc.get("platforms") or {}).items()):
    if not plat.startswith(prefix):
        continue
    url, u1, u2 = e.get("url") or "", (e.get("signature") or "").strip(), e.get("k2_signatures") or {}
    if not url.startswith(base) or "/" in url[len(base):]:
        sys.exit("%s: url %r is not an asset of this release" % (plat, url))
    if not u1 or not u2:
        sys.exit("%s: no U1 signature or no k2_signatures" % plat)
    open("%s/%s.u1" % (d, plat), "w").write(u1)
    for i, v in enumerate(sorted(u2.values())):
        open("%s/%s.u2.%d" % (d, plat, i), "w").write(v)
    print("%s\t%s" % (plat, url[len(base):]))
PY
)
    [ "$n" -gt 0 ] || { echo "  ✗ $APP_MANIFEST has no $prefix* platform (or it doesn't read: above)" >&2; return 1; }
}

verify_entry() {
    local e="$1" d="$WORK/verify-$1" names
    rm -rf "$d"; mkdir -p "$d"
    names="$(asset_names)"
    case "$e" in
        arch|arch-pending|linux-sums)
            bash "$ROOT/scripts/linux-sums.sh" check "$VERSION" ;;
        releases-latest)
            bash "$ROOT/scripts/k2-feed.sh" latest --repo "$REPO" ;;
        manifests)
            local m
            for m in $MANIFESTS; do
                fetch_assets "$d" "$m" || return 1
                python3 -I -c 'import json,sys; sys.exit(0 if json.load(open(sys.argv[1])).get("version") == sys.argv[2] else 1)' "$d/$m" "$VERSION" \
                    || { echo "  ✗ $TAG's $m does not name $VERSION" >&2; return 1; }
                echo "  ✓ $TAG's $m names $VERSION"
            done ;;
        signatures)
            verify_app_platforms darwin- "$d/app" || return 1
            has_asset "$names" daemon-latest.json || { echo "  ✗ $TAG has no daemon-latest.json" >&2; return 1; }
            fetch_assets "$d" daemon-latest.json || return 1
            local line art asset sig2 sig n=0
            while IFS=$'\t' read -r art asset sig2 sig; do
                [ -n "$art" ] || continue
                fetch_assets "$d/f" "$asset" "$sig2" || return 1
                updater_verify u2 "$d/f/$asset" "$d/f/$sig2" "$asset" || { echo "  ✗ daemon-latest.json $art: $sig2 does not verify" >&2; return 1; }
                if [ "$sig" != - ]; then
                    fetch_assets "$d/f" "$sig" || return 1
                    updater_verify u1 "$d/f/$asset" "$d/f/$sig" "$asset" || { echo "  ✗ daemon-latest.json $art: $sig (U1) does not verify" >&2; return 1; }
                fi
                echo "  ✓ daemon-latest.json $art: $asset verifies"
                n=$((n + 1))
            done < <(python3 -I - "$d/daemon-latest.json" "https://github.com/$REPO/releases/download/$TAG/" <<'PY'
import json, sys
m, base = sys.argv[1:3]
def name(u):
    if not u.startswith(base) or "/" in u[len(base):]:
        sys.exit("url %r is not an asset of this release" % u)
    return u[len(base):]
for art, e in sorted((json.load(open(m)).get("artifacts") or {}).items()):
    if not art.startswith("macos-"):
        continue
    if not e.get("sig2"):
        sys.exit("%s: no sig2" % art)
    print("\t".join([art, name(e.get("url") or ""), name(e["sig2"]), name(e["sig"]) if e.get("sig") else "-"]))
PY
)
            [ "$n" -gt 0 ] || { echo "  ✗ daemon-latest.json has no macos-* artifact (or it doesn't read: above)" >&2; return 1; } ;;
        windows)
            verify_app_platforms windows-x86_64 "$d" ;;
        linux-daemons)
            local arches a A K n=0
            arches="$(printf '%s\n' "$names" | sed -n 's/^k2-daemon-linux-\([a-z0-9_]*\)$/\1/p')"
            printf '%s\n' $arches | grep -qx x86_64 || { echo "  ✗ $TAG has no k2-daemon-linux-x86_64" >&2; return 1; }
            fetch_assets "$d" daemon-latest.json || return 1
            for a in $arches; do
                A="k2-daemon-linux-$a" K="k5-cli-linux-$a"
                for f in "$A.sig" "$A.sig2" "$K" "$K.sig2"; do
                    has_asset "$names" "$f" || { echo "  ✗ $TAG has no $f" >&2; return 1; }
                done
                fetch_assets "$d/f" "$A" "$A.sig" "$A.sig2" "$K" "$K.sig2" || return 1
                python3 -I - "$d/daemon-latest.json" "linux-$a" "$(shasum -a 256 "$d/f/$A" | awk '{print $1}')" "https://github.com/$REPO/releases/download/$TAG/$A" <<'PY' \
                    || { echo "  ✗ daemon-latest.json's linux-$a is not $A with its .sig and .sig2" >&2; return 1; }
import json, sys
e = (json.load(open(sys.argv[1])).get("artifacts") or {}).get(sys.argv[2]) or {}
u = sys.argv[4]
sys.exit(0 if e.get("sha256") == sys.argv[3] and e.get("url") == u and e.get("sig") == u + ".sig" and e.get("sig2") == u + ".sig2" else 1)
PY
                updater_verify u1 "$d/f/$A" "$d/f/$A.sig" "$A" || { echo "  ✗ $A.sig (U1) does not verify" >&2; return 1; }
                updater_verify u2 "$d/f/$A" "$d/f/$A.sig2" "$A" || { echo "  ✗ $A.sig2 (U2) does not verify" >&2; return 1; }
                updater_verify u2 "$d/f/$K" "$d/f/$K.sig2" "$K" || { echo "  ✗ $K.sig2 (U2) does not verify" >&2; return 1; }
                echo "  ✓ linux-$a: $A (U1 + U2) and $K (U2) verify, daemon-latest.json lists them"
            done ;;
        root-helper|k2-node|app-engine)
            local prefix pub n=0 tc
            case "$e" in
                root-helper) prefix=k2-root-helper- ;;
                k2-node) prefix=k2-node- ;;
                app-engine) prefix=k2-app-engine- ;;
            esac
            pub="${K2_ROOT_HELPER_PUB:-$HOME/.k2-root-helper/k2-root-helper.pub}"
            [ -f "$pub" ] || { echo "  ✗ no root-helper public key at $pub (K2_ROOT_HELPER_PUB)" >&2; return 1; }
            command -v minisign >/dev/null || { echo "  ✗ minisign is needed to check the signatures" >&2; return 1; }
            has_asset "$names" "${prefix}linux-x86_64" || { echo "  ✗ $TAG has no ${prefix}linux-x86_64" >&2; return 1; }
            for a in $(printf '%s\n' "$names" | grep -E "^${prefix}" | grep -Ev '\.(sha256|sig|sig2)$'); do
                has_asset "$names" "$a.sig" || { echo "  ✗ $a has no $a.sig on $TAG" >&2; return 1; }
                fetch_assets "$d" "$a" "$a.sig" || return 1
                tc="$(minisign -V -p "$pub" -m "$d/$a" -x "$d/$a.sig" -Q 2>/dev/null)" \
                    || { echo "  ✗ $a.sig does not verify with $pub" >&2; return 1; }
                python3 -I -c '
import sys
f = sys.argv[1].split()
sys.exit(0 if [x[5:] for x in f if x.startswith("file:")] == [sys.argv[2]] and [x[8:] for x in f if x.startswith("version:")] == [sys.argv[3]] else 1)' \
                    "$(printf '%s\n' "$tc" | tail -n 1)" "$a" "$VERSION" \
                    || { echo "  ✗ $a.sig's trusted comment ($tc) does not name file:$a and version:$VERSION" >&2; return 1; }
                echo "  ✓ $a.sig verifies (root-helper key)"
                n=$((n + 1))
            done
            [ "$n" -gt 0 ] ;;
        *)
            echo "  ✗ there is no check for '$e' here, so promote can't clear it: fix it, then promote a run whose record is green" >&2
            return 1 ;;
    esac
}

if [ -n "$CLEAR" ]; then
    step "Clear '$CLEAR' from $VERSION's not-green list (checked on $TAG as it is now)"
    printf ' %s ' $NOT_GREEN | grep -qF " $CLEAR " \
        || die "'$CLEAR' is not on $VERSION's not-green list (${NOT_GREEN:-it is empty}): nothing changed"
    [ -f "$HOLD_DIR/assets.json" ] || die "the record has no assets.json: bash scripts/release-promote.sh $VERSION --record first"
    snapshot_check "before clearing '$CLEAR'"
    verify_entry "$CLEAR" || die "'$CLEAR' does not check out on $TAG yet (above): it stays on the not-green list; nothing changed"
    case "$CLEAR" in arch|arch-pending|linux-sums) group="arch arch-pending linux-sums" ;; *) group="$CLEAR" ;; esac
    left=""
    for e in $NOT_GREEN; do
        printf ' %s ' $group | grep -qF " $e " || left="${left:+$left }$e"
    done
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    mkdir -p "$HOLD_DIR/history/$stamp"
    cp "$HOLD" "$HOLD_DIR/history/$stamp/hold.json"
    py write "$HOLD" not_green:="$(printf '%s\n' $left | python3 -I -c 'import json,sys; print(json.dumps([l.strip() for l in sys.stdin if l.strip()]))')" \
        "cleared.$CLEAR=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "  ✓ '$CLEAR' checks out and is cleared; still not green: ${left:-nothing} (the previous record: $HOLD_DIR/history/$stamp)"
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
if { [ "$WEB_INTENT" = publish ] || [ "$WEB_INTENT" = app-only ]; } && [ "$WEB_HELD" = true ]; then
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
# Fail closed: anything the held run recorded as not green (and the Arch
# check above didn't clear) stops promote here, before the first upload.
# dl.k5.dev is write-once: a SHA256SUMS file without the Arch line, or a
# feed pointing at an unsigned file, could never be replaced there.
remaining="$(printf '%s ' $NOT_GREEN)"
remaining="${remaining% }"
if [ -n "${remaining// /}" ]; then
    echo "  ✗ the held run recorded these as not green: $remaining" >&2
    for e in $remaining; do
        case "$e" in
            arch-pending) echo "    arch-pending: the Arch package isn't on $TAG with its SHA256SUMS line yet (arch-package.yml still building?): wait for it, then run promote again" >&2 ;;
            arch|linux-sums) echo "    $e: fix the Linux packages' SHA256SUMS lines (bash scripts/linux-sums.sh check $VERSION), then run promote again" >&2 ;;
            *) echo "    $e: fix it by hand (release.sh's summary has the command), bash scripts/release-promote.sh $VERSION --record, then: bash scripts/release-promote.sh $VERSION --clear $e" >&2 ;;
        esac
    done
    die "$TAG is not promoted: not green ($remaining). Nothing was published."
fi

FAILED=""
fail_step() { FAILED="${FAILED:+$FAILED }$1"; }
would() { echo "  [dry] would: $*"; }

# ── 1. R2 web publish (Step 8.6) ──
step "1. R2 web publish (release.sh Step 8.6)"
if [ "$WEB_INTENT" != publish ] && [ "$WEB_INTENT" != app-only ]; then
    echo "  not this release's: the held run would have skipped it (${WEB_REASON:-skipped}); R2 is left as it is"
elif [ "$WEB_HELD" != true ]; then
    echo "  ⚠ the held run built no web client (its Step 8.6 failed): publish it by hand: bash scripts/publish-web-bundles.sh $VERSION" >&2
    [ "${K2_REQUIRE_WEB_PUBLISH:-0}" != 1 ] || die "K2_REQUIRE_WEB_PUBLISH=1 and there is no held web client"
    fail_step web
else
    args=("$VERSION" --prepared --skip-if-no-creds)
    if [ "$WEB_INTENT" = app-only ]; then
        echo "  ${WEB_REASON}: the loader and app/current.json are left as they are"
        args+=(--app-only)
    else
        [ "$WEB_PRUNE" != true ] || args+=(--prune)
    fi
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
        if bash "$ROOT/scripts/k5-feed.sh" github "$VERSION" --repo "$REPO" ${dryarg[@]+"${dryarg[@]}"}; then
            # Beta users move onto the release with everyone else.
            if [ "${K2_BETA_FEED:-1}" = 0 ]; then
                echo "  the beta feed (k5-beta-feed) NOT moved: K2_BETA_FEED=0 (by hand: bash scripts/k5-feed.sh beta $VERSION)"
            else
                bash "$ROOT/scripts/k5-feed.sh" beta "$VERSION" --repo "$REPO" ${dryarg[@]+"${dryarg[@]}"} || fail_step k5-beta-feed
            fi
        else
            fail_step k5-feed
        fi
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
echo "  ✓ $TAG is live: $([ "$WEB_INTENT" = publish ] && echo "R2 web, ")$([ "$WEB_INTENT" = app-only ] && echo "R2 web (app/$VERSION/ only), ")$([ "$LATEST_INTENT" = latest ] && echo "Latest, ")$([ "$K2_FEED_INTENT" = publish ] && echo "k2-feed, ")$([ "$K5_FEEDS_INTENT" = publish ] && echo "dl.k5.dev + k5-feed + k5-beta-feed + release-complete.json")"
echo "═══════════════════════════════════════════════════"
