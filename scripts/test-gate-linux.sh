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

# Ignored tests the gate accepts: every #[ignore] test in k2-core and
# k2-daemon, each once, with what it needs. Anything else ignored fails
# the gate. (k2-core's sim_live_ios_p4 needs the sim-live-ios feature,
# so the gate never builds it.)
ALLOWLIST=(
  # k2-core unit tests (cargo test -p k2-core)
  "agent_fence::claude_tests::a_fenced_process_reaches_only_its_own_claude_project_folder_on_a_real_kernel" # a real Landlock fence in a child process
  "agent_fence::claude_tests::fenced_claude_code_runs_turns_on_a_real_kernel" # Claude Code under a real Landlock fence; scripts/ci/fence-claude-code-run.sh
  "agent_fence::cli_tests::a_fenced_process_only_reads_grok_settings_on_a_real_kernel" # a real Landlock fence on Linux; the fence CLI job (scripts/ci/fence-cli-run.sh) runs it
  "agent_fence::cli_tests::fenced_gemini_runs_turns_on_a_real_kernel" # Gemini under a real Landlock fence with the stand-in API; the fence CLI job runs it
  "agent_fence::cli_tests::fenced_grok_runs_turns_on_a_real_kernel" # Grok under a real Landlock fence with the stand-in API; the fence CLI job runs it
  "agent_fence::codex_tests::a_fenced_process_only_reads_codex_settings_on_a_real_kernel" # a real Landlock fence on Linux; the fence Codex job (scripts/ci/fence-codex-run.sh) runs it
  "agent_fence::codex_tests::fenced_codex_runs_turns_on_a_real_kernel" # Codex under a real Landlock fence with the stand-in API; the fence Codex job runs it
  "agent_fence::device_tests::terminal_devices_in_the_cgroup" # root on a throwaway box: attaches a cgroup device program
  "agent_fence::launcher_tests::a_fenced_process_runs_a_symlinked_launcher_on_a_real_kernel" # a real Landlock fence in a child process
  "agent_fence::program_tests::a_fenced_build_uses_its_own_caches_on_a_real_kernel" # a real fenced cargo build and pip install on Linux (a compute job)
  "agent_fence::program_tests::a_fenced_process_cant_change_program_folders_on_a_real_kernel" # a real Landlock fence on Linux (a compute job)
  "agent_fence::run_tests::a_fenced_process_is_refused_a_real_systemd_credential" # root + systemd: starts a transient unit
  "agent_fence::run_tests::a_fenced_process_reads_only_the_resolver_folders_of_run_on_a_real_kernel" # a real Landlock fence in a child process
  "agent_fence::terminal_tests::a_command_in_a_fenced_session" # a real Landlock kernel and K2_TEST_TERMINAL_CMD
  "agent_fence::terminal_tests::a_shared_mode_session_opens_only_its_own_terminal" # a real Landlock kernel
  "agent_fence::terminal_tests::a_spec_naming_a_path_is_refused_before_anything_runs" # a real Landlock kernel
  "agent_sockblock::run_tests::cost_bench" # a benchmark, run by hand
  "agent_sockblock::run_tests::role_bench" # child process for cost_bench
  "agent_sockblock::run_tests::role_client" # child process for the in-process block tests
  "agent_sockblock::run_tests::role_helper" # child process for the in-process block tests
  "git::write_tests::child_commit_without_identity" # child process for commit_matches_git_and_needs_an_identity
  "git::write_tests::child_writes_without_git" # child process for every_write_refuses_without_git_and_runs_nothing
  "gitx::tests::tripwire_child_reads_with_a_fake_git" # child process for the_door_never_runs_a_git_program
  "overlay::store::store_open_tests::hold_lock_child" # child process for the lock-holder test
  "skin::tests::resolve_timing_on_a_busy_room_shape" # a timing report, run by hand
  "tunnel::connector::tests::live_start_stop_roundtrip" # real frpc against the live K2 Connect server; manual only
  # k2-daemon unit tests (cargo test -p k2-daemon --lib --bins)
  "apps::compat::drill_http::real_pg::real_pg_the_http_pass_reads_every_table_as_every_identity" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_a_failed_check_or_statement_rolls_back_and_timeouts_hold" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_a_new_password_gets_a_new_pool_and_a_wrong_one_is_unavailable" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_claims_never_choose_the_role" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_nothing_outlives_its_request_on_a_pooled_connection" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::pool::real_pg::real_pg_pool_sets_role_and_claims_per_request" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::real_pg_compat::real_pg_compat_identity_and_policy_drill" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_door_requests_and_app_requests_share_a_connection" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_standard_strings_off_on_the_database_keep_values_values" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_supabase_ssr_signs_in_reads_and_signs_out_through_the_doors" # REALPG_COMPAT=1, Postgres binaries, node and sdk/supabase/e2e installed (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_the_link_takes_the_server_key_and_the_persons_pass" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::rest_door::real_pg::real_pg_the_public_host_serves_supabase_js_shapes_as_the_caller" # REALPG_COMPAT=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_oracle::oracle_render_diff" # Postgres + storage-api + imgproxy; run only by scripts/test/storage-oracle.sh
  "apps::compat::storage_oracle::oracle_storage_diff" # Postgres + storage-api; run only by scripts/test/storage-oracle.sh
  "apps::compat::storage_real_pg::real_pg_storage_door" # REALPG_STORAGE=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_real_pg::real_pg_storage_import" # REALPG_STORAGE=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_real_pg::real_pg_storage_render" # REALPG_STORAGE=1 and Postgres binaries (it makes its own server)
  "apps::compat::storage_real_pg::real_pg_storage_status_and_import_refusals" # REALPG_STORAGE=1 and Postgres binaries (it makes its own server)
  "apps::db_connect::real_pg_connect::real_pg_connect_end_to_end" # REALPG_CONNECT=1 and Postgres binaries (it makes its own server)
  "apps::db_connect::real_pg_switch::real_pg_switch_and_rollback" # REALPG_SWITCH=1 and Postgres binaries (it makes its own two servers)
  "apps::db_door::real_pg_door::real_pg_door_end_to_end" # REALPG_DOOR=1, psycopg and Postgres binaries (it makes its own server)
  "apps::tls_door::tests::door_websocket_eleven_idle_minutes" # takes 11 minutes; run by hand
  "apps::updates_routes::tests::real_download_host_push_download_manifest_pull" # the live download host and K2DL_TOKEN
  "board_file::save::tests::save_budget" # a measurement, run by hand
  "cell_egress::tests::refused_localhost_port_is_refused_while_a_cell_table_exists" # root + nft; run below as root
  "compute_tenant_guard::tests::a_headless_daemons_cell_socket_is_closed_to_tenants" # root, in a throwaway Linux container
  "compute_tenant_guard::tests::a_tenant_users_loopback_client_is_found" # root + useradd, in a throwaway Linux container
  "db_read_routes::real_pg::real_pg_read_grant_reads_and_never_writes" # REALPG_READ=1 and Postgres binaries (it makes its own server)
  "desktop::stream::tests::live::live_1080p15_holds_on_one_core" # Xvfb and a built k2-deskd; scripts/test/deskd-checks.sh live
  "desktop::stream::tests::live::live_a_jpeg_only_viewer_gets_jpeg" # Xvfb and a built k2-deskd; scripts/test/deskd-checks.sh live
  "desktop::stream::tests::live::live_a_just_thawed_display_sends_a_keyframe" # Xvfb and a built k2-deskd; scripts/test/deskd-checks.sh live
  "desktop::stream::tests::live::live_the_banner_with_no_notification_server_doesnt_fail_the_link" # Xvfb and a built k2-deskd; scripts/test/deskd-checks.sh live
  "desktop::stream::tests::live::live_vp8_units_through_the_daemon" # Xvfb and a built k2-deskd; scripts/test/deskd-checks.sh live
  "domains::acme::pebble_tests::pebble_issues_a_custom_app_name_through_the_door_by_tls_alpn_01" # a Pebble ACME server and PEBBLE_*
  "domains::store::live_tests::live_default_certificate_on_a_real_stalwart" # a throwaway Stalwart; tests/mail/stalwart-default-cert-probe.py
  "jobs::runner::tests::leader_child_sleeps" # child process for a_leader_is_ours_only_with_its_run_id_in_its_environment
  "mail::forward_outcomes::tests::live_a_raised_daily_limit_on_real_webhook_batches" # a throwaway Stalwart; tests/mail/stalwart-forward-volume-e2e.py
  "mail::sieve_lockdown_live::live_forward_gap_probe" # root on a throwaway mail box (installs and wipes Stalwart)
  "mail::sieve_lockdown_live::live_sieve_lockdown_probe" # root on a throwaway mail box (installs and wipes Stalwart)
  "owner_reset_door::tests::root_rows_the_socket_admits_root_and_refuses_the_daemon_unit" # root on a throwaway box: the owner reset socket's root rows
  "routes::route_policy::tests::dump_routes" # a tool: writes the route table to K2_ROUTES_DUMP
  "import_supabase::real_pg::real_pg_import_supabase_end_to_end" # REALPG_IMPORT=1 and Postgres 17 binaries (it makes its own two servers)
  "sql::import_supabase::trial_real_pg::real_pg_reference_app_trial_end_to_end" # REALPG_TRIAL=1 and Postgres 17 binaries (it makes its own server)
  "ops::migrate_ci::real_pg::real_pg_ci_migrations_settle_deferred_work_before_the_check" # REALPG_CIMIGRATE=1 and Postgres binaries (it makes its own server; a Linux compute job)
  "ops::one_query::real_pg::real_pg_database_changes_run_as_one_query" # REALPG_ONEQUERY=1 and Postgres binaries (it makes its own server)
  "pgmove::real_move::real_move_16_to_17_rollback_forget_and_refusals" # REALMOVE=1 on a throwaway systemd box where this binary is the daemon
  "tests::real_pg::real_pg_guest_doors_smoke" # a throwaway Postgres 16; run below when K2_GATE_REALPG_* is set
  "tests::real_pg::real_pg_search_path_pin_holds" # a throwaway Postgres 16; run below when K2_GATE_REALPG_* is set
  "tests::real_pg_guest_principal::real_pg_guest_principal_stays_locked" # REALPG_GUESTP=1 and Postgres binaries (it makes its own server; scripts/test/supa-compat-drills.sh runs it)
  "tests::real_pg_lock::real_pg_principal_lock_owner_and_boot_pass" # REALPG_LOCK=1 and Postgres binaries (it makes its own server)
  "tests::real_pg_server_role::real_pg_principal_helpers_are_the_server_logins" # REALPG_SRVROLE=1 and Postgres binaries (it makes its own server; scripts/test/supa-compat-drills.sh runs it)
  "tests::real_pg_majors::real_pg_majors_side_by_side" # REALPG_MAJORS=1 in a throwaway container with Postgres 16 and 17
  "tests::real_pg_named::real_pg_named_cluster_beside_a_hand_made_one" # REALPG_NAMED=1 and Postgres 17 binaries (it makes its own server)
  "tests::real_pg_query_errors::real_pg_query_errors_and_row_cap" # REALPG_QERR=1 and Postgres binaries (it makes its own server)
  "test_pg::string_setting_real_pg::real_pg_standard_strings_stay_on_for_k2" # REALPG_STRINGS=1 and Postgres binaries (it makes its own server)
  "vault::server_refs::tests::env_read_child_sleeps" # child process for the env-read tests
  "vault::ssh_agent::live_tests::live_openssh_tools_use_the_agent_socket" # OpenSSH 8.9+ with sshd, run by hand
  # k2-daemon integration tests (nextest list prints `<binary> <test>`; the
  # check below drops the binary)
  "a2_fenced_regression_rows" # agent_isolation_kernel_integration: a delegated unit and a user manager
  "a_fenced_agent_links_no_outside_file_in" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "a_fenced_agent_survives_a_daemon_restart_and_is_still_recognised" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "a_fenced_session_on_a_carved_box_makes_no_top_level_dev_shm_entry" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "a_fenced_session_reads_no_other_sessions_secrets" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "a_held_forward_is_recognised_by_its_full_address_only" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "a_link_planted_in_dev_shm_opens_nothing_at_the_next_start" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "b4_prerows_from_a_fenced_session" # agent_isolation_kernel_integration: a delegated unit, a user manager and tmux
  "job_runs_and_login_slots_stay_inside_the_fence" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "root_owned_agent_cgroups_refuse_a_sibling" # agent_isolation_kernel_integration: the test unit and the root helper
  "sockblock_enforced_rows_4_p2_p7_and_section_7" # agent_isolation_kernel_integration: a delegated unit, a user manager and tmux
  "sockblock_inventory_record_only" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "sockblock_record_logs_and_off_is_the_bite" # agent_isolation_kernel_integration: a delegated unit, a user manager and tmux
  "the_bites_each_guarantee_fails_without_its_mechanism" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "the_five_step_demo_on_a_real_kernel" # agent_isolation_kernel_integration: a delegated cgroup v2 unit
  "email_notify_live::email_notify_live" # it_mail: a live Stalwart in a test network namespace
  "a_write_loop_leaves_memory_flat" # live_access_fanout: a night-run benchmark
  "an_apps_link_stays_under_its_rate" # live_access_fanout: a night-run benchmark
  "an_edit_of_someone_else_sends_nothing" # live_access_fanout: a night-run benchmark
  "one_role_edit_reaches_everyone" # live_access_fanout: a night-run benchmark
  "one_socket_for_every_guest_of_an_app" # live_access_fanout: a night-run benchmark
  "two_k2_servers_pair_and_mail_each_other_through_the_plane" # postal_plane_two_daemons: a throwaway Postal plane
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
echo "gate: cargo test -p k2-sql --no-fail-fast"
if ! clean_cargo "$LOGS/k2-sql.log" test -p k2-sql --no-fail-fast "${THREAD_ARGS[@]}"; then
  STATUS=1
fi
echo "gate: k2-sql done (exit $([ $STATUS -eq 0 ] && echo 0 || echo non-zero so far), free $(avail_gb "$WORK")G)"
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
  if ! clean_cargo "$LOGS/realpg.log" test -p k2-sql --lib -- --ignored --exact tests::real_pg::real_pg_guest_doors_smoke; then
    STATUS=1
  fi
  if ! clean_cargo "$LOGS/realpg-searchpath.log" test -p k2-sql --lib -- --ignored --exact tests::real_pg::real_pg_search_path_pin_holds; then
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
# The other way: an entry no test answers to any more (renamed, removed or
# no longer ignored) is stale, so the list stays exactly the ignored set.
STALE=""
for a in "${ALLOWLIST[@]}"; do
  grep -qxF -- "$a" <<< "$IGNORED" || STALE+="$a"$'\n'
done
if [ -n "$STALE" ]; then
  echo
  echo "== on the allowlist but NOT ignored (stale) =="
  printf '%s' "$STALE"
  STATUS=1
fi

echo
if [ $STATUS -eq 0 ]; then echo "GATE GREEN ($FULL_SHA)"; else echo "GATE RED ($FULL_SHA)"; fi
if [ "${K2_GATE_KEEP:-0}" != "1" ]; then
  rm -rf "$WORK/target" "$SRC"
  echo "(target + src removed; logs kept in $LOGS)"
fi
exit $STATUS
