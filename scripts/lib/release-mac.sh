# shellcheck shell=bash
# release-mac.sh — the Intel Mac's app in a release (Step 7.2, 0.47.0:
# Rosson 12-03, a separate x86_64 app beside the Apple silicon one, never
# universal). Sourced by scripts/release.sh after build-binaries.sh,
# release-names.sh, notary.sh and sign-updater.sh; bash 3.2-safe; sets no
# shell options. Every function prints FATAL and returns non-zero on a
# failure; release.sh exits.
#
# The sign, launch-check, update-bundle and disk-image functions here run
# the SAME commands as release.sh's Steps 3, 3.5, 5 and 6 for the Apple
# silicon app, which stay inline and byte for byte as they were (the
# release tests pin those lines). tests/packaging/release-dry-run.sh holds
# the two equal: in a K5 rehearsal, every codesign, notary and hdiutil
# command of the Intel app is the Apple silicon app's with its path
# swapped. Change one, change the other.

K2_INTEL_TARGET="x86_64-apple-darwin"

# Where the Intel app's build lands (build-binaries.sh k2_mac_out_dir with
# K2_MAC_TARGET=x86_64-apple-darwin).
k2_intel_out() { printf 'target/%s/release' "$K2_INTEL_TARGET"; }
k2_intel_app() { printf '%s/bundle/macos/%s' "$(k2_intel_out)" "$K2RN_APP"; }

# k2_mac_sign_app <app> <identity> <entitlements> <daemon entitlements>
# Step 3: Developer ID + hardened runtime on every program in the app,
# inner first (Apple requires sub-binaries signed before the outer bundle),
# then the checks. The k5 command's program first: its own identifier, no
# entitlements; codesign of the main executable refuses unsigned code
# beside it.
k2_mac_sign_app() {
    local app="$1" identity="$2" ent="$3" dent="$4" frpc
    k2_k5_cli_sign "$app" "$identity" || return 1
    # Nested <product> Daemon.app: its own, smaller entitlements (vault KV6/VS14).
    k2_daemon_helper_sign "$app" "$identity" "$dent" || return 1
    # Nested <product> Screen.app (remote desktop): hardened runtime, no entitlements.
    k2_screen_helper_sign "$app" "$identity" || return 1
    # K5 Handover.app rides only in K5's bundle (as Step 3 signs it).
    if k5_handover_wanted; then k5_handover_sign "$app" "$identity" || return 1; fi
    codesign --force --options runtime --timestamp \
        --entitlements "$ent" \
        --sign "$identity" \
        "$app/Contents/MacOS/k2-menubar" || return 1
    codesign --force --options runtime --timestamp \
        --sign "$identity" \
        "$app/Contents/MacOS/k2-power-helper" || return 1
    codesign --force --options runtime --timestamp \
        --sign "$identity" \
        "$app/Contents/MacOS/k2-node" || return 1
    # frpc tunnel sidecar (Tauri externalBin → Contents/MacOS/frpc). Re-sign
    # with hardened runtime so the binary the app stages to ~/.k2/bin/frpc
    # is notarization-covered and runs without a Gatekeeper quarantine block.
    frpc="$app/Contents/MacOS/frpc"
    if [ -x "$frpc" ]; then
        codesign --force --options runtime --timestamp \
            --sign "$identity" \
            "$frpc" || return 1
        echo "  Signed frpc sidecar."
    else
        echo "  WARNING: frpc sidecar not found at $frpc — K2 Connect host" >&2
        echo "  setup will require a manual frpc install. Did fetch-frpc.sh run?" >&2
    fi
    # The main program after every program beside it: codesign checks the
    # bundle's nested code when it signs the main executable, and the
    # x86_64 sidecars come out of the cross build unsigned (an arm64 link
    # ad-hoc signs them, so Step 3's order works there; the 0.47.0 dry run's
    # Intel leg failed "code object is not signed at all ... k2-node").
    codesign --force --options runtime --timestamp \
        --entitlements "$ent" \
        --sign "$identity" \
        "$app/Contents/MacOS/k2" || return 1
    codesign --force --options runtime --timestamp \
        --entitlements "$ent" \
        --sign "$identity" \
        "$app" || return 1
    echo "  Signed (main + K2 Daemon.app + k2-ptyd + k2-export + k2-deckrender + k2-scenerender + K2 Screen.app + k5-cli + frpc + bundle) with entitlements."
    k2_daemon_helper_verify "$app" || return 1
    k2_daemon_helper_verify_signed "$app" || return 1
    k2_k5_cli_verify_signed "$app" || return 1
    # Screen: identifier, runtime, team, no forbidden entitlement, and the
    # AMFI exec check (it matters most once a provisioning profile rides in it).
    k2_screen_helper_verify "$app" || return 1
    k2_screen_helper_verify_signed "$app" || return 1
    # The bridge's strings check (PRD bridge 6.4, T2c): no program in the
    # signed bundle holds the handover's test-rig successor or a debug
    # k2-deskd's marker; in a partner build (K2_BRAND_DIR), none of the
    # switch's words either (T23). Reads only.
    k2_bridge_strings_check "$app" || return 1
    # The shell CLI where the switch and the command links look (0.47.1);
    # the switch's own lookup runs in k2_intel_launch_check, where this Mac
    # can run x86_64 programs.
    k2_bundled_script_check "$app" --static || return 1
}

# k2_mac_launch_check <program> [runner...]
# Step 3.5: exec the freshly signed program and fail if AMFI kills it (rc
# 137): a restricted entitlement with no provisioning profile notarizes
# fine but never opens. `k2 --version` prints and exits before the app
# starts (0.46.6); it must exit 0 and print $VERSION. A GUI app ignores
# SIGTERM: SIGKILL it and its children, never `wait` on it. The runner
# (the Intel app: /usr/bin/arch -x86_64) goes in front of the program.
k2_mac_launch_check() {
    local bin="$1" pid rc
    shift
    "$@" "$bin" --version >/tmp/k2-smoke.out 2>&1 &
    pid=$!
    sleep 2
    if kill -0 "$pid" 2>/dev/null; then
        disown "$pid" 2>/dev/null || true
        pkill -9 -P "$pid" 2>/dev/null || true
        kill -9 "$pid" 2>/dev/null || true
        echo "  ✓ App survived exec (not AMFI-killed) — launchable. Smoke check stopped (expected)."
        return 0
    fi
    rc=0; wait "$pid" 2>/dev/null || rc=$?
    if [ "$rc" -eq 137 ]; then
        echo "  FATAL: signed app was SIGKILL'd at launch (137 = AMFI) — almost certainly a" >&2
        echo "  restricted entitlement without a provisioning profile. NOT releasing." >&2
        echo "  Check src-tauri/entitlements.plist. smoke output:" >&2
        head -c 400 /tmp/k2-smoke.out >&2; echo "" >&2
        return 1
    fi
    # `--version` exits 0 and prints "k2 <version>"; any other exit (a
    # panic's 101, SIGSEGV's 139, 1) or another version is a broken bundle.
    if [ "$rc" -ne 0 ] || ! grep -qwF -- "$VERSION" /tmp/k2-smoke.out; then
        echo "  FATAL: the signed app's \`k2 --version\` exited rc=$rc; it must exit 0 and print ${VERSION}." >&2
        echo "  NOT releasing. smoke output:" >&2
        head -c 400 /tmp/k2-smoke.out >&2; echo "" >&2
        return 1
    fi
    echo "  ✓ App exec exited 0 and printed ${VERSION} — launchable past AMFI."
}

# k2_mac_update_bundle <macos dir> <tarball name>
# Step 5 (Intel): create and verify the update bundle (tar.gz of the
# notarized, stapled app). Update-key U1/U2 signing is deferred to the single
# final signing stage after VM smoke, Linux Compute, and k2_brand_mark_gate (S1).
k2_mac_update_bundle() {
    local dir="$1" tb="$2"
    COPYFILE_DISABLE=1 tar -czf "$dir/$tb" \
        -C "$dir" "$K2RN_APP" || return 1
    # k2-ptyd (P59): the desktop update installs this bundle; it must carry
    # the PTY host, or agents would stop surviving after the update.
    k2_daemon_helper_verify_tarball_ptyd "$dir/$tb" || return 1
    k2_daemon_helper_verify_tarball_export "$dir/$tb" || return 1
    k2_daemon_helper_verify_tarball_deckrender "$dir/$tb" || return 1
    k2_daemon_helper_verify_tarball_scenerender "$dir/$tb" || return 1
    k2_screen_helper_verify_tarball "$dir/$tb" || return 1
    k2_k5_cli_verify_tarball "$dir/$tb" || return 1
    echo "  Intel update bundle created and verified (U1 + U2 signatures deferred until final signing stage)."
}

# k2_dmg_background: the disk image's background, for bundle_dmg.sh's
# --background (run from the repo root, as the release is). Brand k2
# (K2_BRAND_DIR unset): src-tauri/icons/dmg-background.png, as always, with
# nothing run. Any K2_BRAND_DIR: `brand-values.mjs dmg-background`, the
# brand's own (<look.icons>/dmg-background.png, no words on it; a brand
# without look.icons: the app's own), so K5's disk image never says "Drag
# K2 onto the Applications folder".
k2_dmg_background() {
    if [ -z "${K2_BRAND_DIR:-}" ]; then
        printf '%s\n' "src-tauri/icons/dmg-background.png"
        return 0
    fi
    command -v node >/dev/null 2>&1 \
        || { echo "FATAL: node not found: the $K2_BRAND_DIR disk image background comes from scripts/brand-values.mjs dmg-background" >&2; return 1; }
    node "${PROJECT_DIR:-.}/scripts/brand-values.mjs" dmg-background \
        || { echo "FATAL: brand-values.mjs dmg-background failed for $K2_BRAND_DIR (above)" >&2; return 1; }
}

# k2_mac_make_dmg <app> <dmg out> <bundle_dmg.sh>
# Step 6: the disk image from the notarized app, staged beside an
# /Applications link (`ditto` keeps the signature and the stapled ticket),
# styled by tauri's own create-dmg script (background + layout; values
# mirror tauri.conf.json bundle.macOS.dmg; the background is the brand's,
# k2_dmg_background), plain hdiutil when that script is missing or can't
# run (a headless session), then Developer ID signed.
k2_mac_make_dmg() {
    local app="$1" out="$2" bundle_dmg="$3" stage bg
    bg="$(k2_dmg_background)" || return 1
    mkdir -p "$(dirname "$out")" || return 1
    rm -f "$out"
    stage="$(mktemp -d)"
    ditto "$app" "$stage/${K2RN_APP}" || return 1
    if [ -x "$bundle_dmg" ] && bash "$bundle_dmg" \
        --volname "$K2RN_PRODUCT" \
        --background "$bg" \
        --window-size 660 400 \
        --icon-size 100 \
        --icon "$K2RN_APP" 180 170 \
        --app-drop-link 480 170 \
        --hide-extension "$K2RN_APP" \
        "$out" "$stage"; then
        echo "  Styled DMG created (background + layout)."
    else
        echo "  WARN: styled DMG failed or bundle_dmg.sh missing — falling back to plain hdiutil."
        ln -s /Applications "$stage/Applications"
        hdiutil create -volname "$K2RN_PRODUCT" \
            -srcfolder "$stage" \
            -ov -format UDZO \
            "$out" || return 1
    fi
    rm -rf "$stage"
    codesign --force --timestamp \
        --sign "$SIGNING_IDENTITY" \
        "$out" || return 1
}

# k2_intel_rosetta_ready: this Mac can run x86_64 programs (Apple silicon
# with Rosetta 2, or an Intel Mac). K2_ROSETTA_PROBE names the probe
# (tests); the default runs /usr/bin/true as x86_64.
k2_intel_rosetta_ready() {
    if [ -n "${K2_ROSETTA_PROBE:-}" ]; then
        "$K2_ROSETTA_PROBE" >/dev/null 2>&1
        return
    fi
    /usr/bin/arch -x86_64 /usr/bin/true >/dev/null 2>&1
}

# k2_intel_launch_check <app>: Step 3.5 for the Intel app, under Rosetta on
# the Apple silicon release Mac. No Rosetta: a loud line, and the Intel
# smoke on a real or Rosetta Mac carries it; K2_REQUIRE_INTEL_LAUNCH=1
# makes that fatal.
k2_intel_launch_check() {
    local app="$1"
    if k2_intel_rosetta_ready; then
        if [ "$(uname -m)" = x86_64 ]; then
            k2_mac_launch_check "$app/Contents/MacOS/k2" || return 1
            k2_bundled_script_check "$app" || return 1
        else
            echo "  (under Rosetta)"
            k2_mac_launch_check "$app/Contents/MacOS/k2" /usr/bin/arch -x86_64 || return 1
            k2_bundled_script_check "$app" /usr/bin/arch -x86_64 || return 1
        fi
        return 0
    fi
    if [ "${K2_REQUIRE_INTEL_LAUNCH:-0}" = 1 ]; then
        echo "  FATAL: this Mac can't run x86_64 programs (no Rosetta 2) and K2_REQUIRE_INTEL_LAUNCH=1: install it (softwareupdate --install-rosetta --agree-to-license) and re-run" >&2
        return 1
    fi
    printf '\033[1;33m  ⚠ NOT launch-checked: this Mac has no Rosetta 2, so the Intel app was not run here. Smoke the signed %s on a Rosetta or Intel Mac before it ships (softwareupdate --install-rosetta --agree-to-license; K2_REQUIRE_INTEL_LAUNCH=1 makes this fatal).\033[0m\n' "$K2RN_DMG_X64" >&2
    K2_INTEL_LAUNCH_SKIPPED=1
}

# k2_intel_app_leg <identity> <entitlements> <daemon entitlements> <notary auth...>
# Step 7.2: the Intel Mac's app, end to end, the Apple silicon app's steps
# on the x86_64 build: build (cross, K2_MAC_TARGET, on this Mac by default;
# only with the K2_INTEL_MAC_BUILD=compute opt-in is it the unsigned app from
# the pinned, exclusive compute job, which k2_intel_compute_collect checks
# member by member before unpacking), every program checked
# thin x86_64, Developer ID signing, the launch check, notarize + staple,
# the update bundle + its signatures, the disk image + notarize + staple,
# and its standalone daemon (k2-daemon-macos-x86_64, embedding the
# x86_64 k2-ptyd and k2-export signed here) into <dist dir>.
k2_intel_app_leg() {
    local identity="$1" ent="$2" dent="$3" dist="$4" out app dir x64_stage node_zip
    shift 4
    out="$(k2_intel_out)"
    app="$(k2_intel_app)"
    dir="$out/bundle/macos"
    x64_stage="$PROJECT_DIR/$out/standalone-daemon"
    NODE_X64_NOTARY_ID=""
    NODE_X64_NOTARY_COPY="$PROJECT_DIR/$out/node-notary/k2-node-macos-x86_64"
    DMG_X64_NOTARY_ID=""
    local ic_job="${K2_INTEL_COMPUTE_JOB:-}"
    if [ -n "$ic_job" ] && declare -F k2_intel_compute_collect >/dev/null 2>&1 \
        && k2_intel_compute_collect "$app"; then
        echo "  Using unsigned Intel app built on macOS compute (skipping local cross-compile)."
    else
        if [ -n "$ic_job" ]; then
            # The opted-in compute leg ran and didn't give a verified app:
            # never a quiet local build (release-intel-compute.sh header).
            K2_INTEL_COMPUTE_FELL_BACK="${K2_INTEL_COMPUTE_FELL_BACK:-job ${ic_job}: its app did not verify (above)}"
            if [ "${K2_INTEL_COMPUTE_FALLBACK:-local}" = stop ]; then
                echo "FATAL: the Intel app from compute: ${K2_INTEL_COMPUTE_FELL_BACK}; K2_INTEL_COMPUTE_FALLBACK=stop, so it is not built here" >&2
                return 1
            fi
            printf '\033[1;33m  ⚠⚠ THE INTEL APP IS BUILT ON THIS MAC, NOT ON COMPUTE: %s. Step 7.2 takes ~45 min longer (K2_INTEL_COMPUTE_FALLBACK=stop stops instead).\033[0m\n' "$K2_INTEL_COMPUTE_FELL_BACK" >&2
        fi
        echo "  Building the Intel app (cross, $K2_INTEL_TARGET; reusing Step 2 frontend, thin x86_64 k5-cli in parallel)..."
        K2_MAC_TARGET="$K2_INTEL_TARGET" K2_MAC_SKIP_FRONTEND_BUILD=1 \
            k2_build_mac_binaries "$app" || { echo "FATAL: the Intel app's build failed" >&2; return 1; }
    fi
    k2_assert_mac_app_arch "$app" x86_64 || return 1
    k2_standalone_check_header_pad "$(k2_daemon_helper_exe "$app")" "$PROJECT_DIR" || return 1
    echo "  Signing the Intel app..."
    k2_mac_sign_app "$app" "$identity" "$ent" "$dent" || return 1
    k2_assert_mac_app_arch "$app" x86_64 || return 1
    echo "  Launch check (the Intel app)..."
    k2_intel_launch_check "$app" || return 1
    # R3c: mirror arm64 overlap — start the Intel standalone daemon build in
    # the background and submit Intel k2-node for notarization BEFORE the
    # Intel app + DMG notary waits so all three run concurrently.
    if [ "${K2_STANDALONE_DAEMON_EARLY:-1}" = "1" ]; then
        echo "  Intel standalone daemon build in the background..."
        K2_MAC_TARGET="$K2_INTEL_TARGET" k2_standalone_macos_daemon_start "$PROJECT_DIR/$app" "$x64_stage" "$PROJECT_DIR" || return 1
    fi
    if [ "${K2_SKIP_NODE_NOTARIZE:-0}" != "1" ]; then
        rm -rf "$(dirname "$NODE_X64_NOTARY_COPY")"
        mkdir -p "$(dirname "$NODE_X64_NOTARY_COPY")"
        cp "$PROJECT_DIR/$app/Contents/MacOS/k2-node" "$NODE_X64_NOTARY_COPY"
        chmod 0755 "$NODE_X64_NOTARY_COPY"
        codesign --verify --strict \
            -R '=anchor apple generic and certificate leaf[subject.OU] = "36B8R93HXV"' \
            "$NODE_X64_NOTARY_COPY" \
            || { echo "  FATAL: k2-node in Intel $K2RN_APP is not signed with K2's Developer ID" >&2; return 1; }
        bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --check "$NODE_X64_NOTARY_COPY" macos x86_64 "$VERSION" >/dev/null || return 1
        node_zip="/tmp/k2-node-macos-x86_64_${VERSION}.zip"
        rm -f "$node_zip"
        ditto -c -k "$NODE_X64_NOTARY_COPY" "$node_zip" || return 1
        NODE_X64_NOTARY_ID="$(k2_notary_submit_nowait "$node_zip")" || { rm -f "$node_zip"; return 1; }
        rm -f "$node_zip"
        echo "  Intel k2-node submitted for notarization (${NODE_X64_NOTARY_ID}); collected at Step 8.55."
    fi
    echo "  Notarizing the Intel app..."
    ( cd "$dir" && k2rn_check_app "$K2RN_APP" && ditto -c -k --keepParent "$K2RN_APP" "/tmp/${K2RN_NOTARY_ZIP_X64}" ) || return 1
    xcrun notarytool submit "/tmp/${K2RN_NOTARY_ZIP_X64}" "$@" --wait || return 1
    rm -f "/tmp/${K2RN_NOTARY_ZIP_X64}"
    staple_with_retry "$app" || return 1
    k2_daemon_helper_verify_shipped_ptyd "$app" || return 1
    k2_daemon_helper_verify_shipped_export "$app" || return 1
    k2_daemon_helper_verify_shipped_deckrender "$app" || return 1
    k2_daemon_helper_verify_shipped_scenerender "$app" || return 1
    k2_screen_helper_verify_shipped "$app" || return 1
    k2_k5_cli_verify_shipped "$app" || return 1
    echo "  Intel app notarized and stapled."
    k2_standalone_macos_daemon_poll "$x64_stage" || return 1
    if [ -n "$K2RN_APP_TARBALL_X64" ]; then
        k2_mac_update_bundle "$dir" "$K2RN_APP_TARBALL_X64" || return 1
        k2_release_pin_sha256 x64_tarball "$PROJECT_DIR/$dir/$K2RN_APP_TARBALL_X64" || return 1
    fi
    echo "  The Intel disk image..."
    k2_mac_make_dmg "$app" "$out/bundle/dmg/${K2RN_DMG_X64}" "${K2_BUNDLE_DMG:-$PROJECT_DIR/scripts/lib/dmg/bundle_dmg.sh}" || return 1
    DMG_X64_NOTARY_ID="$(k2_notary_submit_nowait "$out/bundle/dmg/${K2RN_DMG_X64}")" || return 1
    echo "  Intel DMG submitted for notarization (${DMG_X64_NOTARY_ID}); waiting + stapling after VM smoke and Linux collect."
    k2_standalone_macos_daemon_poll "$x64_stage" || return 1
    echo "  The Intel standalone daemon (k2-daemon-macos-x86_64)..."
    mkdir -p "$dist" || return 1
    if [ "${K2_STANDALONE_DAEMON_EARLY:-1}" = "1" ] && { [ -n "$K2_STANDALONE_PID" ] || [ -n "$K2_STANDALONE_RC" ]; }; then
        k2_standalone_macos_daemon_finish "$PROJECT_DIR/$app" "$x64_stage" "$dist/k2-daemon-macos-x86_64" || return 1
    else
        K2_MAC_TARGET="$K2_INTEL_TARGET" k2_build_standalone_macos_daemon "$PROJECT_DIR/$app" "$dist/k2-daemon-macos-x86_64" "$PROJECT_DIR" || return 1
    fi
    k2_release_pin_sha256 x64_daemon "$dist/k2-daemon-macos-x86_64" || return 1
}
