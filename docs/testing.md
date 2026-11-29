# Testing K2 (Rust crates)

How to write `k2-core` / `k2-daemon` tests that stay green in the Linux gate.
The rules come from the 0.45.1 quiet-gate work: every rule below is here because
a test broke it and flaked or failed on the gate.

## The gate

`scripts/test-gate-linux.sh <sha>` exports `<sha>` with `git archive` into a fresh
dir, builds with its own target dir, and runs `cargo test -p k2-core`,
`cargo test -p k2-daemon --lib --bins` and, for k2-daemon's integration tests,
`cargo nextest run -p k2-daemon -E 'kind(test)'` (all `--no-fail-fast`) under
`env -i`: a temp `HOME`, a temp
`TMPDIR`, no `SHELL`, no `K2_*` / `K2SO_*`. It runs **as root**. It is green only
when every test binary reports 0 failed and the ignored tests are exactly its
allowlist. Write tests that pass there, as a normal user on a Mac, in any order,
on any thread count. Allowlisted tests the gate runs itself: the root + nft
check (as root), and the real-Postgres smoke
(`sql::tests::real_pg::real_pg_guest_doors_smoke`) when all of
`K2_GATE_REALPG_PORT/SOCK/BIN` name a throwaway Postgres 16 cluster (a partial
set refuses to start; the test panics when its `REALPG_*` vars are missing).

## Rules

1. **Fail loudly.** No try/catch swallowing, no `unwrap_or` defaults inside
   assertions, no skip-if-missing, no retries. An `#[ignore]`d test must be on the
   gate allowlist with a reason.
2. **Never touch the real machine.** No real `~/.k2`, `~/.claude`, `~/.codex`,
   keychain or production daemon (`test_isolation` panics if a test can reach it).
   Run tests with every `K2_*` / `K2SO_*` session variable cleared.
3. **Env changes go through `k2_core::test_env`** (in k2-daemon too; it is the
   same lock):
   - `TempHome::new()` for a temp `$HOME` (`TempHome::short()` when the test binds
     Unix sockets under `$HOME`: socket paths must fit `SUN_LEN`).
   - `EnvVar::set(k, v)` / `EnvVar::remove(k)` for any other variable.
   - `test_env::lock()` to hold the env still without changing it.

   The lock is re-entrant (nesting is fine) and never poisons. Guards restore the
   old value on drop, including on panic. Bind them: `let _home = TempHome::new();`,
   never `let _ = …` (that drops at once).
   **Never call `std::env::set_var` / `remove_var` in tests.** A ratchet test in
   each crate (`no_new_raw_env_mutation_in_k2_core` / `…_in_k2_daemon`) fails on
   any new raw call, and on any raw `HOME` / `PATH` / `SHELL` call at all.
4. **A test that reads `$HOME` holds the lock.** Anything that goes through
   `dirs::home_dir()` or a store under `~/.k2` (vaults, outboxes, the skin store,
   connect users) needs a `TempHome` for the whole time it depends on that value;
   otherwise another test's swap moves it mid-test.
5. **Lock order: env lock first.** Take `TempHome` / `EnvVar` / `test_env::lock()`
   *before* any module lock (`sql_server_test_lock`, `clear_jobs_for_test`,
   `mail_server_test_lock`, a file's `TEST_LOCK`), and before the DB lock.
6. **The shared test DB is shared.** `db::shared()` in tests is ONE in-memory DB
   for the whole test binary. A test that asserts on a whole table (empty, exact
   set, count) or runs a whole-table sweep (`backfill_workspace_handles`, orphan
   purge) takes `let _db = db::scoped_for_test();` first: a fresh, migrated DB for
   that thread. Code under test that hops threads still sees the shared DB; pass
   `guard.handle()` explicitly there. On the shared DB, use unique ids (uuid) and
   per-row helpers such as `workspace::handle::backfill_project_handle(conn, id)`.
7. **No agent CLIs.** Test builds refuse to resolve `claude`, `codex`, `grok`,
   `gemini`, `cursor-agent`, … through `PATH`. A test that makes the daemon spawn an
   agent (including a workspace's default agent) installs shims:
   `let _agents = test_env::AgentShim::install();` (each name runs `exec cat`).
   A test that spawns a plain program (`cat`, `sh`, `sleep`) uses
   `test_env::spawn_plain_pty(cfg)`: while another test's shim dir is set, the guard
   refuses anything that isn't in it.
8. **No dead well-known ports.** Never point a client at `127.0.0.1:9` / `:1` as
   "unreachable": where loopback RSTs are dropped, that connect hangs. Use
   `test_env::ErrorHttpServer::start(503)` (a real listener that answers an error),
   your own mock server, or `test_env::ClosedPort::new()` / `::dual()` (a reserved,
   non-listening port: refused at once). Never bind a listener and drop it to get
   a "closed" port: a parallel test can re-bind it before you connect.
9. **No chmod-based failure injection.** Root ignores `0444` / `0555`. Inject I/O
   errors structurally: a directory where a file must be written (EISDIR), a
   regular file where a directory must be (ENOTDIR), or a seam such as
   `connect_users::sessions_store_tmp_path()`.
10. **Unique temp paths.** `test_env::unique_temp_path(tag)` (uuid) or a fresh
    `TempHome`; never pid + nanos or `ThreadId` (they repeat across the test
    binaries of one run), never a fixed `/tmp/…` literal. For a scratch dir built
    by hand, join onto `test_env::stable_temp_dir()`, not `std::env::temp_dir()`:
    that one reads `TMPDIR`, which a test holding the lock may have pointed at its
    own folder for a moment.
11. **No process-global config flips.** Code read from env once (spawn queue,
    perf gate) gets a per-thread or guarded test override
    (`spawn_queue::test_override`, `perf`'s gate override); tests never flip the
    env var under other tests.
12. **Write scripts you exec with `test_env::write_executable`.** `fs::write` +
    `chmod` + exec flakes with ETXTBSY ("Text file busy") on Linux: another test
    thread's `fork` can hold your write fd open at the moment you exec.
13. **Assert exactly.** Prefer an exact expected value over "different and longer"
    (`path_enrichment_tests` asserts the exact PATH from a fake login shell).
14. **Singleton rows: readers lock too.** A test that reaches the `mail_server`
    row (any `engine_from_db` handler, even one that expects "not installed")
    holds `mail::mail_server_test_lock()`; otherwise it picks up a parallel
    test's row and dials that test's mock Stalwart, eating its scripted replies.
    `domains::server_info`, `cert_names::hosted_apexes` and
    `autoconfig::mail_hostname_for_apex` assert the guard on test threads, so a
    missing one fails every run, not one in fifty.
15. **Never flip process-wide daemon state.** Readiness (`boot_status`), and
    any static the in-process HTTP harness depends on, stay as the harness set
    them. Test the state machine on its own instance (`BootState::new()`).
16. **No wall-clock bounds, no clock-derived fixtures.** Assert what code
    decided (an outcome enum), not "took < 800 ms". A fixture you rebuild to
    compare bytes uses a fixed timestamp, not `now() + 30 days` (a second can
    tick between the two builds).
17. **Process-global hooks and buses are shared.** A stub installed into a
    global slot (`tunnel::ingress`'s ensure hook) goes through a guard that
    clears it on drop (`TestIngressHook`); a test that needs no hook says so
    (`TestIngressHook::none()`). On a process-wide broadcast bus (overlay,
    session events) find your own frame by id; never assume the first frame
    or an empty receiver is yours. A count of async events settles every
    earlier event first (its frame may still be in flight).
18. **A fresh child's `/proc/<pid>/cmdline` can read empty.** `spawn` returns
    before the kernel sets the new argv; poll (bounded) before asserting.

## Running locally

```sh
for v in $(env | grep -oE '^K2(SO)?_[A-Z0-9_]+'); do unset $v; done
cargo test -p k2-core --lib -- <module>::     # one module
cargo test -p k2-daemon --test <file>        # one integration file (tests/<file>.rs)
cargo nextest run -p k2-daemon --test it_apps                       # one group
cargo test -p k2-daemon --test it_apps -- app_grace_integration::   # one module of it
```

**k2-daemon's integration tests are grouped by area.** `tests/it_<area>/main.rs`
is one test binary; every other file next to it is a module that used to be
its own binary (`tests/<module>.rs`) and keeps that name. Grouping links the
daemon once per area instead of once per file. The modules still expect a
process of their own (`$HOME`, `K2_*` env, the shared test DB, statics), so a
group runs under cargo-nextest (a process per test), or under `cargo test` one
module at a time. A whole-group `cargo test` fails on purpose: its
`runner_guard` test says how to run it (`tests/support/env.rs`). New tests go
in a group: add the file to `tests/it_<area>/` and `mod <name>;` to its
`main.rs`, and use support as `use crate::support::<name>;`.
`scripts/check-daemon-test-targets.sh` (in `checks.sh web`) fails on a module
file that `main.rs` doesn't declare. A module that changes env or other
process state holds its lock through `k2_core::test_env::serial(&LOCK)`,
which takes the shared env lock first, so modules in one process never
change `$HOME` under each other.

The files still at `tests/<file>.rs` stay their own binaries on purpose:
- the security tests (`permission_*`, `auth_routes`, `security_0444`,
  `app_path_scope`, `grant_hook`, `remote_session_grants`, `vault_*`,
  `design_notes`, `passport_restart` and the role-gate and security-review
  files), which move only with their own sign-off;
- `ptyd_survival_integration`, which the release compat scripts run by name
  (`scripts/ptyd-survival/`), and `live_access_fanout`, the ignored night run;
- the files that set `$HOME` or `K2_*` with no lock at all (`zen_lock`,
  `zen_sync`, `thread_latest`, `thread_sync`, `presence_summary*`,
  `ptyd_p76`, `ptyd_upgrade_attached`, `hook_event`, `sandbox_open_route`,
  `docs_live_ws`, `push_read_hints`, `box_move_two_daemons`): in a group
  they would change another module's env.

A route arm in `routes/dispatcher.rs` that answers on a keep-alive socket must
consume the peeked request on EVERY branch (GET included), or the loop answers
it again (the `GET /cli/tunnel/config` bug).

The nightly soak, `scripts/test-soak-linux.sh <sha>`, loops the known-flaky
groups 200x under CPU load, runs both unit binaries with shuffle seeds 1-10, and
runs the whole suite once under load (k2-daemon's integration tests under
cargo-nextest, profile `soak`).

Some Rust tests run node, and they fail when it is missing or older than 22.
The gate and the soak refuse to start without node 22+ (`K2_GATE_NODE` /
`K2_SOAK_NODE` name the binary, else node on PATH) and put it on the clean
PATH. On K2 Compute, ask for it with `--needs node@22`.

Loop a flake fix before calling it fixed: run the module filter 200 times with
`--test-threads=12` under CPU load, and once with a shuffled order
(`RUSTC_BOOTSTRAP=1 <test-binary> -Z unstable-options --shuffle-seed N`).

`k2-daemon`'s binary is a shim over the library (`daemon_main::run`), so every
daemon unit test lives in, and runs once from, the library.
