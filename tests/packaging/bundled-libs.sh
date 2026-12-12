#!/usr/bin/env bash
# Tests for scripts/ci/bundled-libs.py: the real tree passes, and a tree
# where a bundled library is behind the app's fails, naming it. A scratch
# copy of the files the check reads. No network, no npm. No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CHECK="$ROOT/scripts/ci/bundled-libs.py"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
MERMAID=src/renderer/public/vendor/mermaid.min.js
PURIFY="$(cd "$ROOT" && echo src/renderer/zen-lib/dompurify@*/purify.min.js)"
FILES="bun.lock scripts/zen-lib/vendor-package.json src/shared/zen-lib.json $MERMAID $PURIFY"
fresh() {
    rm -rf "$T/t"
    local f
    for f in $FILES; do
        mkdir -p "$T/t/$(dirname "$f")"
        cp "$ROOT/$f" "$T/t/$f"
    done
}
# edit <file> <python expression on s>: a change that must change the file.
edit() {
    python3 -I - "$T/t/$1" "$2" <<'PY'
import re, sys
p = sys.argv[1]
s = open(p, encoding="utf-8", errors="surrogateescape").read()
new = eval(sys.argv[2])
assert new != s, "the edit changed nothing"
open(p, "w", encoding="utf-8", errors="surrogateescape").write(new)
PY
}
TODAY=2026-12-12
ok_case() { # <what> [today]
    local out rc=0
    out="$(python3 -I "$CHECK" --root "$T/t" --today "${2:-$TODAY}" 2>&1)" || rc=$?
    [ "$rc" = 0 ] && pass "$1" || fail "$1" "rc=$rc $out"
}
bad_case() { # <what> <words> [today]
    local out rc=0
    out="$(python3 -I "$CHECK" --root "$T/t" --today "${3:-$TODAY}" 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$2"* ]] && pass "$1" || fail "$1" "rc=$rc, want 1 and: $2; got: $out"
}

rc=0; out="$(python3 -I "$CHECK" 2>&1)" || rc=$?
[ "$rc" = 0 ] && pass "the real tree passes today ($out)" || fail "the real tree" "rc=$rc $out"
fresh; ok_case "the scratch copy passes"

APP="$(sed -n 's/^    "dompurify": \["dompurify@\([0-9.]*\)".*/\1/p' "$ROOT/bun.lock")"
[ -n "$APP" ] || { echo "FAIL: no dompurify in bun.lock" >&2; exit 1; }
# What went wrong after 0.47.0: the app moved, the widget library didn't.
fresh; edit bun.lock 's.replace("dompurify@'"$APP"'", "dompurify@3.99.0")'
bad_case "the app's dompurify moved on: the widget library's pin is named" "scripts/zen-lib/vendor-package.json: dompurify $APP, the app has 3.99.0"
bad_case "and so is the served file" "$PURIFY: holds dompurify $APP, the app has 3.99.0"
fresh; edit "$PURIFY" 's.replace("@license DOMPurify '"$APP"'", "@license DOMPurify 3.4.17")'
bad_case "an old file under a new pin fails" "holds dompurify 3.4.17, the app has $APP"
fresh; edit src/shared/zen-lib.json 're.sub(r"(\"id\": \"dompurify\",\s*\"version\": \")[^\"]*", r"\g<1>3.4.17", s)'
bad_case "a pin with no vendor run fails" "src/shared/zen-lib.json: holds dompurify 3.4.17, pinned $APP"
# Another line is the widget library's own choice.
fresh; edit bun.lock 's.replace("\"marked@16.", "\"marked@99.")'
ok_case "another major in the app asks for nothing"
# Inlined in a prebuilt file.
fresh; edit "$MERMAID" 's.replace("@license DOMPurify 3.4.0", "@license DOMPurify 3.3.9")'
bad_case "another old copy in the prebuilt Mermaid is not the allowed one" "$MERMAID: holds dompurify 3.3.9"
fresh; edit "$MERMAID" 's.replace("@license DOMPurify 3.4.0", "@license DOMPurify '"$APP"'")'
bad_case "an allowed row nothing needs fails" "take the row out"
fresh; bad_case "an allowed copy past its review date fails" "was allowed until" 2027-01-16
bad_case "an allowed copy more than 90 days out fails" "more than 90 days out" 2026-10-01
# The check must read something.
fresh; : > "$T/t/$MERMAID"; : > "$T/t/$PURIFY"
bad_case "no banner found fails" "the check reads nothing"

echo ""
echo "bundled-libs: $pass passed, $fail failed"
[ "$fail" = 0 ]
