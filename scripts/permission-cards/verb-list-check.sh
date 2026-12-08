#!/usr/bin/env bash
# The generic card's verb-list table is the Steward's list, row for row.
#
#   scripts/permission-cards/verb-list-check.sh <owner-card-verbs-0471.md>
#
# The list (`.k2/prds/owner-card-verbs-0471.md`, private) buckets every
# refusal an agent gets. Its K and N rows (§5's K, N and N/C tables, §4's
# rows whose bucket names K or N) must never reach the generic card
# `request.once`. The daemon test
# `permission::generic::verb_tests::generic_card_verb_list_k_and_n_rows_never_reach_request_once`
# probes each id in its VERB_LIST_K_N table. This check fails when an id is
# in the list but not the table, or in the table but not the list. Run it
# after the list changes; the test itself can't read a private file.
set -euo pipefail
MD="${1:?usage: verb-list-check.sh <owner-card-verbs-0471.md>}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TABLE="$ROOT/crates/k2-daemon/src/permission/generic_verb_tests.rs"
python3 -I - "$MD" "$TABLE" <<'PY'
import re, sys
md, table = open(sys.argv[1]).read(), open(sys.argv[2]).read()
want = set()
section = None
for line in md.splitlines():
    if line.startswith("## "):
        section = line
    if line.startswith("### "):
        sub = line
        continue
    if not line.startswith("| ") or line.startswith("| ID ") or line.startswith("| Row ") or line.startswith("|---"):
        continue
    cells = [c.strip() for c in line.strip().strip("|").split("|")]
    if section and section.startswith("## 5."):
        if re.match(r"### (K|N|N/C):", sub):
            want.add(cells[0])
    elif section and section.startswith("## 4."):
        bucket = cells[2]
        if re.search(r"(^|[^A-Za-z/])(K|N)([^A-Za-z/]|$)", bucket):
            want.add(cells[0])
start = table.index("const VERB_LIST_K_N")
end = table.index("];", start)
have = set(re.findall(r'\("([A-Z]+-[0-9A-Za-z-]+)", Probe::', table[start:end]))
missing, extra = sorted(want - have), sorted(have - want)
if missing or extra:
    print("verb list and VERB_LIST_K_N differ")
    print("  in the list, not the table:", missing)
    print("  in the table, not the list:", extra)
    sys.exit(1)
print(f"verb-list-check: {len(want)} K and N rows, all in the table")
PY
