#!/usr/bin/env bash
# brand-env.sh — the brand a Linux release job builds (sourced by
# scripts/ci/build-linux-bins.sh and scripts/ci/build-linux-app.sh).
#
# K2 Compute refuses any K2_* name in a job's --env (env_k2_reserved), so
# scripts/lib/compute-release.sh sends the release's brand as
#   BUILD_BRAND_DIR    brand/<id>, one of this repo's brand folders
#   BUILD_BRAND_TREE   that folder's git tree id at the commit being built
#                      (the signing user reads the same id from GitHub at
#                      the tag: a plan can't name a folder that differs
#                      from the tagged one; scripts/k2sign/k2sign.py)
# and k2_ci_brand_env maps them to K2_BRAND_DIR, which every crate reads
# (crates/k2-brand/build.rs). Neither set: K2_BRAND_DIR as the caller has
# it (a by-hand run), else brand k2, as before.
#
# Sets K2CB_BRAND_ID, K2CB_BRAND_DIR ("" for the default) and K2CB_BRAND_TREE
# ("" when no BUILD_BRAND_TREE was given). Returns non-zero (and says why)
# for a folder that isn't one of ours, a tree that differs, or a
# BUILD_BRAND_DIR beside a different K2_BRAND_DIR.

k2_ci_brand_env() {
    local root="$1" dir have
    K2CB_BRAND_ID="" K2CB_BRAND_DIR="" K2CB_BRAND_TREE=""
    if [ -n "${BUILD_BRAND_TREE:-}" ] && [ -z "${BUILD_BRAND_DIR:-}" ]; then
        echo "FATAL: BUILD_BRAND_TREE without BUILD_BRAND_DIR" >&2; return 1
    fi
    if [ -n "${BUILD_BRAND_DIR:-}" ]; then
        dir="${BUILD_BRAND_DIR%/}"
        case "$dir" in
            brand/[a-z0-9]*) ;;
            *) echo "FATAL: BUILD_BRAND_DIR=$BUILD_BRAND_DIR is not one of this repo's brand folders (brand/<id>)" >&2; return 1 ;;
        esac
        [[ "${dir#brand/}" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [ -f "$root/$dir/brand.toml" ] \
            || { echo "FATAL: BUILD_BRAND_DIR=$BUILD_BRAND_DIR is not one of this repo's brand folders" >&2; return 1; }
        if [ -n "${K2_BRAND_DIR:-}" ] && [ "${K2_BRAND_DIR%/}" != "$dir" ]; then
            echo "FATAL: BUILD_BRAND_DIR=$dir but K2_BRAND_DIR=$K2_BRAND_DIR; pick one" >&2; return 1
        fi
        if [ -n "${BUILD_BRAND_TREE:-}" ]; then
            [[ "$BUILD_BRAND_TREE" =~ ^[0-9a-f]{40}$ ]] || { echo "FATAL: BUILD_BRAND_TREE=$BUILD_BRAND_TREE is not a git tree id" >&2; return 1; }
            have="$(git -C "$root" -c safe.directory='*' rev-parse --verify --quiet "HEAD:$dir" 2>/dev/null)" \
                || have="$(python3 -I "$root/scripts/lib/git-tree-hash.py" "$root/$dir")" \
                || { echo "FATAL: can't read $dir's tree id" >&2; return 1; }
            [ "$have" = "$BUILD_BRAND_TREE" ] \
                || { echo "FATAL: $dir here is tree $have, the plan names $BUILD_BRAND_TREE: not the tagged brand folder" >&2; return 1; }
            K2CB_BRAND_TREE="$have"
        fi
        export K2_BRAND_DIR="$dir"
        K2CB_BRAND_DIR="$dir"
    elif [ -n "${K2_BRAND_DIR:-}" ]; then
        K2CB_BRAND_DIR="${K2_BRAND_DIR%/}"
    fi
    local toml="$root/${K2CB_BRAND_DIR:-brand/k2}/brand.toml"
    case "$K2CB_BRAND_DIR" in /*) toml="$K2CB_BRAND_DIR/brand.toml" ;; esac
    K2CB_BRAND_ID="$(python3 -I - "$toml" <<'PY'
import re, sys
try:
    text = open(sys.argv[1]).read()
except OSError as e:
    sys.exit("FATAL: can't read %s (%s)" % (sys.argv[1], e.strerror))
ids = re.findall(r'^id\s*=\s*"([^"]*)"\s*$', text, re.M)
if len(ids) != 1 or not re.fullmatch(r"[a-z][a-z0-9-]{1,16}", ids[0]):
    sys.exit("FATAL: %s has no single id = \"<brand>\" line" % sys.argv[1])
print(ids[0])
PY
)" || return 1
    if [ -n "$K2CB_BRAND_DIR" ] && [ "$K2CB_BRAND_ID" != "$(basename "$K2CB_BRAND_DIR")" ]; then
        echo "FATAL: $K2CB_BRAND_DIR/brand.toml says id $K2CB_BRAND_ID, not $(basename "$K2CB_BRAND_DIR")" >&2; return 1
    fi
    return 0
}
