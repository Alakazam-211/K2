#!/bin/sh
# The codec stands alone: fail unless the crate's direct dependencies are exactly the allowed ones,
# no package in the lock belongs to a multiplayer kit or an engine, and the bridge (bridge/, which
# does depend on the kit) is its own workspace: never a member of the repo's, never in its lock,
# never a dependency of the crate. The kit's `mpc-tools pack-check deps` (k2-mpc-base's
# tools/README.md, "mpc-tools") with this repo's settings, below. The kit's checkout sits beside
# this repo's (MPC_KIT names another); its tools binary builds on Linux (a job).
#
#   scripts/check-no-kit.sh          the repo's `cargo metadata` (the bridge's manifest first)
#   scripts/check-no-kit.sh FILE     one `cargo metadata` output, for the self-test
set -eu
cd "$(dirname "$0")/.."
exec sh "${MPC_KIT:-../k2-mpc-base}/tools/mpc-tools.sh" pack-check deps . --config - ${1:+--metadata "$1"} <<'EOF'
label check-no-kit
crate k2-mpc-board
allow miniz_oxide
allow sha2
forbid k2-mpc-
forbid mpce-
forbid yrs
separate k2-mpc-board-bridge
separate-called the bridge
separate-manifest bridge/Cargo.toml
EOF
