# shellcheck shell=bash
# release-hold.sh — K2_RELEASE_HOLD=1 for release.sh: build now, publish
# later (0.47.5). Sourced by release.sh; bash 3.2-safe.
#
# A held run does everything a release does up to its own GitHub release:
# the gates, the builds, Developer ID signing, notarization, the update-key
# signatures (U1, U2, the disk image's .sig2, the successor block), the Linux
# and Windows legs and their signatures, the release commit and tag, and
# `gh release create v<version>` as a normal published (not draft) release,
# so every asset has its public download URL. It is created --latest=false
# whatever the brand would do. What makes a release visible to the people
# and installs that follow it is left as it is:
#   - Step 8.6   the R2 web publish (app/<version>/, the loader, app/current.json):
#                the web client is built and prepared (publish-web-bundles.sh
#                --build-only) and a copy is kept in the hold folder; nothing
#                is uploaded;
#   - Step 9     GitHub's Latest flag (and Step 9.5's notes edit keeps it off);
#   - Step 10.65 the k2-feed tag (brand k2's update feed);
#   - Step 10.8  K5's feeds (brand k5): the files and the two pointers on
#                dl.k5.dev, the k5-feed fallback tag, the beta feed
#                (k5-beta-feed), release-complete.json (the partner train's
#                trigger). A release candidate (always held, rc-version.sh)
#                moves the beta feed and nothing else, from the held run
#                itself (promote refuses an rc); K2_BETA_FEED=0 skips it.
# The checks that only read (Step 10's manifests and signatures, at the tag
# rather than releases/latest; 10.65's releases/latest check) still run.
# At the end the hold folder gets the record (hold.json: the version, tag,
# commit, brand, what each held step would have done, what wasn't green, and
# every release asset's name, size and sha256 as GitHub reports it), the
# published manifests, the SHA256SUMS files and the web client; the summary
# says what is published, what is held, and the promote command:
#   bash scripts/release-promote.sh <version>
# (scripts/release-promote.sh: the held steps, from this record, and nothing else).
#
# The hold folder: ${K2_RELEASE_AUDIT_DIR:-~/k2-release-audit}/<version>/hold
# (a dry run: <the rehearsal's run dir>/hold, never the real one).
#
# With K2_RELEASE_RESUME: a held run writes hold/requested when it starts;
# a later run of the same version must say K2_RELEASE_HOLD=1 (keep holding)
# or K2_RELEASE_HOLD=0 (publish everything this time), never nothing, so a
# resume can't publish a held release by forgetting the switch.
# Refused with deferred legs (scripts/release-exceptions.tsv): those already
# hold the feeds and Latest until the legs are added.
# Tests: tests/packaging/release-hold.sh.

# shellcheck source=scripts/lib/rc-version.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/rc-version.sh"

K2RH_HOLD=0
K2RH_DIR=""
K2RH_LATEST_INTENT=""
K2RH_WEB_INTENT=""
K2RH_WEB_REASON=""
K2RH_WEB_HELD=0
K2RH_K2_FEED_INTENT=""
K2RH_K5_FEEDS_INTENT=""
K2RH_HELD=()
K2RH_RECORD_FAILED=""

k2rh_on() { [ "$K2RH_HOLD" = 1 ]; }

_k2rh_py() { python3 -I "$PROJECT_DIR/scripts/lib/release-hold.py" "$@"; }

# k2rh_init: after the brand, the release line and the deferred legs have
# set GH_LATEST_FLAG. Decides the switch, the hold folder, what each held
# step would do (its intent), and, held, turns Latest off. Refuses (returns
# 1, a line on stderr) on a bad value, deferred legs, or a resume that
# doesn't say whether it still holds.
k2rh_init() {
    case "${K2_RELEASE_HOLD:-}" in
        ""|0|1) ;;
        *) echo "FATAL: K2_RELEASE_HOLD must be 1, 0 or unset (got ${K2_RELEASE_HOLD})" >&2; return 1 ;;
    esac
    K2RH_HOLD="${K2_RELEASE_HOLD:-0}"
    # A release candidate is always held (rc-version.sh; release.sh's
    # k2rc_release_preflight set the switch, this holds it whatever it says).
    if k2rc_is_rc "${VERSION:-}"; then
        if [ "${K2_RELEASE_HOLD:-}" = 0 ]; then
            echo "FATAL: ${VERSION} is a release candidate: it is always held; K2_RELEASE_HOLD=0 is refused" >&2
            return 1
        fi
        K2RH_HOLD=1
    fi
    if k2dry_on; then
        K2RH_DIR="${K2_RELEASE_DRY_RUN_DIR:?}/hold"
    else
        K2RH_DIR="${K2_RELEASE_AUDIT_DIR:-$HOME/k2-release-audit}/${VERSION}/hold"
    fi
    if [ -f "$K2RH_DIR/requested" ]; then
        case "${K2_RELEASE_HOLD:-}" in
            "")
                echo "FATAL: a run of ${VERSION} was started with K2_RELEASE_HOLD=1 ($K2RH_DIR/requested)." >&2
                echo "  Say what this run does: K2_RELEASE_HOLD=1 keeps the release held (a resume of a held run), K2_RELEASE_HOLD=0 publishes everything this time. Nothing was done." >&2
                return 1 ;;
            0)
                mv "$K2RH_DIR/requested" "$K2RH_DIR/requested.cleared-$(date -u +%Y%m%dT%H%M%SZ)"
                echo "  K2_RELEASE_HOLD=0: ${VERSION} was held by an earlier run; this run publishes everything (the hold marker is cleared)." ;;
        esac
    fi
    if k2rh_on && [ -n "${K2RX_DEFERRED:-}" ]; then
        echo "FATAL: K2_RELEASE_HOLD=1 with deferred legs (${K2RX_DEFERRED}, scripts/release-exceptions.tsv): a release with deferred legs already holds its feeds and Latest until the legs are added. Release it without the hold, or without the deferred legs." >&2
        return 1
    fi
    # What each held step would have done in this run (promote does exactly that).
    if [ "${#GH_LATEST_FLAG[@]}" -eq 0 ] && ! k2rc_is_rc "${VERSION:-}"; then K2RH_LATEST_INTENT=latest; else K2RH_LATEST_INTENT=not-latest; fi
    # publish: app/<version>/, the loader and app/current.json; app-only: a
    # maintenance release's app/<version>/ alone (promote passes --app-only).
    if k2rl_skip_web; then
        K2RH_WEB_INTENT=skip
        K2RH_WEB_REASON="K2_SKIP_WEB_PUBLISH=1"
    elif k2rl_web_app_only; then
        K2RH_WEB_INTENT=app-only
        K2RH_WEB_REASON="a maintenance release on line ${K2_RELEASE_LINE_OF}: app/${VERSION}/ only"
    else
        K2RH_WEB_INTENT=publish
    fi
    if [ "$RELEASE_BRAND_ID" = k2 ]; then K2RH_K2_FEED_INTENT=publish; else K2RH_K2_FEED_INTENT=skip; fi
    if [ "$RELEASE_BRAND_ID" = k5 ]; then K2RH_K5_FEEDS_INTENT=publish; else K2RH_K5_FEEDS_INTENT=skip; fi
    k2rh_on || return 0
    GH_LATEST_FLAG=(--latest=false)
    # A release candidate is a GitHub prerelease too (gh release create and
    # edit both take the flag): marked as a test on its page, and never what
    # releases/latest can name.
    # Its one feed, the beta feed (k5-beta-feed), moves at Step 10.8 of this
    # held run (release.sh k5_beta_feed_rc), not at promote.
    if k2rc_is_rc "${VERSION:-}"; then GH_LATEST_FLAG+=(--prerelease); fi
    if ! k2dry_on; then
        mkdir -p "$K2RH_DIR"
        printf 'version=%s\nbase=%s\nstarted=%s\n' "$VERSION" "$(git -C "$PROJECT_DIR" rev-parse HEAD 2>/dev/null || echo unknown)" \
            "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$K2RH_DIR/requested"
    fi
    echo ""
    echo "  ════════════════════════════════════════════════════════════════════"
    echo "  ⏸ HELD RELEASE (K2_RELEASE_HOLD=1): ${VERSION} is built, signed, notarized and uploaded to"
    echo "    the GitHub release ${TAG} (public, NOT Latest). Nothing points at it: R2 web, Latest,"
    echo "    and the ${RELEASE_BRAND_ID} update feeds stay as they are until: bash scripts/release-promote.sh ${VERSION}"
    echo "  ════════════════════════════════════════════════════════════════════"
    return 0
}

# k2rh_held <what>: one held step, said now and again in the summary.
k2rh_held() {
    K2RH_HELD+=("$1")
    echo "  ⏸ HELD (K2_RELEASE_HOLD=1): $1"
}

# k2rh_web_hold: Step 8.6, held. Builds and prepares the web client
# without uploading, and keeps a copy in the hold folder for promote.
# Best effort like the publish (fatal only with K2_REQUIRE_WEB_PUBLISH=1).
k2rh_web_hold() {
    local args=("$VERSION" --build-only) rc=0 out="$PROJECT_DIR/out/web"
    echo "Step 8.6: R2 web publish HELD: building the web client (app/${VERSION}/ and the loader) without uploading it..."
    if k2dry_on; then args+=(--dry-run); fi
    set +e
    "$PROJECT_DIR/scripts/publish-web-bundles.sh" "${args[@]}"
    rc=$?
    set -e
    if [ "$rc" -ne 0 ]; then
        if [ "${K2_REQUIRE_WEB_PUBLISH:-0}" = 1 ]; then
            echo "  FATAL: the web client build failed (rc=$rc) and K2_REQUIRE_WEB_PUBLISH=1." >&2
            exit 1
        fi
        echo "  WARNING: the web client build failed (rc=$rc): promote will have no web client to publish; after it, by hand: bash scripts/publish-web-bundles.sh ${VERSION}" >&2
    elif k2dry_on; then
        k2dry_skip "keeping a copy of the web client in the hold folder (nothing is built in a rehearsal)"
    else
        rm -rf "$K2RH_DIR/web"
        mkdir -p "$K2RH_DIR/web/app"
        cp -R "$out/app/$VERSION" "$K2RH_DIR/web/app/$VERSION"
        cp -R "$out/loader" "$K2RH_DIR/web/loader"
        [ ! -f "$out/served-zones-${VERSION}.sha256" ] || cp "$out/served-zones-${VERSION}.sha256" "$K2RH_DIR/web/"
        K2RH_WEB_HELD=1
        echo "  web client kept in $K2RH_DIR/web (promote uploads exactly this)."
    fi
    k2rh_held "the R2 web publish: app/${VERSION}/, the loader and app/current.json are not uploaded"
}

# k2rh_record <not green: space-separated>: the hold record, at the end of
# a held run. A real run reads the release back from GitHub; a dry run
# records the local files (and promote refuses a dry record).
k2rh_record() {
    local not_green="$1" snap="$K2RH_DIR/assets.json" web_digest="" commit
    echo ""
    echo "Step 10.9: The hold record ($K2RH_DIR)..."
    mkdir -p "$K2RH_DIR/manifests" "$K2RH_DIR/sums"
    rm -f "$K2RH_DIR/hold.json" "$snap" "$K2RH_DIR/manifests/"* "$K2RH_DIR/sums/"*
    # hold.json first (what the run did and meant to do): with it, a record
    # whose release reads failed below is finished by promote's --record.
    if k2dry_on; then
        commit="$(git rev-parse "${K2_RELEASE_TREE_REF:-HEAD}^{commit}")" || return 1
    else
        commit="$(git rev-parse "${TAG}^{commit}")" || return 1
    fi
    if [ "$K2RH_WEB_HELD" = 1 ]; then web_digest="$(_k2rh_py tree-digest "$K2RH_DIR/web")" || return 1; fi
    _k2rh_py write "$K2RH_DIR/hold.json" \
        schema=k2-release-hold/1 version="$VERSION" tag="$TAG" repo="$RELEASE_REPO" \
        brand="$RELEASE_BRAND_ID" brand_dir="${K2RN_BRAND_DIR:-brand/$RELEASE_BRAND_ID}" commit="$commit" \
        held_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)" dry:="$(k2dry_on && echo true || echo false)" \
        latest.intent="$K2RH_LATEST_INTENT" latest.maintenance:="$(k2rl_maintenance && echo true || echo false)" \
        web.intent="$K2RH_WEB_INTENT" web.reason="$K2RH_WEB_REASON" \
        web.held:="$([ "$K2RH_WEB_HELD" = 1 ] && echo true || echo false)" web.digest="$web_digest" \
        web.prune:="$([ "${K2_WEB_BUNDLE_PRUNE:-0}" = 1 ] && echo true || echo false)" \
        k2_feed.intent="$K2RH_K2_FEED_INTENT" k5_feeds.intent="$K2RH_K5_FEEDS_INTENT" \
        not_green:="$(printf '%s\n' $not_green | python3 -I -c 'import json,sys; print(json.dumps([l.strip() for l in sys.stdin if l.strip()]))')" \
        arch.asset="${ARCH_PKG_NAME:-}" arch.pending:="$([ -n "${ARCH_PKG_PENDING:-}" ] && echo true || echo false)" \
        arch.failed:="$([ -n "${ARCH_PKG_FAILED:-}" ] && echo true || echo false)" \
        manifests:="[\"${K2RN_APP_MANIFEST}\", \"daemon-latest.json\"]" \
        || return 1
    # Then the release as it is: every asset's sha256, the manifests, the SUMS files.
    if k2dry_on; then
        cp "$LATEST_JSON" "$K2RH_DIR/manifests/${K2RN_APP_MANIFEST}" || return 1
        cp "$DIST_DIR/daemon-latest.json" "$K2RH_DIR/manifests/daemon-latest.json" || return 1
        _k2rh_py local-snapshot --tag "$TAG" --out "$snap" "${ASSETS[@]}" || return 1
    else
        _k2rh_py snapshot --repo "$RELEASE_REPO" --tag "$TAG" --out "$snap" || return 1
        gh release download "$TAG" -R "$RELEASE_REPO" -p "${K2RN_APP_MANIFEST}" -p daemon-latest.json -D "$K2RH_DIR/manifests" --clobber \
            || { echo "  ✗ couldn't save ${TAG}'s manifests" >&2; return 1; }
        if grep -q '"name": "SHA256SUMS' "$snap"; then
            gh release download "$TAG" -R "$RELEASE_REPO" -p 'SHA256SUMS*' -D "$K2RH_DIR/sums" --clobber \
                || { echo "  ✗ couldn't save ${TAG}'s SHA256SUMS files" >&2; return 1; }
        fi
    fi
    echo "  ✓ hold.json, assets.json ($(grep -c '"name"' "$snap") assets with their sha256), the manifests$([ "$K2RH_WEB_HELD" = 1 ] && echo ", the web client") saved."
}

# k2rh_summary: the end of a held run's summary.
k2rh_summary() {
    local aud="" h
    [ -z "${K2_RELEASE_AUDIT_DIR:-}" ] || aud="K2_RELEASE_AUDIT_DIR=${K2_RELEASE_AUDIT_DIR} "
    echo "  ⏸ HELD: ${TAG} is NOT live. Published (public, not Latest): https://github.com/${RELEASE_REPO}/releases/tag/${TAG}"
    echo "      every asset is at https://github.com/${RELEASE_REPO}/releases/download/${TAG}/<name>"
    [ -z "${K5_DMG_ASSET:-}" ] || echo "      the disk image a successor note downloads: https://github.com/${RELEASE_REPO}/releases/download/${TAG}/${K5_DMG_ASSET} (+ .sig2, U2)"
    echo "    Held (nothing points at ${VERSION}):"
    echo "      - GitHub's Latest: $([ "$K2RH_LATEST_INTENT" = latest ] && echo "promote marks ${TAG} Latest" || echo "not this release's either way (brand ${RELEASE_BRAND_ID}); promote leaves it and checks it")"
    for h in ${K2RH_HELD[@]+"${K2RH_HELD[@]}"}; do echo "      - $h"; done
    if [ -n "$K2RH_RECORD_FAILED" ]; then
        if [ -f "$K2RH_DIR/hold.json" ]; then
            echo "  ✗ THE HOLD RECORD IS INCOMPLETE (Step 10.9 above): promote refuses until it is. Fix the cause (GitHub?), then: bash scripts/release-promote.sh ${VERSION} --record"
        else
            echo "  ✗ THE HOLD RECORD WAS NOT WRITTEN (Step 10.9 above): promote refuses without it. The release is held; do its steps by hand (docs/release/hold-and-promote.md)."
        fi
    fi
    if k2dry_on; then
        echo "    [dry] the record is in $K2RH_DIR (a rehearsal's: promote refuses it)."
    else
        echo "    Record: $K2RH_DIR/hold.json"
        echo "    Promote when the rehearsal passes (try it first with --dry-run):"
        echo "      ${aud}bash scripts/release-promote.sh ${VERSION} --dry-run"
        echo "      ${aud}bash scripts/release-promote.sh ${VERSION}"
    fi
}
