#!/usr/bin/env bash
# K2_RELEASE_RESUME=5|6|7 build-record verification + `release.sh --check-bundle`.
#
# Run with: bash tests/packaging/release-resume-and-check-bundle.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d -t k2-resume-567-test)"
trap 'rm -rf "$tmp"' EXIT

echo "== Static wiring in scripts/release.sh =="
python3 -I - "$REL" <<'PY' && pass "release.sh wiring: --check-bundle before lock/approval, K2_RELEASE_RESUME=5|6|7, build record at Steps 4/5/6" || fail "static wiring"
import sys
s = open(sys.argv[1]).read()
cb = s.index('if [ "${1:-}" = "--check-bundle" ]; then')
for later in ('VERSION="${1:-}"', "k2_release_lock_acquire", 'source "$PROJECT_DIR/.env"', "k2sa_open_session"):
    assert cb < s.index(later), later
assert '5)   RESUME_STEP=5 ;;' in s
assert '6)   RESUME_STEP=6 ;;' in s
assert '7)   RESUME_STEP=7 ;;' in s
w4 = s.index('k2_resume_write_record "$K2_BUILD_RECORD"')
r5 = s.index('k2_resume_record_artifact "$K2_BUILD_RECORD" tarball_sha256')
r6 = s.index('k2_resume_record_artifact "$K2_BUILD_RECORD" dmg_sha256')
assert w4 < r5 < r6, (w4, r5, r6)
PY

echo "== Build record & K2_RELEASE_RESUME=5|6|7 verification =="
repo="$tmp/repo"
mkdir -p "$repo/crates/k2-daemon/src" "$repo/scripts/brand" "$repo/scripts/lib" \
    "$repo/target/release/bundle/macos/K5.app/Contents/MacOS" \
    "$repo/target/release/bundle/dmg"
printf 'fn main() {}\n' > "$repo/crates/k2-daemon/src/main.rs"
printf '# check v1\n' > "$repo/scripts/brand/check-brand-mark.py"
printf '{"version":"0.47.4"}\n' > "$repo/package.json"
git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
git -C "$repo" add -A
git -C "$repo" commit -qm "base"
BASE="$(git -C "$repo" rev-parse HEAD)"

# Synthetic built+notarized app files + Step 5/6 artifacts.
printf 'app-bin-bytes\n' > "$repo/target/release/bundle/macos/K5.app/Contents/MacOS/k2"
printf 'daemon-bytes\n' > "$repo/target/release/bundle/macos/K5.app/Contents/MacOS/k2-node"
printf 'tarball-bytes\n' > "$repo/target/release/bundle/macos/K5.app.tar.gz"
printf 'sig1\n' > "$repo/target/release/bundle/macos/K5.app.tar.gz.sig"
printf 'sig2\n' > "$repo/target/release/bundle/macos/K5.app.tar.gz.sig2"
printf 'dmg-bytes\n' > "$repo/target/release/bundle/dmg/K5_0.47.4_aarch64.dmg"

REC="$repo/target/release/bundle/.k2-app-build-record.json"
# shellcheck source=scripts/lib/release-resume.sh
source "$ROOT/scripts/lib/release-resume.sh"

k2_resume_write_record "$REC" "$repo" "0.47.4" "k5" "target/release/bundle/macos/K5.app" "$BASE" \
    && [ -s "$REC" ] && pass "Step 4 writes build record JSON" || fail "write record"

verify() {
    k2_resume_verify "$REC" "$repo" "$1" "$2" "$3" \
        "target/release/bundle/macos/K5.app" \
        "target/release/bundle/macos/K5.app.tar.gz" \
        "target/release/bundle/dmg/K5_0.47.4_aarch64.dmg"
}

if out="$(verify 5 0.47.4 k5 2>&1)" && grep -q "Build record verified" <<<"$out"; then
    pass "K2_RELEASE_RESUME=5 passes on matching base & unchanged app"
else
    fail "resume 5 clean" "$out"
fi

# Script-only fix commit (e.g., fixing a Step 5 check-brand-mark.py false positive): MUST STILL PASS!
printf '# check v2 (false positive fixed)\n' > "$repo/scripts/brand/check-brand-mark.py"
git -C "$repo" add scripts/brand/check-brand-mark.py
git -C "$repo" commit -qm "fix: brand mark check script"
if out="$(verify 5 0.47.4 k5 2>&1)" && grep -q "Build record verified" <<<"$out"; then
    pass "K2_RELEASE_RESUME=5 passes after script-only fix commit (reuses built app!)"
else
    fail "resume 5 script fix" "$out"
fi

# Built-input commit (Rust source edit): MUST REFUSE!
printf 'fn main() { println!("changed"); }\n' > "$repo/crates/k2-daemon/src/main.rs"
git -C "$repo" add crates/k2-daemon/src/main.rs
git -C "$repo" commit -qm "feat: rust change"
if out="$(verify 5 0.47.4 k5 2>&1)"; then
    fail "resume 5 should refuse after Rust source change" "$out"
elif grep -q "built inputs changed since the recorded build" <<<"$out"; then
    pass "K2_RELEASE_RESUME=5 refuses loudly when a built input (Rust source) changed"
else
    fail "resume 5 rust change message" "$out"
fi
git -C "$repo" reset -q --hard HEAD^

# Tampered file inside K5.app: MUST REFUSE!
printf 'tampered\n' > "$repo/target/release/bundle/macos/K5.app/Contents/MacOS/k2-node"
if out="$(verify 5 0.47.4 k5 2>&1)"; then
    fail "resume 5 should refuse tampered app file" "$out"
elif grep -q "does not match the build record" <<<"$out"; then
    pass "K2_RELEASE_RESUME=5 refuses loudly when any file in the .app changed"
else
    fail "resume 5 tamper message" "$out"
fi
printf 'daemon-bytes\n' > "$repo/target/release/bundle/macos/K5.app/Contents/MacOS/k2-node"

# Wrong version / wrong brand: MUST REFUSE!
if verify 5 0.47.5 k5 >/dev/null 2>&1; then fail "wrong version accepted"; else pass "wrong version refused"; fi
if verify 5 0.47.4 k2 >/dev/null 2>&1; then fail "wrong brand accepted"; else pass "wrong brand refused"; fi

# Step 6 resume requires recorded tarball + .sig + .sig2.
if verify 6 0.47.4 k5 >/dev/null 2>&1; then fail "resume 6 before Step 5 recorded accepted"; else pass "K2_RELEASE_RESUME=6 refused before Step 5 tarball is recorded"; fi
k2_resume_record_artifact "$REC" tarball_sha256 "$repo/target/release/bundle/macos/K5.app.tar.gz"
k2_resume_record_artifact "$REC" tarball_sig_sha256 "$repo/target/release/bundle/macos/K5.app.tar.gz.sig"
k2_resume_record_artifact "$REC" tarball_sig2_sha256 "$repo/target/release/bundle/macos/K5.app.tar.gz.sig2"
if verify 6 0.47.4 k5 >/dev/null 2>&1; then pass "K2_RELEASE_RESUME=6 passes after Step 5 artifacts are recorded"; else fail "resume 6 valid"; fi
printf 'bad-sig2\n' > "$repo/target/release/bundle/macos/K5.app.tar.gz.sig2"
if verify 6 0.47.4 k5 >/dev/null 2>&1; then fail "resume 6 tampered sig2 accepted"; else pass "K2_RELEASE_RESUME=6 refuses tampered .sig2"; fi
printf 'sig2\n' > "$repo/target/release/bundle/macos/K5.app.tar.gz.sig2"

# Step 7 resume requires recorded DMG.
if verify 7 0.47.4 k5 >/dev/null 2>&1; then fail "resume 7 before Step 6 DMG recorded accepted"; else pass "K2_RELEASE_RESUME=7 refused before Step 6 DMG is recorded"; fi
k2_resume_record_artifact "$REC" dmg_sha256 "$repo/target/release/bundle/dmg/K5_0.47.4_aarch64.dmg"
if verify 7 0.47.4 k5 >/dev/null 2>&1; then pass "K2_RELEASE_RESUME=7 passes after Step 6 DMG is recorded"; else fail "resume 7 valid"; fi
printf 'bad-dmg\n' > "$repo/target/release/bundle/dmg/K5_0.47.4_aarch64.dmg"
if verify 7 0.47.4 k5 >/dev/null 2>&1; then fail "resume 7 tampered DMG accepted"; else pass "K2_RELEASE_RESUME=7 refuses tampered DMG"; fi

echo "== release.sh --check-bundle =="
# Build a minimal fixture copy with real brand/k5, brand-values.mjs, check-brand-mark.py, release-names.sh.
cb="$tmp/cb"
mkdir -p "$cb/scripts/lib" "$cb/scripts/brand" "$cb/brand" \
    "$cb/crates/k2-release-keys/src" \
    "$cb/target/release/bundle/macos/K5.app/Contents/MacOS"
cp "$ROOT/scripts/release.sh" "$ROOT/scripts/brand-values.mjs" "$ROOT/scripts/release-exceptions.py" "$ROOT/scripts/release-exceptions.tsv" "$cb/scripts/"
cp "$ROOT/scripts/lib/release-resume.sh" "$ROOT/scripts/lib/release-names.sh" "$ROOT/scripts/lib/brand-mark-gate.sh" "$cb/scripts/lib/"
cp "$ROOT/scripts/brand/check-brand-mark.py" "$cb/scripts/brand/"
cp -R "$ROOT/brand/k2" "$ROOT/brand/k5" "$cb/brand/"
cp "$ROOT/crates/k2-release-keys/src/lib.rs" "$cb/crates/k2-release-keys/src/"
printf '{"version":"0.47.4"}\n' > "$cb/package.json"
printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleExecutable</key><string>k2</string></dict></plist>\n' \
    > "$cb/target/release/bundle/macos/K5.app/Contents/Info.plist"

# Craft a minimal Mach-O 64-bit executable carrying a full 32-byte NUL-padded
# K5_BRAND_MARK=<id> block (crates/k2-brand/src/mark.rs MARK_LEN = 32).
# Optional 3rd arg "with-nonmark" appends a stray prefix+NUL+text string that
# b1b8217368 must ignore (not a full 32-byte NUL-padded block).
make_marked_bin() {
    python3 -I - "$1" "$2" "${3:-}" <<'PY'
import struct, sys
p, mark, mode = sys.argv[1], sys.argv[2].encode(), sys.argv[3]
assert len(mark) < 32, f"mark too long for 32-byte block: {mark!r}"
hdr = b"\xcf\xfa\xed\xfe" + struct.pack("<III", 0x0100000C, 0, 2) + b"\x00"*16
extra = b"err: K5_BRAND_MARK=k2\x00not-all-nuls-padding" if mode == "with-nonmark" else b""
open(p, "wb").write(hdr + b"\x00" + mark.ljust(32, b"\x00") + extra)
PY
    chmod 0755 "$1"
}
make_marked_bin "$cb/target/release/bundle/macos/K5.app/Contents/MacOS/k2" \
    "K5_BRAND_MARK=k5" "with-nonmark"
if out="$(K2_BRAND_DIR=brand/k5 bash "$cb/scripts/release.sh" --check-bundle 0.47.4 2>&1)" \
    && grep -q "brand-mark gate passed for last built bundle (brand k5, v0.47.4)" <<<"$out"; then
    pass "release.sh --check-bundle passes on a valid brand-k5 bundle (32-byte mark, ignores non-mark text)"
else
    fail "--check-bundle valid" "$out"
fi

make_marked_bin "$cb/target/release/bundle/macos/K5.app/Contents/MacOS/k2-node" "K5_BRAND_MARK=k2"
if out="$(K2_BRAND_DIR=brand/k5 bash "$cb/scripts/release.sh" --check-bundle 0.47.4 2>&1)"; then
    fail "--check-bundle should refuse wrong-brand binary" "$out"
elif grep -q "NOT SIGNED, NOT UPLOADED" <<<"$out"; then
    pass "release.sh --check-bundle refuses a wrong-brand binary before a real run"
else
    fail "--check-bundle wrong-brand message" "$out"
fi

echo "== K2_RELEASE_RESUME=5|6|7 runs Steps 5-7.2 under set -u (release.sh as written, stubbed) =="
# release.sh from the end of Step 1.55 to Step 7.5, as written: the fresh-run
# path (Steps 0.5-4) is skipped by a resume, and what Steps 5-7.2 read
# must still be set. Nothing real runs: xcrun and codesign are stand-ins,
# the build and signing steps are functions that log.
python3 -I - "$REL" "$tmp/resume-steps.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
start = 'echo "  K2_SIGNER=keychain (rollback): no approval session; the stopgap signs as this user."\n    K2_SIGN_APPROVAL_DONE=1\nfi\n'
i = s.index(start) + len(start)
j = s.index("# ── Step 7.5: Clean-VM new-user pairing smoke", i)
open(sys.argv[2], "w").write(s[i:j])
# The one bump a resume brings back (B3), as written; its bump itself is a
# stand-in below (the real one edits nine files).
import re
m = re.search(r"^K2_RELEASE_RESUME_BUMPED=0\nk2_release_resume_bump_once\(\) \{\n.*?^\}\n", s, re.S | re.M)
open(sys.argv[2] + ".bump", "w").write(m.group(0) if m else "echo 'release.sh has no k2_release_resume_bump_once' >&2; exit 3\n")
PY
rs="$tmp/resume-run"
mkdir -p "$rs/bin" "$rs/proj/target/release/bundle/dmg"
for t in xcrun codesign cargo; do
    printf '#!/bin/bash\necho "%s $*" >> "$T_EVENTS"\n' "$t" > "$rs/bin/$t"
    chmod +x "$rs/bin/$t"
done
mkdir -p "$rs/proj/scripts" "$rs/proj/whatsnew.d/0.47.4"
printf '#!/bin/bash\necho "whatsnew $*" >> "$T_EVENTS"\n' > "$rs/proj/scripts/whatsnew.sh"
git -C "$rs/proj" init -q -b main
git -C "$rs/proj" -c user.name=t -c user.email=t@example.invalid commit -q --allow-empty -m "the queue tip"
resume_steps() { # <resume step: 5|6|7|7.5|8> [package.json version, default the old 0.47.3]
    local rc=0 skip=0 step="$1"
    case "$1" in 7.5|8) skip=1 step=0 ;; esac
    : > "$rs/events"
    printf '{"version": "%s"}\n' "${2:-0.47.3}" > "$rs/proj/package.json"
    (cd "$rs/proj" && env PATH="$rs/bin:$PATH" T_EVENTS="$rs/events" PROJECT_DIR="$rs/proj" RESUME_STEP="$step" K2_RELEASE_RESUME="$1" SKIP_BUILD="$skip" \
        bash -c 'set -euo pipefail
            VERSION=0.47.4 TAG=v0.47.4 K2RN_APP=K5.app K2RN_DMG=K5_0.47.4_aarch64.dmg K2RN_MAC_X64=1 K2RN_DMG_X64=K5_0.47.4_x64.dmg
            K2RN_APP_TARBALL=K5.app.tar.gz K2_BUILD_RECORD=/dev/null SIGNING_IDENTITY="Developer ID Application: Test" KEYCHAIN_PROFILE=test-profile
            K2_STANDALONE_PID="" K2_STANDALONE_RC=""
            ev() { echo "$*" >> "$T_EVENTS"; }
            notary_auth_args() { printf "%s\n" --keychain-profile "$KEYCHAIN_PROFILE"; }
            k2dry_on() { return 1; }; k2dry_step() { :; }; _rt_step() { :; }; _rt_skip() { :; }; _rt_start() { :; }; _rt_end() { :; }
            k2_shadow_start() { ev shadow-start; }; k2_windows_bg_start() { ev windows-start; }; k2_intel_compute_start() { ev intel-compute-start; }
            k2_release_apply_version_bump() { ev bump; printf "{\"version\": \"%s\"}\n" "$VERSION" > package.json; K2_RELEASE_TOUCHED_BUMP=1; }
            source "$0.bump"
            staple_with_retry() { ev "staple $1"; }
            k2_notary_submit_nowait() { ev "notary-submit-nowait $1"; echo "notary-arm-dmg-id"; }
            k2_notary_wait_accepted() { ev "notary-wait $1 $2"; }
            k2_web_prebuild_wait() { ev "web-prebuild-wait"; }
            k2_resume_record_artifact() { :; }
            k2_release_pin_sha256() { ev "pin $1 $2"; }
            k2_standalone_macos_daemon_poll() { ev "standalone-poll $*"; }
            k2_standalone_macos_daemon_wait() { ev "standalone-wait $*"; }
            k2_intel_collect_bg_start() { ev "intel-collect-bg-start $*"; }; k2_intel_collect_bg_go() { ev intel-collect-bg-go; }; k2_intel_collect_bg_mark() { ev "intel-collect-bg-mark $1"; }
            k2_intel_app_step() { ev "intel-step $*"; }
            source "$0"
            ev done' "$tmp/resume-steps.sh") > "$rs/out" 2>&1 || rc=$?
    echo "$rc"
}
rc="$(resume_steps 7)"
if [ "$rc" = 0 ] && grep -qx "notary-submit-nowait target/release/bundle/dmg/K5_0.47.4_aarch64.dmg" "$rs/events" \
    && grep -qx "notary-wait notary-arm-dmg-id ARM DMG" "$rs/events" \
    && grep -qx "staple target/release/bundle/dmg/K5_0.47.4_aarch64.dmg" "$rs/events" \
    && grep -qx "pin arm_dmg $rs/proj/target/release/bundle/dmg/K5_0.47.4_aarch64.dmg" "$rs/events" \
    && grep -qx "intel-step Developer ID Application: Test $rs/proj/src-tauri/entitlements.plist $rs/proj/src-tauri/entitlements-daemon.plist $rs/proj/target/release/daemon-dist --keychain-profile test-profile" "$rs/events" \
    && grep -qx "intel-collect-bg-start Developer ID Application: Test $rs/proj/src-tauri/entitlements.plist $rs/proj/src-tauri/entitlements-daemon.plist --keychain-profile test-profile" "$rs/events" \
    && [ "$(grep -n "^intel-compute-start$" "$rs/events" | cut -d: -f1)" -lt "$(grep -n "^intel-collect-bg-start " "$rs/events" | cut -d: -f1)" ] \
    && [ "$(grep -n "^intel-collect-bg-start " "$rs/events" | cut -d: -f1)" -lt "$(grep -n "^intel-collect-bg-go$" "$rs/events" | cut -d: -f1)" ] \
    && ! grep -q "^standalone-poll" "$rs/events" && grep -qx done "$rs/events"; then
    pass "K2_RELEASE_RESUME=7: Step 7 submits ARM DMG no-wait, Step 7.2 gets both entitlements, then collects + staples + pins ARM DMG (no unbound name under set -u)"
else
    fail "resume 7 under set -u" "rc=$rc $(tail -5 "$rs/out") events: $(tr '\n' '|' < "$rs/events")"
fi
if [ "$(grep -v "^codesign" "$rs/events" | head -n 6 | tr '\n' '|')" = "bump|cargo update --workspace --offline|whatsnew build 0.47.4|shadow-start|windows-start|intel-compute-start|" ]; then
    pass "a resumed run brings back the bump, Cargo.lock and WHATS_NEW.md, then sends Linux, Windows (reuse checked inside) and the opted-in Intel leg"
else
    fail "resume submits" "$(tr '\n' '|' < "$rs/events")"
fi
for r in 7.5 8; do
    rc="$(resume_steps "$r")"
    if [ "$rc" = 0 ] && [ "$(tr '\n' '|' < "$rs/events")" = "bump|cargo update --workspace --offline|whatsnew build 0.47.4|done|" ]; then
        pass "K2_RELEASE_RESUME=$r: the bump, cargo update and whatsnew.sh build, once, before Step 7.5 (nothing at the old version)"
    else
        fail "resume $r bump" "rc=$rc $(tail -3 "$rs/out") events: $(tr '\n' '|' < "$rs/events")"
    fi
done
rc="$(resume_steps 7.5 0.47.4)"
if [ "$rc" = 0 ] && [ "$(tr '\n' '|' < "$rs/events")" = "cargo update --workspace --offline|whatsnew build 0.47.4|done|" ]; then
    pass "K2_RELEASE_RESUME=7.5 with package.json already bumped: still Cargo.lock and WHATS_NEW.md (the old Step 8.9 skipped whatsnew then)"
else
    fail "resume 7.5 bumped" "rc=$rc events: $(tr '\n' '|' < "$rs/events")"
fi
printf '#!/bin/bash\necho "cargo $*" >> "$T_EVENTS"\necho "error: no matching package" >&2\nexit 101\n' > "$rs/bin/cargo"
rc="$(resume_steps 7.5)"
if [ "$rc" != 0 ] && grep -q "cargo update --workspace --offline failed on the resumed run" "$rs/out" && ! grep -qx done "$rs/events"; then
    pass "a failed cargo update on a resume is fatal (no build at the version with a stale Cargo.lock)"
else
    fail "resume cargo fail" "rc=$rc $(tail -3 "$rs/out")"
fi
printf '#!/bin/bash\necho "cargo $*" >> "$T_EVENTS"\n' > "$rs/bin/cargo"
git -C "$rs/proj" -c user.name=t -c user.email=t@example.invalid commit -q --allow-empty -m "chore(release): v0.47.4"
rc="$(resume_steps 8)"
if [ "$rc" = 0 ] && [ "$(tr '\n' '|' < "$rs/events")" = "done|" ]; then
    pass "a resume on the release commit itself (after Step 8.9): nothing re-applied"
else
    fail "resume on release commit" "rc=$rc events: $(tr '\n' '|' < "$rs/events")"
fi
python3 -I - "$REL" <<'PY' && pass "release.sh: one bump for every resume, before Steps 7.5-9a; Step 8.9 no longer has its own (which skipped whatsnew)" || fail "resume bump wiring"
import sys
s = open(sys.argv[1]).read()
call = s.index("    k2_release_resume_bump_once || exit 1\nfi # SKIP_BUILD")
assert call < s.index("# ── Step 7.5: Clean-VM") < s.index("# ── Step 8.6: Publish hosted-web SPA") < s.index('git commit -m "chore(release): ${TAG}"')
assert "Resumed run after pre-8.9 cleanup" not in s
assert s.count("k2_release_resume_bump_once || exit 1") == 4, s.count("k2_release_resume_bump_once || exit 1")
PY

echo ""
echo "release-resume-and-check-bundle: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
