#!/bin/bash
# Linux test gate (quiet-gate PRD §5.9, 0.45.1).
#
#   scripts/test-gate-linux.sh <sha> [workdir]
#
# Exports <sha> with `git archive` into a FRESH dir (never a copied or mixed
# tree), builds with its own CARGO_TARGET_DIR, and runs
#   cargo build -p k2-ptyd --bins   (the ptyd suites exec its binaries)
#   cargo test -p k2-core   --no-fail-fast
#   cargo test -p k2-daemon --lib --bins --no-fail-fast   (unit tests)
#   cargo nextest run --profile ci -p k2-daemon -E 'kind(test)' --no-fail-fast
#                                   (integration tests: the grouped binaries
#                                   need a process per test, see
#                                   crates/k2-daemon/tests/support/env.rs)
# under a clean `env -i` (HOME and TMPDIR = fresh temp dirs, no SHELL, no
# K2_*/K2SO_* vars). The box needs cargo with cargo-nextest next to it and
# node 22 or newer (some tests run it); the gate refuses to start without
# either. As root it also runs the root-only ignored tests on the
# allowlist (live nft check).
#
# Exit 0 only when every binary reports 0 failed AND the ignored tests are
# exactly the allowlist below. Prints a summary table, the failure list and
# the ignored list. The workdir (default /root/k2-gate-<sha>-<epoch>) is
# removed afterwards unless K2_GATE_KEEP=1.
#
# Env knobs:
#   K2_GATE_MIN_FREE_GB  refuse to start below this much free disk (default 20)
#   K2_GATE_DEBUG        cargo debuginfo level for the test build (default 0;
#                        panics still carry file:line and messages)
#   K2_GATE_KEEP=1       keep the workdir (logs, target) after the run
#   K2_GATE_THREADS      --test-threads (default: libtest's and nextest's choice)
#   K2_GATE_NODE         the node binary (default: node on PATH); its folder
#                        goes first on the clean PATH when it isn't on it yet
#   K2_GATE_REALPG_PORT / K2_GATE_REALPG_SOCK / K2_GATE_REALPG_BIN
#                        a throwaway Postgres 16 cluster (TCP port, socket dir,
#                        bin dir with psql): set all three and the gate RUNS
#                        the allowlisted real-Postgres smoke against it (a
#                        failure fails the gate); set only some and the gate
#                        refuses to start. Never point it at the box's own
#                        server: the smoke creates and drops roles.

set -uo pipefail

SHA=${1:?usage: test-gate-linux.sh <sha> [workdir]}
REPO=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel) || exit 2
FULL_SHA=$(git -C "$REPO" rev-parse --verify "$SHA^{commit}") || { echo "unknown sha $SHA"; exit 2; }
WORK=${2:-${HOME:-/root}/k2-gate-${FULL_SHA:0:8}-$(date +%s)}
MIN_FREE_GB=${K2_GATE_MIN_FREE_GB:-20}

# Ignored tests the gate accepts (anything else ignored fails the gate).
ALLOWLIST=(
  "tunnel::connector::tests::live_start_stop_roundtrip"            # real frpc vs live Connect; manual only
  "cell_egress::tests::refused_localhost_port_is_refused_while_a_cell_table_exists" # root + nft; run below as root
  "sql::tests::real_pg::real_pg_guest_doors_smoke"                  # needs a throwaway Postgres 16; run below when K2_GATE_REALPG_* is set
  "sql::tests::real_pg::real_pg_search_path_pin_holds"              # needs a throwaway Postgres 16; run below when K2_GATE_REALPG_* is set
  "apps::db_door::real_pg_door::real_pg_door_end_to_end"            # needs REALPG_DOOR=1 and Postgres binaries (it makes its own server)
  "apps::db_connect::real_pg_connect::real_pg_connect_end_to_end"   # needs REALPG_CONNECT=1 and Postgres binaries (it makes its own server)
  "db_read_routes::real_pg::real_pg_read_grant_reads_and_never_writes" # needs REALPG_READ=1 and Postgres binaries (it makes its own server)
  "sql::tests::real_pg_lock::real_pg_principal_lock_owner_and_boot_pass" # needs REALPG_LOCK=1 and Postgres binaries (it makes its own server)
  "sql::tests::real_pg_query_errors::real_pg_query_errors_and_row_cap" # needs REALPG_QERR=1 and Postgres binaries (it makes its own server)
  "apps::compat::real_pg_compat::real_pg_compat_identity_and_policy_drill" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_pool_sets_role_and_claims_per_request" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_nothing_outlives_its_request_on_a_pooled_connection" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_a_failed_check_or_statement_rolls_back_and_timeouts_hold" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_a_new_password_gets_a_new_pool_and_a_wrong_one_is_unavailable" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_claims_never_choose_the_role" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_the_public_host_serves_supabase_js_shapes_as_the_caller" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_the_link_takes_the_server_key_and_the_persons_pass" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_door_requests_and_app_requests_share_a_connection" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::drill_http::real_pg::real_pg_the_http_pass_reads_every_table_as_every_identity" # needs REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_real_pg::real_pg_storage_door"             # needs REALPG_STORAGE=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_real_pg::real_pg_storage_import"           # needs REALPG_STORAGE=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_oracle::oracle_storage_diff"               # needs Postgres + storage-api; run only by scripts/test/storage-oracle.sh
  "apps::db_connect::real_pg_switch::real_pg_switch_and_rollback"   # needs REALPG_SWITCH=1 and Postgres binaries (it makes its own two servers)
  "sql::import_supabase::real_pg::real_pg_import_supabase_end_to_end" # needs REALPG_IMPORT=1 and Postgres 17 binaries (it makes its own two servers)
)

# Root-only ignored tests the gate RUNS explicitly when it is root:
# "<package> <lib filter>"
ROOT_RUNS=(
  "k2-daemon cell_egress::tests::refused_localhost_port_is_refused_while_a_cell_table_exists"
)

# Root-only integration suites the gate RUNS whole when it is root (every
# test in them is #[ignore]: real users, systemd units, ACLs), one test at
# a time: "<package> <test target>".
ROOT_SUITES=(
  "k2-node job_wall_linux"
  "k2-node tenant_wall_linux"
  "k2-node owner_change_linux"
)

avail_gb() { df --output=avail -BG "$1" | tail -1 | tr -dc '0-9'; }

# The real-Postgres smoke: all three knobs or none (a partial set is a
# misconfigured gate, never a silent skip).
REALPG_SET=0
for v in K2_GATE_REALPG_PORT K2_GATE_REALPG_SOCK K2_GATE_REALPG_BIN; do
  [ -n "${!v:-}" ] && REALPG_SET=$((REALPG_SET + 1))
done
if [ $REALPG_SET -ne 0 ] && [ $REALPG_SET -ne 3 ]; then
  echo "refusing to run: set all of K2_GATE_REALPG_PORT/SOCK/BIN or none"
  exit 2
fi

mkdir -p "$WORK" || exit 2
FREE=$(avail_gb "$WORK")
if [ "${FREE:-0}" -lt "$MIN_FREE_GB" ]; then
  echo "refusing to run: ${FREE}G free under $WORK, need ${MIN_FREE_GB}G (K2_GATE_MIN_FREE_GB)"
  exit 2
fi

SRC=$WORK/src
LOGS=$WORK/logs
mkdir -p "$SRC" "$LOGS" "$WORK/target"
git -C "$REPO" archive "$FULL_SHA" | tar -x -C "$SRC" || { echo "git archive failed"; exit 2; }
echo "gate: $FULL_SHA -> $SRC (free ${FREE}G)"

CARGO_BIN=$(command -v cargo) || { echo "cargo not on PATH"; exit 2; }
TOOL_PATH=$(dirname "$CARGO_BIN"):/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
# Some tests run node 22+: refuse to start without it rather than fail them.
# K2_GATE_NODE names the binary, else node on PATH; its folder goes first on
# the clean PATH unless it is already there. The check runs in a clean env,
# so it sees the node the tests will.
NODE_BIN=${K2_GATE_NODE:-$(command -v node)}
[ -n "$NODE_BIN" ] && [ "${NODE_BIN#/}" != "$NODE_BIN" ] && [ -x "$NODE_BIN" ] \
  || { echo "gate: node 22+ not found: put it on PATH or set K2_GATE_NODE to the binary's absolute path"; exit 2; }
case ":$TOOL_PATH:" in *":$(dirname "$NODE_BIN"):"*) ;; *) TOOL_PATH=$(dirname "$NODE_BIN"):$TOOL_PATH ;; esac
env -i PATH="$TOOL_PATH" LANG=C.UTF-8 sh -c 'command -v node && node --version' > "$LOGS/node-version.log" 2>&1 \
  || { echo "gate: node is not on the clean PATH ($TOOL_PATH; see $LOGS/node-version.log)"; exit 2; }
NODE_SEEN=$(sed -n 1p "$LOGS/node-version.log"); NODE_VERSION=$(sed -n 2p "$LOGS/node-version.log")
if ! [[ $NODE_VERSION =~ ^v([0-9]+)\.[0-9]+\.[0-9]+$ ]] || [ "${BASH_REMATCH[1]}" -lt 22 ]; then
  echo "gate: node 22+ needed: the clean PATH gives $NODE_SEEN, version '$NODE_VERSION' (see $LOGS/node-version.log)"
  exit 2
fi
CARGO_HOME_DIR=${CARGO_HOME:-$HOME/.cargo}
RUSTUP_HOME_DIR=${RUSTUP_HOME:-$HOME/.rustup}
THREAD_ARGS=()
[ -n "${K2_GATE_THREADS:-}" ] && THREAD_ARGS=(-- "--test-threads=$K2_GATE_THREADS")
NEXTEST_THREAD_ARGS=()
[ -n "${K2_GATE_THREADS:-}" ] && NEXTEST_THREAD_ARGS=(--test-threads "$K2_GATE_THREADS")

# Run cargo in a clean environment: only what the toolchain needs, a fresh
# HOME and TMPDIR per package, no SHELL, no K2_* / K2SO_* variables.
# Extra VAR=value pairs for one clean_cargo call: EXTRA_ENV=(...) clean_cargo ...
EXTRA_ENV=()
clean_cargo() {
  local log=$1; shift
  local h t rc
  h=$(mktemp -d "${TMPDIR:-/tmp}/k2-gate-home-XXXXXX")
  t=$(mktemp -d "${TMPDIR:-/tmp}/k2-gate-tmp-XXXXXX")
  ( cd "$SRC" && env -i \
      HOME="$h" TMPDIR="$t" PATH="$TOOL_PATH" USER="$(id -un)" LANG=C.UTF-8 \
      CARGO_HOME="$CARGO_HOME_DIR" RUSTUP_HOME="$RUSTUP_HOME_DIR" \
      CARGO_TARGET_DIR="$WORK/target" CARGO_INCREMENTAL=0 \
      CARGO_PROFILE_DEV_DEBUG="${K2_GATE_DEBUG:-0}" CARGO_PROFILE_TEST_DEBUG="${K2_GATE_DEBUG:-0}" \
      ${EXTRA_ENV[@]+"${EXTRA_ENV[@]}"} "$CARGO_BIN" "$@" ) > "$log" 2>&1
  rc=$?
  rm -rf "$h" "$t"
  return $rc
}

STATUS=0
# The ptyd suites (k2-core tests/ptyd_backend.rs, k2-daemon ptyd_* tests)
# exec target/debug/k2-ptyd and k2-ptyd-test-agent; `cargo test -p k2-core`
# / `-p k2-daemon` never builds another package's binaries.
echo "gate: cargo build -p k2-ptyd --bins"
if ! clean_cargo "$LOGS/build-ptyd.log" build -p k2-ptyd --bins; then
  echo "gate: k2-ptyd bins failed to build (see $LOGS/build-ptyd.log)"
  STATUS=1
fi
# k2-daemon's integration tests are grouped binaries that need a process
# per test, so they run under cargo-nextest; refuse to start without it
# rather than skip them.
if ! clean_cargo "$LOGS/nextest-version.log" nextest --version; then
  echo "gate: cargo-nextest is not installed next to cargo (see $LOGS/nextest-version.log)"
  exit 2
fi
echo "gate: cargo test -p k2-core --no-fail-fast"
if ! clean_cargo "$LOGS/k2-core.log" test -p k2-core --no-fail-fast "${THREAD_ARGS[@]}"; then
  STATUS=1
fi
echo "gate: k2-core done (exit $([ $STATUS -eq 0 ] && echo 0 || echo non-zero so far), free $(avail_gb "$WORK")G)"
echo "gate: cargo test -p k2-daemon --lib --bins --no-fail-fast"
if ! clean_cargo "$LOGS/k2-daemon.log" test -p k2-daemon --lib --bins --no-fail-fast "${THREAD_ARGS[@]}"; then
  STATUS=1
fi
echo "gate: cargo nextest run --profile ci -p k2-daemon -E 'kind(test)' --no-fail-fast"
if ! clean_cargo "$LOGS/k2-daemon-integration.log" nextest run --profile ci -p k2-daemon -E 'kind(test)' --no-fail-fast "${NEXTEST_THREAD_ARGS[@]}"; then
  STATUS=1
fi
# nextest skips ignored tests without naming them: list them for the
# allowlist check below, as `<module>::<test>` the way libtest names them.
if ! clean_cargo "$LOGS/k2-daemon-integration-ignored.log" nextest list -p k2-daemon -E 'kind(test)' --run-ignored only --message-format oneline; then
  echo "gate: could not list k2-daemon's ignored integration tests (see $LOGS/k2-daemon-integration-ignored.log)"
  STATUS=1
fi
echo "gate: k2-daemon done (exit $([ $STATUS -eq 0 ] && echo 0 || echo non-zero so far), free $(avail_gb "$WORK")G)"

if [ "$(id -u)" -eq 0 ]; then
  for entry in "${ROOT_RUNS[@]}"; do
    pkg=${entry%% *}; filter=${entry#* }
    echo "gate: root-only: $pkg $filter"
    if ! clean_cargo "$LOGS/root-${filter//::/_}.log" test -p "$pkg" --lib -- --ignored --exact "$filter"; then
      STATUS=1
    fi
  done
  for entry in "${ROOT_SUITES[@]}"; do
    pkg=${entry%% *}; suite=${entry#* }
    echo "gate: root-only suite: $pkg --test $suite"
    if ! clean_cargo "$LOGS/root-suite-$suite.log" test -p "$pkg" --test "$suite" -- --ignored --test-threads=1; then
      STATUS=1
    fi
  done
else
  echo "gate: not root: root-only allowlisted tests not run"
fi

if [ $REALPG_SET -eq 3 ]; then
  echo "gate: real-Postgres smoke on 127.0.0.1:$K2_GATE_REALPG_PORT"
  EXTRA_ENV=(REALPG_PORT="$K2_GATE_REALPG_PORT" REALPG_SOCK="$K2_GATE_REALPG_SOCK" REALPG_BIN="$K2_GATE_REALPG_BIN")
  if ! clean_cargo "$LOGS/realpg.log" test -p k2-daemon --lib -- --ignored --exact sql::tests::real_pg::real_pg_guest_doors_smoke; then
    STATUS=1
  fi
  if ! clean_cargo "$LOGS/realpg-searchpath.log" test -p k2-daemon --lib -- --ignored --exact sql::tests::real_pg::real_pg_search_path_pin_holds; then
    STATUS=1
  fi
  EXTRA_ENV=()
else
  echo "gate: K2_GATE_REALPG_* not set: real-Postgres smoke not run (allowlisted)"
fi

echo
echo "== summary (per test binary) =="
for log in "$LOGS"/*.log; do
  awk -v f="$(basename "$log")" '
    /^ *Running |^ *Doc-tests / { bin=$0; sub(/^ */, "", bin) }
    /^test result:/ { printf "%-20s %-70s %s\n", f, substr(bin, 1, 70), $0 }
    /^ *Summary \[/ { s=$0; sub(/^ */, "", s); printf "%-20s %-70s %s\n", f, "cargo nextest", s }
  ' "$log"
done

echo
echo "== failed =="
FAILED=$( {
  grep -h -E '^test .* \.\.\. FAILED$' "$LOGS"/*.log | sed -E 's/^test (.*) \.\.\. FAILED$/\1/'
  # nextest: `FAIL [ 1.2s] (3/9) k2-daemon::it_apps app_grace_integration::x`
  grep -h -E '^ *(FAIL|TIMEOUT|ABORT|SIG[A-Z]+|LEAK-FAIL) +\[' "$LOGS"/*.log \
    | sed -E 's/^ *[A-Z-]+ +\[[^]]*\] +(\( *[0-9]+\/ *[0-9]+\) +)?//'
} | sort -u)
COMPILE_ERR=$(grep -h -E '^error(\[E[0-9]+\])?: ' "$LOGS"/*.log | grep -v -x 'error: test run failed' | sort -u)
[ -n "$FAILED" ] && { echo "$FAILED"; STATUS=1; }
[ -n "$COMPILE_ERR" ] && { echo "compile errors:"; echo "$COMPILE_ERR"; STATUS=1; }
[ -z "$FAILED$COMPILE_ERR" ] && echo "(none)"

echo
echo "== ignored =="
IGNORED=$( {
  grep -h -E '^test .* \.\.\. ignored' "$LOGS"/k2-core.log "$LOGS"/k2-daemon.log \
    | sed -E 's/^test (.*) \.\.\. ignored.*$/\1/'
  grep -h -E '^k2-daemon::[^ ]+ ' "$LOGS"/k2-daemon-integration-ignored.log | sed -E 's/^[^ ]+ //'
} | sort -u)
echo "${IGNORED:-(none)}"
UNEXPECTED=""
while IFS= read -r t; do
  [ -z "$t" ] && continue
  ok=0
  for a in "${ALLOWLIST[@]}"; do [ "$t" = "$a" ] && ok=1; done
  [ $ok -eq 0 ] && UNEXPECTED+="$t"$'\n'
done <<< "$IGNORED"
if [ -n "$UNEXPECTED" ]; then
  echo
  echo "== ignored but NOT on the allowlist =="
  printf '%s' "$UNEXPECTED"
  STATUS=1
fi

echo
if [ $STATUS -eq 0 ]; then echo "GATE GREEN ($FULL_SHA)"; else echo "GATE RED ($FULL_SHA)"; fi
if [ "${K2_GATE_KEEP:-0}" != "1" ]; then
  rm -rf "$WORK/target" "$SRC"
  echo "(target + src removed; logs kept in $LOGS)"
fi
exit $STATUS
