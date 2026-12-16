#!/usr/bin/env bash
# Offline stubbed tests for scripts/ci/test-sharded.sh.
# Uses a stub compute CLI in a temp directory — submits zero real jobs.
set -euo pipefail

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
        if [ "${STUB_SUBMIT_FAIL_ON:-0}" = "$n" ]; then
            echo '{"error":"queue_full"}' >&2
            exit 3
        fi
        job="$(printf 'job-%03d-shard' "$n")"
        printf '%s\n' "$*" > "$STUB_DIR/$job.args"
        printf '{"job":"%s"}\n' "$job"
        ;;
    wait)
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
        if [ "${STUB_KEEP_RUNNING:-0}" = "1" ]; then
            printf '{"job":"%s","node":"node-1","state":"running","exit":null,"durationSecs":5}\n' "$job"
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
        echo "FAIL_LOG_MARKER for $job: expected 1 to be 2"
        ;;
    cancel)
        job="$3"
        echo "$job" >> "$STUB_DIR/cancelled"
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
    : > "$STUB_CALLS"
    unset STUB_SUBMIT_FAIL_ON STUB_WAIT_SLEEP STUB_KEEP_RUNNING STUB_FAIL_SHARD STUB_OPEN_OTHER_THAN || true
}

echo "test-sharded.sh (offline stubbed):"

# 1. Vitest 4-shard happy path + K2_COMPUTE_AVOID + repeatable --avoid expansion & dedup
new_case vitest-ok
rc=0
K2_COMPUTE_AVOID="node-a,node-b node-c" bash "$WRAPPER" \
    --suite vitest --shards 4 --sha "$SHA" \
    --avoid node-b --avoid node-d \
    --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] \
    && [ "$(grep -c '^compute run ' "$STUB_CALLS")" = 4 ] \
    && grep -q -- '--shard=1/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '--shard=2/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-002-shard.args" \
    && grep -q -- '--shard=3/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-003-shard.args" \
    && grep -q -- '--shard=4/4 --minWorkers=1 --maxWorkers=4' "$CASE_DIR/job-004-shard.args" \
    && grep -q -- '--avoid node-a --avoid node-b --avoid node-c --avoid node-d ' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '--cpus 4 --mem 6G --needs node@22,bun' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '-- bash -c set -euo pipefail;' "$CASE_DIR/job-001-shard.args" \
    && ! grep -q -- '--cache' "$STUB_CALLS" \
    && grep -q 'PASS (4/4 shards passed' "$CASE_DIR/out.log"; then
    ok "vitest 4 shards: exact --shard=I/4, --avoid dedup expansion, defaults, no --cache"
else
    bad "vitest-ok" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/out.log")"
fi

# 2. Refuses --cache with --suite vitest loudly (zero jobs submitted)
new_case vitest-cache-refused
rc=0
bash "$WRAPPER" --suite vitest --shards 4 --sha "$SHA" --cache vitest-cache --k2-bin "$STUB" \
    > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 2 ] && [ ! -s "$STUB_CALLS" ] && grep -qi 'refusing --cache with --suite vitest' "$CASE_DIR/out.log"; then
    ok "refuses --cache with --suite vitest loudly (exit 2, zero jobs submitted)"
else
    bad "vitest-cache-refused" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/out.log")"
fi

# 3. Refuses --retry and --no-isolate with --suite vitest loudly
new_case vitest-guardrails
rc1=0; bash "$WRAPPER" --suite vitest --sha "$SHA" --k2-bin "$STUB" -- --retry 2 > "$CASE_DIR/r1.log" 2>&1 || rc1=$?
rc2=0; bash "$WRAPPER" --suite vitest --sha "$SHA" --k2-bin "$STUB" -- --no-isolate > "$CASE_DIR/r2.log" 2>&1 || rc2=$?
if [ "$rc1" = 2 ] && [ "$rc2" = 2 ] && [ ! -s "$STUB_CALLS" ]; then
    ok "refuses --retry and --no-isolate for vitest (exit 2, zero jobs submitted)"
else
    bad "vitest-guardrails" "rc1=$rc1 rc2=$rc2"
fi

# 4. Rust nextest sharding + --package + --cache allowed
new_case rust-ok
rc=0
bash "$WRAPPER" --suite rust --shards 3 --sha "$SHA" --package k2-core --package k2-daemon \
    --cache rust-target --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
if [ "$rc" = 0 ] \
    && [ "$(grep -c '^compute run ' "$STUB_CALLS")" = 3 ] \
    && grep -q -- '--partition hash:2/3 --no-tests=pass -p k2-core -p k2-daemon' "$CASE_DIR/job-002-shard.args" \
    && grep -q -- '--cpus 6 --mem 24G' "$CASE_DIR/job-001-shard.args" \
    && grep -q -- '--cache rust-target' "$CASE_DIR/job-001-shard.args" \
    && ! grep -q 'rust@stable' "$STUB_CALLS"; then
    ok "rust 3 shards: nextest --partition hash:I/3, -p packages, --cache allowed, no rust@stable"
else
    bad "rust-ok" "rc=$rc calls=$(cat "$STUB_CALLS") out=$(cat "$CASE_DIR/out.log")"
fi

# 5. Failure aggregation: shard 2 exits 1 -> tails shard 2 log and exits non-zero
new_case fail-agg
export STUB_FAIL_SHARD=2
rc=0
bash "$WRAPPER" --suite vitest --shards 4 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
unset STUB_FAIL_SHARD
if [ "$rc" = 1 ] \
    && grep -q 'FAIL shard 2/4' "$CASE_DIR/out.log" \
    && grep -q 'FAIL_LOG_MARKER for job-002-shard' "$CASE_DIR/out.log" \
    && grep -q 'FAILED (3/4 passed)' "$CASE_DIR/out.log"; then
    ok "shard 2 failure prints shard 2 failure log, summary, and exits 1"
else
    bad "fail-agg" "rc=$rc out=$(cat "$CASE_DIR/out.log")"
fi

# 6. Cancels remaining jobs cleanly on SIGTERM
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
unset STUB_WAIT_SLEEP STUB_KEEP_RUNNING
if [ "$rc" != 0 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 3 ] \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-003-shard' "$CASE_DIR/cancelled"; then
    ok "SIGTERM cancels all 3 open shard jobs cleanly and exits non-zero ($rc)"
else
    bad "sigterm-cancel" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 7. Cancels already-submitted shards on submit failure (shard 3 fails)
new_case submit-fail-cancel
export STUB_SUBMIT_FAIL_ON=3
rc=0
bash "$WRAPPER" --suite vitest --shards 4 --sha "$SHA" --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
unset STUB_SUBMIT_FAIL_ON
if [ "$rc" = 1 ] \
    && [ -f "$CASE_DIR/cancelled" ] \
    && [ "$(wc -l < "$CASE_DIR/cancelled" | tr -d ' ')" = 2 ] \
    && grep -q 'job-001-shard' "$CASE_DIR/cancelled" \
    && grep -q 'job-002-shard' "$CASE_DIR/cancelled"; then
    ok "submit failure on shard 3 cancels shards 1-2 cleanly and exits 1"
else
    bad "submit-fail-cancel" "rc=$rc cancelled=$(cat "$CASE_DIR/cancelled" 2>/dev/null || echo none) out=$(cat "$CASE_DIR/out.log")"
fi

# 8. --fail-fast cancels remaining running shards when shard 1 fails
new_case fail-fast-cancel
export STUB_FAIL_SHARD=1
export STUB_OPEN_OTHER_THAN=1
rc=0
bash "$WRAPPER" --suite vitest --shards 3 --sha "$SHA" --fail-fast --k2-bin "$STUB" > "$CASE_DIR/out.log" 2>&1 || rc=$?
unset STUB_FAIL_SHARD STUB_OPEN_OTHER_THAN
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
