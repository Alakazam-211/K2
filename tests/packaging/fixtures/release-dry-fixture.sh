#!/usr/bin/env bash
# The fixture the release.sh dry-run tests share (tests/packaging/
# release-dry-run.sh and release-timings.sh): stubs on PATH for every
# external command and a fixture repository holding the real release.sh,
# release-lock.sh, daemon-manifest.sh, release-dry.sh, notary.sh,
# release-timer.sh and release-timings.sh, with stand-ins that log for the
# rest (signers, gates, compute, Windows, R2).
#
#   k2_release_dry_fixture
# needs: ROOT (this repo), V (the version), src (the fixture repo dir, made
# here), stub (the stub dir, on PATH later), T_LOG (logs), REAL_GIT; HOME
# and the git identity set by the caller. Leaves the caller in "$src", with
# one commit, plus an uncommitted WHATS_NEW.md line, an untracked file,
# .env and src-tauri/binaries (what a rehearsal carries over).
# Publishing commands log to $T_LOG/forbidden.log; the rest log and succeed.
k2_release_dry_fixture() {
# ── Stubs on PATH ──
# Publishing commands log to forbidden.log; the rest log and succeed.
cat > "$stub/git" <<'EOF'
#!/bin/bash
# Real git, except anything that writes to a remote or makes a tag.
sub="" skip=0 n=0 listing=0
for a in "$@"; do
    if [ "$skip" = 1 ]; then skip=0; continue; fi
    if [ -z "$sub" ]; then
        case "$a" in -C|-c|--git-dir|--work-tree) skip=1 ;; -*) ;; *) sub="$a" ;; esac
        continue
    fi
    n=$((n + 1))
    case "$a" in -l|--list|-n*|--contains|--points-at) listing=1 ;; esac
done
case "$sub" in
    push|send-pack|request-pull|update-server-info) echo "git $*" >> "$T_LOG/forbidden.log"; exit 0 ;;
    tag) if [ "$n" -gt 0 ] && [ "$listing" = 0 ]; then echo "git $*" >> "$T_LOG/forbidden.log"; exit 0; fi ;;
    update-ref) case " $* " in *" refs/tags/"*|*" refs/heads/"*) echo "git $*" >> "$T_LOG/forbidden.log"; exit 0 ;; esac ;;
esac
exec "$REAL_GIT" "$@"
EOF
cat > "$stub/gh" <<'EOF'
#!/bin/bash
echo "gh $*" >> "$T_LOG/gh.log"
case "$1 $2" in
    "variable get") echo "${T_GH_VAR:-github}"; exit 0 ;;
    "api repos/Alakazam-211/K2") echo true; exit 0 ;;
esac
echo "gh $*" >> "$T_LOG/forbidden.log"
exit 0
EOF
for t in curl aws ssh scp sudo osascript minisign k2 gsutil rclone wrangler; do
    printf '#!/bin/bash\necho "%s $*" >> "$T_LOG/forbidden.log"\nexit 0\n' "$t" > "$stub/$t"
done
for t in cargo bunx codesign; do
    printf '#!/bin/bash\necho "%s $* (in $PWD)" >> "$T_LOG/%s.log"\nexit 0\n' "$t" "$t" > "$stub/$t"
done
# bun logs and succeeds, except the brand reader (scripts/lib/release-names.sh
# reads the brand with scripts/brand-values.mjs): that runs for real.
REAL_BUN="$(command -v bun)" || { echo "FAIL: bun is needed (release-names.sh reads the brand with it)" >&2; return 1; }
export REAL_BUN
cat > "$stub/bun" <<'EOF'
#!/bin/bash
[ "${1:-}" = scripts/brand-values.mjs ] && exec "$REAL_BUN" "$@"
echo "bun $* (in $PWD)" >> "$T_LOG/bun.log"
exit 0
EOF
cat > "$stub/hdiutil" <<'EOF'
#!/bin/bash
echo "hdiutil $*" >> "$T_LOG/hdiutil.log"
for last; do :; done
mkdir -p "$(dirname "$last")" && echo "dmg bytes" > "$last"
EOF
cat > "$stub/xcrun" <<'EOF'
#!/bin/bash
echo "xcrun $*" >> "$T_LOG/xcrun.log"
case "$1" in
    --sdk) echo /fake/MacOSX.sdk; exit 0 ;;
    stapler) exit 0 ;;
    notarytool)
        case "$2" in
            submit)
                [ -f "$3" ] || exit 1
                [ "${T_NOTARY_FAIL:-0}" = 1 ] && { echo "notarytool: refused on purpose (test)"; exit 1; }
                echo '{"id":"0b8e7c52-1f0e-4c43-9d5b-2a7c1e9f3a11","message":"Successfully uploaded file"}'
                exit 0 ;;
            wait) echo '{"id":"0b8e7c52-1f0e-4c43-9d5b-2a7c1e9f3a11","status":"Accepted"}'; exit 0 ;;
            log) echo "notary log"; exit 0 ;;
        esac ;;
esac
exit 1
EOF
cat > "$stub/df" <<'EOF'
#!/bin/bash
if [ "${1:-}" = "-Pk" ]; then
    echo "Filesystem 1024-blocks Used Available Capacity Mounted on"
    printf '/dev/disk-stub 209715200 104857600 %s 50%% /\n' "${T_FREE_KB:-104857600}"
    exit 0
fi
exec /bin/df "$@"
EOF
chmod +x "$stub"/*

# ── The fixture repository: the real release.sh, release-lock.sh,
# release-dry.sh, daemon-manifest.sh, notary.sh and release-repo.sh;
# stand-ins for the rest ──
cd "$src"
mkdir -p scripts/lib scripts/ci cli/src src-tauri crates/k2-core crates/k2-daemon crates/k2-menubar crates/k2-client
cp "$ROOT/scripts/release.sh" "$ROOT/scripts/release-lock.sh" "$ROOT/scripts/daemon-manifest.sh" "$ROOT/scripts/release-timings.sh" scripts/
cp "$ROOT/scripts/lib/release-dry.sh" "$ROOT/scripts/lib/notary.sh" "$ROOT/scripts/lib/release-timer.sh" "$ROOT/scripts/lib/release-repo.sh" \
    "$ROOT/scripts/lib/release-source-archives.sh" "$ROOT/scripts/lib/release-resume.sh" "$ROOT/scripts/lib/release-pin-hashes.sh" "$ROOT/scripts/lib/release-preflight.sh" "$ROOT/scripts/lib/release-intel-compute.sh" \
    "$ROOT/scripts/lib/release-line.sh" "$ROOT/scripts/lib/release-hold.sh" "$ROOT/scripts/lib/release-hold.py" "$ROOT/scripts/lib/rc-version.sh" \
    "$ROOT/scripts/lib/release-upload.sh" scripts/lib/
# The release's names come from the brand: the real reader, brand files and
# the key list it checks them against.
cp "$ROOT/scripts/lib/release-names.sh" scripts/lib/
# The committed leg exceptions release-names.sh reads (no row for the fixture version).
cp "$ROOT/scripts/release-exceptions.py" "$ROOT/scripts/release-exceptions.tsv" scripts/
# The Mac steps as functions (Steps 3, 3.5, 5, 6 and the Intel app's 7.2):
# the real ones, over the stand-ins below.
cp "$ROOT/scripts/lib/release-mac.sh" scripts/lib/
# The Linux packages' names (Step 9's Arch package): the real reader.
cp "$ROOT/scripts/lib/linux-names.sh" scripts/lib/
cp "$ROOT/scripts/brand-values.mjs" scripts/
mkdir -p brand crates/k2-release-keys/src
cp -R "$ROOT/brand/k2" "$ROOT/brand/k5" brand/
cp "$ROOT/crates/k2-release-keys/src/lib.rs" crates/k2-release-keys/src/
printf '{\n  "name": "k2",\n  "version": "0.0.1"\n}\n' > package.json
printf '{\n  "version": "0.0.1"\n}\n' > src-tauri/tauri.conf.json
for c in src-tauri crates/k2-core crates/k2-daemon crates/k2-menubar crates/k2-client; do
    printf '[package]\nname = "x"\nversion = "0.0.1"\n' > "$c/Cargo.toml"
done
printf '# lock\n' > Cargo.lock
printf 'K2_CLI_VERSION="0.0.1"\n' > cli/src/prelude.sh
cp cli/src/prelude.sh cli/k2
printf '## %s — Rehearsal\n\nWhat a rehearsal ships.\n\n## 0.0.1 — Old\n\nOld.\n' "$V" > WHATS_NEW.md
# The third-party notices' links to K2's source at the last release's tag;
# Step 1 moves them (the real check script's --set-tag).
cp "$ROOT/scripts/check-third-party-notices.sh" scripts/
mkdir -p resources
printf 'Shiki: `https://github.com/Alakazam-211/K2/tree/v0.0.1/resources/notices/x.json`\n' > NOTICE.md
{
    printf 'PSL: `https://github.com/Alakazam-211/K2/blob/v0.0.1/crates/k2-vault/data/public_suffix_list.dat`\n'
    printf '<!-- BEGIN NOTICE.md -->\n'
    cat NOTICE.md
    printf '<!-- END NOTICE.md -->\n'
} > resources/THIRD-PARTY-NOTICES.md
printf '<plist/>\n' > src-tauri/entitlements.plist
printf '<plist/>\n' > src-tauri/entitlements-daemon.plist
printf 'target/\nnode_modules/\ndist-windows/\n.env\nsrc-tauri/binaries/\n.claude/\n' > .gitignore

cat > scripts/lib/rust-pin.sh <<'EOF'
k2_rust_pin_check() { echo "rust-pin" >> "$T_LOG/ran.log"; }
EOF
: > scripts/lib/compute-tier.sh
: > scripts/lib/linux-gate-spec.sh
# The gates: local by default (the old serial path). T_GATES=compute plays
# the K2 Compute path, its jobs waited on in release.sh's background watcher:
#   T_GATES_RESULT=pass (default)  the jobs end only once Step 2's build has
#                  run (ran.log "build") and the Windows build has started,
#                  so a run that waits on them before Step 2 times out (60 s)
#                  and fails; gates-end.txt records
#                  how many notarizations had been sent by then.
#   T_GATES_RESULT=fail  a gate fails at once.
#   T_GATES_RESULT=hang  the jobs never end (a sleep, pid in gates-sleep.pid).
cat > scripts/lib/release-gates.sh <<'EOF'
K2RG_INFRA=""
K2RG_LINUX_OK=0
K2RG_LINUX_JOB=""
K2RG_STATE=""
k2rg_mode() { echo "${T_GATES:-local}"; }
k2rg_reachable() { return 0; }
_k2rg_mac_where() { echo local; }
k2rg_local_all() {
    echo "gates" >> "$T_LOG/ran.log"
    bun run typecheck:web && bunx vitest run && bun run vite:build:web && cargo check --workspace --all-targets
}
k2rg_local() { echo "gate-here $1" >> "$T_LOG/ran.log"; cargo check --workspace --all-targets; }
k2rg_local_clean() { k2rg_local "$@"; }
k2rg_local_clean_done() { :; }
k2rg_begin() { K2RG_STATE="$T_LOG/gates-state"; mkdir -p "$K2RG_STATE"; K2RG_T0="$(date +%s)"; }
k2rg_submit_all() { echo "gates-submit" >> "$T_LOG/ran.log"; }
k2rg_wait_all() {
    local i=0
    echo "gates-wait" >> "$T_LOG/ran.log"
    case "${T_GATES_RESULT:-pass}" in
        fail)
            echo "  ✗ vitest          job stub0001 on t-node · exit 1"
            return 1 ;;
        hang)
            sleep 600 &
            echo $! > "$T_LOG/gates-sleep.pid"
            wait
            return 2 ;;
    esac
    # ...and once the Windows build has looked at its signing hold.
    while ! grep -q '^build ' "$T_LOG/ran.log" 2>/dev/null \
        || { [ "${K2_SKIP_WINDOWS_NSIS:-0}" != 1 ] && ! grep -q '^windows-sign-hold ' "$T_LOG/ran.log" 2>/dev/null; }; do
        i=$((i + 1))
        if [ "$i" -gt 300 ]; then echo "gates-timeout" > "$T_LOG/gates-end.txt"; echo "  ✗ stub gates: Step 2 never ran while they did"; return 2; fi
        sleep 0.2
    done
    echo "notarize-before-gates=$(cat "$T_LOG/xcrun.log" 2>/dev/null | grep -c 'notarytool submit' || true)" > "$T_LOG/gates-end.txt"
    echo "  ✓ cargo-linux     job stub0002 on t-node · Finished"
    K2RG_LINUX_OK=1
    K2RG_LINUX_JOB=stub0002
    return 0
}
k2rg_cancel_open() { [ -z "$K2RG_STATE" ] || echo "gates-cancel" >> "$T_LOG/ran.log"; }
k2rg_summary() { echo "  Gates: stub summary"; }
k2rg_gates_only() { echo gates-only; }
# The macOS check here, in the background (0.47.6). T_MAC_CHECK_FAIL=1: it
# fails; T_MAC_CHECK_SLEEP: it takes that long (pid in mac-check-sleep.pid).
K2RG_MAC_BG_PID=""
K2RG_MAC_BG_DIR=""
K2RG_MAC_BG_RC=""
K2RG_MAC_BG_T0=""
K2RG_MAC_BG_T1=""
k2rg_mac_check_bg_on() { [ "${K2_RELEASE_MAC_CHECK_BG:-1}" != 0 ]; }
# Warm unless T_MAC_CHECK_COLD=1; joined at T_MAC_CHECK_JOIN (default 3.9).
k2rg_mac_check_cold() { [ "${T_MAC_CHECK_COLD:-0}" = 1 ]; }
k2rg_mac_check_dir() { printf '%s/target/release-mac-check' "$1"; }
K2RG_MAC_BG_JOIN=""
k2rg_mac_check_bg_start() {
    K2RG_MAC_BG_DIR="$K2RG_STATE/mac-check"
    mkdir -p "$K2RG_MAC_BG_DIR"
    echo "mac-check-bg-start" >> "$T_LOG/ran.log"
    (
        date +%s > "$K2RG_MAC_BG_DIR/t0"
        if [ -n "${T_MAC_CHECK_SLEEP:-}" ]; then
            sleep "$T_MAC_CHECK_SLEEP" &
            echo $! > "$T_LOG/mac-check-sleep.pid"
            wait
        fi
        echo "gate-here cargo-macos" >> "$T_LOG/ran.log"
        rc=0
        [ "${T_MAC_CHECK_FAIL:-0}" != 1 ] || rc=1
        date +%s > "$K2RG_MAC_BG_DIR/t1"
        echo "$rc" > "$K2RG_MAC_BG_DIR/rc"
    ) </dev/null &
    K2RG_MAC_BG_PID=$!
    K2RG_MAC_BG_JOIN="${T_MAC_CHECK_JOIN:-3.9}"
    echo "  → cargo-macos     here, in the background (stub; joined at Step $K2RG_MAC_BG_JOIN)"
}
k2rg_mac_check_bg_failed() { [ -n "$K2RG_MAC_BG_DIR" ] && [ -f "$K2RG_MAC_BG_DIR/rc" ] && [ "$(cat "$K2RG_MAC_BG_DIR/rc")" != 0 ]; }
k2rg_mac_check_bg_join() {
    [ -n "$K2RG_MAC_BG_DIR" ] || return 0
    [ -z "$K2RG_MAC_BG_RC" ] || return "$K2RG_MAC_BG_RC"
    [ -z "$K2RG_MAC_BG_PID" ] || wait "$K2RG_MAC_BG_PID" 2>/dev/null || true
    K2RG_MAC_BG_PID=""
    K2RG_MAC_BG_T0="$(cat "$K2RG_MAC_BG_DIR/t0")" K2RG_MAC_BG_T1="$(cat "$K2RG_MAC_BG_DIR/t1")"
    K2RG_MAC_BG_RC="$(cat "$K2RG_MAC_BG_DIR/rc" 2>/dev/null || echo 1)"
    if [ "$K2RG_MAC_BG_RC" = 0 ]; then echo "  ✓ cargo-macos     here, in the background (stub)"; else echo "  ✗ cargo-macos     here, in the background · exit $K2RG_MAC_BG_RC"; fi
    return "$K2RG_MAC_BG_RC"
}
k2rg_mac_check_bg_kill() {
    [ -n "$K2RG_MAC_BG_PID" ] || return 0
    k2_kill_tree "$K2RG_MAC_BG_PID"; wait "$K2RG_MAC_BG_PID" 2>/dev/null || true; K2RG_MAC_BG_PID=""
}
EOF
cat > scripts/lib/wait-progress.sh <<'EOF'
k2_wait_tick() { :; }
k2_wait_done() { :; }
EOF
# The brand mark gate (Step 5, Step 9a): logs what it was asked to check
# (the fixture's binaries are stand-ins without marks; the gate itself is
# tested by tests/packaging/brand-mark-gate.sh).
cat > scripts/lib/brand-mark-gate.sh <<'EOF'
K2BM_FROM="0.47.0"
k2bm_release_brand() {
    echo "brand-mark-gate release_brand $1" >> "$T_LOG/ran.log"
    case "${K2_BRAND_DIR:-}" in ""|brand/k2|brand/k2/) ;; *) basename "$K2_BRAND_DIR" ;; esac
}
k2bm_check_tree() { echo "brand-mark-gate tree $*" >> "$T_LOG/ran.log"; }
k2bm_check_app() { echo "brand-mark-gate app $*" >> "$T_LOG/ran.log"; }
k2bm_release_gate() { echo "brand-mark-gate release $*" >> "$T_LOG/ran.log"; }
EOF
cat > scripts/lib/linux-sums-step.sh <<'EOF'
k2_linux_sums_step() { echo "k2_linux_sums_step $*" >> "$T_LOG/forbidden.log"; }
EOF
cat > scripts/require-mail-oauth-build-env.sh <<'EOF'
require_mail_oauth_build_env() { :; }
assert_daemon_oauth_not_placeholder() { echo "oauth-check $1" >> "$T_LOG/ran.log"; }
EOF
cat > scripts/require-served-zones-build-env.sh <<'EOF'
require_served_zones_build_env() { echo "served-zones-check" >> "$T_LOG/ran.log"; }
served_zones_sha256() { printf '%064d' 0; }
EOF
cat > scripts/lib/sign-updater.sh <<'EOF'
k2u_backend() { printf '%s' "${K2_SIGNER:-k2sign}"; }
k2u_env_guard() { :; }
k2u_fail() { echo "[sign-updater] ERROR: $*" >&2; return 1; }
k2u_sign() { echo "k2u_sign $*" >> "$T_LOG/forbidden.log"; return 1; }
k2u_verify_u1() { echo "k2u_verify_u1 $*" >> "$T_LOG/forbidden.log"; return 1; }
k2u_verify_u2() { echo "k2u_verify_u2 $*" >> "$T_LOG/forbidden.log"; return 1; }
k2u_slot_key_id() { printf 'RWTESTU2KEYID'; }
k2u_b64() { base64 < "$1" | tr -d '\n'; }
k2u_k2sign() {
    echo "k2sign $1" >> "$T_LOG/k2sign.log"
    case "$1" in
        # The signer's policy as k2sign status reports it: Windows code
        # signing (ac.enabled) off, so Step 1.55 doesn't ask for ac-selfcheck.
        status) echo "{\"version\": \"$2\", \"session\": null, \"ac_enabled\": false}" ;;
        compute-pins) echo '{"controller": "c0ffee00c0ffee00c0ffee00", "nodes": [{"name": "t-l1"}, {"name": "t-v1"}], "brand_dirs": ["brand/k5"]}' ;;
        compute-rehearse) cat > "$T_LOG/rehearse.in"; echo '{"ok": true, "rehearsal": true}' ;;
        # The evidence check (read-only): records the call and the bytes'
        # sha256; T_CHECK_REFUSE=<asset> refuses that asset as the signer would.
        check)
            shift
            printf '%s sha=%s\n' "$*" "$(shasum -a 256 | cut -d' ' -f1)" >> "$T_LOG/check.log"
            if [ "$2" = "${T_CHECK_REFUSE:-}" ]; then
                printf '\033[1;31mk2sign: refused: the k2-ptyd inside %s is not signed by team TESTTEAM\033[0m\n' "$2" >&2
                return 3
            fi
            echo "{\"ok\": true, \"check\": true, \"asset\": \"$2\"}" ;;
        *) echo "k2sign $*" >> "$T_LOG/forbidden.log"; return 1 ;;
    esac
}
k2u_compute_pins() { k2u_k2sign compute-pins; }
k2u_compute_evidence() { echo "k2u_compute_evidence $*" >> "$T_LOG/forbidden.log"; return 1; }
EOF
cat > scripts/lib/sign-approve.sh <<'EOF'
k2sa_open_session() { echo "k2sa_open_session $*" >> "$T_LOG/forbidden.log"; return 1; }
k2sa_ensure_session_ttl() { echo "k2sa_ensure_session_ttl $*" >> "$T_LOG/forbidden.log"; return 1; }
# Reads a field of k2sign status's JSON (release.sh Step 1.55 asks it for
# ac_enabled), as the real scripts/lib/sign-approve.sh does.
k2sa_status_field() {
    python3 -I -c '
import json, sys
d = json.load(sys.stdin)
for p in sys.argv[1].split("."):
    d = d.get(p) if isinstance(d, dict) else None
if isinstance(d, bool):
    print("true" if d else "false")
elif isinstance(d, list):
    print(" ".join(sorted(d)))
elif d is None:
    print("")
else:
    print(d)' "$1"
}
EOF
cat > scripts/lib/build-binaries.sh <<'EOF'
K2_STANDALONE_PID=""
K2_STANDALONE_RC=""
# As scripts/macos-daemon-helper-app.sh's (the EXIT trap uses it).
k2_kill_tree() {
    local pid="$1" kid
    for kid in $(pgrep -P "$pid" 2>/dev/null); do k2_kill_tree "$kid"; done
    kill "$pid" 2>/dev/null || true
}
K2_MAC_BUILD_PIDS=""
k2_mac_build_kill() { :; }
# T_BUILD_SLEEP: take that long (while it does, K2_MAC_BUILD_STOP_CHECK is
# run as the real build runs it). T_BUILD_FAIL=1: fail.
k2_build_mac_binaries() {
    local app="$1" b i=0 n
    echo "build $app" >> "$T_LOG/ran.log"
    if [ -n "${T_BUILD_SLEEP:-}" ]; then
        n="$(awk -v s="$T_BUILD_SLEEP" 'BEGIN { print int(s * 5) }')"
        while [ "$i" -lt "$n" ]; do
            if [ -n "${K2_MAC_BUILD_STOP_CHECK:-}" ] && "$K2_MAC_BUILD_STOP_CHECK"; then
                echo "build-stopped" >> "$T_LOG/ran.log"
                "$K2_MAC_BUILD_STOP_CHECK" report || true
                echo "FATAL: the Mac build was stopped (above): a check that runs beside it failed" >&2
                return 1
            fi
            sleep 0.2
            i=$((i + 1))
        done
    fi
    [ "${T_BUILD_FAIL:-0}" != 1 ] || { echo "stub build failing on purpose" >&2; return 1; }
    bun run tauri build && cargo build --release -p k2-daemon || return 1
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers/K2 Daemon.app"
    # As main.rs: `k2 --version` prints "k2 <version>" and exits 0 (Step 3.5).
    printf '#!/bin/sh\necho "k2 %s"\nexit 0\n' "$VERSION" > "$app/Contents/MacOS/k2"
    # What tauri build writes for the brand (T_APP_ID: a build that came out
    # with another id).
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string></dict></plist>\n' \
        "${T_APP_ID:-$K2RN_BUNDLE_ID}" > "$app/Contents/Info.plist"
    for b in k2-menubar k2-power-helper k2-node frpc; do printf 'bin %s\n' "$b" > "$app/Contents/MacOS/$b"; done
    chmod +x "$app/Contents/MacOS/"*
}
k2_daemon_helper_sign() { codesign --force --options runtime --sign "$2" "$1/Contents/Helpers/K2 Daemon.app"; }
k2_screen_helper_sign() { :; }
for _f in k2_daemon_helper_verify k2_daemon_helper_verify_signed k2_screen_helper_verify k2_screen_helper_verify_signed \
    k2_daemon_helper_verify_shipped_ptyd k2_daemon_helper_verify_shipped_export k2_daemon_helper_verify_shipped_deckrender \
    k2_daemon_helper_verify_shipped_scenerender k2_screen_helper_verify_shipped k2_daemon_helper_verify_tarball_ptyd \
    k2_daemon_helper_verify_tarball_export k2_daemon_helper_verify_tarball_deckrender k2_daemon_helper_verify_tarball_scenerender \
    k2_screen_helper_verify_tarball k2_standalone_macos_daemon_poll k2_standalone_macos_daemon_wait k2_standalone_macos_daemon_kill \
    k2_mac_k5_cli_targets_check k2_k5_cli_sign k2_k5_cli_verify_signed k2_k5_cli_verify_shipped k2_k5_cli_verify_tarball \
    k2_bridge_strings_check k2_bundled_script_check k2_assert_mac_app_arch \
    k2_standalone_check_header_pad \
    k5_handover_sign k5_handover_verify k5_handover_verify_signed k5_handover_verify_absent; do
    eval "$_f() { :; }"
done
k2_daemon_helper_exe() { printf '%s/Contents/Helpers/%s/Contents/MacOS/k2-daemon' "$1" "${K2RN_DAEMON_APP:-K2 Daemon.app}"; }
# K5 Handover.app rides brand k5's bundle only (scripts/macos-handover-helper-app.sh).
k5_handover_wanted() { [ "$RELEASE_BRAND_ID" = k5 ]; }
k2_standalone_macos_daemon_start() { K2_STANDALONE_RC=0; echo "standalone-start" >> "$T_LOG/ran.log"; }
k2_standalone_macos_daemon_finish() { printf 'macos daemon %s\n' "$VERSION" > "$3"; }
k2_build_standalone_macos_daemon() { printf 'macos daemon %s\n' "$VERSION" > "$2"; }
EOF
cat > scripts/lib/compute-release.sh <<'EOF'
k2cr_x86_node() { printf t-l1; }
k2cr_verify_node() { printf t-v1; }
k2cr_arm_on() { return 1; }
k2cr_arm_node() { return 0; }
k2cr_arm_verify_node() { return 0; }
k2cr_check_arm_nodes() { return 0; }
k2cr_init() {
    K2CR_TREE="$(git rev-parse "$2^{tree}")" K2CR_STATE="$3" K2CR_FILES="$4"
    mkdir -p "$3" && printf 'L1\tjob-l1\nV1\tjob-v1\nL3\tjob-l3\n' > "$3/jobs.tsv"
    echo "compute-init $2" >> "$T_LOG/ran.log"
}
k2cr_submit_release_set() { echo "compute-submit" >> "$T_LOG/ran.log"; K2CR_ARM_SUBMIT_OK=""; }
k2cr_wait() { return 0; }
k2cr_collect() {
    K2CR_COLLECTED=1 K2CR_X86_OK=1
    mkdir -p "$K2CR_STATE/L1" && echo '{}' > "$K2CR_STATE/L1/receipt.json" && echo '{"ok": true}' > "$K2CR_STATE/V1.verdict.json"
}
k2cr_stage() {
    local d="$1" b f
    mkdir -p "$d" && : > "$K2CR_STATE/staged.txt"
    for b in k2-daemon k2-node k2-root-helper k2-app-engine; do
        f="$b-linux-x86_64"
        printf '%s %s\n' "$b" "$VERSION" > "$d/$f"
        (cd "$d" && shasum -a 256 "$f" > "$f.sha256")
        printf '%s\n%s\n' "$f" "$f.sha256" >> "$K2CR_STATE/staged.txt"
    done
    printf 'deb\n' > "$d/K2_${VERSION}_amd64.deb"
    (cd "$d" && shasum -a 256 "K2_${VERSION}_amd64.deb" > SHA256SUMS-linux-x86_64.txt)
    printf 'K2_%s_amd64.deb\nSHA256SUMS-linux-x86_64.txt\n' "$VERSION" >> "$K2CR_STATE/staged.txt"
}
k2cr_cancel_open() { :; }
k2cr_rolling_start() { echo "compute-rolling-start" >> "$T_LOG/ran.log"; }
k2cr_rolling_kill() { :; }
k2cr_cancel_arm() { :; }
k2cr_job_times() { :; }
k2cr_compare_github() { echo "k2cr_compare_github $*" >> "$T_LOG/forbidden.log"; }
EOF
cat > scripts/lib/ci-client-release.sh <<'EOF'
k2ccr_cancel_open() { :; }
k2ccr_runs() { :; }
EOF
cat > scripts/sign-daemon.sh <<'EOF'
#!/bin/bash
[ "${1:-}" = --preflight ] && { echo "sign-daemon --preflight" >> "$T_LOG/ran.log"; exit 0; }
echo "sign-daemon.sh $*" >> "$T_LOG/forbidden.log"; exit 1
EOF
for s in sign-root-helper sign-k2-node sign-app-engine; do
    cat > "scripts/$s.sh" <<EOF
#!/bin/bash
case "\${1:-}" in --preflight|--check) echo "$s \$1" >> "\$T_LOG/ran.log"; exit 0 ;; esac
echo "$s.sh \$*" >> "\$T_LOG/forbidden.log"; exit 1
EOF
done
cat > scripts/linux-build-gate.sh <<'EOF'
#!/bin/bash
echo "linux-gate" >> "$T_LOG/ran.log"
EOF
cat > scripts/fetch-dfn3.sh <<'EOF'
#!/bin/bash
echo "fetch-dfn3" >> "$T_LOG/ran.log"
EOF
cat > scripts/fetch-frpc.sh <<'EOF'
#!/bin/bash
echo "fetch-frpc ${FRPC_TARGET_TRIPLE:-default}" >> "$T_LOG/ran.log"
EOF
cat > scripts/build-cli.sh <<'EOF'
#!/bin/bash
cd "$(dirname "$0")/.." && cp cli/src/prelude.sh cli/k2
EOF
# T_VM_FAIL=1: the smoke fails. T_VM_SLEEP: it takes that long. Its traps
# are the real script's: a cleanup (stop and delete the VM) that ignores
# TERM, and TERM / INT exiting through it.
cat > scripts/vm-newuser-pair-smoke.sh <<'EOF'
#!/bin/bash
[ -f "$1" ] || { echo "no dmg $1" >&2; exit 1; }
cleanup() { local rc=$?; trap '' TERM INT; sleep "${T_VM_CLEANUP_SLEEP:-0}"; echo "vm-cleanup rc=$rc" >> "$T_LOG/ran.log"; }
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
echo "vm-smoke $2" >> "$T_LOG/ran.log"
cat "$K2_RELEASE_LOCK" > "$T_LOG/lock-during-run" 2>/dev/null || true
[ -z "${T_VM_SLEEP:-}" ] || sleep "$T_VM_SLEEP"
echo "vm-smoke-end" >> "$T_LOG/ran.log"
[ "${T_VM_FAIL:-0}" != 1 ] || { echo "boot-status: HTTP 000 (stub VM failing on purpose)"; exit 1; }
echo "  ✓ /boot-status 200 (stub VM)"
EOF
cat > scripts/publish-web-bundles.sh <<'EOF'
#!/bin/bash
case " $* " in *" --dry-run "*) echo "publish-web $*" >> "$T_LOG/ran.log"; exit 0 ;; esac
echo "publish-web-bundles.sh $*" >> "$T_LOG/forbidden.log"
EOF
cat > scripts/windows-nsis-build.sh <<'EOF'
#!/bin/bash
set -euo pipefail
V="$1" ref="${K2_WINDOWS_REF:-v$1}"
cd "$(dirname "$0")/.."
c="$(git rev-parse --verify --quiet "$ref^{commit}")" || { echo "windows: $ref is not a commit" >&2; exit 1; }
git show "$c:package.json" | grep -q "\"version\": \"$V\"" || { echo "windows: $ref is not version $V" >&2; exit 1; }
echo "windows $c" >> "$T_LOG/ran.log"
# What its signing broker would see: the gates' hold file and what it says.
echo "windows-sign-hold ${K2_WIN_SIGN_HOLD:-none} $(cat "${K2_WIN_SIGN_HOLD:-/nonexistent}" 2>/dev/null || echo gone)" >> "$T_LOG/ran.log"
# T_WIN_HANG=1: never ends (a sleep, pid in win-sleep.pid). T_WIN_FAIL=1: fails.
if [ "${T_WIN_HANG:-0}" = 1 ]; then sleep 600 & echo $! > "$T_LOG/win-sleep.pid"; wait; fi
[ "${T_WIN_FAIL:-0}" != 1 ] || { echo "windows: stub build failing on purpose" >&2; exit 1; }
mkdir -p dist-windows
echo exe > "dist-windows/K2_${V}_x64-setup.exe"
echo sums > dist-windows/SHA256SUMS-windows-x86_64.txt
EOF
cat > scripts/windows-patch-latest-json.sh <<'EOF'
#!/bin/bash
echo "windows-patch-latest-json.sh $*" >> "$T_LOG/forbidden.log"; exit 1
EOF
# K2's update feed (Step 0's brand and preflight, Step 10.65's local check):
# the real script, with what it reads (the brand files, through
# brand-values.mjs, which reads the update keys' list) and the installer and
# provisioning script it checks. Its publishing forms (publish, latest) only show as "would" in a
# rehearsal; tests/packaging/k2-feed.sh tests them with a gh stand-in.
mkdir -p brand crates/k2-release-keys/src
cp "$ROOT/scripts/k2-feed.sh" "$ROOT/scripts/brand-values.mjs" "$ROOT/scripts/install-daemon.sh" "$ROOT/scripts/provision-k2-server.sh" scripts/
cp -R "$ROOT/brand/k2" "$ROOT/brand/k5" brand/
# Brand k5's copy of the root helper's installer (Step 9 attaches it): the
# real maker and the script it is made from; the same for the
# install-mail-helper.sh wrapper (0.47.1), and the fetch block both share.
mkdir -p scripts/brand
cp "$ROOT/scripts/install-root-helper.sh" "$ROOT/scripts/install-mail-helper.sh" scripts/
cp "$ROOT/scripts/brand/root-helper-copy.sh" "$ROOT/scripts/brand/mail-helper-copy.sh" "$ROOT/scripts/brand/release-fallback.block" scripts/brand/
cp "$ROOT/crates/k2-release-keys/src/lib.rs" crates/k2-release-keys/src/
cat > scripts/ci/compute_release.py <<'EOF'
import os, sys
open(os.path.join(os.environ["T_LOG"], "ran.log"), "a").write("evidence-bundle %s\n" % " ".join(sys.argv[1:]))
print("{}")
EOF
cat > scripts/lib/check-daemon-asset.py <<'EOF'
import os, sys
open(os.path.join(os.environ["T_LOG"], "ran.log"), "a").write("check-daemon-asset %s\n" % " ".join(sys.argv[1:]))
EOF
chmod +x scripts/*.sh
"$REAL_GIT" init -q -b main .
"$REAL_GIT" add -A
"$REAL_GIT" commit -q -m fixture
# An origin to read main's line from (release lines, Step 0): this same
# commit, so the fixture's version is on the newest line. Pushes stay stubbed.
"$REAL_GIT" clone -q --bare . "$(dirname "$src")/origin.git"
"$REAL_GIT" remote add origin "$(dirname "$src")/origin.git"
# Gitignored inputs the scratch tree gets from here, and the work in
# progress a rehearsal carries over (uncommitted + untracked).
printf 'T_FROM_DOTENV=1\n' > .env
mkdir -p src-tauri/binaries && printf 'frpc\n' > src-tauri/binaries/frpc-aarch64-apple-darwin
printf '\nA line still being written.\n' >> WHATS_NEW.md
mkdir -p notes && printf 'untracked\n' > notes/untracked.txt
}
