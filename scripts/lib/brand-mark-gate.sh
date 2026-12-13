#!/usr/bin/env bash
# brand-mark-gate.sh — the release's brand mark gate (0.47.3).
#
# Every 0.47.0–0.47.2 Linux binary shipped K5_BRAND_MARK=k2 (the Linux
# builds never set the brand) while every Mac binary was k5. From 0.47.3 a
# release stops, before anything is signed or uploaded, when any binary it
# ships carries another brand's mark (or none where one belongs): the Mac
# apps and their nested helpers, the standalone macOS daemons and k2-node,
# and every Linux k2-daemon, k5-cli, k2-node, k2-app-engine and
# k2-root-helper. It fails; it never warns.
#
# Sourced (release.sh, sign-daemon.sh, sign-root-helper.sh, sign-k2-node.sh,
# sign-app-engine.sh); sets no shell options. The bytes are read by
# scripts/brand/check-brand-mark.py (nothing is run).
#
#   k2bm_brand_id [<brand dir>]     the id in <dir>/brand.toml (default
#                                   K2_BRAND_DIR, else brand/k2), the way
#                                   crates/k2-brand reads the folder
#   k2bm_applies <version> <brand>  0 = the gate applies: every brand but
#                                   k2, and every release of 0.47.0 and up.
#                                   K2's own releases below 0.47.0 predate a
#                                   mark on every binary (re-signing one of
#                                   them by hand still works)
#   k2bm_release_brand <version>    prints the brand this release's
#                                   binaries must carry, or nothing when the
#                                   gate doesn't apply; non-zero (and why)
#                                   for brand k2 at 0.47.0 or above (K5's
#                                   releases are built with
#                                   K2_BRAND_DIR=brand/k5)
#   k2bm_check <brand> <what> <file>...       each file carries <brand> alone
#   k2bm_check_tree <brand> <what> <dir>...   every marked program in each
#                                             folder is <brand> (a package)
#   k2bm_check_app <brand> <what> <X.app>...  every program the app ships
#                                   (its executable, Contents/MacOS, each
#                                   helper's) carries <brand>, but the ones
#                                   named unmarked (frpc, k2-export,
#                                   k2-deckrender, k2-scenerender) by name
#   k2bm_release_gate <brand> <app dir>... -- <file>...
#                                   release.sh's staging gate: the apps
#                                   (k2bm_check_app), the files one by one
#
# Refusals end with "NOT SIGNED, NOT UPLOADED" and the files' names.

K2BM_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
K2BM_ROOT="$(cd "$K2BM_LIB_DIR/../.." && pwd)"
K2BM_CHECK="$K2BM_ROOT/scripts/brand/check-brand-mark.py"
# The first release whose every binary must carry the release brand's mark:
# the K5 releases (scripts/k2-feed.sh K2_OTHER_PRODUCT_FROM).
K2BM_FROM="0.47.0"

k2bm_brand_id() {
    local dir="${1:-${K2_BRAND_DIR:-brand/k2}}"
    dir="${dir%/}"
    case "$dir" in /*) ;; *) dir="$K2BM_ROOT/$dir" ;; esac
    [ -f "$dir/brand.toml" ] || { echo "brand-mark gate: no brand.toml in $dir" >&2; return 1; }
    python3 -I - "$dir/brand.toml" <<'PY'
import re, sys
ids = re.findall(r'^id\s*=\s*"([^"]*)"\s*$', open(sys.argv[1]).read(), re.M)
if len(ids) != 1 or not re.fullmatch(r"[a-z][a-z0-9-]{1,16}", ids[0]):
    sys.exit("brand-mark gate: %s has no single id = \"<brand>\" line" % sys.argv[1])
print(ids[0])
PY
}

# 0 = <a> >= <b> (x.y.z; a release candidate x.y.z-rc.N counts as its
# x.y.z here: the brand is the release line's, and 0.47.0-rc.1 is K5's).
k2bm_ver_ge() {
    python3 -I -c 'import sys; t = lambda s: tuple(int(x) for x in s.split("-")[0].split(".")); sys.exit(0 if t(sys.argv[1]) >= t(sys.argv[2]) else 1)' "$1" "$2"
}

k2bm_applies() {
    local version="${1#v}" brand="$2"
    [ "$brand" != k2 ] && return 0
    k2bm_ver_ge "$version" "$K2BM_FROM"
}

k2bm_release_brand() {
    local version="${1#v}" brand
    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] || { echo "brand-mark gate: '$1' is not a version" >&2; return 1; }
    brand="$(k2bm_brand_id)" || return 1
    if [ "$brand" = k2 ] && k2bm_ver_ge "$version" "$K2BM_FROM"; then
        echo "brand-mark gate: $version is K5 ($K2BM_FROM and above), but this run's brand is k2: run it with K2_BRAND_DIR=brand/k5 (NOT SIGNED, NOT UPLOADED)" >&2
        return 1
    fi
    k2bm_applies "$version" "$brand" || return 0
    printf '%s\n' "$brand"
}

k2bm_check() {
    local brand="$1" what="$2"
    shift 2
    [ $# -gt 0 ] || { echo "brand-mark gate: $what: no files to check" >&2; return 1; }
    if ! python3 -I "$K2BM_CHECK" --brand "$brand" "$@"; then
        echo "brand-mark gate: $what: not every binary carries K5_BRAND_MARK=$brand (above): NOT SIGNED, NOT UPLOADED" >&2
        return 1
    fi
}

k2bm_check_tree() {
    local brand="$1" what="$2" d
    shift 2
    [ $# -gt 0 ] || { echo "brand-mark gate: $what: no folders to check" >&2; return 1; }
    local -a args=()
    for d in "$@"; do args+=(--tree "$d"); done
    if ! python3 -I "$K2BM_CHECK" --brand "$brand" "${args[@]}"; then
        echo "brand-mark gate: $what: a program inside carries another brand's mark (above): NOT SIGNED, NOT UPLOADED" >&2
        return 1
    fi
}

k2bm_check_app() {
    local brand="$1" what="$2" d
    shift 2
    [ $# -gt 0 ] || { echo "brand-mark gate: $what: no app to check" >&2; return 1; }
    local -a args=()
    for d in "$@"; do args+=(--app "$d"); done
    if ! python3 -I "$K2BM_CHECK" --brand "$brand" "${args[@]}"; then
        echo "brand-mark gate: $what: a program it ships is not brand $brand (above): NOT SIGNED, NOT UPLOADED" >&2
        return 1
    fi
}

k2bm_release_gate() {
    local brand="$1"
    shift
    local -a apps=() files=()
    while [ $# -gt 0 ] && [ "$1" != -- ]; do apps+=("$1"); shift; done
    [ "${1:-}" = -- ] && shift
    files=("$@")
    [ "${#apps[@]}" -gt 0 ] || [ "${#files[@]}" -gt 0 ] || { echo "brand-mark gate: nothing to check" >&2; return 1; }
    local rc=0
    if [ "${#apps[@]}" -gt 0 ]; then
        k2bm_check_app "$brand" "the Mac app" "${apps[@]}" || rc=1
    fi
    if [ "${#files[@]}" -gt 0 ]; then
        k2bm_check "$brand" "the standalone binaries" "${files[@]}" || rc=1
    fi
    return "$rc"
}
