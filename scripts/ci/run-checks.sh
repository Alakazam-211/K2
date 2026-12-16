#!/usr/bin/env bash
# run-checks.sh — run checks.yml's steps for one commit on K2 Compute
# nodes and post GitHub commit statuses (plan-ci-release-on-k2-compute-v1
# §3; prd-ci-release-on-compute-stage1-v1 §4).
#
#   scripts/ci/run-checks.sh <sha> [--parts web,help-native,rust-check,rust-test,audit] [--ref REF] [--wait-min N] [--rust-test-shards N]
#       Submit every part, then wait and collect until each job ended (or
#       N minutes, default 150). By hand, or release.sh.
#   scripts/ci/run-checks.sh <sha> --submit-only [--parts …] [--ref REF] [--wait-min N] [--rust-test-shards N]
#       Submit and return at once: the run is "in flight". The poller
#       (k2-ci-poll.sh) does this, so no run of it ever waits for a job.
#   scripts/ci/run-checks.sh --reap <sha>
#       Look at an in-flight run's jobs once. Every job ended (or the
#       deadline passed): post the final statuses, write the record, exit
#       0 (all passed) or 1. Still running: exit 10, nothing posted.
#
# Run from a checkout that is a K2 workspace with compute grants on the
# nodes (mac-b's CI checkout, workspace k2-ci). The commit need not be
# pushed: K2 Compute sends a git bundle.
#
# One job per part, each `--tier ci` (CI goes first in every node's queue;
# the workspace's grants need --ci):
#   k2-compute/web         scripts/ci/checks.sh web
#   k2-compute/help-native scripts/ci/checks.sh help-native
#   k2-compute/rust-check  scripts/ci/checks.sh rust-check
#   k2-compute/rust-test   scripts/ci/checks.sh rust-test
#   k2-compute/audit       scripts/ci/checks.sh audit
# Where: K2 picks the node (--any --os linux --arch x86_64) among the
# nodes this workspace is granted, never arch-box (--avoid when it is
# granted: an Arch node has no Debian sys: packages; K2_COMPUTE_AVOID).
# The grants are the fence: k2-ci is granted the Debian Ryzens rig7, rig8,
# rig9 and rig10 only, never rig12 (the fuzz node) or arch-box. K2_CI_NODE_WEB,
# K2_CI_NODE_HELP_NATIVE, K2_CI_NODE_RUST_CHECK, K2_CI_NODE_RUST_TEST,
# K2_CI_NODE_AUDIT pin a part to a node instead ("any" = the default).
#
# Rust: rust@<rust-toolchain.toml's channel AT <sha>> (scripts/lib/
# rust-pin.sh). An explicit rust@ need overrides the job checkout's file,
# so it must be the commit's own pin, never rust@stable.
#
# --ref REF: the branch the sha is the tip of. Each job then carries
# --supersede k2-ci/<REF>/<part>: a newer push to that branch cancels this
# run's jobs that haven't started yet (never a running one); they end
# "error … superseded".
#
# web (bun install) and audit (advisory databases, tool downloads) need
# the internet: Linux nodes give a team or own-trust server that by
# default. Keep both on Linux nodes (on macOS a team tenant gets none).
#
# Statuses: pending at submit, then success / failure (the checks failed)
# / error (infra: not submitted, cancelled, superseded, node lost, timed
# out, still running at the deadline), each "job <id> on <node>, <N>m",
# no link. scripts/ci/post-status.sh (K2_CI_DRY_RUN=1 prints instead).
#
# State in $K2_CI_STATE (default ~/.local/state/k2-ci):
#   inflight/<sha>.tsv  a run in flight: "#deadline <epoch>" then
#                       "<part>\t<job>" lines
#   runs/<sha>.json     a finished run's record. Never reads ~/.k2.
#
# Env: K2_CI_TIER (default ci; standard for a by-hand run from a workspace
# whose grants lack --ci), K2_CI_WORKSPACE (--workspace), K2_CI_MEM
# (default 24G; K2_CI_HELP_NATIVE_MEM default 4G), K2_CI_RUST_NEEDS /
# K2_CI_WEB_NEEDS / K2_CI_HELP_NATIVE_NEEDS / K2_CI_AUDIT_NEEDS,
# K2_CI_RUST_TEST_SHARDS (default 1; 2..16 splits rust-test across N
# parallel compute jobs via `checks.sh rust-test --shard I/N` and combines
# their verdict into one k2-compute/rust-test status).
#
# Cache generations (Blacksmith, prd-compute-blacksmith-class-v1): plain
# non-release CI jobs submitted here use --sha with no --secret and no
# release receipt, so they automatically fork CoW target generations on
# any node whose owner enabled `sudo k2-node admin cache-gens on`. Release
# builds (receipt v2) never use cache generations and always stay private.
set -euo pipefail

usage() {
    echo "usage: run-checks.sh <40-hex sha> [--parts a,b] [--ref REF] [--wait-min N] [--rust-test-shards N] [--submit-only]" >&2
    echo "       run-checks.sh --reap <40-hex sha>" >&2
    exit 2
}

MODE=run
SHA=""
if [ "${1:-}" = "--reap" ]; then
    MODE=reap
    SHA="${2:-}"
    [ $# -eq 2 ] || usage
    shift 2
else
    SHA="${1:-}"
    [ $# -ge 1 ] && shift
fi
[[ "$SHA" =~ ^[0-9a-f]{40}$ ]] || usage
PARTS="web,help-native,rust-check,rust-test,audit"
WAIT_MIN="${K2_CI_WAIT_MIN:-150}"
RUST_TEST_SHARDS="${K2_CI_RUST_TEST_SHARDS:-1}"
REF=""
while [ $# -gt 0 ]; do
    case "$1" in
        --parts) PARTS="${2:-}"; shift 2 ;;
        --wait-min) WAIT_MIN="${2:-}"; shift 2 ;;
        --rust-test-shards) RUST_TEST_SHARDS="${2:-}"; shift 2 ;;
        --ref) REF="${2:-}"; shift 2 ;;
        --submit-only) MODE=submit; shift ;;
        *) usage ;;
    esac
done
case "$WAIT_MIN" in ''|*[!0-9]*) usage ;; esac
case "$RUST_TEST_SHARDS" in ''|*[!0-9]*|0) usage ;; esac
[ "$RUST_TEST_SHARDS" -le 16 ] || usage

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CI="$ROOT/scripts/ci"
K2="${K2_BIN:-k2}"
STATE="${K2_CI_STATE:-$HOME/.local/state/k2-ci}"
INFLIGHT="$STATE/inflight/$SHA.tsv"
mkdir -p "$STATE/runs" "$STATE/inflight"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-ci-${SHA:0:12}.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

status() { bash "$CI/post-status.sh" "$SHA" "$1" "k2-compute/$2" "$3" || echo "  (status for $2 not posted)" >&2; }

node_for() {
    case "$1" in
        web) echo "${K2_CI_NODE_WEB:-any}" ;;
        help-native) echo "${K2_CI_NODE_HELP_NATIVE:-any}" ;;
        rust-check) echo "${K2_CI_NODE_RUST_CHECK:-any}" ;;
        rust-test) echo "${K2_CI_NODE_RUST_TEST:-any}" ;;
        audit) echo "${K2_CI_NODE_AUDIT:-any}" ;;
    esac
}

submit() {
    git -C "$ROOT" cat-file -e "${SHA}^{commit}" 2>/dev/null || git -C "$ROOT" fetch -q origin "$SHA" \
        || { echo "FATAL: commit $SHA is not here and can't be fetched" >&2; exit 1; }
    if [ -s "$INFLIGHT" ]; then
        echo "FATAL: a run of ${SHA:0:12} is already in flight ($INFLIGHT); reap it first: run-checks.sh --reap $SHA" >&2
        exit 1
    fi
    # shellcheck source=scripts/lib/rust-pin.sh
    source "$ROOT/scripts/lib/rust-pin.sh"
    # shellcheck source=scripts/lib/compute-tier.sh
    source "$ROOT/scripts/lib/compute-tier.sh"
    local rust t
    rust="$(k2_rust_need "$SHA")"
    local -a tier_args=() avoid_args=()
    while IFS= read -r t; do [ -n "$t" ] && tier_args+=("$t"); done < <(K2_BIN="$K2" k2_compute_tier_args "${K2_CI_TIER:-ci}")
    # A part K2 places itself never lands on arch-box (Arch: no apt sys:).
    while IFS= read -r t; do [ -n "$t" ] && avoid_args+=("$t"); done < <(K2_BIN="$K2" k2_compute_avoid_args)
    # cargo-nextest: rust-test runs nextest (.config/nextest.toml, profile ci).
    # node@22: some Rust tests run node (the App templates need 22+).
    # libssl-dev as checks.yml's apt line; libasound2-dev for the native-voice
    # crates (kessel-audio, cpal/ALSA) a workspace build reaches.
    local rust_needs="${K2_CI_RUST_NEEDS:-$rust,cargo-nextest,cmake@3,node@22,sys:pkg-config,sys:zlib1g-dev,sys:libssl-dev,sys:libasound2-dev}"
    local web_needs="${K2_CI_WEB_NEEDS:-bun@1.2,node@22,python@3.12}"
    local help_native_needs="${K2_CI_HELP_NATIVE_NEEDS:-python@3.12}"
    local audit_needs="${K2_CI_AUDIT_NEEDS:-$rust,python@3.12,sys:pkg-config}"
    local -a parts
    IFS=',' read -r -a parts <<< "$PARTS"
    local p
    for p in "${parts[@]}"; do
        case "$p" in web|help-native|rust-check|rust-test|audit) ;; *) echo "unknown part $p" >&2; exit 2 ;; esac
    done
    printf '#deadline\t%s\n' "$(( $(date +%s) + WAIT_MIN * 60 ))" > "$INFLIGHT.new"
    local node needs part_mem out job code
    local -a args
    for p in "${parts[@]}"; do
        node="$(node_for "$p")"
        needs="$rust_needs"; [ "$p" = web ] && needs="$web_needs"; [ "$p" = help-native ] && needs="$help_native_needs"; [ "$p" = audit ] && needs="$audit_needs"
        part_mem="${K2_CI_MEM:-24G}"; [ "$p" = help-native ] && part_mem="${K2_CI_HELP_NATIVE_MEM:-4G}"
        if [ "$p" = "rust-test" ] && [ "$RUST_TEST_SHARDS" -gt 1 ]; then
            status pending "$p" "submitting ($RUST_TEST_SHARDS shards)"
            local i submitted=0 err_code=""
            for ((i = 1; i <= RUST_TEST_SHARDS; i++)); do
                args=(compute run)
                if [ "$node" = any ]; then
                    args+=(--any --os linux --arch x86_64 ${avoid_args[@]+"${avoid_args[@]}"})
                else
                    args+=("$node")
                fi
                args+=(--sha "$SHA" ${tier_args[@]+"${tier_args[@]}"} --detach --json --needs "$needs" --mem "${K2_CI_MEM:-24G}"
                    --timeout 2h --queue-timeout 2h --retries 1)
                [ -n "$REF" ] && args+=(--supersede "k2-ci/${REF#refs/heads/}/rust-test-s$i")
                [ -n "${K2_CI_WORKSPACE:-}" ] && args+=(--workspace "$K2_CI_WORKSPACE")
                if out="$(cd "$ROOT" && "$K2" "${args[@]}" -- bash scripts/ci/checks.sh rust-test --shard "$i/$RUST_TEST_SHARDS" 2>"$WORK/$p-s$i.err")" \
                    && job="$(printf '%s' "$out" | python3 -c 'import json,sys; print(json.load(sys.stdin)["job"])' 2>/dev/null)"; then
                    printf 'rust-test/%s\t%s\n' "$i" "$job" >> "$INFLIGHT.new"
                    submitted=$((submitted + 1))
                    echo "  rust-test ($i/$RUST_TEST_SHARDS) -> job ${job:0:8}"
                else
                    code="$(python3 -c 'import json,sys
try: print(json.loads(open(sys.argv[1]).read().strip().splitlines()[-1]).get("error","submit_failed"))
except Exception: print("submit_failed")' "$WORK/$p-s$i.err")"
                    printf 'rust-test/%s\t-\t%s\n' "$i" "$code" >> "$INFLIGHT.new"
                    err_code="$code"
                    echo "  ✗ rust-test ($i/$RUST_TEST_SHARDS): not submitted ($code)" >&2
                fi
            done
            if [ -n "$err_code" ]; then
                status error "$p" "not submitted: $submitted/$RUST_TEST_SHARDS shards ($err_code)"
            else
                status pending "$p" "$RUST_TEST_SHARDS shards queued ($rust)"
            fi
            continue
        fi
        status pending "$p" "submitting ($([ "$node" = any ] && echo "K2 picks the node" || echo "$node"))"
        args=(compute run)
        if [ "$node" = any ]; then
            args+=(--any --os linux --arch x86_64 ${avoid_args[@]+"${avoid_args[@]}"})
        else
            args+=("$node")
        fi
        args+=(--sha "$SHA" ${tier_args[@]+"${tier_args[@]}"} --detach --json --needs "$needs" --mem "$part_mem"
            --timeout 2h --queue-timeout 2h --retries 1)
        [ -n "$REF" ] && args+=(--supersede "k2-ci/${REF#refs/heads/}/$p")
        [ -n "${K2_CI_WORKSPACE:-}" ] && args+=(--workspace "$K2_CI_WORKSPACE")
        if out="$(cd "$ROOT" && "$K2" "${args[@]}" -- bash scripts/ci/checks.sh "$p" 2>"$WORK/$p.err")" \
            && job="$(printf '%s' "$out" | python3 -c 'import json,sys; print(json.load(sys.stdin)["job"])' 2>/dev/null)"; then
            printf '%s\t%s\n' "$p" "$job" >> "$INFLIGHT.new"
            status pending "$p" "job ${job:0:8} queued ($rust)"
            echo "  $p → job ${job:0:8}"
        else
            code="$(python3 -c 'import json,sys
try: print(json.loads(open(sys.argv[1]).read().strip().splitlines()[-1]).get("error","submit_failed"))
except Exception: print("submit_failed")' "$WORK/$p.err")"
            printf '%s\t-\t%s\n' "$p" "$code" >> "$INFLIGHT.new"
            status error "$p" "not submitted: $code"
            echo "  ✗ $p: not submitted ($code)" >&2
        fi
    done
    mv "$INFLIGHT.new" "$INFLIGHT"
}

# One look at every job of the in-flight run. Exit codes: 0 all passed,
# 1 done with a failure or error, 10 still running (before the deadline).
reap() {
    [ -s "$INFLIGHT" ] || { echo "FATAL: no run of ${SHA:0:12} in flight ($INFLIGHT)" >&2; exit 1; }
    local deadline now late=0
    deadline="$(awk -F'\t' '$1=="#deadline" {print $2}' "$INFLIGHT")"
    now="$(date +%s)"
    [ -n "$deadline" ] && [ "$now" -ge "$deadline" ] && late=1
    local p job extra pending=0
    : > "$WORK/lines"
    while IFS=$'\t' read -r p job extra; do
        case "$p" in ''|'#'*) continue ;; esac
        if [ "$job" = "-" ]; then
            printf '%s\t-\terror\tnot submitted: %s\tnot-submitted\n' "$p" "$extra" >> "$WORK/lines"
            continue
        fi
        local safe_p="${p//\//_}"
        "$K2" compute get "$job" --json > "$WORK/$safe_p.json" 2>/dev/null < /dev/null || true
        python3 - "$WORK/$safe_p.json" "$p" "$job" "$late" >> "$WORK/lines" <<'PY'
import json, sys
path, part, job, late = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4] == "1"
try:
    v = json.load(open(path))
except Exception:
    v = None
def out(state, desc, raw):
    print("%s\t%s\t%s\t%s\t%s" % (part, job, state, desc.replace("\t", " "), raw))
if not v:
    out("error" if late else "running", "job %s: no result from K2" % job[:8], "unknown")
    sys.exit(0)
short, node = v.get("short") or job[:8], v.get("node") or "?"
mins = max(1, round((v.get("durationSecs") or 0) / 60))
st, ex, reason = v.get("state"), v.get("exit"), v.get("reason") or ""
if st == "done" and ex == 0:
    out("success", "job %s on %s, %dm" % (short, node, mins), st)
elif st == "done":
    out("failure", "job %s on %s: exit %s after %dm (k2 compute logs %s --failures)" % (short, node, ex, mins, short), st)
elif st in ("queued", "assigned", "running", "finishing"):
    if late:
        out("error", "job %s on %s still %s at the deadline" % (short, node, st), st)
    else:
        out("running", "job %s on %s %s" % (short, node, st), st)
elif "supersed" in reason:
    out("error", "job %s superseded by a newer push" % short, st)
else:
    out("error", "job %s on %s: %s (%s)" % (short, node, st, reason), st)
PY
    done < "$INFLIGHT"
    pending="$(awk -F'\t' '$3=="running"' "$WORK/lines" | wc -l | tr -d ' ')"
    if [ "$pending" != 0 ]; then
        echo "  ${SHA:0:12}: $pending part(s) still running"
        return 10
    fi
    # Collapse sharded part rows (e.g. rust-test/1..rust-test/N) into one
    # combined status and run-record entry with per-shard job ids preserved.
    python3 - "$WORK/lines" "$WORK/final.tsv" "$SHA" "$STATE/runs/$SHA.json" <<'PY'
import json, sys, time
rows = []
for line in open(sys.argv[1]):
    p, job, state, desc, raw = line.rstrip("\n").split("\t")
    rows.append((p, job, state, desc, raw))

order = []
grouped = {}
plain = {}
for p, job, state, desc, raw in rows:
    if "/" in p:
        base = p.split("/", 1)[0]
        if base not in grouped:
            order.append(("sharded", base))
            grouped[base] = []
        grouped[base].append({"part": p, "job": job, "state": state, "description": desc})
    else:
        order.append(("plain", p))
        plain[p] = (job, state, desc)

final_lines = []
parts_json = []
all_ok = True
for kind, name in order:
    if kind == "plain":
        job, state, desc = plain[name]
        final_lines.append((name, job, state, desc))
        parts_json.append({"part": name, "job": job, "state": state, "description": desc})
        if state != "success":
            all_ok = False
    else:
        shards = grouped[name]
        n = len(shards)
        fails = [s for s in shards if s["state"] == "failure"]
        errs = [s for s in shards if s["state"] == "error"]
        if fails:
            state = "failure"
            first = fails[0]
            desc = "%d/%d shards failed (%s)" % (len(fails), n, first["description"])
        elif errs:
            state = "error"
            first = errs[0]
            desc = "%d/%d shards errored (%s)" % (len(errs), n, first["description"])
        else:
            state = "success"
            shorts = ",".join(s["job"][:8] for s in shards)
            desc = "%d/%d shards passed (jobs %s)" % (n, n, shorts)
        if state != "success":
            all_ok = False
        final_lines.append((name, shards[0]["job"], state, desc))
        parts_json.append({"part": name, "job": shards[0]["job"], "state": state, "description": desc, "shards": shards})

with open(sys.argv[2], "w") as f:
    for name, job, state, desc in final_lines:
        f.write("%s\t%s\t%s\t%s\n" % (name, job, state, desc))
json.dump({"sha": sys.argv[3], "at": int(time.time()), "parts": parts_json, "ok": all_ok},
          open(sys.argv[4], "w"), indent=2)
PY
    local rc=0 state desc
    while IFS=$'\t' read -r p job state desc; do
        status "$state" "$p" "$desc"
        echo "  $p: $state - $desc"
        [ "$state" = success ] || rc=1
    done < "$WORK/final.tsv"
    rm -f "$INFLIGHT"
    return "$rc"
}

case "$MODE" in
    submit) submit ;;
    reap) rc=0; reap || rc=$?; exit "$rc" ;;
    run)
        submit
        while :; do
            ids="$(awk -F'\t' '$1 !~ /^#/ && $2 != "-" {print $2}' "$INFLIGHT" | tr '\n' ' ')"
            if [ -n "${ids// /}" ]; then
                # shellcheck disable=SC2086
                "$K2" compute wait $ids --max-wait 9m --quiet >/dev/null 2>"$WORK/wait.err" || true
            fi
            rc=0
            reap || rc=$?
            [ "$rc" = 10 ] || exit "$rc"
            # wait normally blocks up to 9 min; if it came back at once (daemon
            # restarting), don't spin.
            sleep "${K2_CI_REAP_PAUSE:-5}"
        done
        ;;
esac
