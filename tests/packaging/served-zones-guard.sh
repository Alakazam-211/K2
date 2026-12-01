#!/usr/bin/env bash
# Tests for scripts/require-served-zones-build-env.sh: a release client
# build of our brand fails without the built-in partner zone list
# (VITE_K2_SERVED_ZONES), and nothing it prints holds the value. Example
# zones only. No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
G="$ROOT/scripts/require-served-zones-build-env.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

# guard <value or __unset__>: prints "<rc>\n<stdout+stderr>".
guard() {
    local rc=0 out
    if [ "$1" = "__unset__" ]; then
        out="$(env -u VITE_K2_SERVED_ZONES bash -c 'source "$1"; require_served_zones_build_env' _ "$G" 2>&1)" || rc=$?
    else
        out="$(VITE_K2_SERVED_ZONES="$1" bash -c 'source "$1"; require_served_zones_build_env' _ "$G" 2>&1)" || rc=$?
    fi
    printf '%s\n%s' "$rc" "$out"
}

echo "served-zones guard:"
r="$(guard __unset__)"
[ "${r%%$'\n'*}" = 1 ] && [[ "$r" == *"VITE_K2_SERVED_ZONES is not set"* ]] && [[ "$r" == *".env"* ]] \
    && pass "unset: a release build stops, saying where the value goes" || fail "unset" "$r"
r="$(guard "")"
[ "${r%%$'\n'*}" = 1 ] && pass "empty: stops" || fail "empty" "$r"
r="$(guard " , ,")"
[ "${r%%$'\n'*}" = 1 ] && [[ "$r" == *"holds no zone"* ]] && pass "only separators: stops" || fail "separators" "$r"

r="$(guard "partner.example, other.example partner.example")"
[ "${r%%$'\n'*}" = 0 ] && [[ "$r" == *"served zones: 2"* ]] && pass "a good list passes and says how many zones (2, once each)" || fail "good list" "$r"
[[ "$r" != *"partner.example"* && "$r" != *"other.example"* ]] && pass "the value is never printed" || fail "value printed" "$r"

for bad in "partner.example,bad_zone.example" "partner.example *.wild.example" "https://partner.example" "partner" "a..example"; do
    r="$(guard "$bad")"
    [ "${r%%$'\n'*}" = 1 ] && [[ "$r" == *"is malformed: entry "* ]] && pass "malformed ($bad): stops, naming the entry's position" || fail "malformed $bad" "$r"
    leak=0
    for part in bad_zone wild https partner.example; do
        [[ "$bad" == *"$part"* && "${r#*$'\n'}" == *"$part"* ]] && leak=1
    done
    [ "$leak" = 0 ] && pass "malformed ($bad): no entry's text in the message" || fail "malformed text leaked" "$r"
done

want="$(printf '%s' 'partner.example,other.example' | shasum -a 256 | awk '{print $1}')"
got="$(VITE_K2_SERVED_ZONES='partner.example,other.example' bash -c 'source "$1"; served_zones_sha256' _ "$G")"
[ "$got" = "$want" ] && pass "served_zones_sha256 is sha256 of the exact value" || fail "sha256" "$got != $want"

# The renderer reads the same rules (parseServedZones): a value this guard
# passes, the app accepts, and the reverse.
grep -q "VITE_K2_SERVED_ZONES" "$ROOT/src/renderer/lib/cross-brand-signin.ts" \
    && grep -q "is not a zone (like example.com)" "$ROOT/src/renderer/lib/cross-brand-signin.ts" \
    && pass "the renderer parses the same variable with the same rule" || fail "renderer rule" ""

echo ""
echo "served-zones-guard: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
