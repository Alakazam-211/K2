#!/usr/bin/env bash
# test-sharded.sh — run sharded Vitest or Rust nextest suites on K2 Compute.
#
#   scripts/ci/test-sharded.sh --suite vitest|rust [options] [-- extra-args...]
#
# Options:
#   --suite vitest|rust   Suite to run (required)
#   --shards N            Number of shards, 1..16 (default: 4)
#   --sha <commit>        Commit SHA to run (default: HEAD)
#   --cpus <spec>         Compute --cpus spec (default: 4 vitest, 6 rust;
#                         pass N+M explicitly when ciPreview is enabled)
#   --mem <spec>          Compute --mem spec (default: 6G vitest, 24G rust)
#   --avoid <node>        Avoid node (repeatable; also reads K2_COMPUTE_AVOID)
#   --k2-bin <bin>        Compute CLI binary (default: K2_BIN, else k5 or k2)
#   --cache <name>        Compute --cache name (rust only; refused for vitest)
#   --package <pkg>       Cargo package for --suite rust (repeatable; -p alias)
#   --needs <list>        Override compute --needs list
#   --timeout <dur>       Per-shard job timeout (default: 45m vitest, 60m rust)
#   --max-wait-min N      Overall wait deadline in minutes (default: 60)
#   --tier <tier>         Optional compute --tier
#   --workspace <ws>      Optional compute --workspace
#   --fail-fast           Cancel remaining shards on the first failing shard
#
# Guardrails:
#   - NEVER pass --cache with --suite vitest: compute placement makes --cache
#     sticky to one node and job_cache has no concurrent write lock across
#     shards. Passing --cache for vitest is refused with exit 2.
#   - Vitest always runs with isolate=true and zero retries; passing --retry
#     or --no-isolate is refused with exit 2.
#   - On SIGINT, SIGTERM, submit failure, or deadline timeout, every still-open
#     detached shard job is cancelled cleanly so no orphan compute jobs remain.
set -euo pipefail

usage() {
    cat >&2 <<'EOF'
usage: scripts/ci/test-sharded.sh --suite vitest|rust [--shards N] [--sha REV]
         [--cpus SPEC] [--mem SPEC] [--avoid NODE]... [--k2-bin BIN]
         [--cache NAME] [--package PKG]... [--needs LIST] [--timeout DUR]
         [--max-wait-min N] [--tier TIER] [--workspace WS] [--fail-fast]
         [-- extra-args...]
EOF
    exit 2
}

SUITE=""
SHARDS=4
SHA="HEAD"
CPUS=""
MEM=""
NEEDS=""
TIMEOUT=""
CACHE_NAME=""
TIER=""
WORKSPACE=""
FAIL_FAST=0
MAX_WAIT_MIN=60
K2_CLI="${K2_BIN:-}"
AVOID_CLI=()
PACKAGES=()
EXTRA_ARGS=()

while [ $# -gt 0 ]; do
    case "$1" in
        --suite)       [ $# -ge 2 ] || usage; SUITE="$2"; shift 2 ;;
        --suite=*)     SUITE="${1#--suite=}"; shift ;;
        --shards)      [ $# -ge 2 ] || usage; SHARDS="$2"; shift 2 ;;
        --shards=*)    SHARDS="${1#--shards=}"; shift ;;
        --sha)         [ $# -ge 2 ] || usage; SHA="$2"; shift 2 ;;
        --sha=*)       SHA="${1#--sha=}"; shift ;;
        --cpus)        [ $# -ge 2 ] || usage; CPUS="$2"; shift 2 ;;
        --cpus=*)      CPUS="${1#--cpus=}"; shift ;;
        --mem)         [ $# -ge 2 ] || usage; MEM="$2"; shift 2 ;;
        --mem=*)       MEM="${1#--mem=}"; shift ;;
        --avoid)       [ $# -ge 2 ] || usage; AVOID_CLI+=("$2"); shift 2 ;;
        --avoid=*)     AVOID_CLI+=("${1#--avoid=}"); shift ;;
        --k2-bin)      [ $# -ge 2 ] || usage; K2_CLI="$2"; shift 2 ;;
        --k2-bin=*)    K2_CLI="${1#--k2-bin=}"; shift ;;
        --cache)       [ $# -ge 2 ] || usage; CACHE_NAME="$2"; shift 2 ;;
        --cache=*)     CACHE_NAME="${1#--cache=}"; shift ;;
        --package|-p)  [ $# -ge 2 ] || usage; PACKAGES+=("$2"); shift 2 ;;
        --package=*)   PACKAGES+=("${1#--package=}"); shift ;;
        --needs)       [ $# -ge 2 ] || usage; NEEDS="$2"; shift 2 ;;
        --needs=*)     NEEDS="${1#--needs=}"; shift ;;
        --timeout)     [ $# -ge 2 ] || usage; TIMEOUT="$2"; shift 2 ;;
        --timeout=*)   TIMEOUT="${1#--timeout=}"; shift ;;
        --max-wait-min)   [ $# -ge 2 ] || usage; MAX_WAIT_MIN="$2"; shift 2 ;;
        --max-wait-min=*) MAX_WAIT_MIN="${1#--max-wait-min=}"; shift ;;
        --tier)        [ $# -ge 2 ] || usage; TIER="$2"; shift 2 ;;
        --tier=*)      TIER="${1#--tier=}"; shift ;;
        --workspace)   [ $# -ge 2 ] || usage; WORKSPACE="$2"; shift 2 ;;
        --workspace=*) WORKSPACE="${1#--workspace=}"; shift ;;
        --fail-fast)   FAIL_FAST=1; shift ;;
        -h|--help)     usage ;;
        --)            shift; EXTRA_ARGS=("$@"); break ;;
        *)             echo "test-sharded: unknown argument: $1" >&2; usage ;;
    esac
done

case "$SUITE" in
    vitest|rust) ;;
    "") echo "test-sharded: --suite vitest|rust is required" >&2; exit 2 ;;
    *)  echo "test-sharded: unsupported --suite '$SUITE' (want vitest or rust)" >&2; exit 2 ;;
esac

case "$SHARDS" in
    ''|*[!0-9]*|0) echo "test-sharded: --shards must be an integer between 1 and 16 (got '$SHARDS')" >&2; exit 2 ;;
esac
if [ "$SHARDS" -gt 16 ]; then
    echo "test-sharded: --shards must be an integer between 1 and 16 (got '$SHARDS')" >&2
    exit 2
fi

case "$MAX_WAIT_MIN" in
    ''|*[!0-9]*|0) echo "test-sharded: --max-wait-min must be a positive integer (got '$MAX_WAIT_MIN')" >&2; exit 2 ;;
esac

if [ "$SUITE" = "vitest" ]; then
    if [ -n "$CACHE_NAME" ]; then
        echo "test-sharded: refusing --cache with --suite vitest: --cache pins shards to one node (sticky placement) and job_cache has no concurrent write lock across parallel shards" >&2
        exit 2
    fi
    if [ "${#PACKAGES[@]}" -gt 0 ]; then
        echo "test-sharded: --package is only valid for --suite rust" >&2
        exit 2
    fi
    for ea in "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"; do
        case "$ea" in
            --retry|--retry=*|--no-isolate|--isolate=false|--isolate=0)
                echo "test-sharded: refusing '$ea' with --suite vitest (guardrail: isolate=true and zero retries)" >&2
                exit 2
                ;;
        esac
    done
    [ -n "$CPUS" ] || CPUS="4"
    [ -n "$MEM" ] || MEM="6G"
    [ -n "$NEEDS" ] || NEEDS="node@22,bun"
    [ -n "$TIMEOUT" ] || TIMEOUT="45m"
else
    [ -n "$CPUS" ] || CPUS="6"
    [ -n "$MEM" ] || MEM="24G"
    [ -n "$NEEDS" ] || NEEDS="cargo-nextest,cmake@3,sys:pkg-config,sys:zlib1g-dev,sys:libssl-dev,sys:libasound2-dev"
    [ -n "$TIMEOUT" ] || TIMEOUT="60m"
fi

if [ -z "$K2_CLI" ]; then
    if command -v k5 >/dev/null 2>&1; then
        K2_CLI="k5"
    else
        K2_CLI="k2"
    fi
fi

# Resolve --sha unless already a full 40-hex commit hash.
if [[ ! "$SHA" =~ ^[0-9a-fA-F]{40}$ ]]; then
    SHA="$(git rev-parse --verify "${SHA}^{commit}" 2>/dev/null)" || {
        echo "test-sharded: cannot resolve --sha '$SHA' to a commit" >&2
        exit 2
    }
fi

# Expand K2_COMPUTE_AVOID (space/comma-separated) + repeatable --avoid flags,
# deduplicated in order, emitting one --avoid <node> pair per node.
AVOID_ARGS=()
AVOID_SEEN="|"
add_avoid() {
    local n="$1"
    [ -n "$n" ] || return 0
    case "$AVOID_SEEN" in
        *"|$n|"*) return 0 ;;
    esac
    AVOID_SEEN="${AVOID_SEEN}${n}|"
    AVOID_ARGS+=(--avoid "$n")
}
if [ -n "${K2_COMPUTE_AVOID:-}" ]; then
    for _n in $(printf '%s' "$K2_COMPUTE_AVOID" | tr ',' ' '); do
        add_avoid "$_n"
    done
fi
for _raw in "${AVOID_CLI[@]+"${AVOID_CLI[@]}"}"; do
    for _n in $(printf '%s' "$_raw" | tr ',' ' '); do
        add_avoid "$_n"
    done
done

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-test-sharded.XXXXXX")"
: > "$WORK/jobs.tsv"
WAIT_PID=""
ABORTED=0
T0="$(date +%s)"

cancel_open() {
    [ -d "$WORK" ] && [ -s "$WORK/jobs.tsv" ] || return 0
    local shard job n=0
    while IFS=$'\t' read -r shard job; do
        [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] || continue
        "$K2_CLI" compute cancel "$job" --force >/dev/null 2>&1 </dev/null || true
        printf 'cancelled\t-\t-\t0\n' > "$WORK/$shard.ended"
        n=$((n + 1))
    done < "$WORK/jobs.tsv"
    if [ "$n" -gt 0 ]; then
        echo "test-sharded: cancelled $n open shard job(s)." >&2
    fi
    return 0
}

on_signal() {
    local sig="$1"
    ABORTED=1
    if [ -n "$WAIT_PID" ]; then
        kill "$WAIT_PID" 2>/dev/null || true
        wait "$WAIT_PID" 2>/dev/null || true
        WAIT_PID=""
    fi
    echo "test-sharded: received SIG${sig}; cancelling remaining shard jobs..." >&2
    cancel_open
    if [ "$sig" = "INT" ]; then
        exit 130
    fi
    exit 143
}

cleanup() {
    if [ -n "$WAIT_PID" ]; then
        kill "$WAIT_PID" 2>/dev/null || true
        wait "$WAIT_PID" 2>/dev/null || true
        WAIT_PID=""
    fi
    cancel_open
    rm -rf "$WORK"
}

trap 'on_signal INT' INT
trap 'on_signal TERM' TERM
trap cleanup EXIT

fmt_dur() {
    local secs="${1:-0}"
    secs="${secs%.*}"
    case "$secs" in ''|*[!0-9]*) secs=0 ;; esac
    printf '%dm%02ds' $((secs / 60)) $((secs % 60))
}

build_shard_cmd() {
    local i="$1" extra="" a
    for a in "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"; do
        extra="${extra} $(printf '%q' "$a")"
    done
    if [ "$SUITE" = "vitest" ]; then
        printf 'bun install --frozen-lockfile >/dev/null && NODE_OPTIONS="--max-old-space-size=4096" npx vitest run --shard=%s/%s --minWorkers=1 --maxWorkers=4%s' \
            "$i" "$SHARDS" "$extra"
    else
        local pkg_flags="" p
        for p in "${PACKAGES[@]+"${PACKAGES[@]}"}"; do
            pkg_flags="${pkg_flags} -p $(printf '%q' "$p")"
        done
        printf 'CARGO_BUILD_JOBS="${K2_JOB_CPUS:-4}" cargo nextest run --locked --profile ci --partition hash:%s/%s --no-tests=pass%s%s' \
            "$i" "$SHARDS" "$pkg_flags" "$extra"
    fi
}

echo "test-sharded: submitting $SHARDS $SUITE shard(s) at ${SHA:0:12} (cpus=$CPUS mem=$MEM)"

for ((i = 1; i <= SHARDS; i++)); do
    cmd="$(build_shard_cmd "$i")"
    run_args=(compute run --any --os linux --arch x86_64)
    if [ "${#AVOID_ARGS[@]}" -gt 0 ]; then
        run_args+=("${AVOID_ARGS[@]}")
    fi
    run_args+=(--sha "$SHA" --cpus "$CPUS" --mem "$MEM" --needs "$NEEDS" --timeout "$TIMEOUT" --detach --json)
    [ -n "$TIER" ] && run_args+=(--tier "$TIER")
    [ -n "$WORKSPACE" ] && run_args+=(--workspace "$WORKSPACE")
    [ -n "$CACHE_NAME" ] && run_args+=(--cache "$CACHE_NAME")
    if ! out="$("$K2_CLI" "${run_args[@]}" -- bash -c "set -euo pipefail; $cmd" </dev/null 2>"$WORK/$i.submit.err")"; then
        echo "test-sharded: FAIL: shard $i/$SHARDS submit failed: $(head -c 400 "$WORK/$i.submit.err")" >&2
        exit 1
    fi
    job="$(printf '%s' "$out" | python3 -c 'import json,sys; print(json.load(sys.stdin)["job"])' 2>/dev/null)" || {
        echo "test-sharded: FAIL: shard $i/$SHARDS returned no job id: $(printf '%s' "$out" | head -c 300)" >&2
        exit 1
    }
    printf '%s\t%s\n' "$i" "$job" >> "$WORK/jobs.tsv"
    printf '  -> shard %s/%s  job %s\n' "$i" "$SHARDS" "$job"
done

open_jobs() {
    local shard job
    while IFS=$'\t' read -r shard job; do
        [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] && printf '%s\n' "$job"
    done < "$WORK/jobs.tsv"
}

collect_shard() {
    local shard="$1" job="$2"
    "$K2_CLI" compute get "$job" --json > "$WORK/$shard.get.json" 2>"$WORK/$shard.get.err" </dev/null || return 1
    local info
    info="$(python3 - "$WORK/$shard.get.json" <<'PY'
import json, sys
g = json.load(open(sys.argv[1]))
state, ex = g.get("state"), g.get("exit")
if state in ("queued", "assigned", "starting", "running", "finishing") or (g.get("endedAt") is None and state not in ("done", "failed", "cancelled", "timeout", "interrupted")):
    print("open")
    sys.exit(0)
node = g.get("node") or "?"
dur = g.get("durationSecs")
dur_i = int(dur) if isinstance(dur, (int, float)) else 0
if state == "done" and ex == 0:
    print(f"pass\t0\t{node}\t{dur_i}")
elif state == "done":
    print(f"fail\t{ex}\t{node}\t{dur_i}")
else:
    why = g.get("reason") or state or "error"
    print(f"error:{why}\t{ex if ex is not None else '-'}\t{node}\t{dur_i}")
PY
)" || return 1
    [ "$info" = "open" ] && return 1
    printf '%s\n' "$info" > "$WORK/$shard.ended"
    local status ex node dur
    IFS=$'\t' read -r status ex node dur <<< "$info"
    if [ "$status" = "pass" ]; then
        printf '  PASS shard %s/%s  job %s  on %s  (%s)\n' "$shard" "$SHARDS" "$job" "$node" "$(fmt_dur "$dur")"
    else
        printf '  FAIL shard %s/%s  job %s  on %s  status=%s exit=%s (%s)\n' \
            "$shard" "$SHARDS" "$job" "$node" "$status" "$ex" "$(fmt_dur "$dur")" >&2
        "$K2_CLI" compute logs "$job" --failures > "$WORK/$shard.fail.log" 2>&1 </dev/null || true
        if [ -s "$WORK/$shard.fail.log" ]; then
            echo "  --- shard $shard/$SHARDS ($job) failures ---" >&2
            tail -n 80 "$WORK/$shard.fail.log" | sed 's/^/    /' >&2
        else
            "$K2_CLI" compute logs "$job" --tail 80 > "$WORK/$shard.tail.log" 2>&1 </dev/null || true
            echo "  --- shard $shard/$SHARDS ($job) log tail ---" >&2
            tail -n 80 "$WORK/$shard.tail.log" | sed 's/^/    /' >&2
        fi
    fi
    return 0
}

DEADLINE=$(( $(date +%s) + MAX_WAIT_MIN * 60 ))
ANY_FAIL=0

while :; do
    OPEN=()
    while IFS= read -r j; do
        [ -n "$j" ] && OPEN+=("$j")
    done < <(open_jobs)
    [ "${#OPEN[@]}" -gt 0 ] || break

    NOW="$(date +%s)"
    LEFT=$(( DEADLINE - NOW ))
    if [ "$LEFT" -le 0 ]; then
        echo "test-sharded: FAIL: timed out after ${MAX_WAIT_MIN}m waiting for ${#OPEN[@]} shard(s)" >&2
        cancel_open
        ANY_FAIL=1
        break
    fi

    MW=$(( LEFT < 540 ? LEFT : 540 ))
    "$K2_CLI" compute wait "${OPEN[@]}" --any --max-wait "${MW}s" --quiet >/dev/null 2>&1 </dev/null &
    WAIT_PID=$!
    wait "$WAIT_PID" || true
    WAIT_PID=""
    [ "$ABORTED" = 0 ] || exit 143

    while IFS=$'\t' read -r shard job; do
        [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] || continue
        if collect_shard "$shard" "$job"; then
            st="$(cut -f1 "$WORK/$shard.ended")"
            if [ "$st" != "pass" ]; then
                ANY_FAIL=1
                if [ "$FAIL_FAST" = 1 ]; then
                    cancel_open
                    break 2
                fi
            fi
        fi
    done < "$WORK/jobs.tsv"
done

WALL=$(( $(date +%s) - T0 ))
PASSED=0
echo ""
echo "test-sharded: summary ($SUITE, $SHARDS shard(s), wall $(fmt_dur "$WALL")):"
while IFS=$'\t' read -r shard job; do
    [ -n "$shard" ] || continue
    if [ -f "$WORK/$shard.ended" ]; then
        IFS=$'\t' read -r st ex node dur < "$WORK/$shard.ended"
        [ "$st" = "pass" ] && PASSED=$((PASSED + 1))
        printf '  shard %s/%s  %-16s  status=%-10s  node=%-12s  dur=%s\n' \
            "$shard" "$SHARDS" "$job" "$st" "$node" "$(fmt_dur "$dur")"
    else
        ANY_FAIL=1
        printf '  shard %s/%s  %-16s  status=missing\n' "$shard" "$SHARDS" "$job"
    fi
done < "$WORK/jobs.tsv"

if [ "$ANY_FAIL" != 0 ] || [ "$PASSED" -ne "$SHARDS" ]; then
    echo "test-sharded: FAILED ($PASSED/$SHARDS passed)" >&2
    exit 1
fi
echo "test-sharded: PASS ($PASSED/$SHARDS shards passed in $(fmt_dur "$WALL"))"
