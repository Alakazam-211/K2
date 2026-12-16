# shellcheck shell=bash
# release-gates.sh — release.sh's pre-flight gates (Step 0.5, and the Linux
# build gate of Step 0.6) as parallel K2 Compute jobs, and
# `release.sh --gates-only [<commit>]`, which runs only them.
#
# Sourced after rust-pin.sh, compute-tier.sh and linux-gate-spec.sh. Sets no
# shell options; release.sh runs under set -euo pipefail.
#
# The gates (one job each, at one commit, --tier ci, detached):
#   cargo-linux     RUSTFLAGS='-D warnings' cargo check --workspace
#                   --all-targets on a Linux x86 node K2 picks (never
#                   k2-arch), the pinned Rust: the old Step 0.6 job.
#   cargo-macos     the same check on macOS (the code behind cfg(macos)).
#                   In a release it runs HERE, on the release Mac, beside
#                   the jobs (its target/ is warm and Step 2 builds here
#                   anyway); --gates-only sends it to K2_RELEASE_MAC_CHECK_NODE.
#                   K2_RELEASE_MAC_CHECK=local|compute picks. On the Mac lane
#                   (12 GB share) it runs one crate at a time
#                   (CARGO_BUILD_JOBS=1, K2_RELEASE_MAC_CHECK_JOBS): 4 and 2
#                   went over 8 GB, and 1 still peaked at 7.8 GB (4m49s
#                   warm, 11-11); brand k5's check went past 8 GB at 1
#                   (8.2 GB, 12-07), so it asks --mem 12G. A release keeps
#                   it here: it never goes to that lane unless asked, and a
#                   node problem there (mem_cap) reruns it here.
#   vitest          the full suite on Linux x86 nodes K2 places, in
#                   K2_RELEASE_VITEST_SHARDS jobs (default 4: gates
#                   vitest-1of4 … vitest-4of4, `--shard=i/4`, each --cpus 4
#                   --mem 8G, 3 workers; every shard must pass). The shards
#                   --avoid the nodes K2_COMPUTE_AVOID names (as every gate
#                   does: k2_compute_avoid_args) and the ones
#                   K2_RELEASE_VITEST_AVOID names (the launcher sets it to
#                   the release's build nodes and the nodes that also host
#                   customer services), only the ones this workspace is
#                   granted, and none of K2_RELEASE_VITEST_AVOID's when that
#                   would leave no Linux x86 node online. Unset: no avoids
#                   beyond K2_COMPUTE_AVOID's. So they neither queue behind
#                   nor slow the Step 1.6c builds.
#                   K2_RELEASE_VITEST_NODE pins it to one node (--cpus 7
#                   --mem 8G, 6 workers), unsharded unless
#                   K2_RELEASE_VITEST_SHARDS says otherwise. It used to
#                   default to the Mac lane, which the release server's CI
#                   jobs couldn't always use, and which an Intel compute
#                   build (K2_INTEL_MAC_BUILD=compute, --exclusive) needs to
#                   itself while the gates run (0.47.5).
#   typecheck-web   bun run typecheck:web (tsc-rs) on a Linux x86 node.
#   vite-build-web  bun run vite:build:web on a Linux x86 node.
#   isolation-kernel  (by name only, k2rg_local) Agent Isolation's
#                   real-kernel tests: scripts/agent-isolation-kernel-gate.sh
#                   builds on compute and runs them on K2_ISO_HOST.
#   ratchet         the checks that need no build, on a Linux x86 node:
#                   the two Mac test lists match the test files
#                   (scripts/ci/k2-node-mac-tests.sh check and
#                   k2-daemon-mac-tests.sh check), no new hard-coded
#                   k2.dev in Rust or renderer code (scripts/garden/
#                   zone-gate.py, once per area),
#                   then scripts/garden/ratchet.sh: the biggest source
#                   files may only get smaller.
# Each job's command runs under set -euo pipefail, and a gate passes only
# with exit 0 AND its result line in the log (vitest's "Tests … passed",
# cargo's "Finished", vite's "built in", the typecheck's marker line, the
# ratchet's "ratchet: ok."):
# exit 0 without one is a failure, never a pass.
#
# Settings:
#   K2_RELEASE_GATES             compute (default) | local (the old serial
#                                path on this Mac, plus Step 0.6's own job)
#   K2_RELEASE_MAC_CHECK         local | compute (default: local in a
#                                release, compute for --gates-only)
#   K2_RELEASE_MAC_CHECK_NODE    default K2RG_MAC_CHECK_NODE_DEFAULT
#   K2_RELEASE_VITEST_NODE       pins the vitest gate to that node; unset
#                                (the default): Linux x86 nodes K2 places
#   K2_RELEASE_VITEST_SHARDS     vitest jobs (1-16; default 4, or 1 when
#                                K2_RELEASE_VITEST_NODE pins one node)
#   K2_RELEASE_VITEST_AVOID      more nodes the vitest shards avoid, beside
#                                K2_COMPUTE_AVOID's (comma list; default
#                                none: the launcher sets it)
#   K2_RELEASE_VITEST_ALLOW_FALLBACK  1: when no granted node is free
#                                outside K2_RELEASE_VITEST_AVOID, the shards
#                                go where K2 places them (a warning) instead
#                                of failing (default 0)
#   K2_RELEASE_GATES_TIER        default ci (the release grant has --ci)
#   K2_RELEASE_GATES_WORKSPACE   sends --workspace
#   K2_RELEASE_GATES_CACHE       1 (default): the cargo gates keep their
#                                target/ in a node cache (--cache), so
#                                dependencies stay built between releases
#   K2_RELEASE_GATES_MAX_WAIT_MIN  default 60
#   K2_RELEASE_GATES_LIST        --gates-only: only these gates (comma list)
#   K2_COMPUTE_AVOID             nodes K2 never picks (compute-tier.sh)
#   K2_BIN                       the k2 CLI (tests stub it)
#
#   k2rg_mode                     compute | local
#   k2rg_reachable                0 = compute can take the gates; else a
#                                 reason in K2RG_WHY
#   k2rg_begin <sha> <release|gates-only>
#   k2rg_submit_all               send every gate. 1 = K2 Compute refused a
#                                 job (a release runs the gates here); 2 = no
#                                 granted node is free for the vitest shards
#                                 outside K2_RELEASE_VITEST_AVOID (a release
#                                 stops: fix the grants)
#   k2rg_wait_all                 one line per gate as each ends. 0 = every
#                                 gate passed or had a node problem (those
#                                 are in K2RG_INFRA, for the caller to run
#                                 here); 1 = a gate failed (the rest are
#                                 cancelled); 2 = still running at the cap.
#                                 K2RG_LINUX_OK=1 once cargo-linux passed.
#   k2rg_cancel_open              cancel the gate jobs that haven't ended
#   k2rg_local <gate>             run one gate here, the old way
#   k2rg_local_clean <gate>       the same in a clean worktree at K2RG_SHA
#                                 (Step 3.9's reruns); k2rg_local_clean_done
#   k2rg_local_all                the old Step 0.5, serial, here
#   k2rg_gates_only <rev>         release.sh --gates-only
#   k2rg_mac_check_bg_on          0 unless K2_RELEASE_MAC_CHECK_BG=0
#   k2rg_mac_check_bg_start <top> the release's macOS check here, in the
#                                 background (see "The macOS check beside
#                                 the release" below)
#   k2rg_mac_check_bg_failed      0 = it ended, and failed (never waits)
#   k2rg_mac_check_bg_join        wait for it, print its line; its exit code
#   k2rg_mac_check_bg_kill        stop it (the EXIT trap)

# Sent in this order: vitest first, so on a one-slot Mac node it queues
# ahead of the macOS check when --gates-only sends both there.
K2RG_GATES_ALL="vitest cargo-linux cargo-macos typecheck-web vite-build-web ratchet"
# This library's own folder (scripts/lib), for the scripts beside it: a gate
# run here finds them from where it is, not from the git root of the caller.
K2RG_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Where K2_RELEASE_MAC_CHECK=compute (and --gates-only) sends the macOS check.
K2RG_MAC_CHECK_NODE_DEFAULT="k2n1-m4"
# The ratchet gate's commands, the same on compute and here. The ratchet is
# last: its "ratchet: ok." is the line the gate's log must end with. Joined
# with &&, so a list check that fails stops the gate there even where the
# caller has set -e switched off (k2rg_local ... || ...).
K2RG_NO_BUILD_CHECKS="bash scripts/ci/k2-node-mac-tests.sh check && bash scripts/ci/k2-daemon-mac-tests.sh check && python3 scripts/garden/zone-gate.py && python3 scripts/garden/zone-gate.py --area renderer && python3 scripts/garden/zone-gate.py --area builders && python3 scripts/garden/zone-gate.py --area k5 && bash scripts/garden/ratchet.sh"
K2RG_STATE=""
K2RG_SHA=""
K2RG_KIND=""
K2RG_INFRA=""
K2RG_LINUX_OK=0
K2RG_LINUX_JOB=""

_k2rg_k2() { "${K2_BIN:-k2}" "$@"; }

k2rg_mode() {
    case "${K2_RELEASE_GATES:-compute}" in
        compute|local) printf '%s\n' "${K2_RELEASE_GATES:-compute}" ;;
        *) echo "FATAL: K2_RELEASE_GATES must be compute or local (got $K2_RELEASE_GATES)" >&2; return 2 ;;
    esac
}

# The mac check's place: K2_RELEASE_MAC_CHECK, else local in a release and
# compute for --gates-only.
_k2rg_mac_where() {
    local d=local
    [ "$K2RG_KIND" = gates-only ] && d=compute
    case "${K2_RELEASE_MAC_CHECK:-$d}" in
        local|compute) printf '%s\n' "${K2_RELEASE_MAC_CHECK:-$d}" ;;
        *) echo "FATAL: K2_RELEASE_MAC_CHECK must be local or compute (got $K2_RELEASE_MAC_CHECK)" >&2; return 2 ;;
    esac
}

# How many jobs the vitest gate is split into (1 = one job, gate "vitest").
_k2rg_vitest_shards() {
    local d=4
    [ -n "${K2_RELEASE_VITEST_NODE:-}" ] && d=1
    case "${K2_RELEASE_VITEST_SHARDS:-$d}" in
        [1-9]|1[0-6]) printf '%s\n' "${K2_RELEASE_VITEST_SHARDS:-$d}" ;;
        *) echo "FATAL: K2_RELEASE_VITEST_SHARDS must be 1 to 16 (got $K2_RELEASE_VITEST_SHARDS)" >&2; return 2 ;;
    esac
}

# The vitest gate's names: "vitest" unsharded, else vitest-1ofN … vitest-NofN.
_k2rg_vitest_gates() {
    local n i out=""
    n="$(_k2rg_vitest_shards)" || return 2
    if [ "$n" = 1 ]; then printf 'vitest\n'; return 0; fi
    i=1
    while [ "$i" -le "$n" ]; do out="$out vitest-${i}of$n"; i=$((i + 1)); done
    printf '%s\n' "${out# }"
}

# The gates sent to compute, in order.
_k2rg_compute_gates() {
    local g s vg out=""
    vg="$(_k2rg_vitest_gates)" || return 2
    for g in $K2RG_GATES_ALL; do
        if [ "$g" = vitest ]; then
            for s in $vg; do
                # --gates-only may rerun some gates: K2_RELEASE_GATES_LIST=vitest
                # (every shard) or vitest-2of4 (one shard).
                if [ "$K2RG_KIND" = gates-only ] && [ -n "${K2_RELEASE_GATES_LIST:-}" ]; then
                    case ",$K2_RELEASE_GATES_LIST," in *",vitest,"*|*",$s,"*) ;; *) continue ;; esac
                fi
                out="$out $s"
            done
            continue
        fi
        # --gates-only may rerun some gates: K2_RELEASE_GATES_LIST=vitest,cargo-linux
        if [ "$K2RG_KIND" = gates-only ] && [ -n "${K2_RELEASE_GATES_LIST:-}" ]; then
            case ",$K2_RELEASE_GATES_LIST," in *",$g,"*) ;; *) continue ;; esac
        fi
        if [ "$g" = cargo-macos ] && [ "$(_k2rg_mac_where)" != compute ]; then
            continue
        fi
        out="$out $g"
    done
    printf '%s\n' "${out# }"
}

# The placement flags for the vitest shards (one per line), from ONE read
# of the node list (the release workspace's when K2_RELEASE_GATES_WORKSPACE
# is set): `--avoid <node>` for each node of K2_COMPUTE_AVOID (by default
# the Arch build node) the list shows, every node this server labels `release`
# (releaseNode: `k2 compute node label <node> --add release`) and each
# node K2_RELEASE_VITEST_AVOID names (comma or space list; the launcher's),
# as long as a node this workspace can use is free outside them all. No
# node is named here.
#
# "Can use" (0.47.6): online, active, Linux x86, granted to the workspace
# (with --ci when the gates are --tier ci, and at least the shards' 45m a
# job), not pinned-only, not off its allow-nodes list, not waiting on the
# owner's confirm; and as K2 would place there: not paused by this server,
# retiring or set aside, its offer active and available with no refusal and
# at least the shards' 4 CPUs and 8 GiB, its share (a shared node) active
# with limits that take a shard (and gate jobs for --tier ci).
# "Free": also not full now (every slot busy: the shards would wait behind
# other jobs). The owner's list holds every enrolled node, so the grant
# decides. Grants and allow-nodes are hard fences: K2 never places a job
# outside them, whatever --avoid says.
#
# When the only usable spares are full, it waits for one to free
# (K2_RELEASE_VITEST_BUSY_WAIT_SECS, default 10 min, reading the list again
# every K2_RELEASE_VITEST_BUSY_POLL_SECS, default 1 min, with a line naming
# who is busy), then goes on as below.
#
# Fails (exit 1, nothing printed on stdout) when none is free outside the
# list (rc.6: the shards then went to the release's own build nodes),
# naming the usable nodes and the fix, unless
# K2_RELEASE_VITEST_ALLOW_FALLBACK=1: then a warning and K2_COMPUTE_AVOID's
# alone, which are never dropped. Also fails, fallback or not, when the
# avoids can't be enforced: this CLI has no --avoid, or the list doesn't
# read (an unknown K2_RELEASE_GATES_WORKSPACE: 404).
_k2rg_vitest_placement() {
    local help json tier="${K2_RELEASE_GATES_TIER:-ci}" cant="  ✗ vitest: can't keep the vitest shards off the release's nodes"
    local -a nargs=(compute nodes --json)
    help="$(_k2rg_k2 compute --help 2>/dev/null </dev/null || true)"
    if ! printf '%s' "$help" | grep -q -- '--avoid'; then
        echo "$cant: this k2 CLI ($(_k2rg_k2 --version 2>/dev/null </dev/null || echo old)) has no --avoid (0.46.8+); update K2." >&2
        return 1
    fi
    [ -n "${K2_RELEASE_GATES_WORKSPACE:-}" ] && nargs+=(--workspace "$K2_RELEASE_GATES_WORKSPACE")
    local cap="${K2_RELEASE_VITEST_BUSY_WAIT_SECS:-600}" poll="${K2_RELEASE_VITEST_BUSY_POLL_SECS:-60}" waited=0 final out rc
    [[ "$cap" =~ ^[0-9]+$ && "$poll" =~ ^[0-9]+$ && "$poll" -gt 0 ]] || { echo "  ✗ vitest: K2_RELEASE_VITEST_BUSY_WAIT_SECS and _POLL_SECS are seconds (poll above 0)" >&2; return 1; }
    while :; do
        final=0
        [ "$waited" -ge "$cap" ] && final=1
        rc=0
        out="$(_k2rg_vitest_placement_once "$tier" "$cant" "$final" "${nargs[@]}")" || rc=$?
        if [ "$rc" = 3 ]; then
            echo "  vitest: waiting for a granted node outside the release nodes; busy now: ${out#BUSY } ($((waited / 60))m$(printf '%02d' $((waited % 60)))s of $((cap / 60))m)" >&2
            sleep "$poll"
            waited=$((waited + poll))
            continue
        fi
        [ "$rc" = 0 ] || return "$rc"
        [ -z "$out" ] || printf '%s\n' "$out"
        return 0
    done
}

# One read of the node list and its verdict (see _k2rg_vitest_placement):
# the --avoid lines (0), a refusal (1), or `BUSY <nodes>` (3: the only
# usable spares are full; only when <final> is 0).
_k2rg_vitest_placement_once() { # <tier> <cant> <final> <k2 args…>
    local tier="$1" cant="$2" final="$3" json
    shift 3
    local nrc=0
    json="$(_k2rg_k2 "$@" 2>"${K2RG_STATE:-/tmp}/placement.err" </dev/null)" || nrc=$?
    # A failed command fails, whatever it printed.
    [ "$nrc" = 0 ] || json=""
    printf '%s' "$json" | python3 -c '
import json, re, sys
hard = [w for w in re.split(r"[,\s]+", sys.argv[1]) if w]
listed = [w for w in re.split(r"[,\s]+", sys.argv[2]) if w]
tier, ws, fallback, cant = sys.argv[3], sys.argv[4], sys.argv[5] == "1", sys.argv[6]
try:
    nodes = json.load(sys.stdin)["nodes"]
    assert isinstance(nodes, list)
except Exception:
    err = open(sys.argv[7], errors="replace").read().strip()[:300] if sys.argv[7] else ""
    print("%s: the node list%s does not read (%s). Check K2_RELEASE_GATES_WORKSPACE." % (cant, (" of workspace %s" % ws) if ws else "", err or "no JSON"), file=sys.stderr)
    sys.exit(1)
names = [n.get("name") for n in nodes if isinstance(n, dict)]
base = [w for w in hard if w in names]
# releaseNode: true / false from a 0.47.6+ controller; a node it could not
# read the label of (null, or no key while others have one) is avoided.
said = any(isinstance(n, dict) and "releaseNode" in n for n in nodes)
labelled = [n.get("name") for n in nodes if isinstance(n, dict) and n.get("releaseNode") is not False] if said else []
if not said and nodes:
    if not listed:
        print("%s: this K2 server (before 0.47.6) does not say which nodes are labelled release, and K2_RELEASE_VITEST_AVOID names none. Set K2_RELEASE_VITEST_AVOID to the release build nodes." % cant, file=sys.stderr)
        sys.exit(1)
    print("  WARNING: this K2 server (before 0.47.6) does not say which nodes are labelled release, so it can\u2019t read the release labels: the vitest shards avoid K2_RELEASE_VITEST_AVOID only.".replace("\u2019", "\x27"), file=sys.stderr)
soft = []
# A listed name not in the list is left out (an older K2 refuses it).
for w in [w for w in listed if w in names] + labelled:
    if w not in soft and w not in base:
        soft.append(w)
def usable(n):
    g = n.get("grant")
    o = n.get("offer")
    caps = o.get("caps") if isinstance(o, dict) else None
    share = n.get("share")
    return (n.get("online") is True and n.get("state", "active") == "active"
            and n.get("os") == "linux" and n.get("arch") == "x86_64"
            and isinstance(g, dict) and (tier != "ci" or g.get("allowCi") is True)
            and isinstance(g.get("maxJobSecs"), int) and g["maxJobSecs"] >= 45 * 60
            and n.get("allowed") is not False and not n.get("pinnedOnly")
            and not str(n.get("confirmedBy") or "").startswith("link:")
            and not n.get("controllerPause") and not n.get("retiring") and not n.get("setAsideUntil")
            and isinstance(o, dict) and o.get("control") == "active" and o.get("available") is True and not o.get("refusal")
            and isinstance(caps, dict) and (caps.get("cpu_millis") or 0) >= 4000 and (caps.get("mem_bytes") or 0) >= 8 << 30
            and (share is None or (isinstance(share, dict) and share.get("state") == "active" and share_fits(share.get("limits")))))
def share_fits(lim):
    # A shared node: the limits its owner set for this server must take a shard
    # (4 CPUs, 8 GiB, 45m; CI is a gate job). 0 or absent = no limit.
    if lim is None:
        return True
    if not isinstance(lim, dict):
        return False
    low = lambda k, need: isinstance(lim.get(k), int) and 0 < lim[k] < need
    return not (low("max_cpus", 4) or low("max_mem_gb", 8) or low("max_job_secs", 45 * 60) or (tier == "ci" and lim.get("gate") is False))
def room(n):
    # A shard (4 CPUs, 8 GiB) can start now: a slot open, that much free,
    # and the grant lets this workspace run one more there.
    fr = n["offer"].get("free")
    g, mine = n["grant"], n.get("mine")
    running = mine.get("running") if isinstance(mine, dict) else None
    par = g.get("maxParallel")
    # A shared node: this server share must have a running slot free and
    # nothing of ours waiting in the node queue (k2-core share.rs
    # starts_now, without a quote; the list carries none).
    share = n.get("share")
    if isinstance(share, dict):
        lim = share.get("limits") or {}
        sr, sq, mr = share.get("running"), share.get("queued"), lim.get("max_running")
        if not (isinstance(sr, int) and isinstance(sq, int) and isinstance(mr, int) and sr < mr and sq == 0):
            return False
    return (not (n.get("room") or {}).get("full")
            and isinstance(fr, dict) and (fr.get("cpu_millis") or 0) >= 4000 and (fr.get("mem_bytes") or 0) >= 8 << 30
            and (not isinstance(par, int) or par <= 0 or (isinstance(running, int) and running < par)))
ok = [n for n in nodes if isinstance(n, dict) and usable(n)]
outside = [n for n in ok if n.get("name") not in base + soft]
free = [n.get("name") for n in outside if room(n)]
busy = [n.get("name") for n in outside if not room(n)]
pick = base + soft
if not free and busy and sys.argv[8] != "1":
    print("BUSY " + ", ".join(busy))
    sys.exit(3)
if not free:
    where = (" for workspace %s" % ws) if ws else ""
    why = "no granted Linux x86 node is online outside K2_RELEASE_VITEST_AVOID and the release nodes (granted%s: %s; avoided: %s%s)" % (
        where, ", ".join(n.get("name") for n in ok) or "none", ", ".join(soft), ("; busy now: " + ", ".join(busy)) if busy else "")
    if not fallback:
        print("  ✗ vitest: %s. Grant a spare Linux x86 node to the release workspace%s (with --ci for --tier ci), "
              "or set K2_RELEASE_VITEST_ALLOW_FALLBACK=1 to let the shards go where K2 places them." % (why, where), file=sys.stderr)
        sys.exit(1)
    print("  WARNING: %s; K2_RELEASE_VITEST_ALLOW_FALLBACK=1: the vitest shards go where K2 places them "
          "(K2_COMPUTE_AVOID still holds), maybe on the release build nodes." % why, file=sys.stderr)
    pick = base
seen = set()
for w in pick:
    if w not in seen:
        seen.add(w)
        print("--avoid"); print(w)
' "${K2_COMPUTE_AVOID-k2-arch}" "${K2_RELEASE_VITEST_AVOID:-}" "$tier" "${K2_RELEASE_GATES_WORKSPACE:-}" "${K2_RELEASE_VITEST_ALLOW_FALLBACK:-0}" "$cant" "${K2RG_STATE:+$K2RG_STATE/placement.err}" "$final"
}

# 0 = the node list reads, a Linux x86 node other than the avoided ones is
# online, and every node a gate is pinned to is online.
k2rg_reachable() {
    local json pinned
    K2RG_WHY=""
    local errf
    errf="$(mktemp "${TMPDIR:-/tmp}/k2rg-nodes-err.XXXXXX")"
    # stdout only: a hint or bulletin line on stderr must not join the JSON.
    if ! json="$(_k2rg_k2 compute nodes --json 2>"$errf" </dev/null)"; then
        K2RG_WHY="k2 compute nodes failed: $(head -c 200 "$errf")"
        rm -f "$errf"
        return 1
    fi
    rm -f "$errf"
    pinned="${K2_RELEASE_VITEST_NODE:-}"
    if [ "$(_k2rg_mac_where)" = compute ]; then
        pinned="$pinned,${K2_RELEASE_MAC_CHECK_NODE:-$K2RG_MAC_CHECK_NODE_DEFAULT}"
    fi
    K2RG_WHY="$(printf '%s' "$json" | python3 -c '
import json, sys
pinned = [p for p in sys.argv[1].split(",") if p]
avoid = [a for a in sys.argv[2].split(",") if a]
raw = sys.stdin.read()
try:
    nodes = json.loads(raw)["nodes"]
except Exception as e:
    # Say what could not be read: the error, where, and the text around it.
    at = getattr(e, "pos", None)
    near = raw[max(0, at - 60):at + 60] if isinstance(at, int) else raw[:120]
    what = "%s: %s" % (type(e).__name__, e) if not isinstance(e, KeyError) else "no \"nodes\" key"
    print("the node list from k2 compute nodes --json does not read as JSON (%s; %d bytes on stdout; near: %r)"
          % (what, len(raw), near)); sys.exit(0)
up = {n["name"]: n for n in nodes if n.get("online") and n.get("state", "active") == "active"}
if not any(n.get("os") == "linux" and n.get("arch") == "x86_64" and name not in avoid for name, n in up.items()):
    print("no Linux x86 node online"); sys.exit(0)
for p in pinned:
    if p not in up:
        print("%s is offline or not granted" % p); sys.exit(0)
' "$pinned" "${K2_COMPUTE_AVOID-k2-arch}")"
    [ -z "$K2RG_WHY" ]
}

# k2rg_begin <sha> <release|gates-only>
k2rg_begin() {
    K2RG_SHA="${1:?k2rg_begin <sha> <kind>}"
    K2RG_KIND="${2:?k2rg_begin <sha> <kind>}"
    # A bad shard count stops here, before anything is sent.
    _k2rg_vitest_shards >/dev/null || return 2
    K2RG_STATE="$(mktemp -d -t k2-release-gates.XXXXXX)"
    : > "$K2RG_STATE/jobs.tsv"
    K2RG_INFRA=""
    K2RG_LINUX_OK=0
    K2RG_LINUX_JOB=""
    K2RG_T0="$(date +%s)"
}

# _k2rg_submit <gate> <what> <run args…> -- <shell command>
_k2rg_submit() {
    local gate="$1" what="$2"
    shift 2
    local -a pre=() t
    while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do pre+=("$1"); shift; done
    shift
    local cmd="$1"
    local -a args=(compute run)
    # A pinned node goes first, as `k2 compute run <node>` wants it.
    if [ "${pre[0]:-}" != "" ] && [ "${pre[0]#--}" = "${pre[0]}" ]; then
        args+=("${pre[0]}")
        pre=("${pre[@]:1}")
    fi
    args+=(--sha "$K2RG_SHA" --detach --json)
    while IFS= read -r t; do [ -n "$t" ] && args+=("$t"); done \
        < <(K2_BIN="${K2_BIN:-k2}" k2_compute_tier_args "${K2_RELEASE_GATES_TIER:-ci}")
    if [ "$K2RG_KIND" = release ] && [ -n "$(git status --porcelain --untracked-files=normal 2>/dev/null)" ]; then
        args+=(--dirty)
    fi
    [ -n "${K2_RELEASE_GATES_WORKSPACE:-}" ] && args+=(--workspace "$K2_RELEASE_GATES_WORKSPACE")
    # The brand this run builds reaches the job too (0.47.0 dry run: a
    # brand-k5 release's compute gates had checked brand k2, where the
    # k2_bridge_receive code compiles to nothing). It goes in the job's own
    # command: K2 Compute refuses --env K2_* (env_k2_reserved).
    local brand
    brand="$(_k2rg_brand_dir)" || return 1
    if [ -n "$brand" ]; then
        cmd="export K2_BRAND_DIR=\"\$PWD\"/$(printf '%q' "$brand"); $cmd"
    fi
    args+=(--queue-timeout 1h --retries 1 ${pre[@]+"${pre[@]}"})
    local out job
    if ! out="$(_k2rg_k2 "${args[@]}" -- bash -c "$cmd" </dev/null 2>"$K2RG_STATE/$gate.submit.err")"; then
        echo "  ✗ $gate: not sent: $(head -c 400 "$K2RG_STATE/$gate.submit.err")" >&2
        return 1
    fi
    job="$(printf '%s' "$out" | python3 -c 'import json,sys; print(json.load(sys.stdin)["job"])' 2>/dev/null)" \
        || { echo "  ✗ $gate: no job id in: $(printf '%s' "$out" | head -c 300)" >&2; return 1; }
    printf '%s\t%s\t%s\n' "$gate" "$job" "$what" >> "$K2RG_STATE/jobs.tsv"
    printf '  → %-15s job %s  %s\n' "$gate" "${job:0:8}" "$what"
}

# K2_BRAND_DIR as the job's checkout sees it: empty when unset (the
# default brand), else a path relative to the repo top. An absolute path
# outside this checkout can't reach a node, so it refuses.
_k2rg_brand_dir() {
    local d="${K2_BRAND_DIR:-}"
    [ -z "$d" ] && return 0
    case "$d" in
        /*)
            local t1 t2 p=""
            t1="$(git rev-parse --show-toplevel)" || return 1
            t2="$(cd "$t1" && pwd -P)" || return 1
            # /var and /private/var (macOS) name one folder: try both spellings,
            # and the brand dir's real path when it exists.
            [ -d "$d" ] && p="$(cd "$d" && pwd -P)"
            case "$d" in
                "$t1"/*) d="${d#"$t1"/}" ;;
                "$t2"/*) d="${d#"$t2"/}" ;;
                *)
                    case "/private$d" in
                        "$t2"/*) d="${d#"${t2#/private}"/}" ;;
                        *)
                            case "$p" in
                                "$t2"/*) d="${p#"$t2"/}" ;;
                                *) echo "  ✗ K2_BRAND_DIR=$d is outside this checkout ($t1): a compute gate can't build it" >&2; return 1 ;;
                            esac
                            ;;
                    esac
                    ;;
            esac
            ;;
    esac
    printf '%s' "${d%/}"
}

# The cargo gates' target/ in a node cache, when on; one cache per brand,
# so brand runs don't rebuild each other's target/.
_k2rg_cache_args() { # <name>
    local b
    b="$(_k2rg_brand_dir 2>/dev/null)" || b=""
    b="${b##*/}"
    case "$b" in ""|k2) ;; *) set -- "$1-$b" ;; esac
    [ "${K2_RELEASE_GATES_CACHE:-1}" = 1 ] && printf '%s\n%s\n' --cache "$1"
    return 0
}

k2rg_submit_all() {
    local rust repo g rc=0 t vplace_read=0
    local -a placement=() cache=() vplace=()
    repo="$(git rev-parse --show-toplevel)"
    rust="$(K2_RUST_PIN_REPO="$repo" k2_rust_need "$K2RG_SHA")" \
        || { echo "  ✗ can't read the Rust pin at ${K2RG_SHA:0:12}" >&2; return 1; }
    while IFS= read -r t; do [ -n "$t" ] && placement+=("$t"); done < <(K2_BIN="${K2_BIN:-k2}" k2_compute_avoid_args)
    local target='if [ -n "${K2_JOB_CACHE:-}" ]; then export CARGO_TARGET_DIR="$K2_JOB_CACHE/target"; fi'
    local gates
    gates="$(_k2rg_compute_gates)" || return 1
    echo "  Gates at ${K2RG_SHA:0:12} ($rust), one K2 Compute job each:"
    for g in $gates; do
        case "$g" in
            cargo-linux)
                # --mem 32G (was 24G): rc.5's code needs 23.3 GB at peak for
                # cargo check --workspace --all-targets (rc.4's: 21.7 GB), and
                # mem_cap stops a job at its limit.
                cache=()
                while IFS= read -r t; do [ -n "$t" ] && cache+=("$t"); done < <(_k2rg_cache_args k2-release-gate-linux)
                _k2rg_submit cargo-linux "Linux x86, cargo check -D warnings" \
                    --any --os linux --arch x86_64 ${placement[@]+"${placement[@]}"} ${cache[@]+"${cache[@]}"} \
                    --needs "$(k2_linux_gate_needs "$rust")" --mem 32G --timeout 90m \
                    -- "set -euo pipefail; $target; export CARGO_INCREMENTAL=0; $K2_LINUX_GATE_CMD" || rc=1
                ;;
            cargo-macos)
                cache=()
                while IFS= read -r t; do [ -n "$t" ] && cache+=("$t"); done < <(_k2rg_cache_args k2-release-gate-macos)
                # The k2 crate's build script wants the frpc sidecar staged;
                # a check needs only a file there, so a stand-in is staged.
                _k2rg_submit cargo-macos "macOS, cargo check -D warnings" \
                    "${K2_RELEASE_MAC_CHECK_NODE:-$K2RG_MAC_CHECK_NODE_DEFAULT}" ${cache[@]+"${cache[@]}"} \
                    --needs "$rust,cmake@3" --cpus 2 --mem 12G --env CARGO_BUILD_JOBS="${K2_RELEASE_MAC_CHECK_JOBS:-1}" --timeout 90m \
                    -- "set -euo pipefail; $target; FRPC_SRC=/usr/bin/true ./scripts/fetch-frpc.sh; source scripts/lib/build-binaries.sh; k2_mac_build_env; if [ -n \"\${K2_JOB_CACHE:-}\" ]; then (cd \"\$K2_JOB_CACHE\" && k2_clear_failed_cmake_dirs); else k2_clear_failed_cmake_dirs; fi; CARGO_INCREMENTAL=0 RUSTFLAGS='-D warnings' cargo check --workspace --all-targets" || rc=1
                ;;
            vitest|vitest-*)
                local shard="" what="full vitest"
                if [ "$g" != vitest ]; then
                    shard="${g#vitest-}"; shard="--shard=${shard%of*}/${shard#*of}"
                    what="vitest ${shard#--shard=}"
                fi
                if [ -n "${K2_RELEASE_VITEST_NODE:-}" ]; then
                    _k2rg_submit "$g" "$what" \
                        "$K2_RELEASE_VITEST_NODE" --cpus 7 --mem 8G --needs node@22,bun --timeout 45m \
                        -- "set -euo pipefail; bun install --frozen-lockfile >/dev/null; bash scripts/ci/vitest.sh --minWorkers=1 --maxWorkers=6${shard:+ $shard}" || rc=1
                else
                    if [ "$vplace_read" = 0 ]; then
                        # Read from a file, not a pipe: a placement that
                        # fails stops the gates here (nothing else sent yet),
                        # with its own code (2): a release stops on it.
                        _k2rg_vitest_placement > "$K2RG_STATE/vitest-placement" || return 2
                        while IFS= read -r t; do [ -n "$t" ] && vplace+=("$t"); done < "$K2RG_STATE/vitest-placement"
                        vplace_read=1
                    fi
                    _k2rg_submit "$g" "$what (Linux x86)" \
                        --any --os linux --arch x86_64 ${vplace[@]+"${vplace[@]}"} --cpus 4 --mem 8G --needs node@22,bun --timeout 45m \
                        -- "set -euo pipefail; bun install --frozen-lockfile >/dev/null; bash scripts/ci/vitest.sh --minWorkers=1 --maxWorkers=3${shard:+ $shard}" || rc=1
                fi
                ;;
            typecheck-web)
                _k2rg_submit typecheck-web "bun run typecheck:web (tsc-rs)" \
                    --any --os linux --arch x86_64 ${placement[@]+"${placement[@]}"} --cpus 4 --mem 6G --needs node@22,bun --timeout 30m \
                    -- "set -euo pipefail; bun install --frozen-lockfile >/dev/null; bun run typecheck:web; echo 'typecheck:web: no errors'" || rc=1
                ;;
            vite-build-web)
                _k2rg_submit vite-build-web "bun run vite:build:web" \
                    --any --os linux --arch x86_64 ${placement[@]+"${placement[@]}"} --cpus 4 --mem 6G --needs node@22,bun --timeout 30m \
                    -- "set -euo pipefail; bun install --frozen-lockfile >/dev/null; bun run vite:build:web" || rc=1
                ;;
            ratchet)
                _k2rg_submit ratchet "Mac test lists, zone gate, size ratchet (no build)" \
                    --any --os linux --arch x86_64 ${placement[@]+"${placement[@]}"} --cpus 1 --mem 1G --timeout 10m \
                    -- "set -euo pipefail; $K2RG_NO_BUILD_CHECKS" || rc=1
                ;;
        esac
    done
    return "$rc"
}

# The line a gate's log must end with to count as passed (an ERE).
_k2rg_result_re() {
    case "$1" in
        vitest|vitest-*) printf '%s\n' '^ *Tests +[0-9]' ;;
        cargo-*) printf '%s\n' '^ *Finished .* in [0-9]' ;;
        typecheck-web) printf '%s\n' '^typecheck:web: no errors$' ;;
        vite-build-web) printf '%s\n' 'built in [0-9]' ;;
        ratchet) printf '%s\n' '^ratchet: ok\.$' ;;
    esac
}

_k2rg_open_jobs() { # the jobs not ended yet
    local gate job what
    while IFS=$'\t' read -r gate job what; do
        [ -n "$job" ] && [ ! -f "$K2RG_STATE/$gate.ended" ] && printf '%s\n' "$job"
    done < "$K2RG_STATE/jobs.tsv"
    return 0
}

# _k2rg_collect <gate> <job>: 0 ended (verdict written), 1 not ended yet.
# Verdict in $K2RG_STATE/<gate>.ended: pass | fail | infra.
_k2rg_collect() {
    local gate="$1" job="$2" d="$K2RG_STATE/$1" info verdict when result
    mkdir -p "$d"
    _k2rg_k2 compute get "$job" --json > "$d/get.json" 2>"$d/get.err" </dev/null || return 1
    info="$(python3 - "$d/get.json" <<'PY'
import json, sys
g = json.load(open(sys.argv[1]))
state, ex = g.get("state"), g.get("exit")
if g.get("endedAt") is None or state in ("queued", "assigned", "starting", "running"):
    print("open"); sys.exit(0)
fmt = lambda s: "?" if s is None else "%dm%02ds" % (int(s) // 60, int(s) % 60)
where = "on %s · ran %s (queued %s)" % (g.get("node") or "?", fmt(g.get("durationSecs")), fmt(g.get("queueSecs")))
if state == "done" and isinstance(ex, int):
    print("%s\t%d\t%s\t%s" % ("ok" if ex == 0 else "fail", ex, where, g.get("durationSecs") or 0))
else:
    why = g.get("reason") or state
    detail = (g.get("detail") or "").replace("\t", " ").replace("\n", " ")[:200]
    print("infra\t-\t%s · %s%s\t%s" % (where, why, (": " + detail) if detail else "", g.get("durationSecs") or 0))
PY
)" || return 1
    [ "$info" = open ] && return 1
    local kind ex secs
    IFS=$'\t' read -r kind ex when secs <<< "$info"
    echo "$secs" > "$d/secs"
    _k2rg_k2 compute logs "$job" --tail 120 > "$d/tail.log" 2>&1 </dev/null || true
    result="$(grep -E "$(_k2rg_result_re "$gate")" "$d/tail.log" | tail -n 1 | sed -E 's/^ +//' || true)"
    case "$kind" in
        ok)
            if [ -n "$result" ]; then
                verdict=pass
                printf '  ✓ %-15s job %s %s · %s\n' "$gate" "${job:0:8}" "$when" "$result"
            else
                verdict=fail
                printf '  ✗ %-15s job %s %s · exit 0 but no test result line in its log: not trusted\n' "$gate" "${job:0:8}" "$when"
                sed 's/^/      /' "$d/tail.log" | tail -n 20
            fi
            ;;
        fail)
            verdict=fail
            printf '  ✗ %-15s job %s %s · exit %s%s\n' "$gate" "${job:0:8}" "$when" "$ex" "${result:+ · $result}"
            _k2rg_k2 compute logs "$job" --failures > "$d/failures.log" 2>&1 </dev/null || true
            if [ -s "$d/failures.log" ]; then
                echo "    --- k2 compute logs ${job:0:8} --failures (last ${K2_RELEASE_GATES_FAIL_LINES:-60} lines) ---"
                tail -n "${K2_RELEASE_GATES_FAIL_LINES:-60}" "$d/failures.log" | sed 's/^/    /'
            else
                # No failing tests to list (a compile or type error): the log's end.
                echo "    --- k2 compute logs ${job:0:8} (its end; --failures lists none) ---"
                grep -v '^\[k2-node\]' "$d/tail.log" | tail -n "${K2_RELEASE_GATES_FAIL_LINES:-60}" | sed 's/^/    /' || true
            fi
            ;;
        infra)
            verdict=infra
            printf '  ! %-15s job %s %s · node problem, not a gate result\n' "$gate" "${job:0:8}" "$when"
            ;;
    esac
    echo "$verdict" > "$K2RG_STATE/$gate.ended"
    if [ "$gate" = cargo-linux ] && [ "$verdict" = pass ]; then
        K2RG_LINUX_OK=1
        K2RG_LINUX_JOB="${job:0:8}"
    fi
    [ "$verdict" = infra ] && K2RG_INFRA="${K2RG_INFRA:+$K2RG_INFRA }$gate"
    return 0
}

k2rg_wait_all() {
    local deadline open gate job what failed=0 left mw
    deadline=$(( $(date +%s) + ${K2_RELEASE_GATES_MAX_WAIT_MIN:-60} * 60 ))
    while :; do
        open="$(_k2rg_open_jobs | tr '\n' ' ')"
        [ -n "${open// /}" ] || break
        left=$(( deadline - $(date +%s) ))
        if [ "$left" -le 0 ]; then
            echo "  ✗ gates still running after ${K2_RELEASE_GATES_MAX_WAIT_MIN:-60} min: $(cut -f1 "$K2RG_STATE/jobs.tsv" | while read -r g; do [ -f "$K2RG_STATE/$g.ended" ] || printf '%s ' "$g"; done)" >&2
            k2rg_cancel_open
            return 2
        fi
        mw=$(( left < 540 ? left : 540 ))
        # shellcheck disable=SC2086
        _k2rg_k2 compute wait $open --any --max-wait "${mw}s" --quiet >/dev/null 2>&1 </dev/null || true
        while IFS=$'\t' read -r gate job what; do
            [ -n "$job" ] && [ ! -f "$K2RG_STATE/$gate.ended" ] || continue
            _k2rg_collect "$gate" "$job" || continue
            [ "$(cat "$K2RG_STATE/$gate.ended")" = fail ] && failed=1
        done < "$K2RG_STATE/jobs.tsv"
        if [ "$failed" = 1 ]; then
            k2rg_cancel_open
            return 1
        fi
    done
    return 0
}

k2rg_cancel_open() {
    [ -n "${K2RG_STATE:-}" ] && [ -s "$K2RG_STATE/jobs.tsv" ] || return 0
    local gate job what n=0
    while IFS=$'\t' read -r gate job what; do
        [ -n "$job" ] && [ ! -f "$K2RG_STATE/$gate.ended" ] || continue
        _k2rg_k2 compute cancel "$job" --force >/dev/null 2>&1 </dev/null || true
        echo cancelled > "$K2RG_STATE/$gate.ended"
        n=$((n + 1))
    done < "$K2RG_STATE/jobs.tsv"
    [ "$n" -gt 0 ] && echo "  cancelled $n gate job(s) still open." >&2
    return 0
}

# The wall-clock and the jobs' summed run time, for the record.
k2rg_summary() {
    local n=0 sum=0 s gate job what wall
    while IFS=$'\t' read -r gate job what; do
        [ -n "$gate" ] || continue
        [ "$(cat "$K2RG_STATE/$gate.ended" 2>/dev/null)" = pass ] && n=$((n + 1))
        s="$(cat "$K2RG_STATE/$gate/secs" 2>/dev/null || echo 0)"
        sum=$((sum + ${s%.*}))
    done < "$K2RG_STATE/jobs.tsv"
    wall=$(( $(date +%s) - K2RG_T0 ))
    printf '  Gates: %d passed in %dm%02ds wall-clock (the jobs ran %dm%02ds added up).\n' \
        "$n" $((wall / 60)) $((wall % 60)) $((sum / 60)) $((sum % 60))
}

# One gate here, the old way (release.sh's Step 0.5 / 0.6 commands). Run
# from the repo root, with scripts/lib/build-binaries.sh sourced.
k2rg_local() {
    case "$1" in
        cargo-macos)
            k2_mac_build_env
            k2_clear_failed_cmake_dirs
            # A target dir of its own (<dir>/target): its half-configured
            # cmake dirs too.
            case "${CARGO_TARGET_DIR:-}" in
                /*/target) (cd "${CARGO_TARGET_DIR%/target}" && k2_clear_failed_cmake_dirs) ;;
            esac
            CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets
            ;;
        typecheck-web) bun run typecheck:web ;;
        vitest) bash "$K2RG_LIB_DIR/../ci/vitest.sh" ;;
        # One shard of a sharded vitest gate (Step 3.9's rerun of a shard
        # a node couldn't run): vitest-2of4 runs --shard=2/4.
        vitest-[0-9]*of[0-9]*)
            local s="${1#vitest-}"
            bash "$K2RG_LIB_DIR/../ci/vitest.sh" "--shard=${s%of*}/${s#*of}"
            ;;
        vite-build-web) bun run vite:build:web ;;
        cargo-linux) "$(git rev-parse --show-toplevel)/scripts/linux-build-gate.sh" ;;
        ratchet) eval "$K2RG_NO_BUILD_CHECKS" ;;
        # Agent Isolation's real-kernel tests: built on compute, run on the
        # isolation test box (K2_ISO_HOST). Not in the default list yet:
        # `k2rg_local isolation-kernel` runs it by name.
        isolation-kernel) "$(git rev-parse --show-toplevel)/scripts/agent-isolation-kernel-gate.sh" "${K2RG_SHA:-HEAD}" ;;
        *) echo "FATAL: no gate $1" >&2; return 2 ;;
    esac
}

# k2rg_local_clean <gate>: Step 3.9's rerun here of a gate a node couldn't
# run (K2RG_INFRA), in a clean detached worktree at the gates' commit
# ($K2RG_SHA), never in the release checkout. By Step 3.9 that checkout has
# Step 1's version bump and Step 2's brand-generated files (a brand k5
# build rewrites brand.generated.ts and hosts.generated.ts: ~400 brand-text
# vitest failures), and Step 3.6's background build holds its target/.
# The worktree is what the compute job would have checked out: the same
# commit, K2_BRAND_DIR as the job sets it, bun install --frozen-lockfile
# for the bun gates, a stand-in frpc for the macOS check, and its own
# target/ (CARGO_TARGET_DIR) so no cargo lock or cmake folder is shared.
# One worktree serves every rerun of the run; k2rg_local_clean_done (Step
# 3.9's end, and the EXIT trap) removes it.
K2RG_CLEAN_WT=""
K2RG_CLEAN_WT_TOP=""
k2rg_local_clean() {
    local g="$1" top brand rc=0
    [ -n "${K2RG_SHA:-}" ] || { echo "FATAL: k2rg_local_clean $g: no gate commit (k2rg_begin didn't run)" >&2; return 1; }
    top="$(git rev-parse --show-toplevel)" || return 1
    brand="$(_k2rg_brand_dir)" || return 1
    if [ -z "$K2RG_CLEAN_WT" ]; then
        local base="${K2RG_STATE:-}"
        [ -n "$base" ] && [ -d "$base" ] || base="$(mktemp -d -t k2-release-gates.XXXXXX)" || return 1
        if ! git -C "$top" worktree add --detach -q "$base/clean-checkout" "$K2RG_SHA" >/dev/null; then
            echo "FATAL: could not check out ${K2RG_SHA:0:12} clean for the $g rerun (git worktree add, above)" >&2
            return 1
        fi
        K2RG_CLEAN_WT="$base/clean-checkout" K2RG_CLEAN_WT_TOP="$top"
        echo "  (reruns here use a clean checkout of ${K2RG_SHA:0:12} at $K2RG_CLEAN_WT, not this run's bumped and branded tree)"
    fi
    (
        cd "$K2RG_CLEAN_WT" || exit 1
        wt="$(pwd -P)" || exit 1
        if [ -n "$brand" ]; then export K2_BRAND_DIR="$wt/$brand"; else unset K2_BRAND_DIR; fi
        export CARGO_TARGET_DIR="$wt/target"
        case "$g" in
            vitest|vitest-*|typecheck-web|vite-build-web) bun install --frozen-lockfile >/dev/null || exit 1 ;;
            cargo-macos) FRPC_SRC=/usr/bin/true ./scripts/fetch-frpc.sh >/dev/null || exit 1 ;;
        esac
        k2rg_local "$g"
    ) || rc=$?
    return "$rc"
}
k2rg_local_clean_done() {
    [ -n "$K2RG_CLEAN_WT" ] || return 0
    git -C "$K2RG_CLEAN_WT_TOP" worktree remove --force "$K2RG_CLEAN_WT" >/dev/null 2>&1 \
        || { rm -rf "$K2RG_CLEAN_WT"; git -C "$K2RG_CLEAN_WT_TOP" worktree prune >/dev/null 2>&1 || true; }
    K2RG_CLEAN_WT="" K2RG_CLEAN_WT_TOP=""
}

# ── The macOS check beside the release (0.47.6) ──
# In a release the macOS check (cargo-macos) runs on this Mac. It used to
# run in the foreground at Step 0.5, after the approval and before the
# version bump (~4 min that nothing else overlapped). Now Step 0.5's submit
# block starts it in the background right after the gate jobs are sent, so
# it runs while a person approves the signing and while Steps 1-3 build:
#  - in a checkout of its own: the gates' commit (K2RG_SHA) plus this
#    checkout's uncommitted and untracked files, exactly the tree the
#    foreground check saw, so Step 1's bump and Step 2's brand files never
#    change what it checks, and no cargo lock is shared with Step 2;
#  - kept between releases under K2_RELEASE_MAC_CHECK_DIR (default
#    <checkout>/target/release-mac-check: checkout/ and rust-<channel>/
#    target/, one per Rust pin; a pin's dir that isn't the current one is
#    removed), so its dependencies stay built and unchanged files keep their
#    times. A dry run (release-dry.sh) points it at the source checkout's,
#    so a rehearsal warms the real run's.
# Memory (16 GB build Macs; reviews of 0.47.5-rc.5): Step 2 runs three
# release builds at once, and this check alone peaked near 8 GB even one
# crate at a time. So where it is joined (k2rg_mac_check_join_at,
# K2_RELEASE_MAC_CHECK_JOIN=0.5|3.9, default auto):
#  - 0.5 (a Mac under 24 GiB, or a cold target dir: a new pin or the first
#    run): it overlaps only the approval, and Step 0.5 waits for it before
#    the bump, the compute submits and the build; cargo's own job count;
#  - 3.9 (24 GiB and more, warm): it runs beside Step 2 one crate at a time
#    (CARGO_BUILD_JOBS=1), and Step 3.9 joins it before anything goes to
#    Apple; a failure seen earlier (Step 2's stop check, the polls after
#    Steps 0.5, 2 and 3) stops the run there.
# K2_RELEASE_MAC_CHECK_BG_JOBS sets its CARGO_BUILD_JOBS either way.
# K2_RELEASE_MAC_CHECK_BG=0: the foreground check at Step 0.5, as before.
K2RG_MAC_BG_PID=""
K2RG_MAC_BG_DIR=""
K2RG_MAC_BG_RC=""
K2RG_MAC_BG_T0=""
K2RG_MAC_BG_T1=""
K2RG_MAC_BG_JOIN=""

k2rg_mac_check_bg_on() { [ "${K2_RELEASE_MAC_CHECK_BG:-1}" != 0 ]; }

# TERM to the whole tree, up to <grace> seconds (3), then KILL to what is
# left of it (read again): never an unbounded wait in an EXIT trap.
_k2rg_tree_pids() {
    local kid
    printf '%s\n' "$1"
    for kid in $(pgrep -P "$1" 2>/dev/null); do _k2rg_tree_pids "$kid"; done
}
_k2rg_kill_tree() {
    local pid="$1" grace="${2:-3}" pids p i=0 alive
    pids="$(_k2rg_tree_pids "$pid")"
    for p in $pids; do kill "$p" 2>/dev/null || true; done
    while [ "$i" -lt $((grace * 10)) ]; do
        alive=""
        for p in $pids; do kill -0 "$p" 2>/dev/null && alive="$alive $p"; done
        [ -n "$alive" ] || return 0
        sleep 0.1
        i=$((i + 1))
    done
    pids="$pids $(_k2rg_tree_pids "$pid")"
    for p in $pids; do kill -9 "$p" 2>/dev/null || true; done
    return 0
}

# This Mac's memory in bytes (a function: tests stand in for it).
_k2rg_mem_bytes() { sysctl -n hw.memsize 2>/dev/null || echo 0; }

# The Rust pin's key for its target dir: rust-<channel> from <dir>'s
# rust-toolchain.toml (the tree the check checks).
_k2rg_mac_check_key() {
    local c
    c="$(sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$1/rust-toolchain.toml" 2>/dev/null | head -n 1)"
    printf 'rust-%s' "$(printf '%s' "${c:-unknown}" | tr -c 'A-Za-z0-9._-' '_')"
}

# k2rg_mac_check_dir <top>: the check's folder (K2_RELEASE_MAC_CHECK_DIR).
k2rg_mac_check_dir() { _k2rg_phys "${K2_RELEASE_MAC_CHECK_DIR:-$1/target/release-mac-check}"; }

# 0 when the current pin's target dir has never finished a check (cold).
k2rg_mac_check_cold() {
    local b
    b="$(k2rg_mac_check_dir "$1")" || return 0
    [ ! -f "$b/$(_k2rg_mac_check_key "$1")/.warm" ]
}

# k2rg_mac_check_join_at <top>: 0.5 or 3.9 (see the header).
k2rg_mac_check_join_at() {
    local mem
    case "${K2_RELEASE_MAC_CHECK_JOIN:-auto}" in
        0.5|3.9) printf '%s\n' "$K2_RELEASE_MAC_CHECK_JOIN"; return 0 ;;
        auto) ;;
        *) echo "FATAL: K2_RELEASE_MAC_CHECK_JOIN must be 0.5, 3.9 or auto (got $K2_RELEASE_MAC_CHECK_JOIN)" >&2; return 2 ;;
    esac
    if k2rg_mac_check_cold "$1"; then echo 0.5; return 0; fi
    mem="$(_k2rg_mem_bytes)"
    case "$mem" in ''|*[!0-9]*) mem=0 ;; esac
    if [ "$mem" -lt $((24 * 1024 * 1024 * 1024)) ]; then echo 0.5; else echo 3.9; fi
}

_k2rg_common_dir() { (cd "$1" 2>/dev/null && cd "$(git rev-parse --git-common-dir 2>/dev/null)" 2>/dev/null && pwd -P); }

# The physical path of <path>, which need not exist yet (its deepest
# existing folder resolved: /var and /private/var on macOS are one folder).
_k2rg_phys() {
    local p="$1" rest=""
    case "$p" in /*) ;; *) p="$PWD/$p" ;; esac
    while [ ! -d "$p" ]; do rest="/$(basename "$p")$rest"; p="$(dirname "$p")"; done
    printf '%s%s' "$(cd "$p" && pwd -P)" "$rest"
}

# _k2rg_mac_check_tree <top> <checkout> <state-dir>: <checkout> holds
# K2RG_SHA plus <top>'s uncommitted and untracked files. Reuses the
# checkout an earlier release left (only files that differ are written);
# one whose worktree entry is gone is made again; anything else there is
# refused (it is not ours to remove).
_k2rg_mac_check_tree() {
    local top="$1" wt="$2" d="$3" common gitfile
    common="$(_k2rg_common_dir "$top")" || return 1
    case "$wt/" in
        "$top/"*)
            git -C "$top" check-ignore -q "$wt" \
                || { echo "  ✗ $wt is inside $top where git doesn't ignore it: set K2_RELEASE_MAC_CHECK_DIR elsewhere" >&2; return 1; } ;;
    esac
    if [ -e "$wt" ]; then
        if [ -f "$wt/.git" ] && [ "$(_k2rg_common_dir "$wt")" = "$common" ] \
            && [ "$(cd "$wt" && git rev-parse --show-toplevel 2>/dev/null)" = "$(cd "$wt" && pwd -P)" ]; then
            git -C "$wt" checkout -q --force --detach "$K2RG_SHA" || return 1
            git -C "$wt" clean -q -fdx || return 1
        else
            gitfile="$(sed -n 's/^gitdir: //p' "$wt/.git" 2>/dev/null | head -1)"
            case "$gitfile" in
                "$common"/worktrees/*) ;;
                *) echo "  ✗ $wt exists and is not this repository's macOS check checkout: move it away" >&2; return 1 ;;
            esac
            rm -rf "$wt" || return 1
        fi
    fi
    if [ ! -e "$wt" ]; then
        git -C "$top" worktree prune || return 1
        mkdir -p "$(dirname "$wt")" || return 1
        git -C "$top" worktree add --detach -q "$wt" "$K2RG_SHA" >/dev/null || return 1
    fi
    git -C "$top" diff --binary "$K2RG_SHA" > "$d/uncommitted.patch" || return 1
    if [ -s "$d/uncommitted.patch" ]; then
        git -C "$wt" apply --binary --whitespace=nowarn "$d/uncommitted.patch" \
            || { echo "  ✗ the uncommitted changes did not apply in $wt ($d/uncommitted.patch)" >&2; return 1; }
    fi
    (cd "$top" && git ls-files -z --others --exclude-standard) > "$d/untracked.z" || return 1
    if [ -s "$d/untracked.z" ]; then
        (cd "$top" && COPYFILE_DISABLE=1 tar --null -T "$d/untracked.z" -cf -) | (cd "$wt" && tar -xpf -) \
            || { echo "  ✗ copying the untracked files into $wt failed" >&2; return 1; }
    fi
}

# k2rg_mac_check_bg_start <top>: after k2rg_begin. Returns non-zero (after a
# line saying why) when its checkout can't be set up; nothing runs then.
k2rg_mac_check_bg_start() {
    local top="$1" base wt tgt brand d
    [ -n "${K2RG_STATE:-}" ] && [ -n "${K2RG_SHA:-}" ] || { echo "  ✗ the macOS check: no gate commit (k2rg_begin didn't run)" >&2; return 1; }
    local key join jobs old
    top="$(cd "$top" && pwd -P)" || return 1
    base="$(k2rg_mac_check_dir "$top")" || return 1
    key="$(_k2rg_mac_check_key "$top")"
    wt="$base/checkout" tgt="$base/$key/target"
    join="$(k2rg_mac_check_join_at "$top")" || return 1
    jobs="${K2_RELEASE_MAC_CHECK_BG_JOBS:-}"
    [ -n "$jobs" ] || [ "$join" != 3.9 ] || jobs=1
    case "$jobs" in ""|[1-9]|[1-9][0-9]) ;; *) echo "  ✗ K2_RELEASE_MAC_CHECK_BG_JOBS must be a number (got $jobs)" >&2; return 1 ;; esac
    brand="$(_k2rg_brand_dir)" || return 1
    d="$K2RG_STATE/mac-check"
    rm -rf "$d"
    mkdir -p "$d" || return 1
    _k2rg_mac_check_tree "$top" "$wt" "$d" || return 1
    # Another Rust pin's target dir is never used again: removed (disk).
    for old in "$base"/rust-*; do
        if [ -d "$old" ] && [ "$old" != "$base/$key" ]; then rm -rf "$old"; fi
    done
    mkdir -p "$base/$key" || return 1
    date +%s > "$d/t0"
    (
        set +e
        (
            # Every step checked by hand: this may run where set -e is off
            # (release.sh calls k2rg_mac_check_bg_start with a fallback).
            cd "$wt" || exit 1
            if [ -n "$brand" ]; then export K2_BRAND_DIR="$wt/$brand"; else unset K2_BRAND_DIR; fi
            export CARGO_TARGET_DIR="$tgt"
            # Step 2 builds beside it: the cmake clean-up below must never
            # reach Step 2's tauri target dir.
            unset K2_MAC_TAURI_TARGET_DIR
            if [ -n "$jobs" ]; then export CARGO_BUILD_JOBS="$jobs"; fi
            # The k2 crate's build script wants the frpc sidecar staged; a
            # check needs only a file there (as the compute gate does).
            FRPC_SRC=/usr/bin/true ./scripts/fetch-frpc.sh >/dev/null || exit 1
            k2rg_local cargo-macos || exit $?
            # Warm from now on: a later release may run it beside Step 2.
            if grep -qE "$(_k2rg_result_re cargo-macos)" "$d/log"; then : > "$base/$key/.warm"; fi
        )
        rc=$?
        date +%s > "$d/t1"
        echo "$rc" > "$d/rc.tmp" && mv "$d/rc.tmp" "$d/rc"
    ) > "$d/log" 2>&1 </dev/null &
    K2RG_MAC_BG_PID=$!
    K2RG_MAC_BG_DIR="$d"
    K2RG_MAC_BG_RC=""
    K2RG_MAC_BG_JOIN="$join"
    echo "  → cargo-macos     here, in the background (pid $K2RG_MAC_BG_PID): ${K2RG_SHA:0:12} plus this checkout's uncommitted files, in $wt"
    echo "                    target $base/$key${jobs:+, CARGO_BUILD_JOBS=$jobs}; joined at Step $join"
}

k2rg_mac_check_bg_failed() {
    [ -n "$K2RG_MAC_BG_DIR" ] && [ -f "$K2RG_MAC_BG_DIR/rc" ] && [ "$(cat "$K2RG_MAC_BG_DIR/rc")" != 0 ]
}

# Waits for it (once; later calls return the same answer) and prints one
# line, or on a failure the end of its log. Sets K2RG_MAC_BG_T0/_T1 (epoch
# seconds) for the timings.
k2rg_mac_check_bg_join() {
    [ -n "$K2RG_MAC_BG_DIR" ] || return 0
    [ -z "$K2RG_MAC_BG_RC" ] || return "$K2RG_MAC_BG_RC"
    local d="$K2RG_MAC_BG_DIR" rc result
    if [ -n "$K2RG_MAC_BG_PID" ]; then
        wait "$K2RG_MAC_BG_PID" 2>/dev/null || true
        K2RG_MAC_BG_PID=""
    fi
    K2RG_MAC_BG_T0="$(cat "$d/t0" 2>/dev/null || date +%s)"
    K2RG_MAC_BG_T1="$(cat "$d/t1" 2>/dev/null || date +%s)"
    if [ -f "$d/rc" ]; then
        rc="$(cat "$d/rc")"
    else
        rc=1
        echo "  ✗ cargo-macos: the background check ended without an answer (killed?)" >&2
    fi
    case "$rc" in ""|*[!0-9]*) rc=1 ;; esac
    result="$(grep -E "$(_k2rg_result_re cargo-macos)" "$d/log" 2>/dev/null | tail -n 1 | sed -E 's/^ +//' || true)"
    if [ "$rc" = 0 ] && [ -n "$result" ]; then
        printf '  ✓ %-15s here, in the background (%dm%02ds) · %s\n' cargo-macos \
            $(( (K2RG_MAC_BG_T1 - K2RG_MAC_BG_T0) / 60 )) $(( (K2RG_MAC_BG_T1 - K2RG_MAC_BG_T0) % 60 )) "$result"
    else
        if [ "$rc" = 0 ]; then
            rc=1
            printf '  ✗ %-15s here, in the background · exit 0 but no "Finished" line in its log: not trusted\n' cargo-macos
        else
            printf '  ✗ %-15s here, in the background · exit %s\n' cargo-macos "$rc"
        fi
        echo "    --- its log's end (all of it: $d/log) ---"
        tail -n "${K2_RELEASE_GATES_FAIL_LINES:-60}" "$d/log" | sed 's/^/    /'
    fi
    K2RG_MAC_BG_RC="$rc"
    return "$rc"
}

k2rg_mac_check_bg_kill() {
    [ -n "${K2RG_MAC_BG_PID:-}" ] || return 0
    _k2rg_kill_tree "$K2RG_MAC_BG_PID"
    wait "$K2RG_MAC_BG_PID" 2>/dev/null || true
    K2RG_MAC_BG_PID=""
}

# The old Step 0.5, serial, on this Mac (Step 0.6 then runs the Linux gate).
k2rg_local_all() {
    local g
    # The ratchet first: it takes a second and needs no build.
    for g in ratchet cargo-macos typecheck-web vitest vite-build-web; do
        k2rg_local "$g"
    done
    echo "  Pre-flight gates passed."
}

# release.sh --gates-only [<rev>]: only the gates, at a commit; no lock, no
# signing, no version. 0 = every gate passed; 1 = a gate failed or had a
# node problem; 3 = compute unreachable (nothing sent).
k2rg_gates_only() {
    local rev="${1:-HEAD}" sha rc=0
    sha="$(git rev-parse --verify "${rev}^{commit}")" || { echo "FATAL: $rev is not a commit here" >&2; return 2; }
    k2rg_begin "$sha" gates-only
    echo "Release gates only, at ${sha:0:12} (no lock, no signing, no version bump):"
    if [ "$(k2rg_mode)" = local ]; then
        if [ "$sha" != "$(git rev-parse HEAD)" ]; then
            echo "FATAL: K2_RELEASE_GATES=local runs the checkout as it is: check out ${sha:0:12} first" >&2
            return 2
        fi
        # shellcheck source=scripts/lib/build-binaries.sh
        source "$(git rev-parse --show-toplevel)/scripts/lib/build-binaries.sh"
        k2rg_local_all && k2rg_local cargo-linux || return 1
        return 0
    fi
    if ! k2rg_reachable; then
        echo "  K2 Compute is unreachable ($K2RG_WHY): nothing sent." >&2
        echo "  Run them here instead: K2_RELEASE_GATES=local scripts/release.sh --gates-only" >&2
        return 3
    fi
    [ -z "$(git status --porcelain --untracked-files=normal 2>/dev/null)" ] \
        || echo "  note: uncommitted changes here are not in the gates (they test the commit)."
    trap 'k2rg_cancel_open' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    k2rg_submit_all || { k2rg_cancel_open; return 1; }
    echo "  waiting for the gates (each prints a line as it ends)..."
    k2rg_wait_all || rc=$?
    if [ "$rc" = 0 ] && [ -n "$K2RG_INFRA" ]; then
        echo "  node problem on: $K2RG_INFRA (a release would run those here; rerun --gates-only)." >&2
        rc=1
    fi
    k2rg_summary
    trap - EXIT
    [ "$rc" = 0 ] && echo "  Release gates passed." || echo "  Release gates FAILED." >&2
    [ "$rc" = 0 ] || return 1
}
