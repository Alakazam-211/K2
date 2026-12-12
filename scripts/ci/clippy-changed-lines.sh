#!/usr/bin/env bash
# clippy-changed-lines.sh — clippy (-W warnings, all targets, no deps) on
# some packages for both brands (k2, k5) at HEAD, and a gate on the
# findings that fall on lines this branch changed against a base commit.
#
#   scripts/ci/clippy-changed-lines.sh [--show-base] <base> <package>...
#
# Exit 1 when clippy itself fails at HEAD for either brand (a compile
# error, or a deny-level lint), on any line, changed or not: the failure is
# printed whole. Else exit 1 if any finding at HEAD sits on a line
# `git diff -U0 <base> HEAD` added or changed; else 0.
#
# --show-base also lists the findings at <base> (the base tree unpacked with
# `git archive` into a temp dir, since a Compute job's checkout is
# read-only, with its own target dir), so a lint that predates the branch
# is named as old. It never changes the exit code, and it builds the
# packages twice more, so it is off by default. Meant for a K2 Compute job
# (no cargo on the Mac):
#
#   k5 compute run --sha <head> --needs cmake@3 --mem 16G -- \
#     bash scripts/ci/clippy-changed-lines.sh 7fd029cbef k2-root-helper k2-root-proto
set -euo pipefail

SHOW_BASE=0
if [ "${1:-}" = --show-base ]; then SHOW_BASE=1; shift; fi
BASE="${1:?usage: clippy-changed-lines.sh [--show-base] <base> <package>...}"
shift
[ $# -gt 0 ] || { echo "usage: clippy-changed-lines.sh [--show-base] <base> <package>..." >&2; exit 2; }
PKGS=("$@")
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
out="$(mktemp -d "${TMPDIR:-/tmp}/clippy-changed.XXXXXX")"
basedir="$out/base"
# HEAD keeps the job's target dir (warm) when it has one; base builds apart.
head_target="${CARGO_TARGET_DIR:-$out/target-head}"
base_target="$out/target-base"
cleanup() {
    rm -rf "$out"
}
trap cleanup EXIT

# A Compute job's checkout may belong to another user: git refuses it as
# dubious ownership unless told it is safe.
g() { git -c safe.directory='*' -C "$ROOT" "$@"; }

pkg_args=()
for p in "${PKGS[@]}"; do pkg_args+=(-p "$p"); done

# findings <dir> <target> <brand> <file>: "path:line:col: warning|error: msg", sorted.
findings() {
    local dir="$1" target="$2" brand="$3" file="$4" rc
    set +e
    (cd "$dir" && CARGO_TARGET_DIR="$target" K2_BRAND_DIR="brand/$brand" cargo clippy --locked "${pkg_args[@]}" --all-targets --no-deps \
        --message-format short -- -W warnings) > "$file.raw" 2>&1
    rc=$?
    set -e
    grep -E '^[^ ]+\.rs:[0-9]+:[0-9]+: (warning|error)' "$file.raw" | grep -v 'generated [0-9]* warning' | sort -u > "$file" || true
    # Any failure of clippy itself fails the gate, wherever its errors sit:
    # an error on a line this branch didn't change (a call broken by a
    # changed signature) is still this branch's to fix.
    if [ "$rc" -ne 0 ]; then
        echo "FATAL: clippy failed in $dir ($brand), exit $rc:" >&2
        grep -E ': error' "$file" >&2 || true
        echo "-- the end of its output:" >&2
        tail -40 "$file.raw" >&2
        echo "CLIPPY_CHANGED_LINES=failed"
        exit 1
    fi
}

g cat-file -e "$BASE^{commit}" 2>/dev/null || { echo "FATAL: base $BASE is not in this checkout (shallow?)" >&2; exit 1; }
if [ "$SHOW_BASE" = 1 ]; then
    mkdir -p "$basedir"
    g archive "$BASE" | tar -x -C "$basedir"
fi
for brand in k2 k5; do
    [ -f "brand/$brand/brand.toml" ] || { echo "FATAL: no brand/$brand/brand.toml" >&2; exit 1; }
    findings "$ROOT" "$head_target" "$brand" "$out/head-$brand.txt"
    if [ "$SHOW_BASE" = 1 ] && [ -f "$basedir/brand/$brand/brand.toml" ]; then
        # Shown only: a base that fails to build says so and stops, as HEAD does.
        findings "$basedir" "$base_target" "$brand" "$out/base-$brand.txt"
    else
        : > "$out/base-$brand.txt"
    fi
done

# Lines added or changed at HEAD against BASE: "path:line" each.
g diff -U0 "$BASE" HEAD -- . | python3 -c '
import re, sys
path = None
for l in sys.stdin:
    if l.startswith("+++ "):
        p = l[4:].strip()
        path = p[2:] if p.startswith("b/") else None
    elif l.startswith("@@") and path:
        m = re.search(r"\+(\d+)(?:,(\d+))?", l)
        start, n = int(m.group(1)), int(m.group(2) or 1)
        for i in range(start, start + n):
            print(f"{path}:{i}")
' | sort -u > "$out/changed.txt"

fail=0
for brand in k2 k5; do
    echo "== $brand: $(wc -l < "$out/head-$brand.txt") findings at HEAD"
    if [ "$SHOW_BASE" = 1 ]; then
        echo "-- at $BASE (predate this branch): $(wc -l < "$out/base-$brand.txt")"
        sed 's/^/   /' "$out/base-$brand.txt"
    fi
    python3 - "$out/head-$brand.txt" "$out/changed.txt" > "$out/mine-$brand.txt" <<'PY'
import sys
changed = set(open(sys.argv[2]).read().split())
for l in open(sys.argv[1]):
    f = l.split(":")
    if len(f) > 2 and f"{f[0]}:{f[1]}" in changed:
        sys.stdout.write(l)
PY
    echo "-- at HEAD on lines this branch changed:"
    if [ -s "$out/mine-$brand.txt" ]; then
        sed 's/^/   /' "$out/mine-$brand.txt"
        fail=1
    else
        echo "   none"
    fi
done
[ "$fail" -eq 0 ] && echo "CLIPPY_CHANGED_LINES=clean" || echo "CLIPPY_CHANGED_LINES=findings"
exit "$fail"
