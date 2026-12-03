#!/usr/bin/env bash
# K5's takeover (0.47.0 lane "takeover"): the bites for the Steward's
# receiver-review rules. Each one takes away one rule, runs the test that
# pins it, and expects it to FAIL; then the file is put back. Run on a
# compute node from a clean checkout of the branch, brand k5:
#   K2_BRAND_DIR=$PWD/brand/k5 bash scripts/test/k5-takeover-bites.sh
#   (BITES=<words>: only those)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <crate> <cargo test args...>
bite() {
    local name="$1" file="$2" old="$3" new="$4" crate="$5"; shift 5
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "$bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$bak" "$file"; return
    fi
    if cargo test -p "$crate" "$@" >"$log" 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$log" | head -20; fail=$((fail + 1))
    elif ! grep -q "test result: FAILED" "$log"; then
        echo "BITE $name: no test failed (filter?)"; tail -15 "$log"; fail=$((fail + 1))
    else
        echo "BITE $name: caught ($(grep -c ' FAILED$' "$log") failing)"; pass=$((pass + 1))
    fi
    cp "$bak" "$file"
}

M=crates/k2-client/src/takeover_marker.rs
D=crates/k2-daemon/src/k5_takeover.rs
H=crates/k2-client/src/takeover/handover_hooks.rs

# The commit marker is written exactly once: its bytes are the commit id.
bite "marker: the writer replaces one that is there" "$M" \
    "    if std::fs::symlink_metadata(&dest).is_ok() {
        return Ok(false);
    }
    let body = marker_body(rec)?;
    let tmp = write_tmp(real_home, &body)?;
    let linked = std::fs::hard_link(&tmp, &dest);" "    let body = marker_body(rec)?;
    let tmp = write_tmp(real_home, &body)?;
    let linked = std::fs::rename(&tmp, &dest);" \
    k2-client --lib -- the_commit_marker_is_written_once
bite "marker: K5's daemon rewrites it on a resume" "$D" \
    "        if !committed {
            write_commit_marker(real_home, record)?;
        }" "        let _ = committed;
        k2_core::takeover_marker::remove_marker(real_home)?;
        write_commit_marker(real_home, record)?;" \
    k2-daemon --lib -- the_commit_marker_is_written_once
# The undo's sweep reads committed_in(real_home) at the delete.
bite "sweep: committed not read at the delete" "$H" \
    "    let committed = crate::k5_bridge::receive::committed_in(real_home);" "    let committed = { let _ = real_home; false };" \
    k2-client --lib -- the_sweep_reads_committed_in_at_the_delete

echo "k5-takeover-bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
