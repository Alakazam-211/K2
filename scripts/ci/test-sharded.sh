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
#   --cache <name>        Compute --cache name (single-shard rust only;
#                         refused for vitest and multi-shard rust)
#   --package <pkg>       Cargo package for --suite rust (repeatable; -p alias)
#   --needs <list>        Override compute --needs list
#   --timeout <dur>       Per-shard job timeout (default: 45m vitest, 60m rust)
#   --max-wait-min N      Overall wait deadline in minutes (default: 60)
#   --tier <tier>         Optional compute --tier
#   --workspace <ws>      Optional compute --workspace
#   --fail-fast           Cancel remaining shards on the first failing shard
#
# Guardrails:
#   - NEVER pass --cache with --suite vitest or multi-shard --suite rust:
#     compute placement makes --cache sticky to one node and job_cache has no
#     concurrent write lock across parallel shards.
#   - Vitest always runs with isolate=true and zero retries; passing --retry,
#     --no-isolate, --isolate false/0, --poolOptions.*.isolate false/0, or
#     --shard is refused with exit 2.
#   - Rust nextest always runs with zero retries and hash partitioning; passing
#     --retries or --partition is refused with exit 2, and an all-empty run
#     (0 tests run across all shards) fails loudly with exit 1.
#   - On SIGINT, SIGTERM, SIGHUP, submit failure, or deadline timeout, every
#     still-open detached shard job has cancellation requested and verified
#     against terminal state with a bounded check; any unresolved job IDs are
#     retained for retry and reported loudly.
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
    ''|0*|*[!0-9]*) echo "test-sharded: --shards must be an integer between 1 and 16 (got '$SHARDS')" >&2; exit 2 ;;
esac
if [ "$SHARDS" -gt 16 ]; then
    echo "test-sharded: --shards must be an integer between 1 and 16 (got '$SHARDS')" >&2
    exit 2
fi

case "$MAX_WAIT_MIN" in
    ''|0*|*[!0-9]*) echo "test-sharded: --max-wait-min must be a positive integer (got '$MAX_WAIT_MIN')" >&2; exit 2 ;;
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
    idx=0
    while [ "$idx" -lt "${#EXTRA_ARGS[@]}" ]; do
        ea="${EXTRA_ARGS[$idx]}"
        next_ea="${EXTRA_ARGS[$((idx + 1))]:-}"
        case "$ea" in
            --retry|--retry=*|--no-isolate)
                echo "test-sharded: refusing '$ea' with --suite vitest (guardrail: isolate=true and zero retries)" >&2
                exit 2
                ;;
            --isolate=[Ff][Aa][Ll][Ss][Ee]|--isolate=0|--poolOptions.*.isolate=[Ff][Aa][Ll][Ss][Ee]|--poolOptions.*.isolate=0)
                echo "test-sharded: refusing '$ea' with --suite vitest (guardrail: isolate=true and zero retries)" >&2
                exit 2
                ;;
            --isolate|--poolOptions.*.isolate)
                case "$next_ea" in
                    [Ff][Aa][Ll][Ss][Ee]|0)
                        echo "test-sharded: refusing '$ea $next_ea' with --suite vitest (guardrail: isolate=true and zero retries)" >&2
                        exit 2
                        ;;
                esac
                ;;
            --shard|--shard=*)
                echo "test-sharded: refusing '$ea' with --suite vitest (wrapper manages --shard)" >&2
                exit 2
                ;;
        esac
        idx=$((idx + 1))
    done
    [ -n "$CPUS" ] || CPUS="4"
    [ -n "$MEM" ] || MEM="6G"
    [ -n "$NEEDS" ] || NEEDS="node@22,bun"
    [ -n "$TIMEOUT" ] || TIMEOUT="45m"
else
    if [ -n "$CACHE_NAME" ] && [ "$SHARDS" -gt 1 ]; then
        echo "test-sharded: refusing --cache with multi-shard --suite rust (--shards $SHARDS): --cache pins shards to one node and job_cache has no concurrent write lock across parallel shards" >&2
        exit 2
    fi
    for ea in "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"; do
        case "$ea" in
            --retries|--retries=*)
                echo "test-sharded: refusing '$ea' with --suite rust (guardrail: zero retries)" >&2
                exit 2
                ;;
            --partition|--partition=*)
                echo "test-sharded: refusing '$ea' with --suite rust (wrapper manages --partition)" >&2
                exit 2
                ;;
        esac
    done
    [ -n "$CPUS" ] || CPUS="6"
    [ -n "$MEM" ] || MEM="24G"
    [ -n "$NEEDS" ] || NEEDS="cargo-nextest,cmake@3,node@22,sys:pkg-config,sys:zlib1g-dev,sys:libssl-dev,sys:libasound2-dev"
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
# deduplicated in order, emitting one --avoid <node> pair per node with
# globbing disabled so wildcards never expand against the working directory.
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
add_avoid_list() {
    local raw="$1" item old_glob=0
    local -a parts=()
    case "$-" in *f*) old_glob=1 ;; esac
    set -f
    IFS=$', \t\n' read -r -a parts <<< "$raw"
    [ "$old_glob" = 1 ] || set +f
    for item in "${parts[@]+"${parts[@]}"}"; do
        add_avoid "$item"
    done
}
if [ -n "${K2_COMPUTE_AVOID:-}" ]; then
    add_avoid_list "$K2_COMPUTE_AVOID"
fi
for _raw in "${AVOID_CLI[@]+"${AVOID_CLI[@]}"}"; do
    add_avoid_list "$_raw"
done

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-test-sharded.XXXXXX")"
: > "$WORK/jobs.tsv"
WAIT_PID=""
ABORTED=0
IN_SUBMIT=0
PENDING_SIGNAL=""
SIGNALLING=0
T0="$(date +%s)"

kill_wait_tree() {
    if [ -n "$WAIT_PID" ]; then
        local kid
        for kid in $(pgrep -P "$WAIT_PID" 2>/dev/null || true); do
            kill "$kid" 2>/dev/null || true
        done
        kill "$WAIT_PID" 2>/dev/null || true
        wait "$WAIT_PID" 2>/dev/null || true
        WAIT_PID=""
    fi
}

cancel_open() {
    [ -d "$WORK" ] && [ -s "$WORK/jobs.tsv" ] || return 0
    local shard job requested_n=0 req_failed_n=0 confirmed_n=0 unresolved_n=0
    local verify_attempts="${TEST_SHARDED_CANCEL_VERIFY_ATTEMPTS:-3}"
    local verify_sleep="${TEST_SHARDED_CANCEL_VERIFY_SLEEP:-1}"
    case "$verify_attempts" in ''|0*|*[!0-9]*) verify_attempts=3 ;; esac

    # Phase 1: request cancellation for every shard not yet confirmed ended.
    while IFS=$'\t' read -r shard job; do
        [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] || continue
        if "$K2_CLI" compute cancel "$job" --force >/dev/null 2>&1 </dev/null \
            || "$K2_CLI" compute cancel "$job" --force >/dev/null 2>&1 </dev/null; then
            requested_n=$((requested_n + 1))
        else
            req_failed_n=$((req_failed_n + 1))
            echo "test-sharded: WARNING: cancel request failed for shard $shard/$SHARDS job $job" >&2
        fi
    done < "$WORK/jobs.tsv"
    if [ "$requested_n" -gt 0 ]; then
        echo "test-sharded: requested cancel for $requested_n open shard job(s)." >&2
    fi

    # Phase 2: bounded terminal-state verification (cancel exit 0 can mean
    # deferred delivery awaiting node reconnect, not confirmed termination).
    local attempt=1 still_open st
    while [ "$attempt" -le "$verify_attempts" ]; do
        still_open=0
        while IFS=$'\t' read -r shard job; do
            [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] || continue
            st="unknown"
            if "$K2_CLI" compute get "$job" --json > "$WORK/$shard.cget.json" 2>/dev/null </dev/null; then
                st="$(python3 - "$WORK/$shard.cget.json" <<'PY' 2>/dev/null || echo unknown
import json, re, sys
g = json.load(open(sys.argv[1]))
s = g.get("state")
if not isinstance(s, str) or not s.strip():
    print("unknown")
else:
    print(re.sub(r"[\t\r\n]+", " ", s).strip())
PY
)"
            fi
            printf '%s\n' "$st" > "$WORK/$shard.last_state"
            case "$st" in
                queued|assigned|preparing|starting|running|finishing|unknown|"")
                    still_open=$((still_open + 1))
                    ;;
                *)
                    printf '%s\t-\t-\t0\n' "$st" > "$WORK/$shard.ended"
                    confirmed_n=$((confirmed_n + 1))
                    ;;
            esac
        done < "$WORK/jobs.tsv"
        [ "$still_open" -eq 0 ] && break
        if [ "$attempt" -lt "$verify_attempts" ] && [ "$verify_sleep" != "0" ]; then
            sleep "$verify_sleep"
        fi
        attempt=$((attempt + 1))
    done

    if [ "$confirmed_n" -gt 0 ]; then
        echo "test-sharded: confirmed terminal state for $confirmed_n shard job(s)." >&2
    fi

    # Phase 3: report every still-unresolved shard job ID loudly and leave it
    # un-ended so a subsequent cleanup pass retries cancellation.
    while IFS=$'\t' read -r shard job; do
        [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] || continue
        st="$(cat "$WORK/$shard.last_state" 2>/dev/null || echo unknown)"
        echo "test-sharded: WARNING: unresolved shard job $job (shard $shard/$SHARDS, state=$st); cancel may be pending node reconnect or failed!" >&2
        unresolved_n=$((unresolved_n + 1))
    done < "$WORK/jobs.tsv"

    if [ "$unresolved_n" -gt 0 ] || [ "$req_failed_n" -gt 0 ]; then
        return 1
    fi
    return 0
}

on_signal() {
    local sig="$1"
    # Defer signal exit across the critical submit-to-record window so a job
    # ID returned by compute run is always written to jobs.tsv and cancelled.
    if [ "$IN_SUBMIT" = 1 ]; then
        PENDING_SIGNAL="$sig"
        return 0
    fi
    if [ "$SIGNALLING" = 1 ]; then
        return 0
    fi
    SIGNALLING=1
    trap '' INT TERM HUP
    ABORTED=1
    kill_wait_tree
    echo "test-sharded: received SIG${sig}; cancelling remaining shard jobs..." >&2
    cancel_open || true
    case "$sig" in
        INT) exit 130 ;;
        HUP) exit 129 ;;
        *)   exit 143 ;;
    esac
}

cleanup() {
    trap '' INT TERM HUP
    kill_wait_tree
    cancel_open || true
    rm -rf "$WORK"
}

trap 'on_signal INT' INT
trap 'on_signal TERM' TERM
trap 'on_signal HUP' HUP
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

parse_submit_job() {
    python3 - "$1" <<'PY' 2>/dev/null
import json, re, sys
raw = open(sys.argv[1], errors="replace").read().strip()
if not raw:
    sys.exit(1)
if raw.startswith("{"):
    try:
        j = json.loads(raw).get("job")
        if isinstance(j, str) and j.strip() and not any(c in j for c in "\t\r\n "):
            print(j.strip())
            sys.exit(0)
    except Exception:
        pass
    sys.exit(1)
hex_pat = re.compile(r"^[0-9a-f]{8,64}$")
pat = re.compile(r"^[0-9A-Za-z][0-9A-Za-z._-]{5,63}$")
for line in raw.splitlines():
    tok = line.strip()
    if tok and (hex_pat.fullmatch(tok) or (pat.fullmatch(tok) and any(ch.isdigit() for ch in tok))):
        print(tok)
        sys.exit(0)
sys.exit(1)
PY
}

echo "test-sharded: submitting $SHARDS $SUITE shard(s) at ${SHA:0:12} (cpus=$CPUS mem=$MEM)"

for ((i = 1; i <= SHARDS; i++)); do
    cmd="$(build_shard_cmd "$i")"
    run_args=(compute run --any --os linux --arch x86_64)
    if [ "${#AVOID_ARGS[@]}" -gt 0 ]; then
        run_args+=("${AVOID_ARGS[@]}")
    fi
    # Use direct --detach (without --json) so compute run prints the job ID
    # straight from submit without an extra post-submit GET that could fail.
    run_args+=(--sha "$SHA" --cpus "$CPUS" --mem "$MEM" --needs "$NEEDS" --timeout "$TIMEOUT" --detach)
    [ -n "$TIER" ] && run_args+=(--tier "$TIER")
    [ -n "$WORKSPACE" ] && run_args+=(--workspace "$WORKSPACE")
    [ -n "$CACHE_NAME" ] && run_args+=(--cache "$CACHE_NAME")

    IN_SUBMIT=1
    # Isolate the submit child from process-group INT/TERM/HUP so a group
    # signal cannot kill compute run mid-flight before it prints the job ID.
    (
        trap '' INT TERM HUP
        exec "$K2_CLI" "${run_args[@]}" -- bash -c "set -euo pipefail; $cmd"
    ) >"$WORK/$i.submit.out" 2>"$WORK/$i.submit.err" </dev/null &
    submit_pid=$!
    submit_rc=0
    while :; do
        _wrc=0
        wait "$submit_pid" 2>/dev/null || _wrc=$?
        if [ "$_wrc" -eq 127 ]; then
            break
        fi
        submit_rc="$_wrc"
        if ! kill -0 "$submit_pid" 2>/dev/null; then
            break
        fi
    done

    # Always recover and record any valid issued job ID BEFORE acting on a
    # nonzero submit exit or deferred signal, so cleanup/on_signal cancels it.
    job=""
    if [ -s "$WORK/$i.submit.out" ]; then
        job="$(parse_submit_job "$WORK/$i.submit.out" || true)"
    fi
    if [ -n "$job" ]; then
        printf '%s\t%s\n' "$i" "$job" >> "$WORK/jobs.tsv"
        printf '  -> shard %s/%s  job %s\n' "$i" "$SHARDS" "$job"
    fi

    IN_SUBMIT=0
    if [ -n "$PENDING_SIGNAL" ]; then
        on_signal "$PENDING_SIGNAL"
    fi
    if [ "$submit_rc" != 0 ]; then
        echo "test-sharded: FAIL: shard $i/$SHARDS submit failed (exit $submit_rc): $(head -c 400 "$WORK/$i.submit.err")" >&2
        exit 1
    fi
    if [ -z "$job" ]; then
        echo "test-sharded: FAIL: shard $i/$SHARDS returned no valid job id: $(head -c 300 "$WORK/$i.submit.out")" >&2
        exit 1
    fi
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
import json, re, sys
g = json.load(open(sys.argv[1]))
state, ex = g.get("state"), g.get("exit")
if state in ("queued", "assigned", "preparing", "starting", "running", "finishing"):
    print("open")
    sys.exit(0)
clean = lambda s: re.sub(r"[\t\r\n]+", " ", str(s)).strip()
node = clean(g.get("node") or "?") or "?"
dur = g.get("durationSecs")
dur_i = int(dur) if isinstance(dur, (int, float)) else 0
if state == "done" and ex == 0:
    print(f"pass\t0\t{node}\t{dur_i}")
elif state == "done":
    print(f"fail\t{clean(ex)}\t{node}\t{dur_i}")
else:
    why = clean(g.get("reason") or state or "error") or "error"
    ex_s = clean(ex) if ex is not None else "-"
    print(f"error:{why}\t{ex_s}\t{node}\t{dur_i}")
PY
)" || return 1
    [ "$info" = "open" ] && return 1
    printf '%s\n' "$info" > "$WORK/$shard.ended"
    local status ex node dur
    IFS=$'\t' read -r status ex node dur <<< "$info"
    if [ "$status" = "pass" ]; then
        if [ "$SUITE" = "rust" ]; then
            "$K2_CLI" compute logs "$job" --tail 40 > "$WORK/$shard.pass.log" 2>&1 </dev/null || true
            python3 - "$WORK/$shard.pass.log" > "$WORK/$shard.tests" <<'PY'
import re, sys
txt = open(sys.argv[1], errors="replace").read()
matches = re.findall(r"\b([0-9]+)\s+tests?\s+run\b", txt)
print(matches[-1] if matches else 0)
PY
        fi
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
        cancel_open || true
        ANY_FAIL=1
        break
    fi

    MW=$(( LEFT < 540 ? LEFT : 540 ))
    "$K2_CLI" compute wait "${OPEN[@]}" --any --max-wait "${MW}s" --quiet >/dev/null 2>&1 </dev/null &
    WAIT_PID=$!
    wait "$WAIT_PID" || true
    WAIT_PID=""
    [ "$ABORTED" = 0 ] || exit 143

    collected=0
    while IFS=$'\t' read -r shard job; do
        [ -n "$job" ] && [ ! -f "$WORK/$shard.ended" ] || continue
        if collect_shard "$shard" "$job"; then
            collected=$((collected + 1))
            st="$(cut -f1 "$WORK/$shard.ended")"
            if [ "$st" != "pass" ]; then
                ANY_FAIL=1
                if [ "$FAIL_FAST" = 1 ]; then
                    cancel_open || true
                    break 2
                fi
            fi
        fi
    done < "$WORK/jobs.tsv"

    if [ "$collected" -eq 0 ]; then
        # Prevent busy-spin if compute wait returned early on transient error.
        sleep "${TEST_SHARDED_POLL_SLEEP:-2}" &
        WAIT_PID=$!
        wait "$WAIT_PID" || true
        WAIT_PID=""
        [ "$ABORTED" = 0 ] || exit 143
    fi
done

WALL=$(( $(date +%s) - T0 ))
PASSED=0
TOTAL_RUST_TESTS=0
echo ""
echo "test-sharded: summary ($SUITE, $SHARDS shard(s), wall $(fmt_dur "$WALL")):"
while IFS=$'\t' read -r shard job; do
    [ -n "$shard" ] || continue
    if [ -f "$WORK/$shard.ended" ]; then
        IFS=$'\t' read -r st ex node dur < "$WORK/$shard.ended"
        [ "$st" = "pass" ] && PASSED=$((PASSED + 1))
        if [ "$SUITE" = "rust" ] && [ -f "$WORK/$shard.tests" ]; then
            tc="$(cat "$WORK/$shard.tests" 2>/dev/null || echo 0)"
            case "$tc" in ''|*[!0-9]*) tc=0 ;; esac
            TOTAL_RUST_TESTS=$((TOTAL_RUST_TESTS + tc))
        fi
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
if [ "$SUITE" = "rust" ] && [ "$TOTAL_RUST_TESTS" -eq 0 ]; then
    echo "test-sharded: FAIL: 0 Rust tests ran across $SHARDS shard(s); refusing empty filter pass" >&2
    exit 1
fi
if [ "$SUITE" = "rust" ]; then
    echo "test-sharded: PASS ($PASSED/$SHARDS shards passed, $TOTAL_RUST_TESTS tests run in $(fmt_dur "$WALL"))"
else
    echo "test-sharded: PASS ($PASSED/$SHARDS shards passed in $(fmt_dur "$WALL"))"
fi
