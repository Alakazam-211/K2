#!/usr/bin/env bash
# A partner brand whose sign-in's name has an apostrophe (the test brand
# tests/fixtures/brand/ob: "O'Brien Account"): its copy of the shell CLI
# (scripts/build-cli.sh --brand, with scripts/brand/shell_words.py) parses,
# holds the name quoted for each place it lands, and prints it intact from
# every quoting bash has. The Rust copy (k2_brand::bridge::shell_for) has the
# same checks in crates/k2-brand/tests/login_quoting.rs.
#
# Hermetic: a temp folder, no daemon, no network. Run with:
#   bash tests/cli/brand_login_quoting.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
LOGIN="O'Brien Account"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t brand-login-quoting-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

echo "== the test brand's copy (build-cli --brand ob)"
if (cd "$ROOT" && K2_BRAND_DIR=tests/fixtures/brand/ob bash scripts/build-cli.sh --brand ob --out "$WORK/bw"); then
    ok "build-cli wrote the copy"
else
    bad "build-cli --brand ob"
fi
if bash -n "$WORK/bw" 2>"$WORK/parse.err"; then
    ok "bash parses the copy"
else
    bad "bash -n on the copy: $(head -3 "$WORK/parse.err")"
fi
for want in \
    "relay-only TURN through O'\\''Brien Account, no public port" \
    "print(\"Path B (through O'\\''Brien Account): not open here" \
    "echo \"the certificate) and tells O'Brien Account NOTHING"; do
    if grep -qF -- "$want" "$WORK/bw"; then ok "the copy holds: $want"; else bad "the copy lacks: $want"; fi
done

echo "== every quoting, through shell_words.py"
# The source as the shell spells the name (K2 Connect) in each quoting.
{
    printf '%s\n' "echo 'K2 Connect'"
    printf '%s\n' 'echo "K2 Connect"'
    printf '%s\n' "echo \$'K2 Connect'"
    printf '%s\n' 'echo K2 Connect'
    printf '%s\n' 'cat <<TXT' 'K2 Connect' 'TXT'
    printf '%s\n' "cat <<'TXT'" 'K2 Connect' 'TXT'
    printf '%s\n' 'x="$(echo "K2 Connect")"; echo "$x"'
    printf '%s\n' '# K2 Connect'
} >"$WORK/source.sh"
python3 "$ROOT/scripts/brand/shell_words.py" --names "Brightwater Desk" bw invalid.example.brightwater.desk box.brightwater.example.invalid "$LOGIN" \
    <"$WORK/source.sh" >"$WORK/words.sh"
got="$(env -i PATH=/usr/bin:/bin bash "$WORK/words.sh" 2>&1 || true)"
want="$(for _ in 1 2 3 4 5 6 7; do echo "$LOGIN"; done)"
if [ "$got" = "$want" ]; then
    ok "the name prints intact from all 7"
else
    bad "the name as printed:"
    printf '%s\n' "$got" >&2
fi

echo
echo "brand_login_quoting: $pass passed, $fail failed"
[ "$fail" = 0 ]
