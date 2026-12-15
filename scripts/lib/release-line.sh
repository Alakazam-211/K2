# shellcheck shell=bash
# release-line.sh — release lines for release.sh: a maintenance release on an
# older major.minor while main has moved on to a newer line (the first: K2
# 0.46.21 while main is K5 0.47.x). Sourced by release.sh; bash 3.2-safe.
#
# A version's line is its major.minor. A run is a MAINTENANCE release when
# its version's line is older than the line of origin/main's package.json
# version, or when K2_RELEASE_LINE=maintenance says so (anything else but
# empty is refused). Otherwise it is a release on the newest line, exactly
# as before. A maintenance release:
#   - pushes the release commit to release/<major.minor> on origin, never
#     main (Step 8.9); a missing branch is made first at the approved base;
#   - uploads only its own web client to R2 (Step 8.6, publish-web-bundles.sh
#     --app-only): the immutable app/<version>/ prefix, which this version's
#     servers' web portals load by name (the edge loader HEADs
#     /app/<version>/index.html). The loader and app/current.json stay the
#     newest line's. (0.46.21 skipped the whole publish, so its servers'
#     portals found no app/0.46.21/.)
#   - creates its GitHub release with --latest=false (Step 9), so
#     releases/latest stays where it is, and Step 10.65 checks it didn't
#     move. When releases/latest is on this same line (v0.46.20 for 0.46.21)
#     the run asks for an explicit choice before anything is spent:
#     K2_RELEASE_MAKE_LATEST=0 (not Latest) or =1 (Latest, brand k2 only:
#     releases/latest is what K2 installs before 0.46.20 read);
#   - still publishes its own brand's update feed (brand k2: the k2-feed tag,
#     what 0.46.20 and later K2 installs read; K5 never reads it);
#   - refuses K2_WEB_MANIFEST_K5=1 (Step 8.65 would point the relays' web
#     client at the older line).
# The release signer must have the line open first:
#   sudo /usr/local/libexec/k2sign/k2sign-admin open-line <major.minor> --from-tag v<x.y.z>
#
# Sets: K2_RELEASE_LINE_MODE (newest|maintenance), K2_RELEASE_LINE_OF (this
# version's line), K2_RELEASE_MAIN_LINE (origin/main's), K2_RELEASE_PUSH_BRANCH
# (main or release/<line>), K2_RELEASE_LATEST_BEFORE (maintenance: the
# releases/latest tag when the run started).
# Tests: tests/packaging/release-line.sh (stubbed git and gh).

# k2rl_line <x.y.z>: its major.minor (empty when it isn't x.y.z or a
# release candidate x.y.z-rc.N, whose line is x.y's: scripts/lib/rc-version.sh).
k2rl_line() { printf '%s\n' "$1" | sed -n 's/^v\{0,1\}\([0-9][0-9]*\)\.\([0-9][0-9]*\)\.[0-9][0-9]*\(-rc\.[1-9][0-9]*\)\{0,1\}$/\1.\2/p'; }

# k2rl_line_lt <a> <b>: line a is older than line b.
k2rl_line_lt() {
    local a1="${1%%.*}" a2="${1#*.}" b1="${2%%.*}" b2="${2#*.}"
    [ "$a1" -lt "$b1" ] || { [ "$a1" -eq "$b1" ] && [ "$a2" -lt "$b2" ]; }
}

# k2rl_main_version: origin/main's package.json version, fetched now. Only
# FETCH_HEAD is written (--refmap= : no remote-tracking ref moves, so a dry
# run leaves the checkout's refs as they were).
k2rl_main_version() {
    git fetch --quiet --refmap= origin refs/heads/main >/dev/null 2>&1 || return 1
    git show "FETCH_HEAD:package.json" 2>/dev/null \
        | python3 -I -c 'import json, sys; print(json.load(sys.stdin)["version"])' 2>/dev/null
}

# k2rl_init <version>: decide the mode (above). Refuses (returns 1, a line
# on stderr) when it can't tell or the setting is unknown.
k2rl_init() {
    local v="$1" mv
    K2_RELEASE_LINE_OF="$(k2rl_line "$v")"
    [ -n "$K2_RELEASE_LINE_OF" ] || { echo "FATAL: release line: $v is not x.y.z (or x.y.z-rc.N)" >&2; return 1; }
    case "${K2_RELEASE_LINE:-}" in
        ""|maintenance) ;;
        *) echo "FATAL: K2_RELEASE_LINE must be maintenance or unset (got ${K2_RELEASE_LINE}); unset, the line decides" >&2; return 1 ;;
    esac
    mv="$(k2rl_main_version)" || mv=""
    K2_RELEASE_MAIN_LINE="$(k2rl_line "$mv")"
    if [ -z "$K2_RELEASE_MAIN_LINE" ]; then
        echo "FATAL: release line: can't read origin/main's package.json version (git fetch origin main; got '${mv}'), so this run can't tell whether $v is on an older line; nothing was done" >&2
        return 1
    fi
    K2_RELEASE_LINE_MODE=newest
    if [ "${K2_RELEASE_LINE:-}" = maintenance ] || k2rl_line_lt "$K2_RELEASE_LINE_OF" "$K2_RELEASE_MAIN_LINE"; then
        K2_RELEASE_LINE_MODE=maintenance
    fi
    K2_RELEASE_PUSH_BRANCH=main
    [ "$K2_RELEASE_LINE_MODE" = newest ] || K2_RELEASE_PUSH_BRANCH="release/$K2_RELEASE_LINE_OF"
    K2_RELEASE_LATEST_BEFORE=""
    export K2_RELEASE_LINE_MODE K2_RELEASE_LINE_OF K2_RELEASE_MAIN_LINE K2_RELEASE_PUSH_BRANCH
}

k2rl_maintenance() { [ "${K2_RELEASE_LINE_MODE:-newest}" = maintenance ]; }

# k2rl_banner: the maintenance banner (nothing on the newest line).
k2rl_banner() {
    k2rl_maintenance || return 0
    local latest="not latest"
    [ "${K2_RELEASE_MAKE_LATEST:-}" = 1 ] && latest="made Latest (K2_RELEASE_MAKE_LATEST=1)"
    echo ""
    echo "  ════════════════════════════════════════════════════════════════════"
    echo "  maintenance release on line ${K2_RELEASE_LINE_OF}: pushes ${K2_RELEASE_PUSH_BRANCH}, web app/${VERSION:-<version>}/ only, ${latest}"
    echo "  (origin/main is on line ${K2_RELEASE_MAIN_LINE}$([ "${K2_RELEASE_LINE:-}" = maintenance ] && echo "; K2_RELEASE_LINE=maintenance"))"
    echo "  ════════════════════════════════════════════════════════════════════"
}

# k2rl_preflight <repo> <brand>: a maintenance run's Step 0 checks. It
# reads releases/latest now (Step 10.65 checks it didn't move) and sets
# GH_LATEST_FLAG. Returns 1 (refused, nothing spent) when the choice
# needs a person: releases/latest is on this same line and
# K2_RELEASE_MAKE_LATEST is unset; or K2_RELEASE_MAKE_LATEST=1 for a brand
# other than k2; or K2_WEB_MANIFEST_K5=1 (Step 8.65 would point the relays'
# K5 web client at this older line).
k2rl_preflight() {
    local repo="$1" brand="$2" out
    k2rl_maintenance || return 0
    if [ "${K2_WEB_MANIFEST_K5:-0}" = 1 ]; then
        echo "FATAL: K2_WEB_MANIFEST_K5=1 in a maintenance release: the relays' web client is the newest line's (Step 8.65 would move it back to ${K2_RELEASE_LINE_OF}); unset it" >&2
        return 1
    fi
    case "${K2_RELEASE_MAKE_LATEST:-}" in
        ""|0|1) ;;
        *) echo "FATAL: K2_RELEASE_MAKE_LATEST must be 0 or 1 (got ${K2_RELEASE_MAKE_LATEST})" >&2; return 1 ;;
    esac
    if ! out="$(gh api "repos/$repo/releases/latest" --jq .tag_name 2>&1)"; then
        if printf '%s' "$out" | grep -qiE '404|Not Found'; then
            out=""
        else
            echo "FATAL: release line: can't read $repo's releases/latest ($(printf '%s' "$out" | head -1)); a maintenance release checks it doesn't move" >&2
            return 1
        fi
    fi
    K2_RELEASE_LATEST_BEFORE="$out"
    if [ "${K2_RELEASE_MAKE_LATEST:-}" = 1 ]; then
        if [ "$brand" != k2 ]; then
            echo "FATAL: K2_RELEASE_MAKE_LATEST=1 is for brand k2 only (this run builds brand $brand, which is never Latest)" >&2
            return 1
        fi
        GH_LATEST_FLAG=()
        echo "  releases/latest is ${out:-none}; this maintenance release becomes Latest (K2_RELEASE_MAKE_LATEST=1)."
        return 0
    fi
    if [ -z "${K2_RELEASE_MAKE_LATEST:-}" ] && [ -n "$out" ] && [ "$(k2rl_line "$out")" = "$K2_RELEASE_LINE_OF" ]; then
        echo "FATAL: releases/latest is $out, on this same line ${K2_RELEASE_LINE_OF}. A maintenance release is not Latest by default, but here that choice decides what K2 installs before 0.46.20 update to, and \`scripts/k2-feed.sh latest\` (every later release's Step 10.65) and the daily feed watch want releases/latest to name the k2-feed version. Choose before anything is spent:" >&2
        echo "  K2_RELEASE_MAKE_LATEST=1  this release becomes Latest (releases/latest = the feed's version, as every K2 release before)" >&2
        echo "  K2_RELEASE_MAKE_LATEST=0  not Latest: releases/latest stays $out (its installs reach this version through $out's feed)" >&2
        return 1
    fi
    GH_LATEST_FLAG=(--latest=false)
    echo "  releases/latest is ${out:-none}; this maintenance release is created --latest=false and Step 10.65 checks it stays so."
}

# k2rl_push_base: the approved base, from the release commit (HEAD is
# "chore(release): <tag>" after Step 8.9's commit; else HEAD itself).
k2rl_push_base() {
    if [ "$(git log -1 --format=%s HEAD)" = "chore(release): ${TAG}" ]; then
        git rev-parse HEAD^
    else
        git rev-parse HEAD
    fi
}

# k2rl_push_ref: the ref Step 8.9 pushes HEAD to (for the dry run's words).
k2rl_push_ref() {
    if k2rl_maintenance; then printf 'refs/heads/%s' "$K2_RELEASE_PUSH_BRANCH"; else printf 'main'; fi
}

# k2rl_push: Step 8.9's push of the release commit (HEAD): main on the
# newest line, as always; release/<line> in a maintenance release, made at
# the approved base first when origin has no such branch. A non-fast-forward
# push fails (set -e ends the run before the tag).
k2rl_push() {
    local b rc=0 base
    if ! k2rl_maintenance; then
        git push origin HEAD:main
        return
    fi
    b="$K2_RELEASE_PUSH_BRANCH"
    git ls-remote --exit-code --heads origin "refs/heads/$b" >/dev/null 2>&1 || rc=$?
    if [ "$rc" = 2 ]; then
        base="$(k2rl_push_base)"
        echo "  $b is not on origin yet: making it at the approved base ${base:0:12}"
        git push origin "$base:refs/heads/$b"
    elif [ "$rc" != 0 ]; then
        echo "FATAL: can't ask origin whether $b exists (git ls-remote exit $rc); nothing was pushed or tagged" >&2
        return 1
    fi
    git push origin "HEAD:refs/heads/$b"
}

# k2rl_skip_web: Step 8.6 skips the R2 web publish (K2_SKIP_WEB_PUBLISH=1
# by hand).
k2rl_skip_web() { [ "${K2_SKIP_WEB_PUBLISH:-0}" = 1 ]; }

# k2rl_web_app_only: Step 8.6 uploads only app/<version>/ (a maintenance
# release): the loader and app/current.json stay the newest line's.
k2rl_web_app_only() { k2rl_maintenance; }

# k2rl_latest_unchanged <repo>: Step 10.65 of a maintenance release that
# isn't Latest: releases/latest is still what it was when the run started.
k2rl_latest_unchanged() {
    local repo="$1" now
    now="$(gh api "repos/$repo/releases/latest" --jq .tag_name 2>/dev/null)" || now=""
    if [ "$now" = "$K2_RELEASE_LATEST_BEFORE" ]; then
        echo "  ✓ releases/latest is still ${now:-none} (a maintenance release is not Latest)"
        return 0
    fi
    echo "  ✗ releases/latest is ${now:-none}, but it was ${K2_RELEASE_LATEST_BEFORE:-none} when this maintenance release started. Put it back: gh release edit ${K2_RELEASE_LATEST_BEFORE:-<tag>} -R $repo --latest" >&2
    return 1
}
