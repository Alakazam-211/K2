#!/usr/bin/env bash
# assert_daemon_oauth_not_placeholder (scripts/require-mail-oauth-build-env.sh):
# the real values baked whole pass; the secret split into 8-byte pieces (an
# x86_64 build's immediates, 0.47.0 dry run) passes; a missing or partial
# secret fails. Fake values only.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d "${TMPDIR:-/tmp}/k2-oauth-bake.XXXXXX")"; trap 'rm -rf "$T"' EXIT
pass=0 fail=0
ok() { echo "  PASS: $1"; pass=$((pass+1)); }
no() { echo "  FAIL: $1"; fail=$((fail+1)); }
ID="1234567890-abcdefghijklmnopqrstuvwxyzABCDEF.apps.googleusercontent.example"
SEC="FAKE-SECRET-ZYXWVUTSRQPONMLKJIHGFED"   # 35 bytes, like the real one; no real prefix, no text shared with ID
run() { # <bin> -> rc
    ( export K2_GMAIL_CLIENT_ID="$ID" K2_GMAIL_CLIENT_SECRET="$SEC" K2_REQUIRE_MICROSOFT_OAUTH=0
      # shellcheck source=/dev/null
      source "$ROOT/scripts/require-mail-oauth-build-env.sh" >/dev/null 2>&1
      assert_daemon_oauth_not_placeholder "$1" ) >/dev/null 2>&1
}
printf 'junk%sjunk%sjunk' "$ID" "$SEC" > "$T/whole"
run "$T/whole" && ok "whole id and secret" || no "whole id and secret"
# The x86 shape: the id whole, the secret as 8-byte pieces with code between.
{ printf 'x%sx' "$ID"; for i in 0 8 16 24; do printf '\x48\xb8%s' "${SEC:i:8}"; done; printf '\x48\xb8%s' "${SEC:27:8}"; } > "$T/split"
run "$T/split" && ok "secret in 8-byte pieces (x86_64 immediates)" || no "secret in 8-byte pieces"
# The real Intel shape: four 8-byte pieces, then the last 3 bytes in a 4-byte store.
{ printf 'x%sx' "$ID"; for i in 0 8 16 24; do printf '\x48\xb8%s' "${SEC:i:8}"; done; printf '\xc7\x40%s' "${SEC:31:4}"; } > "$T/split4"
run "$T/split4" && ok "secret's tail in a 4-byte store" || no "secret's tail in a 4-byte store"
{ printf 'x%sx' "$ID"; for i in 0 8 16; do printf '\x48\xb8%s' "${SEC:i:8}"; done; } > "$T/partial"
run "$T/partial" && no "a secret missing its last pieces must fail" || ok "a secret missing its last pieces fails"
printf 'x%sxREPLACE_ME' "$ID" > "$T/placeholder"
run "$T/placeholder" && no "no secret must fail" || ok "no secret fails"
printf 'x%sx' "$SEC" > "$T/noid"
run "$T/noid" && no "no id must fail" || ok "no id fails"
echo "mail-oauth-bake-check: $pass passed, $fail failed"
[ "$fail" = 0 ]
