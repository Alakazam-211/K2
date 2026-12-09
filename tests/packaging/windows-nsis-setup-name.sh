#!/usr/bin/env bash
# scripts/windows-nsis-build.sh names the Windows setup from the brand
# (scripts/lib/release-names.sh, K5 readiness C8), run end to end on a
# fixture repo with ssh, scp and the two fetch scripts stubbed.
#
# Asserts:
#  - brand k2: the box's build command is exactly what it was (no
#    -SetupExe, so a tag whose build-nsis-release.ps1 predates it builds),
#    and K2_<v>_x64-setup.exe is fetched into dist-windows/ with its sums
#    (after the box is prepared with -Prepare; the signer's policy off);
#  - a K5 brand (brand/k5 with dev.k5.app): the command passes
#    -Brand k5 -SetupExe K5_<v>_x64-setup.exe (lane L7's k5-l7-windows), and
#    K5_<v>_x64-setup.exe is what comes back;
#  - a brand folder that isn't there stops it before anything reaches the box.
# Needs bun (the brand reader). Run with: bash tests/packaging/windows-nsis-setup-name.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
command -v bun >/dev/null || { echo "FAIL: bun is needed (release-names.sh reads the brand with it)" >&2; exit 1; }
work="$(mktemp -d -t k2-win-setup-name)"
work="$(cd "$work" && pwd -P)"
trap 'rm -rf "$work"' EXIT
V=1.2.3
src="$work/src"
stub="$work/stub"
export T_LOG="$work/log"
mkdir -p "$src/scripts/lib" "$src/brand" "$src/crates/k2-release-keys/src" "$src/src-tauri" "$stub" "$T_LOG"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
export GIT_CONFIG_NOSYSTEM=1 HOME="$work"

# ── Stubs: the box (ssh, scp) and the two fetch scripts ──
cat > "$stub/ssh" <<'EOF'
#!/bin/bash
# The last argument is the remote command.
for last; do :; done
printf '%s\n' "$last" >> "$T_LOG/ssh.log"
case "$last" in
    "echo ok") echo ok ;;
    *"rev-parse HEAD"*) cat "$T_LOG/commit" ;;
    powershell*) echo "build output"; echo ALL_OK ;;
esac
exit 0
EOF
cat > "$stub/scp" <<'EOF'
#!/bin/bash
# The last two arguments: from, to. From the box: write a setup there.
n=$#
from="${@:$((n - 1)):1}" to="${@:$n:1}"
printf '%s -> %s\n' "$from" "$to" >> "$T_LOG/scp.log"
case "$from" in
    *:*) printf 'setup bytes\n' > "$to" ;;
esac
exit 0
EOF
chmod +x "$stub"/*

# ── The fixture repo: the real script, the real brand reader ──
cp "$ROOT/scripts/windows-nsis-build.sh" "$src/scripts/"
cp "$ROOT/scripts/require-served-zones-build-env.sh" "$src/scripts/"
# The partner zone list a release build needs (0.46.20): a placeholder zone.
export VITE_K2_SERVED_ZONES=example.invalid
cp "$ROOT/scripts/lib/release-names.sh" "$src/scripts/lib/"
cp "$ROOT/scripts/release-exceptions.py" "$ROOT/scripts/release-exceptions.tsv" "$src/scripts/"
cp "$ROOT/scripts/brand-values.mjs" "$src/scripts/"
cp -R "$ROOT/brand/k2" "$ROOT/brand/k5" "$src/brand/"
cp "$ROOT/crates/k2-release-keys/src/lib.rs" "$src/crates/k2-release-keys/src/"
# The signer, asked whether Windows code signing is on (the Windows lane:
# windows-nsis-build.sh reads k2sign status's ac_enabled): off, so the build
# is the unsigned one and no broker starts (windows-nsis-build-flow.sh tests
# the signed path).
cat > "$src/scripts/lib/sign-updater.sh" <<'EOF'
k2u_k2sign() {
    case "$1" in
        status) printf '{"version": "%s", "ac_enabled": false, "session": null}\n' "$2" ;;
        *) echo "k2sign $* (not expected here)" >&2; return 1 ;;
    esac
}
EOF
cat > "$src/scripts/fetch-frpc.sh" <<'EOF'
#!/bin/bash
mkdir -p "$(dirname "$0")/../src-tauri/binaries"
printf 'frpc\n' > "$(dirname "$0")/../src-tauri/binaries/frpc-${FRPC_TARGET_TRIPLE}.exe"
EOF
cat > "$src/scripts/fetch-dfn3.sh" <<'EOF'
#!/bin/bash
d="$(dirname "$0")/../src-tauri/dfn3"
mkdir -p "$d"
for f in dfn3_ll.nnef.tar NOTICE LICENSE-MIT LICENSE-APACHE; do printf 'x\n' > "$d/$f"; done
EOF
chmod +x "$src/scripts/"*.sh
printf '{\n  "name": "k2",\n  "version": "%s"\n}\n' "$V" > "$src/package.json"
printf 'src-tauri/binaries/\nsrc-tauri/dfn3/\ndist-windows/\n' > "$src/.gitignore"
git -C "$src" init -q -b main .
git -C "$src" add -A
git -C "$src" commit -q -m fixture
git -C "$src" tag "v$V"
git -C "$src" rev-parse HEAD > "$T_LOG/commit"

# K5 is the repo's own brand/k5 (dev.k5.app): a copy outside brand/ would
# be a partner brand, and those set their own company.
grep -qx 'bundle_id = "dev.k5.app"' "$src/brand/k5/brand.toml" || { echo "FAIL: brand/k5 is not dev.k5.app" >&2; exit 1; }

# build <label> [env...]: run it; leaves the box's build command in $work/<label>.ps
build() {
    local label="$1"
    shift
    : > "$T_LOG/ssh.log"; : > "$T_LOG/scp.log"
    rm -rf "$src/dist-windows"
    set +e
    (cd "$src" && env PATH="$stub:$PATH" "$@" bash scripts/windows-nsis-build.sh "$V") > "$work/$label.out" 2>&1
    echo $? > "$work/$label.rc"
    set -e
    # The build command (the -Prepare call before it only stops an earlier
    # build and empties the signing folders).
    grep '^powershell' "$T_LOG/ssh.log" | grep -v -- ' -Prepare$' > "$work/$label.ps" || true
    grep -q '^powershell .*build-nsis-release.ps1 .* -Prepare$' "$T_LOG/ssh.log" && echo yes > "$work/$label.prepared" || echo no > "$work/$label.prepared"
}
OLD_CMD='powershell -NoProfile -ExecutionPolicy Bypass -File D:\src\K2\scripts\windows\build-nsis-release.ps1 -Version '"$V"' -Tree D:\src\K2 -Target D:\target -ServedZonesFile D:\tmp\k2-served-zones.txt'

echo "Brand k2:"
build k2
check_k2() {
    [ "$(cat "$work/k2.rc")" = 0 ] && [ "$(cat "$work/k2.ps")" = "$OLD_CMD" ] && [ "$(cat "$work/k2.prepared")" = yes ]
}
if check_k2; then pass "the box's build command is exactly today's (no -SetupExe)"; else fail "k2 build command" "rc=$(cat "$work/k2.rc"); $(cat "$work/k2.ps"); $(tail -5 "$work/k2.out")"; fi
if [ -s "$src/dist-windows/K2_${V}_x64-setup.exe" ] && grep -q "K2_${V}_x64-setup.exe" "$src/dist-windows/SHA256SUMS-windows-x86_64.txt" \
    && grep -qF "release/bundle/nsis/K2_${V}_x64-setup.exe" "$T_LOG/scp.log"; then
    pass "K2_${V}_x64-setup.exe comes back, with its sums line"
else
    fail "k2 setup fetched" "$(ls "$src/dist-windows" 2>&1); $(cat "$T_LOG/scp.log")"
fi

echo "A K5 brand (dev.k5.app):"
build k5 K2_BRAND_DIR="$src/brand/k5"
if [ "$(cat "$work/k5.rc")" = 0 ] && [ "$(cat "$work/k5.ps")" = "$OLD_CMD -Brand k5 -SetupExe K5_${V}_x64-setup.exe" ]; then
    pass "the build command passes -Brand k5 -SetupExe K5_${V}_x64-setup.exe"
else
    fail "k5 build command" "rc=$(cat "$work/k5.rc"); $(cat "$work/k5.ps"); $(tail -5 "$work/k5.out")"
fi
if [ -s "$src/dist-windows/K5_${V}_x64-setup.exe" ] && [ ! -e "$src/dist-windows/K2_${V}_x64-setup.exe" ] \
    && grep -qF "release/bundle/nsis/K5_${V}_x64-setup.exe" "$T_LOG/scp.log"; then
    pass "K5_${V}_x64-setup.exe is what comes back (no K2-named setup)"
else
    fail "k5 setup fetched" "$(ls "$src/dist-windows" 2>&1); $(cat "$T_LOG/scp.log")"
fi

echo "A brand folder that isn't there:"
build none K2_BRAND_DIR="$work/no-such-brand"
if [ "$(cat "$work/none.rc")" != 0 ] && grep -q "can't be read" "$work/none.out" && [ ! -s "$T_LOG/ssh.log" ] && [ ! -s "$T_LOG/scp.log" ]; then
    pass "refused before anything reaches the box"
else
    fail "missing brand" "rc=$(cat "$work/none.rc"); $(tail -5 "$work/none.out"); ssh: $(cat "$T_LOG/ssh.log")"
fi

echo ""
echo "windows-nsis-setup-name: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
