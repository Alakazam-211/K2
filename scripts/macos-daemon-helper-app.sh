#!/bin/bash
# macOS: wrap k2-daemon in a nested, background-only helper app so Activity
# Monitor shows the K2 icon and "K2 Daemon" instead of a blank executable.
#
#   K2.app/Contents/Helpers/K2 Daemon.app/
#     Contents/Info.plist               generated here (versions from tauri.conf.json)
#     Contents/MacOS/k2-daemon          the daemon binary (CFBundleExecutable)
#     Contents/MacOS/k2-ptyd            the PTY host (k2-ptyd PRD P84/§7.1): the
#                                       daemon finds it beside its own exe
#                                       (k2_core terminal::ptyd::client::shipped_binary)
#     Contents/MacOS/k2-export          the export worker (prd-k2-core-exports-v1,
#                                       vs-live §3.1): beside the daemon, like k2-ptyd
#                                       (k2-daemon docs::export_worker::binary)
#     Contents/MacOS/k2-deckrender      the .pptx slide renderer (vendor/deckcraft),
#                                       one process per render: beside the daemon,
#                                       like k2-export (no daemon caller yet)
#     Contents/MacOS/k2-scenerender     the 3D stills renderer for live BLEND docs,
#                                       one process per request: beside the daemon,
#                                       like k2-deckrender
#     Contents/Resources/K2.icns        src-tauri/icons/icon.icns (another brand:
#                                       its own, as <product>.icns; k2_helper_icon_src
#                                       in macos-screen-helper-app.sh)
#
# Sourced (not executed) by scripts/build-app.sh, scripts/dev-build.sh,
# scripts/release.sh and scripts/build-local.sh. Requires PROJECT_DIR.
#
# The Rust side resolves the same layout: crates/k2-client/src/daemon_lifecycle.rs
# (DAEMON_HELPER_APP_NAME / DAEMON_HELPER_BUNDLE_ID — a k2-daemon test fails
# if the two names below drift). Sidecars (frpc, k2-power-helper, k2-menubar)
# stay in K2.app/Contents/MacOS; the daemon finds them via bundle_sidecar_dir.
#
# Never hand-edit versions: CFBundleShortVersionString/CFBundleVersion come
# from src-tauri/tauri.conf.json, which scripts/release.sh bumps.

# K2 Screen.app (the remote desktop helper) sits beside K2 Daemon.app;
# every caller of this file gets its functions too.
# shellcheck source=scripts/macos-screen-helper-app.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/macos-screen-helper-app.sh"
# K5 Handover.app (the handover's receiver): brand k5 only.
# shellcheck source=scripts/macos-handover-helper-app.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/macos-handover-helper-app.sh"
# The release path maps and the build-path check (Step 2 and Step 8.5).
# shellcheck source=scripts/lib/build-paths.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib/build-paths.sh"

K2_DAEMON_HELPER_APP="${K2RN_DAEMON_APP:-K2 Daemon.app}"
# The app's own folder and its k5-cli's command name, from the brand too
# (release-names.sh K2RN_APP and K2RN_CLI); unset, brand/k2's.
K2_MAC_APP_NAME="${K2RN_APP:-K2.app}"
K2_K5_CLI_NAME="${K2RN_CLI:-k2}"
# The helper app's name and the helpers' code identifiers come from the brand
# through scripts/lib/release-names.sh (k2rn_load sets K2RN_DAEMON_APP and
# K2RN_ID_*, from [package] bundle_id and [names] product; lane L8);
# left unset, they are brand/k2's, today's ids byte for byte
# (src/renderer/lib/brand-values.test.ts checks these defaults).
K2_DAEMON_HELPER_BUNDLE_ID="${K2RN_ID_DAEMON:-dev.k2.app.daemon}"
K2_PTYD_IDENTIFIER="${K2RN_ID_PTYD:-dev.k2.app.ptyd}"
K2_EXPORT_IDENTIFIER="${K2RN_ID_EXPORT:-dev.k2.app.export}"
K2_DECKRENDER_IDENTIFIER="${K2RN_ID_DECKRENDER:-dev.k2.app.deckrender}"
K2_SCENERENDER_IDENTIFIER="${K2RN_ID_SCENERENDER:-dev.k2.app.scenerender}"
K2_DAEMON_HELPER_NAME="${K2_DAEMON_HELPER_APP%.app}"
K2_DAEMON_HELPER_EXE="k2-daemon"
# Named for the product (K2.icns for brand k2); the art: k2_helper_icon_src.
K2_DAEMON_HELPER_ICON="${K2RN_STEM:-K2}.icns"
K2_DAEMON_HELPER_PTYD="k2-ptyd"
K2_DAEMON_HELPER_EXPORT="k2-export"
# A test-hostile k2-export build carries this; nothing that ships may.
K2_EXPORT_HOSTILE_MARKER="K2_EXPORT_TEST_HOSTILE_ENABLED"
K2_DAEMON_HELPER_DECKRENDER="k2-deckrender"
# A test-hostile k2-deckrender build carries this; nothing that ships may.
K2_DECKRENDER_HOSTILE_MARKER="K2_DECKRENDER_TEST_HOSTILE_ENABLED"
K2_DAEMON_HELPER_SCENERENDER="k2-scenerender"
# A test-hostile k2-scenerender build carries this; nothing that ships may.
K2_SCENERENDER_HOSTILE_MARKER="K2_SCENERENDER_TEST_HOSTILE_ENABLED"

# The ONE cargo call that builds every Rust sidecar K2.app ships on macOS
# (scripts/lib/build-binaries.sh, Step 2 of release.sh) and the standalone
# daemon rebuild (k2_build_standalone_macos_daemon, Step 8.5). One package
# set means one feature resolution: k2-core and the ~500 crates under it
# compile once, and the Step 8.5 rebuild reuses all of them (only
# k2-daemon relinks). A daemon built with a different package set (e.g.
# `-p k2-daemon` alone) resolves objc2-foundation (under trash, so under
# k2-core) and tungstenite differently and recompiles k2-core. Keep the two
# callers on this array; tests/packaging/build-once.sh fails if either
# grows its own list. Release profile and --release come from the callers.
K2_MAC_SIDECAR_CARGO_ARGS=(
    -p k2-daemon --bin k2-daemon --bin k2-power-helper
    -p k2-ptyd --bin k2-ptyd
    -p k2-export --bin k2-export
    -p k2-deckrender --bin k2-deckrender
    -p k2-scenerender --bin k2-scenerender
    -p k2-node --bin k2-node
    -p k2-menubar --bin k2-menubar
    -p k2-deskd --bin k2-deskd
    # K5 Handover.app's program: built for every brand (a non-k5 build's
    # only refuses), bundled into brand k5 alone (macos-handover-helper-app.sh).
    -p k5-handover --bin k5-handover
)

# Path of the nested helper app inside APP.
k2_daemon_helper_dir() {
    printf '%s/Contents/Helpers/%s' "$1" "$K2_DAEMON_HELPER_APP"
}

# Path of the daemon executable inside APP.
k2_daemon_helper_exe() {
    printf '%s/Contents/MacOS/%s' "$(k2_daemon_helper_dir "$1")" "$K2_DAEMON_HELPER_EXE"
}

_k2_daemon_helper_version() {
    grep -m1 '"version"' "${PROJECT_DIR}/src-tauri/tauri.conf.json" \
        | sed 's/.*: *"\([^"]*\)".*/\1/'
}

# Path of the nested k2-ptyd inside APP.
k2_daemon_helper_ptyd() {
    printf '%s/Contents/MacOS/%s' "$(k2_daemon_helper_dir "$1")" "$K2_DAEMON_HELPER_PTYD"
}

# Path of the nested k2-export inside APP.
k2_daemon_helper_export() {
    printf '%s/Contents/MacOS/%s' "$(k2_daemon_helper_dir "$1")" "$K2_DAEMON_HELPER_EXPORT"
}

# Path of the nested k2-deckrender inside APP.
k2_daemon_helper_deckrender() {
    printf '%s/Contents/MacOS/%s' "$(k2_daemon_helper_dir "$1")" "$K2_DAEMON_HELPER_DECKRENDER"
}

# Path of the nested k2-scenerender inside APP.
k2_daemon_helper_scenerender() {
    printf '%s/Contents/MacOS/%s' "$(k2_daemon_helper_dir "$1")" "$K2_DAEMON_HELPER_SCENERENDER"
}

# k2_daemon_helper_assemble APP DAEMON_SRC PTYD_SRC EXPORT_SRC DECKRENDER_SRC SCENERENDER_SRC
# Builds K2 Daemon.app inside APP from DAEMON_SRC (+ k2-ptyd from PTYD_SRC,
# k2-export from EXPORT_SRC, k2-deckrender from DECKRENDER_SRC and
# k2-scenerender from SCENERENDER_SRC, nested beside the daemon) and removes
# the pre-0.43.2 APP/Contents/MacOS/k2-daemon. Exits non-zero on any failure.
k2_daemon_helper_assemble() {
    local app="$1" daemon_src="$2" ptyd_src="$3" export_src="$4" deckrender_src="$5" scenerender_src="$6"
    local helper version icon_src
    helper="$(k2_daemon_helper_dir "$app")"
    version="$(_k2_daemon_helper_version)"
    icon_src="$(k2_helper_icon_src)" || return 1

    [ -d "$app/Contents" ] || { echo "FATAL: $app is not an app bundle" >&2; return 1; }
    [ -x "$daemon_src" ] || { echo "FATAL: daemon binary missing at $daemon_src" >&2; return 1; }
    [ -n "$ptyd_src" ] && [ -x "$ptyd_src" ] \
        || { echo "FATAL: k2-ptyd binary missing at '${ptyd_src}' (cargo build --release -p k2-ptyd --bin k2-ptyd)" >&2; return 1; }
    [ -n "$export_src" ] && [ -x "$export_src" ] \
        || { echo "FATAL: k2-export binary missing at '${export_src}' (cargo build --release -p k2-export --bin k2-export)" >&2; return 1; }
    [ -n "$deckrender_src" ] && [ -x "$deckrender_src" ] \
        || { echo "FATAL: k2-deckrender binary missing at '${deckrender_src}' (cargo build --release -p k2-deckrender --bin k2-deckrender)" >&2; return 1; }
    [ -n "$scenerender_src" ] && [ -x "$scenerender_src" ] \
        || { echo "FATAL: k2-scenerender binary missing at '${scenerender_src}' (cargo build --release -p k2-scenerender --bin k2-scenerender)" >&2; return 1; }
    [ -f "$icon_src" ] || { echo "FATAL: the helper icon is missing at $icon_src" >&2; return 1; }
    [ -n "$version" ] || { echo "FATAL: no version in src-tauri/tauri.conf.json" >&2; return 1; }

    rm -rf "$helper"
    mkdir -p "$helper/Contents/MacOS" "$helper/Contents/Resources" || return 1
    cp "$daemon_src" "$helper/Contents/MacOS/$K2_DAEMON_HELPER_EXE" || return 1
    chmod 0755 "$helper/Contents/MacOS/$K2_DAEMON_HELPER_EXE" || return 1
    cp "$ptyd_src" "$helper/Contents/MacOS/$K2_DAEMON_HELPER_PTYD" || return 1
    chmod 0755 "$helper/Contents/MacOS/$K2_DAEMON_HELPER_PTYD" || return 1
    cp "$export_src" "$helper/Contents/MacOS/$K2_DAEMON_HELPER_EXPORT" || return 1
    chmod 0755 "$helper/Contents/MacOS/$K2_DAEMON_HELPER_EXPORT" || return 1
    cp "$deckrender_src" "$helper/Contents/MacOS/$K2_DAEMON_HELPER_DECKRENDER" || return 1
    chmod 0755 "$helper/Contents/MacOS/$K2_DAEMON_HELPER_DECKRENDER" || return 1
    cp "$scenerender_src" "$helper/Contents/MacOS/$K2_DAEMON_HELPER_SCENERENDER" || return 1
    chmod 0755 "$helper/Contents/MacOS/$K2_DAEMON_HELPER_SCENERENDER" || return 1
    cp "$icon_src" "$helper/Contents/Resources/$K2_DAEMON_HELPER_ICON" || return 1

    cat > "$helper/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>${K2_DAEMON_HELPER_EXE}</string>
    <key>CFBundleIdentifier</key>
    <string>${K2_DAEMON_HELPER_BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>${K2_DAEMON_HELPER_NAME}</string>
    <key>CFBundleDisplayName</key>
    <string>${K2_DAEMON_HELPER_NAME}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${version}</string>
    <key>CFBundleVersion</key>
    <string>${version}</string>
    <key>CFBundleIconFile</key>
    <string>${K2_DAEMON_HELPER_ICON}</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSUIElement</key>
    <true/>
</dict>
</plist>
EOF
    plutil -lint "$helper/Contents/Info.plist" >/dev/null \
        || { echo "FATAL: generated $helper/Contents/Info.plist is not a valid plist" >&2; return 1; }

    # Pre-0.43.2 layout. Leaving it would keep a second, stale daemon in the
    # bundle and let an old LaunchAgent plist keep launching it.
    rm -f "$app/Contents/MacOS/$K2_DAEMON_HELPER_EXE"
    echo "  K2 Daemon.app assembled (v${version}, ${K2_DAEMON_HELPER_BUNDLE_ID}, + ${K2_DAEMON_HELPER_PTYD}, ${K2_DAEMON_HELPER_EXPORT}, ${K2_DAEMON_HELPER_DECKRENDER}, ${K2_DAEMON_HELPER_SCENERENDER})."
}

_k2_plist_get() {
    # Never fails: callers compare the value and print their own FATAL
    # (a bare failing $(…) assignment would exit silently under set -e).
    /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null || true
}

# k2_daemon_helper_verify APP
# Fails loudly if the helper app is missing, has no icon, or is malformed.
k2_daemon_helper_verify() {
    local app="$1"
    local helper plist icon exe version want_version
    helper="$(k2_daemon_helper_dir "$app")"
    plist="$helper/Contents/Info.plist"
    want_version="$(_k2_daemon_helper_version)"

    [ -f "$plist" ] || { echo "FATAL: missing $plist" >&2; return 1; }
    plutil -lint "$plist" >/dev/null || { echo "FATAL: $plist is not a valid plist" >&2; return 1; }

    icon="$(_k2_plist_get "$plist" CFBundleIconFile)"
    [ -n "$icon" ] || { echo "FATAL: $plist has no CFBundleIconFile" >&2; return 1; }
    case "$icon" in *.icns) ;; *) icon="${icon}.icns" ;; esac
    [ -s "$helper/Contents/Resources/$icon" ] \
        || { echo "FATAL: helper icon missing at $helper/Contents/Resources/$icon" >&2; return 1; }

    exe="$(_k2_plist_get "$plist" CFBundleExecutable)"
    [ "$exe" = "$K2_DAEMON_HELPER_EXE" ] \
        || { echo "FATAL: CFBundleExecutable is '$exe', want '$K2_DAEMON_HELPER_EXE'" >&2; return 1; }
    [ -x "$helper/Contents/MacOS/$exe" ] \
        || { echo "FATAL: helper executable missing at $helper/Contents/MacOS/$exe" >&2; return 1; }

    [ "$(_k2_plist_get "$plist" CFBundleIdentifier)" = "$K2_DAEMON_HELPER_BUNDLE_ID" ] \
        || { echo "FATAL: CFBundleIdentifier is not $K2_DAEMON_HELPER_BUNDLE_ID" >&2; return 1; }
    [ "$(_k2_plist_get "$plist" CFBundleName)" = "$K2_DAEMON_HELPER_NAME" ] \
        || { echo "FATAL: CFBundleName is not '$K2_DAEMON_HELPER_NAME'" >&2; return 1; }
    [ "$(_k2_plist_get "$plist" CFBundleDisplayName)" = "$K2_DAEMON_HELPER_NAME" ] \
        || { echo "FATAL: CFBundleDisplayName is not '$K2_DAEMON_HELPER_NAME'" >&2; return 1; }
    [ "$(_k2_plist_get "$plist" LSUIElement)" = "true" ] \
        || { echo "FATAL: LSUIElement is not true (helper would show in the Dock)" >&2; return 1; }
    [ "$(_k2_plist_get "$plist" CFBundleShortVersionString)" = "$want_version" ] \
        || { echo "FATAL: helper version does not match tauri.conf.json ($want_version)" >&2; return 1; }
    [ "$(_k2_plist_get "$plist" CFBundleVersion)" = "$want_version" ] \
        || { echo "FATAL: helper CFBundleVersion does not match tauri.conf.json ($want_version)" >&2; return 1; }

    if [ -e "$app/Contents/MacOS/$K2_DAEMON_HELPER_EXE" ]; then
        echo "FATAL: legacy $app/Contents/MacOS/$K2_DAEMON_HELPER_EXE still present" >&2
        return 1
    fi
    # k2-ptyd rides beside the daemon (never in K2.app/Contents/MacOS: the
    # daemon only looks next to its own executable).
    # Not exec'd here: an unsigned Mach-O inside an app bundle can sit in
    # dyld start-up waiting on the first-launch policy check. The signed
    # check (k2_daemon_helper_verify_signed) execs it.
    local ptyd ptyd_kind
    ptyd="$(k2_daemon_helper_ptyd "$app")"
    [ -x "$ptyd" ] || { echo "FATAL: k2-ptyd missing at $ptyd" >&2; return 1; }
    ptyd_kind="$(file -b "$ptyd")"
    case "$ptyd_kind" in *Mach-O*) ;; *) echo "FATAL: $ptyd is not a Mach-O executable: $ptyd_kind" >&2; return 1 ;; esac
    if [ -e "$app/Contents/MacOS/$K2_DAEMON_HELPER_PTYD" ]; then
        echo "FATAL: stray $app/Contents/MacOS/$K2_DAEMON_HELPER_PTYD (it belongs in $K2_DAEMON_HELPER_APP)" >&2
        return 1
    fi
    # k2-export rides beside the daemon too, and is never a test-hostile build.
    local exp exp_kind
    exp="$(k2_daemon_helper_export "$app")"
    [ -x "$exp" ] || { echo "FATAL: k2-export missing at $exp" >&2; return 1; }
    exp_kind="$(file -b "$exp")"
    case "$exp_kind" in *Mach-O*) ;; *) echo "FATAL: $exp is not a Mach-O executable: $exp_kind" >&2; return 1 ;; esac
    if grep -a -q "$K2_EXPORT_HOSTILE_MARKER" "$exp"; then
        echo "FATAL: $exp is a test-hostile build (cargo --features test-hostile); it must never ship" >&2
        return 1
    fi
    if [ -e "$app/Contents/MacOS/$K2_DAEMON_HELPER_EXPORT" ]; then
        echo "FATAL: stray $app/Contents/MacOS/$K2_DAEMON_HELPER_EXPORT (it belongs in $K2_DAEMON_HELPER_APP)" >&2
        return 1
    fi
    # k2-deckrender rides beside the daemon too, and is never a test-hostile build.
    local dr dr_kind
    dr="$(k2_daemon_helper_deckrender "$app")"
    [ -x "$dr" ] || { echo "FATAL: k2-deckrender missing at $dr" >&2; return 1; }
    dr_kind="$(file -b "$dr")"
    case "$dr_kind" in *Mach-O*) ;; *) echo "FATAL: $dr is not a Mach-O executable: $dr_kind" >&2; return 1 ;; esac
    if grep -a -q "$K2_DECKRENDER_HOSTILE_MARKER" "$dr"; then
        echo "FATAL: $dr is a test-hostile build (cargo --features test-hostile); it must never ship" >&2
        return 1
    fi
    if [ -e "$app/Contents/MacOS/$K2_DAEMON_HELPER_DECKRENDER" ]; then
        echo "FATAL: stray $app/Contents/MacOS/$K2_DAEMON_HELPER_DECKRENDER (it belongs in $K2_DAEMON_HELPER_APP)" >&2
        return 1
    fi
    # k2-scenerender rides beside the daemon too, and is never a test-hostile build.
    local sr sr_kind
    sr="$(k2_daemon_helper_scenerender "$app")"
    [ -x "$sr" ] || { echo "FATAL: k2-scenerender missing at $sr" >&2; return 1; }
    sr_kind="$(file -b "$sr")"
    case "$sr_kind" in *Mach-O*) ;; *) echo "FATAL: $sr is not a Mach-O executable: $sr_kind" >&2; return 1 ;; esac
    if grep -a -q "$K2_SCENERENDER_HOSTILE_MARKER" "$sr"; then
        echo "FATAL: $sr is a test-hostile build (cargo --features test-hostile); it must never ship" >&2
        return 1
    fi
    if [ -e "$app/Contents/MacOS/$K2_DAEMON_HELPER_SCENERENDER" ]; then
        echo "FATAL: stray $app/Contents/MacOS/$K2_DAEMON_HELPER_SCENERENDER (it belongs in $K2_DAEMON_HELPER_APP)" >&2
        return 1
    fi
    echo "  ✓ K2 Daemon.app present: Info.plist, icon $icon, ${K2_DAEMON_HELPER_BUNDLE_ID}, v${want_version}, ${K2_DAEMON_HELPER_PTYD}, ${K2_DAEMON_HELPER_EXPORT}, ${K2_DAEMON_HELPER_DECKRENDER}, ${K2_DAEMON_HELPER_SCENERENDER}."
}

# k2_helper_ids_match_brand: the code identifiers this script signs with
# (K2RN_ID_* from release-names.sh, else K2's own defaults) are the ones
# scripts/brand-values.mjs makes for the brand being built (K2_BRAND_DIR,
# else brand/k2). Any difference is refused, naming the helper, before
# anything is signed: a build would otherwise sign a helper under one
# brand's id and check it as another's.
K2_HELPER_SCRIPT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
k2_helper_ids_match_brand() {
    local values run part have want bad=0
    if command -v bun >/dev/null 2>&1; then run=bun
    elif command -v node >/dev/null 2>&1; then run=node
    else echo "FATAL: neither bun nor node: the helper ids can't be checked against the brand" >&2; return 1
    fi
    values="$(cd "$K2_HELPER_SCRIPT_ROOT" && "$run" scripts/brand-values.mjs shell)" \
        || { echo "FATAL: the brand (${K2_BRAND_DIR:-brand/k2}) can't be read for its helper ids" >&2; return 1; }
    for part in "DAEMON=$K2_DAEMON_HELPER_BUNDLE_ID" "SCREEN=$K2_SCREEN_HELPER_BUNDLE_ID" \
        "PTYD=$K2_PTYD_IDENTIFIER" "EXPORT=$K2_EXPORT_IDENTIFIER" \
        "DECKRENDER=$K2_DECKRENDER_IDENTIFIER" "SCENERENDER=$K2_SCENERENDER_IDENTIFIER" \
        "CLI=$K2_K5_CLI_IDENTIFIER"; do
        have="${part#*=}"
        want="$(printf '%s\n' "$values" | sed -n "s/^BRAND_HELPER_ID_${part%%=*}='\\(.*\\)'\$/\\1/p")"
        if [ -z "$want" ] || [ "$have" != "$want" ]; then
            echo "FATAL: the ${part%%=*} helper would be signed as '$have', but the brand (${K2_BRAND_DIR:-brand/k2}) makes '${want:-nothing}'" >&2
            bad=1
        fi
    done
    return $bad
}

# k2_daemon_helper_sign APP IDENTITY ENTITLEMENTS
# Signs the nested k2-ptyd, k2-export, k2-deckrender and k2-scenerender
# (hardened runtime, NO entitlements: ptyd only forks/execs agents, the export
# worker and the two renderers only read stdin and write stdout; all link
# system libraries only), then the
# helper app (its main executable gets the daemon's entitlements + hardened
# runtime). The helper's seal covers both, so they must be signed first.
# Call BEFORE signing the outer APP.
k2_daemon_helper_sign() {
    local app="$1" identity="$2" entitlements="$3"
    local helper ptyd exp dr sr
    k2_helper_ids_match_brand || return 1
    helper="$(k2_daemon_helper_dir "$app")"
    ptyd="$(k2_daemon_helper_ptyd "$app")"
    exp="$(k2_daemon_helper_export "$app")"
    dr="$(k2_daemon_helper_deckrender "$app")"
    sr="$(k2_daemon_helper_scenerender "$app")"
    [ -x "$ptyd" ] || { echo "FATAL: k2-ptyd missing at $ptyd (assemble first)" >&2; return 1; }
    [ -x "$exp" ] || { echo "FATAL: k2-export missing at $exp (assemble first)" >&2; return 1; }
    [ -x "$dr" ] || { echo "FATAL: k2-deckrender missing at $dr (assemble first)" >&2; return 1; }
    [ -x "$sr" ] || { echo "FATAL: k2-scenerender missing at $sr (assemble first)" >&2; return 1; }
    codesign --force --options runtime --timestamp \
        --identifier "$K2_PTYD_IDENTIFIER" \
        --sign "$identity" \
        "$ptyd" || { echo "FATAL: codesign of $ptyd failed" >&2; return 1; }
    codesign --verify --strict "$ptyd" \
        || { echo "FATAL: $ptyd signature does not verify" >&2; return 1; }
    codesign --force --options runtime --timestamp \
        --identifier "$K2_EXPORT_IDENTIFIER" \
        --sign "$identity" \
        "$exp" || { echo "FATAL: codesign of $exp failed" >&2; return 1; }
    codesign --verify --strict "$exp" \
        || { echo "FATAL: $exp signature does not verify" >&2; return 1; }
    codesign --force --options runtime --timestamp \
        --identifier "$K2_DECKRENDER_IDENTIFIER" \
        --sign "$identity" \
        "$dr" || { echo "FATAL: codesign of $dr failed" >&2; return 1; }
    codesign --verify --strict "$dr" \
        || { echo "FATAL: $dr signature does not verify" >&2; return 1; }
    codesign --force --options runtime --timestamp \
        --identifier "$K2_SCENERENDER_IDENTIFIER" \
        --sign "$identity" \
        "$sr" || { echo "FATAL: codesign of $sr failed" >&2; return 1; }
    codesign --verify --strict "$sr" \
        || { echo "FATAL: $sr signature does not verify" >&2; return 1; }
    codesign --force --options runtime --timestamp \
        --entitlements "$entitlements" \
        --sign "$identity" \
        "$helper" || { echo "FATAL: codesign of $helper failed" >&2; return 1; }
    codesign --verify --strict "$helper" \
        || { echo "FATAL: $helper signature does not verify" >&2; return 1; }
    echo "  Signed K2 Daemon.app (+ k2-ptyd, k2-export, k2-deckrender, k2-scenerender)."
}

# k2_build_standalone_macos_daemon APP OUT [PROJECT_DIR]
# k2-ptyd (prd-k2-ptyd-v1 P84) and k2-export (vs-live §3.1) for the
# STANDALONE macOS daemon downloads (`k2-daemon-macos-aarch64`,
# `k2-daemon-macos-x86_64`: install-daemon.sh, `k2 daemon install`, daemon
# self-update). Those fetch only `k2-daemon`, so the daemon carries both
# signed helpers inside it.
#
# The embedded bytes are the k2-ptyd and k2-export ALREADY SIGNED in APP
# (Step 3: Developer ID, hardened runtime, no entitlements, <id>.ptyd and
# <id>.export), so the copies the daemon writes keep those signatures. Call
# it after Step 3. The app-bundled daemon is untouched and keeps using the
# nested helpers beside it.
#
# Modes (K2_STANDALONE_EMBED_MODE, default: macho):
#   macho  (R4 / A-V9, default) — compile k2-daemon ONCE per arch. Take the
#          already-built k2-daemon (target/[<triple>/]release/k2-daemon, or
#          the app's nested k2-daemon (falling back to target/[<triple>/]release/k2-daemon
#          only when the app bundle has no helper exe), strip its
#          LC_CODE_SIGNATURE, inject a page-aligned read-only non-executable
#          LC_SEGMENT_64 (__K2EMBED / __payload, K2_EMBED_V1 format) before
#          __LINKEDIT via host `k2-embed-pack`, re-sign ad-hoc with
#          `codesign -s - --force --identifier "$K2_DAEMON_HELPER_EXE"` (for
#          Apple Silicon AMFI), verify, and smoke-exec `--version` on native arch.
#          Eliminates the 2nd full compile + fat-LTO link and avoids any local
#          Intel compile in compute-Intel mode.
#   cargo  (legacy fallback): re-run `cargo build` with K2_PTYD_EMBED and
#          K2_EXPORT_EMBED (`include_bytes!`).
k2_build_standalone_macos_daemon() {
    local app="$1" out="$2" project="${3:-$PWD}" mode="${K2_STANDALONE_EMBED_MODE:-macho}" base
    _k2_standalone_embeds_signed "$app" || return 1
    case "$mode" in
        macho)
            base="$(_k2_standalone_base_daemon "$app" "$project")" || return 1
            _k2_standalone_pack "$base" "$(k2_daemon_helper_ptyd "$app")" "$(k2_daemon_helper_export "$app")" "$out" "$project" || return 1
            ;;
        cargo)
            _k2_standalone_cargo "$(k2_daemon_helper_ptyd "$app")" "$(k2_daemon_helper_export "$app")" "$out" "$project" || return 1
            ;;
        *)
            echo "FATAL: unknown K2_STANDALONE_EMBED_MODE='$mode' (expected macho or cargo)" >&2
            return 1
            ;;
    esac
    echo "  ✓ Standalone macOS daemon embeds the signed k2-ptyd and k2-export: $out"
}

# Locate the already-compiled base k2-daemon Mach-O for this arch: always
# prefer APP's nested k2-daemon first (exact shipped build; k2-embed-pack
# strips its LC_CODE_SIGNATURE cleanly before injecting __K2EMBED), falling
# back to target/[<triple>/]release/k2-daemon only when APP has no helper exe.
_k2_standalone_base_daemon() {
    local app="$1" project="$2" rel helper_exe
    helper_exe="$(k2_daemon_helper_exe "$app")"
    if [ -f "$helper_exe" ]; then
        printf '%s' "$helper_exe"
        return 0
    fi
    rel="${CARGO_TARGET_DIR:-target}/release"
    if [ -n "${K2_MAC_TARGET:-}" ]; then
        rel="${CARGO_TARGET_DIR:-target}/$K2_MAC_TARGET/release"
    fi
    case "$rel" in /*) ;; *) rel="$project/$rel" ;; esac
    if [ -f "$rel/k2-daemon" ]; then
        printf '%s' "$rel/k2-daemon"
        return 0
    fi
    echo "FATAL: no built k2-daemon found at $helper_exe or $rel/k2-daemon" >&2
    return 1
}

# Locate or build the host-native `k2-embed-pack` packer binary (pure Rust,
# zero C deps; never cross-targeted with K2_MAC_TARGET and isolated in its
# own target dir so it never locks target/).
_k2_embed_packer() {
    local project="$1" tdir packer
    if [ -n "${K2_EMBED_PACK_BIN:-}" ]; then
        [ -x "$K2_EMBED_PACK_BIN" ] || { echo "FATAL: K2_EMBED_PACK_BIN=$K2_EMBED_PACK_BIN is not executable" >&2; return 1; }
        printf '%s' "$K2_EMBED_PACK_BIN"
        return 0
    fi
    tdir="${CARGO_TARGET_DIR:-$project/target}/embed-pack"
    case "$tdir" in /*) ;; *) tdir="$project/$tdir" ;; esac
    packer="$tdir/release/k2-embed-pack"
    (
        cd "$project" || exit 1
        if declare -F k2_mac_build_env >/dev/null; then k2_mac_build_env >/dev/null; fi
        CARGO_TARGET_DIR="$tdir" cargo build --release -p k2-embed --bin k2-embed-pack >&2
    ) || { echo "FATAL: failed to build host k2-embed-pack" >&2; return 1; }
    [ -x "$packer" ] || { echo "FATAL: k2-embed-pack missing at $packer" >&2; return 1; }
    printf '%s' "$packer"
}

# k2_standalone_check_header_pad DAEMON_BIN [PROJECT_DIR]
# Fail fast right after k2-daemon links (ARM Step 2, Intel Step 7.2) and before
# Developer ID signing or Apple notarization if k2-daemon lacks the Mach-O header
# padding needed to inject __K2EMBED + reserve LC_CODE_SIGNATURE.
# Skipped cleanly when K2_STANDALONE_EMBED_MODE=cargo.
k2_standalone_check_header_pad() {
    local daemon="$1" project="${2:-$PWD}" mode="${K2_STANDALONE_EMBED_MODE:-macho}" packer out rc=0
    case "$mode" in
        cargo)
            echo "  Skipping Mach-O header-pad check (K2_STANDALONE_EMBED_MODE=cargo)."
            return 0
            ;;
        macho) ;;
        *)
            echo "FATAL: unknown K2_STANDALONE_EMBED_MODE='$mode' (expected macho or cargo)" >&2
            return 1
            ;;
    esac
    [ -f "$daemon" ] || { echo "FATAL: k2_standalone_check_header_pad: daemon binary missing at $daemon" >&2; return 1; }
    packer="$(_k2_embed_packer "$project")" || return 1
    out="$("$packer" check-header --daemon "$daemon" 2>&1)" || rc=$?
    if [ "$rc" -ne 0 ]; then
        echo "FATAL: $daemon failed Mach-O header-pad check (exit $rc): $out" >&2
        echo "  Link k2-daemon with -Wl,-headerpad,400 (crates/k2-daemon/build.rs), or set K2_STANDALONE_EMBED_MODE=cargo to use the legacy cargo embed fallback." >&2
        return 1
    fi
    echo "  $out"
}

# _k2_standalone_pack BASE PTYD EXPORT OUT PROJECT [MODE_FILE]: inject
# __K2EMBED/__payload into BASE, re-sign ad-hoc for Apple Silicon AMFI, and
# verify all invariants.
#
# If k2-embed-pack pack refuses specifically for insufficient Mach-O header
# padding (exit 65, or non-zero with "not enough Mach-O header padding"),
# logs a loud warning and falls back to _k2_standalone_cargo for this arch.
# Every other refusal fails loudly with no fallback.
_k2_standalone_pack() {
    local base="$1" ptyd="$2" exp="$3" out="$4" project="$5" mode_file="${6:-}"
    (
        cd "$project" || exit 1
        # shellcheck source=linux-ptyd-embed.sh
        . "$project/scripts/linux-ptyd-embed.sh"
        packer="$(_k2_embed_packer "$project")" || exit 1
        mkdir -p "$(dirname "$out")" || exit 1
        tmp="${out}.pack.$$.tmp"
        trap 'rm -f "$tmp"' EXIT
        pack_rc=0
        pack_out="$("$packer" pack --daemon "$base" --ptyd "$ptyd" --export "$exp" --out "$tmp" 2>&1)" || pack_rc=$?
        if [ "$pack_rc" -ne 0 ]; then
            printf '%s\n' "$pack_out" >&2
            if [ "$pack_rc" -eq 65 ] || [[ "$pack_out" == *"not enough Mach-O header padding"* ]]; then
                arch_label="${K2_MAC_TARGET:-$(uname -m)}"
                echo "WARNING: k2-embed-pack refused $base (arch=${arch_label}, exit=${pack_rc}): not enough Mach-O header padding; falling back to K2_STANDALONE_EMBED_MODE=cargo for this arch." >&2
                rm -f "$tmp"
                trap - EXIT
                [ -z "$mode_file" ] || printf 'cargo\n' > "$mode_file"
                _k2_standalone_cargo "$ptyd" "$exp" "$out" "$project" || exit 1
                exit 0
            fi
            echo "FATAL: k2-embed-pack failed for $base (exit $pack_rc)" >&2
            exit 1
        fi
        printf '%s\n' "$pack_out"
        [ -z "$mode_file" ] || printf 'macho\n' > "$mode_file"
        codesign -s - --force --identifier "$K2_DAEMON_HELPER_EXE" "$tmp" \
            || { echo "FATAL: ad-hoc codesign failed on packed standalone daemon" >&2; exit 1; }
        codesign --verify --strict "$tmp" \
            || { echo "FATAL: ad-hoc codesign verify failed on packed standalone daemon" >&2; exit 1; }
        "$packer" verify --daemon "$tmp" --ptyd "$ptyd" --export "$exp" --require-codesign \
            || { echo "FATAL: k2-embed-pack verify failed after ad-hoc codesign" >&2; exit 1; }
        K2_PTYD_EMBED="$ptyd"
        K2_EXPORT_EMBED="$exp"
        export K2_PTYD_EMBED K2_EXPORT_EMBED
        assert_daemon_embeds_ptyd "$tmp" || exit 1
        assert_daemon_embeds_export "$tmp" || exit 1
        if declare -F assert_daemon_oauth_not_placeholder >/dev/null; then
            assert_daemon_oauth_not_placeholder "$tmp" || exit 1
        fi
        k2_assert_no_build_paths "$tmp" || exit 1
        chmod 0755 "$tmp" || exit 1
        # Smoke-exec the ad-hoc signed packed daemon on native arch before
        # publishing so any AMFI SIGKILL (rc 137) or dyld load failure aborts
        # before replacing $out. Cross-arch packs skip execution cleanly.
        host_arch="$(uname -m)"
        case "$host_arch" in aarch64) host_arch="arm64" ;; esac
        case "${K2_MAC_TARGET:-}" in
            "") target_arch="$host_arch" ;;
            x86_64-*) target_arch="x86_64" ;;
            aarch64-*|arm64-*) target_arch="arm64" ;;
            *) target_arch="${K2_MAC_TARGET%%-*}" ;;
        esac
        if [ "$host_arch" = "$target_arch" ]; then
            exec_rc=0
            exec_out="$("$tmp" --version 2>&1)" || exec_rc=$?
            if [ "$exec_rc" -eq 137 ]; then
                echo "FATAL: packed standalone daemon SIGKILL'd at exec (137 = AMFI). Output: ${exec_out:0:400}" >&2
                exit 1
            fi
            if [ "$exec_rc" -eq 77 ] && [[ "$exec_out" == *"[k5-switch] "* ]]; then
                exec_rc=0
            fi
            [ "$exec_rc" -eq 0 ] \
                || { echo "FATAL: packed standalone daemon --version exited rc=$exec_rc: ${exec_out:0:400}" >&2; exit 1; }
        fi
        mv "$tmp" "$out" || exit 1
        trap - EXIT
    )
}

# The nested k2-ptyd and k2-export in APP are validly signed with their
# identifiers; nothing else is ever embedded.
_k2_standalone_embeds_signed() {
    local app="$1" ptyd pinfo exp einfo
    ptyd="$(k2_daemon_helper_ptyd "$app")"
    exp="$(k2_daemon_helper_export "$app")"
    [ -x "$ptyd" ] || { echo "FATAL: no signed k2-ptyd at $ptyd (sign the app first)" >&2; return 1; }
    codesign --verify --strict "$ptyd" \
        || { echo "FATAL: $ptyd is not validly signed; refusing to embed it" >&2; return 1; }
    pinfo="$(codesign -dv "$ptyd" 2>&1)" \
        || { echo "FATAL: codesign -dv $ptyd failed: $pinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_PTYD_IDENTIFIER}\$" <<<"$pinfo" \
        || { echo "FATAL: $ptyd is not ${K2_PTYD_IDENTIFIER}; refusing to embed it" >&2; return 1; }
    # The export worker rides inside it the same way (vs-live §3.1).
    [ -x "$exp" ] || { echo "FATAL: no signed k2-export at $exp (sign the app first)" >&2; return 1; }
    codesign --verify --strict "$exp" \
        || { echo "FATAL: $exp is not validly signed; refusing to embed it" >&2; return 1; }
    einfo="$(codesign -dv "$exp" 2>&1)" \
        || { echo "FATAL: codesign -dv $exp failed: $einfo" >&2; return 1; }
    grep -q "^Identifier=${K2_EXPORT_IDENTIFIER}\$" <<<"$einfo" \
        || { echo "FATAL: $exp is not ${K2_EXPORT_IDENTIFIER}; refusing to embed it" >&2; return 1; }
}

# _k2_standalone_cargo PTYD EXPORT OUT PROJECT: legacy Pass-2 cargo embed
# build (opt-in via K2_STANDALONE_EMBED_MODE=cargo).
_k2_standalone_cargo() {
    local ptyd="$1" exp="$2" out="$3" project="$4"
    (
        cd "$project" || exit 1
        # shellcheck source=linux-ptyd-embed.sh
        . "$project/scripts/linux-ptyd-embed.sh"
        # The same environment and package set as Step 2's build
        # (K2_MAC_SIDECAR_CARGO_ARGS), so only the embed differs: k2-core
        # and every other crate are reused; k2-daemon recompiles and links.
        if declare -F k2_mac_build_env >/dev/null; then k2_mac_build_env; fi
        # Step 2's path maps (the same checkout gives the same flags).
        k2_release_path_maps "$PWD" || exit 1
        K2_PTYD_EMBED="$ptyd"
        K2_REQUIRE_PTYD_EMBED=1
        K2_EXPORT_EMBED="$exp"
        K2_REQUIRE_EXPORT_EMBED=1
        export K2_PTYD_EMBED K2_REQUIRE_PTYD_EMBED K2_EXPORT_EMBED K2_REQUIRE_EXPORT_EMBED
        # K2_MAC_TARGET (the Intel Mac's daemon, k2-daemon-macos-x86_64):
        # the same cross target as its app's Step 2 build, so its crates are
        # reused too; empty = the host's own arch, as before.
        rel="${CARGO_TARGET_DIR:-target}/release"
        targs=()
        if [ -n "${K2_MAC_TARGET:-}" ]; then
            targs=(--target "$K2_MAC_TARGET")
            rel="${CARGO_TARGET_DIR:-target}/$K2_MAC_TARGET/release"
        fi
        k2_path_mapped cargo build --release "${K2_MAC_SIDECAR_CARGO_ARGS[@]}" ${targs[@]+"${targs[@]}"} \
            || { echo "FATAL: standalone k2-daemon build (embedding k2-ptyd) failed" >&2; exit 1; }
        assert_daemon_embeds_ptyd "$rel/k2-daemon" || exit 1
        assert_daemon_embeds_export "$rel/k2-daemon" || exit 1
        if declare -F assert_daemon_oauth_not_placeholder >/dev/null; then
            assert_daemon_oauth_not_placeholder "$rel/k2-daemon" || exit 1
        fi
        k2_assert_no_build_paths "$rel/k2-daemon" || exit 1
        cp "$rel/k2-daemon" "$out" || exit 1
    )
}

# ── The standalone daemon in the background (release.sh, 0.46.13) ──
# k2_standalone_macos_daemon_start APP STAGE_DIR [PROJECT_DIR]
#   Right after Step 3: the same signature checks as the foreground build,
#   then COPIES the signed k2-ptyd and k2-export (and base k2-daemon in
#   macho mode) to STAGE_DIR/embed/ (so nothing that happens to the app
#   later can change what gets embedded) and starts packing/building in the
#   background: the daemon lands at STAGE_DIR/k2-daemon, its output in
#   STAGE_DIR/build.log. Sets K2_STANDALONE_PID. STAGE_DIR must be absolute.
# k2_standalone_macos_daemon_poll STAGE_DIR
#   Between steps: 0 while it runs or after it succeeded; 1 (with the log's
#   tail) once it has failed, so the release stops before the next wait.
# k2_standalone_macos_daemon_finish APP STAGE_DIR OUT
#   Step 8.5: waits for it, then checks the daemon against the k2-ptyd and
#   k2-export that SHIP (the stapled app's: the embedded copies must be the
#   same bytes) and copies it to OUT. Fatal on any mismatch.
# k2_standalone_macos_daemon_kill
#   For the release's EXIT trap: stop a job nobody will collect.
_K2_HELPER_SCRIPTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Stop a background job and everything it started (cargo → rustc; bun →
# tauri → cargo). bash 3.2-safe: walks pgrep -P, children first. Also used
# by scripts/lib/build-binaries.sh.
k2_kill_tree() {
    local pid="$1" kid
    for kid in $(pgrep -P "$pid" 2>/dev/null); do k2_kill_tree "$kid"; done
    kill "$pid" 2>/dev/null || true
}

# k2_kill_tree_hard <pid> [grace seconds, default 3]: TERM to the whole tree,
# a bounded grace, then KILL to whatever is left of it (the tree read again:
# a parent may have started a child meanwhile). Never waits longer than the
# grace, so an EXIT trap that calls it always goes on (0.47.6).
_k2_tree_pids() {
    local kid
    printf '%s\n' "$1"
    for kid in $(pgrep -P "$1" 2>/dev/null); do _k2_tree_pids "$kid"; done
}
k2_kill_tree_hard() {
    local pid="$1" grace="${2:-3}" pids p i=0 alive
    pids="$(_k2_tree_pids "$pid")"
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    while [ "$i" -lt $((grace * 10)) ]; do
        alive=""
        for p in $pids; do kill -0 "$p" 2>/dev/null && alive="$alive $p"; done
        [ -n "$alive" ] || return 0
        sleep 0.1
        i=$((i + 1))
    done
    pids="$pids $(_k2_tree_pids "$pid")"
    for p in $pids; do kill -9 "$p" 2>/dev/null || true; done
    return 0
}

K2_STANDALONE_PID=""
K2_STANDALONE_RC=""
k2_standalone_macos_daemon_start() {
    local app="$1" stage="$2" project="${3:-$PWD}" mode="${K2_STANDALONE_EMBED_MODE:-macho}" base
    case "$stage" in /*) ;; *) echo "FATAL: k2_standalone_macos_daemon_start: STAGE_DIR must be absolute ($stage)" >&2; return 1 ;; esac
    _k2_standalone_embeds_signed "$app" || return 1
    case "$mode" in
        macho)
            base="$(_k2_standalone_base_daemon "$app" "$project")" || return 1
            rm -rf "$stage"
            mkdir -p "$stage/embed" || return 1
            cp -p "$base" "$stage/embed/k2-daemon" || return 1
            cp -p "$(k2_daemon_helper_ptyd "$app")" "$stage/embed/k2-ptyd" || return 1
            cp -p "$(k2_daemon_helper_export "$app")" "$stage/embed/k2-export" || return 1
            K2_STANDALONE_RC=""
            _k2_standalone_pack "$stage/embed/k2-daemon" "$stage/embed/k2-ptyd" "$stage/embed/k2-export" "$stage/k2-daemon" "$project" "$stage/embed-mode" \
                > "$stage/build.log" 2>&1 &
            K2_STANDALONE_PID=$!
            echo "  Standalone macOS daemon (Step 8.5's) now packs via __K2EMBED in the background (pid ${K2_STANDALONE_PID}; log $stage/build.log)."
            ;;
        cargo)
            rm -rf "$stage"
            mkdir -p "$stage/embed" || return 1
            printf 'cargo\n' > "$stage/embed-mode"
            cp -p "$(k2_daemon_helper_ptyd "$app")" "$stage/embed/k2-ptyd" || return 1
            cp -p "$(k2_daemon_helper_export "$app")" "$stage/embed/k2-export" || return 1
            K2_STANDALONE_RC=""
            _k2_standalone_cargo "$stage/embed/k2-ptyd" "$stage/embed/k2-export" "$stage/k2-daemon" "$project" \
                > "$stage/build.log" 2>&1 &
            K2_STANDALONE_PID=$!
            echo "  Standalone macOS daemon (Step 8.5's) now builds in the background (pid ${K2_STANDALONE_PID}; log $stage/build.log)."
            ;;
        *)
            echo "FATAL: unknown K2_STANDALONE_EMBED_MODE='$mode' (expected macho or cargo)" >&2
            return 1
            ;;
    esac
}

_k2_standalone_reap() {
    local stage="$1" rc=0
    [ -n "$K2_STANDALONE_PID" ] || return 0
    wait "$K2_STANDALONE_PID" || rc=$?
    K2_STANDALONE_PID=""
    K2_STANDALONE_RC="$rc"
    if [ "$rc" != 0 ]; then
        echo "FATAL: the background standalone daemon build failed (exit $rc). Last lines of $stage/build.log:" >&2
        tail -40 "$stage/build.log" >&2
    fi
    return 0
}

k2_standalone_macos_daemon_poll() {
    local stage="$1"
    if [ -n "$K2_STANDALONE_PID" ] && ! kill -0 "$K2_STANDALONE_PID" 2>/dev/null; then
        _k2_standalone_reap "$stage"
    fi
    [ -z "$K2_STANDALONE_RC" ] || [ "$K2_STANDALONE_RC" = 0 ]
}

# k2_standalone_macos_daemon_wait STAGE_DIR: block until it ends; 0 when it
# succeeded (or none ran), 1 (with the log's tail) when it failed.
k2_standalone_macos_daemon_wait() {
    local stage="$1" t0
    if [ -n "$K2_STANDALONE_PID" ]; then
        t0="$(date +%s)"
        _k2_standalone_reap "$stage"
        echo "  background standalone daemon build ended (waited $(( $(date +%s) - t0 ))s)."
    fi
    [ -z "$K2_STANDALONE_RC" ] || [ "$K2_STANDALONE_RC" = 0 ]
}

k2_standalone_macos_daemon_finish() {
    local app="$1" stage="$2" out="$3" t0 embed_mode=""
    t0="$(date +%s)"
    if [ -n "$K2_STANDALONE_PID" ]; then
        echo "  waiting for the background standalone daemon build..."
        _k2_standalone_reap "$stage"
        echo "  (waited $(( $(date +%s) - t0 ))s at Step 8.5)"
    fi
    [ "$K2_STANDALONE_RC" = 0 ] \
        || { echo "FATAL: no standalone daemon (background build exit: ${K2_STANDALONE_RC:-never started})" >&2; return 1; }
    grep -E '^( *(Compiling|Finished) |k2-embed-pack: |WARNING: )' "$stage/build.log" | sed 's/^ */  build: /' || true
    [ -f "$stage/embed-mode" ] && embed_mode="$(cat "$stage/embed-mode")"
    # What is embedded and packed must be what ships: the stapled app's signed files.
    # If macho packing fell back to cargo (insufficient header padding), the
    # output was rebuilt from source with include_bytes! rather than packed onto
    # $stage/embed/k2-daemon, while still embedding the exact shipped helpers.
    if [ "$embed_mode" != cargo ] && { [ "${K2_STANDALONE_EMBED_MODE:-macho}" = macho ] || [ -f "$stage/embed/k2-daemon" ]; }; then
        cmp -s "$stage/embed/k2-daemon" "$(k2_daemon_helper_exe "$app")" \
            || { echo "FATAL: the base k2-daemon packed into the standalone daemon is not the one in the shipped app" >&2; return 1; }
    fi
    cmp -s "$stage/embed/k2-ptyd" "$(k2_daemon_helper_ptyd "$app")" \
        || { echo "FATAL: the k2-ptyd embedded in the standalone daemon is not the one in the shipped app" >&2; return 1; }
    cmp -s "$stage/embed/k2-export" "$(k2_daemon_helper_export "$app")" \
        || { echo "FATAL: the k2-export embedded in the standalone daemon is not the one in the shipped app" >&2; return 1; }
    _k2_standalone_embeds_signed "$app" || return 1
    (
        # shellcheck source=linux-ptyd-embed.sh
        . "$_K2_HELPER_SCRIPTS_DIR/linux-ptyd-embed.sh"
        K2_PTYD_EMBED="$(k2_daemon_helper_ptyd "$app")"
        K2_EXPORT_EMBED="$(k2_daemon_helper_export "$app")"
        assert_daemon_embeds_ptyd "$stage/k2-daemon" || exit 1
        assert_daemon_embeds_export "$stage/k2-daemon" || exit 1
        if declare -F assert_daemon_oauth_not_placeholder >/dev/null; then
            assert_daemon_oauth_not_placeholder "$stage/k2-daemon" || exit 1
        fi
    ) || return 1
    cp "$stage/k2-daemon" "$out" || return 1
    echo "  ✓ Standalone macOS daemon embeds the shipped, signed k2-ptyd and k2-export: $out"
}

k2_standalone_macos_daemon_kill() {
    [ -n "$K2_STANDALONE_PID" ] || return 0
    k2_kill_tree "$K2_STANDALONE_PID"
    wait "$K2_STANDALONE_PID" 2>/dev/null || true
    K2_STANDALONE_PID=""
}

# ── Scan memoization (R3f) ─────────────────────────────────────────────
# Step 4 / Step 7.2 call six *_verify_shipped* helpers back-to-back on the
# same stapled .app, and Step 5 / Step 7.2 call six *_verify_tarball* helpers
# back-to-back on the same update .tar.gz. Memoize the passing `spctl
# --assess` verdict and the `tar -tvzf` listing per (canonical path + stat
# fingerprint + binary path/stat) so each runs once per arch instead of 6x.
# Failures are never cached; any change on disk or stub swap invalidates the
# key; K2_NO_SCAN_CACHE=1 disables caching.
_K2_SPCTL_CACHE_KEY=""
_K2_TAR_LIST_CACHE_KEY=""
_K2_TAR_LISTING=""

_k2_stat_fp() {
    local p="$1"
    [ -e "$p" ] || { printf 'missing'; return 0; }
    stat -f '%d:%i:%z:%Fm' "$p" 2>/dev/null \
        || stat -c '%d:%i:%s:%y' "$p" 2>/dev/null \
        || printf 'unknown'
}

_k2_spctl_key() {
    local app="$1" canon bin fp_app fp_macos fp_plist fp_cr1 fp_cr2 fp_bin
    canon="$(cd "$app" 2>/dev/null && pwd -P)" || return 1
    bin="$(command -v spctl 2>/dev/null || true)"
    fp_app="$(_k2_stat_fp "$canon")"
    fp_macos="$(_k2_stat_fp "$canon/Contents/MacOS")"
    fp_plist="$(_k2_stat_fp "$canon/Contents/Info.plist")"
    fp_cr1="$(_k2_stat_fp "$canon/Contents/_CodeSignature/CodeResources")"
    fp_cr2="$(_k2_stat_fp "$canon/Contents/CodeResources")"
    fp_bin="$(_k2_stat_fp "$bin")"
    case "$fp_app|$fp_macos|$fp_plist|$fp_cr1|$fp_cr2|$fp_bin" in *unknown*) return 1 ;; esac
    printf '%s|%s|%s|%s|%s|%s|%s|%s' "$canon" "$fp_app" "$fp_macos" "$fp_plist" "$fp_cr1" "$fp_cr2" "$bin" "$fp_bin"
}

_k2_spctl_cached_ok() {
    [ "${K2_NO_SCAN_CACHE:-0}" = "1" ] && return 1
    local key
    key="$(_k2_spctl_key "$1")" || return 1
    [ -n "$_K2_SPCTL_CACHE_KEY" ] && [ "$_K2_SPCTL_CACHE_KEY" = "$key" ]
}

_k2_spctl_cache_mark() {
    [ "${K2_NO_SCAN_CACHE:-0}" = "1" ] && return 0
    local key
    key="$(_k2_spctl_key "$1")" || return 0
    _K2_SPCTL_CACHE_KEY="$key"
}

_k2_spctl_assess_cached() {
    local app="$1" what="$2"
    if _k2_spctl_cached_ok "$app"; then
        return 0
    fi
    spctl --assess --type execute "$app" \
        || { echo "FATAL: Gatekeeper rejects the notarized app (${what})" >&2; return 1; }
    _k2_spctl_cache_mark "$app"
}

# Populates _K2_TAR_LISTING in the caller's shell (do not call inside $(...)).
_k2_tar_list_cached() {
    local tgz="$1" dir base canon bin fp_tgz fp_bin key="" listing
    dir="$(dirname "$tgz")"
    base="$(basename "$tgz")"
    if canon="$(cd "$dir" 2>/dev/null && printf '%s/%s' "$(pwd -P)" "$base")"; then
        bin="$(command -v tar 2>/dev/null || true)"
        fp_tgz="$(_k2_stat_fp "$canon")"
        fp_bin="$(_k2_stat_fp "$bin")"
        case "$fp_tgz|$fp_bin" in
            *unknown*) key="" ;;
            *) key="$canon|$fp_tgz|$bin|$fp_bin" ;;
        esac
    fi
    if [ "${K2_NO_SCAN_CACHE:-0}" != "1" ] && [ -n "$key" ] && [ "$_K2_TAR_LIST_CACHE_KEY" = "$key" ]; then
        return 0
    fi
    listing="$(tar -tvzf "$tgz")" || return 1
    _K2_TAR_LISTING="$listing"
    if [ "${K2_NO_SCAN_CACHE:-0}" != "1" ] && [ -n "$key" ]; then
        _K2_TAR_LIST_CACHE_KEY="$key"
    else
        _K2_TAR_LIST_CACHE_KEY=""
    fi
}

# k2_daemon_helper_verify_shipped_ptyd APP
# k2-ptyd (prd-k2-ptyd-v1 P2): after notarization + staple, the app users
# install still carries the nested k2-ptyd intact — same identifier, a
# signature that verifies strictly inside the stapled bundle, and Gatekeeper
# accepts the bundle that contains it. Agents survive updates only if the
# daemon finds this binary beside it.
k2_daemon_helper_verify_shipped_ptyd() {
    local app="$1" ptyd pinfo
    ptyd="$(k2_daemon_helper_ptyd "$app")"
    [ -x "$ptyd" ] || { echo "FATAL: the notarized app has no k2-ptyd at $ptyd" >&2; return 1; }
    codesign --verify --strict "$ptyd" \
        || { echo "FATAL: k2-ptyd in the notarized app does not verify" >&2; return 1; }
    pinfo="$(codesign -dv "$ptyd" 2>&1)" \
        || { echo "FATAL: codesign -dv $ptyd failed: $pinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_PTYD_IDENTIFIER}\$" <<<"$pinfo" \
        || { echo "FATAL: k2-ptyd in the notarized app is not ${K2_PTYD_IDENTIFIER}" >&2; return 1; }
    _k2_spctl_assess_cached "$app" "with its k2-ptyd" || return 1
    echo "  ✓ Notarized app ships a signed k2-ptyd (Gatekeeper accepts it)."
}

# k2_daemon_helper_verify_shipped_export APP
# The export worker, as k2_daemon_helper_verify_shipped_ptyd checks k2-ptyd:
# after notarization + staple the nested k2-export is intact, signed as
# dev.k2.app.export, and Gatekeeper accepts the bundle.
k2_daemon_helper_verify_shipped_export() {
    local app="$1" exp einfo
    exp="$(k2_daemon_helper_export "$app")"
    [ -x "$exp" ] || { echo "FATAL: the notarized app has no k2-export at $exp" >&2; return 1; }
    codesign --verify --strict "$exp" \
        || { echo "FATAL: k2-export in the notarized app does not verify" >&2; return 1; }
    einfo="$(codesign -dv "$exp" 2>&1)" \
        || { echo "FATAL: codesign -dv $exp failed: $einfo" >&2; return 1; }
    grep -q "^Identifier=${K2_EXPORT_IDENTIFIER}\$" <<<"$einfo" \
        || { echo "FATAL: k2-export in the notarized app is not ${K2_EXPORT_IDENTIFIER}" >&2; return 1; }
    _k2_spctl_assess_cached "$app" "with its k2-export" || return 1
    echo "  ✓ Notarized app ships a signed k2-export (Gatekeeper accepts it)."
}

# k2_daemon_helper_verify_shipped_deckrender APP
# The slide renderer, as k2_daemon_helper_verify_shipped_export checks
# k2-export: after notarization + staple the nested k2-deckrender is intact,
# signed as dev.k2.app.deckrender, and Gatekeeper accepts the bundle.
k2_daemon_helper_verify_shipped_deckrender() {
    local app="$1" dr dinfo
    dr="$(k2_daemon_helper_deckrender "$app")"
    [ -x "$dr" ] || { echo "FATAL: the notarized app has no k2-deckrender at $dr" >&2; return 1; }
    codesign --verify --strict "$dr" \
        || { echo "FATAL: k2-deckrender in the notarized app does not verify" >&2; return 1; }
    dinfo="$(codesign -dv "$dr" 2>&1)" \
        || { echo "FATAL: codesign -dv $dr failed: $dinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_DECKRENDER_IDENTIFIER}\$" <<<"$dinfo" \
        || { echo "FATAL: k2-deckrender in the notarized app is not ${K2_DECKRENDER_IDENTIFIER}" >&2; return 1; }
    _k2_spctl_assess_cached "$app" "with its k2-deckrender" || return 1
    echo "  ✓ Notarized app ships a signed k2-deckrender (Gatekeeper accepts it)."
}

# k2_daemon_helper_verify_shipped_scenerender APP
# The 3D stills renderer, as k2_daemon_helper_verify_shipped_deckrender checks
# k2-deckrender: after notarization + staple the nested k2-scenerender is
# intact, signed as dev.k2.app.scenerender, and Gatekeeper accepts the bundle.
k2_daemon_helper_verify_shipped_scenerender() {
    local app="$1" sr sinfo
    sr="$(k2_daemon_helper_scenerender "$app")"
    [ -x "$sr" ] || { echo "FATAL: the notarized app has no k2-scenerender at $sr" >&2; return 1; }
    codesign --verify --strict "$sr" \
        || { echo "FATAL: k2-scenerender in the notarized app does not verify" >&2; return 1; }
    sinfo="$(codesign -dv "$sr" 2>&1)" \
        || { echo "FATAL: codesign -dv $sr failed: $sinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_SCENERENDER_IDENTIFIER}\$" <<<"$sinfo" \
        || { echo "FATAL: k2-scenerender in the notarized app is not ${K2_SCENERENDER_IDENTIFIER}" >&2; return 1; }
    _k2_spctl_assess_cached "$app" "with its k2-scenerender" || return 1
    echo "  ✓ Notarized app ships a signed k2-scenerender (Gatekeeper accepts it)."
}

# k2_daemon_helper_verify_tarball_scenerender TARBALL
# The update bundle holds the nested k2-scenerender beside the daemon, executable.
k2_daemon_helper_verify_tarball_scenerender() {
    local tgz="$1" want
    want="${K2_MAC_APP_NAME}/Contents/Helpers/${K2_DAEMON_HELPER_APP}/Contents/MacOS/${K2_DAEMON_HELPER_SCENERENDER}"
    _k2_tar_list_cached "$tgz" \
        || { echo "FATAL: cannot list $tgz" >&2; return 1; }
    grep -F -- "$want" <<<"$_K2_TAR_LISTING" | grep -q '^-rwx' \
        || { echo "FATAL: $tgz has no executable $want" >&2; return 1; }
    echo "  ✓ Update bundle carries ${want}."
}

# k2_daemon_helper_verify_tarball_deckrender TARBALL
# The update bundle holds the nested k2-deckrender beside the daemon, executable.
k2_daemon_helper_verify_tarball_deckrender() {
    local tgz="$1" want
    want="${K2_MAC_APP_NAME}/Contents/Helpers/${K2_DAEMON_HELPER_APP}/Contents/MacOS/${K2_DAEMON_HELPER_DECKRENDER}"
    _k2_tar_list_cached "$tgz" \
        || { echo "FATAL: cannot list $tgz" >&2; return 1; }
    grep -F -- "$want" <<<"$_K2_TAR_LISTING" | grep -q '^-rwx' \
        || { echo "FATAL: $tgz has no executable $want" >&2; return 1; }
    echo "  ✓ Update bundle carries ${want}."
}

# k2_daemon_helper_verify_tarball_export TARBALL
# The update bundle holds the nested k2-export beside the daemon, executable.
k2_daemon_helper_verify_tarball_export() {
    local tgz="$1" want
    want="${K2_MAC_APP_NAME}/Contents/Helpers/${K2_DAEMON_HELPER_APP}/Contents/MacOS/${K2_DAEMON_HELPER_EXPORT}"
    _k2_tar_list_cached "$tgz" \
        || { echo "FATAL: cannot list $tgz" >&2; return 1; }
    grep -F -- "$want" <<<"$_K2_TAR_LISTING" | grep -q '^-rwx' \
        || { echo "FATAL: $tgz has no executable $want" >&2; return 1; }
    echo "  ✓ Update bundle carries ${want}."
}

# k2_daemon_helper_verify_tarball_ptyd TARBALL
# The update bundle (K2.app.tar.gz, what the desktop updater installs) holds
# the nested k2-ptyd at the path the daemon looks for, executable.
k2_daemon_helper_verify_tarball_ptyd() {
    local tgz="$1" want
    want="${K2_MAC_APP_NAME}/Contents/Helpers/${K2_DAEMON_HELPER_APP}/Contents/MacOS/${K2_DAEMON_HELPER_PTYD}"
    _k2_tar_list_cached "$tgz" \
        || { echo "FATAL: cannot list $tgz" >&2; return 1; }
    grep -F -- "$want" <<<"$_K2_TAR_LISTING" | grep -q '^-rwx' \
        || { echo "FATAL: $tgz has no executable $want" >&2; return 1; }
    echo "  ✓ Update bundle carries ${want}."
}

# k2_daemon_helper_verify_signed APP
# After the outer APP is signed: deep-verify, check the helper kept its
# identifier + entitlements, and exec the daemon past AMFI (`--version`
# exits 0 without starting the server; rc 137 = AMFI SIGKILL).
k2_daemon_helper_verify_signed() {
    local app="$1"
    local helper exe out rc info ents
    helper="$(k2_daemon_helper_dir "$app")"
    exe="$(k2_daemon_helper_exe "$app")"

    codesign --verify --deep --strict "$app" \
        || { echo "FATAL: $app does not deep-verify after signing" >&2; return 1; }
    # Capture first, then grep: `codesign | grep -q` can SIGPIPE under pipefail.
    info="$(codesign -dv "$helper" 2>&1)" \
        || { echo "FATAL: codesign -dv $helper failed: $info" >&2; return 1; }
    ents="$(codesign -d --entitlements - "$helper" 2>/dev/null)" \
        || { echo "FATAL: cannot read helper entitlements" >&2; return 1; }
    grep -q "^Identifier=${K2_DAEMON_HELPER_BUNDLE_ID}\$" <<<"$info" \
        || { echo "FATAL: helper code identifier is not ${K2_DAEMON_HELPER_BUNDLE_ID}" >&2; return 1; }
    grep -q "flags=.*runtime" <<<"$info" \
        || { echo "FATAL: helper is not signed with the hardened runtime" >&2; return 1; }
    grep -q "com.apple.security.cs.disable-library-validation" <<<"$ents" \
        || { echo "FATAL: helper lost the daemon entitlements" >&2; return 1; }
    # K2 vault (VS14): the daemon holds the vault key; nothing may attach to
    # or inject into it.
    if grep -qE "get-task-allow|allow-dyld-environment-variables|cs.allow-jit|allow-unsigned-executable-memory" <<<"$ents"; then
        echo "FATAL: K2 Daemon.app carries an entitlement it must not have (debugger/dyld/JIT)" >&2
        return 1
    fi

    rc=0
    out="$("$exe" --version 2>&1)" || rc=$?
    if [ "$rc" -eq 137 ]; then
        echo "FATAL: signed k2-daemon SIGKILL'd at exec (137 = AMFI). Output: ${out:0:400}" >&2
        return 1
    fi
    # A daemon of a brand that carries the switch to K5 (the K2 bridge),
    # built on a Mac that already switched to K5, stops at its first check
    # before reading any argument (exit 77, "[k5-switch] this computer runs
    # K5 now"). It ran past AMFI to its own code, which is what this check
    # proves, so that answer passes too.
    if [ "$rc" -eq 77 ] && [[ "$out" == *"[k5-switch] "* ]]; then
        echo "  signed k2-daemon ran (this Mac runs K5, so it stopped at its first check: exit 77)"
        rc=0
    fi
    [ "$rc" -eq 0 ] || { echo "FATAL: signed k2-daemon --version exited rc=$rc: ${out:0:400}" >&2; return 1; }

    # k2-ptyd: same Team ID as the daemon, hardened runtime, no
    # entitlements at all (it holds agent PTYs; nothing may attach to it),
    # and it execs past AMFI.
    local ptyd pinfo pents team pteam pout prc
    ptyd="$(k2_daemon_helper_ptyd "$app")"
    pinfo="$(codesign -dv "$ptyd" 2>&1)" \
        || { echo "FATAL: codesign -dv $ptyd failed: $pinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_PTYD_IDENTIFIER}\$" <<<"$pinfo" \
        || { echo "FATAL: k2-ptyd code identifier is not ${K2_PTYD_IDENTIFIER}" >&2; return 1; }
    grep -q "flags=.*runtime" <<<"$pinfo" \
        || { echo "FATAL: k2-ptyd is not signed with the hardened runtime" >&2; return 1; }
    team="$(sed -n 's/^TeamIdentifier=//p' <<<"$info")"
    pteam="$(sed -n 's/^TeamIdentifier=//p' <<<"$pinfo")"
    { [ -n "$team" ] && [ "$team" != "not set" ] && [ "$team" = "$pteam" ]; } \
        || { echo "FATAL: k2-ptyd Team ID '$pteam' differs from the daemon's '$team'" >&2; return 1; }
    pents="$(codesign -d --entitlements - "$ptyd" 2>/dev/null)" \
        || { echo "FATAL: cannot read k2-ptyd entitlements" >&2; return 1; }
    if grep -q "<key>" <<<"$pents"; then
        echo "FATAL: k2-ptyd carries entitlements; it must have none" >&2
        return 1
    fi
    prc=0
    pout="$("$ptyd" --version 2>&1)" || prc=$?
    if [ "$prc" -eq 137 ]; then
        echo "FATAL: signed k2-ptyd SIGKILL'd at exec (137 = AMFI). Output: ${pout:0:400}" >&2
        return 1
    fi
    [ "$prc" -eq 0 ] || { echo "FATAL: signed k2-ptyd --version exited rc=$prc: ${pout:0:400}" >&2; return 1; }

    # k2-export: as k2-ptyd (it parses hostile bytes; nothing may attach to
    # it, and it holds no entitlement).
    local exp einfo eents eteam eout erc
    exp="$(k2_daemon_helper_export "$app")"
    einfo="$(codesign -dv "$exp" 2>&1)" \
        || { echo "FATAL: codesign -dv $exp failed: $einfo" >&2; return 1; }
    grep -q "^Identifier=${K2_EXPORT_IDENTIFIER}\$" <<<"$einfo" \
        || { echo "FATAL: k2-export code identifier is not ${K2_EXPORT_IDENTIFIER}" >&2; return 1; }
    grep -q "flags=.*runtime" <<<"$einfo" \
        || { echo "FATAL: k2-export is not signed with the hardened runtime" >&2; return 1; }
    eteam="$(sed -n 's/^TeamIdentifier=//p' <<<"$einfo")"
    [ "$team" = "$eteam" ] \
        || { echo "FATAL: k2-export Team ID '$eteam' differs from the daemon's '$team'" >&2; return 1; }
    eents="$(codesign -d --entitlements - "$exp" 2>/dev/null)" \
        || { echo "FATAL: cannot read k2-export entitlements" >&2; return 1; }
    if grep -q "<key>" <<<"$eents"; then
        echo "FATAL: k2-export carries entitlements; it must have none" >&2
        return 1
    fi
    erc=0
    eout="$("$exp" --version 2>&1)" || erc=$?
    if [ "$erc" -eq 137 ]; then
        echo "FATAL: signed k2-export SIGKILL'd at exec (137 = AMFI). Output: ${eout:0:400}" >&2
        return 1
    fi
    [ "$erc" -eq 0 ] || { echo "FATAL: signed k2-export --version exited rc=$erc: ${eout:0:400}" >&2; return 1; }

    # k2-deckrender: as k2-export (it parses hostile .pptx bytes; nothing may
    # attach to it, and it holds no entitlement).
    local dr dinfo dents dteam dout drc
    dr="$(k2_daemon_helper_deckrender "$app")"
    dinfo="$(codesign -dv "$dr" 2>&1)" \
        || { echo "FATAL: codesign -dv $dr failed: $dinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_DECKRENDER_IDENTIFIER}\$" <<<"$dinfo" \
        || { echo "FATAL: k2-deckrender code identifier is not ${K2_DECKRENDER_IDENTIFIER}" >&2; return 1; }
    grep -q "flags=.*runtime" <<<"$dinfo" \
        || { echo "FATAL: k2-deckrender is not signed with the hardened runtime" >&2; return 1; }
    dteam="$(sed -n 's/^TeamIdentifier=//p' <<<"$dinfo")"
    [ "$team" = "$dteam" ] \
        || { echo "FATAL: k2-deckrender Team ID '$dteam' differs from the daemon's '$team'" >&2; return 1; }
    dents="$(codesign -d --entitlements - "$dr" 2>/dev/null)" \
        || { echo "FATAL: cannot read k2-deckrender entitlements" >&2; return 1; }
    if grep -q "<key>" <<<"$dents"; then
        echo "FATAL: k2-deckrender carries entitlements; it must have none" >&2
        return 1
    fi
    drc=0
    dout="$("$dr" --version 2>&1)" || drc=$?
    if [ "$drc" -eq 137 ]; then
        echo "FATAL: signed k2-deckrender SIGKILL'd at exec (137 = AMFI). Output: ${dout:0:400}" >&2
        return 1
    fi
    [ "$drc" -eq 0 ] || { echo "FATAL: signed k2-deckrender --version exited rc=$drc: ${dout:0:400}" >&2; return 1; }

    # k2-scenerender: as k2-deckrender (it parses untrusted scene bytes;
    # nothing may attach to it, and it holds no entitlement).
    local sr sinfo sents steam sout src
    sr="$(k2_daemon_helper_scenerender "$app")"
    sinfo="$(codesign -dv "$sr" 2>&1)" \
        || { echo "FATAL: codesign -dv $sr failed: $sinfo" >&2; return 1; }
    grep -q "^Identifier=${K2_SCENERENDER_IDENTIFIER}\$" <<<"$sinfo" \
        || { echo "FATAL: k2-scenerender code identifier is not ${K2_SCENERENDER_IDENTIFIER}" >&2; return 1; }
    grep -q "flags=.*runtime" <<<"$sinfo" \
        || { echo "FATAL: k2-scenerender is not signed with the hardened runtime" >&2; return 1; }
    steam="$(sed -n 's/^TeamIdentifier=//p' <<<"$sinfo")"
    [ "$team" = "$steam" ] \
        || { echo "FATAL: k2-scenerender Team ID '$steam' differs from the daemon's '$team'" >&2; return 1; }
    sents="$(codesign -d --entitlements - "$sr" 2>/dev/null)" \
        || { echo "FATAL: cannot read k2-scenerender entitlements" >&2; return 1; }
    if grep -q "<key>" <<<"$sents"; then
        echo "FATAL: k2-scenerender carries entitlements; it must have none" >&2
        return 1
    fi
    src=0
    sout="$("$sr" --version 2>&1)" || src=$?
    if [ "$src" -eq 137 ]; then
        echo "FATAL: signed k2-scenerender SIGKILL'd at exec (137 = AMFI). Output: ${sout:0:400}" >&2
        return 1
    fi
    [ "$src" -eq 0 ] || { echo "FATAL: signed k2-scenerender --version exited rc=$src: ${sout:0:400}" >&2; return 1; }
    echo "  ✓ K2 Daemon.app signed (runtime + entitlements); daemon execs past AMFI: $out; $pout; $eout; $dout; $sout (runtime, no entitlements, team $pteam)"
}

# ── The k5 command's program (Contents/MacOS/k5-cli) ───────────────────
# Shipped off by default (only the owner's "New k5 command (Beta)" switch
# runs it; k2-client's cli_install decides, never a script). Signed with
# the same Developer ID as the other helpers, with its OWN identifier,
# hardened runtime and NO entitlements (so no keychain access group): it
# is never the daemon's identity. Notarized with the app (it is inside the
# zip Step 4 submits).
K2_K5_CLI_EXE="k5-cli"
# The brand's (release-names.sh K2RN_ID_CLI: <bundle id>.cli); unset, and
# under K2's own bundle id, it is dev.k2.app.k5-cli, what K2 has shipped.
K2_K5_CLI_IDENTIFIER="${K2RN_ID_CLI:-dev.k2.app.k5-cli}"

k2_k5_cli_path() {
    printf '%s/Contents/MacOS/%s' "$1" "$K2_K5_CLI_EXE"
}

# k2_k5_cli_sign APP IDENTITY: before the outer app is signed.
k2_k5_cli_sign() {
    local app="$1" identity="$2" bin
    k2_helper_ids_match_brand || return 1
    bin="$(k2_k5_cli_path "$app")"
    [ -x "$bin" ] || { echo "FATAL: no k5-cli at $bin" >&2; return 1; }
    [ "$K2_K5_CLI_IDENTIFIER" != "$K2_DAEMON_HELPER_BUNDLE_ID" ] \
        || { echo "FATAL: k5-cli must never be signed as the daemon ($K2_DAEMON_HELPER_BUNDLE_ID)" >&2; return 1; }
    codesign --force --options runtime --timestamp \
        --identifier "$K2_K5_CLI_IDENTIFIER" \
        --sign "$identity" \
        "$bin" || { echo "FATAL: codesign of $bin failed" >&2; return 1; }
}

# k2_k5_cli_check_signature APP WHERE: the one signature check every step
# runs on APP's k5-cli (WHERE names the step in its errors, e.g. " in the
# notarized app"). It is present and executable, verifies strictly, has
# its own identifier (never the daemon's), the hardened runtime, the
# daemon's Team ID and no entitlements. On success it sets
# K2_K5_CLI_TEAM to that Team ID and prints nothing.
k2_k5_cli_check_signature() {
    local app="$1" where="$2" bin info team dteam ents
    bin="$(k2_k5_cli_path "$app")"
    [ -x "$bin" ] || { echo "FATAL: no k5-cli${where} at $bin" >&2; return 1; }
    codesign --verify --strict "$bin" \
        || { echo "FATAL: k5-cli${where} does not verify" >&2; return 1; }
    info="$(codesign -dv "$bin" 2>&1)" \
        || { echo "FATAL: codesign -dv $bin failed: $info" >&2; return 1; }
    grep -q "^Identifier=${K2_K5_CLI_IDENTIFIER}\$" <<<"$info" \
        || { echo "FATAL: k5-cli${where} code identifier is not $K2_K5_CLI_IDENTIFIER" >&2; return 1; }
    if grep -q "^Identifier=${K2_DAEMON_HELPER_BUNDLE_ID}\$" <<<"$info"; then
        echo "FATAL: k5-cli${where} is signed as the daemon" >&2
        return 1
    fi
    grep -q "flags=.*runtime" <<<"$info" \
        || { echo "FATAL: k5-cli${where} is not signed with the hardened runtime" >&2; return 1; }
    team="$(sed -n 's/^TeamIdentifier=//p' <<<"$info")"
    dteam="$(codesign -dv "$(k2_daemon_helper_exe "$app")" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
    [ -n "$team" ] && [ "$team" = "$dteam" ] \
        || { echo "FATAL: k5-cli${where} Team ID '$team' differs from the daemon's '$dteam'" >&2; return 1; }
    ents="$(codesign -d --entitlements - "$bin" 2>/dev/null)" \
        || { echo "FATAL: cannot read k5-cli${where} entitlements" >&2; return 1; }
    if grep -q "<key>" <<<"$ents"; then
        echo "FATAL: k5-cli${where} carries entitlements (a keychain access group among them?); it must have none" >&2
        return 1
    fi
    K2_K5_CLI_TEAM="$team"
}

# k2_k5_cli_verify_signed APP: after the outer app is signed. The
# signature check, then it execs past AMFI and answers `k2 <version>`
# with cli/k2's version (its own --version; it reaches no daemon).
k2_k5_cli_verify_signed() {
    local app="$1" bin out rc=0 want
    bin="$(k2_k5_cli_path "$app")"
    k2_k5_cli_check_signature "$app" "" || return 1
    want="$(sed -n 's/^K2_CLI_VERSION="\(.*\)"$/\1/p' cli/k2 | head -n1)"
    # stdout only: a note on stderr (another brand's server on this Mac, as on
    # the build Mac while it still runs K2) is not the version line.
    local err
    err="$(mktemp "${TMPDIR:-/tmp}/k2-k5-cli-ver.XXXXXX")" || { echo "FATAL: cannot make a temp file" >&2; return 1; }
    out="$("$bin" --version 2>"$err")" || rc=$?
    if [ "$rc" -eq 137 ]; then
        echo "FATAL: signed k5-cli SIGKILL'd at exec (137 = AMFI). Output: ${out:0:400} $(head -c 400 "$err")" >&2
        rm -f "$err"; return 1
    fi
    # The note goes to stderr on this line; a CLI that prints it on stdout
    # (the K2 bridge's, "note: this k2 command is another brand's…") still
    # answers its version on the line after it.
    out="$(printf '%s\n' "$out" | grep -v '^note: ' || true)"
    [ "$rc" -eq 0 ] && [ "$out" = "$K2_K5_CLI_NAME $want" ] \
        || { echo "FATAL: signed k5-cli --version said '${out:0:200}' (stderr: $(head -c 200 "$err")) (rc=$rc), want '$K2_K5_CLI_NAME $want'" >&2; rm -f "$err"; return 1; }
    rm -f "$err"
    echo "  ✓ k5-cli signed as $K2_K5_CLI_IDENTIFIER (runtime, no entitlements, team $K2_K5_CLI_TEAM); execs past AMFI: $out"
}

# k2_k5_cli_verify_shipped APP: after notarization + staple, the app users
# install still carries a k5-cli that passes the signature check, and
# Gatekeeper accepts the bundle.
k2_k5_cli_verify_shipped() {
    local app="$1"
    k2_k5_cli_check_signature "$app" " in the notarized app" || return 1
    if ! _k2_spctl_cached_ok "$app"; then
    spctl --assess --type execute "$app" \
        || { echo "FATAL: Gatekeeper rejects the notarized app (with its k5-cli)" >&2; return 1; }
        _k2_spctl_cache_mark "$app"
    fi
    echo "  ✓ Notarized app ships a signed k5-cli (Gatekeeper accepts it)."
}

# k2_k5_cli_verify_tarball TARBALL: the update bundle holds k5-cli,
# executable, where cli_install looks for it, and the unpacked k5-cli +
# daemon (in a temporary folder, removed after) pass the signature check.
k2_k5_cli_verify_tarball() {
    local tgz="$1" want dexe dir rc=0
    want="${K2_MAC_APP_NAME}/Contents/MacOS/${K2_K5_CLI_EXE}"
    dexe="${K2_MAC_APP_NAME}/Contents/Helpers/${K2_DAEMON_HELPER_APP}/Contents/MacOS/${K2_DAEMON_HELPER_EXE}"
    _k2_tar_list_cached "$tgz" \
        || { echo "FATAL: cannot list $tgz" >&2; return 1; }
    grep -F -- "$want" <<<"$_K2_TAR_LISTING" | grep -q '^-rwx' \
        || { echo "FATAL: $tgz has no executable $want" >&2; return 1; }
    dir="$(mktemp -d "${TMPDIR:-/tmp}/k2-k5-tarball.XXXXXX")" \
        || { echo "FATAL: cannot make a folder to unpack $tgz" >&2; return 1; }
    if tar -xzf "$tgz" -C "$dir" "$want" "$dexe"; then
        k2_k5_cli_check_signature "$dir/$K2_MAC_APP_NAME" " in the update bundle" || rc=1
    else
        echo "FATAL: cannot unpack $tgz" >&2
        rc=1
    fi
    rm -rf "$dir"
    [ "$rc" -eq 0 ] || return 1
    echo "  ✓ Update bundle carries ${want}, signed as $K2_K5_CLI_IDENTIFIER (runtime, no entitlements, team $K2_K5_CLI_TEAM)."
}
