#!/bin/sh
# Fail if any Rust dependency (transitive, all targets and features) of any tracked Cargo.lock
# (this repo's, the fuzz crates', any other) has a licence outside the allow-list: the kit's
# `mpc-tools licences` (k2-mpc-base's tools/README.md, "mpc-tools"). The kit's checkout sits
# beside this repo's (MPC_KIT names another); its tools binary builds on Linux (a job).
# Allowed: MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2/3-Clause, ISC, Zlib and
# Unicode-3.0; NCSA only as the licence of libfuzzer-sys, by name, in a fuzz lock (libFuzzer: test
# tooling, never shipped; NCSA on any other crate, or outside a fuzz lock, fails); Unlicense only
# as one side of an OR whose other side is allowed. "A OR B" passes if either side does; "A AND
# B" needs both. Our own path crates (k2-mpc-*) are listed, not judged; a vendored crate (a path
# crate by any other name) is judged by its declared licence, and one with none fails.
#
#   scripts/check-licences.sh                  every tracked lock
#   scripts/check-licences.sh main|fuzz FILE   one `cargo metadata` output (a self-test; `fuzz`:
#                                              judged as a fuzz lock)
set -eu
cd "$(dirname "$0")/.."
KIT=${MPC_KIT:-../k2-mpc-base}
if [ $# -eq 2 ]; then
  case $1 in
    fuzz) exec sh "$KIT/tools/mpc-tools.sh" licences --metadata "$2" --fuzz ;;
    main|bridge) exec sh "$KIT/tools/mpc-tools.sh" licences --metadata "$2" ;;
    *) echo "usage: scripts/check-licences.sh [main|fuzz FILE]" >&2; exit 2 ;;
  esac
fi
[ $# -eq 0 ] || { echo "usage: scripts/check-licences.sh [main|fuzz FILE]" >&2; exit 2; }
exec sh "$KIT/tools/mpc-tools.sh" licences --root .
