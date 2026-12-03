#!/usr/bin/env bash
# K5's takeover lane (0.47.0): compile check and clippy of the desktop app
# (src-tauri) and the crates the lane touches, under brand k5 (the takeover
# compiled in) and brand k2 (its empty stand-in), on a Mac node. Warnings
# and clippy findings fail the run only on the lines the lane changed since
# <base> (the files carry older findings that aren't the lane's). Then the
# lane's desktop tests. A K2 Compute job only (cargo never runs on a
# person's Mac):
#
#   k2 compute run k2n1-m4 --sha <sha> --os macos --cpus 7 --mem 12G \
#       --needs cmake@3 -- bash scripts/ci/takeover-mac-check.sh <base>
#
# The frontend, frpc and the DeepFilterNet weights are stubbed when absent
# (as underlay-mac-check.sh does): this checks Rust, it makes no bundle.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
base="${1:?usage: takeover-mac-check.sh <base sha>}"
[ "$(uname -s)" = Darwin ] || { echo "takeover-mac-check: macOS only" >&2; exit 2; }
[ -n "${K2_JOB_CPUS:-}" ] || { echo "takeover-mac-check: not in a K2 Compute job" >&2; exit 2; }
git cat-file -e "$base^{commit}" || { echo "takeover-mac-check: base $base isn't in this checkout" >&2; exit 2; }
mkdir -p out/renderer src-tauri/binaries src-tauri/dfn3
[ -f out/renderer/index.html ] || echo '<!doctype html><title>stub</title>' > out/renderer/index.html
frpc=src-tauri/binaries/frpc-aarch64-apple-darwin
[ -e "$frpc" ] || { printf '#!/bin/sh\n' > "$frpc"; chmod +x "$frpc"; }
ls src-tauri/dfn3/* >/dev/null 2>&1 || echo stub > src-tauri/dfn3/stub.txt
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
work="$(mktemp -d)"
git diff -U0 "$base" HEAD -- src-tauri crates/k2-client crates/k2-daemon > "$work/lane.diff"

# The findings on the lane's changed lines; exit 1 when there are any.
on_lane_lines() {
    python3 - "$work/lane.diff" "$1" <<'PY'
import re, sys
ranges, cur = {}, None
for l in open(sys.argv[1], encoding="utf-8", errors="replace"):
    if l.startswith("+++ "):
        cur = l[6:].strip() if l.startswith("+++ b/") else None
        continue
    m = re.match(r"@@ -\S+ \+(\d+)(?:,(\d+))? @@", l)
    if m and cur:
        s, n = int(m.group(1)), int(m.group(2) or 1)
        if n:
            ranges.setdefault(cur, []).append((s, s + n - 1))
hits = []
for l in open(sys.argv[2], encoding="utf-8", errors="replace"):
    m = re.match(r"^(\S+?):(\d+):\d+: (warning|error)", l)
    if not m:
        continue
    f, ln = m.group(1), int(m.group(2))
    if any(a <= ln <= b for a, b in ranges.get(f, [])):
        hits.append(l.rstrip())
print("\n".join(hits))
sys.exit(1 if hits else 0)
PY
}

rc=0
for brand in k5 k2; do
    export K2_BRAND_DIR="$ROOT/brand/$brand"
    for what in check clippy; do
        log="$work/$what-$brand.log"
        echo "takeover-mac-check: brand $brand: cargo $what (k2, k2-client, k2-daemon; lib + tests)"
        crc=0
        cargo "$what" -p k2 -p k2-client -p k2-daemon --locked --lib --tests --message-format short > "$log" 2>&1 || crc=$?
        echo "takeover-mac-check: cargo $what exit $crc; $(grep -cE ': (warning|error)' "$log" || true) findings in all"
        if [ "$crc" != 0 ]; then
            echo "takeover-mac-check: FAILED: cargo $what, brand $brand"
            grep -E ': error' "$log" | head -60 || tail -40 "$log"
            exit 1
        fi
        if ! hits="$(on_lane_lines "$log")"; then
            echo "takeover-mac-check: FAILED: $(printf '%s\n' "$hits" | wc -l | tr -d ' ') $what finding(s) on the lane's lines, brand $brand:"
            printf '%s\n' "$hits"
            rc=1
        else
            echo "takeover-mac-check: none on the lane's lines"
        fi
    done
done
[ "$rc" = 0 ] || exit 1
echo "takeover-mac-check: check and clippy clean on the lane's lines (brands k5, k2)"

export K2_BRAND_DIR="$ROOT/brand/k5"
echo "takeover-mac-check: desktop tests (brand k5): connect_hosts"
set +e
cargo test -p k2 --locked --lib -- connect_hosts > "$work/test.log" 2>&1
trc=$?
set -e
grep -E '^test |^test result' "$work/test.log" | tail -30
[ "$trc" = 0 ] || { tail -40 "$work/test.log"; echo "takeover-mac-check: FAILED: tests exit $trc"; exit 1; }
grep -qE '^test result: ok\. [1-9][0-9]* passed' "$work/test.log" || { echo "takeover-mac-check: FAILED: no tests ran"; exit 1; }
echo "takeover-mac-check: OK"
