#!/usr/bin/env bash
# build-linux-app.sh — the Linux desktop app bundles (x86_64 deb, rpm,
# AppImage), built in the current checkout. The same steps app-linux.yml
# runs, as one script a K2 Compute node runs for release.sh
# (plan-ci-release-on-k2-compute-v1 §2 job L3).
#
#   scripts/ci/build-linux-app.sh [--out DIR]
#
# Writes into DIR (default dist/), named for the brand in K2_BRAND_DIR
# (scripts/lib/linux-names.sh; brand k2's, as always):
#   K2_<v>_amd64.deb  K2-<v>-1.x86_64.rpm  K2_<v>_amd64.AppImage
# For another brand (0.47.0: K5_<v>_amd64.deb …) the app is built as that
# brand: every crate reads K2_BRAND_DIR, `tauri build` gets the brand's
# overlay (scripts/brand-values.mjs tauri: name, ids, feed, icons) and the
# deb/rpm relations (packaging/linux-brand.py tauri-linux: K5's packages
# provide, replace and conflict K2's).
#   app-linux.sums    "<sha256>  <name>" lines (the SHA256SUMS lines)
#   build-info.json   version, commit, tree, toolchain, every file's hash
#
# The AppImage is over 100 MB: fetch it with `k2 compute fetch
# --over-relay` (the relay cap, G1). Unsigned; nothing here signs.
# Needs the GTK/WebKit dev packages (G6; the node's owner approves them:
# sudo k2-node packages allow …) and bun. Never reads ~/.k2.
set -euo pipefail

OUT="dist"
while [ $# -gt 0 ]; do
    case "$1" in
        --out) OUT="${2:-}"; shift 2 ;;
        *) echo "usage: scripts/ci/build-linux-app.sh [--out DIR]" >&2; exit 2 ;;
    esac
done
[ -n "$OUT" ] || { echo "usage: scripts/ci/build-linux-app.sh [--out DIR]" >&2; exit 2; }

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

# The checkout's commit/tree. A compute job's checkout belongs to the node
# user, so plain git refuses it ("dubious ownership"); safe.directory for
# this one call. No git at all → what the submitter said (BUILD_COMMIT /
# BUILD_TREE); the signed receipt stays the authority either way.
k2_ci_rev() {
    git -c safe.directory='*' rev-parse "$1" 2>/dev/null || printf '%s\n' "$2"
}
if [ "$(uname -s)" != "Linux" ] || [ "$(uname -m)" != "x86_64" ]; then
    echo "FATAL: the Linux app bundles build on x86_64 Linux (this is $(uname -s) $(uname -m))" >&2
    exit 1
fi
for tool in bun cargo pkg-config; do
    command -v "$tool" >/dev/null || { echo "FATAL: $tool is not installed (--needs bun@1.2,rust@<rust-toolchain.toml channel>,sys:pkg-config)" >&2; exit 1; }
done
pkg-config --exists webkit2gtk-4.1 || { echo "FATAL: webkit2gtk-4.1 dev package missing (sys:libwebkit2gtk-4.1-dev; owner: sudo k2-node packages allow …)" >&2; exit 1; }

# The partner zone list (cross-brand sign-in, 0.46.20). A release job gets
# it as the vault secret VITE_K2_SERVED_ZONES (Vite bakes it into the app);
# its plan carries only the release Mac's sha256 of it
# (BUILD_SERVED_ZONES_SHA256), never the value. With that hash, the value
# must be here and match; it is never printed. Without one (a by-hand or
# shadow build) the app is built with whatever the env holds.
k2_zones_sha256() {
    VITE_K2_SERVED_ZONES="${VITE_K2_SERVED_ZONES:-}" python3 -c 'import hashlib, os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())'
}
SERVED_ZONES_SHA256=""
if [ -n "${BUILD_SERVED_ZONES_SHA256:-}" ]; then
    if [ -z "${VITE_K2_SERVED_ZONES:-}" ]; then
        echo "FATAL: the plan names a partner zone list (BUILD_SERVED_ZONES_SHA256) but the job has no VITE_K2_SERVED_ZONES secret (a person grants it: k2 vault grant <name> --to compute:<ws>/<node> --as env --env-name VITE_K2_SERVED_ZONES)" >&2
        exit 1
    fi
    SERVED_ZONES_SHA256="$(k2_zones_sha256)"
    if [ "$SERVED_ZONES_SHA256" != "$BUILD_SERVED_ZONES_SHA256" ]; then
        echo "FATAL: the vault's VITE_K2_SERVED_ZONES is not the release Mac's (their sha256 differ); update the vault entry, then build again" >&2
        exit 1
    fi
elif [ -n "${VITE_K2_SERVED_ZONES:-}" ]; then
    SERVED_ZONES_SHA256="$(k2_zones_sha256)"
fi

VERSION="$(python3 -c "import json; print(json.load(open('src-tauri/tauri.conf.json'))['version'])")"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
B="$TARGET_DIR/release/bundle"
rm -rf "$B/deb" "$B/rpm" "$B/appimage"
# A tenant-slot job's folders carry an inherited ACL that gives "other" no
# access (k2-node jobpool: d:o::---), so every file tauri put in the AppDir
# was 0660/0770 and appimagetool refused the AppDir ("found 3 ERROR(S)":
# the AppDir, the .desktop file and the icon; 0.47.4 L3 on k2n8). The
# bundle folder takes no inherited ACL, and new files get 0644/0755: an
# AppImage is run by people other than the one who built it.
umask 022
mkdir -p "$B"
if command -v setfacl >/dev/null 2>&1; then
    setfacl -R -k "$B"
fi
# The brand a release job builds (scripts/lib/compute-release.sh passes it
# as BUILD_BRAND_DIR, with its tree id BUILD_BRAND_TREE: K2_* names are
# refused in a job's env). Only one of this repo's own brand folders, the
# one at this commit (scripts/ci/brand-env.sh, shared with build-linux-bins.sh).
# shellcheck source=scripts/ci/brand-env.sh
source "$ROOT/scripts/ci/brand-env.sh"
k2_ci_brand_env "$ROOT" || exit 1
# The brand's package names, and its build overlay (none for brand k2).
# shellcheck source=scripts/lib/linux-names.sh
source "$ROOT/scripts/lib/linux-names.sh"
k2ln_load "$VERSION"
TAURI_BRAND_ARGS=()
# The GUI program in the packages: brand k2's `k2` (the cargo binary, as
# always); another brand's [package] gui_binary (linux-brand.py tauri-linux
# sets mainBinaryName; src-tauri/build.rs gives the package updater the same).
GUI_BIN=k2
if [ "$K2LN_BRAND_ID" != k2 ]; then
    export K2_BRAND_DIR="${K2_BRAND_DIR}"
    mkdir -p "$TARGET_DIR/brand"
    bun scripts/brand-values.mjs tauri --out "$ROOT/$TARGET_DIR/brand/tauri.brand.json" >/dev/null
    python3 -I packaging/linux-brand.py tauri-linux > "$ROOT/$TARGET_DIR/brand/tauri.linux.json"
    GUI_BIN="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["mainBinaryName"])' "$ROOT/$TARGET_DIR/brand/tauri.linux.json")"
    BRAND_MAINTAINER="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["bundle"]["publisher"])' "$ROOT/$TARGET_DIR/brand/tauri.linux.json")"
    BRAND_PRODUCT="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["productName"])' "$ROOT/$TARGET_DIR/brand/tauri.brand.json")"
    # The Linux file last again: the brand overlay's app.windows (a JSON
    # merge patch replaces arrays whole) would otherwise undo Linux's
    # frameless window (decorations false, our own title bar), which every
    # K2 Linux build has.
    TAURI_BRAND_ARGS=(--config "$ROOT/$TARGET_DIR/brand/tauri.brand.json" --config "$ROOT/$TARGET_DIR/brand/tauri.linux.json"
        --config "$ROOT/src-tauri/tauri.linux.conf.json")
    echo "Brand $K2LN_BRAND_ID: $K2LN_DEB, $K2LN_RPM, $K2LN_APPIMAGE"
fi

bun install --frozen-lockfile
# The same path mappings as every Linux builder (GitHub's app-linux.yml too).
# shellcheck source=scripts/ci/repro-build-env.sh
source "$ROOT/scripts/ci/repro-build-env.sh"
# shellcheck source=scripts/lib/build-paths.sh
source "$ROOT/scripts/lib/build-paths.sh"
k2_repro_build_env "$ROOT"
# k2-node sets CI=1 for every job; `tauri build` accepts only true/false
# for CI and fails at once on 1 (0.46.5 shadow: L3 failed in 3 s).
export CI=true
# The DeepFilterNet3 weights (noise removal; beforeBuildCommand stages them
# too): first, so a failed download or checksum stops the job here.
"$ROOT/scripts/fetch-dfn3.sh"
# linuxdeploy without FUSE (job users have no /dev/fuse).
# tauri prints only "failed to run linuxdeploy" when the AppImage step fails
# (0.47.4 L3, a tenant-slot job: the deb and rpm were built, then that one
# line). With the deb and rpm in place, the AppImage alone runs once more
# with --verbose: linuxdeploy's own output lands in this log, and a one-off
# failure clears. Anything else (the app build, deb or rpm) fails here.
# (Before that: tauri and linuxdeploy copy icons and resources keeping
# their mode, and some come from this job's checkout, build cache or temp
# folder, all made 0660/0770 under the same inherited ACL. After the bundle
# folder alone dropped it, the 128px icon was still 0660 (0.47.4 L3 proofs
# 2a4380fa, e22b5c4b). So every folder of this job's own drops the
# inherited ACL, and its own files get read, and folders enter, for all.
# The job's top folders themselves are left as the node made them.)
for d in "$ROOT" "$TARGET_DIR" "${TMPDIR:-}" "${HOME:-}"; do
    [ -n "$d" ] && [ -d "$d" ] && [ "$(stat -c %u "$d")" = "$(id -u)" ] || continue
    if command -v setfacl >/dev/null 2>&1; then
        find "$d" -mindepth 1 \( -path "$ROOT/.git" -o -path "$ROOT/node_modules" \) -prune -o \
            -type d -user "$(id -u)" -exec setfacl -k {} +
    fi
    find "$d" -mindepth 1 \( -path "$ROOT/.git" -o -path "$ROOT/node_modules" \) -prune -o \
        ! -type l -user "$(id -u)" ! -perm -o+r -exec chmod a+rX {} +
done
# The checkout itself isn't this job's (the node owns it), so the loop
# above skips it, and its icons are 0660 under the same ACL: tauri and
# linuxdeploy copy the 128px icon keeping that mode, and appimagetool
# refused it (proof 5810e403). Each icon tauri can bundle gets a copy of
# this job's own, made readable, renamed over it (same bytes).
while IFS= read -r -d '' f; do
    cp -- "$f" "$f.k2-readable" && chmod 0644 "$f.k2-readable" && mv -f -- "$f.k2-readable" "$f"
done < <(find "$ROOT/src-tauri/icons" "$ROOT/brand" -type f \( -name '*.png' -o -name '*.svg' -o -name '*.ico' -o -name '*.icns' \) ! -perm -o+r -print0 2>/dev/null)
tauri_rc=0
APPIMAGE_EXTRACT_AND_RUN=1 bunx tauri build --bundles deb,rpm,appimage ${TAURI_BRAND_ARGS[@]+"${TAURI_BRAND_ARGS[@]}"} || tauri_rc=$?
if [ "$tauri_rc" != 0 ]; then
    if [ -f "$B/deb/${K2LN_DEB}" ] && [ -f "$B/rpm/${K2LN_RPM}" ] && [ ! -f "$B/appimage/${K2LN_APPIMAGE}" ]; then
        echo "build-linux-app: the AppImage bundle failed (tauri exit $tauri_rc); once more, verbose (linuxdeploy's own output):"
        APPIMAGE_EXTRACT_AND_RUN=1 bunx tauri bundle --verbose --bundles appimage ${TAURI_BRAND_ARGS[@]+"${TAURI_BRAND_ARGS[@]}"} \
            || { echo "FATAL: the AppImage bundle failed twice (linuxdeploy's output above)" >&2; exit 1; }
    else
        echo "FATAL: tauri build failed (exit $tauri_rc)" >&2
        exit "$tauri_rc"
    fi
fi
# A release candidate x.y.z-rc.N (scripts/lib/rc-version.sh): tauri writes
# the deb's Version as it is, which dpkg reads as x.y.z with Debian revision
# "rc.N", ABOVE x.y.z; Debian's form x.y.z~rc.N sorts below it, so the
# release installs over the rc. The file name keeps the version. (The rpm:
# this tauri's bundler writes Version x.y.z-rc.N, which rpm also sorts above
# x.y.z; tauri-bundler 2.10.5 writes x.y.z~rc.N. Until then an rc rpm moves
# to the release with rpm -U --oldpackage.)
case "$VERSION" in
    *-rc.*)
        python3 -I "$ROOT/scripts/lib/deb-set-version.py" "$B/deb/${K2LN_DEB}" "$VERSION" "${VERSION%%-*}~${VERSION#*-}" \
            || { echo "FATAL: the deb's Version could not be set to the release-candidate form (above)" >&2; exit 1; }
        ;;
esac
# The bundles are compressed, so the check reads the app binary they all
# carry: no file holds this node's home or the job user's name.
k2_assert_no_build_paths "$TARGET_DIR/release/$GUI_BIN"
# The deb carries them (every bundle takes the same resources).
DEB_LIST="$(dpkg-deb -c "$B/deb/${K2LN_DEB}")"
# Another brand's deb, rpm and AppImage carry nothing of K2's own naming,
# and the same names in all three: the program /usr/bin/<gui_binary>
# (never /usr/bin/k2, never the brand's command's name: linux-brand.py
# refuses that), its icons <gui_binary>.png, the desktop file
# <product>.desktop with Name=<product>, Exec=<gui_binary>,
# Icon=<gui_binary>, no K2 metainfo; and the deb's Maintainer is the
# brand's company and support address. Its Provides/Replaces/Conflicts
# stay (linux-brand.py tauri-linux). Each package is unpacked into a folder
# and read there (no pipe into grep -q: under pipefail that fails at random).
brand_pkg_check() { # <what> <unpacked root>
    local what="$1" r="$2" f n desk
    [ -f "$r/usr/bin/$GUI_BIN" ] && [ ! -L "$r/usr/bin/$GUI_BIN" ] \
        || { echo "FATAL: the ${BRAND_PRODUCT} $what has no /usr/bin/${GUI_BIN}" >&2; ls -la "$r/usr/bin" >&2; return 1; }
    if [ -e "$r/usr/bin/k2" ] || [ -L "$r/usr/bin/k2" ]; then
        echo "FATAL: the ${BRAND_PRODUCT} $what carries /usr/bin/k2 (K2's program name)" >&2; return 1
    fi
    n="$(find "$r/usr/share/icons" -path "*/apps/${GUI_BIN}.png" 2>/dev/null | wc -l)"
    [ "$n" -gt 0 ] || { echo "FATAL: the ${BRAND_PRODUCT} $what has no ${GUI_BIN}.png icon" >&2; return 1; }
    f="$(find "$r" \( -name k2.png -o -name k2.desktop -o -name K2.desktop -o -name 'k2*.metainfo.xml' -o -name 'k2*.appdata.xml' \) 2>/dev/null)"
    [ -z "$f" ] || { echo "FATAL: the ${BRAND_PRODUCT} $what still carries K2's icon, desktop file or metainfo:" >&2; echo "$f" >&2; return 1; }
    for f in $(find "$r/usr/share/metainfo" "$r/usr/share/appdata" -type f 2>/dev/null); do
        if grep -qE '<id>[^<]*k2|k2\.desktop' "$f"; then echo "FATAL: the ${BRAND_PRODUCT} $what's $f names K2" >&2; return 1; fi
    done
    desk="$r/usr/share/applications/${BRAND_PRODUCT}.desktop"
    [ -f "$desk" ] || { echo "FATAL: the ${BRAND_PRODUCT} $what has no ${BRAND_PRODUCT}.desktop" >&2; ls -la "$r/usr/share/applications" >&2; return 1; }
    for want in "Name=${BRAND_PRODUCT}" "Exec=${GUI_BIN}" "Icon=${GUI_BIN}"; do
        grep -qx -- "$want" "$desk" \
            || { echo "FATAL: the ${BRAND_PRODUCT} $what's ${BRAND_PRODUCT}.desktop has no '$want' line" >&2; cat "$desk" >&2; return 1; }
    done
    # Every program in the package carries this brand's mark, or none
    # (0.47.3: a K2-marked binary never ships in a K5 package).
    python3 -I "$ROOT/scripts/brand/check-brand-mark.py" --brand "$K2LN_BRAND_ID" --tree "$r" \
        || { echo "FATAL: the ${BRAND_PRODUCT} $what holds a program of another brand (above)" >&2; return 1; }
    echo "  ${BRAND_PRODUCT} $what: /usr/bin/${GUI_BIN} ($(ls "$r/usr/bin" | tr '\n' ' ')), ${GUI_BIN}.png x$n, ${BRAND_PRODUCT}.desktop"
}
if [ "$K2LN_BRAND_ID" != k2 ]; then
    PK="$(mktemp -d)"
    dpkg-deb -x "$B/deb/${K2LN_DEB}" "$PK/deb"
    brand_pkg_check deb "$PK/deb" || { rm -rf "$PK"; exit 1; }
    DEB_MAINT="$(dpkg-deb -f "$B/deb/${K2LN_DEB}" Maintainer)"
    [ "$DEB_MAINT" = "$BRAND_MAINTAINER" ] \
        || { echo "FATAL: the ${BRAND_PRODUCT} deb's Maintainer is '$DEB_MAINT', not '$BRAND_MAINTAINER'" >&2; rm -rf "$PK"; exit 1; }
    echo "  ${BRAND_PRODUCT} deb Maintainer: ${DEB_MAINT}"
    # The package text a package manager shows (the deb's control file:
    # Description and its body; the rpm's Summary and %description): the
    # brand's, never K2's (bundle.longDescription, brand-values.mjs tauri).
    dpkg-deb -e "$B/deb/${K2LN_DEB}" "$PK/deb-control"
    python3 -I "$ROOT/scripts/lib/rpm-read.py" "$B/rpm/${K2LN_RPM}" | grep -E '^(summary|description): ' > "$PK/rpm-text" \
        || { echo "FATAL: can't read the ${BRAND_PRODUCT} rpm's summary and description" >&2; rm -rf "$PK"; exit 1; }
    [ "$(grep -c . "$PK/rpm-text")" = 2 ] || { echo "FATAL: the ${BRAND_PRODUCT} rpm's summary or description is missing" >&2; cat "$PK/rpm-text" >&2; rm -rf "$PK"; exit 1; }
    python3 -I "$ROOT/scripts/lib/pkg-text-no-k2.py" "the ${BRAND_PRODUCT} deb and rpm text" "$PK/deb-control/control" "$PK/rpm-text" \
        || { rm -rf "$PK"; exit 1; }
    python3 -I "$ROOT/scripts/lib/rpm-read.py" --extract "$PK/rpm" "$B/rpm/${K2LN_RPM}" \
        || { echo "FATAL: can't unpack the ${BRAND_PRODUCT} rpm" >&2; rm -rf "$PK"; exit 1; }
    brand_pkg_check rpm "$PK/rpm" || { rm -rf "$PK"; exit 1; }
    # The shell CLI where the switch from K2 looks (0.47.1).
    bash "$ROOT/scripts/lib/linux-switch-parts-check.sh" rpm "$PK/rpm" || { rm -rf "$PK"; exit 1; }
    mkdir -p "$PK/ai"
    (cd "$PK/ai" && "$B/appimage/${K2LN_APPIMAGE}" --appimage-extract >/dev/null) \
        || { echo "FATAL: can't unpack the ${BRAND_PRODUCT} AppImage" >&2; rm -rf "$PK"; exit 1; }
    brand_pkg_check AppImage "$PK/ai/squashfs-root" || { rm -rf "$PK"; exit 1; }
    # The AppImage's own top-level desktop file (what AppImage tools read).
    [ -e "$PK/ai/squashfs-root/${BRAND_PRODUCT}.desktop" ] && [ -z "$(find "$PK/ai/squashfs-root" -maxdepth 1 -name '*.desktop' ! -name "${BRAND_PRODUCT}.desktop")" ] \
        || { echo "FATAL: the ${BRAND_PRODUCT} AppImage's top-level desktop file is not ${BRAND_PRODUCT}.desktop alone" >&2; ls -la "$PK/ai/squashfs-root" >&2; rm -rf "$PK"; exit 1; }
    rm -rf "$PK"
fi
if ! printf '%s\n' "$DEB_LIST" | grep '/dfn3/dfn3_ll\.nnef\.tar$' >/dev/null; then
    echo "FATAL: the deb has no dfn3/dfn3_ll.nnef.tar (noise removal's DeepFilterNet3)" >&2
    exit 1
fi
# The third-party licence notices (they must ship in every package; tauri.conf.json's
# bundle.resources, under _up_/resources/; scripts/check-third-party-notices.sh).
if ! printf '%s\n' "$DEB_LIST" | grep '/_up_/resources/THIRD-PARTY-NOTICES\.md$' >/dev/null; then
    echo "FATAL: the deb has no _up_/resources/THIRD-PARTY-NOTICES.md (third-party licence notices)" >&2
    exit 1
fi
# Its links to K2's source carry this version (release.sh Step 1 writes it),
# never the placeholder v<version>, and the texts match the tree's.
NOTICES_IN_DEB="$(printf '%s\n' "$DEB_LIST" | awk '{ print $NF }' | grep '/_up_/resources/THIRD-PARTY-NOTICES\.md$' | head -1)"
DEB_X="$(mktemp -d)"
dpkg-deb -x "$B/deb/${K2LN_DEB}" "$DEB_X"
if ! bash "$ROOT/scripts/check-third-party-notices.sh" --app "$DEB_X/${NOTICES_IN_DEB%/_up_/resources/THIRD-PARTY-NOTICES.md}"; then
    echo "FATAL: the deb's third-party notices (above)" >&2
    rm -rf "$DEB_X"
    exit 1
fi
# The shell CLI where the switch from K2 looks (0.47.1; every brand's deb).
bash "$ROOT/scripts/lib/linux-switch-parts-check.sh" deb "$DEB_X" || { rm -rf "$DEB_X"; exit 1; }
rm -rf "$DEB_X"

rm -rf "$OUT"
mkdir -p "$OUT"
FILES=("$K2LN_DEB" "$K2LN_RPM" "$K2LN_APPIMAGE")
for f in "$B/deb/${FILES[0]}" "$B/rpm/${FILES[1]}" "$B/appimage/${FILES[2]}"; do
    if [ ! -f "$f" ]; then
        echo "FATAL: missing bundle $f" >&2
        ls -la "$B"/deb "$B"/rpm "$B"/appimage >&2 || true
        exit 1
    fi
    cp "$f" "$OUT/"
done
(cd "$OUT" && sha256sum "${FILES[@]}" > app-linux.sums)
test "$(grep -c . "$OUT/app-linux.sums")" = 3

K2_BI_OUT="$OUT" K2_BI_VERSION="$VERSION" \
K2_BI_COMMIT="$(k2_ci_rev HEAD "${BUILD_COMMIT:-unknown}")" \
K2_BI_TREE="$(k2_ci_rev 'HEAD^{tree}' "${BUILD_TREE:-unknown}")" \
K2_BI_RUSTC="$(rustc -vV)" K2_BI_BUN="$(bun --version)" \
K2_BI_FILES="${FILES[*]}" K2_BI_ZONES_SHA256="$SERVED_ZONES_SHA256" \
python3 - <<'PY'
import hashlib, json, os
out = os.environ["K2_BI_OUT"]
files = {}
for name in os.environ["K2_BI_FILES"].split():
    p = os.path.join(out, name)
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    files[name] = {"sha256": h.hexdigest(), "bytes": os.path.getsize(p)}
info = {
    "kind": "linux-app",
    "version": os.environ["K2_BI_VERSION"],
    "arch": "x86_64",
    "commit": os.environ["K2_BI_COMMIT"],
    "tree": os.environ["K2_BI_TREE"],
    "rustc": os.environ["K2_BI_RUSTC"],
    "bun": os.environ["K2_BI_BUN"],
    "remap": "/home /k2 /cargo /target",
    "files": files,
    # The partner zone list's sha256 (never the value); null: built without one.
    "servedZonesSha256": os.environ["K2_BI_ZONES_SHA256"] or None,
}
json.dump(info, open(os.path.join(out, "build-info.json"), "w"), indent=2, sort_keys=True)
print(json.dumps({k: info[k] for k in ("version", "commit")}))
PY
ls -la "$OUT"
echo "build-linux-app: done (unsigned)."
