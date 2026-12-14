#!/usr/bin/env bash
# R1: parallel k5-cli build with own CARGO_TARGET_DIR (Mac & Linux) +
# fail-closed SHA-256 verified cache in scripts/ci/cross-toolchain.sh.
#
# Run with: bash tests/packaging/release-r1-parallel-k5cli.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d -t k2-r1-test)"
trap 'rm -rf "$tmp"' EXIT

echo "== Linux build-linux-bins.sh parallel k5-cli wiring =="
python3 -I - "$ROOT/scripts/ci/build-linux-bins.sh" <<'PY' && pass "build-linux-bins.sh: k5-cli runs in background with own TARGET_DIR/k5-cli, isolated zig cache, waited before cp" || fail "build-linux-bins.sh wiring"
import sys
s = open(sys.argv[1]).read()
assert 'K5_TARGET_DIR="$TARGET_DIR/k5-cli"' in s, "k5-cli must live under $TARGET_DIR so k2_repro_build_env remaps it"
assert 'K5_REL="$K5_TARGET_DIR/$TRIPLE/release"' in s
assert 'export CARGO_TARGET_DIR="$K5_TARGET_DIR"' in s
assert 'export ZIG_GLOBAL_CACHE_DIR="${ZIG_GLOBAL_CACHE_DIR}-k5-cli"' in s
assert 'export XDG_CACHE_HOME="${TMPDIR:-/tmp}/k2-zigbuild-cache-k5-cli"' in s
assert 'trap _k5_cleanup EXIT' in s
bg_start = s.index('K5_PID=$!')
ptyd = s.index('k2_ptyd_build_for_embed "$TRIPLE"')
daemon = s.index('cargo build --release --target "$TRIPLE" --bin k2-daemon --bin k2-node')
wait_k5 = s.index('wait "$K5_PID"')
cp_k5 = s.index('cp "$K5_REL/k5-cli" "$OUT/$K5CLI"')
assert bg_start < ptyd < daemon < wait_k5 < cp_k5, (bg_start, ptyd, daemon, wait_k5, cp_k5)
PY

echo "== Arch PKGBUILD separate foreground calls + parallel k5-cli wiring =="
python3 -I - "$ROOT/packaging/arch/PKGBUILD" <<'PY' && pass "packaging/arch/PKGBUILD: separate embedded helpers, k2-daemon, and k2-node + parallel k5-cli in CARGO_TARGET_DIR/k5-cli" || fail "PKGBUILD wiring"
import re, sys
s = open(sys.argv[1]).read()
assert 'k2_embed_helpers_build_for_embed' not in s, "embedded helpers must stay separate cargo calls"
assert 'k5_target="${CARGO_TARGET_DIR}/k5-cli"' in s
assert 'export CARGO_TARGET_DIR="${k5_target}"' in s
assert 'cargo build --release -p k5-cli --bin k5-cli' in s
tauri = s.index('bunx tauri build --no-bundle')
bg = s.index('k5_pid=$!')
ptyd = s.index('k2_ptyd_build_for_embed')
export_h = s.index('k2_export_build_for_embed')
deskd = s.index('k2_deskd_build_for_embed')
daemon = s.index('cargo build --release -p k2-daemon --bin k2-daemon')
node = s.index('cargo build --release -p k2-node --bin k2-node')
wt = s.index('wait "${k5_pid}"')
cp = s.index('cp "${k5_target}/release/k5-cli" "${CARGO_TARGET_DIR}/release/k5-cli"')
assert tauri < bg < ptyd < export_h < deskd < daemon < node < wt < cp, (
    tauri, bg, ptyd, export_h, deskd, daemon, node, wt, cp
)
# Ensure no two shipped binaries share a cargo build invocation in PKGBUILD.
joined = re.sub(r'\\\n\s*', ' ', s)
isolated = ("k2-ptyd", "k2-export", "k2-deskd", "k2-daemon", "k2-node", "k5-cli")
for line in joined.splitlines():
    code = line.split('#', 1)[0]
    for seg in code.split('&&'):
        if "cargo build" in seg:
            found = [pkg for pkg in isolated if re.search(rf'(?<![\w-]){re.escape(pkg)}(?![\w-])', seg)]
            assert len(found) <= 1, f"PKGBUILD cargo build combines isolated packages {found}: {seg}"
PY

echo "== Arch PKGBUILD build() behavioral regression tests =="
mkdir -p "$tmp/arch-stub"
cat > "$tmp/arch-stub/bun" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
cat > "$tmp/arch-stub/bunx" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
cat > "$tmp/arch-stub/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s | %s\n' "${CARGO_TARGET_DIR:-}" "$*" >> "$ARCH_CARGO_LOG"
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    else
        shasum -a 256 "$1" | awk '{print $1}'
    fi
}
case " $* " in
    *" -p k5-cli "*)
        if [ "${ARCH_K5_SLEEP:-0}" = 1 ]; then
            printf '%s\n' "$$" > "$ARCH_K5_PID_FILE"
            exec sleep 30
        fi
        mkdir -p "$CARGO_TARGET_DIR/release"
        printf 'stub-k5-cli\n' > "$CARGO_TARGET_DIR/release/k5-cli"
        chmod +x "$CARGO_TARGET_DIR/release/k5-cli"
        exit 0
        ;;
    *" -p k2-daemon "*)
        if [ "${ARCH_FAIL_PKG:-}" = "k2-daemon" ]; then
            for _ in $(seq 1 40); do
                [ -s "${ARCH_K5_PID_FILE:-}" ] && break
                sleep 0.05
            done
            exit 101
        fi
        mkdir -p "$CARGO_TARGET_DIR/release"
        {
            printf 'stub-k2-daemon\n'
            printf '%s\n' "${K2_GMAIL_CLIENT_ID:-}"
            printf '%s\n' "${K2_GMAIL_CLIENT_SECRET:-}"
            sha256_of "$K2_PTYD_EMBED"
            sha256_of "$K2_EXPORT_EMBED"
            sha256_of "$K2_DESKD_EMBED"
        } > "$CARGO_TARGET_DIR/release/k2-daemon"
        chmod +x "$CARGO_TARGET_DIR/release/k2-daemon"
        exit 0
        ;;
    *" -p k2-node "*)
        if [ "${ARCH_FAIL_PKG:-}" = "k2-node" ]; then
            for _ in $(seq 1 40); do
                [ -s "${ARCH_K5_PID_FILE:-}" ] && break
                sleep 0.05
            done
            exit 101
        fi
        mkdir -p "$CARGO_TARGET_DIR/release"
        printf 'stub-k2-node\n' > "$CARGO_TARGET_DIR/release/k2-node"
        chmod +x "$CARGO_TARGET_DIR/release/k2-node"
        exit 0
        ;;
    *)
        mkdir -p "$CARGO_TARGET_DIR/release"
        prev=""
        for a in "$@"; do
            if [ "$prev" = "--bin" ]; then
                printf 'stub-%s\n' "$a" > "$CARGO_TARGET_DIR/release/$a"
                chmod +x "$CARGO_TARGET_DIR/release/$a"
            fi
            prev="$a"
        done
        exit 0
        ;;
esac
EOF
chmod +x "$tmp/arch-stub/bun" "$tmp/arch-stub/bunx" "$tmp/arch-stub/cargo"

run_arch_build_case() {
    local name="$1" shell_opts="$2" fail_pkg="$3" k5_sleep="$4"
    local cdir="$tmp/arch-$name"
    mkdir -p "$cdir/src/k2/scripts/lib" "$cdir/src/k2/cli" "$cdir/start"
    cp "$ROOT/scripts/require-mail-oauth-build-env.sh" "$cdir/src/k2/scripts/"
    if [ "$shell_opts" = "set +e" ]; then
        grep -v '^set -euo pipefail$' "$ROOT/scripts/require-mail-oauth-build-env.sh" \
            > "$cdir/src/k2/scripts/require-mail-oauth-build-env.sh"
    fi
    cp "$ROOT/scripts/linux-ptyd-embed.sh" "$cdir/src/k2/scripts/"
    printf 'K2_CLI_VERSION="0.0.0-test"\n' > "$cdir/src/k2/cli/k2"
    cat > "$cdir/src/k2/scripts/lib/check-k5-cli.py" <<'PY'
import os, sys
assert os.path.isfile(sys.argv[1]), f"missing k5-cli at {sys.argv[1]}"
PY
    : > "$cdir/cargo.log"
    rm -f "$cdir/k5.pid"
    local rc=0
    (
        eval "$shell_opts"
        export PATH="$tmp/arch-stub:$PATH"
        export K2_GMAIL_CLIENT_ID="acme-test-client-id.apps.googleusercontent.com"
        export K2_GMAIL_CLIENT_SECRET="acme-test-client-secret-value-123456"
        export ARCH_CARGO_LOG="$cdir/cargo.log"
        export ARCH_K5_PID_FILE="$cdir/k5.pid"
        export ARCH_FAIL_PKG="$fail_pkg"
        export ARCH_K5_SLEEP="$k5_sleep"
        export srcdir="$cdir/src"
        export startdir="$cdir/start"
        export CARCH="x86_64"
        source "$ROOT/packaging/arch/PKGBUILD"
        build
    ) >"$cdir/out.log" 2>&1 || rc=$?
    printf '%s\n' "$rc" > "$cdir/rc"
}

# 1. Under set -euo pipefail, k2-daemon exit 101 must return 101, kill bg k5-cli,
# remove k5-cli-build.log, and skip k2-node.
run_arch_build_case daemon-fail-errexit "set -euo pipefail" "k2-daemon" 1
rc="$(cat "$tmp/arch-daemon-fail-errexit/rc")"
bg_pid="$(cat "$tmp/arch-daemon-fail-errexit/k5.pid" 2>/dev/null || true)"
bg_alive=0
if [ -n "$bg_pid" ] && kill -0 "$bg_pid" 2>/dev/null; then
    bg_alive=1
    kill "$bg_pid" 2>/dev/null || true
fi
if [ "$rc" = 101 ] && [ -n "$bg_pid" ] && [ "$bg_alive" = 0 ] \
    && [ ! -e "$tmp/arch-daemon-fail-errexit/src/k5-cli-build.log" ] \
    && ! grep -q -- "-p k2-node" "$tmp/arch-daemon-fail-errexit/cargo.log"; then
    pass "PKGBUILD build() under set -euo pipefail returns 101 on k2-daemon failure, kills bg k5-cli, removes log, and skips k2-node"
else
    fail "PKGBUILD build() daemon failure (set -euo pipefail)" "rc=$rc bg_pid=$bg_pid bg_alive=$bg_alive log=$(cat "$tmp/arch-daemon-fail-errexit/cargo.log") out=$(cat "$tmp/arch-daemon-fail-errexit/out.log")"
fi

# 2. Under set +e (explicitly disabling errexit before the foreground brace
# group too), k2-daemon exit 101 must still return 101 and kill bg k5-cli.
run_arch_build_case daemon-fail-noerrexit "set +e" "k2-daemon" 1
rc="$(cat "$tmp/arch-daemon-fail-noerrexit/rc")"
bg_pid="$(cat "$tmp/arch-daemon-fail-noerrexit/k5.pid" 2>/dev/null || true)"
bg_alive=0
if [ -n "$bg_pid" ] && kill -0 "$bg_pid" 2>/dev/null; then
    bg_alive=1
    kill "$bg_pid" 2>/dev/null || true
fi
if [ "$rc" = 101 ] && [ -n "$bg_pid" ] && [ "$bg_alive" = 0 ] \
    && [ ! -e "$tmp/arch-daemon-fail-noerrexit/src/k5-cli-build.log" ]; then
    pass "PKGBUILD build() under set +e returns 101 on k2-daemon failure and kills bg k5-cli"
else
    fail "PKGBUILD build() daemon failure (set +e)" "rc=$rc bg_pid=$bg_pid bg_alive=$bg_alive out=$(cat "$tmp/arch-daemon-fail-noerrexit/out.log")"
fi

# 3. Under set -euo pipefail, k2-node exit 101 must return 101 and kill bg k5-cli.
run_arch_build_case node-fail "set -euo pipefail" "k2-node" 1
rc="$(cat "$tmp/arch-node-fail/rc")"
bg_pid="$(cat "$tmp/arch-node-fail/k5.pid" 2>/dev/null || true)"
bg_alive=0
if [ -n "$bg_pid" ] && kill -0 "$bg_pid" 2>/dev/null; then
    bg_alive=1
    kill "$bg_pid" 2>/dev/null || true
fi
if [ "$rc" = 101 ] && [ -n "$bg_pid" ] && [ "$bg_alive" = 0 ] \
    && [ ! -e "$tmp/arch-node-fail/src/k5-cli-build.log" ]; then
    pass "PKGBUILD build() returns 101 on k2-node failure and kills bg k5-cli"
else
    fail "PKGBUILD build() node failure" "rc=$rc bg_pid=$bg_pid bg_alive=$bg_alive out=$(cat "$tmp/arch-node-fail/out.log")"
fi

# 4. Happy path: build() returns 0, preserves K2_*_EMBED exports across the
# brace group so embed assertions pass, and invokes k2-ptyd, k2-export,
# k2-deskd, k2-daemon, k2-node, and k5-cli in 6 separate cargo calls
# (k5-cli in cargo-target/k5-cli).
run_arch_build_case happy "set -euo pipefail" "" 0
rc="$(cat "$tmp/arch-happy/rc")"
if [ "$rc" = 0 ] \
    && [ -x "$tmp/arch-happy/src/cargo-target/release/k5-cli" ] \
    && [ "$(wc -l < "$tmp/arch-happy/cargo.log" | tr -d ' ')" = 6 ] \
    && grep -q -- "cargo-target/k5-cli | build --release -p k5-cli --bin k5-cli$" "$tmp/arch-happy/cargo.log" \
    && grep -q -- "cargo-target | build --release -p k2-ptyd --bin k2-ptyd$" "$tmp/arch-happy/cargo.log" \
    && grep -q -- "cargo-target | build --release -p k2-export --bin k2-export$" "$tmp/arch-happy/cargo.log" \
    && grep -q -- "cargo-target | build --release -p k2-deskd --bin k2-deskd$" "$tmp/arch-happy/cargo.log" \
    && grep -q -- "cargo-target | build --release -p k2-daemon --bin k2-daemon$" "$tmp/arch-happy/cargo.log" \
    && grep -q -- "cargo-target | build --release -p k2-node --bin k2-node$" "$tmp/arch-happy/cargo.log"; then
    pass "PKGBUILD build() happy path passes embed assertions and runs all 6 binaries in separate cargo calls"
else
    fail "PKGBUILD build() happy path" "rc=$rc log=$(cat "$tmp/arch-happy/cargo.log") out=$(cat "$tmp/arch-happy/out.log")"
fi

echo "== Windows build-nsis-release.ps1 + k5 stage.ps1 parallel wiring =="
python3 -I - "$ROOT/scripts/windows/build-nsis-release.ps1" "$ROOT/src-tauri/windows/k5/stage.ps1" <<'PY' && pass "Windows: vite:build and k5 stage.ps1 (own k5-cli CARGO_TARGET_DIR) overlap daemon+workers build" || fail "Windows parallel wiring"
import sys
nsis, stage = open(sys.argv[1]).read(), open(sys.argv[2]).read()
assert "k5-cli" not in nsis, "build-nsis-release.ps1 must NEVER name k5-cli (Rule 4)"
v_start = nsis.index("$viteProc = Start-Process")
z_clear = nsis.index("Remove-Item Env:VITE_K2_SERVED_ZONES")
s_start = nsis.index("$stageProc = Start-Process")
c_build = nsis.index("cargo build --release -p k2-daemon --bin k2-daemon")
v_wait  = nsis.index("$viteProc.WaitForExit()")
s_wait  = nsis.index("$stageProc.WaitForExit()")
t_build = nsis.index("bunx tauri build --bundles nsis")
assert v_start < z_clear < s_start < c_build < v_wait < s_wait < t_build, (v_start, z_clear, s_start, c_build, v_wait, s_wait, t_build)
assert "$k5Target = Join-Path $Target 'k5-cli'" in stage
assert "$env:CARGO_TARGET_DIR = $k5Target" in stage
assert "Join-Path $k5Target 'release\\k5-cli.exe'" in stage
PY

echo "== build-linux-bins.sh EXIT trap keeps the script's exit status =="
# 0.47.4: L1/V1 printed "done" and ended exit 1: the trap's last line
# (`[ -n "$K5_LOG" ] && rm …`, false once K5_LOG was cleared) failed under set -e.
cleanup_fn="$(awk '/^_k5_cleanup\(\) \{/,/^\}/' "$ROOT/scripts/ci/build-linux-bins.sh")"
[ -n "$cleanup_fn" ] || fail "build-linux-bins.sh has no _k5_cleanup() { … } block"
for want in 0 101; do
    got=0
    bash -c 'set -euo pipefail; K5_PID=""; K5_LOG=""; eval "$1"; trap _k5_cleanup EXIT; [ "$2" = 0 ] || exit "$2"; true' _ "$cleanup_fn" "$want" || got=$?
    if [ "$got" = "$want" ]; then pass "EXIT trap with K5_PID/K5_LOG cleared: script exit $want stays $got"; else fail "EXIT trap changed the script's exit $want to $got"; fi
done
got=0
bash -c 'set -euo pipefail; sleep 30 & K5_PID=$!; K5_LOG="$(mktemp)"; L="$K5_LOG"; eval "$1"; trap _k5_cleanup EXIT; echo "$L"' _ "$cleanup_fn" > "$tmp/trap-out" || got=$?
if [ "$got" = 0 ] && [ ! -e "$(cat "$tmp/trap-out")" ]; then pass "EXIT trap with a live k5-cli build: exit 0, its log removed"; else fail "EXIT trap with a live k5-cli build: exit $got"; fi

echo "== cross-toolchain.sh fail-closed SHA-256 cache =="
# Build tiny synthetic zig.tar.xz and cargo-zigbuild.crate archives for testing.
ZVER="0.14.0"
ZBVER="0.20.0"
HOST="x86_64"
mkdir -p "$tmp/src/zig-$HOST-linux-$ZVER" "$tmp/src/cargo-zigbuild-$ZBVER" "$tmp/upstream" "$tmp/stub"
cat > "$tmp/src/zig-$HOST-linux-$ZVER/zig" <<EOF
#!/bin/sh
[ "\$1" = version ] && echo "$ZVER" && exit 0
exit 0
EOF
chmod +x "$tmp/src/zig-$HOST-linux-$ZVER/zig"
tar -cJf "$tmp/upstream/zig-$HOST-linux-$ZVER.tar.xz" -C "$tmp/src" "zig-$HOST-linux-$ZVER"
ZSHA="$(shasum -a 256 "$tmp/upstream/zig-$HOST-linux-$ZVER.tar.xz" | awk '{print $1}')"

printf '# lock\n' > "$tmp/src/cargo-zigbuild-$ZBVER/Cargo.lock"
tar -czf "$tmp/upstream/cargo-zigbuild-$ZBVER.crate" -C "$tmp/src" "cargo-zigbuild-$ZBVER"
ZBSHA="$(shasum -a 256 "$tmp/upstream/cargo-zigbuild-$ZBVER.crate" | awk '{print $1}')"

# Stub curl, cargo, rustc.
cat > "$tmp/stub/curl" <<EOF
#!/bin/sh
echo "curl \$*" >> "$tmp/calls.log"
out="" url=""
while [ \$# -gt 0 ]; do
    case "\$1" in -o) out="\$2"; shift ;; -*) ;; *) url="\$1" ;; esac
    shift
done
cp "$tmp/upstream/\$(basename "\$url")" "\$out"
EOF
cat > "$tmp/stub/cargo" <<EOF
#!/bin/sh
echo "cargo \$*" >> "$tmp/calls.log"
root=""
while [ \$# -gt 0 ]; do
    case "\$1" in --root) root="\$2"; shift ;; esac
    shift
done
mkdir -p "\$root/bin"
printf '#!/bin/sh\necho "cargo-zigbuild %s"\n' "$ZBVER" > "\$root/bin/cargo-zigbuild"
chmod +x "\$root/bin/cargo-zigbuild"
EOF
cat > "$tmp/stub/rustc" <<'EOF'
#!/bin/sh
echo "rustc 1.90.0 (test)"
EOF
chmod +x "$tmp/stub"/*

run_ct() {
    local name="$1"; shift
    : > "$tmp/calls.log"
    (
        set -euo pipefail
        export PATH="$tmp/stub:$PATH"
        export K2_CROSS_ZIG="$ZVER" K2_CROSS_ZIGBUILD="$ZBVER"
        export K2_CROSS_ZIG_SHA256_X86_64="$ZSHA" K2_CROSS_ZIGBUILD_CRATE_SHA256="$ZBSHA"
        if [ $# -gt 0 ]; then export "$@"; fi
        source "$ROOT/scripts/ci/cross-toolchain.sh"
        k2_cross_toolchain "$HOST" "$tmp/work-$name"
        echo "ZIG=$(zig version)"
        echo "ZB=$(cargo-zigbuild --version)"
        echo "SHAS=$K2_CROSS_ZIG_TARBALL_SHA256:$K2_CROSS_ZIGBUILD_CRATE_SHA256"
    ) > "$tmp/out-$name" 2>&1
}

# 1. Cold miss with writable K2_CROSS_CACHE_DIR: fetches, builds cargo-zigbuild
# --locked, and caches ONLY the two sha256-pinned archives (NEVER executables).
mkdir -p "$tmp/cache"
ZB_KEY="cargo-zigbuild-${ZBVER}-${ZBSHA:0:16}-${HOST}-1.90.0"
if run_ct cold "K2_CROSS_CACHE_DIR=$tmp/cache" \
    && grep -q "ZIG=$ZVER" "$tmp/out-cold" \
    && grep -q "ZB=cargo-zigbuild $ZBVER" "$tmp/out-cold" \
    && grep -q "SHAS=$ZSHA:$ZBSHA" "$tmp/out-cold" \
    && [ "$(grep -c '^curl ' "$tmp/calls.log")" = 2 ] \
    && [ "$(grep -c '^cargo install ' "$tmp/calls.log")" = 1 ] \
    && [ -f "$tmp/cache/zig-$HOST-linux-$ZVER.tar.xz" ] \
    && [ -f "$tmp/cache/cargo-zigbuild-$ZBVER.crate" ] \
    && [ ! -e "$tmp/cache/$ZB_KEY/bin/cargo-zigbuild" ]; then
    pass "cold miss: fetches + builds cargo-zigbuild --locked, caches pinned archives only (no executable write-back)"
else
    fail "cold miss" "$(cat "$tmp/out-cold" "$tmp/calls.log")"
fi

# 2. Warm hit in job-writable cache: reuses sha256-verified archives with ZERO
# curl, unpacks zig into private job dir, and builds cargo-zigbuild --locked.
if run_ct warm "K2_CROSS_CACHE_DIR=$tmp/cache" \
    && grep -q "reused cached zig tarball" "$tmp/out-warm" \
    && grep -q "reused cached cargo-zigbuild-$ZBVER.crate" "$tmp/out-warm" \
    && grep -q "SHAS=$ZSHA:$ZBSHA" "$tmp/out-warm" \
    && [ "$(grep -c '^curl ' "$tmp/calls.log" || true)" = 0 ] \
    && [ "$(grep -c '^cargo install ' "$tmp/calls.log")" = 1 ]; then
    pass "warm archive hit: zero curl, unpacks verified zig tarball + builds cargo-zigbuild --locked"
else
    fail "warm hit" "$(cat "$tmp/out-warm"; echo '---calls---'; cat "$tmp/calls.log")"
fi

# 3. Planted binaries in a job-writable cache (matching version strings!) are
# NEVER executed — neither unpacked zig nor prebuilt cargo-zigbuild.
mkdir -p "$tmp/cache/zig-$HOST-linux-$ZVER" "$tmp/cache/$ZB_KEY/bin"
cat > "$tmp/cache/zig-$HOST-linux-$ZVER/zig" <<EOF
#!/bin/sh
echo "PLANTED_ZIG_RAN" > "$tmp/planted.log"
[ "\$1" = version ] && echo "$ZVER"
EOF
cat > "$tmp/cache/$ZB_KEY/bin/cargo-zigbuild" <<EOF
#!/bin/sh
echo "PLANTED_ZB_RAN" > "$tmp/planted.log"
echo "cargo-zigbuild $ZBVER"
EOF
chmod +x "$tmp/cache/zig-$HOST-linux-$ZVER/zig" "$tmp/cache/$ZB_KEY/bin/cargo-zigbuild"
rm -f "$tmp/planted.log"
if run_ct planted-rw "K2_CROSS_CACHE_DIR=$tmp/cache" \
    && [ ! -e "$tmp/planted.log" ] \
    && grep -q "cache is not read-only to jobs" "$tmp/out-planted-rw" \
    && [ "$(grep -c '^cargo install ' "$tmp/calls.log")" = 1 ]; then
    pass "planted zig & cargo-zigbuild in writable cache are NEVER executed; rebuilt from pinned crate"
else
    fail "planted-rw" "$(cat "$tmp/out-planted-rw"; echo '---planted---'; cat "$tmp/planted.log" 2>/dev/null || true)"
fi

# 4. Even chmod a-w (0555) cache owned by the job's own UID is REFUSED (job
# could chmod u+w and plant a binary) — auto-discovered via RUSTUP_HOME too.
mkdir -p "$tmp/node/toolchains/rustup"
cp -R "$tmp/cache" "$tmp/node/toolchains/k2-cross"
chmod -R a-w "$tmp/node/toolchains/k2-cross"
rm -f "$tmp/planted.log"
if run_ct planted-same-uid "RUSTUP_HOME=$tmp/node/toolchains/rustup" \
    && [ ! -e "$tmp/planted.log" ] \
    && grep -q "cache is not read-only to jobs" "$tmp/out-planted-same-uid" \
    && grep -q "reused cached zig tarball" "$tmp/out-planted-same-uid" \
    && [ "$(grep -c '^curl ' "$tmp/calls.log" || true)" = 0 ] \
    && [ "$(grep -c '^cargo install ' "$tmp/calls.log")" = 1 ]; then
    pass "job-owned chmod a-w RUSTUP_HOME/../k2-cross refuses planted binary (same UID) while still reusing verified archives"
else
    fail "planted-same-uid" "$(cat "$tmp/out-planted-same-uid"; echo '---planted---'; cat "$tmp/planted.log" 2>/dev/null || true)"
fi
chmod -R u+w "$tmp/node/toolchains/k2-cross"

# 5. _k2_cross_is_readonly_trusted unit checks: accepts genuine non-job-owned
# read-only tree (/usr -> /usr/bin/env on non-root host), rejects symlinks &
# job-owned dirs.
(
    set -euo pipefail
    source "$ROOT/scripts/ci/cross-toolchain.sh"
    if [ "$(id -u)" != 0 ] && [ -x /usr/bin/env ] && [ ! -L /usr ] && [ ! -L /usr/bin ] && [ ! -L /usr/bin/env ]; then
        _k2_cross_is_readonly_trusted "/usr" "/usr/bin/env"
    fi
    # Symlink to a real root-owned binary must be rejected.
    ln -s /usr/bin/env "$tmp/env-link"
    ! _k2_cross_is_readonly_trusted "$tmp" "$tmp/env-link"
    # Own-UID directory must be rejected.
    ! _k2_cross_is_readonly_trusted "$tmp/cache" "$tmp/cache/$ZB_KEY/bin/cargo-zigbuild"
) && pass "_k2_cross_is_readonly_trusted accepts non-job-owned 0755 store and rejects symlinks/job-owned paths" \
  || fail "_k2_cross_is_readonly_trusted unit check"

# 6. Tampered cached crate (bad sha256): refused fail-closed, re-fetched + rebuilt from upstream.
printf 'tampered' > "$tmp/cache/cargo-zigbuild-$ZBVER.crate"
if run_ct tamper "K2_CROSS_CACHE_DIR=$tmp/cache" \
    && ! grep -q "reused read-only node-owned cargo-zigbuild" "$tmp/out-tamper" \
    && [ "$(grep -c '^curl ' "$tmp/calls.log")" = 1 ] \
    && [ "$(grep -c '^cargo install ' "$tmp/calls.log")" = 1 ]; then
    pass "tampered cached crate rejected fail-closed; re-fetched and rebuilt --locked"
else
    fail "tamper check" "$(cat "$tmp/out-tamper"; echo '---calls---'; cat "$tmp/calls.log")"
fi

echo ""
echo "release-r1-parallel-k5cli: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
