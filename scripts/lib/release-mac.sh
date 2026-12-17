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
    local smoke="${K2_LAUNCH_CHECK_OUT:-/tmp/k2-smoke.out}"
    "$@" "$bin" --version >"$smoke" 2>&1 &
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
        head -c 400 "$smoke" >&2; echo "" >&2
        return 1
    fi
    # `--version` exits 0 and prints "k2 <version>"; any other exit (a
    # panic's 101, SIGSEGV's 139, 1) or another version is a broken bundle.
    if [ "$rc" -ne 0 ] || ! grep -qwF -- "$VERSION" "$smoke"; then
        echo "  FATAL: the signed app's \`k2 --version\` exited rc=$rc; it must exit 0 and print ${VERSION}." >&2
        echo "  NOT releasing. smoke output:" >&2
        head -c 400 "$smoke" >&2; echo "" >&2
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

# A disk image made without its picture (the plain hdiutil fallback). The
# release goes on, but says so in red when it happens and again in the final
# summary. Kept in a file, one disk image name a line: the Intel image may be
# made in a background shell, and a resumed run may skip the step that made it.
k2_dmg_plain_file() { printf '%s\n' "${K2_DMG_PLAIN_FILE:-${PROJECT_DIR:-.}/target/release/dmg-plain.txt}"; }

# k2_dmg_styled <dmg>: made with its picture; forget an earlier plain one.
k2_dmg_styled() {
    local f name rest
    f="$(k2_dmg_plain_file)" name="$(basename "$1")"
    [ -f "$f" ] || return 0
    rest="$(grep -vxF "$name" "$f" || true)"
    if [ -n "$rest" ]; then printf '%s\n' "$rest" > "$f"; else rm -f "$f"; fi
}

# k2_dmg_plain <dmg>: say it now, and keep it for the summary.
k2_dmg_plain() {
    local f name
    f="$(k2_dmg_plain_file)" name="$(basename "$1")"
    printf '\033[1;31m  ✗ %s HAS NO PICTURE: bundle_dmg.sh failed or is missing (above). Falling back to plain hdiutil.\033[0m\n' "$name"
    k2_dmg_styled "$1"
    { mkdir -p "$(dirname "$f")" && printf '%s\n' "$name" >> "$f"; } \
        || printf '\033[1;31m  ✗ %s could not be written: the final summary will not repeat this.\033[0m\n' "$f"
}

# k2_dmg_plain_summary <dmg name...>: a red line in the final summary for each
# of this release's disk images that has no picture.
k2_dmg_plain_summary() {
    local f name
    f="$(k2_dmg_plain_file)"
    [ -f "$f" ] || return 0
    for name in "$@"; do
        if [ -n "$name" ] && grep -qxF "$name" "$f"; then
            printf '\033[1;31m  ✗  THE MAC INSTALLER %s HAS NO PICTURE (plain disk image): it installs, but its window is bare. Why: the bundle_dmg.sh output at Step 6 (Intel: Step 7.2)\033[0m\n' "$name"
        fi
    done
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
        k2_dmg_styled "$out"
    else
        k2_dmg_plain "$out"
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

# The Intel leg's parts, in the order k2_intel_app_leg runs them. The
# background collect (k2_intel_collect_bg_start, below) runs the same parts,
# from the fetched app to the disk image's submission.

# _k2_intel_sign_check <app> <identity> <entitlements> <daemon entitlements>:
# every program thin x86_64, Developer ID signing, the launch check.
_k2_intel_sign_check() {
    local app="$1" identity="$2" ent="$3" dent="$4"
    k2_assert_mac_app_arch "$app" x86_64 || return 1
    k2_standalone_check_header_pad "$(k2_daemon_helper_exe "$app")" "$PROJECT_DIR" || return 1
    echo "  Signing the Intel app..."
    k2_mac_sign_app "$app" "$identity" "$ent" "$dent" || return 1
    k2_assert_mac_app_arch "$app" x86_64 || return 1
    echo "  Launch check (the Intel app)..."
    k2_intel_launch_check "$app" || return 1
}

# _k2_intel_node_submit <app>: the Intel k2-node into notarization, without
# waiting (NODE_X64_NOTARY_ID; collected at Step 8.55).
_k2_intel_node_submit() {
    local app="$1" node_zip
    [ "${K2_SKIP_NODE_NOTARIZE:-0}" != "1" ] || return 0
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
}

# _k2_intel_notarize <app> <macos dir> <notary auth...>: notarize + staple,
# then what the shipped app must carry.
_k2_intel_notarize() {
    local app="$1" dir="$2"
    shift 2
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
}

# _k2_intel_dmg <app> <out>: the disk image, Developer ID signed, into
# notarization without waiting (DMG_X64_NOTARY_ID; collected after Step 7.9c).
_k2_intel_dmg() {
    local app="$1" out="$2"
    echo "  The Intel disk image..."
    k2_mac_make_dmg "$app" "$out/bundle/dmg/${K2RN_DMG_X64}" "${K2_BUNDLE_DMG:-$PROJECT_DIR/scripts/lib/dmg/bundle_dmg.sh}" || return 1
    DMG_X64_NOTARY_ID="$(k2_notary_submit_nowait "$out/bundle/dmg/${K2RN_DMG_X64}")" || return 1
    echo "  Intel DMG submitted for notarization (${DMG_X64_NOTARY_ID}); waiting + stapling after VM smoke and Linux collect."
}

# k2_intel_app_leg <identity> <entitlements> <daemon entitlements> <dist dir> <notary auth...>
# Step 7.2: the Intel Mac's app, end to end, the Apple silicon app's steps
# on the x86_64 build: build (cross, K2_MAC_TARGET, on this Mac by default;
# only with the K2_INTEL_MAC_BUILD=compute opt-in is it the unsigned app from
# the pinned, exclusive compute job, which k2_intel_compute_collect checks
# member by member before unpacking), every program checked
# thin x86_64, Developer ID signing, the launch check, notarize + staple,
# the update bundle + its signatures, the disk image + notarize + staple,
# and its standalone daemon (k2-daemon-macos-x86_64, embedding the
# x86_64 k2-ptyd and k2-export signed here) into <dist dir>.
# A compute app the background collect already gave goes through
# k2_intel_app_step instead (below); one it didn't give (its reason in
# K2_INTEL_COMPUTE_FELL_BACK) is built here with the same banner.
k2_intel_app_leg() {
    local identity="$1" ent="$2" dent="$3" dist="$4" out app dir x64_stage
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
        if [ -n "$ic_job" ] || [ -n "${K2_INTEL_COMPUTE_FELL_BACK:-}" ]; then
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
    _k2_intel_sign_check "$app" "$identity" "$ent" "$dent" || return 1
    # R3c: mirror arm64 overlap — start the Intel standalone daemon build in
    # the background and submit Intel k2-node for notarization BEFORE the
    # Intel app + DMG notary waits so all three run concurrently.
    if [ "${K2_STANDALONE_DAEMON_EARLY:-1}" = "1" ]; then
        echo "  Intel standalone daemon build in the background..."
        K2_MAC_TARGET="$K2_INTEL_TARGET" k2_standalone_macos_daemon_start "$PROJECT_DIR/$app" "$x64_stage" "$PROJECT_DIR" || return 1
    fi
    _k2_intel_node_submit "$app" || return 1
    _k2_intel_notarize "$app" "$dir" "$@" || return 1
    k2_standalone_macos_daemon_poll "$x64_stage" || return 1
    if [ -n "$K2RN_APP_TARBALL_X64" ]; then
        k2_mac_update_bundle "$dir" "$K2RN_APP_TARBALL_X64" || return 1
        k2_release_pin_sha256 x64_tarball "$PROJECT_DIR/$dir/$K2RN_APP_TARBALL_X64" || return 1
    fi
    _k2_intel_dmg "$app" "$out" || return 1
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

# ── The Intel app's collect in the background (0.47.5-rc.6) ──
# With K2_INTEL_MAC_BUILD=compute the app is built on the pinned Mac mini
# while this Mac builds the Apple silicon app. Instead of waiting for it at
# Step 7.2 and then fetching, checking, signing, notarizing it and making
# its disk image in series, a background worker started at Step 1.6c (as
# Step 7.9c's rolling Linux fetch does) waits for the job, fetches and
# checks it (k2_intel_compute_collect, unchanged), and then, once Step 3.9's
# gates have passed (k2_intel_collect_bg_go, the point where the Apple
# silicon app goes to Apple at Step 4), signs it, launch-checks it, submits
# its k2-node, notarizes and staples it, makes its update bundle and its
# disk image and submits that. Nothing is signed or notarized before then:
# the worker waits for the go file, and it starts only after Step 1.55's
# signing approval (K2_SIGN_APPROVAL_DONE). Step 7.2 joins it
# (k2_intel_app_step): it pins the update bundle's sha256 (the pins file is
# this shell's alone) and builds the standalone daemon. A worker that failed
# says at which part (collect, sign, node-notarize, notarize, update-bundle,
# dmg), and Step 7.2 falls back as before: built here with the banner, or
# K2_INTEL_COMPUTE_FALLBACK=stop. Its disk image waits for the Apple silicon
# one (Step 6, k2_intel_collect_bg_mark arm-dmg-done): both mount a volume
# of the product's name while they are styled. The EXIT trap stops it
# (k2_intel_collect_bg_kill). Its files: <Intel out>/intel-collect-bg (its
# state, log and launch-check output), the Intel app's own folders under
# target/x86_64-apple-darwin/release and the Intel-named /tmp zips; nothing
# the Apple silicon steps write.
# Off: K2_RELEASE_INTEL_COLLECT_BG=0 (all of it at Step 7.2, as before).
# It waits at most K2_INTEL_COMPUTE_BG_WAIT_MIN (default 150) minutes for the
# job, from Step 1.6c (the job's own queue 45m + run 90m bound it).
K2_INTEL_BG_PID=""
K2_INTEL_BG_DIR=""
K2_INTEL_BG_OK=""

# k2_intel_collect_bg_start <identity> <entitlements> <daemon entitlements> <notary auth...>
k2_intel_collect_bg_start() {
    local identity="$1" ent="$2" dent="$3" out app dir d
    shift 3
    [ "${K2_RELEASE_INTEL_COLLECT_BG:-1}" != 0 ] || return 0
    [ -n "${K2_INTEL_COMPUTE_JOB:-}" ] || return 0
    if declare -F k2dry_on >/dev/null 2>&1 && k2dry_on; then return 0; fi
    if [ "${K2_SIGN_APPROVAL_DONE:-0}" != 1 ]; then
        echo "  The Intel app's collect stays at Step 7.2: the signing approval (Step 1.55) isn't in force yet."
        return 0
    fi
    out="$(k2_intel_out)"
    app="$(k2_intel_app)"
    dir="$out/bundle/macos"
    d="$PROJECT_DIR/$out/intel-collect-bg"
    rm -rf "$d"
    mkdir -p "$d" || return 1
    K2_INTEL_BG_DIR="$d"
    NODE_X64_NOTARY_COPY="$PROJECT_DIR/$out/node-notary/k2-node-macos-x86_64"
    date +%s > "$d/t0"
    (
        set +e
        trap - EXIT INT TERM
        # Its own launch-check output: Step 3.5's /tmp file is the Apple silicon app's.
        export K2_LAUNCH_CHECK_OUT="$d/launch-check.out"
        export K2_INTEL_COMPUTE_WAIT_MIN="${K2_INTEL_COMPUTE_BG_WAIT_MIN:-150}"
        part() { echo "$1" > "$d/part"; echo "== $1 ($(date +%H:%M:%S))"; }
        failed() {
            local rc="$1"
            printf '%s\n' "${K2_INTEL_COMPUTE_FELL_BACK:-}" > "$d/fell-back"
            date +%s > "$d/t1"
            echo "$rc" > "$d/rc.tmp" && mv "$d/rc.tmp" "$d/rc"
            exit "$rc"
        }
        part collect
        k2_intel_compute_collect "$app" || failed 1
        part wait-go
        while [ ! -f "$d/go" ]; do
            [ ! -f "$d/stop" ] || { K2_INTEL_COMPUTE_FELL_BACK="the release did not reach its notarization point"; failed 3; }
            sleep "${K2_INTEL_BG_POLL_SEC:-2}"
        done
        part sign
        _k2_intel_sign_check "$app" "$identity" "$ent" "$dent" || failed 1
        part node-notarize
        _k2_intel_node_submit "$app" || failed 1
        part notarize
        _k2_intel_notarize "$app" "$dir" "$@" || failed 1
        if [ -n "${K2RN_APP_TARBALL_X64:-}" ]; then
            part update-bundle
            k2_mac_update_bundle "$dir" "$K2RN_APP_TARBALL_X64" || failed 1
            shasum -a 256 "$PROJECT_DIR/$dir/$K2RN_APP_TARBALL_X64" | awk '{print $1}' > "$d/tarball.sha256" || failed 1
        fi
        part wait-arm-dmg
        while [ ! -f "$d/arm-dmg-done" ]; do
            [ ! -f "$d/stop" ] || { K2_INTEL_COMPUTE_FELL_BACK="the release stopped before the Apple silicon disk image"; failed 3; }
            sleep "${K2_INTEL_BG_POLL_SEC:-2}"
        done
        part dmg
        _k2_intel_dmg "$app" "$out" || failed 1
        {
            printf 'NODE_X64_NOTARY_ID=%s\n' "${NODE_X64_NOTARY_ID:-}"
            printf 'DMG_X64_NOTARY_ID=%s\n' "${DMG_X64_NOTARY_ID:-}"
            printf 'K2_INTEL_LAUNCH_SKIPPED=%s\n' "${K2_INTEL_LAUNCH_SKIPPED:-}"
        } > "$d/state"
        part done
        date +%s > "$d/t1"
        echo 0 > "$d/rc.tmp" && mv "$d/rc.tmp" "$d/rc"
    ) > "$d/log" 2>&1 </dev/null &
    K2_INTEL_BG_PID=$!
    echo "  The Intel app's collect runs in the background (pid ${K2_INTEL_BG_PID}; log $d/log): it fetches and checks"
    echo "  the compute app as soon as the job ends, and signs and notarizes it only after Step 3.9's gates."
}

# k2_intel_collect_bg_go: Step 3.9's gates passed (or, resumed, they passed
# in the first run): the worker may sign and notarize. Without the signing
# approval it is told to stop instead (Step 7.2 then falls back).
k2_intel_collect_bg_go() {
    [ -n "${K2_INTEL_BG_DIR:-}" ] || return 0
    [ ! -f "$K2_INTEL_BG_DIR/go" ] || return 0
    if [ "${K2_SIGN_APPROVAL_DONE:-0}" != 1 ]; then
        : > "$K2_INTEL_BG_DIR/stop"
        return 0
    fi
    : > "$K2_INTEL_BG_DIR/go"
    echo "  The Intel app's background collect may sign and notarize now."
}

# k2_intel_collect_bg_mark <name>: tell the worker a step of this shell is
# done. arm-dmg-done (after Step 6): its disk image waits for the Apple
# silicon one, since bundle_dmg.sh mounts each under the product's volume
# name while it styles it.
k2_intel_collect_bg_mark() {
    [ -n "${K2_INTEL_BG_DIR:-}" ] || return 0
    : > "$K2_INTEL_BG_DIR/$1"
}

# k2_intel_collect_bg_kill: the EXIT trap. Stops the worker and whatever it
# runs (k2 compute wait, codesign, notarytool); the compute job itself is
# k2_intel_compute_cancel's. Touches no tag, no release, nothing remote.
k2_intel_collect_bg_kill() {
    [ -n "${K2_INTEL_BG_PID:-}" ] || return 0
    [ -z "${K2_INTEL_BG_DIR:-}" ] || : > "$K2_INTEL_BG_DIR/stop" 2>/dev/null || true
    k2_kill_tree_hard "$K2_INTEL_BG_PID" 3
    wait "$K2_INTEL_BG_PID" 2>/dev/null || true
    K2_INTEL_BG_PID=""
}

# k2_intel_collect_bg_join: wait for the worker (timing rows 7.2:join and
# 7.2:collect-bg), show its log, take its results. 0 = the signed,
# notarized app with its update bundle and its submitted disk image are
# there (K2_INTEL_BG_OK=1); 1 = it failed: K2_INTEL_COMPUTE_FELL_BACK names
# the part and why. Nothing to do (0, K2_INTEL_BG_OK empty) when no worker ran.
k2_intel_collect_bg_join() {
    [ -n "${K2_INTEL_BG_DIR:-}" ] || return 0
    local d="$K2_INTEL_BG_DIR" rc part t0 t1 k v why
    k2_intel_collect_bg_go
    k2_intel_collect_bg_mark arm-dmg-done
    echo "  Waiting for the Intel app's background collect..."
    _rt_start 7.2:join "Wait for the Intel app's background collect"
    if [ -n "${K2_INTEL_BG_PID:-}" ]; then
        wait "$K2_INTEL_BG_PID" 2>/dev/null || true
        K2_INTEL_BG_PID=""
    fi
    rc="$(cat "$d/rc" 2>/dev/null || echo 1)"
    case "$rc" in ""|*[!0-9]*) rc=1 ;; esac
    _rt_end 7.2:join "$rc"
    t0="$(cat "$d/t0" 2>/dev/null || true)"
    t1="$(cat "$d/t1" 2>/dev/null || date +%s)"
    _rt_span 7.2:collect-bg "The Intel app: fetched, checked, signed, notarized, its DMG submitted (in the background from Step 1.6c)" "$t0" "$t1" "$rc"
    echo "  --- the Intel app's background collect ---"
    sed 's/^/  | /' "$d/log" 2>/dev/null || true
    # The job is collected (or given up) either way: the EXIT trap has none to cancel.
    K2_INTEL_COMPUTE_JOB=""
    K2_INTEL_BG_DIR=""
    if [ "$rc" != 0 ]; then
        part="$(cat "$d/part" 2>/dev/null || echo unknown)"
        why="$(cat "$d/fell-back" 2>/dev/null || true)"
        K2_INTEL_COMPUTE_FELL_BACK="the background collect failed at '${part}'${why:+: $why}"
        echo "  ⚠ The Intel app's background collect failed at '${part}' (exit ${rc}, its log above)." >&2
        return 1
    fi
    while IFS='=' read -r k v; do
        case "$k" in
            NODE_X64_NOTARY_ID|DMG_X64_NOTARY_ID)
                case "$v" in ""|*[!0-9a-fA-F-]*) [ -z "$v" ] || { K2_INTEL_COMPUTE_FELL_BACK="the background collect's $k is not a submission id"; return 1; } ;; esac
                printf -v "$k" '%s' "$v" ;;
            K2_INTEL_LAUNCH_SKIPPED) [ -z "$v" ] || K2_INTEL_LAUNCH_SKIPPED=1 ;;
        esac
    done < "$d/state"
    [ -n "${DMG_X64_NOTARY_ID:-}" ] || { K2_INTEL_COMPUTE_FELL_BACK="the background collect submitted no disk image"; return 1; }
    K2_INTEL_BG_OK=1
    echo "  ✓ The Intel app from compute: signed, notarized and stapled in the background; its DMG submitted (${DMG_X64_NOTARY_ID})."
}

# k2_intel_app_step <identity> <entitlements> <daemon entitlements> <dist dir> <notary auth...>
# Step 7.2: the background collect's result when it ran (then the update
# bundle's pin and the standalone daemon here), else k2_intel_app_leg: the
# app built here (or collected here with K2_RELEASE_INTEL_COLLECT_BG=0), or
# the fallback after a failed background collect.
k2_intel_app_step() {
    local identity="$1" ent="$2" dent="$3" dist="$4" out app dir
    shift 4
    K2_INTEL_BG_OK=""
    if [ -n "${K2_INTEL_BG_DIR:-}" ] && k2_intel_collect_bg_join && [ "$K2_INTEL_BG_OK" = 1 ]; then
        out="$(k2_intel_out)"
        app="$(k2_intel_app)"
        dir="$out/bundle/macos"
        NODE_X64_NOTARY_COPY="$PROJECT_DIR/$out/node-notary/k2-node-macos-x86_64"
        if [ -n "$K2RN_APP_TARBALL_X64" ]; then
            k2_release_pin_sha256 x64_tarball "$PROJECT_DIR/$dir/$K2RN_APP_TARBALL_X64" \
                "$(cat "$PROJECT_DIR/$out/intel-collect-bg/tarball.sha256" 2>/dev/null)" || return 1
        fi
        echo "  The Intel standalone daemon (k2-daemon-macos-x86_64)..."
        mkdir -p "$dist" || return 1
        K2_MAC_TARGET="$K2_INTEL_TARGET" k2_build_standalone_macos_daemon "$PROJECT_DIR/$app" "$dist/k2-daemon-macos-x86_64" "$PROJECT_DIR" || return 1
        k2_release_pin_sha256 x64_daemon "$dist/k2-daemon-macos-x86_64" || return 1
        return 0
    fi
    k2_intel_app_leg "$identity" "$ent" "$dent" "$dist" "$@"
}
