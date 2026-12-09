#!/usr/bin/env bash
# Intel Mac unsigned build offload to macOS K2 Compute (k2n1-m4, 12 GB cap).
# Covers:
#   - static wiring (Step 1.6c, EXIT cancel, Step 7.2 collect/fallback, no signing keys)
#   - argv parity with Linux compute-release.sh (--workspace, --secret <vault>=BUILD_*
#     for Gmail ID, Gmail secret, Microsoft ID separately, --secret <vault>=VITE_K2_SERVED_ZONES
#     + --env BUILD_SERVED_ZONES_SHA256 with ZERO plain zone list in argv)
#   - signed receipt verification (`k2 compute fetch` + `k2 compute receipt`),
#     tamper/unverified/dirty refusal, cancel, and dry-run skip.
#
# Run with: bash tests/packaging/release-intel-compute.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
unset VITE_K2_SERVED_ZONES
tmp="$(mktemp -d -t k2-intel-compute-test)"
trap 'rm -rf "$tmp"' EXIT

echo "== Static wiring & no-signing-keys check =="
python3 -I - "$ROOT/scripts/release.sh" "$ROOT/scripts/lib/release-mac.sh" \
    "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" "$ROOT/scripts/lib/release-intel-compute.sh" <<'PY' \
    && pass "wiring: Step 1.6c submits after Step 0.5, EXIT cancels, Step 7.2 collects + falls back, no signing keys or plain zones" \
    || fail "static wiring"
import re, sys
rel, rmac, worker, ic = [open(p).read() for p in sys.argv[1:5]]

win_start = re.search(r'^k2_windows_bg_start$', rel, re.M).start()
ic_start = re.search(r'^k2_intel_compute_start$', rel, re.M).start()
mac_build = re.search(r'^k2_build_mac_binaries ', rel, re.M).start()
assert win_start < ic_start < mac_build, (win_start, ic_start, mac_build)
assert re.search(r'^k2_arch_gate_on_exit\(\) \{.*?k2_intel_compute_cancel \|\| true', rel, re.M | re.S)
assert 'k2_intel_compute_collect "$app"' in rmac

# Worker script must never sign or notarize, must unset signing env vars,
# must map all 3 OAuth BUILD_* vars + require_mail_oauth_build_env, and must
# verify BUILD_SERVED_ZONES_SHA256 against vault VITE_K2_SERVED_ZONES.
assert 'unset APPLE_SIGNING_IDENTITY APPLE_TEAM_ID ASC_API_KEY_P8 ASC_API_KEY_ID ASC_API_ISSUER' in worker
assert 'codesign ' not in worker and 'notarytool' not in worker and 'k2sign' not in worker
assert 'for v in GMAIL_CLIENT_ID GMAIL_CLIENT_SECRET MICROSOFT_CLIENT_ID; do' in worker
assert 'require_mail_oauth_build_env' in worker
assert 'BUILD_SERVED_ZONES_SHA256' in worker
assert 'BUILD_VITE_SERVED_ZONES' not in worker and 'BUILD_VITE_SERVED_ZONES' not in ic
assert 'compute artifacts' not in ic
PY

echo "== Behavioral argv parity, receipt verify, tamper refusal & cancel =="
repo="$tmp/repo"
mkdir -p "$repo/src" "$repo/brand/k5" "$tmp/stub" "$tmp/fake-art/dist-intel-unsigned" "$tmp/pkg/K5.app/Contents/MacOS"
printf 'k5-intel-bin\n' > "$tmp/pkg/K5.app/Contents/MacOS/k2"
COPYFILE_DISABLE=1 tar -czf "$tmp/fake-art/dist-intel-unsigned/K5.app.tar.gz" -C "$tmp/pkg" K5.app
GOOD_SHA="$(shasum -a 256 "$tmp/fake-art/dist-intel-unsigned/K5.app.tar.gz" | awk '{print $1}')"
printf '%s  K5.app.tar.gz\n' "$GOOD_SHA" > "$tmp/fake-art/dist-intel-unsigned/SHA256SUMS.txt"

git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
printf 'x\n' > "$repo/src/f.txt"
printf 'id = "k5"\n' > "$repo/brand/k5/brand.toml"
git -C "$repo" add -A
git -C "$repo" commit -qm "base"
BASE="$(git -C "$repo" rev-parse HEAD)"
BASE_TREE="$(git -C "$repo" rev-parse "${BASE}^{tree}")"
BRAND_TREE="$(git -C "$repo" rev-parse "${BASE}:brand/k5")"

cat > "$tmp/stub/k2" <<'EOF'
#!/usr/bin/env bash
python3 -I -c 'import json,sys; print(json.dumps(sys.argv[1:]))' "$@" >> "$K2_ARGV_LOG"
echo "k2 $*" >> "$K2_LOG"
case "$1 $2" in
    "compute run")
        echo '{"job": "j-intel-123"}'
        exit 0 ;;
    "compute wait")
        exit "${STUB_WAIT_RC:-0}" ;;
    "compute fetch")
        out=""
        while [ $# -gt 0 ]; do [ "$1" = --out ] && out="$2"; shift; done
        cp -R "$FAKE_ART/dist-intel-unsigned" "$out/"
        echo '{"files": [{"name": "dist-intel-unsigned/K5.app.tar.gz"}]}'
        exit 0 ;;
    "compute receipt")
        python3 -I - <<'PY'
import json, os
verified = os.environ.get("STUB_UNVERIFIED", "0") != "1"
commit = os.environ.get("STUB_RCPT_COMMIT", os.environ["BASE"])
tree = os.environ.get("STUB_RCPT_TREE", os.environ["BASE_TREE"])
dirty = "deadbeef" if os.environ.get("STUB_DIRTY", "0") == "1" else None
if os.environ.get("STUB_BAD_RECEIPT", "0") == "1":
    arts = [{"name": "dist-intel-unsigned/K5.app.tar.gz", "sha256": "0" * 64}]
elif os.environ.get("STUB_NO_RECEIPT", "0") == "1":
    arts = []
else:
    arts = [{"name": "dist-intel-unsigned/K5.app.tar.gz", "sha256": os.environ["GOOD_SHA"]}]
src = {"commit": commit, "tree": tree}
if dirty:
    src["dirty_sha256"] = dirty
print(json.dumps({
    "verified": verified,
    "receipt": {
        "state": "done",
        "exit": {"code": 0},
        "src": src,
        "artifacts": arts,
    },
}))
PY
        exit 0 ;;
    "compute cancel")
        exit 0 ;;
esac
exit 1
EOF
chmod +x "$tmp/stub/k2"

run_ic() {
    local code="$1"; shift
    : > "$tmp/k2.log"
    : > "$tmp/k2.argv.jsonl"
    (
        set -euo pipefail
        cd "$repo"
        export PROJECT_DIR="$repo" VERSION="0.47.4" K2RN_MAC_X64=1 K2RN_APP="K5.app" K2_BRAND_DIR="brand/k5"
        export K2_SHADOW_COMMIT="$BASE" K2_COMPUTE_WORKSPACE="k2-rel-ws"
        export K2_MICROSOFT_CLIENT_ID="ms-real-id"
        export VITE_K2_SERVED_ZONES="partner-alpha.example,partner-beta.example"
        export K2_BIN="$tmp/stub/k2" K2_LOG="$tmp/k2.log" K2_ARGV_LOG="$tmp/k2.argv.jsonl"
        export FAKE_ART="$tmp/fake-art" GOOD_SHA="$GOOD_SHA" BASE="$BASE" BASE_TREE="$BASE_TREE"
        if [ $# -gt 0 ]; then export "$@"; fi
        k2dry_on() { [ "${K2_RELEASE_DRY:-0}" = 1 ]; }
        # shellcheck source=scripts/lib/release-intel-compute.sh
        source "$ROOT/scripts/lib/release-intel-compute.sh"
        eval "$code"
    )
}

ZONES_SHA="$(VITE_K2_SERVED_ZONES="partner-alpha.example,partner-beta.example" python3 -I -c 'import hashlib,os; print(hashlib.sha256(os.environ["VITE_K2_SERVED_ZONES"].encode()).hexdigest())')"

# 1. Exact argv parity with Linux compute-release.sh + verified collect + unpack.
if out="$(run_ic 'k2_intel_compute_start; k2_intel_compute_collect "target/x86_64-apple-darwin/release/bundle/macos/K5.app"' 2>&1)" \
    && python3 -I - "$tmp/k2.argv.jsonl" "$BASE" "$BASE_TREE" "$BRAND_TREE" "$ZONES_SHA" <<'PY'
import json, sys
lines = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
base, base_tree, brand_tree, zones_sha = sys.argv[2:6]
run_argv = lines[0]
assert run_argv[:2] == ["compute", "run"], run_argv

def pairs(argv, flag):
    return [argv[i + 1] for i, a in enumerate(argv[:-1]) if a == flag]

# Workspace passed identically to compute-release.sh.
assert pairs(run_argv, "--workspace") == ["k2-rel-ws"], run_argv

# Secrets in exact Linux form: <vault_name>=<BUILD_ env name>, one per secret.
secrets = pairs(run_argv, "--secret")
assert secrets == [
    "K2_GMAIL_CLIENT_ID=BUILD_GMAIL_CLIENT_ID",
    "K2_GMAIL_CLIENT_SECRET=BUILD_GMAIL_CLIENT_SECRET",
    "K2_MICROSOFT_CLIENT_ID=BUILD_MICROSOFT_CLIENT_ID",
    "K2_SERVED_ZONES=VITE_K2_SERVED_ZONES",
], secrets

# Brand + zones hash in --env; NO plain zone list anywhere in argv!
envs = pairs(run_argv, "--env")
assert f"BUILD_COMMIT={base}" in envs, envs
assert f"BUILD_TREE={base_tree}" in envs, envs
assert "BUILD_BRAND_DIR=brand/k5" in envs, envs
assert f"BUILD_BRAND_TREE={brand_tree}" in envs, envs
assert f"BUILD_SERVED_ZONES_SHA256={zones_sha}" in envs, envs
joined = " ".join(run_argv)
assert "partner-alpha.example" not in joined and "partner-beta.example" not in joined, joined
assert "BUILD_VITE_SERVED_ZONES" not in joined, joined

# Placement & artifact glob.
assert "--os" in run_argv and "macos" in run_argv
assert pairs(run_argv, "--cpus") == ["7"]
assert pairs(run_argv, "--mem") == ["12G"]
assert pairs(run_argv, "--artifact") == ["dist-intel-unsigned/*"]

# Subsequent calls use `compute wait`, `compute fetch`, `compute receipt`.
cmds = [l[:2] for l in lines[1:]]
assert cmds == [["compute", "wait"], ["compute", "fetch"], ["compute", "receipt"]], cmds
PY
    [ -f "$repo/target/x86_64-apple-darwin/release/bundle/macos/K5.app/Contents/MacOS/k2" ]; then
    pass "argv matches Linux compute-release.sh (--workspace, 3 OAuth --secret <vault>=BUILD_*, zones --secret + sha256, zero plain zones) + verified fetch/receipt/unpack"
else
    fail "happy path / argv parity" "$out; log=$(cat "$tmp/k2.log")"
fi

# 2. Custom vault names (K2_COMPUTE_OAUTH_SECRETS + K2_COMPUTE_SERVED_ZONES_SECRET) map 1:1.
if out="$(run_ic 'k2_intel_compute_start' \
    K2_COMPUTE_OAUTH_SECRETS="vault_gid,vault_gsec,vault_msid" \
    K2_COMPUTE_SERVED_ZONES_SECRET="vault_zones" 2>&1)" \
    && python3 -I - "$tmp/k2.argv.jsonl" <<'PY'
import json, sys
run_argv = json.loads(open(sys.argv[1]).readline())
secrets = [run_argv[i + 1] for i, a in enumerate(run_argv[:-1]) if a == "--secret"]
assert secrets == [
    "vault_gid=BUILD_GMAIL_CLIENT_ID",
    "vault_gsec=BUILD_GMAIL_CLIENT_SECRET",
    "vault_msid=BUILD_MICROSOFT_CLIENT_ID",
    "vault_zones=VITE_K2_SERVED_ZONES",
], secrets
PY
then
    pass "custom K2_COMPUTE_OAUTH_SECRETS and K2_COMPUTE_SERVED_ZONES_SECRET map <vault>=<env> separately"
else
    fail "custom secret names" "$out; log=$(cat "$tmp/k2.log")"
fi

# 3. Receipt sha256 mismatch refuses fail-closed (returns 1 -> Step 7.2 falls back to local build).
if out="$(run_ic 'k2_intel_compute_start; k2_intel_compute_collect "target/x86_64-apple-darwin/release/bundle/macos/K5.app"' STUB_BAD_RECEIPT=1 2>&1)"; then
    fail "receipt mismatch should return non-zero" "$out"
elif grep -q "receipt verification failed" <<<"$out"; then
    pass "receipt sha256 mismatch refused fail-closed (triggers local fallback)"
else
    fail "receipt mismatch msg" "$out"
fi

# 4. Unverified or dirty signed receipt refuses fail-closed.
if out="$(run_ic 'k2_intel_compute_start; k2_intel_compute_collect "target/x86_64-apple-darwin/release/bundle/macos/K5.app"' STUB_UNVERIFIED=1 2>&1)"; then
    fail "unverified receipt should return non-zero" "$out"
elif grep -q "not verified by controller" <<<"$out"; then
    pass "unverified receipt refused fail-closed"
else
    fail "unverified receipt msg" "$out"
fi

if out="$(run_ic 'k2_intel_compute_start; k2_intel_compute_collect "target/x86_64-apple-darwin/release/bundle/macos/K5.app"' STUB_DIRTY=1 2>&1)"; then
    fail "dirty receipt should return non-zero" "$out"
elif grep -q "uncommitted changes" <<<"$out"; then
    pass "dirty receipt refused fail-closed"
else
    fail "dirty receipt msg" "$out"
fi

# 5. Missing artifact sha256 in receipt refuses fail-closed.
if out="$(run_ic 'k2_intel_compute_start; k2_intel_compute_collect "target/x86_64-apple-darwin/release/bundle/macos/K5.app"' STUB_NO_RECEIPT=1 2>&1)"; then
    fail "missing receipt sha should return non-zero" "$out"
elif grep -q "signed receipt lists no sha256" <<<"$out"; then
    pass "missing receipt sha256 refused fail-closed"
else
    fail "missing receipt msg" "$out"
fi

# 6. Abort cancels in-flight compute job with --force.
if out="$(run_ic 'k2_intel_compute_start; k2_intel_compute_cancel' 2>&1)" \
    && grep -qx "k2 compute cancel j-intel-123 --force" "$tmp/k2.log"; then
    pass "k2_intel_compute_cancel cancels in-flight compute job on abort"
else
    fail "cancel" "$out; log=$(cat "$tmp/k2.log")"
fi

# 7. Dry-run skips submit completely.
if out="$(run_ic 'k2_intel_compute_start; [ -z "$K2_INTEL_COMPUTE_JOB" ]' K2_RELEASE_DRY=1 2>&1)" \
    && [ ! -s "$tmp/k2.log" ]; then
    pass "dry-run skips compute submit cleanly"
else
    fail "dry-run skip" "$out"
fi

bash -n "$ROOT/scripts/ci/build-macos-intel-unsigned.sh" "$ROOT/scripts/lib/release-intel-compute.sh" \
    && pass "bash -n scripts" || fail "bash -n"

echo ""
echo "release-intel-compute: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
