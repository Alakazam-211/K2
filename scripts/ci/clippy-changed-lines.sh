#!/usr/bin/env bash
# clippy-changed-lines.sh — clippy (-W warnings, all targets, no deps) on
# some packages for both brands (k2, k5), at HEAD and at a base commit, and
# a gate on the findings that fall on lines this branch changed.
#
#   scripts/ci/clippy-changed-lines.sh <base> <package>...
#
# Every finding is listed, per brand, at HEAD and at <base> (the base tree
# unpacked with `git archive` into a temp dir, since a Compute job's checkout
# is read-only, with its own target dir), so a lint that predates
# the branch is named as old. Exit 1 if any finding at HEAD sits on a line
# `git diff -U0 <base> HEAD` added or changed; else 0. Meant for a K2
# Compute job (no cargo on the Mac):
#
#   k5 compute run --sha <head> --needs cmake@3 --mem 16G -- \
#     bash scripts/ci/clippy-changed-lines.sh 7fd029cbef k2-root-helper k2-root-proto
set -euo pipefail

BASE="${1:?usage: clippy-changed-lines.sh <base> <package>...}"
shift
[ $# -gt 0 ] || { echo "usage: clippy-changed-lines.sh <base> <package>..." >&2; exit 2; }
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
    # A build failure that is not a lint (a compile error) is shown whole.
    if [ "$rc" -ne 0 ] && ! grep -qE ': error' "$file"; then
        echo "FATAL: clippy failed in $dir ($brand) without a finding:" >&2
        tail -40 "$file.raw" >&2
        exit 1
    fi
}

git -C "$ROOT" cat-file -e "$BASE^{commit}" 2>/dev/null || { echo "FATAL: base $BASE is not in this checkout (shallow?)" >&2; exit 1; }
mkdir -p "$basedir"
git -C "$ROOT" archive "$BASE" | tar -x -C "$basedir"
for brand in k2 k5; do
    [ -f "brand/$brand/brand.toml" ] || { echo "FATAL: no brand/$brand/brand.toml" >&2; exit 1; }
    findings "$ROOT" "$head_target" "$brand" "$out/head-$brand.txt"
    if [ -f "$basedir/brand/$brand/brand.toml" ]; then
        findings "$basedir" "$base_target" "$brand" "$out/base-$brand.txt"
    else
        : > "$out/base-$brand.txt"
    fi
done

# Lines added or changed at HEAD against BASE: "path:line" each.
git diff -U0 "$BASE" HEAD -- . | python3 -c '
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
    echo "== $brand: $(wc -l < "$out/head-$brand.txt") findings at HEAD, $(wc -l < "$out/base-$brand.txt") at $BASE"
    echo "-- at $BASE (predate this branch):"
    sed 's/^/   /' "$out/base-$brand.txt"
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
