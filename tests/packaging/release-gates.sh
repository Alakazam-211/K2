#!/usr/bin/env bash
# release.sh Step 0.5 on K2 Compute (scripts/lib/release-gates.sh) and
# `release.sh --gates-only`, with a stub `k2` on PATH. Never runs cargo,
# bun, vitest or a real k2. No skips.
#
#  - every gate is its own detached job at the given commit, --tier ci,
#    with set -o pipefail in its command;
#  - one pass/fail line per gate with its job id, read from the job's
#    result AND its test-result line (exit 0 without one is a failure);
#  - a failed gate prints the job's --failures summary and fails;
#  - a node problem (no exit code) is told apart from a gate failure;
#  - compute unreachable is detected before anything is sent;
#  - release.sh --gates-only runs only the gates (no lock, no signing);
#  - vitest runs as 4 shard jobs (0.47.6) that avoid the release's build
#    nodes, every shard must pass, and one failed shard cancels the rest;
#  - the release's macOS check runs here in the background (0.47.6), in a
#    checkout of its own with the uncommitted files, collected at Step 3.9.
#
# Run with: bash tests/packaging/release-gates.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
# The rows read the cargo settings the gates set (jobs=, target= in the
# stub's LOCALAT lines, 8db2af8c30 and 4944153bbd), so none may come from
# the caller: a K2 Compute job runs with CARGO_BUILD_JOBS and
# CARGO_TARGET_DIR set, and five rows failed there.
unset CARGO_BUILD_JOBS CARGO_TARGET_DIR
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# A scratch checkout with the libs and a Rust pin unlike the repo's.
co="$tmp/co"
mkdir -p "$co/scripts/lib"
cp "$ROOT/scripts/release.sh" "$co/scripts/"
for f in release-gates.sh rust-pin.sh compute-tier.sh linux-gate-spec.sh release-timer.sh release-repo.sh release-dry.sh; do
    [ -f "$ROOT/scripts/lib/$f" ] && cp "$ROOT/scripts/lib/$f" "$co/scripts/lib/"
done
printf '[toolchain]\nchannel = "1.98.7"\n' > "$co/rust-toolchain.toml"
# Step 0.5 first runs the private-names gate (scripts/private-docs-gate.sh,
# the list required). Here a stub records the call and its switch, and
# fails when STUB_NAMES_FAIL=1; the real gate has its own tests.
cat > "$co/scripts/private-docs-gate.sh" <<'NAMES'
#!/usr/bin/env bash
echo "NAMES required=${K2_PRIVATE_NAMES_REQUIRED:-}" >> "$STUB_CALLS"
[ "${STUB_NAMES_FAIL:-0}" = 1 ] && { echo "private-docs-gate: a private name is in the CLI's text (stub)" >&2; exit 1; }
exit 0
NAMES
# Then the generic card's verb-list gate (scripts/permission-cards/verb-list-gate.sh,
# 0.47.2, the private list required): a stub records the call and its
# switch, and fails when STUB_VERBS_FAIL=1; the real gate has its own test
# (tests/packaging/verb-list-gate.sh).
mkdir -p "$co/scripts/permission-cards"
cat > "$co/scripts/permission-cards/verb-list-gate.sh" <<'VERBS'
#!/usr/bin/env bash
echo "VERBS required=${K2_VERB_LIST_REQUIRED:-}" >> "$STUB_CALLS"
[ "${STUB_VERBS_FAIL:-0}" = 1 ] && { echo "verb-list-gate: FAILED: the private verb list is required (stub)" >&2; exit 1; }
exit 0
VERBS
# Then the trust dialog wording gate (scripts/ci/trust-dialog-wording.sh,
# 0.46.20; it needs the CLIs installed): a stub records the call and fails
# when STUB_WORDING_FAIL=1.
mkdir -p "$co/scripts/ci"
cat > "$co/scripts/ci/trust-dialog-wording.sh" <<'WORDING'
#!/usr/bin/env bash
echo "WORDING" >> "$STUB_CALLS"
[ "${STUB_WORDING_FAIL:-0}" = 1 ] && { echo "FAIL codex: its answer \"Trust and continue\" is gone (stub)"; exit 1; }
exit 0
WORDING
# Then the release and update tooling's own tests (0.47.6), here, under
# env -i: so the stubs take their log and their failure switch from files
# (step_run writes $tmp/stub-calls-path; a $tmp/tooling-fail-<name> file
# makes that one fail with a FAIL line) and record every variable name they
# see; the real tests run in checks.sh web.
mkdir -p "$co/tests/packaging"
for t in release-compute-mode updater-signing; do
    cat > "$co/tests/packaging/$t.sh" <<TOOLING
#!/usr/bin/env bash
calls="\$(cat '$tmp/stub-calls-path')"
echo "TOOLING $t env=\$(compgen -e | sort | tr '\n' ' ')" >> "\$calls"
[ -e '$tmp/tooling-fail-$t' ] && { echo "  FAIL: a $t row (stub)" >&2; echo "$t: 1 passed, 1 failed"; exit 1; }
echo "$t: 2 passed, 0 failed"
TOOLING
done
# The release's own checkout ignores target/ (the macOS check's checkout
# lives there); fetch-frpc.sh and ci/vitest.sh as stand-ins that log.
printf 'target/\n' > "$co/.gitignore"
cat > "$co/scripts/fetch-frpc.sh" <<'FRPC'
#!/usr/bin/env bash
echo "FRPC src=${FRPC_SRC:-} in $(pwd -P)" >> "$STUB_CALLS"
FRPC
cat > "$co/scripts/ci/vitest.sh" <<'VT'
#!/usr/bin/env bash
echo "VITEST $*" >> "$STUB_CALLS"
VT
chmod +x "$co/scripts/fetch-frpc.sh" "$co/scripts/ci/vitest.sh"
git -C "$co" init -q
git -C "$co" add -A
git -C "$co" -c user.email=t@t -c user.name=t commit -q -m gates
SHA="$(git -C "$co" rev-parse HEAD)"

# The stub k2. A job's id is its gate's name padded to 32 hex-ish chars;
# STUB_FAIL / STUB_INFRA / STUB_NOLINE name gates that fail, lose their
# node, or end 0 without a result line. Every call is logged.
mkdir -p "$tmp/bin"
# The node names the scripts use as defaults, read from them (this test
# names no node of ours): K2_COMPUTE_AVOID's default, the Mac lane's.
STUB_ARCH_NODE="$(sed -n 's/.*\${K2_COMPUTE_AVOID-\([^}]*\)}.*/\1/p' "$ROOT/scripts/lib/compute-tier.sh" | head -n 1)"
STUB_MAC_NODE="$(sed -n 's/^K2RG_MAC_CHECK_NODE_DEFAULT="\(.*\)"$/\1/p' "$ROOT/scripts/lib/release-gates.sh")"
[ -n "$STUB_ARCH_NODE" ] && [ -n "$STUB_MAC_NODE" ] || { echo "FAIL: can't read the scripts' default node names" >&2; exit 1; }
export STUB_ARCH_NODE STUB_MAC_NODE
cat > "$tmp/bin/k2" <<'STUB'
#!/usr/bin/env bash
echo "k2 $*" >> "$STUB_CALLS"
gate_of() { # the gate a run line is for, from its command
    case "$*" in
        *ratchet.sh*) echo ratchet ;;
        *vitest*--shard=*)
            local all="$*" sh; sh="${all##*--shard=}"; sh="${sh%% *}"
            echo "vitest-${sh%/*}of${sh#*/}" ;;
        *vitest*) echo vitest ;;
        *typecheck:web*) echo typecheck-web ;;
        *vite:build:web*) echo vite-build-web ;;
        *FRPC_SRC=*) echo cargo-macos ;;
        *"cargo check"*) echo cargo-linux ;;
        *) echo unknown ;;
    esac
}
id_of() { printf '%s%0*d' "$1" $((32 - ${#1})) 0; }
gate_of_id() { echo "${1%%0000*}"; }
has() { case ",${2:-}," in *",$1,"*) return 0 ;; esac; return 1; }
case "$1 $2" in
    "compute --help") echo "k2 compute — help"; echo "  [--tier standard|priority|batch|ci]"; [ "${STUB_HELP_NOAVOID:-0}" = 1 ] || echo "  [--avoid <node>]..."; exit 0 ;;
    "compute nodes")
        [ "${STUB_DOWN:-0}" = 1 ] && { echo '{"error":"unreachable"}' >&2; exit 3; }
        # The workspace's own list fails (STUB_WS_NODES_FAIL=1: a typo in
        # K2_RELEASE_GATES_WORKSPACE, 404) while the plain list reads.
        case " $* " in *" --workspace "*) [ "${STUB_WS_NODES_FAIL:-0}" = 1 ] && { echo '{"error":{"code":"workspace_not_found"}}' >&2; exit 3; } ;; esac
        # The workspace's list prints JSON but the command fails (exit 3).
        case " $* " in *" --workspace "*) [ "${STUB_WS_NODES_RC:-0}" = 1 ] && { echo '{"nodes":[]}'; exit 3; } ;; esac
        # The CLI's own line on an unread bulletin goes to stderr (0.47.0:
        # the gates read it mixed into the JSON and fell back to local).
        [ "${STUB_BULLETIN:-0}" = 1 ] && echo "K2 bulletin for 2026-12-07 is unread: k2 organization bulletin" >&2
        # Placeholder nodes, plus the ones the scripts name themselves (the
        # Mac lane's default, K2_COMPUTE_AVOID's default: STUB_MAC_NODE,
        # STUB_ARCH_NODE) and a node the run pins vitest to.
        # Each node carries this workspace's grant (with --ci), as the list
        # does for a workspace passport, or for the owner when a workspace
        # is named. STUB_SPARE_SHAPE gives the one spare node another shape:
        # ungranted (the owner sees every enrolled node), pinned (takes
        # only jobs that name it), disallowed (off the allow-nodes list),
        # noci (granted without --ci).
        # A usable node: active and available, 8 CPUs and 16 GiB (the
        # shards ask 4 and 8G), a grant of 2 h a job (they ask 45m).
        offer=',"offer":{"control":"active","available":true,"caps":{"cpu_millis":8000,"mem_bytes":17179869184},"free":{"cpu_millis":8000,"mem_bytes":17179869184}}'
        granted=',"grant":{"allowCi":true,"maxJobSecs":7200,"maxParallel":2},"mine":{"running":0,"queued":0}'
        # Each node says whether this server labels it release (0.47.6;
        # STUB_LEGACY=1: a controller from before says nothing).
        lab=',"releaseNode":false'; [ "${STUB_LEGACY:-0}" = 1 ] && lab=""
        node() { printf '{"name":"%s","os":"%s","arch":"%s","online":%s,"state":"active"%s%s%s}' "$1" "$2" "$3" "$4" "$lab" "${6-$offer}" "${5-$granted}"; }
        rel=',"releaseNode":true'; [ "${STUB_NO_LABELS:-0}" = 1 ] && rel=""; [ "${STUB_LEGACY:-0}" = 1 ] && rel=""
        # build-node-1 and release-node-2 carry this server's release label
        # (releaseNode); the launcher's K2_RELEASE_VITEST_AVOID names only
        # build-node-1.
        list="$(node build-node-1 linux x86_64 true "$granted$rel"),$(node tenant-box linux x86_64 true),$(node "$STUB_ARCH_NODE" linux x86_64 true)"
        list="$list,$(node release-node-2 linux x86_64 true "$granted$rel")"
        list="$list,$(node "$STUB_MAC_NODE" macos arm64 "${STUB_M4_ONLINE:-true}")"
        case "${STUB_SPARE_SHAPE:-}" in
            ungranted) list="$list,$(node spare-x86 linux x86_64 true ',"grant":null')" ;;
            pinned) list="$list,$(node spare-x86 linux x86_64 true ',"grant":{"allowCi":true},"pinnedOnly":true')" ;;
            disallowed) list="$list,$(node spare-x86 linux x86_64 true ',"grant":{"allowCi":true},"allowed":false')" ;;
            noci) list="$list,$(node spare-x86 linux x86_64 true ',"grant":{"allowCi":false,"maxJobSecs":7200}')" ;;
            # 0.47.6 (NEON P1-5): what K2 itself would not place on.
            paused) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"controllerPause\":\"draining\"")" ;;
            retiring) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"retiring\":true")" ;;
            setaside) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"setAsideUntil\":4102444800")" ;;
            stopped) list="$list,$(node spare-x86 linux x86_64 true "$granted" ',"offer":{"control":"stopped","available":true,"caps":{"cpu_millis":8000,"mem_bytes":17179869184}}')" ;;
            away) list="$list,$(node spare-x86 linux x86_64 true "$granted" ',"offer":{"control":"active","available":false,"caps":{"cpu_millis":8000,"mem_bytes":17179869184}}')" ;;
            nooffer) list="$list,$(node spare-x86 linux x86_64 true "$granted" '')" ;;
            fewcpus) list="$list,$(node spare-x86 linux x86_64 true "$granted" ',"offer":{"control":"active","available":true,"caps":{"cpu_millis":2000,"mem_bytes":17179869184}}')" ;;
            littlemem) list="$list,$(node spare-x86 linux x86_64 true "$granted" ',"offer":{"control":"active","available":true,"caps":{"cpu_millis":8000,"mem_bytes":4294967296}}')" ;;
            shortgrant) list="$list,$(node spare-x86 linux x86_64 true ',"grant":{"allowCi":true,"maxJobSecs":1800}')" ;;
            sharepaused) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"share\":{\"state\":\"paused\"}")" ;;
            shareok) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"share\":{\"state\":\"active\",\"running\":0,\"queued\":0,\"limits\":{\"gate\":true,\"max_running\":1,\"max_cpus\":8,\"max_mem_gb\":16,\"max_job_secs\":7200}}")" ;;
            # Astra (fd0262ff72): this server's share there is full (1 of 1
            # running, none of them this workspace's), or has a job of ours
            # waiting in the node's queue: share.rs starts_now says no.
            sharefull) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"share\":{\"state\":\"active\",\"running\":1,\"queued\":0,\"limits\":{\"gate\":true,\"max_running\":1,\"max_cpus\":8,\"max_mem_gb\":16,\"max_job_secs\":7200}}")" ;;
            sharequeued) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"share\":{\"state\":\"active\",\"running\":0,\"queued\":1,\"limits\":{\"gate\":true,\"max_running\":2,\"max_cpus\":8,\"max_mem_gb\":16,\"max_job_secs\":7200}}")" ;;
            # NEON re-check: a share whose limits can't take a shard (2 CPUs;
            # no CI (gate) jobs for --tier ci).
            sharesmall) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"share\":{\"state\":\"active\",\"limits\":{\"gate\":true,\"max_cpus\":2,\"max_mem_gb\":16,\"max_job_secs\":7200}}")" ;;
            sharenogate) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"share\":{\"state\":\"active\",\"limits\":{\"gate\":false,\"max_cpus\":8,\"max_mem_gb\":16,\"max_job_secs\":7200}}")" ;;
            # Astra: busy (every slot taken) or refusing jobs: not free now.
            full) list="$list,$(node spare-x86 linux x86_64 true "$granted,\"room\":{\"full\":true}")" ;;
            # Full for the first STUB_BUSY_READS reads of the workspace's
            # list (the placement's), then a slot frees.
            busyfor)
                reads=0; [ -f "$STUB_CALLS.busy" ] && reads="$(cat "$STUB_CALLS.busy")"
                case " $* " in *" --workspace "*) reads=$((reads + 1)); echo "$reads" > "$STUB_CALLS.busy" ;; esac
                if [ "$reads" -le "${STUB_BUSY_READS:-0}" ]; then
                    list="$list,$(node spare-x86 linux x86_64 true "$granted,\"room\":{\"full\":true}")"
                else
                    list="$list,$(node spare-x86 linux x86_64 true)"
                fi ;;
            # Astra (re-check): 1 slot open, but 2 CPUs and 4 GiB free (the
            # shards ask 4 and 8G); or the grant's parallel room used up.
            lowfree) list="$list,$(node spare-x86 linux x86_64 true "$granted" ',"offer":{"control":"active","available":true,"caps":{"cpu_millis":8000,"mem_bytes":17179869184},"free":{"cpu_millis":2000,"mem_bytes":4294967296}}')" ;;
            nogrant) list="$list,$(node spare-x86 linux x86_64 true ',"grant":{"allowCi":true,"maxJobSecs":7200,"maxParallel":1},"mine":{"running":1,"queued":0}')" ;;
            refusing) list="$list,$(node spare-x86 linux x86_64 true "$granted" ',"offer":{"control":"active","available":true,"refusal":{"code":"foreign_lock"},"caps":{"cpu_millis":8000,"mem_bytes":17179869184}}')" ;;
            "") [ "${STUB_NO_SPARE:-0}" = 1 ] || list="$list,$(node spare-x86 linux x86_64 true)" ;;
        esac
        [ -z "${K2_RELEASE_VITEST_NODE:-}" ] || list="$list,$(node "$K2_RELEASE_VITEST_NODE" linux x86_64 true)"
        echo "{\"nodes\":[$list]}"
        [ "${STUB_NODES_JUNK:-0}" = 1 ] && echo "a hint line after the JSON"
        exit 0 ;;
    "compute run")
        g="$(gate_of "$@")"
        case ",${STUB_REFUSE:-}," in *",$g,"*) echo '{"error":"ci_not_allowed"}' >&2; exit 3 ;; esac
        # As K2 Compute: --env K2_* is refused (env_k2_reserved).
        prev=""
        for a in "$@"; do
            if [ "$prev" = "--env" ]; then case "$a" in K2_*) echo "--env ${a%%=*}: env_k2_reserved" >&2; exit 3 ;; esac; fi
            prev="$a"
        done
        echo "RUN $g $*" >> "$STUB_CALLS"
        printf '{"job":"%s","node":"stub"}\n' "$(id_of "$g")"
        exit 0 ;;
    "compute wait") if [ -n "${STUB_GATES_UNTIL:-}" ] && [ ! -e "$STUB_GATES_UNTIL" ]; then sleep 0.2; fi; exit 0 ;;
    "compute cancel") exit 0 ;;
    "compute get")
        g="$(gate_of_id "$3")"
        # STUB_GATES_UNTIL=<file>: every job runs until that file exists.
        if [ -n "${STUB_GATES_UNTIL:-}" ] && [ ! -e "$STUB_GATES_UNTIL" ] && ! has "$g" "${STUB_ENDED:-}"; then
            printf '{"job":"%s","state":"running","exit":null,"reason":null,"node":"k2n7-vin","queueSecs":5,"durationSecs":null,"endedAt":null}\n' "$3"
        elif has "$g" "${STUB_INFRA:-}"; then
            printf '{"job":"%s","state":"failed","exit":null,"reason":"mem_cap","node":"k2n7-vin","queueSecs":5,"durationSecs":60,"endedAt":1}\n' "$3"
        elif has "$g" "${STUB_FAIL:-}"; then
            printf '{"job":"%s","state":"done","exit":1,"reason":null,"node":"k2n7-vin","queueSecs":5,"durationSecs":120,"endedAt":1}\n' "$3"
        else
            printf '{"job":"%s","state":"done","exit":0,"reason":null,"node":"k2n7-vin","queueSecs":5,"durationSecs":240,"endedAt":1}\n' "$3"
        fi
        exit 0 ;;
    "compute logs")
        g="$(gate_of_id "$3")"
        if [ "${4:-}" = "--failures" ]; then [ "${STUB_NO_FAILURES:-0}" = 1 ] || echo "FAILURE-SUMMARY-FOR-$g"; exit 0; fi
        has "$g" "${STUB_NOLINE:-}" && { echo "some output"; exit 0; }
        if has "$g" "${STUB_FAIL:-}"; then
            case "$g" in vitest|vitest-*) echo "      Tests  1 failed | 12254 passed (12255)" ;; *) echo "error: could not compile" ;; esac
            exit 0
        fi
        case "$g" in
            vitest|vitest-*) echo " Test Files  954 passed (954)"; echo "      Tests  12255 passed | 2 skipped (12257)" ;;
            cargo-*) echo "    Finished \`dev\` profile [optimized + debuginfo] target(s) in 2m 01s" ;;
            typecheck-web) echo "typecheck:web: no errors" ;;
            vite-build-web) echo "✓ built in 1.92s" ;;
            ratchet) echo "ratchet: ok." ;;
        esac
        exit 0 ;;
esac
echo "stub: unexpected k2 $*" >&2
exit 2
STUB
chmod +x "$tmp/bin/k2"

gates_only() { # <name> [env…] — release.sh --gates-only <SHA>; echoes rc
    local name="$1"; shift
    export STUB_CALLS="$tmp/calls-$name"
    : > "$STUB_CALLS"
    local rc=0
    # The launcher's avoid list (a build node, a node that also hosts other
    # services, one this workspace can't see), as it would set it.
    (cd "$co" && env PATH="$tmp/bin:$PATH" K2_RELEASE_VITEST_AVOID=build-node-1,tenant-box,not-granted "$@" bash scripts/release.sh --gates-only "$SHA") > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
runs() { grep "^RUN $2 " "$tmp/calls-$1" || true; }

echo "all gates pass (--gates-only):"
rc="$(gates_only ok)"
out="$(cat "$tmp/out-ok")"
[ "$rc" = 0 ] && pass "exit 0" || fail "ok rc=$rc" "$out"
SHARDS="vitest-1of4 vitest-2of4 vitest-3of4 vitest-4of4"
for g in cargo-linux cargo-macos $SHARDS typecheck-web vite-build-web ratchet; do
    line="$(runs ok "$g")"
    [ -n "$line" ] && pass "$g: one job sent" || { fail "$g: no job" "$(cat "$tmp/calls-ok")"; continue; }
    for want in "--sha $SHA" "--detach" "--json" "--tier ci" "set -euo pipefail"; do
        [[ "$line" == *"$want"* ]] || fail "$g job lacks $want" "$line"
    done
    [[ "$line" == *--dirty* ]] && fail "$g: --gates-only tests the commit, never --dirty" "$line"
    printf '%s\n' "$out" | grep -qE "^  ✓ $g +job $(printf "%s00000000" "$g" | cut -c1-8) " && pass "$g: a pass line with its job id" || fail "$g pass line" "$out"
done
[ -z "$(runs ok vitest)" ] && pass "no unsharded vitest job by default" || fail "an unsharded vitest job" "$(runs ok vitest)"
for i in 1 2 3 4; do
    line="$(runs ok "vitest-${i}of4")"
    [[ "$line" == *"--any --os linux --arch x86_64"* && "$line" == *"--cpus 4 --mem 8G"* && "$line" == *"--needs node@22,bun"* \
        && "$line" == *"bash scripts/ci/vitest.sh --minWorkers=1 --maxWorkers=3 --shard=$i/4"* && "$line" != *"compute run $STUB_MAC_NODE "* ]] \
        && pass "vitest shard $i/4: a Linux x86 node K2 places (--cpus 4 --mem 8G, 3 workers), --shard=$i/4" || fail "vitest shard $i" "$line"
    # --avoid once per node, for every granted node of the avoid list; never
    # for one the workspace can't see (refused: node_not_found).
    [[ "$line" == *"--avoid $STUB_ARCH_NODE "* && "$line" == *"--avoid tenant-box "* && "$line" == *"--avoid build-node-1 "* \
        && "$line" != *"--avoid not-granted"* && "$line" != *"--avoid spare-x86"* && "$line" != *"build-node-1,"* ]] \
        && pass "vitest shard $i/4 avoids K2_COMPUTE_AVOID's and K2_RELEASE_VITEST_AVOID's it can see, one --avoid each" || fail "vitest shard $i avoid" "$line"
done
printf '%s\n' "$out" | grep -qE "^  → vitest-1of4 +job vitest-1 +vitest 1/4 \(Linux x86\)" \
    && pass "each shard's submit line names it (vitest 1/4)" || fail "shard submit line" "$out"
# 0.47.6: rc.6's shards went to the release's own build nodes when no
# granted node was free outside K2_RELEASE_VITEST_AVOID (a note, then
# K2_COMPUTE_AVOID's alone). Now that fails, naming the granted nodes and
# the fix, unless K2_RELEASE_VITEST_ALLOW_FALLBACK=1.
rc="$(gates_only nospare STUB_NO_SPARE=1)"
nsout="$(cat "$tmp/out-nospare")"
[[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-nospare" || true)" ]] \
    && printf '%s\n' "$nsout" | grep -q "no granted Linux x86 node is online outside K2_RELEASE_VITEST_AVOID" \
    && printf '%s\n' "$nsout" | grep -qE "granted: [^)]*build-node-1" && printf '%s\n' "$nsout" | grep -q "K2_RELEASE_VITEST_ALLOW_FALLBACK=1" \
    && pass "no free granted Linux node outside the list: fails before a shard is sent, naming the granted nodes and the fix" \
    || fail "nospare rc=$rc" "$nsout $(grep '^RUN' "$tmp/calls-nospare" || true)"
rc="$(gates_only nospareok STUB_NO_SPARE=1 K2_RELEASE_VITEST_ALLOW_FALLBACK=1)"
line="$(runs nospareok vitest-1of4)"
[[ "$rc" = 0 && "$line" == *"--avoid $STUB_ARCH_NODE "* && "$line" != *"--avoid build-node-1"* && "$line" != *"--avoid tenant-box"* ]] \
    && grep -q "WARNING: no granted Linux x86 node is online outside K2_RELEASE_VITEST_AVOID" "$tmp/out-nospareok" \
    && pass "K2_RELEASE_VITEST_ALLOW_FALLBACK=1: the shards keep K2_COMPUTE_AVOID's (never dropped), with a warning" \
    || fail "nospareok rc=$rc" "$line $(cat "$tmp/out-nospareok")"
# The owner's node list has every enrolled node: a spare it can't use is not free.
# (A full spare: no wait here, K2_RELEASE_VITEST_BUSY_WAIT_SECS=0; the
# wait has its own cases below.)
for shape in ungranted pinned disallowed noci paused retiring setaside stopped away nooffer fewcpus littlemem shortgrant sharepaused sharesmall sharenogate sharefull sharequeued full lowfree nogrant refusing; do
    rc="$(gates_only "spare-$shape" STUB_SPARE_SHAPE="$shape" K2_RELEASE_VITEST_BUSY_WAIT_SECS=0)"
    [[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-spare-$shape" || true)" ]] \
        && grep -q "no granted Linux x86 node is online outside K2_RELEASE_VITEST_AVOID" "$tmp/out-spare-$shape" \
        && pass "a spare node that is $shape is not counted free" || fail "spare-$shape rc=$rc" "$(cat "$tmp/out-spare-$shape")"
done
# Ruling (0.47.6): when the only granted spares are full, the gates wait
# for one (K2_RELEASE_VITEST_BUSY_WAIT_SECS, default 10 min, a re-check
# each K2_RELEASE_VITEST_BUSY_POLL_SECS, default 1 min, naming who is
# busy), then stop as before.
[ "$(sed -n 's/.*K2_RELEASE_VITEST_BUSY_WAIT_SECS:-\([0-9]*\)}.*/\1/p' "$ROOT/scripts/lib/release-gates.sh" | head -n 1)" = 600 ] \
    && [ "$(sed -n 's/.*K2_RELEASE_VITEST_BUSY_POLL_SECS:-\([0-9]*\)}.*/\1/p' "$ROOT/scripts/lib/release-gates.sh" | head -n 1)" = 60 ] \
    && pass "the busy wait defaults: 10 minutes, a re-check each minute" || fail "busy wait defaults" "$(grep -n 'BUSY_' "$ROOT/scripts/lib/release-gates.sh")"
rc="$(gates_only busyfree STUB_SPARE_SHAPE=busyfor STUB_BUSY_READS=2 K2_RELEASE_GATES_WORKSPACE=release-ws K2_RELEASE_VITEST_BUSY_WAIT_SECS=3 K2_RELEASE_VITEST_BUSY_POLL_SECS=1)"
[[ "$rc" = 0 && "$(runs busyfree vitest-1of4)" == *"--avoid build-node-1 "* && "$(cat "$tmp/calls-busyfree.busy")" = 3 ]] \
    && [ "$(grep -c "waiting for a granted node outside the release nodes; busy now: spare-x86" "$tmp/out-busyfree")" = 2 ] \
    && pass "a busy spare frees within the wait: the shards go there, a line per re-check names who is busy" || fail "busyfree rc=$rc" "$(cat "$tmp/out-busyfree")"
rc="$(gates_only busystays STUB_SPARE_SHAPE=busyfor STUB_BUSY_READS=99 K2_RELEASE_GATES_WORKSPACE=release-ws K2_RELEASE_VITEST_BUSY_WAIT_SECS=2 K2_RELEASE_VITEST_BUSY_POLL_SECS=1)"
[[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-busystays" || true)" ]] && grep -q "busy now: spare-x86" "$tmp/out-busystays" \
    && grep -q "K2_RELEASE_VITEST_ALLOW_FALLBACK=1" "$tmp/out-busystays" && [ "$(cat "$tmp/calls-busystays.busy")" = 3 ] \
    && pass "a spare busy for the whole wait: stops after it, with the usual message" || fail "busystays rc=$rc" "$(cat "$tmp/out-busystays")"
rc="$(gates_only busyok STUB_SPARE_SHAPE=busyfor STUB_BUSY_READS=99 K2_RELEASE_GATES_WORKSPACE=release-ws K2_RELEASE_VITEST_BUSY_WAIT_SECS=1 K2_RELEASE_VITEST_BUSY_POLL_SECS=1 K2_RELEASE_VITEST_ALLOW_FALLBACK=1)"
[[ "$rc" = 0 && "$(runs busyok vitest-1of4)" == *"--avoid $STUB_ARCH_NODE "* && "$(runs busyok vitest-1of4)" != *"--avoid build-node-1"* ]] \
    && grep -q "WARNING: no granted Linux x86 node" "$tmp/out-busyok" \
    && pass "busy past the wait with K2_RELEASE_VITEST_ALLOW_FALLBACK=1: the shards go, K2_COMPUTE_AVOID kept" || fail "busyok rc=$rc" "$(cat "$tmp/out-busyok")"
# Astra (re-check): with nothing left to avoid but the hard list (no
# label, no K2_RELEASE_VITEST_AVOID) the shards still need a free node: a
# sole full spare waits, then stops.
rc="$(gates_only nosoft STUB_NO_LABELS=1 K2_RELEASE_VITEST_AVOID= "K2_COMPUTE_AVOID=$STUB_ARCH_NODE,build-node-1,tenant-box,release-node-2" STUB_SPARE_SHAPE=full K2_RELEASE_VITEST_BUSY_WAIT_SECS=1 K2_RELEASE_VITEST_BUSY_POLL_SECS=1)"
[[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-nosoft" || true)" ]] && grep -q "busy now: spare-x86" "$tmp/out-nosoft" \
    && pass "no soft list: a sole full spare still waits, then stops" || fail "nosoft rc=$rc" "$(cat "$tmp/out-nosoft")"
rc="$(gates_only nonode STUB_NO_LABELS=1 K2_RELEASE_VITEST_AVOID= "K2_COMPUTE_AVOID=$STUB_ARCH_NODE,build-node-1,tenant-box,release-node-2" STUB_SPARE_SHAPE=ungranted)"
[[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-nonode" || true)" ]] && grep -q "no granted Linux x86 node" "$tmp/out-nonode" \
    && pass "no soft list and no usable node outside the hard list: stops" || fail "nonode rc=$rc" "$(cat "$tmp/out-nonode")"
# A controller from before 0.47.6 says nothing of labels: only the
# launcher's list is avoided, with a warning; with no list, refused.
rc="$(gates_only legacy STUB_LEGACY=1)"
[[ "$rc" = 0 && "$(runs legacy vitest-1of4)" == *"--avoid build-node-1 "* ]] && grep -q "can't read the release labels" "$tmp/out-legacy" \
    && pass "an older controller: the launcher's list, with a warning" || fail "legacy rc=$rc" "$(cat "$tmp/out-legacy")"
rc="$(gates_only legacynone STUB_LEGACY=1 K2_RELEASE_VITEST_AVOID=)"
[[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-legacynone" || true)" ]] && grep -q "can't keep the vitest shards off" "$tmp/out-legacynone" \
    && pass "an older controller and no list: refused" || fail "legacynone rc=$rc" "$(cat "$tmp/out-legacynone")"
# A failed nodes command fails, whatever it printed.
rc="$(gates_only wsrc STUB_WS_NODES_RC=1 K2_RELEASE_GATES_WORKSPACE=release-ws K2_RELEASE_VITEST_ALLOW_FALLBACK=1)"
[[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-wsrc" || true)" ]] && grep -q "can't keep the vitest shards off" "$tmp/out-wsrc" \
    && pass "the workspace's nodes command failed (JSON or not): refused" || fail "wsrc rc=$rc" "$(cat "$tmp/out-wsrc")"
rc="$(gates_only shareok STUB_SPARE_SHAPE=shareok)"
[[ "$rc" = 0 && "$(runs shareok vitest-1of4)" == *"--avoid build-node-1 "* ]] \
    && pass "a shared node whose share is active counts" || fail "shareok rc=$rc" "$(cat "$tmp/out-shareok")"
rc="$(gates_only sparestd STUB_SPARE_SHAPE=noci K2_RELEASE_GATES_TIER=standard)"
[[ "$rc" = 0 && "$(runs sparestd vitest-1of4)" == *"--avoid build-node-1 "* ]] \
    && pass "a grant without --ci counts when the gates aren't --tier ci" || fail "sparestd rc=$rc" "$(cat "$tmp/out-sparestd")"
rc="$(gates_only vws K2_RELEASE_GATES_WORKSPACE=release-ws)"
[[ "$rc" = 0 ]] && grep -q "^k2 compute nodes --json --workspace release-ws" "$tmp/calls-vws" \
    && pass "K2_RELEASE_GATES_WORKSPACE: the vitest placement reads that workspace's grants" || fail "vws rc=$rc" "$(cat "$tmp/calls-vws")"
# Astra (0.47.6): every node labelled release is avoided, listed or not,
# even with no K2_RELEASE_VITEST_AVOID at all.
line="$(runs ok vitest-1of4)"
[[ "$line" == *"--avoid release-node-2 "* ]] && pass "a release-labelled node the launcher didn't list is avoided" || fail "release label" "$line"
rc="$(gates_only nolist K2_RELEASE_VITEST_AVOID=)"
line="$(runs nolist vitest-1of4)"
[[ "$rc" = 0 && "$line" == *"--avoid build-node-1 "* && "$line" == *"--avoid release-node-2 "* && "$line" == *"--avoid $STUB_ARCH_NODE "* ]] \
    && pass "no K2_RELEASE_VITEST_AVOID: the release-labelled nodes are still avoided, and K2_COMPUTE_AVOID's" || fail "nolist rc=$rc" "$line $(cat "$tmp/out-nolist")"
# Astra: what can't be enforced is refused, never sent without the avoids
# (fallback or not): a CLI with no --avoid, a workspace list that fails.
for cfg in "noavoid STUB_HELP_NOAVOID=1" "noavoidok STUB_HELP_NOAVOID=1 K2_RELEASE_VITEST_ALLOW_FALLBACK=1" \
           "wsfail STUB_WS_NODES_FAIL=1 K2_RELEASE_GATES_WORKSPACE=typo-ws" "wsfailok STUB_WS_NODES_FAIL=1 K2_RELEASE_GATES_WORKSPACE=typo-ws K2_RELEASE_VITEST_ALLOW_FALLBACK=1"; do
    # shellcheck disable=SC2086
    rc="$(gates_only $cfg)"; n="${cfg%% *}"
    [[ "$rc" != 0 && -z "$(grep '^RUN vitest' "$tmp/calls-$n" || true)" ]] && grep -q "can't keep the vitest shards off" "$tmp/out-$n" \
        && pass "$n: refused before a shard is sent" || fail "$n rc=$rc" "$(cat "$tmp/out-$n")"
done
rc="$(gates_only vpin K2_RELEASE_VITEST_NODE=k2n7-vin)"
[[ "$rc" = 0 && "$(runs vpin vitest)" != *"--any"* && "$(runs vpin vitest)" == *"--cpus 7"* && "$(runs vpin vitest)" == *"--maxWorkers=6"* \
    && "$(runs vpin vitest)" != *"--shard"* && -z "$(runs vpin vitest-1of4)" ]] \
    && pass "K2_RELEASE_VITEST_NODE pins the vitest gate to that node, one job" || fail "vitest pin rc=$rc" "$(runs vpin vitest)"
rc="$(gates_only vpin2 K2_RELEASE_VITEST_NODE=build-node-2 K2_RELEASE_VITEST_SHARDS=2)"
[[ "$rc" = 0 && "$(runs vpin2 vitest-2of2)" == *"compute run build-node-2 "* && "$(runs vpin2 vitest-2of2)" == *"--maxWorkers=6 --shard=2/2"* ]] \
    && pass "pinned and K2_RELEASE_VITEST_SHARDS=2: two shards on that node" || fail "vpin2 rc=$rc" "$(cat "$tmp/calls-vpin2")"
rc="$(gates_only one K2_RELEASE_VITEST_SHARDS=1)"
[[ "$rc" = 0 && "$(runs one vitest)" == *"--maxWorkers=3"* && "$(runs one vitest)" != *"--shard"* ]] \
    && pass "K2_RELEASE_VITEST_SHARDS=1: one vitest job, as before" || fail "one rc=$rc" "$(runs one vitest)"
rc="$(gates_only badshards K2_RELEASE_VITEST_SHARDS=0)"
[ "$rc" != 0 ] && grep -q "K2_RELEASE_VITEST_SHARDS must be 1 to 16" "$tmp/out-badshards" && ! grep -q '^RUN' "$tmp/calls-badshards" \
    && pass "a bad shard count refuses before anything is sent" || fail "badshards rc=$rc" "$(cat "$tmp/out-badshards")"
rc="$(gates_only list2 K2_RELEASE_GATES_LIST=vitest-2of4)"
[ "$rc" = 0 ] && [ "$(grep -c '^RUN' "$tmp/calls-list2")" = 1 ] && [ -n "$(runs list2 vitest-2of4)" ] \
    && pass "--gates-only K2_RELEASE_GATES_LIST=vitest-2of4: that shard alone" || fail "list2 rc=$rc" "$(cat "$tmp/calls-list2")"
rc="$(gates_only listv K2_RELEASE_GATES_LIST=vitest)"
[ "$rc" = 0 ] && [ "$(grep -c '^RUN vitest-' "$tmp/calls-listv")" = 4 ] && [ "$(grep -c '^RUN' "$tmp/calls-listv")" = 4 ] \
    && pass "--gates-only K2_RELEASE_GATES_LIST=vitest: all four shards" || fail "listv rc=$rc" "$(cat "$tmp/calls-listv")"
[[ "$(runs vpin vitest)" == *"bash scripts/ci/vitest.sh --minWorkers=1"* && "$(runs ok vitest-1of4)" == *"bash scripts/ci/vitest.sh --minWorkers=1"* \
    && "$(runs ok vitest-1of4)$(runs vpin vitest)" != *"bunx vitest"* ]] \
    && pass "the vitest gate runs scripts/ci/vitest.sh (failing test names at the end of its log)" || fail "vitest command" "$(runs ok vitest-1of4)"
[[ "$(runs ok cargo-linux)" == *"--os linux --arch x86_64"* && "$(runs ok cargo-linux)" == *"--needs rust@1.98.7,cmake@3,"* \
    && "$(runs ok cargo-linux)" == *"RUSTFLAGS='-D warnings' cargo check --workspace --all-targets"* \
    && "$(runs ok cargo-linux)" == *"--avoid k2-arch"* && "$(runs ok cargo-linux)" == *" --mem 32G "* ]] && pass "cargo-linux: a Linux x86 node, the pinned Rust, -D warnings, never k2-arch, 32 GB (the check peaks at 23.3 GB)" || fail "cargo-linux" "$(runs ok cargo-linux)"
[[ "$(runs ok cargo-macos)" == *"--needs rust@1.98.7,cmake@3"* && "$(runs ok cargo-macos)" == *"RUSTFLAGS='-D warnings' cargo check --workspace --all-targets"* \
    && "$(runs ok cargo-macos)" == *"k2_mac_build_env"* && "$(runs ok cargo-macos)" == *"--mem 12G --env CARGO_BUILD_JOBS=1 "* ]] && pass "cargo-macos: the pinned Rust, the mac build env, -D warnings, one crate at a time in 8 GB" || fail "cargo-macos" "$(runs ok cargo-macos)"
[[ "$(runs ok ratchet)" == *"bash scripts/ci/k2-node-mac-tests.sh check && bash scripts/ci/k2-daemon-mac-tests.sh check && python3 scripts/garden/zone-gate.py && python3 scripts/garden/zone-gate.py --area renderer && python3 scripts/garden/zone-gate.py --area builders && python3 scripts/garden/zone-gate.py --area k5 && bash scripts/garden/ratchet.sh"* ]] \
    && pass "ratchet: the two Mac test list checks, the zone gate for its three areas, then the ratchet, in one job" || fail "ratchet job's command" "$(runs ok ratchet)"
printf '%s\n' "$out" | grep -q "Tests  12255 passed | 2 skipped (12257)" && pass "vitest's line shows its test result" || fail "vitest result" "$out"
printf '%s\n' "$out" | grep -qE "Gates: 9 passed in [0-9]+m[0-9]{2}s wall-clock" && pass "a wall-clock summary (the four shards each count)" || fail "summary" "$out"

echo "the brand reaches every job (0.47.0 dry run: brand-k5 gates had built brand k2):"
grep -q "K2_BRAND_DIR" "$tmp/calls-ok" && fail "the default brand sends no K2_BRAND_DIR" "$(grep K2_BRAND_DIR "$tmp/calls-ok")" || pass "the default brand sends no K2_BRAND_DIR"
rc="$(gates_only brand K2_BRAND_DIR=brand/k5)"
[ "$rc" = 0 ] && pass "brand k5: exit 0" || fail "brand k5 rc=$rc" "$(cat "$tmp/out-brand")"
for g in cargo-linux cargo-macos $SHARDS typecheck-web vite-build-web ratchet; do
    [[ "$(runs brand "$g")" == *'export K2_BRAND_DIR=brand/k5; set -euo pipefail'* ]] && pass "brand k5: $g's command exports relative K2_BRAND_DIR=brand/k5 first" || fail "brand k5: $g" "$(runs brand "$g")"
done
[[ "$(runs brand cargo-linux)" == *"--cache k2-release-gate-linux-k5"* && "$(runs brand cargo-macos)" == *"--cache k2-release-gate-macos-k5"* ]] \
    && pass "brand k5: the cargo gates keep their own caches" || fail "brand k5 caches" "$(runs brand cargo-linux) $(runs brand cargo-macos)"
rc="$(gates_only brandabs "K2_BRAND_DIR=$co/brand/k5")"
[[ "$(runs brandabs cargo-linux)" == *'export K2_BRAND_DIR=brand/k5;'* ]] && pass "an absolute K2_BRAND_DIR inside the checkout goes as repo-relative" || fail "absolute brand dir" "$(runs brandabs cargo-linux) $(cat "$tmp/out-brandabs")"
rc="$(gates_only brandout K2_BRAND_DIR=/nonexistent/brand/k5)"
[ "$rc" != 0 ] && grep -q "outside this checkout" "$tmp/out-brandout" && pass "a K2_BRAND_DIR outside the checkout refuses" || fail "outside brand dir rc=$rc" "$(cat "$tmp/out-brandout")"
grep -qE "^k2 (compute run|compute nodes|compute get|compute logs|compute wait|compute --help)" "$tmp/calls-ok" && ! grep -qE "^k2 (msg|thread|release)" "$tmp/calls-ok" \
    && pass "only compute calls" || fail "other k2 calls" "$(cat "$tmp/calls-ok")"
! grep -qiE "release lock|Signing approval|Bumping version" "$tmp/out-ok" && pass "no lock, no signing approval, no bump" || fail "did more than the gates" "$out"

echo "a gate fails (one vitest shard, while the others still run):"
rc="$(gates_only vfail STUB_FAIL=vitest-2of4 STUB_ENDED=vitest-2of4 STUB_GATES_UNTIL="$tmp/never")"
out="$(cat "$tmp/out-vfail")"
[ "$rc" = 1 ] && pass "exit 1" || fail "vfail rc=$rc" "$out"
printf '%s\n' "$out" | grep -qE "^  ✗ vitest-2of4 +job vitest-2 .*exit 1" && pass "a fail line with the shard, its job id and exit" || fail "fail line" "$out"
printf '%s\n' "$out" | grep -q "FAILURE-SUMMARY-FOR-vitest-2of4" && pass "the job's --failures summary is printed" || fail "no failures summary" "$out"
printf '%s\n' "$out" | grep -q "1 failed | 12254 passed" && pass "its test result line is printed" || fail "no result line" "$out"
[ "$(grep -c '^k2 compute cancel ' "$tmp/calls-vfail")" = 8 ] && ! grep -q '^k2 compute cancel vitest-2' "$tmp/calls-vfail" \
    && printf '%s\n' "$out" | grep -q "cancelled 8 gate job(s) still open" \
    && pass "the other 8 jobs (3 shards and the rest) are cancelled at once" || fail "vfail cancel" "$(grep cancel "$tmp/calls-vfail")"
! printf '%s\n' "$out" | grep -q "Release gates passed" && pass "every shard must pass" || fail "passed with a failed shard" "$out"

echo "a compile or type error (no failing tests for --failures to list):"
rc="$(gates_only cfail STUB_FAIL=cargo-linux STUB_NO_FAILURES=1)"
out="$(cat "$tmp/out-cfail")"
[ "$rc" = 1 ] && printf '%s\n' "$out" | grep -q "its end; --failures lists none" && printf '%s\n' "$out" | grep -q "    error: could not compile" \
    && pass "the end of the job's log is printed instead" || fail "cfail rc=$rc" "$out"

echo "exit 0 but no result line is not trusted:"
rc="$(gates_only noline STUB_NOLINE=vitest-3of4)"
out="$(cat "$tmp/out-noline")"
[ "$rc" = 1 ] && printf '%s\n' "$out" | grep -qE "^  ✗ vitest-3of4 .*no test result line" && pass "exit 1, says why" || fail "noline rc=$rc" "$out"

echo "a node problem is not a gate failure:"
rc="$(gates_only infra STUB_INFRA=cargo-linux)"
out="$(cat "$tmp/out-infra")"
[ "$rc" = 1 ] && printf '%s\n' "$out" | grep -qE "^  ! cargo-linux +job cargo-li .*mem_cap.*node problem" && pass "--gates-only: exit 1, names the node problem" || fail "infra rc=$rc" "$out"

echo "compute unreachable:"
rc="$(gates_only down STUB_DOWN=1)"
out="$(cat "$tmp/out-down")"
[ "$rc" = 3 ] && printf '%s\n' "$out" | grep -q "K2 Compute is unreachable" && [ -z "$(grep '^RUN' "$tmp/calls-down" || true)" ] \
    && pass "--gates-only: exit 3, nothing sent" || fail "down rc=$rc" "$out"
rc="$(gates_only m4down STUB_M4_ONLINE=false)"
out="$(cat "$tmp/out-m4down")"
[ "$rc" = 3 ] && printf '%s\n' "$out" | grep -q "k2n1-m4" && pass "the pinned Mac node offline counts as unreachable" || fail "m4down rc=$rc" "$out"

echo "the node list: stdout alone is read, and what doesn't read is named:"
rc="$(gates_only bulletin STUB_BULLETIN=1)"
out="$(cat "$tmp/out-bulletin")"
[ "$rc" = 0 ] && ! printf '%s\n' "$out" | grep -q "K2 Compute is unreachable" && [ -n "$(grep '^RUN' "$tmp/calls-bulletin" || true)" ] \
    && pass "an unread-bulletin line on stderr: the list reads, the gates go to compute" || fail "bulletin rc=$rc" "$out"
rc="$(gates_only junk STUB_NODES_JUNK=1)"
out="$(cat "$tmp/out-junk")"
[ "$rc" = 3 ] && printf '%s\n' "$out" | grep -qF "the node list from k2 compute nodes --json does not read as JSON (JSONDecodeError: Extra data: line 2 column 1" \
    && printf '%s\n' "$out" | grep -qF "near: " && printf '%s\n' "$out" | grep -qF "a hint line after the JSON" \
    && pass "extra text on stdout: unreachable, naming the parse error and the text near it" || fail "junk rc=$rc" "$out"

echo "the lib in a release (sourced, as release.sh Step 0.5 uses it):"
lib_run() { # <name> <script> [env…]
    local name="$1" script="$2"; shift 2
    export STUB_CALLS="$tmp/calls-$name"
    : > "$STUB_CALLS"
    local rc=0
    (cd "$co" && env PATH="$tmp/bin:$PATH" "$@" bash -c "set -euo pipefail; source scripts/lib/rust-pin.sh; source scripts/lib/compute-tier.sh; source scripts/lib/linux-gate-spec.sh; source scripts/lib/release-gates.sh; $script") > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
rc="$(lib_run rel 'k2rg_begin "$(git rev-parse HEAD)" release; k2rg_submit_all; k2rg_wait_all; echo "INFRA=[$K2RG_INFRA] LINUX=$K2RG_LINUX_OK"')"
out="$(cat "$tmp/out-rel")"
[ "$rc" = 0 ] && [ -z "$(runs rel cargo-macos)" ] && printf '%s\n' "$out" | grep -q "LINUX=1" \
    && pass "release: the mac check stays on this Mac by default; Linux gate recorded as run" || fail "release default" "rc=$rc $out"
rc="$(lib_run relinfra 'k2rg_begin "$(git rev-parse HEAD)" release; k2rg_submit_all; rc=0; k2rg_wait_all || rc=$?; echo "RC=$rc INFRA=[$K2RG_INFRA]"' STUB_INFRA=typecheck-web)"
out="$(cat "$tmp/out-relinfra")"
printf '%s\n' "$out" | grep -q "RC=0 INFRA=\[typecheck-web\]" && pass "release: a node problem leaves the gate to run here (K2RG_INFRA)" || fail "relinfra" "$out"
rc="$(lib_run reldirty 'printf x > untracked.txt; k2rg_begin "$(git rev-parse HEAD)" release; k2rg_submit_all; rm -f untracked.txt')"
[ "$(grep -c '^RUN .* --dirty' "$tmp/calls-reldirty")" = 8 ] && pass "release: a dirty checkout ships --dirty on every job" || fail "reldirty" "$(cat "$tmp/calls-reldirty")"
rc="$(lib_run relmac 'k2rg_begin "$(git rev-parse HEAD)" release; k2rg_submit_all' K2_RELEASE_MAC_CHECK=compute)"
[ -n "$(runs relmac cargo-macos)" ] && pass "K2_RELEASE_MAC_CHECK=compute sends the mac check too" || fail "relmac" "$(cat "$tmp/calls-relmac")"
rc="$(lib_run cancel 'k2rg_begin "$(git rev-parse HEAD)" release; k2rg_submit_all; k2rg_cancel_open')"
[ "$(grep -c '^k2 compute cancel .* --force' "$tmp/calls-cancel")" = 8 ] && pass "k2rg_cancel_open cancels every open gate job" || fail "cancel" "$(cat "$tmp/calls-cancel")"

# In a release too: no free granted node outside K2_RELEASE_VITEST_AVOID stops
# k2rg_submit_all before a job is sent (release.sh then says so); with
# K2_RELEASE_VITEST_ALLOW_FALLBACK=1 the shards go, keeping K2_COMPUTE_AVOID's.
rc="$(lib_run relnospare 'k2rg_begin "$(git rev-parse HEAD)" release; rc=0; k2rg_submit_all || rc=$?; echo "SUBMIT=$rc"' STUB_NO_SPARE=1 K2_RELEASE_VITEST_AVOID=build-node-1,tenant-box)"
grep -q "SUBMIT=2" "$tmp/out-relnospare" && [ -z "$(grep '^RUN' "$tmp/calls-relnospare" || true)" ] \
    && grep -q "K2_RELEASE_VITEST_ALLOW_FALLBACK=1" "$tmp/out-relnospare" \
    && pass "release: no free granted node outside the list refuses before any job is sent" || fail "relnospare" "$(cat "$tmp/out-relnospare")"
rc="$(lib_run relnospareok 'k2rg_begin "$(git rev-parse HEAD)" release; rc=0; k2rg_submit_all || rc=$?; echo "SUBMIT=$rc"' STUB_NO_SPARE=1 K2_RELEASE_VITEST_AVOID=build-node-1,tenant-box K2_RELEASE_VITEST_ALLOW_FALLBACK=1)"
grep -q "SUBMIT=0" "$tmp/out-relnospareok" && [[ "$(runs relnospareok vitest-1of4)" == *"--avoid $STUB_ARCH_NODE "* ]] \
    && grep -q "WARNING: no granted Linux x86 node" "$tmp/out-relnospareok" \
    && pass "release: K2_RELEASE_VITEST_ALLOW_FALLBACK=1 sends the shards, K2_COMPUTE_AVOID kept, with a warning" || fail "relnospareok" "$(cat "$tmp/out-relnospareok")"

echo "the ratchet gate here (k2rg_local ratchet), with stub scripts that record their run:"
mkdir -p "$co/scripts/ci" "$co/scripts/garden"
for f in ci/k2-node-mac-tests.sh ci/k2-daemon-mac-tests.sh garden/ratchet.sh; do
    printf '#!/usr/bin/env bash\necho "RAN %s $*" >> "$STUB_CALLS"\ncase ",${STUB_BREAK:-}," in *,%s,*) echo "%s: broken" >&2; exit 1 ;; esac\n[ %s = garden/ratchet.sh ] && echo "ratchet: ok."\nexit 0\n' "$f" "$f" "$f" "$f" > "$co/scripts/$f"
done
# The zone gate is run with python3, so its stub is Python.
cat > "$co/scripts/garden/zone-gate.py" <<'PY'
import os, sys
me = "garden/zone-gate.py"
with open(os.environ["STUB_CALLS"], "a") as f:
    f.write("RAN %s %s\n" % (me, " ".join(sys.argv[1:])))
# STUB_BREAK names the gate, or the gate with one area (garden/zone-gate.py:renderer).
area = sys.argv[sys.argv.index("--area") + 1] if "--area" in sys.argv else "rust"
broken = os.environ.get("STUB_BREAK", "").split(",")
if me in broken or me + ":" + area in broken:
    sys.exit(me + " " + area + ": broken")
PY
ran() { grep '^RAN ' "$tmp/calls-$1" | cut -d' ' -f2- | tr '\n' '|' || true; }
rc="$(lib_run loc-ok 'k2rg_local ratchet')"
[ "$rc" = 0 ] && [ "$(ran loc-ok)" = "ci/k2-node-mac-tests.sh check|ci/k2-daemon-mac-tests.sh check|garden/zone-gate.py |garden/zone-gate.py --area renderer|garden/zone-gate.py --area builders|garden/zone-gate.py --area k5|garden/ratchet.sh |" ] && grep -q '^ratchet: ok\.$' "$tmp/out-loc-ok" \
    && pass "all seven run, in order: the lists with 'check', the zone gate once per area" || fail "loc-ok rc=$rc ran=$(ran loc-ok)" "$(cat "$tmp/out-loc-ok")"
for broken in ci/k2-node-mac-tests.sh ci/k2-daemon-mac-tests.sh garden/zone-gate.py:rust garden/zone-gate.py:renderer garden/zone-gate.py:builders; do
    # Called the way a caller with a fallback would: set -e is off inside.
    rc="$(lib_run loc-bad 'rc=0; k2rg_local ratchet || rc=$?; exit "$rc"' STUB_BREAK="$broken")"
    [ "$rc" = 1 ] && ! grep -q 'RAN garden/ratchet.sh' "$tmp/calls-loc-bad" && ! grep -q '^ratchet: ok' "$tmp/out-loc-bad" \
        && pass "a failing check ($broken) fails the gate before the ratchet, even under ||" || fail "loc-bad $broken rc=$rc ran=$(ran loc-bad)" "$(cat "$tmp/out-loc-bad")"
done
rc="$(lib_run loc-rat 'rc=0; k2rg_local ratchet || rc=$?; exit "$rc"' STUB_BREAK=garden/ratchet.sh)"
[ "$rc" = 1 ] && pass "a failing ratchet still fails the gate" || fail "loc-rat rc=$rc" "$(cat "$tmp/out-loc-rat")"

echo "release.sh Step 0.5 as written (k2rg_local stubbed: it records the gates run here):"
# The submit block, the background wait's functions (Step 0.5 starts the
# watcher, Step 3.9 collects it) and Step 0.5 itself.
{
    awk '/^# ── Step 0\.5 \(submit\):/{on=1} /^else$/{if (on) exit} on{print}' "$ROOT/scripts/release.sh"
    awk '/^# ── Step 0\.5.s gate jobs, waited on in the background/{on=1} /^# EXIT trap:/{exit} on{print}' "$ROOT/scripts/release.sh"
    awk '/^echo "Step 0\.5: Pre-flight gates/{on=1} /^# ── Step 0\.6/{exit} on{print}' "$ROOT/scripts/release.sh"
} > "$tmp/step05.sh"
grep -q k2rg_submit_all "$tmp/step05.sh" && grep -q k2rg_wait_all "$tmp/step05.sh" && grep -q '^k2_gates_bg_collect() {' "$tmp/step05.sh" \
    && grep -q '^    k2_gates_bg_start || exit 1$' "$tmp/step05.sh" \
    && pass "found the Step 0.5 submit + background wait blocks" || fail "no Step 0.5 block" "$(head -3 "$tmp/step05.sh")"
# Runs Step 0.5 as written, then (as Step 3.9 does) collects the watcher.
# Prints OVERLAP=yes|no (Step 0.5 returned with the jobs still running and
# the Windows signing held), LINUX_OK=… and, at exit, HOLD=<the hold file's
# content, or gone>. STUB_GATES_UNTIL keeps the jobs running until the
# harness touches it, after Step 0.5 has returned.
step_run() { # <name> [env…]; echoes rc
    local name="$1"; shift
    export STUB_CALLS="$tmp/calls-$name"
    : > "$STUB_CALLS"
    printf '%s\n' "$STUB_CALLS" > "$tmp/stub-calls-path"
    local rc=0
    (cd "$co" && env PATH="$tmp/bin:$PATH" PROJECT_DIR="$co" "$@" bash -c 'set -euo pipefail
        source scripts/lib/rust-pin.sh; source scripts/lib/compute-tier.sh; source scripts/lib/linux-gate-spec.sh; source scripts/lib/release-gates.sh
        source scripts/lib/release-timer.sh; source scripts/lib/release-dry.sh
        # The memory of this Mac, as the test says: default 64 GiB.
        _k2rg_mem_bytes() { echo "${STUB_MEM_BYTES:-68719476736}"; }
        k2rg_local() { echo "LOCAL $1" >> "$STUB_CALLS"
            echo "LOCALAT $1 $(pwd -P) $(git rev-parse HEAD) dirty=$(git status --porcelain --untracked-files=no | wc -l | tr -d " ") brand=${K2_BRAND_DIR:-none} target=${CARGO_TARGET_DIR:-none} jobs=${CARGO_BUILD_JOBS:-none} untracked=$(test -f notes-untracked.txt && echo yes || echo no)" >> "$STUB_CALLS"
            if [ "$1" = cargo-macos ]; then
                [ -z "${STUB_MAC_UNTIL:-}" ] || while [ ! -e "$STUB_MAC_UNTIL" ]; do sleep 0.1; done
                [ "${STUB_MAC_FAIL:-0}" != 1 ] || { echo "error[E0308]: mismatched types (stub)"; return 101; }
                echo "    Finished \`dev\` profile [unoptimized + debuginfo] target(s) in 1.00s"
                return 0
            fi
            [ "${STUB_LOCAL_FAIL:-0}" != 1 ]; }
        on_exit() { echo "HOLD=$(cat "${K2_WIN_SIGN_HOLD:-/nonexistent}" 2>/dev/null || echo gone)"; }
        trap on_exit EXIT
        source "$1"
        if [ -n "$K2RG_MAC_BG_PID" ] && kill -0 "$K2RG_MAC_BG_PID" 2>/dev/null && [ ! -e "$K2RG_MAC_BG_DIR/rc" ]; then
            echo "MACBG=running"
        fi
        if [ -n "${STUB_MAC_UNTIL:-}" ]; then touch "$STUB_MAC_UNTIL"; fi
        if [ -n "$K2_GATES_BG_PID" ]; then
            if kill -0 "$K2_GATES_BG_PID" 2>/dev/null && [ ! -e "$K2RG_STATE/wait.rc" ] && [ "$(cat "$K2_WIN_SIGN_HOLD")" = pending ]; then
                echo "OVERLAP=yes"
            else
                echo "OVERLAP=no"
            fi
            if [ -n "${STUB_GATES_UNTIL:-}" ]; then touch "$STUB_GATES_UNTIL"; fi
            k2_gates_bg_collect
        fi
        echo "LINUX_OK=$K2RG_LINUX_OK"' _ "$tmp/step05.sh") > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
locals() { grep '^LOCAL ' "$tmp/calls-$1" | cut -d' ' -f2 | tr '\n' ' ' | sed 's/ $//' || true; }
rc="$(step_run s-ok)"
[ "$rc" = 0 ] && [ "$(locals s-ok)" = "cargo-macos" ] && grep -q "LINUX_OK=1" "$tmp/out-s-ok" && grep -q "Pre-flight gates passed." "$tmp/out-s-ok" \
    && pass "compute: 5 jobs, the mac check here, Step 0.6 told the Linux gate ran" || fail "s-ok rc=$rc locals=$(locals s-ok)" "$(cat "$tmp/out-s-ok")"
[ "$(grep -c '^NAMES required=1$' "$tmp/calls-s-ok")" = 1 ] && [ "$(grep -c '^NAMES' "$tmp/calls-s-ok")" = 1 ] \
    && pass "the private-names gate runs once, with its list required" || fail "s-ok names" "$(grep '^NAMES' "$tmp/calls-s-ok" || echo 'no private-names gate call')"
[ "$(grep -c '^VERBS required=1$' "$tmp/calls-s-ok")" = 1 ] && [ "$(grep -c '^VERBS' "$tmp/calls-s-ok")" = 1 ] \
    && pass "the verb-list gate runs once, with its list required" || fail "s-ok verbs" "$(grep '^VERBS' "$tmp/calls-s-ok" || echo 'no verb-list gate call')"
rc="$(step_run s-verbs STUB_VERBS_FAIL=1)"
[ "$rc" = 1 ] && grep -q "FATAL: the verb-list gate failed" "$tmp/out-s-verbs" && ! grep -q '^RUN' "$tmp/calls-s-verbs" && [ -z "$(locals s-verbs)" ] \
    && pass "a missing verb list stops the release before any gate job" || fail "s-verbs rc=$rc locals=$(locals s-verbs)" "$(cat "$tmp/out-s-verbs")"
[ "$(grep -c '^WORDING$' "$tmp/calls-s-ok")" = 1 ] \
    && pass "the trust dialog wording gate runs once, here" || fail "s-ok wording" "$(cat "$tmp/calls-s-ok")"
rc="$(step_run s-wording STUB_WORDING_FAIL=1)"
[ "$rc" = 1 ] && grep -q "FATAL: the trust dialog wording gate failed" "$tmp/out-s-wording" && ! grep -q '^RUN' "$tmp/calls-s-wording" && [ -z "$(locals s-wording)" ] \
    && pass "a reworded trust dialog stops the release before any gate job" || fail "s-wording rc=$rc locals=$(locals s-wording)" "$(cat "$tmp/out-s-wording")"
[ "$(grep '^TOOLING' "$tmp/calls-s-ok" | cut -d' ' -f2 | tr '\n' ' ')" = "release-compute-mode updater-signing " ] \
    && grep -q '^    updater-signing: 2 passed, 0 failed$' "$tmp/out-s-ok" \
    && pass "the release tooling tests run once each, here, in order, their summary line shown" || fail "s-ok tooling" "$(cat "$tmp/calls-s-ok")"
# Only the allowlist reaches them (bash adds PWD, OLDPWD, SHLVL and _): not
# the release's settings (K2RN_BRAND_ID=k5 turned 20 rows red), its signing
# variables or its tokens.
tooling_extra() { # <run>: the variable names a tooling stub saw beyond the allowlist
    python3 -I - "$tmp/calls-$1" <<'PY'
import sys
ok = {"HOME", "PATH", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE", "USER", "LOGNAME", "SHELL", "PWD", "OLDPWD", "SHLVL", "_"}
seen = set()
for line in open(sys.argv[1]):
    if line.startswith("TOOLING "):
        seen.update(line.split(" env=", 1)[1].split())
print(" ".join(sorted(seen - ok)))
PY
}
rc="$(step_run s-leak K2_SIGNER=k2sign K2SO_PORT=1 K5_HOME=/nowhere K2RN_BRAND_ID=k5 K2SIGN_POLICY=/nowhere K2SA_HELPER=/nowhere K2RG_STATE=/nowhere \
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD=x GH_TOKEN=x GITHUB_TOKEN=x APPLE_ID=x APPLE_PASSWORD=x STUB_LEAK_CANARY=1)"
[ "$rc" = 0 ] && [ "$(grep -c '^TOOLING ' "$tmp/calls-s-leak")" = 2 ] && [ -z "$(tooling_extra s-leak)" ] \
    && grep -qE '^TOOLING release-compute-mode env=(.* )?HOME ' "$tmp/calls-s-leak" && grep -qE '^TOOLING release-compute-mode env=(.* )?PATH ' "$tmp/calls-s-leak" \
    && pass "the tooling tests get only HOME, PATH, TMPDIR, the locale, USER, LOGNAME and SHELL (no K2RN_, K2SIGN_, APPLE_, token or other variable)" \
    || fail "s-leak rc=$rc" "beyond the allowlist: $(tooling_extra s-leak) $(grep '^TOOLING' "$tmp/calls-s-leak" || cat "$tmp/out-s-leak")"
# A resume from Step 5, 6 or 7 doesn't run them again: the one call sits
# right under release.sh's RESUME_STEP -lt 5 check (the harness can't run a
# resume: Step 0.5's later part waits on gate jobs a resume never sends).
python3 -I - "$ROOT/scripts/release.sh" <<'PY' && pass "the tooling tests run on a fresh run only (one call, under RESUME_STEP -lt 5)" || fail "tooling resume" "see above"
import sys
s = open(sys.argv[1]).read()
call = "k2_release_tooling_tests || exit 1\n"
assert s.count(call) == 1, f"{s.count(call)} calls"
guard = 'if [ "${RESUME_STEP:-0}" -lt 5 ]; then\n'
i = s.index(call)
assert s[i - len(guard):i] == guard, "the call isn't the first line under a resume check"
PY
touch "$tmp/tooling-fail-release-compute-mode"
rc="$(step_run s-tooling)"
rm -f "$tmp/tooling-fail-release-compute-mode"
[ "$rc" = 1 ] && grep -q "FATAL: the release tooling test tests/packaging/release-compute-mode.sh failed" "$tmp/out-s-tooling" \
    && grep -q "FAIL: a release-compute-mode row (stub)" "$tmp/out-s-tooling" \
    && ! grep -q '^TOOLING updater-signing' "$tmp/calls-s-tooling" && ! grep -q '^RUN' "$tmp/calls-s-tooling" && [ -z "$(locals s-tooling)" ] \
    && pass "a red release tooling test stops the release, named with its FAIL lines, before any gate job" || fail "s-tooling rc=$rc locals=$(locals s-tooling)" "$(cat "$tmp/out-s-tooling")"
touch "$tmp/tooling-fail-updater-signing"
rc="$(step_run s-tooling2)"
rm -f "$tmp/tooling-fail-updater-signing"
[ "$rc" = 1 ] && grep -q "FATAL: the release tooling test tests/packaging/updater-signing.sh failed" "$tmp/out-s-tooling2" && ! grep -q '^RUN' "$tmp/calls-s-tooling2" \
    && pass "so does a red updater-signing test" || fail "s-tooling2 rc=$rc" "$(cat "$tmp/out-s-tooling2")"
rc="$(step_run s-names STUB_NAMES_FAIL=1)"
[ "$rc" = 1 ] && grep -q "FATAL: the private-names gate failed" "$tmp/out-s-names" && ! grep -q '^RUN' "$tmp/calls-s-names" && [ -z "$(locals s-names)" ] \
    && pass "a private name stops the release before any gate job" || fail "s-names rc=$rc locals=$(locals s-names)" "$(cat "$tmp/out-s-names")"
rc="$(step_run s-dry K2_RELEASE_DRY=1 STUB_NAMES_FAIL=1)"
grep -q "\[dry\] would: K2_PRIVATE_NAMES_REQUIRED=1 bash scripts/private-docs-gate.sh" "$tmp/out-s-dry" && ! grep -q '^NAMES' "$tmp/calls-s-dry" \
    && pass "a dry run prints the private-names command instead of running it" || fail "s-dry rc=$rc" "$(cat "$tmp/out-s-dry")"
grep -q "\[dry\] would: K2_VERB_LIST_REQUIRED=1 bash scripts/permission-cards/verb-list-gate.sh" "$tmp/out-s-dry" && ! grep -q '^VERBS' "$tmp/calls-s-dry" \
    && pass "a dry run prints the verb-list command instead of running it" || fail "s-dry verbs rc=$rc" "$(cat "$tmp/out-s-dry")"
grep -q "\[dry\] would: bash scripts/ci/trust-dialog-wording.sh" "$tmp/out-s-dry" && ! grep -q '^WORDING' "$tmp/calls-s-dry" \
    && pass "a dry run prints the wording command instead of running it" || fail "s-dry wording rc=$rc" "$(cat "$tmp/out-s-dry")"
grep -q "\[dry\] would: bash tests/packaging/release-compute-mode.sh" "$tmp/out-s-dry" && grep -q "\[dry\] would: bash tests/packaging/updater-signing.sh" "$tmp/out-s-dry" \
    && ! grep -q '^TOOLING' "$tmp/calls-s-dry" \
    && pass "a dry run prints the tooling test commands instead of running them" || fail "s-dry tooling rc=$rc" "$(cat "$tmp/out-s-dry")"
rc="$(step_run s-down STUB_DOWN=1)"
[ "$rc" = 0 ] && [ "$(locals s-down)" = "ratchet cargo-macos typecheck-web vitest vite-build-web" ] && ! grep -q '^RUN' "$tmp/calls-s-down" \
    && grep -q "K2 Compute is unreachable" "$tmp/out-s-down" && grep -q "LINUX_OK=0" "$tmp/out-s-down" \
    && pass "unreachable: says so, the old local gates, Step 0.6 runs its own job" || fail "s-down rc=$rc locals=$(locals s-down)" "$(cat "$tmp/out-s-down")"
rc="$(step_run s-refuse STUB_REFUSE=vitest-3of4)"
[ "$rc" = 0 ] && [ "$(locals s-refuse)" = "ratchet cargo-macos typecheck-web vitest vite-build-web" ] && grep -q "refused a gate job" "$tmp/out-s-refuse" \
    && [ "$(grep -c '^k2 compute cancel' "$tmp/calls-s-refuse")" = 7 ] && grep -q "LINUX_OK=0" "$tmp/out-s-refuse" \
    && ! grep -q "in the background" "$tmp/out-s-refuse" \
    && pass "a refused job: the sent ones cancelled, the old local gates" || fail "s-refuse rc=$rc locals=$(locals s-refuse)" "$(cat "$tmp/out-s-refuse" "$tmp/calls-s-refuse")"
# 0.47.6 (NEON P1-6): no free granted node outside K2_RELEASE_VITEST_AVOID
# stops the release (exit 1, nothing sent, nothing run here), never the
# old local gates; with K2_RELEASE_VITEST_ALLOW_FALLBACK=1 it goes on.
rc="$(step_run s-noplace STUB_NO_SPARE=1 K2_RELEASE_VITEST_AVOID=build-node-1,tenant-box)"
[ "$rc" = 1 ] && [ -z "$(locals s-noplace)" ] && ! grep -q '^RUN' "$tmp/calls-s-noplace" \
    && grep -q "K2_RELEASE_VITEST_ALLOW_FALLBACK=1" "$tmp/out-s-noplace" && ! grep -q "running the gates here" "$tmp/out-s-noplace" \
    && pass "release: no free granted node for the shards stops the release, never the local gates" || fail "s-noplace rc=$rc locals=$(locals s-noplace)" "$(cat "$tmp/out-s-noplace")"
rc="$(step_run s-noplaceok STUB_NO_SPARE=1 K2_RELEASE_VITEST_AVOID=build-node-1,tenant-box K2_RELEASE_VITEST_ALLOW_FALLBACK=1)"
[ "$rc" = 0 ] && [ "$(locals s-noplaceok)" = "cargo-macos" ] && [ -n "$(runs s-noplaceok vitest-1of4)" ] \
    && pass "release: K2_RELEASE_VITEST_ALLOW_FALLBACK=1 sends the shards" || fail "s-noplaceok rc=$rc locals=$(locals s-noplaceok)" "$(cat "$tmp/out-s-noplaceok")"
rc="$(step_run s-infra STUB_INFRA=cargo-linux)"
[ "$rc" = 0 ] && [ "$(locals s-infra)" = "cargo-macos cargo-linux" ] && grep -q "LINUX_OK=1" "$tmp/out-s-infra" \
    && pass "a node problem: that gate runs here" || fail "s-infra rc=$rc locals=$(locals s-infra)" "$(cat "$tmp/out-s-infra")"
# Step 3.9's reruns (a node problem) run at the gates' commit in a clean
# worktree: by then this checkout is bumped and branded (here: a tracked
# file changed after the gates were sent), and Step 3.6 holds its target/.
printf '# changed after the gates were sent (Step 1 / Step 2)\n' >> "$co/rust-toolchain.toml"
printf '#!/usr/bin/env bash\necho "BUN $* in $(pwd -P)" >> "$STUB_CALLS"\n' > "$tmp/bin/bun"; chmod +x "$tmp/bin/bun"
rc="$(step_run s-clean STUB_INFRA=vitest-2of4,cargo-linux K2_BRAND_DIR=brand/k5)"
coP="$(cd "$co" && pwd -P)"
wt_vitest="$(grep '^LOCALAT vitest-2of4 ' "$tmp/calls-s-clean" | cut -d' ' -f3 || true)"
[ "$rc" = 0 ] && [ -n "$wt_vitest" ] && [ "$wt_vitest" != "$coP" ] \
    && grep -qx "LOCALAT vitest-2of4 $wt_vitest $SHA dirty=0 brand=brand/k5 target=$wt_vitest/target jobs=none untracked=no" "$tmp/calls-s-clean" \
    && grep -qx "LOCALAT cargo-linux $wt_vitest $SHA dirty=0 brand=brand/k5 target=$wt_vitest/target jobs=none untracked=no" "$tmp/calls-s-clean" \
    && grep -qx "BUN install --frozen-lockfile in $wt_vitest" "$tmp/calls-s-clean" \
    && pass "a rerun here (a vitest shard, cargo-linux) runs at the gates' commit in a clean worktree: its brand dir, its own target/, bun install" \
    || fail "s-clean rc=$rc" "$(grep -E '^(LOCAL|BUN)' "$tmp/calls-s-clean"; tail -5 "$tmp/out-s-clean")"
[ "$(git -C "$co" worktree list | grep -vc '/target/release-mac-check/checkout ')" = 1 ] && [ ! -e "$wt_vitest" ] && [ -n "$(git -C "$co" status --porcelain --untracked-files=no)" ] \
    && pass "the clean worktree is removed after Step 3.9; the release checkout is left as it was" \
    || fail "s-clean worktree" "$(git -C "$co" worktree list)"
git -C "$co" checkout -q -- rust-toolchain.toml
rm -f "$tmp/bin/bun"
rc="$(step_run s-fail STUB_FAIL=typecheck-web)"
[ "$rc" = 1 ] && grep -q "FATAL: a pre-flight gate failed" "$tmp/out-s-fail" && [ "$(locals s-fail)" = "cargo-macos" ] \
    && grep -q "✗ typecheck-web" "$tmp/out-s-fail" && grep -q "FAILURE-SUMMARY-FOR-typecheck-web" "$tmp/out-s-fail" \
    && pass "a failed gate stops the release with its ✗ line and log, no local rerun" || fail "s-fail rc=$rc" "$(cat "$tmp/out-s-fail")"
grep -qx "HOLD=failed" "$tmp/out-s-fail" && ! grep -q "LINUX_OK=" "$tmp/out-s-fail" \
    && pass "a failed gate refuses the Windows signing (hold: failed); nothing after the collect runs" || fail "s-fail hold" "$(cat "$tmp/out-s-fail")"
rc="$(step_run s-overlap STUB_GATES_UNTIL="$tmp/gates-end")"
[ "$rc" = 0 ] && grep -qx "OVERLAP=yes" "$tmp/out-s-overlap" && grep -q "LINUX_OK=1" "$tmp/out-s-overlap" \
    && grep -q "Pre-flight gates passed." "$tmp/out-s-overlap" && grep -qx "HOLD=gone" "$tmp/out-s-overlap" \
    && pass "Step 0.5 returns with the jobs still running and Windows signing held; collected later, the hold goes" || fail "s-overlap rc=$rc" "$(cat "$tmp/out-s-overlap")"
grep -qx "HOLD=gone" "$tmp/out-s-ok" && pass "all gates passed: the Windows signing hold goes" || fail "s-ok hold" "$(cat "$tmp/out-s-ok")"
grep -qx "HOLD=gone" "$tmp/out-s-infra" && pass "a node problem: the hold goes once that gate passed here" || fail "s-infra hold" "$(cat "$tmp/out-s-infra")"
rc="$(step_run s-infra-fail STUB_INFRA=cargo-linux STUB_LOCAL_FAIL=1)"
[ "$rc" != 0 ] && grep -qx "HOLD=pending" "$tmp/out-s-infra-fail" && ! grep -q "Pre-flight gates passed." "$tmp/out-s-infra-fail" \
    && pass "a node problem whose rerun here fails: the run stops, Windows signing still held" || fail "s-infra-fail rc=$rc" "$(cat "$tmp/out-s-infra-fail")"
rc="$(step_run s-local K2_RELEASE_GATES=local)"
[ "$rc" = 0 ] && [ "$(locals s-local)" = "ratchet cargo-macos typecheck-web vitest vite-build-web" ] && ! grep -q '^k2 ' "$tmp/calls-s-local" \
    && pass "K2_RELEASE_GATES=local: the old path, no k2 call" || fail "s-local rc=$rc" "$(cat "$tmp/out-s-local")"

echo "the release's macOS check here, in the background (0.47.6):"
coP="$(cd "$co" && pwd -P)"
mwt="$coP/target/release-mac-check/checkout"
mck="$coP/target/release-mac-check"
# By now earlier runs have warmed it (a passed check marks the pin's dir).
[ -f "$mck/rust-1.98.7/.warm" ] && pass "a passed check marks its Rust pin's target dir warm" || fail "warm marker" "$(ls -la "$mck" "$mck/rust-1.98.7" 2>&1)"
# Cold (a new pin, or the first run): joined at Step 0.5, before the bump
# and the build, whatever the memory; cargo's own job count; another pin's
# target dir is removed.
mkdir -p "$mck/rust-1.0.0/target"; : > "$mck/rust-1.0.0/.warm"
rm -f "$mck/rust-1.98.7/.warm"
rc="$(step_run m-cold)"
[ "$rc" = 0 ] && grep -q "joined at Step 0.5" "$tmp/out-m-cold" && ! grep -qx "MACBG=running" "$tmp/out-m-cold" \
    && grep -qx "LOCALAT cargo-macos $coP/target/release-mac-check/checkout $SHA dirty=0 brand=none target=$mck/rust-1.98.7/target jobs=none untracked=no" "$tmp/calls-m-cold" \
    && [ "$(grep -n "✓ cargo-macos     here, in the background" "$tmp/out-m-cold" | cut -d: -f1)" -lt "$(grep -n "The gate jobs run on while Steps 1" "$tmp/out-m-cold" | cut -d: -f1)" ] \
    && pass "cold: collected at Step 0.5 (before the bump, the submits and the build), cargo's own jobs" || fail "m-cold rc=$rc" "$(cat "$tmp/out-m-cold"; grep LOCALAT "$tmp/calls-m-cold")"
[ ! -e "$mck/rust-1.0.0" ] && [ -f "$mck/rust-1.98.7/.warm" ] && pass "another pin's target dir is removed; this pin's is warm after the run" || fail "prune" "$(ls "$mck")"
# Warm, under 24 GiB: still joined at Step 0.5 (it never builds beside Step 2 there).
rc="$(step_run m-small STUB_MEM_BYTES=17179869184)"
[ "$rc" = 0 ] && grep -q "joined at Step 0.5" "$tmp/out-m-small" && grep -q "jobs=none" "$tmp/calls-m-small" \
    && pass "16 GiB: joined at Step 0.5, never beside Step 2's build" || fail "m-small rc=$rc" "$(cat "$tmp/out-m-small")"
# Warm, 24 GiB and more: beside Step 2, one crate at a time.
rc="$(step_run m-big STUB_MEM_BYTES=25769803776)"
[ "$rc" = 0 ] && grep -q "CARGO_BUILD_JOBS=1; joined at Step 3.9" "$tmp/out-m-big" && grep -q "jobs=1 " "$tmp/calls-m-big" \
    && pass "24 GiB: beside Step 2 with CARGO_BUILD_JOBS=1, joined at Step 3.9" || fail "m-big rc=$rc" "$(cat "$tmp/out-m-big")"
rc="$(step_run m-join K2_RELEASE_MAC_CHECK_JOIN=0.5)"
[ "$rc" = 0 ] && grep -q "joined at Step 0.5" "$tmp/out-m-join" && pass "K2_RELEASE_MAC_CHECK_JOIN=0.5 wins" || fail "m-join rc=$rc" "$(cat "$tmp/out-m-join")"
# A failure seen at Step 0.5 (it failed while the approval waited) stops the
# run there, before the bump.
rc="$(step_run m-early STUB_MAC_FAIL=1 STUB_MEM_BYTES=17179869184)"
[ "$rc" = 1 ] && grep -q "FATAL: the macOS cargo check failed (above)" "$tmp/out-m-early" && ! grep -q "The gate jobs run on while Steps 1" "$tmp/out-m-early" \
    && pass "a failed check is collected at Step 0.5: FATAL before the watcher, the bump and the build" || fail "m-early rc=$rc" "$(cat "$tmp/out-m-early")"
rc="$(step_run m-overlap STUB_MAC_UNTIL="$tmp/mac-end")"
[ "$rc" = 0 ] && grep -qx "MACBG=running" "$tmp/out-m-overlap" && grep -q "running here in the background since before the approval" "$tmp/out-m-overlap" \
    && grep -q "✓ cargo-macos     here, in the background" "$tmp/out-m-overlap" && grep -q "Pre-flight gates passed." "$tmp/out-m-overlap" \
    && pass "Step 0.5 returns while the macOS check still runs; Step 3.9 collects it" || fail "m-overlap rc=$rc" "$(cat "$tmp/out-m-overlap")"
before_line() { local a b; a="$(grep -nF -- "$2" "$tmp/out-$1" | head -1 | cut -d: -f1)"; b="$(grep -nF -- "$3" "$tmp/out-$1" | head -1 | cut -d: -f1)"; [ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ]; }
before_line m-overlap "cargo-macos     here, in the background (pid" "Step 0.5: Pre-flight gates" \
    && pass "it starts in the submit block (before the approval), after the gate jobs" || fail "m-overlap order" "$(cat "$tmp/out-m-overlap")"
grep -qx "LOCALAT cargo-macos $mwt $SHA dirty=0 brand=none target=$coP/target/release-mac-check/rust-1.98.7/target jobs=1 untracked=no" "$tmp/calls-m-overlap" \
    && grep -qx "FRPC src=/usr/bin/true in $mwt" "$tmp/calls-m-overlap" \
    && pass "in its own checkout at the gates' commit, its own target dir, a stand-in frpc" || fail "m-overlap where" "$(grep -E '^(LOCALAT|FRPC)' "$tmp/calls-m-overlap")"
# The release checkout's uncommitted and untracked files are what the
# foreground check saw: they ride into the check's checkout; a brand dir and
# a jobs count reach it; the checkout is reused (no second worktree).
printf '# uncommitted\n' >> "$co/rust-toolchain.toml"
printf 'x\n' > "$co/notes-untracked.txt"
rc="$(step_run m-dirty K2_BRAND_DIR=brand/k5 K2_RELEASE_MAC_CHECK_BG_JOBS=3)"
grep -qx "LOCALAT cargo-macos $mwt $SHA dirty=1 brand=brand/k5 target=$coP/target/release-mac-check/rust-1.98.7/target jobs=3 untracked=yes" "$tmp/calls-m-dirty" \
    && [ "$(git -C "$co" worktree list | grep -c '/target/release-mac-check/checkout ')" = 1 ] \
    && pass "uncommitted and untracked files, the brand and K2_RELEASE_MAC_CHECK_BG_JOBS reach it; its checkout is reused" \
    || fail "m-dirty rc=$rc" "$(grep -E '^LOCALAT' "$tmp/calls-m-dirty"; git -C "$co" worktree list)"
git -C "$co" checkout -q -- rust-toolchain.toml
rm -f "$co/notes-untracked.txt"
rc="$(step_run m-clean)"
grep -qx "LOCALAT cargo-macos $mwt $SHA dirty=0 brand=none target=$coP/target/release-mac-check/rust-1.98.7/target jobs=1 untracked=no" "$tmp/calls-m-clean" \
    && pass "the next run's checkout drops the last run's carried files" || fail "m-clean rc=$rc" "$(grep -E '^LOCALAT' "$tmp/calls-m-clean")"
rc="$(step_run m-fail STUB_MAC_FAIL=1)"
[ "$rc" = 1 ] && grep -q "✗ cargo-macos     here, in the background · exit 101" "$tmp/out-m-fail" && grep -q "error\[E0308\]: mismatched types (stub)" "$tmp/out-m-fail" \
    && grep -q "FATAL: the macOS cargo check failed (above)" "$tmp/out-m-fail" && grep -qx "HOLD=failed" "$tmp/out-m-fail" && ! grep -q "LINUX_OK=" "$tmp/out-m-fail" \
    && pass "a failed macOS check stops the run at Step 3.9 with its log's end; Windows signing refused" || fail "m-fail rc=$rc" "$(cat "$tmp/out-m-fail")"
rc="$(step_run m-fg K2_RELEASE_MAC_CHECK_BG=0)"
[ "$rc" = 0 ] && grep -qx "LOCALAT cargo-macos $coP $SHA dirty=0 brand=none target=none jobs=none untracked=no" "$tmp/calls-m-fg" && ! grep -qx "MACBG=running" "$tmp/out-m-fg" \
    && grep -q "cargo-macos: here, beside the jobs" "$tmp/out-m-fg" \
    && pass "K2_RELEASE_MAC_CHECK_BG=0: the foreground check at Step 0.5, as before" || fail "m-fg rc=$rc" "$(cat "$tmp/out-m-fg") $(grep LOCALAT "$tmp/calls-m-fg")"
# A path git doesn't ignore inside the checkout is refused: the foreground check instead.
rc="$(step_run m-notignored K2_RELEASE_MAC_CHECK_DIR="$co/not-ignored")"
[ "$rc" = 0 ] && grep -q "where git doesn't ignore it" "$tmp/out-m-notignored" && grep -q "runs here at Step 0.5 instead, in the foreground" "$tmp/out-m-notignored" \
    && grep -qx "LOCALAT cargo-macos $coP $SHA dirty=0 brand=none target=none jobs=none untracked=no" "$tmp/calls-m-notignored" \
    && pass "a check dir git doesn't ignore: refused, the foreground check runs" || fail "m-notignored rc=$rc" "$(cat "$tmp/out-m-notignored")"
rm -rf "$co/not-ignored"
# Step 2's stop check (release.sh k2_release_build_stop_check) sees a failed
# macOS check or gate at once; `report` prints it as Step 3.9 would.
{
    awk '/^k2_release_build_stop_check\(\) \{/,/^}/' "$ROOT/scripts/release.sh"
} > "$tmp/stopcheck.sh"
grep -q '^k2_release_build_stop_check() {' "$tmp/stopcheck.sh" && pass "found k2_release_build_stop_check" || fail "no stop check" "$(head -3 "$tmp/stopcheck.sh")"
stop_run() { # <name> <script> [env…]
    local name="$1" script="$2"; shift 2
    export STUB_CALLS="$tmp/calls-$name"
    : > "$STUB_CALLS"
    local rc=0
    (cd "$co" && env PATH="$tmp/bin:$PATH" "$@" bash -c "set -euo pipefail; source scripts/lib/rust-pin.sh; source scripts/lib/compute-tier.sh; source scripts/lib/linux-gate-spec.sh; source scripts/lib/release-gates.sh; source \"$tmp/stopcheck.sh\"; $script") > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
rc="$(stop_run stop-none 'K2RG_STATE="$(mktemp -d)"; K2_GATES_BG_PID=""; if k2_release_build_stop_check; then echo STOP; else echo GO; fi')"
grep -qx GO "$tmp/out-stop-none" && pass "nothing failed: the build goes on" || fail "stop-none rc=$rc" "$(cat "$tmp/out-stop-none")"
rc="$(stop_run stop-gate 'K2RG_STATE="$(mktemp -d)"; ( echo "  ✗ vitest-2of4     job vitest-2 · exit 1" > "$K2RG_STATE/wait.log"; echo 1 > "$K2RG_STATE/wait.rc" ) & K2_GATES_BG_PID=$!; sleep 0.3; : > "$K2RG_STATE/jobs.tsv"; K2RG_T0=$(date +%s); k2_release_build_stop_check && echo STOP; k2_release_build_stop_check report')"
grep -qx STOP "$tmp/out-stop-gate" && grep -q "A pre-flight gate failed while Step 2 built: stopping the build now" "$tmp/out-stop-gate" \
    && grep -q "✗ vitest-2of4" "$tmp/out-stop-gate" && grep -q "FATAL: a pre-flight gate failed (above)" "$tmp/out-stop-gate" \
    && pass "a failed gate job: stop, and report it with the gate's ✗ line" || fail "stop-gate rc=$rc" "$(cat "$tmp/out-stop-gate")"
rc="$(stop_run stop-mac 'K2RG_STATE="$(mktemp -d)"; K2RG_MAC_BG_DIR="$K2RG_STATE/mac"; mkdir -p "$K2RG_MAC_BG_DIR"; echo "error: boom (stub)" > "$K2RG_MAC_BG_DIR/log"; date +%s > "$K2RG_MAC_BG_DIR/t0"; date +%s > "$K2RG_MAC_BG_DIR/t1"; echo 101 > "$K2RG_MAC_BG_DIR/rc"; K2_GATES_BG_PID=""; k2_release_build_stop_check && echo STOP; k2_release_build_stop_check report')"
grep -qx STOP "$tmp/out-stop-mac" && grep -q "The macOS check failed while Step 2 built" "$tmp/out-stop-mac" && grep -q "error: boom (stub)" "$tmp/out-stop-mac" \
    && grep -q "FATAL: the macOS cargo check failed (above)" "$tmp/out-stop-mac" \
    && pass "a failed macOS check: stop, and report it with its log's end" || fail "stop-mac rc=$rc" "$(cat "$tmp/out-stop-mac")"

echo "k2rg_local runs one vitest shard (Step 3.9's rerun of a shard a node couldn't run):"
rc="$(lib_run shard 'k2rg_local vitest-2of4')"
[ "$rc" = 0 ] && grep -qx "VITEST --shard=2/4" "$tmp/calls-shard" && pass "k2rg_local vitest-2of4 runs vitest.sh --shard=2/4" || fail "shard rc=$rc" "$(cat "$tmp/calls-shard")"

echo "release.sh wiring:"
REL="$ROOT/scripts/release.sh"
python3 - "$REL" <<'PY' && pass "--gates-only is handled before the version, the lock and .env" || fail "gates-only order" "see release.sh top"
import sys
s = open(sys.argv[1]).read()
g = s.find('"--gates-only"')
assert g != -1, "no --gates-only"
for later in ('VERSION="${1:-}"', "k2_release_lock_acquire", 'source "$PROJECT_DIR/.env"', "k2sa_open_session"):
    assert g < s.find(later), later
PY
grep -q 'K2_RELEASE_GATES' "$REL" && grep -q 'k2rg_local_all' "$REL" && pass "K2_RELEASE_GATES=local keeps the old path" || fail "local switch" "release.sh"
sed -n '/^k2_arch_gate_on_exit() {/,/^}/p' "$REL" | grep -q k2rg_cancel_open && pass "the EXIT trap cancels open gate jobs" || fail "exit trap" "release.sh"
grep -q 'K2RG_LINUX_OK' "$REL" && pass "Step 0.6 knows when the Linux gate already ran" || fail "step 0.6" "release.sh"
bash -n "$REL" && bash -n "$ROOT/scripts/lib/release-gates.sh" && pass "bash -n" || fail "bash -n" "release.sh / release-gates.sh"

echo ""
echo "release-gates: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
