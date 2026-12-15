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
#   4. The k5 command's program, Contents/MacOS/k5-cli: thin for the app's
#      arch (arm64 for Apple silicon, x86_64 for Intel; R1 A-V1), built in
#      parallel in its own target dir (target/k5-cli, A-V3) so its rustls/ring
#      features never unify with the sidecars (k2_build_mac_k5_cli below).
#
# K2_MAC_TARGET (0.47.0, the Intel Mac): empty = the build Mac's own arch,
# exactly as before (target/release, the Apple silicon app). x86_64-apple-darwin
# = the Intel Mac's own app, cross-built: tauri build, the sidecars and k5-cli
# get --target, everything lands in target/x86_64-apple-darwin/release (its
# bundle in .../bundle/macos), and k5-cli is built thin x86_64 only (no lipo).
# k2_mac_out_dir names the folder; the callers pass the app under it.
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
# The Step 8.5 standalone daemon (k2_build_standalone_macos_daemon) packs the
# signed helpers directly into a copy of the app's nested k2-daemon via
# __K2EMBED (default macho mode, no second compile or link). Under the legacy
# K2_STANDALONE_EMBED_MODE=cargo fallback it uses the same array, so it reuses
# every crate and only relinks k2-daemon.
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

# The one Mac target besides the host (Rosson 12-03: a separate Intel app,
# never universal). Anything else is refused before a build starts.
k2_mac_target_check() {
    case "${K2_MAC_TARGET:-}" in
        ""|x86_64-apple-darwin) return 0 ;;
        *) echo "FATAL: K2_MAC_TARGET='${K2_MAC_TARGET}': the Mac build knows the host's own arch (empty) and x86_64-apple-darwin" >&2; return 1 ;;
    esac
}

# k2_mac_out_dir: where this target's release binaries and bundle land
# (target/release, or target/<triple>/release with K2_MAC_TARGET).
k2_mac_out_dir() {
    if [ -n "${K2_MAC_TARGET:-}" ]; then printf 'target/%s/release' "$K2_MAC_TARGET"; else printf 'target/release'; fi
}

# The cargo / tauri arguments for K2_MAC_TARGET (none for the host).
k2_mac_target_args() {
    K2_MAC_TARGET_ARGS=()
    if [ -n "${K2_MAC_TARGET:-}" ]; then K2_MAC_TARGET_ARGS=(--target "$K2_MAC_TARGET"); fi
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
    for profile_dir in target/release/build target/debug/build "${K2_MAC_TAURI_TARGET_DIR:-target/tauri}/release/build" \
        target/x86_64-apple-darwin/release/build "${K2_MAC_TAURI_TARGET_DIR:-target/tauri}/x86_64-apple-darwin/release/build"; do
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
# The sidecars keep target/ (dev builds and the legacy cargo standalone
# fallback reuse it). The critical path is the sidecars (k2-core, then
# k2-daemon, then its fat-LTO link); `tauri build` finishes inside it.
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

# `tauri build --bundles app` into its own target dir (R3b: skip Tauri's
# throwaway DMG, since Step 6 / Step 7.2 build the styled DMG from the notarized
# app with scripts/lib/dmg/bundle_dmg.sh, and unset APPLE_SIGNING_IDENTITY so
# Tauri skips a redundant Developer ID codesign pass that Step 3 immediately
# overwrites after bundling sidecars); output prefixed "[tauri]".
_k2_tauri_build_bg() {
    local dir="$1"
    k2_mac_target_args
    (
        set -o pipefail
        unset APPLE_SIGNING_IDENTITY
        CARGO_TARGET_DIR="$dir" CARGO_BUILD_JOBS="$K2_MAC_TAURI_JOBS" k2_path_mapped bun run tauri build --bundles app \
            ${K2_MAC_TARGET_ARGS[@]+"${K2_MAC_TARGET_ARGS[@]}"} ${K2_MAC_BRAND_ARGS[@]+"${K2_MAC_BRAND_ARGS[@]}"} ${K2_MAC_FRONTEND_ARGS[@]+"${K2_MAC_FRONTEND_ARGS[@]}"} 2>&1 \
            | awk '{ print "  [tauri] " $0; fflush() }'
    )
}

# The sidecar build. k2-ptyd rides beside the daemon in K2 Daemon.app
# (prd-k2-ptyd-v1 §7.1); k2-node never links k2-core (CN26). One call, one
# feature resolution (see the header); the legacy K2_STANDALONE_EMBED_MODE=cargo
# fallback in k2_build_standalone_macos_daemon uses the same array.
_k2_mac_sidecar_cargo() {
    k2_mac_target_args
    k2_path_mapped cargo build --release "${K2_MAC_SIDECAR_CARGO_ARGS[@]}" ${K2_MAC_TARGET_ARGS[@]+"${K2_MAC_TARGET_ARGS[@]}"}
}

# The k5 command's program (crates/k5-cli), shipped off by default: only
# the owner's "New k5 command (Beta)" switch points the k2 and k5 links at
# it, and only k2-client's cli_install guard decides that (never a script;
# tests/packaging/k5_cli_shipped_off_by_default.sh). Thin for the app's own
# arch (R1 A-V1: arm64 for Apple silicon, x86_64 for Intel), built in its own
# target dir (A-V3: target/k5-cli) so it runs in parallel with the sidecars
# without unifying rustls/ring into k2-daemon. Its version is the one its
# build.rs reads from cli/k2, checked here, never written by hand.
K2_MAC_K5_CLI_TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)

# k2_mac_k5_cli_target: the single Mach-O target for this Mac build's thin
# k5-cli (K2_MAC_TARGET when cross-building, else the host's own arch on
# macOS, defaulting to aarch64-apple-darwin off-macOS for stubbed tests).
k2_mac_k5_cli_target() {
    if [ -n "${K2_MAC_TARGET:-}" ]; then
        printf '%s' "$K2_MAC_TARGET"
        return 0
    fi
    if [ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = x86_64 ]; then
        printf 'x86_64-apple-darwin'
    else
        printf 'aarch64-apple-darwin'
    fi
}

# k2_mac_k5_cli_kind <target>: check-k5-cli.py kind for a Mac target triple.
k2_mac_k5_cli_kind() {
    case "$1" in
        aarch64-apple-darwin) printf 'macos-arm64' ;;
        x86_64-apple-darwin)  printf 'macos-x86_64' ;;
        *) echo "FATAL: k2_mac_k5_cli_kind: unexpected target '$1'" >&2; return 1 ;;
    esac
}

# k2_mac_k5_cli_targets_check [target...]: rustup has the required Mac targets
# for the pinned Rust (release.sh asks with no args at Step 0.4 to check both
# Mac targets before anything is built; single-arch builds pass one target).
k2_mac_k5_cli_targets_check() {
    local have t missing=() want=()
    if [ $# -gt 0 ]; then
        want=("$@")
    else
        want=("${K2_MAC_K5_CLI_TARGETS[@]}")
    fi
    command -v rustup >/dev/null 2>&1 \
        || { echo "FATAL: rustup not found: k5-cli needs its ${want[*]} target(s)" >&2; return 1; }
    have="$(rustup target list --installed)" \
        || { echo "FATAL: rustup target list --installed failed" >&2; return 1; }
    for t in "${want[@]}"; do
        grep -qx -- "$t" <<<"$have" || missing+=("$t")
    done
    if [ "${#missing[@]}" -gt 0 ]; then
        echo "FATAL: the pinned Rust has no ${missing[*]} target here (k5-cli): rustup target add ${missing[*]}" >&2
        return 1
    fi
    echo "  k5-cli targets ready: ${want[*]}"
}

# k2_build_mac_k5_cli <dest> [target]: build one thin slice for <target>
# (default: k2_mac_k5_cli_target), copy it to <dest>, and check the result
# (scripts/lib/check-k5-cli.py: thin arm64 or x86_64 Mach-O carrying cli/k2's
# version).
k2_build_mac_k5_cli() {
    local dest="$1" target="${2:-$(k2_mac_k5_cli_target)}" tdir="${CARGO_TARGET_DIR:-target}" kind args=()
    kind="$(k2_mac_k5_cli_kind "$target")" || return 1
    [ "${K2_MAC_K5_CLI_TARGETS_CHECKED:-0}" = 1 ] || k2_mac_k5_cli_targets_check "$target" || return 1
    args=(--target "$target")
    # Under the release path maps (k2_release_path_maps), like every other
    # build here: the bundle's build-path check covers this file too.
    k2_path_mapped cargo build --release -p k5-cli --bin k5-cli "${args[@]}" \
        || { echo "FATAL: k5-cli build ($target) failed" >&2; return 1; }
    mkdir -p "$(dirname "$dest")" || return 1
    cp "$tdir/$target/release/k5-cli" "$dest" \
        || { echo "FATAL: k5-cli missing at $tdir/$target/release/k5-cli" >&2; return 1; }
    chmod 0755 "$dest" || return 1
    python3 -I "$(dirname "${BASH_SOURCE[0]}")/check-k5-cli.py" "$dest" cli/k2 "$kind" || return 1
}

# `k5-cli` into its own target dir (A-V3: separate CARGO_TARGET_DIR avoids
# rustls/ring feature unification with the sidecars and zero binary growth);
# output prefixed "[k5-cli]".
_k2_k5_cli_build_bg() {
    local dir="$1" dest="$2" target="$3"
    (
        set -o pipefail
        CARGO_TARGET_DIR="$dir" CARGO_BUILD_JOBS="$K2_MAC_K5_CLI_JOBS" \
            K2_MAC_K5_CLI_TARGETS_CHECKED=1 k2_build_mac_k5_cli "$dest" "$target" 2>&1 \
            | awk '{ print "  [k5-cli] " $0; fflush() }'
    )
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

# ── The brand's app (K5 readiness C8) ─────────────────────────────────
# Brand k2 (K2_BRAND_DIR unset, or a brand folder whose id is k2) builds
# exactly what it always has: brand-values isn't run, src-tauri/Info.plist
# isn't touched and `tauri build` gets no new argument. Any other brand
# (K2_BRAND_DIR=brand/k5) gets, in both Mac builds (the host's, Step 2, and
# K2_MAC_TARGET's, the Intel app of Step 7.2), what the Linux and Windows
# builds already pass (scripts/ci/build-linux-app.sh,
# scripts/windows/build-nsis-release.ps1):
#   - the brand's tauri overlay (`brand-values.mjs tauri`, a JSON merge
#     patch onto tauri.conf.json: productName, so the bundle is <Product>.app
#     and K2RN_APP finds it; identifier; the updater feed and key; the
#     deep-link scheme when the brand has one; the brand's shell CLI
#     resource and the build command that writes it; the windows' titles),
#     as `--config target/brand/tauri.mac.json`. No macOS file has to go
#     after it as Linux's does: there is no tauri.macos.conf.json, and the
#     overlay's app.windows is the base's list with only each title changed
#     (brand-values windowsWithTitles), so titleBarStyle, hiddenTitle,
#     decorations, transparent and the rest stay K2's.
#   - the brand's Info.plist usage strings (`brand-values.mjs info-plist`).
#     tauri reads src-tauri/Info.plist by that path (the bundle's plist, and
#     the copy codegen embeds in the `k2` binary), so it is written in place
#     for the build and put back from a copy afterwards: on success, on a
#     failed build, and when the caller exits mid-build (an EXIT trap put in
#     front of the caller's own, which is restored after). The file is
#     tracked: release Step 8.9 and the compute tree check compare trees.
#     (bundle.macOS.infoPlist only merges a second plist with this one;
#     codegen would still embed K2's strings.)
K2_MAC_BRAND_ARGS=()
K2_MAC_BRAND_ID=""
K2_MAC_FRONTEND_ARGS=()
K2_MAC_BRAND_SAVED=""
K2_MAC_BRAND_PLIST=""
K2_MAC_BRAND_PREV_TRAP=""

# R3b: when K2_MAC_SKIP_FRONTEND_BUILD=1 (Step 7.2 Intel build after Step 2
# already built out/renderer/ and target/brand-shell/<id>/k2 at the same
# commit), override beforeBuildCommand to run only ./scripts/fetch-frpc.sh
# (which still uses TAURI_ENV_TARGET_TRIPLE=x86_64-apple-darwin to stage
# frpc-x86_64-apple-darwin). Fails loudly if prebuilt outputs are missing.
k2_mac_frontend_skip_args() {
    K2_MAC_FRONTEND_ARGS=()
    [ "${K2_MAC_SKIP_FRONTEND_BUILD:-0}" = "1" ] || return 0
    if [ ! -s "$PWD/out/renderer/index.html" ]; then
        echo "FATAL: K2_MAC_SKIP_FRONTEND_BUILD=1 but out/renderer/index.html is missing (build the frontend first)" >&2
        return 1
    fi
    if [ -n "${K2_MAC_BRAND_ID:-}" ] && [ "$K2_MAC_BRAND_ID" != k2 ] && [ ! -s "$PWD/target/brand-shell/${K2_MAC_BRAND_ID}/k2" ]; then
        echo "FATAL: K2_MAC_SKIP_FRONTEND_BUILD=1 for brand $K2_MAC_BRAND_ID but target/brand-shell/${K2_MAC_BRAND_ID}/k2 is missing" >&2
        return 1
    fi
    K2_MAC_FRONTEND_ARGS=(--config '{"build":{"beforeBuildCommand":"./scripts/fetch-frpc.sh"}}')
}

# _k2_trap_cmd -- '<command>' EXIT: prints <command> (eval undoes trap -p's quoting).
_k2_trap_cmd() { printf '%s' "${2:-}"; }

# k2_mac_brand_begin: sets K2_MAC_BRAND_ARGS (none for brand k2) and, for
# another brand, writes its overlay and src-tauri/Info.plist (run from the
# repo root, as the build is). Returns non-zero after a FATAL line.
k2_mac_brand_begin() {
    K2_MAC_BRAND_ARGS=()
    K2_MAC_BRAND_ID=""
    K2_MAC_BRAND_SAVED=""
    local values="$PWD/scripts/brand-values.mjs" dir="$PWD/target/brand" plist="$PWD/src-tauri/Info.plist" shell id prev
    # A copy left by a brand run killed outright (kill -9: no trap ran) is
    # the tracked Info.plist: every build, brand k2's too, puts it back
    # first, so no app is bundled with another brand's usage strings.
    if [ -f "$dir/Info.plist.saved" ]; then
        if cp "$dir/Info.plist.saved" "$plist" && cmp -s "$dir/Info.plist.saved" "$plist"; then
            rm -f "$dir/Info.plist.saved"
            echo "  put back src-tauri/Info.plist from an earlier run's copy (that run was killed before it could)"
        else
            echo "FATAL: could not put src-tauri/Info.plist back from an earlier run's copy at $dir/Info.plist.saved" >&2
            return 1
        fi
    fi
    [ -n "${K2_BRAND_DIR:-}" ] || return 0
    command -v node >/dev/null 2>&1 \
        || { echo "FATAL: node not found: the $K2_BRAND_DIR app's names come from scripts/brand-values.mjs" >&2; return 1; }
    shell="$(node "$values" shell)" \
        || { echo "FATAL: the brand in $K2_BRAND_DIR can't be read (above)" >&2; return 1; }
    id="$(printf '%s\n' "$shell" | sed -n "s/^BRAND_ID='\\(.*\\)'\$/\\1/p")"
    [ -n "$id" ] || { echo "FATAL: brand-values.mjs printed no BRAND_ID for $K2_BRAND_DIR" >&2; return 1; }
    [ "$id" = k2 ] && return 0
    K2_MAC_BRAND_ID="$id"
    [ -f "$plist" ] || { echo "FATAL: no $plist to write brand $id's usage strings into" >&2; return 1; }
    mkdir -p "$dir" || return 1
    node "$values" info-plist --out "$dir/Info.plist.brand" >/dev/null \
        || { echo "FATAL: brand-values.mjs info-plist failed for brand $id (above)" >&2; return 1; }
    node "$values" tauri --out "$dir/tauri.mac.json" >/dev/null && [ -s "$dir/tauri.mac.json" ] \
        || { echo "FATAL: brand-values.mjs tauri failed for brand $id (above)" >&2; return 1; }
    cp "$plist" "$dir/Info.plist.saved" || { echo "FATAL: could not copy $plist aside" >&2; return 1; }
    K2_MAC_BRAND_SAVED="$dir/Info.plist.saved"
    K2_MAC_BRAND_PLIST="$plist"
    # ("EXIT" quoted: scripts/ci/cargo-deny.sh reads `-p <word>` here as a crate.)
    K2_MAC_BRAND_PREV_TRAP="$(trap -p "EXIT")"
    prev=""
    [ -z "$K2_MAC_BRAND_PREV_TRAP" ] || prev="$(eval "_k2_trap_cmd ${K2_MAC_BRAND_PREV_TRAP#trap }")"
    # The caller's command runs after, with the exit status it would have
    # seen: `(exit N) && :` sets $? without tripping a caller's set -e.
    # shellcheck disable=SC2064 # the caller's command is fixed now, on purpose
    trap "_k2_mb_rc=\$?; k2_mac_brand_end --exiting || :; (exit \$_k2_mb_rc) && :; $prev" EXIT
    cp "$dir/Info.plist.brand" "$plist" || { k2_mac_brand_end; echo "FATAL: could not write brand $id's $plist" >&2; return 1; }
    K2_MAC_BRAND_ARGS=(--config "$dir/tauri.mac.json")
    echo "  Brand $id: tauri build gets --config target/brand/tauri.mac.json; src-tauri/Info.plist carries brand $id's usage strings until the build ends."
}

# k2_mac_brand_end [--exiting]: puts src-tauri/Info.plist back from its
# copy, checks it, and gives the caller its EXIT trap back (not with
# --exiting, from inside that trap: bash 3.2 drops the rest of a trap that
# is reset while it runs, the caller's own command included). Nothing for
# brand k2; safe twice.
k2_mac_brand_end() {
    K2_MAC_BRAND_ARGS=()
    K2_MAC_BRAND_ID=""
    [ -n "$K2_MAC_BRAND_SAVED" ] || return 0
    local saved="$K2_MAC_BRAND_SAVED" plist="$K2_MAC_BRAND_PLIST" rc=0
    K2_MAC_BRAND_SAVED=""
    if [ "${1:-}" != --exiting ]; then
        if [ -n "$K2_MAC_BRAND_PREV_TRAP" ]; then eval "$K2_MAC_BRAND_PREV_TRAP"; else trap - EXIT; fi
    fi
    K2_MAC_BRAND_PREV_TRAP=""
    if cp "$saved" "$plist" && cmp -s "$saved" "$plist"; then
        rm -f "$saved"
        echo "  src-tauri/Info.plist put back."
    else
        echo "FATAL: could not put src-tauri/Info.plist back: its tracked copy is at $saved" >&2
        rc=1
    fi
    return "$rc"
}

# The parallel builds' background pids while they run (tauri, k5-cli, and
# the sidecars when K2_MAC_BUILD_STOP_CHECK is set), for a caller's EXIT
# trap: k2_mac_build_kill. A script's `&` jobs ignore Ctrl-C, so without it
# an interrupted release left them building. Bounded: TERM, up to
# K2_MAC_BUILD_KILL_GRACE seconds (3), then KILL (k2_kill_tree_hard), so the
# wait after it never hangs an EXIT trap.
K2_MAC_BUILD_PIDS=""
k2_mac_build_kill() {
    local p
    for p in $K2_MAC_BUILD_PIDS; do k2_kill_tree_hard "$p" "${K2_MAC_BUILD_KILL_GRACE:-3}"; done
    for p in $K2_MAC_BUILD_PIDS; do wait "$p" 2>/dev/null || true; done
    K2_MAC_BUILD_PIDS=""
}

# K2_MAC_BUILD_STOP_CHECK=<command> (release.sh's Step 2): the sidecar build
# runs in the background too, and every K2_MAC_BUILD_STOP_POLL_SECS (5) the
# command is run; when it exits 0 (a pre-flight check failed meanwhile) the
# three builds are stopped, `<command> report` prints why, and the build
# returns 1. Nothing in this step signs anything (Step 3 does), so a stop
# leaves only build files in target/. Unset (dev-build.sh, build-app.sh,
# Step 8.5): the sidecars build in the foreground as before.
#
# k2_build_mac_binaries <app-path>   e.g. target/release/bundle/macos/K2.app
# (target/release/bundle/macos/${K2RN_APP}: K5.app for brand k5).
# Returns non-zero (after a FATAL line) on any failure. The build itself is
# called plainly, so a caller's `set -e` acts inside it as it always has
# (the EXIT trap then puts Info.plist back).
k2_build_mac_binaries() {
    local rc
    k2_mac_brand_begin || return 1
    _k2_build_mac_binaries "$@"
    rc=$?
    k2_mac_brand_end || rc=1
    return "$rc"
}

_k2_build_mac_binaries() {
    local app="$1"
    k2_mac_target_check || return 1
    local out k5_target k5_arch="arm64" k5_out
    out="$(k2_mac_out_dir)"
    k5_target="$(k2_mac_k5_cli_target)"
    if [ "$k5_target" = x86_64-apple-darwin ]; then k5_arch="x86_64"; fi
    k5_out="$out/k5-${k5_arch}/k5-cli"
    k2_mac_target_args
    # A cross build must be asked for the app it makes (its own folder), so
    # nothing later signs or packs the host-arch app by mistake.
    if [ -n "${K2_MAC_TARGET:-}" ]; then
        case "$app" in
            "$out"/bundle/macos/*.app) ;;
            *) echo "FATAL: k2_build_mac_binaries: $app is not under $out/bundle/macos (K2_MAC_TARGET=$K2_MAC_TARGET)" >&2; return 1 ;;
        esac
    fi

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
    k2_mac_frontend_skip_args || return 1

    if [ "${K2_MAC_BUILD_PARALLEL:-1}" = "0" ]; then
        echo ""; echo "  Build 1/2: tauri build --bundles app (frontend + k2 + bundle)..."
        (
            unset APPLE_SIGNING_IDENTITY
            k2_path_mapped bun run tauri build --bundles app ${K2_MAC_TARGET_ARGS[@]+"${K2_MAC_TARGET_ARGS[@]}"} ${K2_MAC_BRAND_ARGS[@]+"${K2_MAC_BRAND_ARGS[@]}"} ${K2_MAC_FRONTEND_ARGS[@]+"${K2_MAC_FRONTEND_ARGS[@]}"} || exit 1
        ) || { echo "FATAL: tauri build failed" >&2; return 1; }
        [ -d "$app" ] || { echo "FATAL: $app missing after tauri build" >&2; return 1; }

        echo ""; echo "  Build 2/2: k2-daemon, k2-power-helper, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd (one cargo call)..."
        _k2_mac_sidecar_cargo \
            || { echo "FATAL: sidecar build (k2-daemon, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd) failed" >&2; return 1; }
        k2_build_mac_k5_cli "$k5_out" "$k5_target" || return 1
    else
        local tdir="${K2_MAC_TAURI_TARGET_DIR:-$PWD/target/tauri}" k5dir="${K2_MAC_K5_CLI_TARGET_DIR:-$PWD/target/k5-cli}"
        local tpid k5pid="" trc=0 k5rc=0 src=0 t0 tout
        case "$tdir" in /*) ;; *) tdir="$PWD/$tdir" ;; esac
        case "$k5dir" in /*) ;; *) k5dir="$PWD/$k5dir" ;; esac
        # tauri build --target <triple> writes under <dir>/<triple>/release.
        tout="$tdir/release"
        [ -n "${K2_MAC_TARGET:-}" ] && tout="$tdir/$K2_MAC_TARGET/release"
        k2_mac_build_jobs
        K2_MAC_K5_CLI_JOBS="${K2_MAC_K5_CLI_JOBS:-$K2_MAC_TAURI_JOBS}"
        # Fail fast before spawning background builds if the k5-cli rustup target is missing.
        k2_mac_k5_cli_targets_check "$k5_target" || return 1
        t0="$(date +%s)"
        echo ""; echo "  Builds 1+2+3 at once: tauri build --bundles app (frontend + k2 + bundle; ${K2_MAC_TAURI_JOBS} jobs, target $tdir),"
        echo "  k5-cli (thin ${k5_arch}; ${K2_MAC_K5_CLI_JOBS} jobs, target $k5dir), and"
        echo "  k2-daemon, k2-power-helper, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd (one cargo call, ${K2_MAC_SIDECAR_JOBS} jobs)..."
        rm -rf "$tout/bundle"
        _k2_tauri_build_bg "$tdir" &
        tpid=$!
        _k2_k5_cli_build_bg "$k5dir" "$k5_out" "$k5_target" &
        k5pid=$!
        K2_MAC_BUILD_PIDS="$tpid $k5pid"
        if [ -n "${K2_MAC_BUILD_STOP_CHECK:-}" ]; then
            local spid
            CARGO_BUILD_JOBS="$K2_MAC_SIDECAR_JOBS" _k2_mac_sidecar_cargo &
            spid=$!
            K2_MAC_BUILD_PIDS="$tpid $k5pid $spid"
            # While the sidecars build, then (when they built) while tauri
            # or k5-cli still do: a sidecar failure is still seen at once.
            local phase
            for phase in sidecars rest; do
                while if [ "$phase" = sidecars ]; then kill -0 "$spid" 2>/dev/null; else kill -0 "$tpid" 2>/dev/null || kill -0 "$k5pid" 2>/dev/null; fi; do
                    if "$K2_MAC_BUILD_STOP_CHECK"; then
                        k2_mac_build_kill
                        "$K2_MAC_BUILD_STOP_CHECK" report || true
                        echo "FATAL: the Mac build was stopped (above): a check that runs beside it failed" >&2
                        return 1
                    fi
                    sleep "${K2_MAC_BUILD_STOP_POLL_SECS:-5}"
                done
                if [ "$phase" = sidecars ]; then
                    wait "$spid" || src=$?
                    [ "$src" = 0 ] || break
                fi
            done
            K2_MAC_BUILD_PIDS="$tpid $k5pid"
        else
            CARGO_BUILD_JOBS="$K2_MAC_SIDECAR_JOBS" _k2_mac_sidecar_cargo || src=$?
        fi
        if [ "$src" != 0 ]; then
            k2_kill_tree "$tpid"
            [ -n "$k5pid" ] && k2_kill_tree "$k5pid"
            wait "$tpid" 2>/dev/null || true
            [ -n "$k5pid" ] && wait "$k5pid" 2>/dev/null || true
            K2_MAC_BUILD_PIDS=""
            echo "FATAL: sidecar build (k2-daemon, k2-ptyd, k2-export, k2-deckrender, k2-scenerender, k2-node, k2-menubar, k2-deskd) failed (the tauri build was stopped; k5-cli stopped)" >&2
            return 1
        fi
        echo "  sidecars built ($(( $(date +%s) - t0 ))s); waiting for k5-cli and tauri..."
        wait "$k5pid" || k5rc=$?
        if [ "$k5rc" != 0 ]; then
            k2_kill_tree "$tpid"
            wait "$tpid" 2>/dev/null || true
            K2_MAC_BUILD_PIDS=""
            echo "FATAL: the k5-cli build failed (the tauri build was stopped; its lines start with [k5-cli])" >&2
            return 1
        fi
        wait "$tpid" || trc=$?
        K2_MAC_BUILD_PIDS=""
        [ "$trc" = 0 ] || { echo "FATAL: tauri build failed (its lines start with [tauri])" >&2; return 1; }
        [ -d "$tout/bundle/macos/$(basename "$app")" ] \
            || { echo "FATAL: $tout/bundle/macos/$(basename "$app") missing after tauri build" >&2; return 1; }
        # Every caller (signing, DMG, update bundle) uses $out/bundle
        # (target/release/bundle for the host's own arch).
        rm -rf "$out/bundle"
        mkdir -p "$out"
        mv "$tout/bundle" "$out/bundle" || { echo "FATAL: could not move the tauri bundle into $out/bundle" >&2; return 1; }
        [ -d "$app" ] || { echo "FATAL: $app missing after tauri build" >&2; return 1; }
        echo "  all three builds done ($(( $(date +%s) - t0 ))s)."
    fi

    k2_check_bundled_dfn3 "$app/Contents/Resources" || return 1
    k2_check_bundled_notices "$app" || return 1

    local bin
    for bin in k2-daemon k2-power-helper k2-ptyd k2-export k2-deckrender k2-scenerender k2-node k2-menubar k2-deskd k5-handover; do
        [ -x "$out/$bin" ] || { echo "FATAL: $bin missing at $out/$bin after cargo build" >&2; return 1; }
    done
    assert_daemon_oauth_not_placeholder "$out/k2-daemon" || return 1
    k2_standalone_check_header_pad "$out/k2-daemon" "$PWD" || return 1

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
    [ -x "$k5_out" ] || { echo "FATAL: k5-cli missing at $k5_out after its build" >&2; return 1; }
    cp "$k5_out" "$app/Contents/MacOS/k5-cli" || return 1
    echo "  k5-cli (thin $k5_arch) copied into the bundle."
    if [ -n "${K2_MAC_TARGET:-}" ]; then
        # The Intel app: every program in it checked a thin x86_64 Mach-O
        # (no universal file, no arm64 slice) before anything signs it.
        k2_assert_mac_app_arch "$app" x86_64 || return 1
    fi

    # Before anything signs it: no file in the app holds this Mac's home or
    # user name (the path maps above, proven on the built bytes).
    echo ""; echo "  Checking $app for build paths..."
    k2_assert_no_build_paths "$app" || return 1
}

# k2_assert_mac_app_arch <app> <x86_64|arm64>: every Mach-O in the app
# (executables, libraries, nested helpers) is a thin file of that arch. The
# Apple silicon app keeps one allowed universal file (Contents/MacOS/k5-cli,
# arm64 + x86_64, as it has shipped since 0.46.15) and is not checked here
# today; the Intel app has none. scripts/lib/mac-app-arch.py does the
# reading (the signer runs the same rule on the update bundle).
k2_assert_mac_app_arch() {
    python3 -I "$(dirname "${BASH_SOURCE[0]}")/mac-app-arch.py" "$1" "$2"
}

# The bridge's strings check on a built, signed app (PRD bridge 6.4 and 18,
# T2c/T23): none of its programs holds the handover's test-rig successor or
# a debug k2-deskd's marker, and a partner build holds none of the switch's
# words. Reads only; release.sh calls it at Step 3. The checker and its
# self-test: tests/packaging/bridge-release-strings.sh.
k2_bridge_strings_check() {
    bash "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/tests/packaging/bridge-release-strings.sh" "$@"
}

# The app's shell CLI where the code looks (0.47.1: K5 0.47.0's switch looked
# for _up_/cli/k5, which no bundle has), and in brand k5 the switch's own
# lookup run in the built app: k2_bundled_script_check <app> [--static]
# [runner...]. Reads only; release.sh calls it at Step 3 and the Intel leg
# at its sign and launch checks. scripts/lib/bundled-script-check.sh.
k2_bundled_script_check() {
    bash "$(dirname "${BASH_SOURCE[0]}")/bundled-script-check.sh" "$@"
}
