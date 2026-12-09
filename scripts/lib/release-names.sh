# shellcheck shell=bash
# release-names.sh — the names a release gives the Mac app and its files,
# read from the brand file (K5 debut readiness C8 and G1). Sourced by
# scripts/release.sh; bash 3.2-safe; sets no shell options.
#
#   k2rn_load <project dir> <version>
#       Reads the brand (K2_BRAND_DIR, else brand/k2: the folder
#       crates/k2-brand builds from) through `bun scripts/brand-values.mjs
#       shell`, the reader the other non-cargo builds use, and sets:
#         K2RN_BRAND_ID       k2
#         K2RN_BRAND_DIR      brand/k2 (as given, or the default)
#         K2RN_PRODUCT        K2          ([names] product: the app's name)
#         K2RN_STEM           K2          (the product as a file name, below)
#         K2RN_BUNDLE_ID      dev.k2.app  ([package] bundle_id)
#         K2RN_APP            K2.app      (what `tauri build` makes)
#         K2RN_APP_TARBALL    K2.app.tar.gz            (the app update)
#         K2RN_DMG            K2_<v>_aarch64.dmg       (the download)
#         K2RN_SETUP_EXE      K2_<v>_x64-setup.exe     (the Windows setup)
#         K2RN_NOTARY_ZIP     K2_<v>.zip               (Step 4's submission)
#         K2RN_APP_MANIFEST   latest.json  (the update feed's file name)
#         K2RN_MAC_X64        0 for brand k2 (Apple silicon only, as it has
#                             always shipped); 1 for any other brand: the
#                             Intel Mac's own app is built too (0.47.0,
#                             Rosson 12-03: a separate x86_64 app, never
#                             universal). Only an intel-mac "deferred" row
#                             for this version in the committed
#                             scripts/release-exceptions.tsv leaves it out
#                             (K2RN_INTEL_DEFERRED=1); K2_RELEASE_MAC_X64=0
#                             under any brand but k2 is refused, and =1
#                             under brand k2 or against a deferring row.
#         K2RN_INTEL_DEFERRED 1: this version's Intel leg is deferred
#         K2RN_LINUX_DEFERRED 1: this version's Linux builds are deferred
#         K2RX_INTEL_MAC, K2RX_LINUX  build | deferred | done (+ _REASON),
#                             K2RX_DEFERRED the human list ("" for none):
#                             k2rn_load_legs, scripts/release-exceptions.py
#         K2RN_APP_TARBALL_X64  K5_x64.app.tar.gz  (its update; "" without
#                             the Intel app or without a feed)
#         K2RN_DMG_X64        K5_<v>_x64.dmg  (its download)
#         K2RN_NOTARY_ZIP_X64 K5_<v>_x64.zip  (its notarization)
#         K2RN_UPDATES        1; 0 for a brand whose update_feed is "" (a
#                             preview: brand/k5-preview), which has no
#                             update bundle (K2RN_APP_TARBALL "") and no
#                             manifest (K2RN_APP_MANIFEST ""): its build skips
#                             the update steps (k2rn_load says so on stderr)
#         The helper ids are checked against brand-values' own
#         BRAND_HELPER_ID_* when it prints them (lane L1's brand-values).
#         K2RN_DAEMON_APP     K2 Daemon.app, K2RN_SCREEN_APP  K2 Screen.app
#         K2RN_ID_DAEMON, _SCREEN, _PTYD, _EXPORT, _DECKRENDER, _SCENERENDER
#                             <bundle id>.daemon, .screen, ...
#         K2RN_ID_CLI         dev.k2.app.k5-cli for dev.k2.app (what K2 has
#                             shipped since 0.46.15), else <bundle id>.cli
#                             (prd-k5-cli-rust-v1 §6.7: dev.k5.app.cli)
#       For brand k2 every value is exactly what release.sh spelled out
#       before (tests/packaging/release-names.sh pins them, and
#       tests/packaging/release-dry-run.sh the asset list a release makes).
#
#   k2rn_release_check
#       What a release under this brand must hold before it builds:
#       release.sh publishes updates, so a brand with no update feed is
#       refused (a preview is built by lane L1's own script, which calls
#       k2rn_load and skips the update steps when K2RN_UPDATES is 0);
#       a brand other than k2 must not carry K2's bundle id (K5 is a new
#       app, Rosson 2026-11-17), and, until the K5 debut lanes land, a real
#       (not dry) release under it needs K2_RELEASE_ALLOW_BRAND=<brand id>.
#       Windows builds under the brand (-Brand, -SetupExe: lane L7 / E1).
#
# The file-name form of the product: a space becomes "." (what GitHub does
# to an uploaded file's name, so the asset is called what the file was);
# anything else outside [A-Za-z0-9._-] is refused. crates/k2-release-keys
# (app_update_asset) and the signer's policy use the same names.
#
# The names that stay K2's under every brand (shipped verifiers demand
# them, and the machine names stay: brand [machine]): k2-daemon-*, k5-cli-*,
# k2-node-*, k2-root-helper-*, k2-app-engine-*, daemon-latest.json, the
# Linux packages (lane L6 / C7) and the Arch package.

K2RN_DEFAULT_BRAND_DIR="brand/k2"

# k2rn_load_legs <project dir> <version>: this version's row(s) in the
# committed scripts/release-exceptions.tsv (through
# scripts/release-exceptions.py, which checks the whole file and fails
# closed). Sets K2RX_INTEL_MAC and K2RX_LINUX (build | deferred | done),
# their _REASON, and K2RX_DEFERRED ("Intel Mac app, Linux builds", or "").
k2rn_load_legs() {
    local proj="$1" version="$2" rx line val
    rx="$(python3 -I "$proj/scripts/release-exceptions.py" shell "$version")" \
        || { echo "FATAL: scripts/release-exceptions.tsv can't be read (above): nothing is released on a bad exception file" >&2; return 1; }
    K2RX_INTEL_MAC="" K2RX_LINUX="" K2RX_INTEL_MAC_REASON="" K2RX_LINUX_REASON="" K2RX_DEFERRED=""
    while IFS= read -r line; do
        case "$line" in
            K2RX_INTEL_MAC=build|K2RX_INTEL_MAC=deferred|K2RX_INTEL_MAC=done) K2RX_INTEL_MAC="${line#*=}" ;;
            K2RX_LINUX=build|K2RX_LINUX=deferred|K2RX_LINUX=done) K2RX_LINUX="${line#*=}" ;;
            K2RX_INTEL_MAC_REASON=\'*\') val="${line#*=\'}"; K2RX_INTEL_MAC_REASON="${val%\'}" ;;
            K2RX_LINUX_REASON=\'*\') val="${line#*=\'}"; K2RX_LINUX_REASON="${val%\'}" ;;
            K2RX_DEFERRED=\'*\') val="${line#*=\'}"; K2RX_DEFERRED="${val%\'}" ;;
            *) echo "FATAL: release-exceptions.py printed a line release-names doesn't read: $line" >&2; return 1 ;;
        esac
    done <<< "$rx"
    [ -n "$K2RX_INTEL_MAC" ] && [ -n "$K2RX_LINUX" ] \
        || { echo "FATAL: release-exceptions.py named no state for ${version}'s legs" >&2; return 1; }
}

# k2rn_exceptions_committed <project dir>: the exception file is tracked and
# identical to HEAD's (a real release reads only what was committed and
# reviewed; an edit in the working tree can't drop a leg).
k2rn_exceptions_committed() {
    local proj="$1" f=scripts/release-exceptions.tsv
    git -C "$proj" ls-files --error-unmatch -- "$f" >/dev/null 2>&1 \
        || { echo "FATAL: $f is not committed: a leg is deferred only by a reviewed, committed row" >&2; return 1; }
    git -C "$proj" diff --quiet HEAD -- "$f" \
        || { echo "FATAL: $f differs from HEAD (uncommitted change): commit it (reviewed) or restore it" >&2; return 1; }
}

k2rn_load() {
    local proj="$1" version="$2" out line name val dir have_feed
    [ -n "$proj" ] && [ -n "$version" ] || { echo "FATAL: k2rn_load <project dir> <version>" >&2; return 1; }
    command -v bun >/dev/null 2>&1 || { echo "FATAL: bun not found: release-names reads the brand with scripts/brand-values.mjs" >&2; return 1; }
    dir="${K2_BRAND_DIR:-$K2RN_DEFAULT_BRAND_DIR}"
    out="$(cd "$proj" && K2_BRAND_DIR="$dir" bun scripts/brand-values.mjs shell)" \
        || { echo "FATAL: the brand in $dir can't be read (above); K2_BRAND_DIR names the brand folder" >&2; return 1; }
    BRAND_ID="" BRAND_PRODUCT="" BRAND_BUNDLE_ID="" BRAND_UPDATE_FEED="" BRAND_CLI="" have_feed=0
    local part helper_ids=""
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        # Only NAME='value' with no quote inside: nothing else is evaluated.
        case "$line" in
            BRAND_*=\'*\') ;;
            *) echo "FATAL: brand-values.mjs printed a line release-names doesn't read: $line" >&2; return 1 ;;
        esac
        name="${line%%=*}"
        val="${line#*=\'}"
        val="${val%\'}"
        # Capitals and _ only (brand-values names none otherwise; a test
        # in tests/packaging/release-names.sh keeps it so).
        case "$name" in *[!A-Z_]*) echo "FATAL: brand value name $name" >&2; return 1 ;; esac
        case "$val" in *\'*) echo "FATAL: brand value $name holds a quote" >&2; return 1 ;; esac
        case "$name" in
            BRAND_ID|BRAND_PRODUCT|BRAND_BUNDLE_ID|BRAND_CLI) printf -v "$name" '%s' "$val" ;;
            BRAND_UPDATE_FEED) BRAND_UPDATE_FEED="$val"; have_feed=1 ;;
            # The helper ids brand-values makes (k2-brand's rule, lane L1):
            # checked below against the ones made here.
            BRAND_HELPER_ID_*) helper_ids="${helper_ids}${name#BRAND_HELPER_ID_}=${val} " ;;
        esac
    done <<< "$out"
    [ -n "$BRAND_ID" ] && [ -n "$BRAND_PRODUCT" ] && [ -n "$BRAND_BUNDLE_ID" ] && [ "$have_feed" = 1 ] \
        || { echo "FATAL: the brand in $dir has no id, product, bundle id or update_feed" >&2; return 1; }

    local stem="${BRAND_PRODUCT// /.}"
    case "$stem" in
        ""|[!A-Za-z0-9]*|*[!A-Za-z0-9._-]*)
            echo "FATAL: the product name '$BRAND_PRODUCT' ($dir) can't name a release file: letters, digits, '.', '_', '-' and spaces only" >&2
            return 1 ;;
    esac
    if ! printf '%s' "$BRAND_BUNDLE_ID" | grep -Eq '^[a-z][a-z0-9-]*(\.[a-z0-9][a-z0-9-]*)+$'; then
        echo "FATAL: the bundle id '$BRAND_BUNDLE_ID' ($dir) is not a reverse-DNS id in lower case" >&2
        return 1
    fi
    # update_feed "" (a preview build, brand/k5-preview): the build never
    # updates itself, so there is no update bundle and no app manifest.
    local manifest="" updates=0
    if [ -n "$BRAND_UPDATE_FEED" ]; then
        updates=1
        manifest="${BRAND_UPDATE_FEED%%[?#]*}"
        manifest="${manifest##*/}"
        case "$manifest" in
            *.json) ;;
            *) echo "FATAL: the update feed $BRAND_UPDATE_FEED ($dir) does not end in a .json file name" >&2; return 1 ;;
        esac
        case "$manifest" in
            [!A-Za-z0-9]*|*[!A-Za-z0-9._-]*) echo "FATAL: the update feed's file name '$manifest' ($dir) can't be a release asset" >&2; return 1 ;;
        esac
    else
        echo "  brand $BRAND_ID ($dir) has no update feed (update_feed \"\"): no update bundle, no app manifest, and the update signing steps are skipped." >&2
    fi

    K2RN_BRAND_ID="$BRAND_ID"
    K2RN_BRAND_DIR="$dir"
    K2RN_PRODUCT="$BRAND_PRODUCT"
    K2RN_STEM="$stem"
    K2RN_BUNDLE_ID="$BRAND_BUNDLE_ID"
    K2RN_APP="${BRAND_PRODUCT}.app"
    # The command the app's k5-cli answers to (`<cli> --version`): k2 for brand
    # k2, k5 for brand k5; the brand's [names] cli.
    K2RN_CLI="${BRAND_CLI:-k2}"
    K2RN_UPDATES="$updates"
    K2RN_APP_TARBALL=""
    [ "$updates" = 0 ] || K2RN_APP_TARBALL="${stem}.app.tar.gz"
    K2RN_DMG="${stem}_${version}_aarch64.dmg"
    K2RN_SETUP_EXE="${stem}_${version}_x64-setup.exe"
    K2RN_NOTARY_ZIP="${stem}_${version}.zip"
    K2RN_APP_MANIFEST="$manifest"
    # The Intel Mac's app (a second, x86_64 build of the same app; its own
    # files, never the Apple silicon app's names).
    # The committed leg exceptions (scripts/release-exceptions.tsv, Kessel
    # Steward 2026-12-09): the only thing that can leave a leg out of a
    # release, and only for the version its row names (deferred: added
    # later from the same tag). No environment variable drops a leg.
    k2rn_load_legs "$proj" "$version" || return 1
    K2RN_MAC_X64=1
    [ "$BRAND_ID" = k2 ] && K2RN_MAC_X64=0
    case "${K2_RELEASE_MAC_X64:-}" in
        "") ;;
        0)
            # Brand k2 never had an Intel app: 0 changes nothing there. Any
            # other brand: the Intel leg is left out by the committed file's
            # row for this version, never by an environment variable.
            if [ "$BRAND_ID" != k2 ]; then
                echo "FATAL: K2_RELEASE_MAC_X64=0: an environment variable can't leave out the Intel Mac app (brand $BRAND_ID, $version). Unset it; a version ships without the Intel app only by an intel-mac row in scripts/release-exceptions.tsv (a reviewed commit)" >&2
                return 1
            fi ;;
        1)
            if [ "$BRAND_ID" = k2 ]; then
                echo "FATAL: K2_RELEASE_MAC_X64=1 under brand k2: K2 ships Apple silicon only (the Intel app is K5's, 0.47.0)" >&2
                return 1
            fi
            if [ "$K2RX_INTEL_MAC" = deferred ]; then
                echo "FATAL: K2_RELEASE_MAC_X64=1, but scripts/release-exceptions.tsv defers ${version}'s Intel Mac app: the file decides; unset K2_RELEASE_MAC_X64" >&2
                return 1
            fi ;;
        *) echo "FATAL: K2_RELEASE_MAC_X64 must be unset or 1 (got '${K2_RELEASE_MAC_X64}')" >&2; return 1 ;;
    esac
    K2RN_INTEL_DEFERRED=0
    if [ "$BRAND_ID" != k2 ] && [ "$K2RX_INTEL_MAC" = deferred ]; then
        K2RN_MAC_X64=0
        K2RN_INTEL_DEFERRED=1
    fi
    K2RN_LINUX_DEFERRED=0
    [ "$K2RX_LINUX" = deferred ] && K2RN_LINUX_DEFERRED=1
    K2RN_APP_TARBALL_X64="" K2RN_DMG_X64="" K2RN_NOTARY_ZIP_X64=""
    if [ "$K2RN_MAC_X64" = 1 ]; then
        [ "$updates" = 0 ] || K2RN_APP_TARBALL_X64="${stem}_x64.app.tar.gz"
        K2RN_DMG_X64="${stem}_${version}_x64.dmg"
        K2RN_NOTARY_ZIP_X64="${stem}_${version}_x64.zip"
    fi
    K2RN_DAEMON_APP="${BRAND_PRODUCT} Daemon.app"
    K2RN_SCREEN_APP="${BRAND_PRODUCT} Screen.app"
    K2RN_ID_DAEMON="${BRAND_BUNDLE_ID}.daemon"
    K2RN_ID_SCREEN="${BRAND_BUNDLE_ID}.screen"
    K2RN_ID_PTYD="${BRAND_BUNDLE_ID}.ptyd"
    K2RN_ID_EXPORT="${BRAND_BUNDLE_ID}.export"
    K2RN_ID_DECKRENDER="${BRAND_BUNDLE_ID}.deckrender"
    K2RN_ID_SCENERENDER="${BRAND_BUNDLE_ID}.scenerender"
    if [ "$BRAND_BUNDLE_ID" = dev.k2.app ]; then
        K2RN_ID_CLI="dev.k2.app.k5-cli"
    else
        K2RN_ID_CLI="${BRAND_BUNDLE_ID}.cli"
    fi
    # brand-values' own helper ids (when it prints them) must be these: two
    # rules for one id would sign a helper as one and check it as the other.
    local want
    for part in $helper_ids; do
        name="K2RN_ID_${part%%=*}"
        case "${part%%=*}" in
            DAEMON|SCREEN|PTYD|EXPORT|DECKRENDER|SCENERENDER|CLI) want="${!name}" ;;
            *) continue ;;
        esac
        [ "$want" = "${part#*=}" ] \
            || { echo "FATAL: brand-values makes BRAND_HELPER_ID_${part%%=*}=${part#*=}, release-names ${want} ($dir)" >&2; return 1; }
    done
    unset BRAND_ID BRAND_PRODUCT BRAND_BUNDLE_ID BRAND_UPDATE_FEED
    return 0
}

# k2rn_print: every name, one NAME=value line each (the tests read it).
k2rn_print() {
    local v
    for v in K2RN_BRAND_ID K2RN_BRAND_DIR K2RN_PRODUCT K2RN_STEM K2RN_BUNDLE_ID K2RN_APP K2RN_CLI K2RN_APP_TARBALL K2RN_DMG \
        K2RN_SETUP_EXE K2RN_NOTARY_ZIP K2RN_APP_MANIFEST K2RN_UPDATES K2RN_DAEMON_APP K2RN_SCREEN_APP K2RN_ID_DAEMON K2RN_ID_SCREEN \
        K2RN_ID_PTYD K2RN_ID_EXPORT K2RN_ID_DECKRENDER K2RN_ID_SCENERENDER K2RN_ID_CLI \
        K2RN_MAC_X64 K2RN_APP_TARBALL_X64 K2RN_DMG_X64 K2RN_NOTARY_ZIP_X64 K2RN_INTEL_DEFERRED K2RN_LINUX_DEFERRED; do
        printf '%s=%s\n' "$v" "${!v}"
    done
}

k2rn_release_check() {
    [ "$K2RN_BRAND_ID" = k2 ] && return 0
    if [ "$K2RN_UPDATES" != 1 ]; then
        echo "FATAL: brand $K2RN_BRAND_ID ($K2RN_BRAND_DIR) has no update feed: release.sh publishes app updates and never a build that can't update; a preview is built by its own script (lane L1)" >&2
        return 1
    fi
    if [ "$K2RN_BUNDLE_ID" = dev.k2.app ]; then
        echo "FATAL: brand $K2RN_BRAND_ID ($K2RN_BRAND_DIR) has K2's bundle id dev.k2.app: K5 ships as a new app, so its brand needs its own id first (readiness B3)" >&2
        return 1
    fi
    if [ "${K2_RELEASE_DRY:-0}" != 1 ] && [ "${K2_RELEASE_ALLOW_BRAND:-}" != "$K2RN_BRAND_ID" ]; then
        echo "FATAL: a release under brand $K2RN_BRAND_ID is dark until the K5 debut lanes land: rehearse it (--dry-run), or set K2_RELEASE_ALLOW_BRAND=$K2RN_BRAND_ID to publish one on purpose" >&2
        return 1
    fi
    return 0
}

# k2rn_check_app <app path>: the built app is the brand's: its folder is
# K2RN_APP and its Info.plist's CFBundleIdentifier is K2RN_BUNDLE_ID (Step 4
# runs it before the app goes to Apple's notary, so a brand build that
# came out with another brand's id is never notarized or shipped).
k2rn_check_app() {
    local app="$1" id
    [ "${app##*/}" = "$K2RN_APP" ] || { echo "FATAL: $app is not $K2RN_APP (brand $K2RN_BRAND_ID)" >&2; return 1; }
    id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null)" \
        || { echo "FATAL: $app has no readable Contents/Info.plist" >&2; return 1; }
    [ "$id" = "$K2RN_BUNDLE_ID" ] \
        || { echo "FATAL: $app is $id, but brand $K2RN_BRAND_ID ($K2RN_BRAND_DIR) is $K2RN_BUNDLE_ID: refusing to notarize it" >&2; return 1; }
    echo "  ${K2RN_APP} is ${id} (brand ${K2RN_BRAND_ID}); notarizing it as ${K2RN_NOTARY_ZIP}."
}
