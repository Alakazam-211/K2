#!/usr/bin/env bash
# A partner brand whose product name has a space (brand/xy: "Globex Desk"):
# its copy of the shell CLI (scripts/build-cli.sh --brand, with
# scripts/brand/shell_words.py) must parse AND run: prelude.sh's
# `_K2_PRODUCT_NAME=` line is quoted.
# The Rust copy (k2_brand::bridge::shell_for) has the matching check in
# crates/k2-brand/tests/login_quoting.rs.
#
# Hermetic: a temp folder, no daemon, no network. Run with:
#   bash tests/cli/brand_product_quoting.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PRODUCT="Globex Desk"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

finished=0
WORK="$(mktemp -d "${TMPDIR:-/tmp}/brand-product-quoting-XXXXXX")"
cleanup() {
    local rc=$?
    trap - EXIT
    [ -n "${WORK:-}" ] && rm -rf "$WORK"
    if [ "$rc" -eq 0 ] && [ "$finished" -ne 1 ]; then
        rc=1
    fi
    exit "$rc"
}
trap cleanup EXIT

echo "== brand xy's shell copy (build-cli --brand xy)"
if (cd "$ROOT" && env -u K2_BRAND_DIR bash scripts/build-cli.sh --brand xy --out "$WORK/xy" >/dev/null); then
    ok "build-cli wrote brand xy's copy"
else
    bad "build-cli --brand xy"
fi

if bash -n "$WORK/xy" 2>"$WORK/parse.err"; then
    ok "bash -n parses brand xy's copy"
else
    bad "bash -n on brand xy's copy: $(head -3 "$WORK/parse.err")"
fi

if grep -qxF "_K2_PRODUCT_NAME=\"$PRODUCT\"" "$WORK/xy"; then
    ok "brand xy's copy quotes _K2_PRODUCT_NAME"
else
    bad "brand xy's copy lacks _K2_PRODUCT_NAME=\"$PRODUCT\" (found: $(grep -m1 '^_K2_PRODUCT_NAME=' "$WORK/xy" || echo '<missing>'))"
fi

echo "== running brand xy's shell copy executes prelude cleanly"
set +e
study_out="$(env -i PATH=/usr/bin:/bin HOME="$WORK" bash "$WORK/xy" study 2>"$WORK/study.err")"
study_rc=$?
set -e
study_err="$(cat "$WORK/study.err")"
if [ "$study_rc" = 0 ] && [ -z "$study_err" ] && [[ "$study_out" == *"xy study"* ]] && [[ "$study_out" == *"$PRODUCT"* ]]; then
    ok "xy study exited 0 cleanly with brand product and cli name"
else
    bad "xy study failed: rc=$study_rc err=$(printf '%q' "$study_err")"
fi

set +e
warn_out="$(env -i PATH=/usr/bin:/bin HOME="$WORK" bash "$WORK/xy" server-login agents-nopasswd on 2>&1)"
warn_rc=$?
set -e
if [ "$warn_rc" = 1 ] && [[ "$warn_out" == *"turn off ${PRODUCT}'s protections"* ]]; then
    ok "xy server-login agents-nopasswd on expanded _K2_PRODUCT_NAME to '$PRODUCT' at runtime"
else
    bad "xy server-login agents-nopasswd on failed: rc=$warn_rc out=$(printf '%q' "$warn_out")"
fi

echo "== prelude sets _K2_PRODUCT_NAME and _K2_NO_CARD_FEEDBACK intact"
sed -n '1,/^export _K2_NO_CARD_FEEDBACK$/p' "$WORK/xy" >"$WORK/prelude_head.sh"
set +e
eval_out="$(env -i PATH=/usr/bin:/bin HOME="$WORK" bash -c 'source "$1" && printf "%s\n%s\n" "$_K2_PRODUCT_NAME" "$_K2_NO_CARD_FEEDBACK"' _ "$WORK/prelude_head.sh" 2>"$WORK/eval.err")"
eval_rc=$?
set -e
eval_err="$(cat "$WORK/eval.err")"
want_feedback="If you think this should be possible, tell the ${PRODUCT} team: xy send-feedback \"<what you were trying to do>\""
want_eval="$(printf '%s\n%s' "$PRODUCT" "$want_feedback")"
if [ "$eval_rc" = 0 ] && [ -z "$eval_err" ] && [ "$eval_out" = "$want_eval" ]; then
    ok "prelude sets _K2_PRODUCT_NAME='$PRODUCT' and _K2_NO_CARD_FEEDBACK intact"
else
    bad "prelude evaluation failed: rc=$eval_rc err=$(printf '%q' "$eval_err") got=$(printf '%q' "$eval_out")"
fi

echo
echo "brand_product_quoting: $pass passed, $fail failed"
finished=1
[ "$fail" = 0 ]
