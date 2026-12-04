#!/usr/bin/env bash
# `k2 doc <edit> --wait[=SECS]` (0.47.1): on 429 rate_limited the CLI waits
# the daemon's retryAfterMs and sends again (`_doc_call`'s loop through
# `_doc_wait_retry`); past --wait's budget it gives up loudly (exit 2,
# code rate_limited); without --wait a 429 is answered once.
#
# How: `_doc_die`, `_doc_wait_retry` and `_doc_call` are read out of cli/k2
# and run with a stand-in `cli_send_json` that answers from a script. No
# daemon, no network, no HOME. (The native binary's side:
# crates/k5-cli/src/families/doc/live.rs, wait_* tests.)
# Run with: bash tests/cli/doc_wait_retry.sh
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-doc-wait-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

fn() {
    local def
    def="$(sed -n "/^$1() {\$/,/^}\$/p" "$CLI_BASH_SOURCE")"
    [ -n "$def" ] || { echo "FAIL: no $1 in $CLI_BASH_SOURCE" >&2; exit 1; }
    printf '%s\n' "$def"
}
DEFS="$(fn _doc_die; fn _doc_wait_retry; fn _doc_call)"

# run <wait-secs> <answer>...: one _doc_call in a child shell whose
# cli_send_json gives the answers in turn (each "BODY|STATUS"; the last
# one repeats). Sets RC, OUT (status, body, tries, waited, sends), ERR, MS.
run() {
    local wait="$1"; shift
    printf '%s\n' "$@" > "$WORK/answers"
    : > "$WORK/sent"
    local t0 t1
    t0="$(python3 -c 'import time; print(int(time.monotonic() * 1000))')"
    set +e
    OUT="$(WORK="$WORK" WAIT="$wait" DEFS="$DEFS" bash -c '
set -u
eval "$DEFS"
_doc_fail() { echo "doc_fail $_DOC_STATUS"; exit 7; }
cli_send_json() {
    echo x >> "$WORK/sent"
    local n; n="$(wc -l < "$WORK/sent")"
    local total; total="$(wc -l < "$WORK/answers")"
    [ "$n" -le "$total" ] || n="$total"
    local a; a="$(sed -n "${n}p" "$WORK/answers")"
    printf "%s\n%s" "${a%|*}" "${a##*|}"
}
_DOC_WAIT="$WAIT"; _DOC_WAITED_MS=0; _DOC_WAIT_TRIES=0; _DOC_JSON=0
_doc_call POST /cli/docs/tool "{}"
echo "status=$_DOC_STATUS tries=$_DOC_WAIT_TRIES waited=$_DOC_WAITED_MS"
' 2>"$WORK/err")"
    RC=$?
    set -e
    t1="$(python3 -c 'import time; print(int(time.monotonic() * 1000))')"
    MS=$((t1 - t0))
    ERR="$(cat "$WORK/err")"
    SENT="$(wc -l < "$WORK/sent" | tr -d ' ')"
}

LIMIT() { printf '{"ok":false,"error":{"code":"rate_limited","hint":"too many edits","retryAfterMs":%s}}|429' "$1"; }

# 1. Two 429s waited out, the third send lands.
run 5 "$(LIMIT 200)" "$(LIMIT 150)" '{"ok":true}|200'
[ "$RC" -eq 0 ] && ok "--wait: exit 0 after the retries" || bad "--wait: exit $RC: $OUT / $ERR"
[ "$OUT" = "status=200 tries=2 waited=350" ] && ok "--wait: sent again twice, waited 350 ms" || bad "--wait: $OUT"
[ "$SENT" = 3 ] && ok "--wait: three sends" || bad "--wait: $SENT sends"
[ "$MS" -ge 350 ] && ok "--wait: really slept ($MS ms)" || bad "--wait: only $MS ms passed"
case "$ERR" in *"note: rate-limited; sending again in 0.200s (--wait)"*) ok "--wait: says it waits" ;; *) bad "--wait: no note: $ERR" ;; esac

# 2. Past the budget: gives up loudly, exit 2, rate_limited.
run 1 "$(LIMIT 700)"
[ "$RC" -eq 2 ] && ok "give up: exit 2" || bad "give up: exit $RC: $OUT / $ERR"
[ "$SENT" = 2 ] && ok "give up: one wait (700 ms), then 1400 ms would pass 1 s" || bad "give up: $SENT sends"
case "$ERR" in *"Error: still rate-limited after 2 tries: gave up waiting (--wait=1s"*) ok "give up: the message" ;; *) bad "give up: stderr: $ERR" ;; esac
case "$ERR" in *'"code": "rate_limited"'*) ok "give up: code rate_limited" ;; *) bad "give up: no rate_limited code: $ERR" ;; esac

# 3. No --wait: the 429 is the answer, sent once (_doc_fail).
run 0 "$(LIMIT 50)"
[ "$RC" -eq 7 ] && [ "$SENT" = 1 ] && ok "no --wait: one send, the 429 fails" || bad "no --wait: rc $RC, $SENT sends: $OUT"

# 4. A 429 without retryAfterMs is not waited out.
run 5 '{"ok":false,"error":{"code":"rate_limited"}}|429'
[ "$RC" -eq 7 ] && [ "$SENT" = 1 ] && ok "no retryAfterMs: one send" || bad "no retryAfterMs: rc $RC, $SENT sends"

# 5. Another error is never retried.
run 5 '{"ok":false,"error":{"code":"conflict","retryAfterMs":10}}|409'
[ "$RC" -eq 7 ] && [ "$SENT" = 1 ] && ok "409: one send" || bad "409: rc $RC, $SENT sends"

echo "doc_wait_retry: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
