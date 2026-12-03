# shellcheck shell=bash
# linux-names.sh — the Linux app packages' file names for the brand being
# built (0.47.0: K5's Linux packages; E3). Sourced by the Linux build and
# check scripts (scripts/ci/build-linux-app.sh, packaging/arch/
# build-release-pkg.sh, scripts/arch-release-asset.sh, scripts/linux-sums.sh,
# scripts/lib/linux-sums-step.sh) and the workflows; bash 3.2-safe; sets no
# shell options.
#
#   k2ln_load <version>
#       Sets, for the brand in K2_BRAND_DIR (else brand/k2):
#         K2LN_DEB       K2_<v>_amd64.deb             (tauri build: the product)
#         K2LN_RPM       K2-<v>-1.x86_64.rpm
#         K2LN_APPIMAGE  K2_<v>_amd64.AppImage
#         K2LN_ARCH      k2-<v>-x86_64.pkg.tar.zst    (the command: its pkgname)
#         K2LN_BRAND_ID  k2
#       The same rule as crates/k2-client brand::linux_package_asset (the
#       app's own updater) and scripts/lib/release-names.sh (a space in the
#       product becomes ".", as GitHub names an upload). Brand k2 (no
#       K2_BRAND_DIR, or brand/k2) reads nothing: its names are K2's,
#       exactly as every release has published them. Another brand's file is
#       read with python3's tomllib (3.11+) or, failing that, bun and
#       scripts/brand-values.mjs; neither is a FATAL, never a guess.

_K2LN_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

k2ln_load() {
    local v="$1" dir out product="" cli="" id="" line
    [ -n "$v" ] || { echo "FATAL: k2ln_load <version>" >&2; return 1; }
    dir="${K2_BRAND_DIR:-brand/k2}"
    case "$dir" in /*) ;; *) dir="$_K2LN_ROOT/$dir" ;; esac
    if [ "$(cd "$dir" 2>/dev/null && pwd -P)" = "$(cd "$_K2LN_ROOT/brand/k2" && pwd -P)" ]; then
        product=K2 cli=k2 id=k2
    else
        [ -f "$dir/brand.toml" ] || { echo "FATAL: no brand file at $dir/brand.toml (K2_BRAND_DIR)" >&2; return 1; }
        if python3 -c 'import tomllib' >/dev/null 2>&1; then
            out="$(python3 -I -c '
import sys, tomllib
d = tomllib.load(open(sys.argv[1], "rb"))
b = tomllib.load(open(sys.argv[2], "rb"))
def get(t, k):
    v = d.get(t, {}).get(k) or b.get(t, {}).get(k)
    if not isinstance(v, str) or not v:
        sys.exit("[%s] %s is missing" % (t, k))
    return v
print("id=" + d["id"]); print("product=" + get("names", "product")); print("cli=" + get("cli", "name"))
' "$dir/brand.toml" "$_K2LN_ROOT/brand/k2/brand.toml")" \
                || { echo "FATAL: the brand file $dir/brand.toml can't be read (above)" >&2; return 1; }
        elif command -v bun >/dev/null 2>&1; then
            out="$(cd "$_K2LN_ROOT" && K2_BRAND_DIR="$dir" bun scripts/brand-values.mjs shell | sed -n "s/^BRAND_ID='\(.*\)'$/id=\1/p; s/^BRAND_PRODUCT='\(.*\)'$/product=\1/p; s/^BRAND_CLI='\(.*\)'$/cli=\1/p")" \
                || { echo "FATAL: the brand file $dir/brand.toml can't be read (above)" >&2; return 1; }
        else
            echo "FATAL: reading $dir/brand.toml needs python3 3.11+ (tomllib) or bun" >&2
            return 1
        fi
        while IFS= read -r line; do
            case "$line" in
                id=*) id="${line#id=}" ;;
                product=*) product="${line#product=}" ;;
                cli=*) cli="${line#cli=}" ;;
            esac
        done <<< "$out"
    fi
    [ -n "$id" ] && [ -n "$product" ] && [ -n "$cli" ] || { echo "FATAL: the brand in $dir has no id, product or command name" >&2; return 1; }
    case "$product" in *[!A-Za-z0-9\ ._-]*|[!A-Za-z0-9]*) echo "FATAL: the product name '$product' can't name a package file" >&2; return 1 ;; esac
    case "$cli" in *[!a-z0-9]*|"") echo "FATAL: the command name '$cli' can't name a package" >&2; return 1 ;; esac
    local stem="${product// /.}"
    K2LN_BRAND_ID="$id"
    K2LN_DEB="${stem}_${v}_amd64.deb"
    K2LN_RPM="${stem}-${v}-1.x86_64.rpm"
    K2LN_APPIMAGE="${stem}_${v}_amd64.AppImage"
    K2LN_ARCH="${cli}-${v}-x86_64.pkg.tar.zst"
}
