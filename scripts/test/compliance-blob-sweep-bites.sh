#!/usr/bin/env bash
# Report card B-1, the open's temp-blob sweep: the bites. Each bite breaks
# the sweep's rule, runs the tests that pin it, and expects them to FAIL;
# then the file is put back. Run on a compute node from a clean checkout:
#   bash scripts/test/compliance-blob-sweep-bites.sh
# BITES=<word> runs only the bites whose name holds it (oldsweep).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/compliance-sweep-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# bite <name> <file> <python replace: old> <new> <nextest filter regex> [package]
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="${6:-k2-core}"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "$TMP/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
    fi
    if cargo nextest run -p "$pkg" --lib --no-fail-fast -E "test(/$filter/)" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$TMP/bite.log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " "$TMP/bite.log" | sed 's/^/    /'
        grep -E "the run lands|an open ran mid-write|left the run's live temp" "$TMP/bite.log" | head -3 | sed 's/^/    /'
        pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

# The old sweep: every temp file in every shard goes, however young (another
# open's live write too), so the run's rename fails.
bite "oldsweep: an open removes every temp file, a live write's too" crates/k2-core/src/compliance/store.rs \
    "            sweep_temp_in(&d.path(), now);" \
    "            let _ = now;
            for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                if f.file_name().to_string_lossy().starts_with(TMP_PREFIX) {
                    let _ = std::fs::remove_file(f.path());
                }
            }" \
    "compliance::tests::blob_sweep::an_open_during_a_blob_write"

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
