#!/usr/bin/env bash
# checks.sh — the steps of .github/workflows/checks.yml as one script, so
# the K2 Compute CI gate (scripts/ci/run-checks.sh) runs exactly what
# GitHub runs (plan-ci-release-on-k2-compute-v1 §3).
#
#   scripts/ci/checks.sh [--fail-fast] web|help-native|rust-check|rust-test|audit|all|brand-xy [--shard I/N]
#
#   --shard I/N  (rust-test / all only; or K2_CI_SHARD=I/N) split every
#                cargo-nextest run with --partition count:I/N --no-tests=pass
#                so N parallel compute jobs share the suite; one-shot steps
#                (cargo check examples and the hermetic shell tests) run on
#                shard 1 only.
#
#   web         packaging tests, bun install, gates, typecheck, vitest,
#               SDK typecheck, zen widget CLI, vite build   (checks.yml web)
#   help-native CLI native help proof (tests/cli/help_native.sh; checks.yml
#               help-native)
#   rust-check  cargo check -D warnings, all targets + the airgap feature,
#               and clippy's deny-level lints on k2-core and k2-daemon
#   rust-test   the test subsets of checks.yml's rust job, run with
#               cargo-nextest (profile ci, .config/nextest.toml; the node
#               needs cargo-nextest: run-checks.sh asks for it)
#   audit       cargo audit + osv-scanner over Cargo.lock, bun.lock and
#               the widget library's own lock, bundled libraries no older
#               than the app's (scripts/ci/bundled-libs.py),
#               pinned tools, the allow-list rules and a canary (checks.yml
#               audit; prd-security-sweep-0464-v1 SS14), and cargo deny:
#               the root deny.toml against every shipped crate; then the
#               Kessel crates (kessel-grid, kessel-wire) copied out of the
#               workspace and checked alone, with their own deny.toml
#               (scripts/kessel/standalone-check.sh)
#   brand-xy    the CI brand (brand/xy): the licence gate's report (never
#               a refusal here), cargo check with K2_BRAND_DIR,
#               the k5 binary built for it, the output judges on what
#               it prints, and its web bundle with its own Help explorer
#               catalog, scanned for our names
#               (tests/garden/renderer-partner-leaks.sh) (scripts/brand/xy-build.sh: in a folder of its
#               own under $TMPDIR, after a free-disk check, removed on
#               every way out)
#   all         the six, in that order
#
# Network: web (bun install) and audit (crates.io for cargo-audit, the
# osv-scanner release download, the RustSec database and osv.dev) need
# the internet. A compute job gets it on a Linux node under the default
# share network (`no-lan`: internet yes, LAN no). On a macOS node a team
# tenant's `no-lan` becomes `none` (no internet at all), so these two
# parts stay on Linux nodes.
#
# KEEP IN STEP with checks.yml until checks.yml calls this script (stage 1:
# checks.yml → dispatch-only, these statuses are the gate). A step added
# there and not here makes the compute gate weaker than GitHub's.
#
# Every step runs, even after one fails: one red never hides the next. A
# command that fails is recorded with its step, and the part ends with all
# of them listed ("checks: <part> FAILED, N step(s):") and exit 1. With
# --fail-fast the first failing command stops the part instead (`set -e`),
# as before. Tests fail loudly either way. Never touches ~/.k2 (every suite
# uses temp homes; a compute job's HOME is its own dir and no K2_* reaches
# it).
set -Euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

CHECKS_STEP="(before the first step)"
CHECKS_FAILED=()
CHECKS_FAIL_FAST=0
step() { CHECKS_STEP="$*"; echo ""; echo "── checks: $* ──"; }
# The ERR trap sees each failing command (not one tested by if, while, ||
# or &&, except the last of an && or || list); -E carries it into the part
# functions. A test script's own failures stay inside its process: only its
# exit code is seen here.
_checks_failed() {
    local rc="$1" cmd="$2"
    CHECKS_FAILED+=("$CHECKS_STEP: ${cmd:0:200} (exit $rc)")
    echo "── checks: FAILED (exit $rc): $CHECKS_STEP ──" >&2
}
# checks_finish <part>: the summary, and the part's exit code.
checks_finish() {
    echo ""
    if [ ${#CHECKS_FAILED[@]} -eq 0 ]; then
        echo "checks: $1 passed"
        return 0
    fi
    echo "checks: $1 FAILED, ${#CHECKS_FAILED[@]} step(s):"
    printf '  FAIL %s\n' "${CHECKS_FAILED[@]}"
    return 1
}

# Run independent commands in parallel with bounded concurrency (default: CPU
# count capped at 8, overridable via K2_CI_PARALLEL_JOBS). Output is buffered
# per command and printed in deterministic input order. Fails loudly if any
# command exits non-zero (in default run-to-end mode each failed command is
# recorded in CHECKS_FAILED without double-counting; under --fail-fast returns
# 1 to stop immediately). Compatible with macOS bash 3.2 (no `wait -n`).
run_parallel_cmds() {
    local max_jobs="${K2_CI_PARALLEL_JOBS:-}"
    if [ -z "$max_jobs" ]; then
        max_jobs="$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)"
        if [ "$max_jobs" -gt 8 ]; then
            max_jobs=8
        fi
    fi
    case "$max_jobs" in ''|*[!0-9]*|0) echo "checks: K2_CI_PARALLEL_JOBS must be a positive integer (got $max_jobs)" >&2; exit 2 ;; esac
    local work cmd idx=0 rc=0 p
    local -a cmds=("$@") pids=() active=() failed=()
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-checks-par.XXXXXX")"
    for cmd in "${cmds[@]}"; do
        while [ "${#active[@]}" -ge "$max_jobs" ]; do
            local -a next=()
            local reaped=0
            for p in "${active[@]}"; do
                if kill -0 "$p" 2>/dev/null; then
                    next+=("$p")
                else
                    wait "$p" || true
                    reaped=1
                fi
            done
            if [ "$reaped" = 0 ] && [ "${#next[@]}" -gt 0 ]; then
                wait "${next[0]}" || true
                next=("${next[@]:1}")
            fi
            active=("${next[@]+"${next[@]}"}")
        done
        (
            trap - ERR
            set +e
            bash -euo pipefail -c "$cmd" > "$work/$idx.log" 2>&1
            wrc=$?
            printf '%s\n' "$wrc" > "$work/$idx.rc"
            exit "$wrc"
        ) &
        pids+=("$!")
        active+=("$!")
        idx=$((idx + 1))
    done
    for p in "${pids[@]}"; do
        wait "$p" || true
    done
    for idx in "${!cmds[@]}"; do
        echo ""
        echo "── checks (parallel): ${cmds[$idx]} ──"
        if [ -f "$work/$idx.log" ]; then
            cat "$work/$idx.log"
        fi
        local wrc
        wrc="$(cat "$work/$idx.rc" 2>/dev/null || echo 1)"
        if [ "$wrc" != 0 ]; then
            echo "checks: FAILED (exit $wrc): ${cmds[$idx]}" >&2
            failed+=("${cmds[$idx]}")
            if [ "$CHECKS_FAIL_FAST" = 0 ]; then
                _checks_failed "$wrc" "${cmds[$idx]}"
            fi
            rc=1
        fi
    done
    rm -rf "$work"
    if [ "$rc" != 0 ]; then
        echo "checks: ${#failed[@]} parallel step(s) failed" >&2
        if [ "$CHECKS_FAIL_FAST" = 1 ]; then
            return 1
        fi
    fi
}

part_web() {
    step "Arch/Omarchy packaging lock";            bash tests/packaging/arch-omarchy-bundle.sh
    step "third-party notices ship in every output (no build)"; bash scripts/check-third-party-notices.sh
    step "third-party notices check on broken copies"; bash tests/packaging/third-party-notices.sh
    step "release source archives (stub curl)";    bash tests/packaging/release-source-archives.sh
    step "Arch PKGBUILD sources, sums, syntax";    bash scripts/check-arch-pkgbuild.sh
    step "Arch PKGBUILD check on broken fixtures"; bash tests/packaging/check-arch-pkgbuild.sh
    step "Published Arch package never changes (stubbed)"; bash tests/packaging/arch-upload-pkg.sh
    step "Omarchy k2-bin recipe";                  bash scripts/check-omarchy-recipe.sh
    step "Omarchy recipe check on broken fixtures"; bash tests/packaging/check-omarchy-recipe.sh
    step "X socket folder tmpfiles entry (real systemd-tmpfiles)"; bash tests/packaging/x11-tmpfiles.sh
    step "Linux SHA256SUMS (stubbed)";             bash tests/packaging/linux-sums.sh
    step "Step 10.6, failed Arch build (stubbed)"; bash tests/packaging/linux-sums-step.sh
    step "Release lock (stub k2-node)";            bash tests/packaging/release-lock.sh
    step "Release step timings (temp dirs)";       bash tests/packaging/release-timer.sh
    step "Release k2-ptyd checks (dry)";           bash tests/packaging/release-ptyd-checks.sh
    step "Windows signing broker (stubbed)";       bash tests/packaging/windows-sign-broker.sh
    step "Windows release build, stub box";        bash tests/packaging/windows-nsis-build-flow.sh
    step "Windows setup added after a release";    bash tests/packaging/windows-sign-after-release.sh
    step "Linux builds on K2 Compute (stubbed)";   bash tests/packaging/compute-release.sh
    step "Update signing on the signing host (stubbed)";     bash tests/packaging/updater-signing.sh
    step "CI gate scripts (stubbed)";              bash tests/packaging/ci-gate.sh
    step "checks.sh runs every step and lists every red"; bash tests/packaging/checks-collect.sh
    step "release-profile gate (no undocumented --release in CI/test scripts)"; python3 -B scripts/ci/release-profile-gate.py
    step "release-profile gate self-test";         bash tests/packaging/release-profile-gate.sh
    step "k2-daemon test groups (no cargo)";       bash scripts/check-daemon-test-targets.sh
    step "Test-group check on broken layouts";     bash tests/packaging/daemon-test-targets.sh
    step "k2-node Mac wall test list (no cargo)";  bash scripts/ci/k2-node-mac-tests.sh check
    step "Mac wall test list check on broken lists"; bash tests/garden/k2-node-mac-tests.sh
    step "k2-daemon Mac login-shell test list (no cargo)"; bash scripts/ci/k2-daemon-mac-tests.sh check
    step "Mac login-shell test list check on broken lists"; bash tests/garden/k2-daemon-mac-tests.sh
    step "macOS test run script (stubbed)";        bash tests/garden/mac-tests.sh
    step "macOS test run build-jobs isolation (stubbed)"; bash tests/packaging/mac-tests-build-jobs.sh
    step "Embedded Python compiles (cli/k2, tests, scripts)"; bash tests/check-embedded-python.sh
    step "Rust pin (rust-toolchain.toml)";         bash tests/packaging/rust-pin.sh
    step "bundled libraries check on made-up trees (offline)"; bash tests/packaging/bundled-libs.sh
    step "cargo-deny policy and git pins (no cargo)"; bash tests/packaging/cargo-deny-policy.sh
    step "advisory build guards on broken trees (no cargo)"; bash tests/packaging/audit-build-guard.sh
    step "release.sh compute mode (stubbed)";      bash tests/packaging/release-compute-mode.sh
    step "Linux build gate on K2 Compute (stubbed)"; bash tests/packaging/linux-gate.sh
    step "Release gates on K2 Compute (stubbed)";  bash tests/packaging/release-gates.sh
    step "verb-list gate: a release fails without the private list"; bash tests/packaging/verb-list-gate.sh
    step "release.sh refuses K5_REHEARSAL";         bash tests/packaging/release-refuses-rehearsal.sh
    step "brand k5's root-helper installer: dl.k5.dev first, GitHub fallback"; bash tests/packaging/root-helper-k5-fallback.sh
    step "brand k5's install-mail-helper.sh: dl.k5.dev first, GitHub fallback"; bash tests/packaging/mail-helper-k5-fallback.sh
    step "release.sh waits + Step 0.5 env (stubbed)"; bash tests/packaging/release-wait-and-preflight.sh
    step "macOS sidecars build once (stubbed)";    bash tests/packaging/build-once.sh
    step "Release path maps and build-path gate";  bash tests/packaging/build-paths.sh
    step "Release Step 8 check-to-sign SHA-256 pins"; bash tests/packaging/release-r3-sign-pin.sh
    step "Release Step 8 TTL preflight, CARGO_INCREMENTAL=0, free-space check"; bash tests/packaging/release-r3-preflight-and-ttl.sh
    step "bun install";                            bun install --frozen-lockfile
    step "third-party notices' npm licence copies"; bash scripts/check-third-party-notices.sh --npm
    step "k2-home gate";                           bash scripts/k2-home-gate.sh
    step "k2-home gate's .k2 half on broken trees"; bash tests/garden/k2-home-dot-gate.sh
    step "brand inventory script";                 bash tests/garden/brand-inventory.sh
    step "brand gate (no new product or command name, or k2.dev)"; bash scripts/brand-gate.sh
    step "zone gate on broken trees";              bash tests/garden/zone-gate.sh
    step "brand gate on broken trees";             bash tests/garden/brand-gate.sh
    step "brand output judges on small corpora";   bash tests/garden/brand-output-judges.sh
    step "brand corpus collection, stand-in binary"; bash tests/garden/collect-outputs.sh
    step "k2.dev report on a stand-in corpus";     bash tests/garden/k2dev-report.sh
    step "no code fetches a provenance id";        bash tests/garden/provenance-no-fetch.sh
    step "private-names gate on made-up lists";    bash tests/garden/private-names-gate.sh
    step "partner update lines, stand-in binary";  bash tests/garden/update-output.sh
    step "ceiling-zero gate on scratch repos";     bash tests/garden/ceiling-zero-gate.sh
    step "licence gate on fixture lockfiles";      bash tests/garden/licence-gate.sh
    step "the brand mark is static data (only its reader reads it)"; bash scripts/brand/mark-static-gate.sh
    step "release brand-mark check on made-up binaries"; bash tests/garden/brand-mark.sh
    step "bridge release strings check on made-up binaries"; bash tests/packaging/bridge-release-strings.sh --self-test
    step "no-bash check on made-up files";         bash tests/garden/no-bash-check.sh
    step "no-MPL-touch check: its list is current, and on made-up trees"; bash tests/garden/no-mpl-touch.sh
    step "brand name policy (brand.sh lint), offline"; bash tests/garden/brand-lint.sh
    step "brand/k5's ASSETS.sha256 is current (every file, brand.toml too)"; bash brand/k5/make-assets-sha256.sh --check
    step "no placeholder key in a build to ship, offline"; bash tests/garden/no-placeholder-key.sh
    step "k2-literal gate on broken trees";        bash tests/garden/k2-literal-gate.sh
    step "distributor pipeline template, offline"; bash tests/garden/distributor-template.sh
    step "interop wire comparer on fixtures";     python3 -B tests/interop/test_wire_compare.py
    step "interop Postal test plane, no sockets";  python3 -B tests/interop/test_postal_plane.py
    step "private-docs gate";                      bash scripts/private-docs-gate.sh
    step "typecheck:web";                          bun run typecheck:web
    step "vitest";                                 bash scripts/ci/vitest.sh
    step "App server SDK typecheck";               bunx tsc -p sdk/server/tsconfig.json
    # Every generated file this part can check: the App server SDK dist,
    # the CLI explorer catalog, the styles and the CLI goldens. No cargo
    # here, so contract-gen's outputs are checked in rust-test ("verb
    # catalog": k2-core's contract:: freshness test).
    step "generated files are fresh (regen.sh)";   bash scripts/regen.sh --check --no-cargo
    step "CLI tests take their k2 from _cli_under_test.sh"; bash tests/cli/cli_under_test_gate.sh
    step "every urlopen in cli/src carries the hand-over headers"; bash tests/cli/k5_urlopen_gate.sh
    step "k2 study prints cli/text/study byte for byte"; bash tests/cli/study_text.sh
    step "k2 study k5-move: the bridge's page, on, in every list"; bash tests/cli/k5_bridge_study.sh
    step "the bridge's WHATS_NEW and study texts are the ruled ones"; bash tests/garden/bridge-texts.sh
    step "k2 help prints cli/text/help byte for byte"; bash tests/cli/help_text.sh
    step "the CLI test helper picks the program";  bash tests/cli/cli_under_test_helper.sh
    step "CLI help names no machine of ours";      bash tests/cli/help_node_names.sh
    step "k2 answers the same under every name";   bash tests/cli/called_as.sh
    step "k2 finds the files shipped beside it";   bash tests/cli/cli_script_dir.sh
    step "k5-cli ships, off by default";           bash tests/packaging/k5_cli_shipped_off_by_default.sh
    step "k5-cli is signed and checked as itself";  bash tests/packaging/k5_cli_signing_pins.sh
    step "k2 picks a workspace's dot-dir as the daemon does"; bash tests/cli/ws_dot_dir.sh
    step "urlencode never sends a value raw"; bash tests/cli/urlencode_bytes.sh
    step "no daemon call through a proxy or with a query token (lint)"; bash tests/cli/no_proxy_lint.sh
    step "a POST that tried the cell socket is sent once (lint)"; bash tests/cli/post_no_resend_lint.sh
    step "no daemon answer reaches python3 in argv (lint)"; bash tests/cli/python_argv_answer_lint.sh
    step "no shell value is pasted into a python3 or node program (lint)"; bash tests/cli/python_code_values_lint.sh
    step "no K2_CJ_ field or password in a child's argv or environment (lint)"; bash tests/cli/secret_argv_env_lint.sh
    step "a test guest's password stays off every child's argv and environment (stub daemon)"; bash tests/cli/app_test_guest_password_off_argv.sh
    step "the typed-back recovery words stay off every child's argv and environment (stub vault)"; bash tests/cli/vault_recovery_words_off_argv.sh
    step "k2 hostchat open keeps the owner link off every child's argv and environment (stub daemon and vault)"; bash tests/cli/hostchat_open_link_off_argv.sh
    step "k2 ci signer add takes the pairing code on stdin (stub daemon and vault)"; bash tests/cli/ci_signer_code_stdin.sh
    step "a value flag as the last word is a usage error on the most-used verbs (stub daemon)"; bash tests/cli/need_value.sh
    step "k2 compute local enable takes the enroll code and ticket on stdin (stub daemon)"; bash tests/cli/compute_local_enable_stdin.sh
    step "remote tokens have a stdin form and stay off every child's argv and environment (stub server)"; bash tests/cli/remote_token_stdin.sh
    step "k2 connect login says live only when the tunnel started (stub server)"; bash tests/cli/connect_login_live.sh
    step "k2 compute fetch gets every file of a job with many (stub daemon)"; bash tests/cli/compute_fetch_many_artifacts.sh
    step "--json verbs print only JSON on stdout with a bulletin unread (stub daemon)"; bash tests/cli/json_stdout_bulletin.sh
    step "k2 never sends a daemon request through a proxy (stub daemon)"; bash tests/cli/no_proxy_to_daemon.sh
    step "one proxy rule in Rust, the CLI's curl and its Python (parity table)"; bash tests/cli/proxy_rule_parity.sh
    step "k2 names a body file the Windows way in Git Bash"; bash tests/cli/windows_curl_body_path.sh
    step "k2 heartbeat wake sends the session passport"; bash tests/cli/heartbeat_wake_passport.sh
    step "k2 heartbeat wake says why when it cannot run (stub daemon)"; bash tests/cli/heartbeat_wake_errors.sh
    step "k2 heartbeat log says why when it cannot show the log (stub daemon)"; bash tests/cli/heartbeat_log_errors.sh
    step "k2 fed never sends the owner token from a session"; bash tests/cli/fed_passport.sh
    step "a socket-first sender's TCP fallback never carries the owner token in a session (stub daemon)"; bash tests/cli/socket_first_no_owner.sh
    step "a socket-first sender's TCP fallback never carries the owner token in a session (lint)"; bash tests/cli/socket_first_no_owner_lint.sh
    step "the CLI name rewrite, on a copy";        bash tests/garden/cli-name-flip.sh
    step "the dispatcher arm reader";              bash tests/garden/dispatcher-arms.sh
    step "k2 zen widget CLI (no daemon)";          bash tests/cli/zen_widget_offline.sh
    step "Zen library licence banners (the rule)"; node scripts/zen-lib/check-banners.mjs --self-test
    step "Zen library licence banners (each file)"; node scripts/zen-lib/check-banners.mjs
    step "k2 on a virtual desktop never acts as the owner"; bash tests/cli/virtual_desktop_owner_guard.sh
    step "k2 desktop on a Linux server (stub daemon)"; bash tests/cli/desktop_virtual_cli.sh
    step "k2 desktop ask and the Mac's permission steps (stub daemon)"; bash tests/cli/desktop_ask_cli.sh
    step "vite build hosted web";                  bun run vite:build:web
    step "the web build carries the third-party notices"
    bash scripts/check-third-party-notices.sh --web-out "out/web/app/$(node -p 'require("./package.json").version')"
}

part_help_native() {
    step "the help k5 answers itself is a plain print in bash"; bash tests/cli/help_native.sh
}

part_rust_check() {
    export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
    export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
    step "cargo check -D warnings, all targets"
    RUSTFLAGS="-D warnings" cargo check -p k2-core -p k2-client -p k2-daemon-ctx -p k2-docs -p k2-sql -p k2-desktop -p k2-daemon -p k2-embed -p k2-node-proto -p k2-node \
        -p k2-root-proto -p k2-root-helper -p k2-app-engine -p kessel-pty -p k2-ptyd -p kessel-grid -p kessel-wire -p k2-release-keys -p k2-export \
        -p k2-deskd-proto -p k2-deskd -p k2-deckrender -p k2-scenerender --all-targets
    step "cargo check airgap feature"
    RUSTFLAGS="-D warnings" cargo check -p k2-core -p k2-daemon --features airgap --all-targets
    # Clippy's deny-level lints only: clippy exits non-zero on an error, not
    # on a warning. The same RUSTFLAGS as above (so nothing rebuilds); the
    # trailing -W warnings puts clippy's own warnings back to warnings.
    step "clippy deny-level lints, k2-core"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p k2-core --all-targets --no-deps -- -W warnings
    # The Kessel terminal crates are published: all clippy warnings deny.
    step "clippy -D warnings, kessel-grid and kessel-wire"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p kessel-grid -p kessel-wire --all-targets --no-deps -- -D warnings
    step "clippy deny-level lints, k2-daemon-ctx"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p k2-daemon-ctx --all-targets --no-deps -- -W warnings
    step "clippy deny-level lints, k2-docs"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p k2-docs --all-targets --no-deps -- -W warnings
    step "clippy deny-level lints, k2-sql"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p k2-sql --all-targets --no-deps -- -W warnings
    step "clippy deny-level lints, k2-desktop"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p k2-desktop --all-targets --no-deps -- -W warnings
    step "clippy deny-level lints, k2-daemon"
    RUSTFLAGS="-D warnings" cargo clippy --locked -p k2-daemon --all-targets --no-deps -- -W warnings
}

# Advisories K2 lets through are listed with a reason and a review-by date
# (ignoreUntil, at most 90 days out) in osv-scanner.toml; .cargo/audit.toml
# repeats the RustSec IDs for cargo audit. audit-ignores.py enforces the
# rules, and an expired entry fails the part. Its header says how to renew
# or drop an entry.
# cargo audit fails on vulnerabilities, unmaintained and unsound crates, not
# on yanked versions: a yanked version has no advisory ID to allow-list. It
# still prints them (2026-10-24: clipboard-win 5.4.1 via arboard on
# Windows); bump those with the dependency PRD.
#
# cargo deny: the app-wide policy (the root deny.toml: the Kessel licence
# allowlist, RustSec, git sources) against every crate K2 ships, each with
# its default features, on Cargo.lock, and against every other K2-owned
# Cargo.lock (the app template, third_party), each on a copy outside the
# repo. scripts/ci/cargo-deny.sh holds both lists, names the locks it
# doesn't check and why, and says how it is scoped.
part_audit() {
    step "advisory allow-list rules";              python3 scripts/ci/audit-ignores.py check
    step "bundled libraries keep up with the app's"; python3 -I scripts/ci/bundled-libs.py
    step "install audit tools (cargo-audit, cargo-deny, osv-scanner)"
    # osv-scanner downloads a standalone binary and does not touch cargo's
    # install metadata, so it overlaps safely with the cargo-install chain.
    run_parallel_cmds \
        "cargo install cargo-audit --locked --version =0.22.2 --root target/audit-tools && bash scripts/ci/cargo-deny.sh install target/audit-tools" \
        "bash scripts/ci/install-osv-scanner.sh target/audit-tools"
    step "scanners catch a known advisory";        bash tests/packaging/audit-canary.sh target/audit-tools
    step "cargo audit + osv-scanner + cargo deny (parallel)"
    run_parallel_cmds \
        "target/audit-tools/bin/cargo-audit audit --deny unmaintained --deny unsound --file Cargo.lock" \
        "target/audit-tools/osv-scanner scan source --lockfile bun.lock --lockfile Cargo.lock --lockfile package-lock.json:scripts/zen-lib/vendor-package-lock.json --config osv-scanner.toml" \
        "bash scripts/ci/cargo-deny.sh check target/audit-tools/bin/cargo-deny"
    step "Kessel crates alone, outside the workspace (registry crates only)"
    bash scripts/kessel/standalone-check.sh --deny target/audit-tools/bin/cargo-deny kessel-grid kessel-wire
}

part_rust_test() {
    # cargo-nextest, profile `ci` (.config/nextest.toml): every test in its
    # own process, no retries, JUnit at target/nextest/ci/junit.xml. One
    # RUSTFLAGS for the whole part: a RUSTFLAGS change rebuilds every crate,
    # and the k2-client / k2-ptyd steps used to run without it, so k2-core
    # and its tree compiled twice per run. rust-check already holds every
    # crate here to -D warnings, so the flag changes no outcome.
    #
    # Invocations are consolidated by feature set and target boundary (6
    # nextest runs instead of 22 serial ones) so cargo compiles and nextest
    # schedules each group in one pass. When --shard I/N (or K2_CI_SHARD=I/N)
    # is set, every nextest call gets --partition count:I/N --no-tests=pass
    # and one-shot steps run on shard 1 only.
    export RUSTFLAGS="-D warnings"
    export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
    export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
    local -a shard_args=()
    if [ "$SHARD_TOTAL" -gt 1 ]; then
        step "rust-test shard ${SHARD_INDEX}/${SHARD_TOTAL}"
        shard_args=(--partition "count:${SHARD_INDEX}/${SHARD_TOTAL}" --no-tests=pass)
    fi

    # Build the k2-ptyd binary first: both k2-ptyd tests and k2-core's
    # ptyd_backend integration test spawn it.
    step "build k2-ptyd binary"
    cargo build -p k2-ptyd --bin k2-ptyd

    # Whole-crate suites with default features: one cargo build graph and one
    # unified nextest pool across all 19 crates.
    step "cargo nextest workspace crates (default features)"
    cargo nextest run --profile ci -p k2-client -p k2-brand -p k2-daemon-ctx -p k2-docs -p k2-sql -p k2-desktop -p k2-embed -p kessel-pty -p k2-ptyd -p kessel-grid -p kessel-wire -p k2-deskd-proto -p k2-deskd -p k2-release-keys -p k2-root-helper -p k2-node-proto -p k2-node -p k2-redact -p k2-app-engine ${shard_args[@]+"${shard_args[@]}"}

    # Hostile-worker suites (k2-export, k2-deckrender, k2-scenerender all
    # share the empty marker feature test-hostile).
    step "cargo nextest hostile-worker crates (test-hostile)"
    cargo nextest run --profile ci -p k2-export -p k2-deckrender -p k2-scenerender --features test-hostile ${shard_args[@]+"${shard_args[@]}"}

    # k2-root-proto's test-signer feature pulls test-only crypto deps; keep it
    # isolated from the default-feature batch.
    step "cargo nextest k2-root-proto (test-signer)"
    cargo nextest run --profile ci -p k2-root-proto --features test-signer ${shard_args[@]+"${shard_args[@]}"}

    # k2-vault targeted integration tests (compiles only these two test bins).
    step "cargo nextest k2-vault"
    cargo nextest run --profile ci -p k2-vault --test compute_grant --test redact_pin ${shard_args[@]+"${shard_args[@]}"}

    # k2-core targeted lib + ptyd_backend suite (replaces 5 serial calls).
    step "cargo nextest k2-core (ptyd, contract, zen, compute, apps, sew)"
    cargo nextest run --profile ci -p k2-core --lib --test ptyd_backend -E 'binary(ptyd_backend) | (kind(lib) & (test(contract::) | test(zen::) | test(app_surface::) | test(compute::) | test(deploy::) | test(app_audit) | test(skin_link) | test(app_door) | test(app_grace::requests) | test(tool_hook::) | test(sew_revoke::) | test(skin::sew_tests) | test(connect_users::)))' ${shard_args[@]+"${shard_args[@]}"}

    # k2-daemon targeted lib + 5 integration binaries (replaces 5 serial calls
    # without compiling any unrequested standalone test binaries).
    step "cargo nextest k2-daemon (root helper, contract, compute, apps, sew)"
    cargo nextest run --profile ci -p k2-daemon --lib --test it_contract --test it_compute --test it_apps --test it_chat --test grant_hook_integration -E '(kind(lib) & (test(root_helper::) | test(root_helper_routes::update_version_tests::) | test(mail::helper::) | test(update_routes::tests::daemon_update) | test(cell_server::) | test(front443::) | test(mail::front_listener::) | test(compute_) | test(route_policy) | test(apps::) | test(chat_pass::) | test(tool_hook_worker::) | test(sew_mgmt::))) | binary(grant_hook_integration) | (binary(it_contract) & test(/^(contract_routes|app_api_integration)::/)) | (binary(it_compute) & test(/^(compute_integration|compute_results_integration|compute_secret_integration|compute_place_integration)::/)) | (binary(it_apps) & test(/^(apps_runtime_integration|apps_door_integration|apps_gateway_link_integration)::/)) | (binary(it_chat) & test(/^(chat_pass_integration|chat_pass_mint_integration)::/))' ${shard_args[@]+"${shard_args[@]}"}

    if [ "$SHARD_INDEX" -eq 1 ]; then
        # nextest runs no doctests; these crates' README examples are doctests.
        step "doctests kessel-grid, kessel-wire"
        cargo test --doc -p kessel-grid -p kessel-wire
        step "cargo check k2-root-helper test-keys examples"
        cargo check -p k2-root-helper --features test-keys --examples
        step "root helper and daemon unit shell tests (parallel)"
        run_parallel_cmds \
            "bash tests/cli/install_root_helper.sh" \
            "bash tests/cli/root_helper_cli.sh" \
            "bash tests/cli/front_cli.sh" \
            "bash tests/cli/provision_mail_helper.sh" \
            "bash tests/cli/provision_sew.sh" \
            "bash tests/packaging/install-daemon-root-helper.sh" \
            "bash tests/cli/daemon_unit_oompolicy.sh" \
            "bash tests/cli/daemon_unit_runtime_dir.sh" \
            "bash tests/cli/daemon_install_systemd_unit.sh" \
            "bash tests/cli/daemon_status_ptyd.sh" \
            "bash tests/cli/daemon_survive_switch.sh"
    fi
    unset RUSTFLAGS
}

part_brand_xy() {
    # Report only: what a partner pipeline's licence gate says on this tree.
    step "the xy brand: licence gate (report only)"
    bash scripts/brand/licence-gate.sh --brand xy --report
    step "the xy brand: name policy, check, build, brand mark, output judges"
    bash scripts/brand/xy-build.sh
    step "the xy brand: its web bundle and Help explorer name it only"
    [ -d node_modules ] || bun install --frozen-lockfile
    bash tests/garden/renderer-partner-leaks.sh
}

PART=""
SHARD_SPEC="${K2_CI_SHARD:-}"
while [ $# -gt 0 ]; do
    case "$1" in
        --fail-fast) CHECKS_FAIL_FAST=1; shift ;;
        --shard)
            if [ $# -lt 2 ]; then
                echo "checks: --shard requires a value I/N" >&2
                exit 2
            fi
            SHARD_SPEC="$2"; shift 2
            ;;
        --shard=*) SHARD_SPEC="${1#--shard=}"; shift ;;
        -*) echo "usage: scripts/ci/checks.sh [--fail-fast] web|help-native|rust-check|rust-test|audit|all|brand-xy [--shard I/N]" >&2; exit 2 ;;
        *)
            if [ -n "$PART" ]; then
                echo "usage: scripts/ci/checks.sh [--fail-fast] web|help-native|rust-check|rust-test|audit|all|brand-xy [--shard I/N]" >&2
                exit 2
            fi
            PART="$1"; shift
            ;;
    esac
done
SHARD_INDEX=1
SHARD_TOTAL=1
if [ -n "$SHARD_SPEC" ]; then
    if [[ ! "$SHARD_SPEC" =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]]; then
        echo "checks: --shard must be I/N with 1 <= I <= N (got $SHARD_SPEC)" >&2
        exit 2
    fi
    SHARD_INDEX="${BASH_REMATCH[1]}"
    SHARD_TOTAL="${BASH_REMATCH[2]}"
    if [ "$SHARD_INDEX" -gt "$SHARD_TOTAL" ]; then
        echo "checks: --shard must be I/N with 1 <= I <= N (got $SHARD_SPEC)" >&2
        exit 2
    fi
    case "$PART" in
        rust-test|all) ;;
        *) echo "checks: --shard is only supported for rust-test or all (got $PART)" >&2; exit 2 ;;
    esac
fi

if [ "$CHECKS_FAIL_FAST" = 1 ]; then
    set -e
else
    trap '_checks_failed "$?" "$BASH_COMMAND"' ERR
fi
case "$PART" in
    web) part_web ;;
    help-native) part_help_native ;;
    rust-check) part_rust_check ;;
    rust-test) part_rust_test ;;
    audit) part_audit ;;
    all) part_web; part_help_native; part_rust_check; part_rust_test; part_audit; part_brand_xy ;;
    brand-xy) part_brand_xy ;;
    # tests/packaging/checks-collect.sh: a part it exports (export -f), to
    # check the runner itself. Absent, it is a usage error.
    selftest) declare -F part_selftest >/dev/null || { echo "checks: no part_selftest" >&2; exit 2; }; part_selftest ;;
    *) echo "usage: scripts/ci/checks.sh [--fail-fast] web|help-native|rust-check|rust-test|audit|all|brand-xy [--shard I/N]" >&2; exit 2 ;;
esac
trap - ERR
PART_LABEL="$PART"
if [ "$SHARD_TOTAL" -gt 1 ]; then
    PART_LABEL="${PART} (shard ${SHARD_INDEX}/${SHARD_TOTAL})"
fi
checks_finish "$PART_LABEL"
