#!/usr/bin/env bash
# The full renderer suite, as CI runs it. When it fails, the names of the
# failing tests are the last lines: vitest prints them above its error
# blocks, and the log of a run this size is often read (or kept) from its
# end only.
#
#   bash scripts/ci/vitest.sh [vitest arguments...]
#
# Exits as vitest does. Run by checks.sh's web part and checks.yml.
set -euo pipefail
cd "$(dirname "$0")/../.."
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
rc=0
bunx vitest run --reporter=dot --reporter=json --outputFile.json="$T/result.json" "$@" || rc=$?
[ "$rc" != 0 ] || exit 0
echo ""
python3 -I - "$T/result.json" "$PWD" <<'PY' || true
import json, os, sys
try:
    doc = json.load(open(sys.argv[1], encoding="utf-8"))
except (OSError, ValueError) as e:
    sys.exit(f"vitest failed and left no result file ({e}): its own lines above say why")
rows = []
for f in doc.get("testResults", []):
    name = os.path.relpath(f.get("name", "?"), sys.argv[2])
    failed = [t for t in f.get("assertionResults", []) if t.get("status") == "failed"]
    for t in failed:
        why = ((t.get("failureMessages") or [""])[0].strip().splitlines() or [""])[0]
        rows.append(f"{name} > {t.get('fullName', '?')}\n      {why[:300]}")
    if not failed and f.get("status") == "failed":
        why = ((f.get("message") or "").strip().splitlines() or [""])[0]
        rows.append(f"{name} (the file itself failed)\n      {why[:300]}")
print(f"vitest: {len(rows)} failing:" if rows else "vitest failed with no failing test: an unhandled error, above")
for r in rows:
    print(f"  FAIL {r}")
PY
exit "$rc"
