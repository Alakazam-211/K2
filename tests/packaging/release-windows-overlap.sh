#!/usr/bin/env bash
# R2: Windows NSIS on AX41 started in background at Step 1.6c (after
# synchronous dfn3 + Windows frpc pre-fetch) and collected at Step 9.5,
# keeping exactly one AX41 builder.
#
# Run with: bash tests/packaging/release-windows-overlap.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d -t k2-r2-win-test)"
trap 'rm -rf "$tmp"' EXIT

echo "== Static ordering & pin parity =="
python3 -I - "$REL" "$ROOT/scripts/fetch-frpc.sh" "$ROOT/scripts/k2sign/policy" <<'PY' && pass "release.sh order and Windows frpc pin match scripts/k2sign/policy" || fail "static order / pin"
import re, sys
rel = open(sys.argv[1]).read()
frpc = open(sys.argv[2]).read()
pol = open(sys.argv[3]).read()

def at(needle):
    assert rel.count(needle) == 1, (needle, rel.count(needle))
    return rel.index(needle)

approve = at('k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1')
bump = at('echo "Step 1: Bumping version to ${VERSION}..."')
shadow = re.search(r'^k2_shadow_start$', rel, re.M).start()
win_start = re.search(r'^k2_windows_bg_start$', rel, re.M).start()
mac_build = re.search(r'^k2_build_mac_binaries ', rel, re.M).start()
gh_rel = re.search(r'^gh release create ', rel, re.M).start()
win_wait = at('    k2_windows_bg_wait')
sign_only = at('bash "$PROJECT_DIR/scripts/windows-patch-latest-json.sh" "$VERSION" "$WIN_SETUP" --sign-only')
win_up = at('gh release upload "$TAG" "${WIN_SETUP}#Windows installer (Beta, x64)" \\')
from_signed = at('bash "$PROJECT_DIR/scripts/windows-patch-latest-json.sh" "$VERSION" "$WIN_SETUP" --from-signed')

assert approve < bump < shadow < win_start < mac_build < gh_rel < win_wait < sign_only < win_up < from_signed, (
    approve, bump, shadow, win_start, mac_build, gh_rel, win_wait, sign_only, win_up, from_signed
)

# Inside k2_arch_gate_on_exit (0.47.6: INT/TERM masked first, then this
# Mac's processes, then what needs the network such as the Windows stop).
m = re.search(r'^k2_arch_gate_on_exit\(\) \{\n    local rc=\$\?\n(.*?)^\}\n', rel, re.M | re.S)
assert m, "no k2_arch_gate_on_exit"
body = m.group(1)
assert "    trap '' INT TERM\n" in body and body.index("trap '' INT TERM") < body.index("k2_standalone_macos_daemon_kill || true"), "INT/TERM not masked first"
assert "    k2_windows_bg_kill || true\n" in body, "k2_windows_bg_kill missing in EXIT trap"

# Pin parity: fetch-frpc.sh FRP_VERSION + FRP_WINDOWS_AMD64_FRPC_SHA256 == policy ac.pinned.frpc.
m_ver = re.search(r'^FRP_VERSION="([^"]+)"$', frpc, re.M)
m_frpc = re.search(r'^FRP_WINDOWS_AMD64_FRPC_SHA256="([0-9a-f]{64})"$', frpc, re.M)
m_pol = re.search(r'^ac\.pinned\.frpc\s*=\s*([^:\s]+):([0-9a-f]{64})\s*$', pol, re.M)
assert m_ver and m_frpc and m_pol and m_ver.group(1) == m_pol.group(1) and m_frpc.group(1) == m_pol.group(2), (m_ver, m_frpc, m_pol)
PY

# Extract exact Windows bg helpers from release.sh.
awk '/^# ── Windows NSIS on AX41 in background/{on=1} /^# EXIT trap:/{if (on) exit} on{print}' "$REL" > "$tmp/win-lib.sh"
bash -n "$tmp/win-lib.sh" && pass "extracted Windows lifecycle helpers parse cleanly" || fail "bash -n win-lib.sh"

# Build a scratch git repo with stub scripts.
repo="$tmp/repo"
mkdir -p "$repo/scripts"
printf '{"version":"0.47.4"}\n' > "$repo/package.json"
cat > "$repo/scripts/fetch-dfn3.sh" <<'EOF'
#!/bin/sh
echo "fetch-dfn3" >> "$T_EVENTS"
EOF
cat > "$repo/scripts/fetch-frpc.sh" <<'EOF'
#!/bin/sh
echo "fetch-frpc ${FRPC_TARGET_TRIPLE:-default}" >> "$T_EVENTS"
EOF
cat > "$repo/scripts/windows-nsis-build.sh" <<'EOF'
#!/bin/sh
if [ "$1" = --stop ]; then echo "windows-stop $2" >> "$T_EVENTS"; exit 0; fi
echo "windows-start ref=${K2_WINDOWS_REF:-none} ver=$1" >> "$T_EVENTS"
sleep "${T_WIN_SLEEP:-0}"
mkdir -p "$PROJECT_DIR/dist-windows"
printf 'installer %s\n' "$1" > "$PROJECT_DIR/dist-windows/$K2RN_SETUP_EXE"
printf 'sum  %s\n' "$K2RN_SETUP_EXE" > "$PROJECT_DIR/dist-windows/SHA256SUMS-windows-x86_64.txt"
echo "windows-done" >> "$T_EVENTS"
EOF
chmod +x "$repo/scripts/"*.sh
git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
git -C "$repo" add -A
git -C "$repo" commit -qm "base"

run_win() {
    local code="$1"; shift
    (
        set -euo pipefail
        cd "$repo"
        export PROJECT_DIR="$repo" VERSION="0.47.4" TAG="v0.47.4" K2RN_BRAND_ID="k5" K2RN_SETUP_EXE="K5_0.47.4_x64-setup.exe"
        export T_EVENTS="$tmp/events"
        : > "$T_EVENTS"
        if [ $# -gt 0 ]; then export "$@"; fi
        k2dry_on() { [ "${K2_RELEASE_DRY:-0}" = 1 ]; }
        k2_kill_tree() { kill "$1" 2>/dev/null || true; }
        cargo() { echo "cargo $*" >> "$T_EVENTS"; }
        k2_release_preview_commit() { git rev-parse HEAD; }
        # shellcheck disable=SC1090
        source "$tmp/win-lib.sh"
        eval "$code"
    )
}

echo "== Behavioral lifecycle tests =="
# 1. Happy path (even when K2_SHADOW_COMMIT is empty, e.g. deferred Linux): pre-fetch before AX41, single builder, meta written.
if out="$(run_win 'k2_windows_bg_start; k2_windows_bg_wait' 2>&1)" \
    && [ "$(grep -c '^windows-start ' "$tmp/events")" = 1 ] \
    && [ "$(head -n 3 "$tmp/events" | tr '\n' '|')" = "cargo update --workspace --offline|fetch-dfn3|fetch-frpc x86_64-pc-windows-msvc|" ] \
    && [ -f "$repo/dist-windows/.built-0.47.4.meta" ]; then
    pass "Step 1.6c pre-fetches dfn3 + Windows frpc synchronously before launching exactly one AX41 builder; Step 9.5 reaps and writes meta"
else
    fail "happy path" "$out; events=$(cat "$tmp/events")"
fi

# 2. K2_RELEASE_RESUME reuse: matching meta reuses finished setup without invoking AX41 twice.
if out="$(run_win 'k2_windows_reuse_check' 2>&1)" \
    && grep -q "Reusing finished Windows NSIS setup" <<<"$out" \
    && [ ! -s "$tmp/events" ]; then
    pass "K2_RELEASE_RESUME reuses finished matching installer without invoking AX41 a second time"
else
    fail "resume reuse" "$out"
fi

# 3. Tampered/changed installer invalidates reuse check.
printf 'different bytes\n' > "$repo/dist-windows/K5_0.47.4_x64-setup.exe"
if run_win 'k2_windows_reuse_check' >/dev/null 2>&1; then
    fail "changed installer should invalidate reuse"
else
    pass "changed installer sha256 invalidates reuse check"
fi

# 4. Tree mismatch between 1.6c preview commit and Step 8.9 HEAD refuses upload without spawning a second builder.
if out="$(run_win '
    k2_windows_bg_start
    K2_WIN_BUILD_TREE="0000000000000000000000000000000000000000"
    k2_windows_bg_wait
' 2>&1)"; then
    fail "tree mismatch should return non-zero" "$out"
elif grep -q "refusing to upload (not spawning a second AX41 build)" <<<"$out" \
    && [ "$(grep -c '^windows-start ' "$tmp/events")" = 1 ]; then
    pass "tree mismatch between 1.6c and 8.9 refuses upload and never spawns a second AX41 builder"
else
    fail "tree mismatch message" "$out"
fi

# 5. Early exit kills background builder cleanly (dry-run skips remote SSH).
if out="$(run_win '
    k2_windows_bg_start
    pid="$K2_WIN_BG_PID"
    k2_windows_bg_kill
    ! kill -0 "$pid" 2>/dev/null
' T_WIN_SLEEP=30 K2_RELEASE_DRY=1 2>&1)"; then
    pass "k2_windows_bg_kill terminates an in-flight background Windows build cleanly"
else
    fail "bg kill" "$out"
fi

# 5b. A real (not dry) abort stops the box's build through the build
# script's own --stop (its K2_WINDOWS_REMOTE_DIR / target; -Prepare), never
# an ssh of its own with another path. ssh here is a stand-in that logs.
mkdir -p "$tmp/no-ssh"
printf '#!/bin/sh\necho "ssh $*" >> "$T_EVENTS"\n' > "$tmp/no-ssh/ssh"; chmod +x "$tmp/no-ssh/ssh"
if out="$(run_win '
    k2_windows_bg_start
    k2_windows_bg_kill
' T_WIN_SLEEP=30 PATH="$tmp/no-ssh:$PATH" 2>&1)" \
    && grep -qx "windows-stop 0.47.4" "$tmp/events" && ! grep -q "^ssh " "$tmp/events"; then
    pass "an abort stops the box's build with windows-nsis-build.sh --stop <version> (the build's own remote dir and target)"
else
    fail "bg kill stops the box" "$out; events=$(cat "$tmp/events")"
fi

# 6. K2_SKIP_WINDOWS_NSIS=1 skips pre-fetch and AX41 completely.
if out="$(run_win 'k2_windows_bg_start; [ "$K2_WIN_BG_STARTED" = 0 ]' K2_SKIP_WINDOWS_NSIS=1 2>&1)" \
    && [ ! -s "$tmp/events" ]; then
    pass "K2_SKIP_WINDOWS_NSIS=1 runs neither pre-fetch nor AX41"
else
    fail "skip windows" "$out; events=$(cat "$tmp/events")"
fi

# 7. A run that stops after its Windows build finished (before Step 9.5)
# leaves a meta for that build's tree; the K2_RELEASE_RESUME run's Step
# 1.6c reuses it and never asks the box for a second build.
rm -rf "$repo/dist-windows"
if out="$(run_win 'k2_windows_bg_start; wait "$K2_WIN_BG_PID"' 2>&1)" && [ -f "$repo/dist-windows/.built-0.47.4.meta" ] \
    && grep -qx "tree=$(git -C "$repo" rev-parse 'HEAD^{tree}')" "$repo/dist-windows/.built-0.47.4.meta"; then
    pass "a finished background Windows build records its tree at once (not only at Step 9.5)"
else
    fail "meta at build end" "$out; $(cat "$repo/dist-windows/.built-0.47.4.meta" 2>&1)"
fi
if out="$(run_win 'k2_windows_bg_start; k2_windows_bg_wait' K2_RELEASE_RESUME=6 2>&1)" \
    && ! grep -q '^windows-start ' "$tmp/events" && grep -q "Reusing finished Windows NSIS setup" <<<"$out"; then
    pass "K2_RELEASE_RESUME=6: Step 1.6c reuses the finished setup of the same tree (no second build on the Windows box); Step 9.5 takes it"
else
    fail "resume reuse at 1.6c" "$out; events=$(cat "$tmp/events")"
fi
git -C "$repo" commit -q --allow-empty -m "a fix" && printf 'x\n' > "$repo/fix.txt" && git -C "$repo" add fix.txt && git -C "$repo" commit -qm fix
if out="$(run_win 'k2_windows_bg_start; k2_windows_bg_wait' K2_RELEASE_RESUME=6 2>&1)" \
    && [ "$(grep -c '^windows-start ' "$tmp/events")" = 1 ]; then
    pass "K2_RELEASE_RESUME on another tree: built once again, the old setup not reused"
else
    fail "resume other tree" "$out; events=$(cat "$tmp/events")"
fi

echo "== fetch-frpc.sh Windows short-circuit =="
# Verify stage_windows_from_github short-circuits without curl/unzip when pinned binary already exists.
stub_bin="$tmp/stub-bin"
mkdir -p "$stub_bin" "$tmp/frp-repo/src-tauri/binaries" "$tmp/frp-repo/scripts"
cp "$ROOT/scripts/fetch-frpc.sh" "$tmp/frp-repo/scripts/"
for t in curl unzip; do
    printf '#!/bin/sh\necho "FORBIDDEN %s $*" >&2\nexit 99\n' "$t" > "$stub_bin/$t"
    chmod +x "$stub_bin/$t"
done
# Test with a tiny pin override copy so we don't need the 16 MB frpc.exe blob in the test.
sed 's/^FRP_WINDOWS_AMD64_FRPC_SHA256=.*/FRP_WINDOWS_AMD64_FRPC_SHA256="'"$(printf 'fake-win-frpc' | shasum -a 256 | awk '{print $1}')"'"/' \
    "$ROOT/scripts/fetch-frpc.sh" > "$tmp/frp-repo/scripts/fetch-frpc.sh"
chmod +x "$tmp/frp-repo/scripts/fetch-frpc.sh"
printf 'fake-win-frpc' > "$tmp/frp-repo/src-tauri/binaries/frpc-x86_64-pc-windows-msvc.exe"
if out="$(PATH="$stub_bin:$PATH" FRPC_TARGET_TRIPLE=x86_64-pc-windows-msvc bash "$tmp/frp-repo/scripts/fetch-frpc.sh" 2>&1)" \
    && grep -q "already staged from frp v.* windows_amd64 (pinned sha256)" <<<"$out"; then
    pass "fetch-frpc.sh Windows short-circuits on matching pinned sha256 without curl or unzip"
else
    fail "fetch-frpc short-circuit" "$out"
fi

echo ""
echo "release-windows-overlap: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
