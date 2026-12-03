#!/bin/bash
# macOS: K5 Handover.app, K5's helper that receives the handover from K2
# 0.46.20 (handover PRD 6.4; checklist C6). Brand k5 ONLY: every other
# brand's app must not carry it (PRD 18, checklist C11).
#
#   K5.app/Contents/Helpers/K5 Handover.app/
#     Contents/Info.plist            generated here (versions from tauri.conf.json)
#     Contents/MacOS/k5-handover     the helper (crates/k5-handover)
#
# The name, the path and the identifier are fixed: K2 0.46.20 serves only
# to `identifier "dev.k5.app.handover"` (Developer ID, our team) whose
# executable sits in `Contents/Helpers/K5 Handover.app/Contents/MacOS/`
# of the K5.app it checked, signed with the hardened runtime and the hard
# and kill flags, never debuggable, none of the loosening entitlements,
# and a signed CFBundleVersion at or above its floor (0.47.0 built in).
# Never change K5_HANDOVER_* below.
#
# Signing: `--options runtime,kill,hard,library`, NO entitlements (Rust
# plus system frameworks only; library validation stays on).
#
# Sourced by scripts/macos-daemon-helper-app.sh. Requires PROJECT_DIR.
# Never hand-edit versions.

K5_HANDOVER_APP="K5 Handover.app"
K5_HANDOVER_BUNDLE_ID="dev.k5.app.handover"
K5_HANDOVER_EXE="k5-handover"
K5_HANDOVER_SIGN_OPTIONS="runtime,kill,hard,library"
# Our Apple team (k5_bridge::peer::TEAM_ID): K2 checks this exact team.
K5_HANDOVER_TEAM="36B8R93HXV"

# k5_handover_brand: the brand being built (K2_BRAND_DIR), else k2.
k5_handover_brand() {
    bash "${PROJECT_DIR}/scripts/k2-feed.sh" brand
}

# k5_handover_wanted: 0 when this build carries the helper (brand k5).
k5_handover_wanted() {
    [ "$(k5_handover_brand)" = k5 ]
}

k5_handover_dir() {
    printf '%s/Contents/Helpers/%s' "$1" "$K5_HANDOVER_APP"
}

k5_handover_exe() {
    printf '%s/Contents/MacOS/%s' "$(k5_handover_dir "$1")" "$K5_HANDOVER_EXE"
}

_k5_handover_version() {
    grep -m1 '"version"' "${PROJECT_DIR}/src-tauri/tauri.conf.json" \
        | sed 's/.*: *"\([^"]*\)".*/\1/'
}

_k5_handover_plist_get() {
    /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null || true
}

# k5_handover_assemble APP SRC: brand k5 only.
k5_handover_assemble() {
    local app="$1" src="$2" helper version
    k5_handover_wanted || { echo "FATAL: $K5_HANDOVER_APP is brand k5's alone (this build is $(k5_handover_brand))" >&2; return 1; }
    helper="$(k5_handover_dir "$app")"
    version="$(_k5_handover_version)"
    [ -d "$app/Contents" ] || { echo "FATAL: $app is not an app bundle" >&2; return 1; }
    [ -n "$src" ] && [ -x "$src" ] \
        || { echo "FATAL: k5-handover binary missing at '${src}' (cargo build --release -p k5-handover)" >&2; return 1; }
    [ -n "$version" ] || { echo "FATAL: no version in src-tauri/tauri.conf.json" >&2; return 1; }
    rm -rf "$helper"
    mkdir -p "$helper/Contents/MacOS" || return 1
    cp "$src" "$helper/Contents/MacOS/$K5_HANDOVER_EXE" || return 1
    chmod 0755 "$helper/Contents/MacOS/$K5_HANDOVER_EXE" || return 1
    cat > "$helper/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>${K5_HANDOVER_EXE}</string>
    <key>CFBundleIdentifier</key>
    <string>${K5_HANDOVER_BUNDLE_ID}</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>K5 Handover</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${version}</string>
    <key>CFBundleVersion</key>
    <string>${version}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSUIElement</key>
    <true/>
</dict>
</plist>
EOF
    plutil -lint "$helper/Contents/Info.plist" >/dev/null \
        || { echo "FATAL: generated $helper/Contents/Info.plist is not a valid plist" >&2; return 1; }
    echo "  $K5_HANDOVER_APP assembled (v${version}, ${K5_HANDOVER_BUNDLE_ID})."
}

# k5_handover_verify APP: the unsigned layout (brand k5), or its absence
# (every other brand: k5_handover_verify_absent).
k5_handover_verify() {
    local app="$1" helper plist exe kind want_version
    helper="$(k5_handover_dir "$app")"
    plist="$helper/Contents/Info.plist"
    want_version="$(_k5_handover_version)"
    [ -f "$plist" ] || { echo "FATAL: missing $plist" >&2; return 1; }
    [ "$(_k5_handover_plist_get "$plist" CFBundleIdentifier)" = "$K5_HANDOVER_BUNDLE_ID" ] \
        || { echo "FATAL: $K5_HANDOVER_APP CFBundleIdentifier is not $K5_HANDOVER_BUNDLE_ID" >&2; return 1; }
    exe="$(_k5_handover_plist_get "$plist" CFBundleExecutable)"
    [ "$exe" = "$K5_HANDOVER_EXE" ] || { echo "FATAL: $K5_HANDOVER_APP CFBundleExecutable is '$exe'" >&2; return 1; }
    [ -x "$helper/Contents/MacOS/$exe" ] || { echo "FATAL: $K5_HANDOVER_APP executable missing" >&2; return 1; }
    kind="$(file -b "$helper/Contents/MacOS/$exe")"
    case "$kind" in *Mach-O*) ;; *) echo "FATAL: $helper/Contents/MacOS/$exe is not Mach-O: $kind" >&2; return 1 ;; esac
    [ "$(_k5_handover_plist_get "$plist" CFBundleVersion)" = "$want_version" ] \
        || { echo "FATAL: $K5_HANDOVER_APP CFBundleVersion does not match tauri.conf.json ($want_version): K2 checks it against its floor" >&2; return 1; }
    [ "$(_k5_handover_plist_get "$plist" LSUIElement)" = "true" ] \
        || { echo "FATAL: $K5_HANDOVER_APP LSUIElement is not true" >&2; return 1; }
    echo "  ✓ $K5_HANDOVER_APP present: ${K5_HANDOVER_BUNDLE_ID}, v${want_version}."
}

# k5_handover_verify_absent APP: no receiver of any kind in a non-k5 app.
k5_handover_verify_absent() {
    local app="$1" found
    found="$(find "$app" \( -name "$K5_HANDOVER_APP" -o -name "$K5_HANDOVER_EXE" \) -print 2>/dev/null | head -1)"
    if [ -n "$found" ]; then
        echo "FATAL: $found in a $(k5_handover_brand) build: only K5 carries the handover's receiver" >&2
        return 1
    fi
    echo "  ✓ No handover receiver in this $(k5_handover_brand) build."
}

# k5_handover_sign APP IDENTITY: runtime,kill,hard,library, no entitlements.
# Call BEFORE signing the outer APP.
k5_handover_sign() {
    local app="$1" identity="$2" helper
    helper="$(k5_handover_dir "$app")"
    [ -d "$helper" ] || { echo "FATAL: $helper missing (assemble first)" >&2; return 1; }
    codesign --force --options "$K5_HANDOVER_SIGN_OPTIONS" --timestamp \
        --identifier "$K5_HANDOVER_BUNDLE_ID" \
        --sign "$identity" \
        "$helper" || { echo "FATAL: codesign of $helper failed" >&2; return 1; }
    codesign --verify --strict "$helper" || { echo "FATAL: $helper does not verify" >&2; return 1; }
    echo "  Signed $K5_HANDOVER_APP ($K5_HANDOVER_SIGN_OPTIONS)."
}

# k5_handover_verify_signed APP: after the outer APP is signed. The checks
# K2 0.46.20 makes, on the files: identifier, the four flags, no
# entitlements at all, a team, the outer app's seal covers it, and it execs
# past AMFI (`--version`).
k5_handover_verify_signed() {
    local app="$1" helper exe info ents flags team out rc
    helper="$(k5_handover_dir "$app")"
    exe="$(k5_handover_exe "$app")"
    codesign --verify --strict "$helper" || { echo "FATAL: $K5_HANDOVER_APP does not verify after signing" >&2; return 1; }
    info="$(codesign -dv "$helper" 2>&1)" || { echo "FATAL: codesign -dv $helper: $info" >&2; return 1; }
    grep -q "^Identifier=${K5_HANDOVER_BUNDLE_ID}\$" <<<"$info" \
        || { echo "FATAL: $K5_HANDOVER_APP identifier is not ${K5_HANDOVER_BUNDLE_ID}" >&2; return 1; }
    flags="$(sed -n 's/^CodeDirectory .*flags=0x[0-9a-f]*(\([^)]*\)).*/\1/p' <<<"$info")"
    for f in runtime kill hard library-validation; do
        grep -q "$f" <<<"$flags" || { echo "FATAL: $K5_HANDOVER_APP is not signed with '$f' (flags: $flags)" >&2; return 1; }
    done
    team="$(sed -n 's/^TeamIdentifier=//p' <<<"$info")"
    [ "$team" = "$K5_HANDOVER_TEAM" ] || { echo "FATAL: $K5_HANDOVER_APP is signed by team '$team', not ours ($K5_HANDOVER_TEAM): K2 serves only our team" >&2; return 1; }
    ents="$(codesign -d --entitlements - --xml "$helper" 2>/dev/null)" || ents=""
    if grep -q '<key>' <<<"$ents"; then
        echo "FATAL: $K5_HANDOVER_APP carries entitlements; it must carry none" >&2
        return 1
    fi
    out="$(codesign --verify --deep --strict --verbose=2 "$app" 2>&1)" \
        || { echo "FATAL: $app does not deep-verify: ${out:0:400}" >&2; return 1; }
    rc=0
    out="$("$exe" --version 2>&1)" || rc=$?
    [ "$rc" -eq 0 ] || { echo "FATAL: signed k5-handover --version exited rc=$rc (137 = AMFI): ${out:0:200}" >&2; return 1; }
    echo "  ✓ $K5_HANDOVER_APP signed ($flags, no entitlements, team $team); execs past AMFI."
}
