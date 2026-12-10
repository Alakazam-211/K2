#!/bin/bash
# reset-unpublished.sh — give a version that was signed under but NEVER
# published its number back (break-glass; admin password).
#
#   sudo bash scripts/k2sign/reset-unpublished.sh <version>
#
# When: a release run was approved and the signer signed files under
# <version> (and maybe registered K2 Compute evidence), then a later step
# failed BEFORE any push, tag, GitHub release or feed (0.47.4, 12-09). The
# signer never signs a version's file with other bytes, so the fixed re-run
# can't sign under that number. This checks, from the network, that the
# version really was never published, prints every check, and only then runs
#   k2sign-admin reset-unpublished <version> --not-published
# which sets aside (never deletes) the version's session, asset registry and
# compute evidence and records the fix in the audit log. Never for a version
# anyone could have downloaded: release a new version instead.
#
# It refuses unless ALL of these hold:
#   1. no tag v<version>: git ls-remote on this checkout's origin and on
#      each name of the release repo (scripts/lib/release-repo.sh) that exists;
#   2. no GitHub release v<version> on each of those repos (gh says
#      "release not found");
#   3. no update feed names <version>: K2's (brand/k2: the k2-feed tag) and
#      releases/latest (installs before 0.46.20), K5's (brand/k5: dl.k5.dev's
#      pointers and its GitHub fallback, the k5-feed tag), each latest.json and
#      daemon-latest.json; and K5's write-once download folder on dl.k5.dev
#      has no v<version>/latest.json. A feed that isn't there (404) names
#      nothing; any other answer (network, 5xx) refuses.
# The checks run as the person who ran sudo (SUDO_USER), never as root (gh's
# login is theirs); only the admin verb runs as root.
#
# Tests only: K2SIGN_TEST_ROOT=<dir> (never as root) uses the test signer under
# <dir>, and K2RU_GH, K2RU_GIT, K2RU_CURL stand in for gh, git and curl.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
TREE="$(cd "$HERE/../.." && pwd)"
die() { printf '\033[1;31mreset-unpublished: refused: %s\033[0m\n' "$*" >&2; exit 3; }
say() { printf '%s\n' "$*"; }

checks_only=0
if [ "${1:-}" = "--checks-only" ]; then checks_only=1; shift; fi
[ $# -eq 1 ] || { echo "usage: sudo bash scripts/k2sign/reset-unpublished.sh <version>" >&2; exit 2; }
V="$1"
[[ "$V" =~ ^(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})$ ]] || { echo "reset-unpublished: bad version: $V" >&2; exit 2; }
TAG="v$V"

TEST_ROOT="${K2SIGN_TEST_ROOT:-}"
if [ -n "$TEST_ROOT" ]; then
    [ "$(/usr/bin/id -u)" != 0 ] || die "test mode (K2SIGN_TEST_ROOT) is refused as root"
    GH="${K2RU_GH:-gh}" GIT="${K2RU_GIT:-git}" CURL="${K2RU_CURL:-curl}"
else
    unset K2RU_GH K2RU_GIT K2RU_CURL
    GH=gh GIT=/usr/bin/git CURL=/usr/bin/curl
fi
ADMIN="$TEST_ROOT/usr/local/libexec/k2sign/k2sign-admin"

# brand_url <brand> <key>: an https URL from brand/<brand>/brand.toml.
brand_url() { sed -n "s#^$2 = \"\\(https://[^\"]*\\)\"\$#\\1#p" "$TREE/brand/$1/brand.toml" | head -1; }

# ── the checks (as the person, never root) ─────────────────────────────────
checks() {
    export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2ru.XXXXXX")" || die "mktemp failed"
    trap 'rm -rf "$work"' EXIT
    # shellcheck source=scripts/lib/release-repo.sh
    source "$TREE/scripts/lib/release-repo.sh" || die "can't read scripts/lib/release-repo.sh"
    [ -n "${K2_RELEASE_REPO_NAMES:-}" ] && [ -n "${K2_RELEASE_REPO_DEFAULT:-}" ] || die "scripts/lib/release-repo.sh names no release repo"
    say "Checking that $TAG was never published (as $(/usr/bin/id -un)):"

    # The release repo, by every name it answers to; GitHub's own name for each.
    local repos=() n full out
    for n in $K2_RELEASE_REPO_NAMES; do
        if full="$("$GH" api "repos/$n" --jq .full_name 2>"$work/err")"; then
            case " ${repos[*]-} " in *" $full "*) say "  repo $n: the same repo as $full" ;; *) repos+=("$full"); say "  repo $n: $full" ;; esac
        elif grep -q "HTTP 404" "$work/err"; then
            [ "$n" != "$K2_RELEASE_REPO_DEFAULT" ] || die "the release repo $n is not on GitHub (gh: $(head -1 "$work/err"))"
            say "  repo $n: no such repo on GitHub (nothing can be published there)"
        else
            die "can't look up repo $n (gh: $(head -1 "$work/err")); is gh logged in? (gh auth status)"
        fi
    done
    [ "${#repos[@]}" -gt 0 ] || die "no release repo found"

    # 1. tags
    out="$("$GIT" -C "$TREE" ls-remote --tags origin "refs/tags/$TAG" 2>"$work/err")" \
        || die "git ls-remote origin failed: $(head -1 "$work/err")"
    [ -z "$out" ] || die "origin has the tag $TAG: $out"
    say "  ok: no tag $TAG on origin ($("$GIT" -C "$TREE" remote get-url origin))"
    for full in "${repos[@]}"; do
        out="$("$GIT" ls-remote --tags "https://github.com/$full.git" "refs/tags/$TAG" 2>"$work/err")" \
            || die "git ls-remote $full failed: $(head -1 "$work/err")"
        [ -z "$out" ] || die "$full has the tag $TAG: $out"
        say "  ok: no tag $TAG on github.com/$full"
    done

    # 2. GitHub releases
    for full in "${repos[@]}"; do
        if "$GH" release view "$TAG" --repo "$full" --json tagName >/dev/null 2>"$work/err"; then
            die "$full has a GitHub release $TAG"
        fi
        grep -qx "release not found" "$work/err" || die "gh release view $TAG --repo $full didn't say 'release not found': $(head -1 "$work/err")"
        say "  ok: no GitHub release $TAG on $full (gh: release not found)"
    done

    # 3. feeds
    local feeds=() f code k5dl names
    for f in "$(brand_url k2 update_feed)" "$(brand_url k2 daemon)" "$(brand_url k5 update_feed)" "$(brand_url k5 daemon)"; do
        [ -n "$f" ] || die "can't read the feed URLs from brand/k2 and brand/k5 brand.toml"
        feeds+=("$f")
    done
    for full in "${repos[@]}"; do
        for n in latest.json daemon-latest.json; do
            feeds+=("https://github.com/$full/releases/latest/download/$n" "https://github.com/$full/releases/download/k5-feed/$n")
        done
    done
    k5dl="$(brand_url k5 downloads)"
    [ -n "$k5dl" ] || die "can't read brand/k5's downloads URL"
    for f in "${feeds[@]}" "$k5dl/$TAG/latest.json"; do
        code="$("$CURL" -sS -L --max-time 30 -o "$work/feed" -w '%{http_code}' "$f" 2>"$work/err")" \
            || die "can't read $f: $(head -1 "$work/err")"
        case "$code" in
            404) say "  ok: $f is not there (404): it names nothing" ;;
            200)
                if ! names="$(/usr/bin/python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1]))
print(d.get("version") if isinstance(d, dict) else "")' "$work/feed" 2>"$work/err")"; then
                    die "$f is not JSON: $(head -1 "$work/err")"
                fi
                [ "$names" != "$V" ] && [ "$names" != "$TAG" ] || die "$f names $V"
                ! grep -qF "/$TAG/" "$work/feed" || die "$f links to $TAG's files"
                [ "$f" != "$k5dl/$TAG/latest.json" ] || die "$f is on dl.k5.dev (K5's write-once download folder has $TAG)"
                say "  ok: $f names ${names:-no version}, not $V"
                ;;
            *) die "$f answered HTTP $code: can't tell what it names" ;;
        esac
    done
    say "All checks passed: $TAG has no tag, no GitHub release and no feed entry."
    say "$SENTINEL"
}

# The checks' last line, and only when every one of them ran and passed: the
# reset needs it, not only an exit status (bash 3.2's set -e misses some
# failures, a failed `source` among them).
SENTINEL="K2SIGN-RESET-CHECKS-PASSED $TAG"
if [ "$checks_only" = 1 ]; then
    checks
    exit 0
fi

if [ -z "$TEST_ROOT" ]; then
    [ "$(/usr/bin/id -u)" = 0 ] || die "run it with sudo: sudo bash scripts/k2sign/reset-unpublished.sh $V"
    [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ] || die "run it with sudo from your own login (SUDO_USER is not set): the checks run as you"
    [ -x "$ADMIN" ] || die "no signer at $ADMIN"
    out="$(/usr/bin/sudo -u "$SUDO_USER" -H /bin/bash "$0" --checks-only "$V")" || { printf '%s\n' "$out"; exit 3; }
else
    out="$(/bin/bash "$0" --checks-only "$V")" || { printf '%s\n' "$out"; exit 3; }
fi
printf '%s\n' "$out" | sed '$d'
[ "$(printf '%s\n' "$out" | tail -1)" = "$SENTINEL" ] || die "the checks did not all run and pass (no '$SENTINEL' line at the end): nothing was reset"
say ""
say "Resetting $V in the signer: $ADMIN reset-unpublished $V --not-published"
"$ADMIN" reset-unpublished "$V" --not-published
