#!/bin/sh
# Fail if Board's credit is missing anywhere it's owed. Parts of this crate are ported from Board
# (MIT), and its notice has to travel with them:
#  - every ported source file carries "Copyright (c) 2026 Baden Ballard, MIT" in its header, the
#    comment block it starts with;
#  - every file generated from ported data carries it;
#  - THIRD-PARTY-NOTICES.md holds the full MIT notice, and NOTICE.md points to it;
#  - a source file that names Board as a source, by a phrase such as "ported from Board" or
#    "derived from Board", is on the list below, so a new port can't land with a partial credit.
# The kit's `mpc-tools pack-check credit` (k2-mpc-base's tools/README.md, "mpc-tools") with this
# repo's settings, below. The kit's checkout sits beside this repo's (MPC_KIT names another); its
# tools binary builds on Linux (a job).
#
#   scripts/check-credit.sh [ROOT]       (default: the repo root)
#
# Exit 0 clean, 1 findings (each printed as FAILED <path>: <why>), 2 usage.
set -eu
ROOT=${1:-$(cd "$(dirname "$0")/.." && pwd)}
case $ROOT in /*) ;; *) ROOT=$PWD/$ROOT ;; esac
cd "$(dirname "$0")/.."
exec sh "${MPC_KIT:-../k2-mpc-base}/tools/mpc-tools.sh" pack-check credit "$ROOT" --config - <<'EOF'
label check-credit
credit Copyright (c) 2026 Baden Ballard, MIT
ported crates/board/src/schema.rs
ported crates/board/src/verbs/templates.rs
ported crates/board/src/verbs/edit.rs
ported crates/board/src/verbs/arrange.rs
ported crates/board/src/verbs/clone.rs
ported crates/board/src/parity.rs
ported crates/board/tests/support/cases.rs
generated docs/FORMAT.md
generated schema/board-schema.json
generated docs/PARITY.md
generated vectors/widget/README.md
notice THIRD-PARTY-NOTICES.md
licence MIT
notice-line Copyright (c) 2026 Baden Ballard
notice-line Permission is hereby granted, free of charge, to any person obtaining a copy
notice-line The above copyright notice and this permission notice shall be included in all
notice-line THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
pointer NOTICE.md
source Board
names-source \b(ports?|ported|derived?|derives|comes?|taken|adapted|copied)\s+from\s+Board\b
scan .rs
scan .mjs
scan .js
scan .py
scan .sh
skip scripts/check-credit.sh
skip scripts/test-credit.sh
EOF
