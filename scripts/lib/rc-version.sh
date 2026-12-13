# shellcheck shell=bash
# rc-version.sh — release-candidate versions for the release tooling
# (0.47.5). Sourced by release.sh and the release scripts; bash 3.2-safe;
# sets no shell options.
#
# A release is x.y.z, or a release candidate x.y.z-rc.N (N = 1, 2, ...;
# nothing else: no beta, no alpha, no fourth part). An rc rehearses a full
# signed release (every OS, the update from the previous release) under its
# own tag before the real version number is spent. Order is SemVer's:
#   0.47.4 < 0.47.5-rc.1 < 0.47.5-rc.2 < 0.47.5
# The rules an rc keeps (release.sh, k2rc_release_preflight below):
#   - it is ALWAYS held (K2_RELEASE_HOLD=1 whatever is set; =0 is refused),
#     a GitHub prerelease, never Latest, and moves no stable feed, dl
#     pointer or web manifest; release-promote.sh, k2-feed.sh and k5-feed.sh's
#     stable verbs (dl, github, complete) refuse it;
#   - the ONE feed it moves is K5's beta feed, the k5-beta-feed tag
#     (k5-feed.sh beta, release.sh Step 10.8 once the run is green;
#     K2_BETA_FEED=0 skips it): installs with "Get beta updates" on get it;
#   - it carries no successor note (K2_SUCCESSOR_JSON is refused);
#   - testers can also point a test install at the rc tag's own latest.json.
# Tests: tests/release/rc-version.sh.

K2RC_RE='^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$'
K2RC_RC_RE='^[0-9]+\.[0-9]+\.[0-9]+-rc\.[1-9][0-9]*$'

# k2rc_valid <v>: x.y.z or x.y.z-rc.N (no v prefix).
k2rc_valid() { [[ "${1:-}" =~ $K2RC_RE ]]; }

# k2rc_is_rc <v>: x.y.z-rc.N.
k2rc_is_rc() { [[ "${1:-}" =~ $K2RC_RC_RE ]]; }

# k2rc_core <v>: x.y.z (the rc part dropped).
k2rc_core() { printf '%s\n' "${1%%-*}"; }

# k2rc_deb <v>: the Debian/RPM form (a tilde sorts below the release):
# 0.47.5-rc.1 -> 0.47.5~rc.1; x.y.z unchanged.
k2rc_deb() {
    if k2rc_is_rc "$1"; then printf '%s~%s\n' "${1%%-*}" "${1#*-}"; else printf '%s\n' "$1"; fi
}

# k2rc_arch <v>: the Arch pkgver form (no '-' allowed; letters after the
# number sort below the release in vercmp): 0.47.5-rc.1 -> 0.47.5rc1.
k2rc_arch() {
    if k2rc_is_rc "$1"; then printf '%src%s\n' "${1%%-*}" "${1##*.}"; else printf '%s\n' "$1"; fi
}

# k2rc_release_preflight <v>: release.sh's rules for an rc (above), before
# anything is spent. Exports K2_RELEASE_HOLD=1 for an rc. Nothing for x.y.z.
k2rc_release_preflight() {
    local v="$1"
    k2rc_is_rc "$v" || return 0
    if [ "${K2_RELEASE_HOLD:-}" = 0 ]; then
        echo "FATAL: $v is a release candidate: it is always held (K2_RELEASE_HOLD=1); K2_RELEASE_HOLD=0 is refused. Release $(k2rc_core "$v") itself to publish." >&2
        return 1
    fi
    if [ -n "${K2_SUCCESSOR_JSON:-}" ]; then
        echo "FATAL: $v is a release candidate: it carries no successor note (unset K2_SUCCESSOR_JSON; the note is for $(k2rc_core "$v") and later real releases)" >&2
        return 1
    fi
    if [ "${K2_WEB_MANIFEST_K5:-0}" = 1 ]; then
        echo "FATAL: $v is a release candidate: it signs no web manifest (unset K2_WEB_MANIFEST_K5; the relays' web client follows real releases only)" >&2
        return 1
    fi
    if [ "${K2_RELEASE_MAKE_LATEST:-}" = 1 ]; then
        echo "FATAL: $v is a release candidate: it is never Latest (unset K2_RELEASE_MAKE_LATEST)" >&2
        return 1
    fi
    K2_RELEASE_HOLD=1
    export K2_RELEASE_HOLD
    echo ""
    echo "  ════════════════════════════════════════════════════════════════════"
    echo "  TEST RELEASE (release candidate) $v: held (K2_RELEASE_HOLD=1), a GitHub prerelease,"
    echo "    never Latest. It moves ONLY the beta feed (k5-beta-feed: installs with Get beta updates on;"
    echo "    K2_BETA_FEED=0 skips it); no stable feed, dl pointer, web manifest or successor note moves."
    echo "    promote refuses it."
    echo "  ════════════════════════════════════════════════════════════════════"
}
