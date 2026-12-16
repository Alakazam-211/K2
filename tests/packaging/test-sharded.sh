#!/usr/bin/env bash
# Offline stubbed tests for scripts/ci/test-sharded.sh.
# Uses a stub compute CLI in a temp directory — submits zero real jobs.
set -euo pipefail
unset K2_COMPUTE_AVOID K2_BIN TEST_SHARDED_POLL_SLEEP K2_JOB_CPUS \
      TEST_SHARDED_CANCEL_VERIFY_ATTEMPTS TEST_SHARDED_CANCEL_VERIFY_SLEEP || true

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
WRAPPER="$ROOT/scripts/ci/test-sharded.sh"

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/k2-test-sharded-ut.XXXXXX")"
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT

STUB="$TMP/stub-k2"
cat > "$STUB" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$STUB_CALLS"
[ "${1:-}" = "compute" ] || { echo "unexpected verb: $*" >&2; exit 2; }
case "${2:-}" in
    run)
        n=$(( $(cat "$STUB_DIR/count" 2>/dev/null || echo 0) + 1 ))
        echo "$n" > "$STUB_DIR/count"
        job="$(printf 'job-%03d-shard' "$n")"
        if [ "${STUB_SUBMIT_FAIL_ON:-0}" = "$n" ]; then
            echo '{"error":"queue_full"}' >&2
            exit 3
        fi
        if [ "${STUB_SUBMIT_EMPTY_JOB:-0}" = "$n" ]; then
            printf '{"job":""}\n'
            exit 0
        fi
        if [ "${STUB_SUBMIT_NULL_JOB:-0}" = "$n" ]; then
            printf '{"job":null}\n'
            exit 0
        fi
        printf '%s\n' "$*" > "$STUB_DIR/$job.args"
        if [ "${STUB_SUBMIT_PRINT_THEN_SLEEP_ON:-0}" = "$n" ]; then
            if [ "${STUB_SUBMIT_JSON:-0}" = "1" ]; then
                printf '{"job":"%s"}\n' "$job"
            else
                printf '%s\n' "$job"
            fi
            touch "$STUB_DIR/submitting-$n"
            sleep "${STUB_SUBMIT_SLEEP_SECS:-0.8}"
            if [ "${STUB_SUBMIT_NONZERO_AFTER_PRINT:-0}" = "$n" ]; then
                echo '{"error":"post_submit_get_failed"}' >&2
                exit 3
            fi
            exit 0
        fi
        if [ "${STUB_SUBMIT_SLEEP_ON:-0}" = "$n" ]; then
            touch "$STUB_DIR/submitting-$n"
            sleep "${STUB_SUBMIT_SLEEP_SECS:-0.8}"
        fi
        if [ "${STUB_SUBMIT_JSON:-0}" = "1" ]; then
            printf '{"job":"%s"}\n' "$job"
        else
            printf '%s\n' "$job"
        fi
        if [ "${STUB_SUBMIT_NONZERO_AFTER_PRINT:-0}" = "$n" ]; then
            echo '{"error":"post_submit_get_failed"}' >&2
            exit 3
        fi
        ;;
    wait)
        wn=$(( $(cat "$STUB_DIR/wait_count" 2>/dev/null || echo 0) + 1 ))
        echo "$wn" > "$STUB_DIR/wait_count"
        if [ "${STUB_WAIT_FAIL_ONCE:-0}" = "1" ] && [ "$wn" -eq 1 ]; then
            echo '{"error":"transient"}' >&2
            exit 3
        fi
        if [ "${STUB_WAIT_SLEEP:-0}" != "0" ]; then
            touch "$STUB_DIR/waiting"
            sleep "$STUB_WAIT_SLEEP"
        fi
        exit 0
        ;;
    get)
        job="$3"
        idx="${job#job-}"
        idx="${idx%%-*}"
        idx=$((10#$idx))
        if [ -f "$STUB_DIR/$job.cancelled_state" ]; then
            printf '{"job":"%s","node":"node-%d","state":"cancelled","exit":null,"durationSecs":5}\n' "$job" "$idx"
            exit 0
        fi
        if [ "${STUB_KEEP_RUNNING:-0}" = "1" ]; then
            printf '{"job":"%s","node":"node-1","state":"running","exit":null,"durationSecs":5}\n' "$job"
            exit 0
        fi
        if [ "${STUB_PREPARING_ONCE_SHARD:-0}" = "$idx" ]; then
            wn="$(cat "$STUB_DIR/wait_count" 2>/dev/null || echo 0)"
            if [ "$wn" -lt 2 ]; then
                printf '{"job":"%s","node":"node-%d","state":"preparing","exit":null,"durationSecs":3}\n' "$job" "$idx"
                exit 0
            fi
        fi
        if [ "${STUB_PREPARING_ALWAYS_SHARD:-0}" = "$idx" ]; then
            printf '{"job":"%s","node":"node-%d","state":"preparing","exit":null,"durationSecs":3}\n' "$job" "$idx"
            exit 0
        fi
        if [ "${STUB_WAIT_FAIL_ONCE:-0}" = "1" ]; then
            wn="$(cat "$STUB_DIR/wait_count" 2>/dev/null || echo 0)"
            if [ "$wn" -lt 2 ]; then
                printf '{"job":"%s","node":"node-%d","state":"running","exit":null,"durationSecs":5}\n' "$job" "$idx"
                exit 0
            fi
        fi
        if [ "${STUB_UNKNOWN_STATE_SHARD:-0}" = "$idx" ]; then
            printf '{"job":"%s","node":"node-%d","state":"lost","exit":null,"endedAt":null,"reason":"host\\tdown\\nnow","durationSecs":12}\n' "$job" "$idx"
            exit 0
        fi
        if [ "${STUB_FAIL_SHARD:-0}" = "$idx" ]; then
            printf '{"job":"%s","node":"node-%d","state":"done","exit":1,"durationSecs":42,"endedAt":"2026-12-16T00:00:00Z"}\n' "$job" "$idx"
            exit 0
        fi
        if [ "${STUB_OPEN_OTHER_THAN:-0}" != "0" ] && [ "$idx" != "$STUB_OPEN_OTHER_THAN" ]; then
            printf '{"job":"%s","node":"node-%d","state":"running","exit":null,"durationSecs":10}\n' "$job" "$idx"
            exit 0
        fi
        printf '{"job":"%s","node":"node-%d","state":"done","exit":0,"durationSecs":%d,"endedAt":"2026-12-16T00:00:00Z"}\n' "$job" "$idx" "$((idx * 15))"
        ;;
    logs)
        job="$3"
        idx="${job#job-}"
        idx="${idx%%-*}"
        idx=$((10#$idx))
        if [ "${STUB_RUST_EMPTY:-0}" = "1" ]; then
            echo "Summary [ 0.010s ] 0 tests run: 0 passed, 0 skipped"
            exit 0
        fi
        if [ -n "${STUB_RUST_ONLY_SHARD:-}" ]; then
            if [ "$idx" = "$STUB_RUST_ONLY_SHARD" ]; then
                echo "Summary [ 0.420s ] 12 tests run: 12 passed, 0 skipped"
            else
                echo "Summary [ 0.010s ] 0 tests run: 0 passed, 0 skipped"
            fi
            exit 0
        fi
        if [ "${STUB_RUST_PASS_LOGS:-0}" = "1" ]; then
            echo "Summary [ 0.250s ] 5 tests run: 5 passed, 0 skipped"
            exit 0
        fi
        echo "FAIL_LOG_MARKER for $job: expected 1 to be 2"
        ;;
    cancel)
        job="$3"
        cn=$(( $(cat "$STUB_DIR/cancel_attempts.$job" 2>/dev/null || echo 0) + 1 ))
        echo "$cn" > "$STUB_DIR/cancel_attempts.$job"
        echo "$job" >> "$STUB_DIR/cancel_attempts.all"
        if [ "${STUB_CANCEL_ALWAYS_FAIL:-}" = "$job" ]; then
            echo '{"error":"node_unreachable"}' >&2
            exit 3
        fi
        echo "$job" >> "$STUB_DIR/cancelled"
        # Deferred cancel: CLI exits 0 ("delivered when node reconnects") while
        # job state stays running until the node reconnects.
        if [ "${STUB_CANCEL_DEFERRED:-}" != "$job" ]; then
            touch "$STUB_DIR/$job.cancelled_state"
        fi
        echo '{"ok":true}'
        ;;
    *)
        echo "unexpected compute subcommand: $*" >&2
        exit 2
        ;;
esac
SH
chmod +x "$STUB"

SHA="1111111111111111111111111111111111111111"

new_case() {
    local name="$1"
    CASE_DIR="$TMP/$name"
    mkdir -p "$CASE_DIR"
    export STUB_DIR="$CASE_DIR"
    export STUB_CALLS="$CASE_DIR/calls.log"
    export TEST_SHARDED_CANCEL_VERIFY_SLEEP=0
    : > "$STUB_CALLS"
    unset STUB_SUBMIT_FAIL_ON STUB_SUBMIT_SLEEP_ON STUB_SUBMIT_SLEEP_SECS \
          STUB_SUBMIT_PRINT_THEN_SLEEP_ON STUB_SUBMIT_NONZERO_AFTER_PRINT STUB_SUBMIT_JSON \
          STUB_SUBMIT_EMPTY_JOB STUB_SUBMIT_NULL_JOB \
          STUB_WAIT_SLEEP STUB_WAIT_FAIL_ONCE STUB_KEEP_RUNNING \
          STUB_PREPARING_ONCE_SHARD STUB_PREPARING_ALWAYS_SHARD \
          STUB_FAIL_SHARD STUB_OPEN_OTHER_THAN STUB_UNKNOWN_STATE_SHARD \
          STUB_RUST_EMPTY STUB_RUST_ONLY_SHARD STUB_RUST_PASS_LOGS \
          STUB_CANCEL_ALWAYS_FAIL STUB_CANCEL_DEFERRED TEST_SHARDED_POLL_SLEEP || true
}

echo "test-sharded.sh (offline stubbed):"

# 1. Vitest 4-shard happy path + direct --detach (no --json) + --avoid dedup
new_case vitest-ok
rc=0
K2_COMPUTE_AVOID="node-a,node-b node-c" bash "$WRAPPER" \
    --suite vitest --shards 4 --sha "$SHA" \
    --avoid node-b --avoid node-d \
    --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] \
    && [ "$(grep -c '^compute run ' "$STUB_CALLS")" = 4 ] \
    && grep -q -- '--detach -- ' "$CASE_DIR/job-001-shard.args" \
    && ! grep -q -- '--json' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '--shard=1/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '--shard=2/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-002-shard.args" \
    && grep -q -- '--shard=3/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-003-shard.args" \
    && grep -q -- '--shard=4/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-004-shard.args" \
    && grep -q -- '--avoid node-a --avoid node-b --avoid node-c --avoid node-d ' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '--cpus 4 --mem 6G --needs node@22,bun' "$CASE_DIR/job-001-shard.args" \
    && ! grep -q -- '--cache' "$STUB_CALLS" \
    && grep -q 'PASS (4/4 shards passed' "$CASE_DIR/out.log"; then
    ok "vitest 4 shards: direct --detach (no --json), exact --shard=I/4, --avoid dedup, defaults, no --cache"
else
    bad "vitest-ok" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/out.log")"
fi

# 1b. JSON submit output compatibility ({"job":"..."})
new_case submit-json-compat
export STUB_SUBMIT_JSON=1
rc=0
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] && grep -q 'PASS (2/2 shards passed' "$CASE_DIR/out.log"; then
    ok "parses JSON {\"job\":\"...\"} submit output for compatibility"
else
    bad "submit-json-compat" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

# 2. Leading-zero numeric values refused loudly (zero jobs submitted)
new_case leading-zeros
for bad_s in 0 00 08 09 17 abc; do
    rc=0; bash "$WRAPPER" --suite vitest --shards "$bad_s" --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/s-$bad_s.log" 2>&1 || rc=$?
    if [ "$rc" = 2 ] && [ ! -s "$STUB_CALLS" ]; then
        ok "refuses --shards $bad_s loudly (exit 2, zero jobs)"
    else
        bad "shards $bad_s" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/s-$bad_s.log")"
    fi
done
for bad_w in 0 00 08 09 abc; do
    rc=0; bash "$WRAPPER" --suite vitest --max-wait-min "$bad_w" --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/w-$bad_w.log" 2>&1 || rc=$?
    if [ "$rc" = 2 ] && [ ! -s "$STUB_CALLS" ]; then
        ok "refuses --max-wait-min $bad_w loudly (exit 2, zero jobs)"
    else
        bad "max-wait-min $bad_w" "rc=$rc out=$(cat "$CASE_DIR/w-$bad_w.log")"
    fi
done

# 3. Refuses --cache with --suite vitest loudly (zero jobs submitted)
new_case vitest-cache-refused
rc=0
bash "$WRAPPER" --suite vitest --shards 4 --sha "$SHA" --cache vitest-cache --k2-bin "$STUB" \
    > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 2 ] && [ ! -s "$STUB_CALLS" ] && grep -qi 'refusing --cache with --suite vitest' "$CASE_DIR/out.log"; then
    ok "refuses --cache with --suite vitest loudly (exit 2, zero jobs submitted)"
else
    bad "vitest-cache-refused" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/out.log")"
fi

# 4. Refuses vitest extra-arg guardrails (retries, isolate=false/0, poolOptions.*.isolate, --shard)
new_case vitest-guardrails
vg_ok=1
for pair in "--retry 2" "--retry=1" "--no-isolate" "--isolate=false" "--isolate=0" \
            "--isolate false" "--isolate 0" "--poolOptions.threads.isolate=false" \
            "--poolOptions.forks.isolate false" "--shard=1/2" "--shard 1/2"; do
    rc=0
    # shellcheck disable=SC2086
    bash "$WRAPPER" --suite vitest --sha "$SHA" --k2-bin "$STUB" -- $pair > "$CASE_DIR/vg.log" 2>&1 || rc=$?
    if [ "$rc" != 2 ] || [ -s "$STUB_CALLS" ]; then
        bad "vitest guardrail '$pair'" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/vg.log")"
        vg_ok=0
    fi
done
[ "$vg_ok" = 1 ] && ok "refuses all vitest guardrail bypasses (--retry, --isolate false/0, --poolOptions.*.isolate, --shard)"

# 5. Refuses rust extra-arg guardrails (--retries, --partition) and multi-shard --cache
new_case rust-guardrails
rg_ok=1
for pair in "--retries 2" "--retries=1" "--partition count:1/2" "--partition=hash:1/2"; do
    rc=0
    # shellcheck disable=SC2086
    bash "$WRAPPER" --suite rust --shards 2 --sha "$SHA" --k2-bin "$STUB" -- $pair > "$CASE_DIR/rg.log" 2>&1 || rc=$?
    if [ "$rc" != 2 ] || [ -s "$STUB_CALLS" ]; then
        bad "rust guardrail '$pair'" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/rg.log")"
        rg_ok=0
    fi
done
rc=0; bash "$WRAPPER" --suite rust --shards 2 --sha "$SHA" --cache rust-cache --k2-bin "$STUB" > "$CASE_DIR/rcache.log" 2>&1 || rc=$?
if [ "$rc" != 2 ] || [ -s "$STUB_CALLS" ]; then
    bad "rust multi-shard --cache" "rc=$rc out=$(cat "$CASE_DIR/rcache.log")"
    rg_ok=0
fi
[ "$rg_ok" = 1 ] && ok "refuses rust --retries, --partition, and multi-shard --cache (exit 2, zero jobs)"

# 6. Rust nextest sharding (3 shards + node@22 in needs) and single-shard --cache allowed
new_case rust-ok
export STUB_RUST_PASS_LOGS=1
rc=0
bash "$WRAPPER" --suite rust --shards 3 --sha "$SHA" --package k2-core --package k2-daemon \
    --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] \
    && [ "$(grep -c '^compute run ' "$STUB_CALLS")" = 3 ] \
    && grep -q -- '--partition hash:2/3 --no-tests=pass -p k2-core -p k2-daemon' "$CASE_DIR/job-002-shard.args" \
    && grep -q -- '--cpus 6 --mem 24G --needs cargo-nextest,cmake@3,node@22,' "$CASE_DIR/job-001-shard.args" \
    && ! grep -q 'rust@stable' "$STUB_CALLS" \
    && grep -q '15 tests run' "$CASE_DIR/out.log"; then
    ok "rust 3 shards: nextest --partition hash:I/3, -p packages, node@22 need, 15 tests counted"
else
    bad "rust-ok" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/out.log")"
fi

new_case rust-single-cache
export STUB_RUST_PASS_LOGS=1
rc=0
bash "$WRAPPER" --suite rust --shards 1 --sha "$SHA" --cache rust-target --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] && grep -q -- '--cache rust-target' "$CASE_DIR/job-001-shard.args"; then
    ok "rust single-shard (--shards 1) allows --cache"
else
    bad "rust-single-cache" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

# 7. All-empty Rust shards fail loudly; sparse (some 0, one >0) pass
new_case rust-empty-fail
export STUB_RUST_EMPTY=1
rc=0
bash "$WRAPPER" --suite rust --shards 3 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] && grep -q '0 Rust tests ran across 3 shard(s)' "$CASE_DIR/out.log"; then
    ok "all-empty Rust shards fail loudly (exit 1)"
else
    bad "rust-empty-fail" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

new_case rust-sparse-pass
export STUB_RUST_ONLY_SHARD=2
rc=0
bash "$WRAPPER" --suite rust --shards 3 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] && grep -q 'PASS (3/3 shards passed, 12 tests run' "$CASE_DIR/out.log"; then
    ok "sparse Rust shards (0 + 12 + 0 tests) pass cleanly"
else
    bad "rust-sparse-pass" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

# 8. Quote-safe --avoid / K2_COMPUTE_AVOID does not expand globs
new_case avoid-noglob
mkdir -p "$CASE_DIR/cwd"
touch "$CASE_DIR/cwd/node-alpha" "$CASE_DIR/cwd/node-beta"
rc=0
(cd "$CASE_DIR/cwd" && K2_COMPUTE_AVOID="node-*" bash "$WRAPPER" --suite vitest --shards 1 --sha "$SHA" --k2-bin "$STUB") \
    > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] && grep -Fq -- '--avoid node-* ' "$CASE_DIR/job-001-shard.args"; then
    ok "K2_COMPUTE_AVOID does not expand shell globs"
else
    bad "avoid-noglob" "rc=$rc args=$(cat "$CASE_DIR/job-001-shard.args" 2>/dev/null || echo none)"
fi

# 9. Empty / null job id fails loudly at submit time
new_case bad-job-id
export STUB_SUBMIT_EMPTY_JOB=1
rc1=0; bash "$WRAPPER" --suite vitest --shards 1 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/e1.log" 2>&1 || rc1=$?
unset STUB_SUBMIT_EMPTY_JOB
export STUB_SUBMIT_NULL_JOB=2
rc2=0; bash "$WRAPPER" --suite vitest --shards 1 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/e2.log" 2>&1 || rc2=$?
if [ "$rc1" = 1 ] && [ "$rc2" = 1 ] && grep -q 'no valid job id' "$CASE_DIR/e1.log" && grep -q 'no valid job id' "$CASE_DIR/e2.log"; then
    ok "empty or null job id from compute run fails loudly at submit time"
else
    bad "bad-job-id" "rc1=$rc1 rc2=$rc2 e1=$(cat "$CASE_DIR/e1.log") e2=$(cat "$CASE_DIR/e2.log")"
fi

# 10. Failure aggregation: shard 2 exits 1 -> tails shard 2 log and exits non-zero
new_case fail-agg
export STUB_FAIL_SHARD=2
rc=0
bash "$WRAPPER" --suite vitest --shards 4 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] \
    && grep -q 'FAIL shard 2/4' "$CASE_DIR/out.log" \
    && grep -q 'FAIL_LOG_MARKER for job-002-shard' "$CASE_DIR/out.log" \
    && grep -q 'FAILED (3/4 passed)' "$CASE_DIR/out.log"; then
    ok "shard 2 failure prints shard 2 failure log, summary, and exits 1"
else
    bad "fail-agg" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

# 11. Authoritative open state 'preparing': shard 1 done, shard 2 preparing -> polls again and passes
new_case preparing-polls-again
export STUB_PREPARING_ONCE_SHARD=2
export TEST_SHARDED_POLL_SLEEP=0.05
rc=0
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] \
    && [ "$(cat "$CASE_DIR/wait_count")" = 2 ] \
    && grep -q 'PASS (2/2 shards passed' "$CASE_DIR/out.log"; then
    ok "preparing is treated as open: shard 2 polls again and passes once done"
else
    bad "preparing-polls-again" "rc=$rc waits=$(cat "$CASE_DIR/wait_count" 2>/dev/null || echo 0) out=$(cat "$CASE_DIR/out.log")"
fi

# 12. --fail-fast with shard 1 failed and shard 2 in 'preparing': cancels shard 2
new_case preparing-fail-fast
export STUB_FAIL_SHARD=1
export STUB_PREPARING_ALWAYS_SHARD=2
rc=0
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --fail-fast --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled" \
    && grep -q 'confirmed terminal state for 1 shard job(s)' "$CASE_DIR/out.log"; then
    ok "--fail-fast cancels shard 2 when shard 2 is in preparing state"
else
    bad "preparing-fail-fast" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 13. Unknown state with endedAt:null + tabs/newlines in reason treated as terminal error
new_case unknown-state
export STUB_UNKNOWN_STATE_SHARD=2
rc=0
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] && grep -q 'status=error:host down now' "$CASE_DIR/out.log"; then
    ok "unknown state with endedAt:null is terminal error with sanitized TSV reason"
else
    bad "unknown-state" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

# 14. Early compute wait error backs off via TEST_SHARDED_POLL_SLEEP and completes cleanly
new_case wait-backoff
export STUB_WAIT_FAIL_ONCE=1
export TEST_SHARDED_POLL_SLEEP=0.1
rc=0
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] && [ "$(cat "$CASE_DIR/wait_count")" = 2 ] && grep -q 'PASS (2/2 shards passed' "$CASE_DIR/out.log"; then
    ok "early compute wait exit backs off cleanly and collects shards on next poll"
else
    bad "wait-backoff" "rc=$rc waits=$(cat "$CASE_DIR/wait_count" 2>/dev/null || echo 0) out=$(cat "$CASE_DIR/out.log")"
fi

# 15. Cancels remaining jobs cleanly on SIGTERM (requests + verifies terminal state)
new_case sigterm-cancel
export STUB_WAIT_SLEEP=30
export STUB_KEEP_RUNNING=1
bash "$WRAPPER" --suite vitest --shards 3 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 &
WPID=$!
for _ in $(seq 50); do
    [ -f "$CASE_DIR/waiting" ] && break
    sleep 0.1
done
kill -TERM "$WPID" 2>/dev/null || true
rc=0
wait "$WPID" || rc=$?
if [ "$rc" != 0 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 3 ] \
    && grep -q 'requested cancel for 3 open shard job(s)' "$CASE_DIR/out.log" \
    && grep -q 'confirmed terminal state for 3 shard job(s)' "$CASE_DIR/out.log"; then
    ok "SIGTERM requests cancel and confirms terminal state for all 3 open shards ($rc)"
else
    bad "sigterm-cancel" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 16. Deferred cancel (cancel exits 0, but compute get stays running):
# reports requested vs unresolved with exact job ID, does NOT mark ended, retries on cleanup
new_case deferred-cancel
export STUB_WAIT_SLEEP=30
export STUB_KEEP_RUNNING=1
export STUB_CANCEL_DEFERRED="job-002-shard"
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 &
WPID=$!
for _ in $(seq 50); do
    [ -f "$CASE_DIR/waiting" ] && break
    sleep 0.1
done
kill -TERM "$WPID" 2>/dev/null || true
rc=0
wait "$WPID" || rc=$?
attempts2="$(cat "$CASE_DIR/cancel_attempts.job-002-shard" 2>/dev/null || echo 0)"
if [ "$rc" != 0 ] \
    && grep -q 'requested cancel for 2 open shard job(s)' "$CASE_DIR/out.log" \
    && grep -q 'confirmed terminal state for 1 shard job(s)' "$CASE_DIR/out.log" \
    && grep -q 'WARNING: unresolved shard job job-002-shard (shard 2/2, state=running)' "$CASE_DIR/out.log" \
    && [ "$attempts2" -ge 2 ]; then
    ok "deferred cancel reports request vs unresolved job ID (state=running) and retries on cleanup ($attempts2 attempts)"
else
    bad "deferred-cancel" "rc=$rc attempts2=$attempts2 out=$(cat "$CASE_DIR/out.log")"
fi

# 17. Failed cancel reports unresolved job ID loudly, never marks it ended, and retries on cleanup
new_case failed-cancel
export STUB_WAIT_SLEEP=30
export STUB_KEEP_RUNNING=1
export STUB_CANCEL_ALWAYS_FAIL="job-002-shard"
bash "$WRAPPER" --suite vitest --shards 2 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 &
WPID=$!
for _ in $(seq 50); do
    [ -f "$CASE_DIR/waiting" ] && break
    sleep 0.1
done
kill -TERM "$WPID" 2>/dev/null || true
rc=0
wait "$WPID" || rc=$?
attempts2="$(cat "$CASE_DIR/cancel_attempts.job-002-shard" 2>/dev/null || echo 0)"
if [ "$rc" != 0 ] \
    && grep -q 'WARNING: cancel request failed for shard 2/2 job job-002-shard' "$CASE_DIR/out.log" \
    && grep -q 'WARNING: unresolved shard job job-002-shard (shard 2/2, state=running)' "$CASE_DIR/out.log" \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && ! grep -q 'job-002-shard' "$CASE_DIR/cancelled" \
    && [ "$attempts2" -ge 3 ]; then
    ok "failed cancel warns with unresolved job ID, never marks ended, and retries on cleanup ($attempts2 attempts)"
else
    bad "failed-cancel" "rc=$rc attempts2=$attempts2 out=$(cat "$CASE_DIR/out.log")"
fi

# 18. Process-group SIGTERM during shard 2 submit (normal exit after printing ID):
# submit child is protected from group TERM, records shard 2, and cancels BOTH shards 1 and 2
new_case pgid-sigterm-submit
export STUB_SUBMIT_PRINT_THEN_SLEEP_ON=2
export STUB_SUBMIT_SLEEP_SECS=0.5
python3 -c 'import os,sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' \
    bash "$WRAPPER" --suite vitest --shards 3 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 &
WPID=$!
for _ in $(seq 60); do
    [ -f "$CASE_DIR/submitting-2" ] && break
    sleep 0.05
done
kill -TERM -- "-$WPID" 2>/dev/null || true
rc=0
wait "$WPID" || rc=$?
if [ "$rc" = 143 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 2 ] \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled" \
    && [ ! -f "$CASE_DIR/job-003-shard.args" ]; then
    ok "process-group SIGTERM during shard 2 submit protects child, records shard 2, and cancels shards 1-2"
else
    bad "pgid-sigterm-submit" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 19. Process-group SIGTERM + nonzero submit exit after printing shard 2 ID:
# recovers issued job ID from stdout even on nonzero exit and cancels BOTH shards 1 and 2
new_case pgid-sigterm-nonzero-submit
export STUB_SUBMIT_PRINT_THEN_SLEEP_ON=2
export STUB_SUBMIT_NONZERO_AFTER_PRINT=2
export STUB_SUBMIT_SLEEP_SECS=0.5
python3 -c 'import os,sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])' \
    bash "$WRAPPER" --suite vitest --shards 3 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 &
WPID=$!
for _ in $(seq 60); do
    [ -f "$CASE_DIR/submitting-2" ] && break
    sleep 0.05
done
kill -TERM -- "-$WPID" 2>/dev/null || true
rc=0
wait "$WPID" || rc=$?
if [ "$rc" = 143 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 2 ] \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled" \
    && [ ! -f "$CASE_DIR/job-003-shard.args" ]; then
    ok "process-group SIGTERM + nonzero exit after printing ID still recovers and cancels shards 1-2"
else
    bad "pgid-sigterm-nonzero-submit" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 20. Standalone nonzero submit exit after printing shard 2 ID (no signal):
# recovers issued shard 2 ID and cancels BOTH shards 1 and 2 on failure cleanup
new_case nonzero-after-id-submit
export STUB_SUBMIT_NONZERO_AFTER_PRINT=2
rc=0
bash "$WRAPPER" --suite vitest --shards 3 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 2 ] \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled"; then
    ok "nonzero submit exit after printing shard 2 ID recovers and cancels shards 1-2"
else
    bad "nonzero-after-id-submit" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 21. Cancels already-submitted shards on submit failure (shard 3 fails with no ID)
new_case submit-fail-cancel
export STUB_SUBMIT_FAIL_ON=3
rc=0
bash "$WRAPPER" --suite vitest --shards 4 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 2 ] \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled"; then
    ok "submit failure on shard 3 cancels shards 1-2 cleanly and exits 1"
else
    bad "submit-fail-cancel" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 22. --fail-fast cancels remaining running shards when shard 1 fails
new_case fail-fast-cancel
export STUB_FAIL_SHARD=1
export STUB_OPEN_OTHER_THAN=1
rc=0
bash "$WRAPPER" --suite vitest --shards 3 --sha "$SHA" --fail-fast --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 1 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 2 ] \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-003-shard' "$CASE_DIR/cancelled"; then
    ok "--fail-fast cancels remaining running shards 2-3 when shard 1 fails"
else
    bad "fail-fast-cancel" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

echo "syntax:"
bash -n "$WRAPPER" && ok "bash -n test-sharded.sh" || bad "syntax" "test-sharded.sh"

echo ""
echo "test-sharded: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
