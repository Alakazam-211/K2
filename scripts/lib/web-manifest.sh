#!/usr/bin/env bash
# web-manifest.sh — a brand's web client for the relays (k2-connect PR #86),
# sourced by release.sh (Step 8.65, K2_WEB_MANIFEST_K5=1). Sets no shell options.
#
#   k2wm_build <brand> <version> <out>
#       <out>/tree/app/<version>/   the brand's web client (vite build of
#                                   vite.config.web.ts with K2_BRAND_DIR=brand/<brand>)
#       <out>/tree/loader/          the loader, loader.js inlined, favicons
#       <out>/manifest.json (the name the relays fetch)
#                                   the manifest (scripts/web-bundle-manifest.py
#                                   make; serial from the version), for the
#                                   signer: k2u_sign u2 <it> web-bundle-manifest-<brand>.json (the asset name the approval names)
#
# The brand build rewrites src/renderer/lib/brand.generated.ts (the vite
# plugin writes this build's brand into it); the checkout's copy is put back
# afterwards, and the step fails if it isn't byte for byte what it was (the
# release commit at Step 8.9 must not carry another brand's names).
#
# A resumed run whose manifest is already there (with its .sig2) keeps it:
# the signer keeps one sha per asset per version, so a rebuilt tree with
# other bytes could never be signed again under this version.

K2WM_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
K2WM_ROOT="$(cd "$K2WM_LIB_DIR/../.." && pwd)"

k2wm_fail() { printf '[web-manifest] ERROR: %s\n' "$*" >&2; return 1; }

k2wm_build() {
    local brand="$1" version="$2" out="$3" gen keep serial rc=0 asset
    case "$brand" in k2|k5|k5-preview) ;; *) k2wm_fail "brand must be k2, k5 or k5-preview (got '$brand')"; return 1 ;; esac
    # x.y.z only: a release candidate (x.y.z-rc.N) never moves the relays' web client.
    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { k2wm_fail "bad version '$version' (x.y.z; a release candidate signs no web manifest)"; return 1; }
    [ -n "$out" ] || { k2wm_fail "no out dir"; return 1; }
    asset=manifest.json
    if [ -s "$out/$asset" ] && [ -s "$out/$asset.sig2" ]; then
        printf '[web-manifest] %s already built and signed (a resumed run): kept\n' "$out/$asset" >&2
        return 0
    fi
    [ -f "$K2WM_ROOT/brand/$brand/brand.toml" ] || { k2wm_fail "no brand/$brand/brand.toml"; return 1; }
    serial="$(python3 -I "$K2WM_ROOT/scripts/web-bundle-manifest.py" serial "$version")" || return 1
    rm -rf "$out"
    mkdir -p "$out/tree/app" || return 1
    gen="$K2WM_ROOT/src/renderer/lib/brand.generated.ts"
    keep="$out/brand.generated.ts.keep"
    cp -p "$gen" "$keep" || { k2wm_fail "could not keep a copy of $gen"; return 1; }
    ( cd "$K2WM_ROOT" && K2_BRAND_DIR="brand/$brand" bun run vite:build:web --outDir "$out/tree/app/$version" --emptyOutDir ) || rc=$?
    cp -p "$keep" "$gen" && cmp -s "$keep" "$gen" || { k2wm_fail "could not put $gen back (copy kept at $keep)"; return 1; }
    rm -f "$keep"
    [ "$rc" = 0 ] || { k2wm_fail "the $brand web build failed (exit $rc)"; return 1; }
    [ -f "$out/tree/app/$version/index.html" ] || { k2wm_fail "the $brand web build wrote no app/$version/index.html"; return 1; }
    python3 -I "$K2WM_ROOT/scripts/web-bundle-manifest.py" loader "$K2WM_ROOT" "$out/tree" || return 1
    python3 -I "$K2WM_ROOT/scripts/web-bundle-manifest.py" make "$out/tree" --brand "$brand" --serial "$serial" \
        --release "$version" > "$out/$asset.tmp" || { rm -f "$out/$asset.tmp"; return 1; }
    mv "$out/$asset.tmp" "$out/$asset" || return 1
    printf '[web-manifest] %s: brand %s, release %s, serial %s, %s files\n' "$out/$asset" "$brand" "$version" "$serial" \
        "$(python3 -I -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["files"]))' "$out/$asset")" >&2
}
