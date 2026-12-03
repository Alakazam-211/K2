# shellcheck shell=bash
# One build step for every Rust binary K2.app ships on macOS.
#
# scripts/dev-build.sh, scripts/build-app.sh and scripts/release.sh all call
# k2_build_mac_binaries, so the three build the same binaries the same way:
#
#   1. `bun run tauri build`: the frontend, src-tauri (`k2`) and the bundle,
#      in its own target dir (target/tauri), at the same time as
#   2. k2-daemon + k2-power-helper, k2-ptyd, k2-node, k2-menubar, k2-deskd, in ONE
#      cargo call (K2_MAC_SIDECAR_CARGO_ARGS in macos-daemon-helper-app.sh).
#      See "The two builds run AT THE SAME TIME" below.
#   3. Checks + copies the sidecars into K2.app (nested K2 Daemon.app for
#      k2-daemon + k2-ptyd; nested K2 Screen.app for k2-deskd;
#      Contents/MacOS for the rest).
#   4. The k5 command's program, Contents/MacOS/k5-cli: universal (arm64 +
#      x86_64), its own cargo call right after the sidecars
#      (k2_build_mac_k5_cli below).
#
# Every cargo call here (and Step 8.5's) runs under the release path maps
# (scripts/lib/build-paths.sh: $HOME, the checkout and the cargo home never
# reach a binary), and the finished K2.app is checked for them: every file
# in it, so a new sidecar is covered without a list.
#
# Signing, the AMFI launch check and notarizing stay in the callers.
#
# Why step 2 is one cargo call (0.46.4): with resolver 2 a cargo call
# unifies dependency features across the packages it builds, so 0.46.3
# built the four sidecars in four calls to keep each binary's features
# exactly as if built alone. That compiled ~40 shared crates twice or more
# (syn, tokio, rustls, image, the RustCrypto stack…) and ran the four fat-LTO
# links one after another, the small ones queued behind the daemon's.
# Grouped, the union is (`cargo tree -e features`, aarch64-apple-darwin):
#   k2-daemon   tungstenite/tokio-tungstenite gain rustls-tls-webpki-roots
#               (k2-node's); objc2-foundation gains AppKit-side classes
#               (k2-menubar's). The daemon opens only ws:// with tungstenite,
#               and the Linux release daemon has shipped built together
#               with k2-node (`--bin k2-daemon --bin k2-node`) all along.
#   k2-node     rustls gains `ring` beside aws-lc-rs; k2-node installs the
#               aws-lc-rs provider itself before its first TLS connection
#               (crates/k2-node/src/session.rs), so the provider is the same.
#   k2-ptyd,    additive API features only (serde rc, libc extra_traits,
#   k2-menubar  syn full, image codecs…): no behaviour change.
# src-tauri (`k2`) stays out: `tauri build` runs its own cargo call, and
# the app no longer links k2-core (0.46.3 k2-client split), so the daemon
# side is where the shared tree is.
#
# The Step 8.5 standalone daemon (k2_build_standalone_macos_daemon) builds
# with the same array, so it reuses every crate and only relinks k2-daemon.
#
# What this step also saves: `-p k2-daemon` alone used to build every
# k2-daemon bin, including k2-mail-helper, which K2.app does not ship (a
# Linux hostmail helper; daemon-binaries.yml builds it there). Each bin is a
# full fat-LTO link of the daemon library, so `--bin` skips one of those.
#
# Needs (sourced by the caller): scripts/require-mail-oauth-build-env.sh
# (assert_daemon_oauth_not_placeholder). Run from the repo root.

# shellcheck source=scripts/macos-daemon-helper-app.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/macos-daemon-helper-app.sh"

# One build env for dev-build.sh, build-app.sh and release.sh, so a dev
# build leaves target/release warm for the release build (and the other way
# round). Everything else that reaches rustc / cc / cmake already comes from
# the same places: .cargo/config.toml [env] (CMAKE_POLICY_VERSION_MINIMUM,
# MACOSX_DEPLOYMENT_TARGET), the release profile in Cargo.toml, and .env.
# SDKROOT was the one that differed: some launchers exported it and the
# scripts did not, and an unset SDKROOT let a vendored cmake configure pick
# the Command Line Tools' newer SDK (`libSystem.tbd: unknown architecture`).
# An explicit SDKROOT from the caller still wins. CMAKE_POLICY_VERSION_MINIMUM
# is exported too (same 3.5 as .cargo/config.toml [env]) so a cmake run
# outside cargo, or a cargo that skips [env], gets the same floor; a value
# from the caller still wins.
k2_mac_build_env() {
    if [ -z "${SDKROOT:-}" ] && command -v xcrun >/dev/null 2>&1; then
        SDKROOT="$(xcrun --sdk macosx --show-sdk-path 2>/dev/null || true)"
        [ -n "$SDKROOT" ] && export SDKROOT
    fi
    if [ -n "${SDKROOT:-}" ]; then
        echo "  build env: SDKROOT=$SDKROOT"
    fi
    export CMAKE_POLICY_VERSION_MINIMUM="${CMAKE_POLICY_VERSION_MINIMUM:-3.5}"
}

# Why `target/release/build/llama-cpp-sys-2-*` (and prost-build's) had to be
# deleted by hand: the `cmake` crate (0.1.58) runs `cmake` configure ONLY
# when `<OUT_DIR>/build/CMakeCache.txt` does not exist yet. A configure that
# fails (wrong SDK above, a CMake 4 policy error, Ctrl-C) still writes
# CMakeCache.txt but no Makefile / build.ninja, so every later run skips
# configure and dies with "No rule to make target Makefile". Remove exactly
# those half-configured build dirs (cache present, no generated build file);
# a good cache is never touched, so nothing rebuilds that didn't need to.
k2_clear_failed_cmake_dirs() {
    local profile_dir cache dir
    for profile_dir in target/release/build target/debug/build "${K2_MAC_TAURI_TARGET_DIR:-target/tauri}/release/build"; do
        [ -d "$profile_dir" ] || continue
        for cache in "$profile_dir"/*/out/build/CMakeCache.txt; do
            [ -f "$cache" ] || continue
            dir="$(dirname "$cache")"
            if [ ! -f "$dir/Makefile" ] && [ ! -f "$dir/build.ninja" ]; then
                echo "  removing half-configured cmake dir (failed configure): $dir"
                rm -rf "$dir"
            fi
        done
    done
}

# The two builds run AT THE SAME TIME (0.46.13; K2_MAC_BUILD_PARALLEL=0 is
# the old one-after-the-other order). They share nothing: no sidecar reads
# the frontend build or the `k2` crate, and `tauri build` reads no sidecar.
# Two cargo calls can't share a target dir (cargo locks it), so `tauri
# build` gets its own, K2_MAC_TAURI_TARGET_DIR (default target/tauri, kept
# warm between builds like target/), and its bundle dir is moved to
# target/release/bundle afterwards, where every caller looks for K2.app.
# The sidecars keep target/ (Step 8.5's standalone daemon and dev builds
# reuse it). The critical path is the sidecars (k2-core, then k2-daemon,
# then its fat-LTO link: 17–21 min on mac-b); `tauri build` (4–7.5 min)
# finishes inside it.
#
# Job split (16 GB / 10 cores on mac-b): the sidecars get most cores, the
# tauri build a third (K2_MAC_SIDECAR_JOBS / K2_MAC_TAURI_JOBS override).
# Memory: in a release (dependencies already built, the workspace crates
# rebuilt for the new version) the two big single-rustc steps, k2-daemon's
# compile and its fat-LTO link, start after `tauri build` is done.
k2_mac_build_jobs() {
    local n tj
    n="$(sysctl -n hw.ncpu 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)"
    case "$n" in ''|*[!0-9]*) n=4 ;; esac
    tj=$((n / 3)); [ "$tj" -ge 2 ] || tj=2
    K2_MAC_TAURI_JOBS="${K2_MAC_TAURI_JOBS:-$tj}"
    tj=$((n - K2_MAC_TAURI_JOBS)); [ "$tj" -ge 2 ] || tj=2
    K2_MAC_SIDECAR_JOBS="${K2_MAC_SIDECAR_JOBS:-$tj}"
}

# `tauri build` into its own target dir; output prefixed "[tauri]".
_k2_tauri_build_bg() {
    local dir="$1"
    (
        set -o pipefail
        CARGO_TARGET_DIR="$dir" CARGO_BUILD_JOBS="$K2_MAC_TAURI_JOBS" k2_path_mapped bun run tauri build 2>&1 \
            | awk '{ print "  [tauri] " $0; fflush() }'
    )
}

# The sidecar build. k2-ptyd rides beside the daemon in K2 Daemon.app
# (prd-k2-ptyd-v1 §7.1); k2-node never links k2-core (CN26). One call, one
# feature resolution (see the header); k2_build_standalone_macos_daemon
# uses the same array.
_k2_mac_sidecar_cargo() {
    k2_path_mapped cargo build --release "${K2_MAC_SIDECAR_CARGO_ARGS[@]}"
}

# The k5 command's program (crates/k5-cli), shipped off by default: only
# the owner's "New k5 command (Beta)" switch points the k2 and k5 links at
# it, and only k2-client's cli_install guard decides that (never a script;
# tests/packaging/k5_cli_shipped_off_by_default.sh). Universal, so one file
# runs on every Mac, in its own cargo call (its two --target builds can't
# share the sidecars' call, and its features then resolve as if built
# alone). After the sidecars: cargo locks target/. Its version is the one
# its build.rs reads from cli/k2, checked here, never written by hand.
K2_MAC_K5_CLI_TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)

# k2_mac_k5_cli_targets_check: rustup has both targets for the pinned Rust
# (release.sh asks at Step 0.4, before anything is built).
k2_mac_k5_cli_targets_check() {
    local have t missing=()
    command -v rustup >/dev/null 2>&1 \
        || { echo "FATAL: rustup not found: the universal k5-cli needs its ${K2_MAC_K5_CLI_TARGETS[*]} targets" >&2; return 1; }
    have="$(rustup target list --installed)" \
        || { echo "FATAL: rustup target list --installed failed" >&2; return 1; }
    for t in "${K2_MAC_K5_CLI_TARGETS[@]}"; do
        grep -qx -- "$t" <<<"$have" || missing+=("$t")
    done
    if [ "${#missing[@]}" -gt 0 ]; then
        echo "FATAL: the pinned Rust has no ${missing[*]} target here (the universal k5-cli): rustup target add ${missing[*]}" >&2
        return 1
    fi
    echo "  k5-cli targets ready: ${K2_MAC_K5_CLI_TARGETS[*]}"
}

# k2_build_mac_k5_cli <dest>: build both slices, join them at <dest>, and
# check the result (scripts/lib/check-k5-cli.py: a universal Mach-O with
# exactly arm64 and x86_64, each carrying cli/k2's version).
k2_build_mac_k5_cli() {
    local dest="$1" t tdir="${CARGO_TARGET_DIR:-target}" args=() slices=()
    k2_mac_k5_cli_targets_check || return 1
    for t in "${K2_MAC_K5_CLI_TARGETS[@]}"; do
        args+=(--target "$t")
        slices+=("$tdir/$t/release/k5-cli")
    done
    # Under the release path maps (k2_release_path_maps), like every other
    # build here: the bundle's build-path check covers this file too.
    k2_path_mapped cargo build --release -p k5-cli --bin k5-cli "${args[@]}" \
        || { echo "FATAL: k5-cli build (${K2_MAC_K5_CLI_TARGETS[*]}) failed" >&2; return 1; }
    mkdir -p "$(dirname "$dest")" || return 1
    lipo -create -output "$dest" "${slices[@]}" \
        || { echo "FATAL: lipo could not join the k5-cli slices into $dest" >&2; return 1; }
    chmod 0755 "$dest" || return 1
    python3 -I "$(dirname "${BASH_SOURCE[0]}")/check-k5-cli.py" "$dest" cli/k2 macos || return 1
}

# k2_check_bundled_dfn3 <resource-dir>: the built app carries the four
# DeepFilterNet3 files under dfn3/, and the weights hash to the pin
# (scripts/fetch-dfn3.sh's DFN3_WEIGHTS_SHA256). Loud on any miss. Run from
# the repo root, like the rest of this file.
k2_check_bundled_dfn3() {
    local res="$1" want got f
    want="$(sed -n 's/^DFN3_WEIGHTS_SHA256="\([0-9a-f]*\)"$/\1/p' scripts/fetch-dfn3.sh)"
    [ -n "$want" ] || { echo "FATAL: no DFN3_WEIGHTS_SHA256 in scripts/fetch-dfn3.sh" >&2; return 1; }
    for f in dfn3_ll.nnef.tar NOTICE LICENSE-MIT LICENSE-APACHE; do
        [ -f "$res/dfn3/$f" ] || { echo "FATAL: the app has no dfn3/$f under $res (noise removal's DeepFilterNet3)" >&2; return 1; }
    done
    got="$(shasum -a 256 "$res/dfn3/dfn3_ll.nnef.tar" | awk '{print $1}')"
    [ "$got" = "$want" ] || { echo "FATAL: the app's dfn3/dfn3_ll.nnef.tar is sha256 $got, the pin says $want" >&2; return 1; }
    echo "  DeepFilterNet3 weights bundled (sha256 ${want:0:12}…)."
}

# k2_check_bundled_notices <app-path>: the app's copy of
# resources/THIRD-PARTY-NOTICES.md and resources/notices/*: the tree's bytes,
# its links to K2's source at this version's tag (release.sh Step 1 writes
# it), never the placeholder v<version>. Run from the repo root.
k2_check_bundled_notices() {
    local app="$1"
    bash scripts/check-third-party-notices.sh --app "$app/Contents/Resources" \
        || { echo "FATAL: K2.app's third-party notices (above)" >&2; return 1; }
}

# k2_build_mac_binaries <app-path>   e.g. target/release/bundle/macos/K2.app
# Returns non-zero (after a FATAL line) on any failure.
k2_build_mac_binaries() {
    local app="$1"
    local out="target/release"

    k2_mac_build_env
    k2_clear_failed_cmake_dirs
    # Step 8.5's standalone daemon calls this with the same checkout, so its
    # flags match and every crate is reused.
    k2_release_path_maps "$PWD" || return 1

    # The DeepFilterNet3 weights (noise removal) ship in the bundle's
    # Resources/dfn3/. tauri build's beforeBuildCommand stages them too; this
    # runs first so a failed download or checksum stops the build here, before
    # any compile, in fetch-dfn3.sh's own words.
    ./scripts/fetch-dfn3.sh || { echo "FATAL: scripts/fetch-dfn3.sh failed (the DeepFilterNet3 weights)" >&2; return 1; }

    if [ "${K2_MAC_BUILD_PARALLEL:-1}" = "0" ]; then
        echo ""; echo "  Build 1/2: tauri build (frontend + k2 + bundle)..."
        k2_path_mapped bun run tauri build || { echo "FATAL: tauri build failed" >&2; return 1; }
        [ -d "$app" ] || { echo "FATAL: $app missing after tauri build" >&2; return 1; }

        echo ""; echo "  Build 2/2: k2-daemon, k2-power-helper, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd (one cargo call)..."
        _k2_mac_sidecar_cargo \
            || { echo "FATAL: sidecar build (k2-daemon, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd) failed" >&2; return 1; }
        k2_build_mac_k5_cli "$out/k5-universal/k5-cli" || return 1
    else
        local tdir="${K2_MAC_TAURI_TARGET_DIR:-$PWD/target/tauri}" tpid trc=0 src=0 t0
        case "$tdir" in /*) ;; *) tdir="$PWD/$tdir" ;; esac
        k2_mac_build_jobs
        t0="$(date +%s)"
        echo ""; echo "  Builds 1+2 at once: tauri build (frontend + k2 + bundle; ${K2_MAC_TAURI_JOBS} jobs, target $tdir) and"
        echo "  k2-daemon, k2-power-helper, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd (one cargo call, ${K2_MAC_SIDECAR_JOBS} jobs)..."
        rm -rf "$tdir/release/bundle"
        _k2_tauri_build_bg "$tdir" &
        tpid=$!
        CARGO_BUILD_JOBS="$K2_MAC_SIDECAR_JOBS" _k2_mac_sidecar_cargo || src=$?
        if [ "$src" != 0 ]; then
            k2_kill_tree "$tpid"
            wait "$tpid" 2>/dev/null || true
            echo "FATAL: sidecar build (k2-daemon, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd) failed (the tauri build was stopped)" >&2
            return 1
        fi
        echo "  sidecars built ($(( $(date +%s) - t0 ))s); building k5-cli..."
        if ! k2_build_mac_k5_cli "$out/k5-universal/k5-cli"; then
            k2_kill_tree "$tpid"
            wait "$tpid" 2>/dev/null || true
            echo "FATAL: the k5-cli build failed (the tauri build was stopped)" >&2
            return 1
        fi
        echo "  k5-cli built; waiting for the tauri build..."
        wait "$tpid" || trc=$?
        [ "$trc" = 0 ] || { echo "FATAL: tauri build failed (its lines start with [tauri])" >&2; return 1; }
        [ -d "$tdir/release/bundle/macos/K2.app" ] \
            || { echo "FATAL: $tdir/release/bundle/macos/K2.app missing after tauri build" >&2; return 1; }
        # Every caller (signing, DMG, update bundle) uses target/release/bundle.
        rm -rf "$out/bundle"
        mkdir -p "$out"
        mv "$tdir/release/bundle" "$out/bundle" || { echo "FATAL: could not move the tauri bundle into $out/bundle" >&2; return 1; }
        [ -d "$app" ] || { echo "FATAL: $app missing after tauri build" >&2; return 1; }
        echo "  both builds done ($(( $(date +%s) - t0 ))s)."
    fi

    k2_check_bundled_dfn3 "$app/Contents/Resources" || return 1
    k2_check_bundled_notices "$app" || return 1

    local bin
    for bin in k2-daemon k2-power-helper k2-ptyd k2-export k2-deckrender k2-scenerender k2-node k2-menubar k2-deskd k5-handover; do
        [ -x "$out/$bin" ] || { echo "FATAL: $bin missing at $out/$bin after cargo build" >&2; return 1; }
    done
    assert_daemon_oauth_not_placeholder "$out/k2-daemon" || return 1

    echo ""; echo "  Bundling sidecars into $app..."
    # k2-daemon lives in a nested background-only helper app so Activity
    # Monitor shows the K2 icon + "K2 Daemon"; k2-ptyd, k2-export,
    # k2-deckrender and k2-scenerender sit beside it.
    k2_daemon_helper_assemble "$app" "$out/k2-daemon" "$out/k2-ptyd" "$out/k2-export" "$out/k2-deckrender" "$out/k2-scenerender" || return 1
    k2_daemon_helper_verify "$app" || return 1
    # Remote desktop (prd-remote-desktop-tab-v1 D3): K2 Screen.app, the one
    # K2 process that holds Screen Recording and Accessibility, beside it.
    k2_screen_helper_assemble "$app" "$out/k2-deskd" || return 1
    k2_screen_helper_verify "$app" || return 1
    # The handover's receiver: K5 only; every other brand carries none (C11).
    if k5_handover_wanted; then
        k5_handover_assemble "$app" "$out/k5-handover" || return 1
        k5_handover_verify "$app" || return 1
    else
        k5_handover_verify_absent "$app" || return 1
    fi
    # Heartbeat S2 (D11): the wake helper. The daemon copies it to
    # /Library/PrivilegedHelperTools only after the user approves the one
    # admin dialog.
    cp "$out/k2-power-helper" "$app/Contents/MacOS/k2-power-helper" || return 1
    echo "  k2-power-helper copied into the bundle."
    # Settings → Compute → "Make this computer a compute node" installs it
    # (k2-node setup copies it to /Library/Application Support/K2/node).
    cp "$out/k2-node" "$app/Contents/MacOS/k2-node" || return 1
    echo "  k2-node copied into the bundle."
    # Menu-bar helper. Staged out of the bundle to ~/.k2/bin on first GUI
    # open (same shape as frpc). Not executed from Contents/MacOS.
    cp "$out/k2-menubar" "$app/Contents/MacOS/k2-menubar" || return 1
    echo "  k2-menubar copied into the bundle."
    # The k5 command's program, beside the app's executable, where
    # k2-client's cli_install looks for it (`<X>.app/Contents/MacOS`). Off
    # by default: the bundle carries it; only the owner's switch runs it.
    [ -x "$out/k5-universal/k5-cli" ] || { echo "FATAL: k5-cli missing at $out/k5-universal/k5-cli after its build" >&2; return 1; }
    cp "$out/k5-universal/k5-cli" "$app/Contents/MacOS/k5-cli" || return 1
    echo "  k5-cli (universal) copied into the bundle."

    # Before anything signs it: no file in the app holds this Mac's home or
    # user name (the path maps above, proven on the built bytes).
    echo ""; echo "  Checking $app for build paths..."
    k2_assert_no_build_paths "$app" || return 1
}

# The bridge's strings check on a built, signed app (PRD bridge 6.4 and 18,
# T2c/T23): none of its programs holds the handover's test-rig successor or
# a debug k2-deskd's marker, and a partner build holds none of the switch's
# words. Reads only; release.sh calls it at Step 3. The checker and its
# self-test: tests/packaging/bridge-release-strings.sh.
k2_bridge_strings_check() {
    bash "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/tests/packaging/bridge-release-strings.sh" "$@"
}
