#!/usr/bin/env bash
# R3d: parallel Step 10.5 signing with --from-dir "$DIST_DIR" (no re-downloads).
#
# Run with: bash tests/packaging/release-step105-parallel.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d -t k2-r3d-105-test)"
trap 'rm -rf "$tmp"' EXIT

echo "== Static Step 10.5 parallel wiring =="
python3 -I - "$ROOT/scripts/release.sh" <<'PY' && pass "release.sh Step 10.5: --from-dir passed, evidence pre-registered for client path, 4 signers launched in parallel, killed on abort" || fail "Step 10.5 wiring"
import re, sys
s = open(sys.argv[1]).read()
assert 'ROOT_KEY_SIGN_ARGS+=(--from-dir "$DIST_DIR")' in s
ev = s.index('k2s_run evidence k2 "$VERSION" < "$_k2_ev_bundle"')
par = s.index('_rt_start 10.5:parallel')
d = s.index('bash "$PROJECT_DIR/scripts/sign-daemon.sh" "${DAEMON_SIGN_ARGS[@]}" ) >"$_k2_s105_dir/daemon.log" 2>&1 &')
h = s.index('bash "$PROJECT_DIR/scripts/sign-root-helper.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"} ) >"$_k2_s105_dir/root-helper.log" 2>&1 &')
n = s.index('bash "$PROJECT_DIR/scripts/sign-k2-node.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"} ) >"$_k2_s105_dir/k2-node.log" 2>&1 &')
e = s.index('bash "$PROJECT_DIR/scripts/sign-app-engine.sh" "${VERSION}" ${ROOT_KEY_SIGN_ARGS[@]+"${ROOT_KEY_SIGN_ARGS[@]}"} ) >"$_k2_s105_dir/app-engine.log" 2>&1 &')
wd = s.index('wait "$_k2_s105_daemon_pid"')
end_par = s.index('_rt_end 10.5:parallel')
assert ev < par < d < h < n < e < wd < end_par, (ev, par, d, h, n, e, wd, end_par)
assert re.search(r'^k2_arch_gate_on_exit\(\) \{.*?k2_step105_kill \|\| true', s, re.M | re.S)
PY

echo "== The re-run commands Step 10.5 prints (S6) =="
python3 -I - "$ROOT/scripts/release.sh" "$tmp/rerun.sh" <<'PY'
import re, sys
s = open(sys.argv[1]).read()
m = re.search(r"^k2_root_key_rerun\(\) \{.*?^\}\n", s, re.S | re.M)
open(sys.argv[2], "w").write(m.group(0) if m else "k2_root_key_rerun() { echo 'release.sh has no k2_root_key_rerun'; }\n")
bad = [l for l in s.splitlines() if re.search(r'(re-run:|NOT SIGNED —) bash scripts/sign-(k2-node|root-helper|app-engine)\.sh \$\{VERSION\}"', l)]
open(sys.argv[2] + ".bad", "w").write("\n".join(bad))
PY
got="$(bash -c 'set -euo pipefail; VERSION=0.47.5 K2RN_MAC_X64=1; ROOT_KEY_SIGN_ARGS=(--verdict x86_64,aarch64 --from-dir "/tmp/dist dir"); source "$1"; k2_root_key_rerun sign-k2-node.sh' _ "$tmp/rerun.sh" 2>&1)"
if [ "$got" = "K2_NODE_MAC_X64=1 bash scripts/sign-k2-node.sh 0.47.5 --verdict x86_64,aarch64 --from-dir '/tmp/dist dir'" ]; then
    pass "k2-node's re-run keeps K2_NODE_MAC_X64 (the Intel Mac's .sig) and this run's --verdict / --from-dir"
else
    fail "k2-node re-run" "$got"
fi
got="$(bash -c 'set -euo pipefail; VERSION=0.47.5; ROOT_KEY_SIGN_ARGS=(); source "$1"; k2_root_key_rerun sign-root-helper.sh; echo; k2_root_key_rerun sign-k2-node.sh' _ "$tmp/rerun.sh" 2>&1)"
if [ "$got" = "$(printf 'bash scripts/sign-root-helper.sh 0.47.5\nK2_NODE_MAC_X64=0 bash scripts/sign-k2-node.sh 0.47.5')" ]; then
    pass "no arguments (set -u, bash 3.2): the plain commands"
else
    fail "plain re-run" "$got"
fi
if [ ! -s "$tmp/rerun.sh.bad" ]; then
    pass "no re-run line or summary line still prints a bare 'bash scripts/sign-*.sh \${VERSION}'"
else
    fail "bare re-run lines left" "$(cat "$tmp/rerun.sh.bad")"
fi

echo "== Behavioral --from-dir tests (sign-root-helper, sign-k2-node, sign-app-engine) =="
# Set up stub binaries and fake keypair matching a temp keys.rs.
stub="$tmp/stub"
dist="$tmp/dist"
keys="$tmp/keys"
mkdir -p "$stub" "$dist" "$keys"
PUB_B64="RWTESTPUBKEY1234567890"
printf 'untrusted comment: test key\n%s\n' "$PUB_B64" > "$keys/root-helper.pub"
printf 'secret\n' > "$keys/root-helper.key"
printf 'pub const RELEASE_KEYS: &[Key] = &[\n    Key { public_key_b64: "%s" },\n];\n' "$PUB_B64" > "$keys/keys.rs"

cat > "$stub/security" <<'EOF'
#!/bin/sh
echo "fake-pass"
EOF
cat > "$stub/codesign" <<'EOF'
#!/bin/sh
exit 0
EOF
cat > "$stub/minisign" <<'EOF'
#!/bin/sh
mode="" msg="" sig="" comment=""
while [ $# -gt 0 ]; do
    case "$1" in
        -S) mode=sign ;;
        -V) mode=verify ;;
        -m) msg="$2"; shift ;;
        -x) sig="$2"; shift ;;
        -t) comment="$2"; shift ;;
    esac
    shift
done
if [ "$mode" = sign ]; then
    printf 'untrusted comment: test\nSIG\ntrusted comment: %s\nSIG2\n' "$comment" > "$sig"
    exit 0
elif [ "$mode" = verify ]; then
    sed -n 's/^trusted comment: //p' "$sig"
    exit 0
fi
exit 1
EOF
cat > "$stub/gh" <<'EOF'
#!/bin/sh
echo "gh $*" >> "$GH_LOG"
case "$1 $2" in
    "release view")
        printf '%s\n' \
            k2-root-helper-linux-x86_64 k2-root-helper-linux-x86_64.sha256 \
            k2-root-helper-linux-aarch64 k2-root-helper-linux-aarch64.sha256 \
            k2-node-linux-x86_64 k2-node-linux-x86_64.sha256 \
            k2-node-linux-aarch64 k2-node-linux-aarch64.sha256 \
            k2-node-macos-aarch64 k2-node-macos-aarch64.sha256 \
            k2-app-engine-linux-x86_64 k2-app-engine-linux-x86_64.sha256 \
            k2-app-engine-linux-aarch64 k2-app-engine-linux-aarch64.sha256
        exit 0 ;;
    "release download")
        d=""
        pats=()
        while [ $# -gt 0 ]; do
            case "$1" in -D) d="$2"; shift ;; -p) pats+=("$2"); shift ;; esac
            shift
        done
        for p in "${pats[@]}"; do cp "$REMOTE_ASSETS_DIR/$p" "$d/$p"; done
        exit 0 ;;
    "release upload")
        exit 0 ;;
esac
exit 1
EOF
chmod +x "$stub"/*

# Helper to craft minimal valid ELF64 LE (x86_64=0x3e, aarch64=0xb7) or thin Mach-O arm64 binary with marker.
make_elf() {
    local path="$1" arch="$2" marker="$3"
    python3 -I - "$path" "$arch" "$marker" <<'PY'
import struct, sys
path, arch, marker = sys.argv[1], sys.argv[2], sys.argv[3].encode()
mach = 0x3e if arch == "x86_64" else 0xb7
hdr = b"\x7fELF\x02\x01\x01" + b"\x00"*9 + struct.pack("<HHI", 2, mach, 1) + b"\x00"*40
open(path, "wb").write(hdr + b"\x00" + marker + b"\x00")
PY
    (cd "$(dirname "$path")" && shasum -a 256 "$(basename "$path")" > "$(basename "$path").sha256")
}
make_macho_arm64() {
    local path="$1" marker="$2"
    python3 -I - "$path" "$marker" <<'PY'
import struct, sys
path, marker = sys.argv[1], sys.argv[2].encode()
# magic 0xFEEDFACF, cputype 0x0100000C (arm64), cpusubtype 0, filetype 2 (MH_EXECUTE)
hdr = b"\xcf\xfa\xed\xfe" + struct.pack("<III", 0x0100000C, 0, 2) + b"\x00"*16
open(path, "wb").write(hdr + b"\x00" + marker + b"\x00")
PY
    (cd "$(dirname "$path")" && shasum -a 256 "$(basename "$path")" > "$(basename "$path").sha256")
}

VER="0.46.99" # pre-0.47.0 so brand mark is empty, isolating --from-dir behavior
make_elf "$dist/k2-root-helper-linux-x86_64" x86_64 "K2_ROOT_HELPER_BUILD v=$VER proto=1 arch=x86_64;"
make_elf "$dist/k2-root-helper-linux-aarch64" aarch64 "K2_ROOT_HELPER_BUILD v=$VER proto=1 arch=aarch64;"
make_elf "$dist/k2-node-linux-x86_64" x86_64 "K2_NODE_BUILD v=$VER proto=1 os=linux arch=x86_64;"
make_elf "$dist/k2-node-linux-aarch64" aarch64 "K2_NODE_BUILD v=$VER proto=1 os=linux arch=aarch64;"
make_macho_arm64 "$dist/k2-node-macos-aarch64" "K2_NODE_BUILD v=$VER proto=1 os=macos arch=aarch64;"
make_elf "$dist/k2-app-engine-linux-x86_64" x86_64 "K2_APP_ENGINE_BUILD v=$VER proto=1 arch=x86_64;"
make_elf "$dist/k2-app-engine-linux-aarch64" aarch64 "K2_APP_ENGINE_BUILD v=$VER proto=1 arch=aarch64;"

run_signer() {
    local script="$1"; shift
    : > "$tmp/gh.log"
    PATH="$stub:$PATH" GH_LOG="$tmp/gh.log" REMOTE_ASSETS_DIR="$tmp/remote" \
        K2_ROOT_HELPER_KEY="$keys/root-helper.key" \
        K2_ROOT_HELPER_PUB="$keys/root-helper.pub" \
        K2_RELEASE_KEYS_RS="$keys/keys.rs" \
        K2_NODE_MAC_X64=0 \
        bash "$ROOT/scripts/$script" "$@"
}

for s in sign-root-helper.sh sign-k2-node.sh sign-app-engine.sh; do
    if out="$(run_signer "$s" "$VER" --from-dir "$dist" 2>&1)" \
        && ! grep -q '^gh release view' "$tmp/gh.log" \
        && ! grep -q '^gh release download' "$tmp/gh.log" \
        && [ "$(grep -c '^gh release upload' "$tmp/gh.log")" = 1 ]; then
        pass "$s --from-dir: zero gh view/download, single batched upload"
    else
        fail "$s --from-dir" "$out; gh=$(cat "$tmp/gh.log")"
    fi
done

# Mixed mode: remove aarch64 from $dist, put it in $tmp/remote; only aarch64 should be waited+downloaded.
mkdir -p "$tmp/remote"
mv "$dist/k2-app-engine-linux-aarch64" "$dist/k2-app-engine-linux-aarch64.sha256" "$tmp/remote/"
if out="$(run_signer sign-app-engine.sh "$VER" --from-dir "$dist" 2>&1)" \
    && grep -q "using staged k2-app-engine-linux-x86_64" <<<"$out" \
    && [ "$(grep -c '^gh release download' "$tmp/gh.log")" = 1 ] \
    && grep -q 'k2-app-engine-linux-aarch64' "$tmp/gh.log" \
    && ! grep -q 'gh release download.*x86_64' "$tmp/gh.log"; then
    pass "mixed --from-dir: x86_64 staged locally, only missing aarch64 downloaded from GitHub"
else
    fail "mixed --from-dir" "$out; gh=$(cat "$tmp/gh.log")"
fi

# Tampered local sha256 still fails loudly and uploads nothing.
echo "0000000000000000000000000000000000000000000000000000000000000000  k2-root-helper-linux-x86_64" > "$dist/k2-root-helper-linux-x86_64.sha256"
if out="$(run_signer sign-root-helper.sh "$VER" --from-dir "$dist" 2>&1)"; then
    fail "tampered local sha256 should fail" "$out"
elif grep -q "sha256 differs" <<<"$out" && ! grep -q '^gh release upload' "$tmp/gh.log"; then
    pass "tampered local sha256 in --from-dir fails loudly and uploads nothing"
else
    fail "tampered local sha256" "$out; gh=$(cat "$tmp/gh.log")"
fi

echo ""
echo "release-step105-parallel: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
