#!/usr/bin/env bash
# R3 final additions:
#  1. Step 8 signing-session TTL preflight (>= 15 min left; --reapprove before
#     first k2u_sign when < 15 min or expired; 0 k2u_sign calls if declined).
#  2. CARGO_INCREMENTAL=0 on Step 0.5's cargo check and every dev-profile cargo
#     call in scripts/release.sh and scripts/lib/release-gates.sh.
#  3. 45 GB free-space preflight at the start of scripts/release.sh BEFORE
#     Step 1.55's approval card (never deletes anything; lists largest
#     rebuildable folders in target/ sorted largest-first).
#
# Portable across macOS and Linux; never runs real cargo, rustc, vitest, or k2sign.
# Run with: bash tests/packaging/release-r3-preflight-and-ttl.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
SA_LIB="$ROOT/scripts/lib/sign-approve.sh"
PRE_LIB="$ROOT/scripts/lib/release-preflight.sh"
GATES_LIB="$ROOT/scripts/lib/release-gates.sh"
DRY_LIB="$ROOT/scripts/lib/release-dry.sh"
PIN_LIB="$ROOT/scripts/lib/release-pin-hashes.sh"
RESUME_LIB="$ROOT/scripts/lib/release-resume.sh"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
work="$(mktemp -d "${TMPDIR:-/tmp}/k2-r3-preflight-ttl.XXXXXX")"
trap 'rm -rf "$work"' EXIT

echo "== 1. Static wiring in scripts/release.sh, sign-approve.sh, release-gates.sh, release-preflight.sh =="
python3 -I - "$REL" "$SA_LIB" "$PRE_LIB" "$GATES_LIB" "$DRY_LIB" <<'PY' && pass "static wiring: free-space preflight < Step 1.55; Step 8 verify < TTL check < first k2u_sign; CARGO_INCREMENTAL=0 on all dev cargo calls" || fail "static wiring"
import re, sys

rel, sa, pre, gates, dry = [open(p).read() for p in sys.argv[1:6]]

# 1. Free-space preflight is sourced and called BEFORE Step 1.55 approval card.
assert 'source "$PROJECT_DIR/scripts/lib/release-preflight.sh"' in rel
free_pos = rel.index('k2_release_check_free_space "$PROJECT_DIR" || exit 1')
step045_pos = rel.index('echo "Step 0.45: Update-signing preflight..."')
step155_pos = rel.index('k2sa_open_session "$VERSION" "$K2_SIGN_BASE"')
assert free_pos < step045_pos < step155_pos, (free_pos, step045_pos, step155_pos)

# 2. Step 8 TTL check runs strictly AFTER pin verify and BEFORE the very first k2u_sign call.
step8_pos = rel.index('echo "Step 8: Signing verified release artifacts')
verify_pos = rel.index('k2_release_verify_pinned_before_sign "${K2_SIGN_PIN_TARGETS[@]}" || exit 1')
ttl_pos = rel.index('k2sa_ensure_session_ttl "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1')
first_sign_pos = rel.index("\nk2u_sign ")
assert step8_pos < verify_pos < ttl_pos < first_sign_pos, (step8_pos, verify_pos, ttl_pos, first_sign_pos)

# 3. Dry-run skips k2sa_ensure_session_ttl.
assert "k2sa_ensure_session_ttl() { return 0; }" in dry
assert '! k2dry_on' in rel[verify_pos:first_sign_pos]

# 4. Every dev-profile cargo call in release.sh and release-gates.sh sets CARGO_INCREMENTAL=0.
assert "CARGO_INCREMENTAL=0 cargo test -p k2-release-keys" in rel
assert "CARGO_INCREMENTAL=0 RUSTFLAGS=\"-D warnings\" cargo check --workspace --all-targets" in gates
assert "CARGO_INCREMENTAL=0 RUSTFLAGS='-D warnings' cargo check --workspace --all-targets" in gates
assert "export CARGO_INCREMENTAL=0; $K2_LINUX_GATE_CMD" in gates

# No bare dev-profile cargo test/check calls left in release.sh or release-gates.sh.
for name, text in (("release.sh", rel), ("release-gates.sh", gates)):
    for lineno, line in enumerate(text.splitlines(), 1):
        stripped = line.strip()
        if not stripped or stripped.startswith("#") or stripped.startswith("echo ") or stripped.startswith("_k2rg_submit "):
            continue
        if re.search(r'\bcargo\s+(check|test)\b', stripped):
            assert "CARGO_INCREMENTAL=0" in stripped, f"{name}:{lineno} missing CARGO_INCREMENTAL=0: {stripped}"

# 5. release-preflight.sh never invokes rm / unlink / rmdir.
for lineno, line in enumerate(pre.splitlines(), 1):
    stripped = line.strip()
    if stripped.startswith("#") or "echo " in stripped:
        continue
    assert not re.search(r'\b(rm|rmdir|unlink)\b', stripped), f"release-preflight.sh:{lineno} must never delete: {stripped}"
PY

echo "== 2. Step 8 signing-session TTL preflight tests (real sign-approve.sh + extracted real Step 8) =="

# Extract the real Step 8 block verbatim from scripts/release.sh.
python3 -I - "$REL" "$work/step8-block.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
start = s.index('echo "Step 8: Signing verified release artifacts')
end = s.index('# ── Step 8.9: Commit + push')
open(sys.argv[2], "w").write(s[start:end])
PY

BASE_COMMIT="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
VER="0.47.7"

setup_step8_fixture() {
    local d="$1"
    rm -rf "$d"
    mkdir -p "$d/target/release/bundle/macos" \
        "$d/target/release/bundle/dmg" \
        "$d/target/release/daemon-dist" \
        "$d/scripts/brand" \
        "$d/scripts/lib"
    cp "$ROOT/scripts/daemon-manifest.sh" "$d/scripts/"
    cp "$ROOT/scripts/lib/linux-names.sh" "$d/scripts/lib/"
    printf '#!/usr/bin/env bash\nprintf "helper\\n" > "$1"\n' > "$d/scripts/brand/root-helper-copy.sh"
    printf '#!/usr/bin/env bash\nprintf "mail\\n" > "$1"\n' > "$d/scripts/brand/mail-helper-copy.sh"
    chmod +x "$d/scripts/brand/root-helper-copy.sh" "$d/scripts/brand/mail-helper-copy.sh"
    printf '## %s - TTL test\n\n- Notes.\n' "$VER" > "$d/WHATS_NEW.md"

    printf 'arm-tarball-%s\n' "$VER" > "$d/target/release/bundle/macos/K5.app.tar.gz"
    printf 'arm-daemon-%s\n' "$VER" > "$d/target/release/daemon-dist/k2-daemon-macos-aarch64"
    printf 'arm-dmg-%s\n' "$VER" > "$d/target/release/bundle/dmg/K5_${VER}_aarch64.dmg"
    printf 'node-arm\n' > "$d/target/release/daemon-dist/k2-node-macos-aarch64"
    printf 'node-arm-sha\n' > "$d/target/release/daemon-dist/k2-node-macos-aarch64.sha256"
    printf '{"v":1,"version":"%s","brand":"k5"}\n' "$VER" > "$d/target/release/bundle/.k2-app-build-record.json"

    (
        set -euo pipefail
        export VERSION="$VER"
        export K2_BUILD_RECORD="$d/target/release/bundle/.k2-app-build-record.json"
        export K2_SIGN_PINS_FILE="$d/target/release/bundle/.k2-release-sign-pins.tsv"
        source "$RESUME_LIB"
        source "$PIN_LIB"
        k2_release_pin_reset "$K2_SIGN_PINS_FILE" "$VER"
        k2_release_pin_sha256 arm_tarball "$d/target/release/bundle/macos/K5.app.tar.gz"
        k2_release_pin_sha256 arm_daemon  "$d/target/release/daemon-dist/k2-daemon-macos-aarch64"
        k2_release_pin_sha256 arm_dmg     "$d/target/release/bundle/dmg/K5_${VER}_aarch64.dmg"
    )
}

# Helper stub for K2SA_HELPER: writes a DER signature unless HELPER_DECLINE=1.
HELPER_STUB="$work/approve-helper.sh"
cat > "$HELPER_STUB" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
out=""
while [ $# -gt 0 ]; do
    case "$1" in
        --out) out="$2"; shift 2 ;;
        *) shift ;;
    esac
done
if [ "${HELPER_DECLINE:-0}" = 1 ]; then
    echo "user declined approval" > "${out}.err"
    exit 1
fi
printf 'DER-SIG-STUB' > "$out"
exit 0
EOF
chmod +x "$HELPER_STUB"

# Run the real Step 8 block + real sign-approve.sh with a deterministic status JSON.
# Args: <dir> <event_log> <out_log> <ttl_mode: valid20m|valid10m|expired|missing|approval_off> <helper_decline: 0|1>
run_step8_ttl() {
    local d="$1" ev_log="$2" out_log="$3" ttl_mode="$4" decline="$5"
    : > "$ev_log"
    local rc=0
    (
        cd "$d"
        env -i PATH="$PATH" HOME="$HOME" \
            PROJECT_DIR="$d" \
            VERSION="$VER" \
            TAG="v${VER}" \
            BASE_COMMIT="$BASE_COMMIT" \
            EV_LOG="$ev_log" \
            TTL_MODE="$ttl_mode" \
            HELPER_DECLINE="$decline" \
            K2SA_HELPER="$HELPER_STUB" \
            K2SA_NOTIFY=0 \
            PIN_LIB="$PIN_LIB" \
            RESUME_LIB="$RESUME_LIB" \
            SA_LIB="$SA_LIB" \
            STEP8_BLOCK="$work/step8-block.sh" \
            bash -c 'set -euo pipefail
                source "$RESUME_LIB"
                source "$PIN_LIB"
                source "$SA_LIB"

                K2_BUILD_RECORD="$PROJECT_DIR/target/release/bundle/.k2-app-build-record.json"
                K2_SIGN_PINS_FILE="$PROJECT_DIR/target/release/bundle/.k2-release-sign-pins.tsv"
                DIST_DIR="$PROJECT_DIR/target/release/daemon-dist"
                K2RN_PRODUCT="K5"
                K2RN_APP="K5.app"
                K2RN_APP_TARBALL="K5.app.tar.gz"
                K2RN_APP_MANIFEST="latest-ttl.json"
                K2RN_DMG="K5_${VERSION}_aarch64.dmg"
                K2RN_MAC_X64=0
                K2RN_LINUX_DEFERRED=1
                K2_WEB_MANIFEST_K5=0
                K5_DMG_ASSET="$K2RN_DMG"
                RELEASE_BRAND_ID="k5"
                RELEASE_REPO="Alakazam-211/K2"
                K2_LINUX_BUILDS="github"
                MAC_ASSET="k2-daemon-macos-aarch64"
                NODE_MAC_ASSET="k2-node-macos-aarch64"
                MAC_SHA256="$(k2_release_pin_sha256_of "$DIST_DIR/$MAC_ASSET")"
                SOURCE_ARCHIVE_ASSETS=()
                K2_SIGNER="k2sign"
                K2_SIGN_BASE="$BASE_COMMIT"
                K2_SIGN_ASSETS=("$K2RN_APP_TARBALL" "$MAC_ASSET" "$K5_DMG_ASSET")

                k2dry_on() { return 1; }
                k2u_slot_key_id() { printf "%s" "TESTU2KEYID00001"; }
                k2u_b64() { base64 < "$1" | tr -d "\n"; }

                # Stub k2sign implementing exact verb_status / challenge / approve JSON shapes.
                k2u_k2sign() {
                    local verb="$1"; shift
                    echo "k2sign ${verb} $*" >> "$EV_LOG"
                    case "$verb" in
                        status)
                            python3 -I - "$VERSION" "$BASE_COMMIT" "$TTL_MODE" "$K2RN_APP_TARBALL" "$MAC_ASSET" "$K5_DMG_ASSET" <<'"'"'PY'"'"'
import json, sys, time
ver, base, mode = sys.argv[1:4]
assets = sorted(sys.argv[4:])
now = int(time.time())
def iso(ts): return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(ts))
doc = {
    "version": ver,
    "approval": "off" if mode == "approval_off" else "on",
    "last_version": ver,
    "unused": True,
    "signed": [],
    "approvers": {"require": "", "sa1": [], "legacy": True},
    "session": None,
}
if mode == "valid20m":
    doc["session"] = {
        "base_commit": base, "assets": assets, "windows": False,
        "approved": iso(now - 36000), "expires": iso(now + 1200),
        "valid": True, "by": "mac-legacy", "count": 0, "max_signatures": 10, "reapproval": False,
    }
elif mode == "valid10m":
    doc["session"] = {
        "base_commit": base, "assets": assets, "windows": False,
        "approved": iso(now - 42600), "expires": iso(now + 600),
        "valid": True, "by": "mac-legacy", "count": 0, "max_signatures": 10, "reapproval": False,
    }
elif mode == "expired":
    doc["session"] = {
        "base_commit": base, "assets": assets, "windows": False,
        "approved": iso(now - 45000), "expires": iso(now - 600),
        "valid": False, "by": "mac-legacy", "count": 0, "max_signatures": 10, "reapproval": False,
    }
print(json.dumps(doc, sort_keys=True))
PY
                            ;;
                        challenge)
                            printf "{\"nonce\":\"deadbeef00112233445566778899aabb\"}\n"
                            ;;
                        approve)
                            cat >/dev/null
                            printf "sess-reapproved-1\n"
                            ;;
                        *)
                            echo "unexpected k2sign verb: $verb" >&2
                            return 2
                            ;;
                    esac
                }

                k2u_sign() {
                    local slot="$1" file="$2" asset="$3" ver="$4" out="$5" form="$6" sha
                    sha="$(k2_release_pin_sha256_of "$file")"
                    echo "k2u_sign ${slot} ${asset} ${ver}" >> "$EV_LOG"
                    printf "STUBSIG %s %s %s %s %s\n" "$slot" "$asset" "$ver" "$sha" "$form" > "$out"
                }
                k2u_verify_u1() {
                    local file="$1" sigf="$2" tcf="$3" sha
                    [ -s "$sigf" ] || return 1
                    sha="$(k2_release_pin_sha256_of "$file")"
                    grep -q "^STUBSIG u1 ${tcf} ${VERSION} ${sha} " "$sigf"
                }
                k2u_verify_u2() {
                    local file="$1" sigf="$2" tcf="$3" ver="$4" sha
                    [ -s "$sigf" ] || return 1
                    sha="$(k2_release_pin_sha256_of "$file")"
                    grep -q "^STUBSIG u2 ${tcf} ${ver} ${sha} " "$sigf"
                }

                source "$STEP8_BLOCK"
            '
    ) > "$out_log" 2>&1 || rc=$?
    echo "$rc"
}

# 2a: Valid session with 20m left (>= 15m) -> no --reapprove, proceeds to k2u_sign.
d="$work/ttl-20m"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/t20.ev" "$work/t20.out" valid20m 0)"
if [ "$rc" = 0 ] \
    && grep -q "^k2sign status $VER" "$work/t20.ev" \
    && ! grep -q "challenge\|approve\|--reapprove" "$work/t20.ev" \
    && [ "$(grep -c '^k2u_sign ' "$work/t20.ev")" = 5 ]; then
    pass "TTL >= 15m (20m left): no --reapprove prompt, proceeds cleanly to k2u_sign (5 slots)"
else
    fail "TTL 20m" "rc=$rc ev=$(cat "$work/t20.ev") out=$(tail -15 "$work/t20.out")"
fi

# 2b: Valid session with 10m left (< 15m) -> triggers --reapprove BEFORE first k2u_sign, then proceeds.
d="$work/ttl-10m"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/t10.ev" "$work/t10.out" valid10m 0)"
if [ "$rc" = 0 ] \
    && grep -q "signing session has only .* left .* asking to RE-APPROVE before signing" "$work/t10.out" \
    && grep -q "^k2sign challenge .* --reapprove" "$work/t10.ev" \
    && grep -q "^k2sign approve " "$work/t10.ev" \
    && [ "$(grep -c '^k2u_sign ' "$work/t10.ev")" = 5 ]; then
    # Verify strict ordering: status < challenge --reapprove < approve < first k2u_sign.
    python3 -I - "$work/t10.ev" <<'PY' && pass "TTL < 15m (10m left): triggers --reapprove strictly BEFORE first k2u_sign, then signs all 5 slots" || fail "TTL 10m ordering"
import sys
lines = [l.strip() for l in open(sys.argv[1]) if l.strip()]
i_status = next(i for i, l in enumerate(lines) if l.startswith("k2sign status "))
i_chal = next(i for i, l in enumerate(lines) if l.startswith("k2sign challenge ") and "--reapprove" in l)
i_appr = next(i for i, l in enumerate(lines) if l.startswith("k2sign approve "))
i_sign = next(i for i, l in enumerate(lines) if l.startswith("k2u_sign "))
assert i_status < i_chal < i_appr < i_sign, (i_status, i_chal, i_appr, i_sign, lines)
PY
else
    fail "TTL 10m" "rc=$rc ev=$(cat "$work/t10.ev") out=$(tail -15 "$work/t10.out")"
fi

# 2c: Expired session with re-approval accepted -> triggers --reapprove BEFORE first k2u_sign, then proceeds.
d="$work/ttl-exp-ok"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/texpok.ev" "$work/texpok.out" expired 0)"
if [ "$rc" = 0 ] \
    && grep -q "signing session expired .* asking to RE-APPROVE before signing" "$work/texpok.out" \
    && grep -q "^k2sign challenge .* --reapprove" "$work/texpok.ev" \
    && [ "$(grep -c '^k2u_sign ' "$work/texpok.ev")" = 5 ]; then
    pass "expired session + accepted --reapprove: re-approves before first k2u_sign and signs"
else
    fail "expired accepted" "rc=$rc ev=$(cat "$work/texpok.ev") out=$(tail -15 "$work/texpok.out")"
fi

# 2d: Valid session with 10m left + declined --reapprove -> stops non-zero with 0 k2u_sign calls.
d="$work/ttl-10m-dec"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/t10dec.ev" "$work/t10dec.out" valid10m 1)"
if [ "$rc" != 0 ] \
    && grep -q "^k2sign challenge .* --reapprove" "$work/t10dec.ev" \
    && ! grep -q "^k2u_sign " "$work/t10dec.ev"; then
    pass "TTL < 15m + declined --reapprove: stops non-zero with 0 k2u_sign calls"
else
    fail "TTL 10m declined" "rc=$rc ev=$(cat "$work/t10dec.ev") out=$(tail -15 "$work/t10dec.out")"
fi

# 2e: Expired session + declined --reapprove -> stops non-zero with 0 k2u_sign calls.
d="$work/ttl-exp-dec"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/texpdec.ev" "$work/texpdec.out" expired 1)"
if [ "$rc" != 0 ] \
    && grep -q "^k2sign challenge .* --reapprove" "$work/texpdec.ev" \
    && ! grep -q "^k2u_sign " "$work/texpdec.ev"; then
    pass "expired session + declined --reapprove: stops non-zero with 0 k2u_sign calls"
else
    fail "expired declined" "rc=$rc ev=$(cat "$work/texpdec.ev") out=$(tail -15 "$work/texpdec.out")"
fi

# 2f: Missing session (session: null) -> stops non-zero with 0 k2u_sign calls.
d="$work/ttl-missing"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/tmiss.ev" "$work/tmiss.out" missing 0)"
if [ "$rc" != 0 ] \
    && grep -q "no approved signing session found" "$work/tmiss.out" \
    && ! grep -q "^k2u_sign " "$work/tmiss.ev"; then
    pass "missing session: fails closed non-zero with 0 k2u_sign calls"
else
    fail "missing session" "rc=$rc ev=$(cat "$work/tmiss.ev") out=$(tail -15 "$work/tmiss.out")"
fi

# 2g: Policy approval=off -> proceeds silently without prompting.
d="$work/ttl-off"
setup_step8_fixture "$d"
rc="$(run_step8_ttl "$d" "$work/toff.ev" "$work/toff.out" approval_off 0)"
if [ "$rc" = 0 ] \
    && ! grep -q "challenge\|approve" "$work/toff.ev" \
    && [ "$(grep -c '^k2u_sign ' "$work/toff.ev")" = 5 ]; then
    pass "policy approval=off: returns 0 silently and proceeds to k2u_sign"
else
    fail "approval off" "rc=$rc ev=$(cat "$work/toff.ev") out=$(tail -15 "$work/toff.out")"
fi

# 2h: Dry-run overrides skip k2sa_ensure_session_ttl without calling k2sign.
dry_log="$work/dry-ttl.log"
: > "$dry_log"
if K2_RELEASE_DRY=1 DRY_LOG="$dry_log" bash -c '
    set -euo pipefail
    source "$1"
    source "$2"
    k2u_k2sign() { echo "CALLED $*" >> "$DRY_LOG"; return 1; }
    k2dry_install_overrides
    k2sa_ensure_session_ttl 0.47.7 "'"$BASE_COMMIT"'" K5.app.tar.gz
' _ "$DRY_LIB" "$SA_LIB" && [ ! -s "$dry_log" ]; then
    pass "dry-run override skips k2sa_ensure_session_ttl (0 k2sign calls)"
else
    fail "dry-run override" "log=$(cat "$dry_log")"
fi

echo "== 3. CARGO_INCREMENTAL=0 on Step 0.5 cargo check and dev-profile cargo calls =="
inc_stubs="$work/inc-stubs"
inc_proj="$work/inc-proj"
mkdir -p "$inc_stubs" "$inc_proj/scripts/garden" "$inc_proj/scripts/ci"
cat > "$inc_stubs/cargo" <<'EOF'
#!/usr/bin/env bash
printf 'CARGO_INCREMENTAL=%s RUSTFLAGS=%s args=%s\n' "${CARGO_INCREMENTAL-<unset>}" "${RUSTFLAGS-<unset>}" "$*" >> "$CARGO_LOG"
exit 0
EOF
cat > "$inc_stubs/xcrun" <<'EOF'
#!/usr/bin/env bash
echo "/fake/MacOSX.sdk"
EOF
for t in bun bunx; do
    printf '#!/usr/bin/env bash\nexit 0\n' > "$inc_stubs/$t"
done
chmod +x "$inc_stubs"/*
printf 'exit 0\n' > "$inc_proj/scripts/garden/ratchet.sh"
printf 'exit 0\n' > "$inc_proj/scripts/ci/k2-node-mac-tests.sh"
printf 'exit 0\n' > "$inc_proj/scripts/ci/k2-daemon-mac-tests.sh"
printf 'import sys\nsys.exit(0)\n' > "$inc_proj/scripts/garden/zone-gate.py"

# 3a: k2rg_local cargo-macos passes CARGO_INCREMENTAL=0 even when caller exported CARGO_INCREMENTAL=1.
: > "$work/inc-local.log"
(
    cd "$inc_proj"
    CARGO_INCREMENTAL=1 PATH="$inc_stubs:$PATH" CARGO_LOG="$work/inc-local.log" \
        bash -c 'set -euo pipefail; source "$1/scripts/lib/build-binaries.sh"; source "$1/scripts/lib/release-gates.sh"; k2rg_local cargo-macos' _ "$ROOT"
) >/dev/null 2>&1
if grep -q "^CARGO_INCREMENTAL=0 RUSTFLAGS=-D warnings args=check --workspace --all-targets$" "$work/inc-local.log"; then
    pass "k2rg_local cargo-macos passes CARGO_INCREMENTAL=0 to cargo check (overrides caller CARGO_INCREMENTAL=1)"
else
    fail "k2rg_local cargo-macos" "$(cat "$work/inc-local.log")"
fi

# 3b: k2rg_local_all passes CARGO_INCREMENTAL=0 to cargo check.
: > "$work/inc-all.log"
(
    cd "$inc_proj"
    CARGO_INCREMENTAL=1 PATH="$inc_stubs:$PATH" CARGO_LOG="$work/inc-all.log" \
        bash -c 'set -euo pipefail; source "$1/scripts/lib/build-binaries.sh"; source "$1/scripts/lib/release-gates.sh"; k2rg_local_all' _ "$ROOT"
) >/dev/null 2>&1
if grep -q "^CARGO_INCREMENTAL=0 RUSTFLAGS=-D warnings args=check --workspace --all-targets$" "$work/inc-all.log"; then
    pass "k2rg_local_all passes CARGO_INCREMENTAL=0 to Step 0.5 cargo check"
else
    fail "k2rg_local_all" "$(cat "$work/inc-all.log")"
fi

# 3c: Step 0.45's real `cargo test -p k2-release-keys` line from scripts/release.sh passes CARGO_INCREMENTAL=0.
step045_line="$(grep -E 'cargo test -p k2-release-keys' "$REL")"
: > "$work/inc-045.log"
(
    cd "$inc_proj"
    CARGO_INCREMENTAL=1 PATH="$inc_stubs:$PATH" CARGO_LOG="$work/inc-045.log" \
        bash -c "set -euo pipefail; $step045_line"
) >/dev/null 2>&1
if grep -q "^CARGO_INCREMENTAL=0 RUSTFLAGS=<unset> args=test -p k2-release-keys$" "$work/inc-045.log"; then
    pass "Step 0.45 cargo test -p k2-release-keys passes CARGO_INCREMENTAL=0 to cargo"
else
    fail "Step 0.45 cargo test" "line=$step045_line log=$(cat "$work/inc-045.log")"
fi

echo "== 4. 45 GB free-space preflight tests (pass, fail with sorted target/ report, zero deletions, before Step 1.55) =="

# Build a fixture tree with planted rebuildable target/ folders of distinct sizes.
disk_proj="$work/disk-proj"
mkdir -p \
    "$disk_proj/target/debug/incremental" \
    "$disk_proj/target/release" \
    "$disk_proj/target/k5-cli" \
    "$disk_proj/target/x86_64-apple-darwin/release"
dd if=/dev/zero of="$disk_proj/target/debug/incremental/big.bin" bs=1024 count=6144 2>/dev/null
dd if=/dev/zero of="$disk_proj/target/release/med.bin" bs=1024 count=3072 2>/dev/null
dd if=/dev/zero of="$disk_proj/target/x86_64-apple-darwin/release/x64.bin" bs=1024 count=1536 2>/dev/null
dd if=/dev/zero of="$disk_proj/target/k5-cli/small.bin" bs=1024 count=512 2>/dev/null

planted_snapshot() {
    for f in \
        "$disk_proj/target/debug/incremental/big.bin" \
        "$disk_proj/target/release/med.bin" \
        "$disk_proj/target/x86_64-apple-darwin/release/x64.bin" \
        "$disk_proj/target/k5-cli/small.bin"; do
        [ -f "$f" ] || { echo "MISSING:$f"; return 1; }
        wc -c < "$f" | tr -d ' '
    done
}
snap_before="$(planted_snapshot)"

# 4a: Free space >= 45 GB (60 GB) -> passes with 1-line confirmation.
# 4a and 4b test the checkout's own mount only: no CARGO_TARGET_DIR from the
# caller (a compute job's, which may sit on another mount with its own free
# space) and no target override; 4c covers a separate target mount.
out4a="$(env -u CARGO_TARGET_DIR -u K2_RELEASE_TARGET_FREE_KB_OVERRIDE K2_RELEASE_FREE_KB_OVERRIDE=$((60 * 1024 * 1024)) bash -c 'set -euo pipefail; source "$1"; k2_release_check_free_space "$2"' _ "$PRE_LIB" "$disk_proj" 2>&1)" && rc4a=0 || rc4a=$?
if [ "$rc4a" = 0 ] && printf '%s' "$out4a" | grep -q "Disk free space OK: 60.0 GB available .* (minimum 45 GB)"; then
    pass "free space >= 45 GB (60 GB): passes with confirmation line"
else
    fail "free space 60 GB" "rc=$rc4a out=$out4a"
fi

# 4b: Free space < 45 GB (20 GB) -> fails non-zero, lists rebuildable target/ folders largest-first, deletes ZERO files.
out4b="$(env -u CARGO_TARGET_DIR -u K2_RELEASE_TARGET_FREE_KB_OVERRIDE K2_RELEASE_FREE_KB_OVERRIDE=$((20 * 1024 * 1024)) bash -c 'set -euo pipefail; source "$1"; k2_release_check_free_space "$2"' _ "$PRE_LIB" "$disk_proj" 2>&1)" && rc4b=0 || rc4b=$?
snap_after="$(planted_snapshot)"
if [ "$rc4b" != 0 ] \
    && printf '%s' "$out4b" | grep -q "not enough free disk space .* 20.0 GB available, need at least 45 GB" \
    && printf '%s' "$out4b" | grep -q "Largest rebuildable folders in target/ (nothing was deleted):" \
    && printf '%s' "$out4b" | grep -q "Nothing was deleted." \
    && [ "$snap_before" = "$snap_after" ]; then
    python3 -I - "$out4b" <<'PY' && pass "free space < 45 GB (20 GB): stops non-zero, lists target/ folders largest-first with target/debug/incremental first, deletes ZERO files" || fail "target/ sort order"
import sys
out = sys.argv[1]
i_inc = out.index("  target/debug/incremental")
i_rel = out.index("  target/release")
i_x64 = out.index("  target/x86_64-apple-darwin/release")
i_k5  = out.index("  target/k5-cli")
assert i_inc < i_rel < i_x64 < i_k5, (i_inc, i_rel, i_x64, i_k5, out)
PY
else
    fail "free space 20 GB" "rc=$rc4b snap_same=$([ "$snap_before" = "$snap_after" ] && echo yes || echo no) out=$out4b"
fi

# 4c: CARGO_TARGET_DIR on a separate mount with < 45 GB fails even when root mount has 100 GB.
df_stubs="$work/df-stubs"
mkdir -p "$df_stubs" "$work/other-mount/target/debug/incremental"
dd if=/dev/zero of="$work/other-mount/target/debug/incremental/other.bin" bs=1024 count=2048 2>/dev/null
REAL_DF="$(command -v df)"
cat > "$df_stubs/df" <<EOF
#!/usr/bin/env bash
if [ "\${1:-}" = "-Pk" ]; then
    echo "Filesystem 1024-blocks Used Available Capacity Mounted on"
    case "\${2:-}" in
        "$work/other-mount"*)
            printf '/dev/disk-target 104857600 94371840 %s 90%% /mnt/target-vol\n' "\$((10 * 1024 * 1024))"
            ;;
        *)
            printf '/dev/disk-root 209715200 104857600 %s 50%% /\n' "\$((100 * 1024 * 1024))"
            ;;
    esac
    exit 0
fi
exec "$REAL_DF" "\$@"
EOF
chmod +x "$df_stubs/df"

out4c="$(PATH="$df_stubs:$PATH" CARGO_TARGET_DIR="$work/other-mount/target" bash -c 'set -euo pipefail; source "$1"; k2_release_check_free_space "$2"' _ "$PRE_LIB" "$disk_proj" 2>&1)" && rc4c=0 || rc4c=$?
if [ "$rc4c" != 0 ] \
    && printf '%s' "$out4c" | grep -q "not enough free disk space on /mnt/target-vol (CARGO_TARGET_DIR=" \
    && printf '%s' "$out4c" | grep -q "10.0 GB available, need at least 45 GB" \
    && [ -f "$work/other-mount/target/debug/incremental/other.bin" ]; then
    pass "CARGO_TARGET_DIR on a different low-space mount (< 45 GB): stops non-zero and deletes nothing"
else
    fail "separate CARGO_TARGET_DIR mount" "rc=$rc4c out=$out4c"
fi

# 4d: End-to-end against real scripts/release.sh with low disk (< 45 GB) -> stops BEFORE Step 1.55 approval card (0 approval prompts, 0 files deleted).
e2e="$work/e2e-low-disk"
e2e_stubs="$work/e2e-stubs"
e2e_log="$work/e2e.log"
: > "$e2e_log"
mkdir -p "$e2e/scripts/lib" "$e2e/target/debug/incremental" "$e2e/target/release" "$e2e_stubs"
dd if=/dev/zero of="$e2e/target/debug/incremental/keep-me.bin" bs=1024 count=4096 2>/dev/null
dd if=/dev/zero of="$e2e/target/release/keep-rel.bin" bs=1024 count=1024 2>/dev/null

cp "$REL" "$e2e/scripts/release.sh"
cp "$ROOT/scripts/release-lock.sh" "$e2e/scripts/"
for f in release-dry.sh release-timer.sh rc-version.sh release-repo.sh release-preflight.sh notary.sh; do
    cp "$ROOT/scripts/lib/$f" "$e2e/scripts/lib/"
done
cat > "$e2e/scripts/k2-feed.sh" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in
    brand) echo k2 ;;
    preflight) exit 0 ;;
    *) exit 0 ;;
esac
EOF
chmod +x "$e2e/scripts/k2-feed.sh"
cat > "$e2e/scripts/lib/release-line.sh" <<'EOF'
k2rl_init() { :; }
k2rl_preflight() { :; }
k2rl_banner() { :; }
EOF
cat > "$e2e/scripts/lib/release-names.sh" <<'EOF'
k2rn_load() { K2RN_BRAND_ID=k2; K2RN_BRAND_DIR=brand/k2; K2RN_APP=K2.app; K2RN_BUNDLE_ID=dev.k2.app; K2RN_APP_TARBALL=K2.app.tar.gz; K2RN_DMG="K2_${2}_aarch64.dmg"; K2RN_APP_MANIFEST=latest.json; K2RN_SETUP_EXE="K2_${2}_x64-setup.exe"; K2RN_INTEL_DEFERRED=0; K2RN_LINUX_DEFERRED=0; K2RX_DEFERRED=""; }
k2rn_release_check() { :; }
k2rn_exceptions_committed() { :; }
EOF
cat > "$e2e/scripts/lib/brand-mark-gate.sh" <<'EOF'
k2bm_release_brand() { echo ""; }
EOF
cat > "$e2e/scripts/lib/release-hold.sh" <<'EOF'
k2rh_init() { :; }
EOF
cat > "$e2e/scripts/require-mail-oauth-build-env.sh" <<'EOF'
require_mail_oauth_build_env() { :; }
EOF
cat > "$e2e/scripts/require-served-zones-build-env.sh" <<'EOF'
require_served_zones_build_env() { :; }
EOF
for f in build-binaries.sh release-mac.sh compute-release.sh release-upload.sh ci-client-release.sh rust-pin.sh compute-tier.sh linux-gate-spec.sh release-gates.sh wait-progress.sh linux-sums-step.sh sign-updater.sh release-resume.sh release-pin-hashes.sh release-intel-compute.sh; do
    : > "$e2e/scripts/lib/$f"
done
printf 'k2_dmg_background() { echo /tmp/bg.png; }\n' > "$e2e/scripts/lib/release-mac.sh"
printf 'k2u_env_guard() { :; }\n' > "$e2e/scripts/lib/sign-updater.sh"
cat > "$e2e/scripts/lib/sign-approve.sh" <<'EOF'
k2sa_open_session() { echo "APPROVAL-PROMPT-CALLED $*" >> "$E2E_LOG"; return 1; }
k2sa_ensure_session_ttl() { echo "TTL-CALLED $*" >> "$E2E_LOG"; return 1; }
EOF

cat > "$e2e_stubs/cargo" <<'EOF'
#!/usr/bin/env bash
echo "CARGO-CALLED $*" >> "$E2E_LOG"
exit 0
EOF
cat > "$e2e_stubs/df" <<EOF
#!/usr/bin/env bash
if [ "\${1:-}" = "-Pk" ]; then
    echo "Filesystem 1024-blocks Used Available Capacity Mounted on"
    printf '/dev/disk-low 209715200 199229440 %s 95%% /\n' "\$((10 * 1024 * 1024))"
    exit 0
fi
exec "$REAL_DF" "\$@"
EOF
chmod +x "$e2e_stubs"/*

e2e_rc=0
(
    cd "$e2e"
    env PATH="$e2e_stubs:$PATH" \
        E2E_LOG="$e2e_log" \
        K2_RELEASE_LOCK="$work/e2e.lock" \
        K2_RELEASE_NODE_BIN="$work/no-k2-node" \
        K2_RELEASE_AUDIT_DIR="$work/e2e-audit" \
        bash "$e2e/scripts/release.sh" 0.46.99
) > "$work/e2e.out" 2>&1 || e2e_rc=$?

if [ "$e2e_rc" != 0 ] \
    && [ ! -s "$e2e_log" ] \
    && grep -q "not enough free disk space .* 10.0 GB available, need at least 45 GB" "$work/e2e.out" \
    && grep -q "target/debug/incremental" "$work/e2e.out" \
    && [ -f "$e2e/target/debug/incremental/keep-me.bin" ] \
    && [ -f "$e2e/target/release/keep-rel.bin" ]; then
    pass "real scripts/release.sh with 10 GB free: stops non-zero BEFORE Step 1.55 (0 approval prompts, 0 cargo calls, 0 files deleted)"
else
    fail "real release.sh low-disk stop" "rc=$e2e_rc log=$(cat "$e2e_log") out=$(tail -20 "$work/e2e.out")"
fi

echo ""
echo "release-r3-preflight-and-ttl: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
