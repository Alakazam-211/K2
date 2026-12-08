#!/usr/bin/env bash
# The generic card's verb-list gate: the Steward's private list of every
# refusal an agent gets (.k2/prds/owner-card-verbs-0471.md, gitignored)
# against the daemon's VERB_LIST_K_N table, by verb-list-check.sh.
#
#   bash scripts/permission-cards/verb-list-gate.sh [--require-list]
#
# The list: $K2_VERB_LIST, else .k2/prds/owner-card-verbs-0471.md in this
# checkout. A release run sets K2_VERB_LIST_REQUIRED=1 (release.sh Step
# 0.5), or pass --require-list: then a missing or empty list FAILS, never
# passes or skips. Anywhere else (a builder's worktree has no .k2/prds) a
# missing list is a loud notice on stderr and exit 0, the way the private
# names gate (scripts/private-names-gate.py) treats its list.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
required="${K2_VERB_LIST_REQUIRED:-0}"
for a in "$@"; do
    case "$a" in
        --require-list) required=1 ;;
        *) echo "verb-list-gate: unknown argument: $a" >&2; exit 2 ;;
    esac
done
case "$required" in
    0|1) ;;
    *) echo "verb-list-gate: K2_VERB_LIST_REQUIRED must be 0 or 1 (got $required)" >&2; exit 2 ;;
esac
list="${K2_VERB_LIST:-$ROOT/.k2/prds/owner-card-verbs-0471.md}"
if [ ! -s "$list" ]; then
    if [ "$required" = 1 ]; then
        echo "verb-list-gate: FAILED: the private verb list is required (a release run) and is missing or empty: $list" >&2
        echo "  Put the Steward's owner-card-verbs-0471.md there, or point K2_VERB_LIST at it." >&2
        exit 1
    fi
    echo "verb-list-gate: SKIPPED (not a release run): no private verb list at $list; the generic card's K and N rows were NOT checked against it." >&2
    exit 0
fi
bash "$ROOT/scripts/permission-cards/verb-list-check.sh" "$list"
