#!/usr/bin/env bash
# R3/S1 check-to-sign SHA-256 pinning tests (all 7 artifact kinds, tamper,
# missing pin, wrong version, and K2_RELEASE_RESUME persistence + no double-sign).
#
# Run with: bash tests/packaging/release-r3-sign-pin.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
MAC="$ROOT/scripts/lib/release-mac.sh"
PIN_LIB="$ROOT/scripts/lib/release-pin-hashes.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
work="$(mktemp -d -t k2-r3-sign-pin-test.XXXXXX)"
trap 'rm -rf "$work"' EXIT

echo "== 1. Static wiring in scripts/release.sh and scripts/lib/release-mac.sh =="
python3 -I - "$REL" "$MAC" <<'PY' && pass "all 7 kinds pinned at check/staple sites, verified before first k2u_sign, reset only on fresh/resume=5" || fail "static wiring"
import sys
rel = open(sys.argv[1]).read()
mac = open(sys.argv[2]).read()

# All 7 pin sites exist at their check/staple points.
for kind in ("arm_tarball", "arm_dmg", "x64_dmg", "arm_daemon", "web_manifest"):
    assert f"k2_release_pin_sha256 {kind} " in rel, f"missing pin in release.sh: {kind}"
for kind in ("x64_tarball", "x64_daemon"):
    assert f"k2_release_pin_sha256 {kind} " in mac, f"missing pin in release-mac.sh: {kind}"

# ARM DMG pinned after staple in BOTH branches (K2 direct staple and K5 deferred staple).
assert rel.count("k2_release_pin_sha256 arm_dmg ") == 2, rel.count("k2_release_pin_sha256 arm_dmg ")

# Verification runs in Step 8 strictly BEFORE the very first k2u_sign call.
step8 = rel.index('echo "Step 8: Signing verified release artifacts')
verify = rel.index('k2_release_verify_pinned_before_sign "${K2_SIGN_PIN_TARGETS[@]}" || exit 1')
first_sign = rel.index("\nk2u_sign ")
assert step8 < verify < first_sign, (step8, verify, first_sign)

# Every one of the 7 kinds is registered in K2_SIGN_PIN_TARGETS before verify.
block = rel[step8:verify]
for kind in ("arm_tarball", "x64_tarball", "arm_daemon", "x64_daemon", "arm_dmg", "x64_dmg", "web_manifest"):
    assert kind in block, f"{kind} missing from Step 8 K2_SIGN_PIN_TARGETS"

# Fresh/resume=5 reset only; resumes 6/7/7.5/8 preserve earlier pins.
assert 'if [ -z "${K2_RELEASE_RESUME:-}" ] || [ "${RESUME_STEP:-0}" = 5 ]; then\n    k2_release_pin_reset "$K2_SIGN_PINS_FILE" "$VERSION" || exit 1' in rel

# Step 8 checks k2_release_sig_valid before every signing slot.
step89 = rel.index("# ── Step 8.9: Commit + push")
s8 = rel[verify:step89]
assert s8.count("k2_release_sig_valid ") >= 11, s8.count("k2_release_sig_valid ")
PY

# Extract the real Step 8 signing block verbatim from scripts/release.sh
# (from Step 8 echo through right before Step 8.9) so every behavioral test
# exercises the actual Step 8 code path!
python3 -I - "$REL" "$work/step8-block.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
start = s.index('echo "Step 8: Signing verified release artifacts')
end = s.index('# ── Step 8.9: Commit + push')
open(sys.argv[2], "w").write(s[start:end])
PY

# Helper: build a fixture workspace with all 7 artifact kinds and pin all 7.
setup_fixture() {
    local d="$1" ver="${2:-0.47.6}"
    rm -rf "$d"
    mkdir -p "$d/target/release/bundle/macos" \
        "$d/target/release/bundle/dmg" \
        "$d/target/x86_64-apple-darwin/release/bundle/macos" \
        "$d/target/x86_64-apple-darwin/release/bundle/dmg" \
        "$d/target/release/daemon-dist" \
        "$d/out/web-bundles/k5/tree" \
        "$d/scripts/brand" \
        "$d/scripts/lib"

    cp "$ROOT/scripts/daemon-manifest.sh" "$d/scripts/"
    cp "$ROOT/scripts/lib/linux-names.sh" "$d/scripts/lib/"
    printf '#!/usr/bin/env bash\ncp /dev/null "$1" || true\nprintf "helper\\n" > "$1"\n' > "$d/scripts/brand/root-helper-copy.sh"
    printf '#!/usr/bin/env bash\ncp /dev/null "$1" || true\nprintf "mail\\n" > "$1"\n' > "$d/scripts/brand/mail-helper-copy.sh"
    chmod +x "$d/scripts/brand/root-helper-copy.sh" "$d/scripts/brand/mail-helper-copy.sh"
    printf '## %s - Test release\n\n- Pin test notes.\n' "$ver" > "$d/WHATS_NEW.md"

    # All 7 checked artifacts.
    printf 'arm-tarball-verified-payload-%s\n' "$ver" > "$d/target/release/bundle/macos/K5.app.tar.gz"
    printf 'x64-tarball-verified-payload-%s\n' "$ver" > "$d/target/x86_64-apple-darwin/release/bundle/macos/K5_x64.app.tar.gz"
    printf 'arm-daemon-verified-payload-%s\n' "$ver" > "$d/target/release/daemon-dist/k2-daemon-macos-aarch64"
    printf 'x64-daemon-verified-payload-%s\n' "$ver" > "$d/target/release/daemon-dist/k2-daemon-macos-x86_64"
    printf 'arm-dmg-stapled-payload-%s\n' "$ver" > "$d/target/release/bundle/dmg/K5_${ver}_aarch64.dmg"
    printf 'x64-dmg-stapled-payload-%s\n' "$ver" > "$d/target/x86_64-apple-darwin/release/bundle/dmg/K5_${ver}_x64.dmg"
    printf '{"brand":"k5","release":"%s","serial":470600,"files":{}}\n' "$ver" > "$d/out/web-bundles/k5/manifest.json"
    printf 'node-arm\n' > "$d/target/release/daemon-dist/k2-node-macos-aarch64"
    printf 'node-arm-sha\n' > "$d/target/release/daemon-dist/k2-node-macos-aarch64.sha256"
    printf 'node-x64\n' > "$d/target/release/daemon-dist/k2-node-macos-x86_64"
    printf 'node-x64-sha\n' > "$d/target/release/daemon-dist/k2-node-macos-x86_64.sha256"

    # Write a minimal build record so mirroring is exercised too.
    printf '{"v":1,"version":"%s","brand":"k5"}\n' "$ver" > "$d/target/release/bundle/.k2-app-build-record.json"

    # Pin all 7 at check time in a subshell (simulating Steps 5, 7, 7.2, 8.5, 8.65).
    (
        set -euo pipefail
        export VERSION="$ver"
        export K2_BUILD_RECORD="$d/target/release/bundle/.k2-app-build-record.json"
        export K2_SIGN_PINS_FILE="$d/target/release/bundle/.k2-release-sign-pins.tsv"
        # shellcheck source=scripts/lib/release-resume.sh
        source "$ROOT/scripts/lib/release-resume.sh"
        # shellcheck source=scripts/lib/release-pin-hashes.sh
        source "$PIN_LIB"
        k2_release_pin_reset "$K2_SIGN_PINS_FILE" "$ver"
        k2_release_pin_sha256 arm_tarball  "$d/target/release/bundle/macos/K5.app.tar.gz"
        k2_release_pin_sha256 x64_tarball  "$d/target/x86_64-apple-darwin/release/bundle/macos/K5_x64.app.tar.gz"
        k2_release_pin_sha256 arm_daemon   "$d/target/release/daemon-dist/k2-daemon-macos-aarch64"
        k2_release_pin_sha256 x64_daemon   "$d/target/release/daemon-dist/k2-daemon-macos-x86_64"
        k2_release_pin_sha256 arm_dmg      "$d/target/release/bundle/dmg/K5_${ver}_aarch64.dmg"
        k2_release_pin_sha256 x64_dmg      "$d/target/x86_64-apple-darwin/release/bundle/dmg/K5_${ver}_x64.dmg"
        k2_release_pin_sha256 web_manifest "$d/out/web-bundles/k5/manifest.json"
    )
}

# Helper: run the extracted real Step 8 block in a clean subshell (no leaked vars).
run_step8() {
    local d="$1" sign_log="$2" out_log="$3" ver="${4:-0.47.6}"
    : > "$sign_log"
    local rc=0
    (
        cd "$d"
        env -i PATH="$PATH" HOME="$HOME" \
            PROJECT_DIR="$d" \
            VERSION="$ver" \
            TAG="v${ver}" \
            SIGN_LOG="$sign_log" \
            PIN_LIB="$PIN_LIB" \
            STEP8_BLOCK="$work/step8-block.sh" \
            RESUME_LIB="$ROOT/scripts/lib/release-resume.sh" \
            bash -c 'set -euo pipefail
                # shellcheck disable=SC1090
                source "$RESUME_LIB"
                # shellcheck disable=SC1090
                source "$PIN_LIB"

                K2_BUILD_RECORD="$PROJECT_DIR/target/release/bundle/.k2-app-build-record.json"
                K2_SIGN_PINS_FILE="$PROJECT_DIR/target/release/bundle/.k2-release-sign-pins.tsv"
                DIST_DIR="$PROJECT_DIR/target/release/daemon-dist"
                K2WM_OUT="$PROJECT_DIR/out/web-bundles/k5"

                K2RN_PRODUCT="K5"
                K2RN_APP="K5.app"
                K2RN_APP_TARBALL="K5.app.tar.gz"
                K2RN_APP_TARBALL_X64="K5_x64.app.tar.gz"
                K2RN_APP_MANIFEST="latest-test-pin.json"
                K2RN_DMG="K5_${VERSION}_aarch64.dmg"
                K2RN_DMG_X64="K5_${VERSION}_x64.dmg"
                K2RN_MAC_X64=1
                K2RN_LINUX_DEFERRED=1
                K2_WEB_MANIFEST_K5=1
                K5_DMG_ASSET="$K2RN_DMG"
                RELEASE_BRAND_ID="k5"
                RELEASE_REPO="Alakazam-211/K2"
                K2_LINUX_BUILDS="github"
                MAC_ASSET="k2-daemon-macos-aarch64"
                MAC_X64_ASSET="k2-daemon-macos-x86_64"
                NODE_MAC_ASSET="k2-node-macos-aarch64"
                NODE_MAC_X64_ASSET="k2-node-macos-x86_64"
                MAC_SHA256="$(k2_release_pin_sha256_of "$DIST_DIR/$MAC_ASSET")"
                MAC_X64_SHA256="$(k2_release_pin_sha256_of "$DIST_DIR/$MAC_X64_ASSET")"
                SOURCE_ARCHIVE_ASSETS=()
                K2_SIGNER="k2sign"
                K2_SIGN_BASE="1111111111111111111111111111111111111111"
                K2_SIGN_ASSETS=("$K2RN_APP_TARBALL" "$MAC_ASSET")

                k2sa_ensure_session_ttl() { return 0; }
                k2_intel_out() { printf "%s" "target/x86_64-apple-darwin/release"; }
                k2dry_on() { return 1; }
                k2u_slot_key_id() { printf "%s" "TESTU2KEYID00001"; }
                k2u_b64() { base64 < "$1" | tr -d "\n"; }

                # Deterministic stub signer and verifiers that bind slot + tcf + version + file sha256.
                k2u_sign() {
                    local slot="$1" file="$2" asset="$3" ver="$4" out="$5" form="$6" tcf="$3" sha
                    case "$asset" in
                        web-bundle-manifest-k2.json|web-bundle-manifest-k5.json|web-bundle-manifest-k5-preview.json) tcf="manifest.json" ;;
                    esac
                    sha="$(k2_release_pin_sha256_of "$file")"
                    echo "${slot} ${asset} ${ver} ${sha}" >> "$SIGN_LOG"
                    printf "STUBSIG %s %s %s %s %s\n" "$slot" "$tcf" "$ver" "$sha" "$form" > "$out"
                }
                k2u_verify_u1() {
                    local file="$1" sigf="$2" tcf="$3" sha want
                    [ -s "$sigf" ] || return 1
                    sha="$(k2_release_pin_sha256_of "$file")"
                    want="STUBSIG u1 ${tcf} ${VERSION} ${sha} "
                    grep -q "^${want}" "$sigf"
                }
                k2u_verify_u2() {
                    local file="$1" sigf="$2" tcf="$3" ver="$4" sha want
                    [ -s "$sigf" ] || return 1
                    sha="$(k2_release_pin_sha256_of "$file")"
                    want="STUBSIG u2 ${tcf} ${ver} ${sha} "
                    grep -q "^${want}" "$sigf"
                }

                # shellcheck disable=SC1090
                source "$STEP8_BLOCK"
            '
    ) > "$out_log" 2>&1 || rc=$?
    echo "$rc"
}

# Flip 1 byte in a file (deterministic, works on any non-empty file).
flip_one_byte() {
    python3 -I - "$1" <<'PY'
import sys
p = sys.argv[1]
b = bytearray(open(p, "rb").read())
assert len(b) > 0, p
b[0] ^= 0x01
open(p, "wb").write(b)
PY
}

echo "== 2. Happy path: all 7 kinds pinned at check time -> Step 8 verifies and signs all 7 =="
d="$work/happy"
setup_fixture "$d" "0.47.6"
rc="$(run_step8 "$d" "$work/happy.sign" "$work/happy.out" "0.47.6")"
n_signs="$(wc -l < "$work/happy.sign" | tr -d ' ')"
if [ "$rc" = 0 ] && [ "$n_signs" = 11 ] \
    && grep -q "Check-to-sign SHA-256 pins verified for 7 artifact(s) before signing" "$work/happy.out"; then
    pass "happy path: verified all 7 pins and signed all 11 expected U1/U2 slots"
else
    fail "happy path" "rc=$rc signs=$n_signs out=$(tail -15 "$work/happy.out")"
fi

# Verify build record mirrored all 7 digests too.
python3 -I - "$d/target/release/bundle/.k2-app-build-record.json" <<'PY' && pass "build record mirrored all 7 check-time SHA-256 fields" || fail "build record mirror"
import json, sys
doc = json.load(open(sys.argv[1]))
for k in ("tarball_sha256", "x64_tarball_sha256", "mac_daemon_sha256", "mac_x64_daemon_sha256",
          "dmg_stapled_sha256", "x64_dmg_sha256", "web_manifest_sha256"):
    v = doc.get(k, "")
    assert len(v) == 64 and all(c in "0123456789abcdef" for c in v), (k, v)
PY

echo "== 3. Seven tamper tests (1 byte flipped after check time -> 0 k2u_sign calls) =="
TAMPER_CASES=(
    "arm_tarball|target/release/bundle/macos/K5.app.tar.gz"
    "x64_tarball|target/x86_64-apple-darwin/release/bundle/macos/K5_x64.app.tar.gz"
    "arm_daemon|target/release/daemon-dist/k2-daemon-macos-aarch64"
    "x64_daemon|target/release/daemon-dist/k2-daemon-macos-x86_64"
    "arm_dmg|target/release/bundle/dmg/K5_0.47.6_aarch64.dmg"
    "x64_dmg|target/x86_64-apple-darwin/release/bundle/dmg/K5_0.47.6_x64.dmg"
    "web_manifest|out/web-bundles/k5/manifest.json"
)
for tc in "${TAMPER_CASES[@]}"; do
    kind="${tc%%|*}"
    relp="${tc#*|}"
    td="$work/tamper-${kind}"
    setup_fixture "$td" "0.47.6"
    flip_one_byte "$td/$relp"
    rc="$(run_step8 "$td" "$work/t-${kind}.sign" "$work/t-${kind}.out" "0.47.6")"
    if [ "$rc" != 0 ] && [ ! -s "$work/t-${kind}.sign" ] \
        && grep -q "check-to-sign SHA-256 mismatch for ${kind} " "$work/t-${kind}.out" \
        && grep -q "stopping unsigned (0 signatures created)" "$work/t-${kind}.out"; then
        pass "tamper ${kind} (1 byte flipped): fails closed before signing with 0 k2u_sign calls"
    else
        fail "tamper ${kind}" "rc=$rc signs=$(wc -l < "$work/t-${kind}.sign" | tr -d ' ') out=$(tail -10 "$work/t-${kind}.out")"
    fi
done

echo "== 4. Missing-pin & wrong-version fail-closed tests (0 k2u_sign calls) =="
md="$work/missing-pin"
setup_fixture "$md" "0.47.6"
grep -v '^x64_dmg	' "$md/target/release/bundle/.k2-release-sign-pins.tsv" > "$md/pins.new"
mv "$md/pins.new" "$md/target/release/bundle/.k2-release-sign-pins.tsv"
rc="$(run_step8 "$md" "$work/mp.sign" "$work/mp.out" "0.47.6")"
if [ "$rc" != 0 ] && [ ! -s "$work/mp.sign" ] \
    && grep -q "missing check-time SHA-256 pin for x64_dmg " "$work/mp.out"; then
    pass "missing single pin (x64_dmg): fails closed with 0 k2u_sign calls"
else
    fail "missing single pin" "rc=$rc signs=$(wc -l < "$work/mp.sign" | tr -d ' ') out=$(tail -10 "$work/mp.out")"
fi

rm -f "$md/target/release/bundle/.k2-release-sign-pins.tsv"
rc="$(run_step8 "$md" "$work/mpfile.sign" "$work/mpfile.out" "0.47.6")"
if [ "$rc" != 0 ] && [ ! -s "$work/mpfile.sign" ] \
    && grep -q "pin file missing" "$work/mpfile.out"; then
    pass "missing pin file entirely: fails closed with 0 k2u_sign calls"
else
    fail "missing pin file" "rc=$rc out=$(tail -10 "$work/mpfile.out")"
fi

wd="$work/wrong-ver"
setup_fixture "$wd" "0.47.6"
sed 's/version=0.47.6/version=0.47.5/' "$wd/target/release/bundle/.k2-release-sign-pins.tsv" > "$wd/pins.new"
mv "$wd/pins.new" "$wd/target/release/bundle/.k2-release-sign-pins.tsv"
rc="$(run_step8 "$wd" "$work/wv.sign" "$work/wv.out" "0.47.6")"
if [ "$rc" != 0 ] && [ ! -s "$work/wv.sign" ] \
    && grep -q "is for version '0.47.5', expected '0.47.6'" "$work/wv.out"; then
    pass "stale pin file from prior version (0.47.5 vs 0.47.6): fails closed with 0 k2u_sign calls"
else
    fail "wrong version pin file" "rc=$rc out=$(tail -10 "$work/wv.out")"
fi

echo "== 5. Resume tests (persisted pins across fresh process, tamper detection, no double-signing) =="
rd="$work/resume"
setup_fixture "$rd" "0.47.6"

# 5a: First run finishes Step 8 cleanly from persisted pin file in a clean env.
rc="$(run_step8 "$rd" "$work/r1.sign" "$work/r1.out" "0.47.6")"
if [ "$rc" = 0 ] && [ "$(wc -l < "$work/r1.sign" | tr -d ' ')" = 11 ]; then
    pass "resume 5a: fresh process loads persisted pins and signs all 11 slots"
else
    fail "resume 5a" "rc=$rc signs=$(wc -l < "$work/r1.sign" | tr -d ' ') out=$(tail -10 "$work/r1.out")"
fi

# 5b: Second resumed run at Step 8 after all 11 sigs exist -> verifies all 7 pins and signs NOTHING twice!
rc="$(run_step8 "$rd" "$work/r2.sign" "$work/r2.out" "0.47.6")"
if [ "$rc" = 0 ] && [ ! -s "$work/r2.sign" ] \
    && [ "$(grep -c 'Reusing verified ' "$work/r2.out")" = 11 ]; then
    pass "resume 5b: re-running Step 8 reuses all 11 verified signatures (0 duplicate k2u_sign calls)"
else
    fail "resume 5b" "rc=$rc signs=$(wc -l < "$work/r2.sign" | tr -d ' ') out=$(tail -15 "$work/r2.out")"
fi

# 5c: Partial resume (stopped mid-Step 8 after ARM tarball + ARM daemon signed, rest missing):
#     skips the 4 already-signed slots and signs ONLY the remaining 7!
rm -f \
    "$rd/target/x86_64-apple-darwin/release/bundle/macos/K5_x64.app.tar.gz.sig" \
    "$rd/target/x86_64-apple-darwin/release/bundle/macos/K5_x64.app.tar.gz.sig2" \
    "$rd/target/release/daemon-dist/k2-daemon-macos-x86_64.sig" \
    "$rd/target/release/daemon-dist/k2-daemon-macos-x86_64.sig2" \
    "$rd/out/web-bundles/k5/manifest.json.sig2" \
    "$rd/target/release/daemon-dist/K5_0.47.6_aarch64.dmg.sig2" \
    "$rd/target/release/daemon-dist/K5_0.47.6_x64.dmg.sig2"
rc="$(run_step8 "$rd" "$work/r3.sign" "$work/r3.out" "0.47.6")"
if [ "$rc" = 0 ] && [ "$(wc -l < "$work/r3.sign" | tr -d ' ')" = 7 ] \
    && [ "$(grep -c 'Reusing verified ' "$work/r3.out")" = 4 ] \
    && ! grep -q 'K5\.app\.tar\.gz' "$work/r3.sign" \
    && ! grep -q 'k2-daemon-macos-aarch64' "$work/r3.sign"; then
    pass "resume 5c: mid-Step-8 resume skips 4 already-verified sigs and signs only the 7 remaining"
else
    fail "resume 5c" "rc=$rc signs=$(wc -l < "$work/r3.sign" | tr -d ' ') signlog=$(cat "$work/r3.sign")"
fi

# 5d: Corrupt/stale .sig on disk is NOT trusted on resume (re-signed cleanly).
printf 'BAD-SIGNATURE-BYTES\n' > "$rd/target/release/daemon-dist/k2-daemon-macos-aarch64.sig"
rc="$(run_step8 "$rd" "$work/r4.sign" "$work/r4.out" "0.47.6")"
if [ "$rc" = 0 ] && [ "$(wc -l < "$work/r4.sign" | tr -d ' ')" = 1 ] \
    && grep -q '^u1 k2-daemon-macos-aarch64 ' "$work/r4.sign"; then
    pass "resume 5d: corrupt existing .sig is rejected by verifier and re-signed (other 10 reused)"
else
    fail "resume 5d" "rc=$rc signs=$(wc -l < "$work/r4.sign" | tr -d ' ') signlog=$(cat "$work/r4.sign")"
fi

# 5e: Post-stop tamper between earlier run and resumed Step 8 is caught BEFORE any sign!
flip_one_byte "$rd/target/release/bundle/macos/K5.app.tar.gz"
rc="$(run_step8 "$rd" "$work/r5.sign" "$work/r5.out" "0.47.6")"
if [ "$rc" != 0 ] && [ ! -s "$work/r5.sign" ] \
    && grep -q "check-to-sign SHA-256 mismatch for arm_tarball " "$work/r5.out"; then
    pass "resume 5e: post-stop tamper caught against persisted pins with 0 k2u_sign calls"
else
    fail "resume 5e" "rc=$rc signs=$(wc -l < "$work/r5.sign" | tr -d ' ') out=$(tail -10 "$work/r5.out")"
fi

echo ""
echo "release-r3-sign-pin: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
