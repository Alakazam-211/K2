#!/usr/bin/env bash
# Pin the shell CLI's "real home" to $HOME in a copy of cli/k2.
#
# Brand k2's `daemon start|restart|install` first runs _k5_home_guard, which
# takes the home from the system's user record (dscl / getent), never from
# $HOME (PRD 11.2, dc96f49cca). So a test with a temp HOME still sees the
# machine's own home, and on a computer that has switched to K5 (~/.k2 a
# link into ~/.k5) every such verb stops with exit 77, "This computer's
# home is K5's now", before the code under test runs. The guard itself is
# tested in tests/cli/k5_pending_guard.sh; a test of something else runs a
# copy where _k5_real_home answers its temp HOME instead.
#
# Usage (after `set -euo pipefail`):
#   . "$ROOT/tests/cli/_pin_real_home.sh"
#   pin_real_home_copy "$ROOT/cli/k2" "$WORK/k2-pinned"   # or SRC == DST
# Fails loudly when the copy has no single _k5_real_home to pin.

pin_real_home_copy() {
    python3 -I - "$1" "$2" <<'PY'
import sys
src, dst = sys.argv[1:3]
s = open(src).read()
head = "\n_k5_real_home() {\n"
if s.count(head) != 1:
    sys.exit(f"pin_real_home_copy: {src} has {s.count(head)} _k5_real_home definitions, want 1")
end = s.index("\n}\n", s.index(head)) + 3
pin = "_k5_real_home() { printf '%s\\n' \"$HOME\"; }  # test copy: tests/cli/_pin_real_home.sh\n"
open(dst, "w").write(s[:end] + pin + s[end:])
PY
    chmod +x "$2"
}
