pub mod home_switch;
pub mod lock;
pub mod read_pool;
pub mod schema;

pub use lock::{DbGuard, DbLock};
pub use read_pool::READERS;
use rusqlite::{params, Connection, Result};
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// Process-wide SQLite handle. Populated exactly once by
/// [`init_database`] during app startup and accessed from any thread via
/// [`shared`]. The `Arc<DbLock>` shape means `AppState.db`
/// and every ad-hoc command-handler/HTTP-thread caller can clone the
/// same handle — there is only one physical connection (and therefore
/// only one write lock queue) for the lifetime of the process.
///
/// Rationale: rusqlite connections are not `Sync`, so they must sit
/// behind a mutex. A SINGLE connection is the right call here because
/// WAL mode already serializes writes at the database level — spinning
/// up multiple connections just multiplies the places the `SQLITE_BUSY`
/// error can surface without buying parallelism. Parallel-reader code
/// paths are rare in K2SO (most work is write-heavy: agent sessions,
/// work items, heartbeats). When that changes, swap this for an
/// `r2d2::Pool<SqliteConnectionManager>` — the public API stays the same.
static SHARED: OnceLock<Arc<DbLock>> = OnceLock::new();

/// Open a SQLite connection with K2SO's standard resilience + performance
/// PRAGMAs.
///
/// **Resilience**
/// - WAL mode (set once per database — readers don't block writers).
/// - busy_timeout **500 ms** (was 5000 ms pre-0.32.13; 5 s was masking real
///   contention behind a UI hang. Zed and the rusqlite community both use
///   500 ms.). Waits on contention instead of SQLITE_BUSY-failing immediately.
/// - foreign_keys ON.
///
/// **Performance** (added 0.32.13, all benchmarked in Zed + Spacedrive)
/// - `cache_size = -20000` — 20 MB page cache per connection. Without this
///   SQLite uses the built-in 2 MB default.
/// - `mmap_size = 67108864` — map the first 64 MB of the database file for
///   reads. Cuts read-path syscall count on the common hot queries.
/// - `temp_store = MEMORY` — keep any temp tables / sort buffers in RAM.
///
/// **Only use this for standalone tools or migration scripts.** Runtime
/// code should always access the shared connection via [`shared`] so it
/// isn't racing against the AppState connection for write slots.
pub fn open_with_resilience<P: AsRef<Path>>(path: P) -> Result<Connection> {
    let conn = Connection::open(path)?;
    // Resilience PRAGMAs.
    conn.busy_timeout(std::time::Duration::from_millis(500))?;
    // Each PRAGMA logged-but-not-fatal — the connection is usable without
    // them even if a particular pragma fails on an exotic SQLite build.
    let _ = conn.execute_batch(
        "PRAGMA journal_mode = WAL;\n\
         PRAGMA foreign_keys = ON;\n\
         PRAGMA cache_size = -20000;\n\
         PRAGMA mmap_size = 67108864;\n\
         PRAGMA temp_store = MEMORY;",
    );
    Ok(conn)
}

/// [`open_with_resilience`] for a database inside the K2 home: a new file
/// is created 0600 first (so SQLite's `-wal` / `-shm` inherit 0600), and
/// an existing file plus its side files lose any group/other bits.
pub fn open_private_with_resilience(path: &Path) -> Result<Connection> {
    if let Err(e) = crate::private_home::prepare_private_db_file(path) {
        crate::log_debug!("[db] WARN create {} owner-only: {e}", path.display());
    }
    let conn = open_with_resilience(path)?;
    if let Err(e) = crate::private_home::restrict_db_files(path) {
        crate::log_debug!("[db] WARN {e}");
    }
    Ok(conn)
}

/// Clone a handle to the process-wide SQLite connection. In production
/// builds this panics (with a diagnostic) if called before
/// [`init_database`] — which would only happen via a programming error,
/// not a user-reachable path. All startup flows call init_database
/// before the first command handler or HTTP endpoint can fire.
///
/// Under `#[cfg(test)]` this lazily initializes to an in-memory SQLite
/// on first call, so unit tests that exercise code paths touching the DB
/// don't need to wire up the full Tauri startup. Production builds do
/// NOT get this lazy-init — missing startup initialization must be a
/// hard error, not a silent fallback to an ephemeral DB.
///
/// Usage pattern:
///   let db = crate::db::shared();
///   let conn = db.lock();
///   conn.execute(...)?;
///
/// The returned `Arc` is cheap to clone but the lock must be acquired
/// before each SQL operation. Hold the lock for the duration of a
/// transaction block, then drop the guard to release the write queue.
pub fn shared() -> Arc<DbLock> {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(scoped) = scoped_handle() {
        return scoped;
    }
    if let Some(handle) = SHARED.get() {
        return handle.clone();
    }
    #[cfg(any(test, feature = "test-util"))]
    {
        return init_for_tests();
    }
    #[cfg(not(any(test, feature = "test-util")))]
    {
        panic!("db::init_database must run before db::shared()");
    }
}

/// Run a pure read of the main database on one of its read-only
/// connections, so it never waits behind a writer ([`read_pool`]). The
/// closure sees one committed snapshot. Never write based on what it read:
/// a read-then-write takes [`shared`]'s lock for both.
///
/// On a thread that holds [`shared`]'s lock, inside a `read`, or with no
/// pool (tests' in-memory DB, `K2_DB_READ_POOL=0`) it runs where it must:
/// on the main connection, or the outer read's.
#[track_caller]
pub fn read<T>(f: impl FnOnce(&Connection) -> T) -> T {
    shared().read(f)
}

/// Does this thread hold the main database's lock right now? A [`read`]
/// on such a thread runs on the main connection (it sees its own
/// uncommitted writes).
pub fn held_here() -> bool {
    try_shared().is_some_and(|h| h.is_owned_by_current_thread())
}

/// Like [`shared`], but `None` when the process-wide DB has not been
/// initialized (lib tests in downstream crates that never called
/// `init_database`). Callers that can fall back (inject flow) use this
/// instead of panicking.
pub fn try_shared() -> Option<Arc<DbLock>> {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(scoped) = scoped_handle() {
        return Some(scoped);
    }
    SHARED.get().cloned()
}

// ── Scoped per-test DB (quiet-gate PRD §5.1, 0.45.1) ─────────────────
//
// `shared()` under test is ONE in-memory DB for the whole test binary
// (~2,200 tests). Any test that asserts a whole-table property (empty,
// exact set, count) or runs a whole-table sweep is then order-dependent.
// `scoped_for_test()` installs a fresh, migrated, seeded in-memory DB in a
// THREAD-LOCAL slot that `shared()` / `try_shared()` / `init_for_tests()`
// check first, for as long as the guard lives.

#[cfg(any(test, feature = "test-util"))]
thread_local! {
    static SCOPED: std::cell::RefCell<Option<Arc<DbLock>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-util"))]
fn scoped_handle() -> Option<Arc<DbLock>> {
    SCOPED.with(|s| s.borrow().clone())
}

/// Guard returned by [`scoped_for_test`]. Restores the previous slot (the
/// process-wide test DB, or an outer scoped DB) on drop.
#[cfg(any(test, feature = "test-util"))]
#[must_use = "the scoped DB is uninstalled when the guard drops"]
pub struct TestDbGuard {
    handle: Arc<DbLock>,
    prev: Option<Arc<DbLock>>,
    // Thread-local slot: the guard must drop on the thread that made it.
    _not_send: std::marker::PhantomData<*const ()>,
}

#[cfg(any(test, feature = "test-util"))]
impl TestDbGuard {
    /// The scoped connection (the same one `shared()` returns on this
    /// thread). Pass it explicitly to code that runs on other threads.
    pub fn handle(&self) -> Arc<DbLock> {
        self.handle.clone()
    }
}

#[cfg(any(test, feature = "test-util"))]
impl Drop for TestDbGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        SCOPED.with(|s| *s.borrow_mut() = prev);
    }
}

/// Test-only: give THIS THREAD its own fresh in-memory DB (fully migrated
/// and seeded, exactly like the process-wide test DB) until the returned
/// guard drops. `db::shared()` on this thread returns it; other threads
/// (spawned threads, tokio worker threads) still see the process-wide test
/// DB, so a test whose code under test hops threads must pass
/// [`TestDbGuard::handle`] explicitly or stay on the shared DB.
///
/// Use it for every test that asserts on a whole table (empty, exact set,
/// row count) or runs a whole-table sweep (`backfill_workspace_handles`,
/// orphan purge): on the shared DB those see every other test's rows.
/// Inside a scoped DB fixed ids and names are safe.
#[cfg(any(test, feature = "test-util"))]
pub fn scoped_for_test() -> TestDbGuard {
    let conn = fresh_test_connection();
    let handle = Arc::new(DbLock::new(conn));
    let prev = SCOPED.with(|s| s.borrow_mut().replace(handle.clone()));
    TestDbGuard { handle, prev, _not_send: std::marker::PhantomData }
}

/// Test-only: the scoped DB of THIS thread, if any. For code under test
/// that hands work to its own thread and must carry the test's DB with it.
#[cfg(any(test, feature = "test-util"))]
pub fn scoped_handle_for_test() -> Option<Arc<DbLock>> {
    scoped_handle()
}

/// Test-only: run `f` on THIS thread with `handle` (another thread's
/// [`TestDbGuard::handle`]) as its scoped DB, then restore what was there.
/// For code under test that hands work to a long-lived thread (the App push
/// worker) and must read the test's own DB there.
#[cfg(any(test, feature = "test-util"))]
pub fn with_scoped_handle<T>(handle: Arc<DbLock>, f: impl FnOnce() -> T) -> T {
    let prev = SCOPED.with(|s| s.borrow_mut().replace(handle));
    let out = f();
    SCOPED.with(|s| *s.borrow_mut() = prev);
    out
}

/// Test-only: run `f` on THIS thread with no scoped DB, so [`shared`] is
/// the process-wide test DB, then put this thread's scoped DB back (also
/// when `f` panics). For a fixture set once per test binary (a OnceLock)
/// that a test with its own scoped DB may be the first to make: written
/// into its scoped DB, every later test would miss it.
#[cfg(any(test, feature = "test-util"))]
pub fn without_scoped_for_test<T>(f: impl FnOnce() -> T) -> T {
    struct PutBack(Option<Arc<DbLock>>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            let prev = self.0.take();
            SCOPED.with(|s| *s.borrow_mut() = prev);
        }
    }
    let _put_back = PutBack(SCOPED.with(|s| s.borrow_mut().take()));
    f()
}

/// Test-only: make `handle` THIS thread's scoped DB for the rest of the
/// thread's life, with nothing restored. Only for threads that end with the
/// test, such as a test's own tokio runtime (`on_thread_start`), so an
/// in-process daemon serving that test reads the test's own DB. A test
/// thread itself uses [`scoped_for_test`], whose guard restores the slot.
#[cfg(any(test, feature = "test-util"))]
pub fn set_thread_scoped_handle_for_test(handle: Arc<DbLock>) {
    SCOPED.with(|s| *s.borrow_mut() = Some(handle));
}

/// A fresh in-memory connection, migrated + seeded like the shared one.
#[cfg(any(test, feature = "test-util"))]
fn fresh_test_connection() -> Connection {
    let conn = Connection::open(":memory:").expect("in-memory SQLite open failed");
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .expect("set busy_timeout");
    let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
    run_migrations(&conn).expect("test migrations");
    seed_agent_presets(&conn).expect("test seed");
    seed_audit_sentinels(&conn).expect("test audit sentinels");
    crate::workspace::handle::backfill_workspace_handles(&conn);
    conn
}

/// Test-only: populate SHARED with an in-memory SQLite that's been
/// through the full migration + seed sequence. Idempotent across test
/// threads because OnceLock::set is atomic — losers drop their handle
/// and clone the winner's.
///
/// Caveat: every unit test in the process shares this one in-memory DB.
/// Tests that expect isolated DB state must either (a) clean up their
/// rows on exit, or (b) use a scratch_project() directory pattern that
/// keeps filesystem state separate even when DB state overlaps.
///
/// Gated on `#[cfg(test)]` OR the `test-util` feature so downstream
/// crates' test binaries can reach it (their cfg(test) doesn't flip
/// cfg(test) here). Production builds compile this out, restoring the
/// invariant that only test contexts can acquire an in-memory DB
/// without first calling `init_database()`.
#[cfg(any(test, feature = "test-util"))]
pub fn init_for_tests() -> Arc<DbLock> {
    if let Some(scoped) = scoped_handle() {
        return scoped;
    }
    if let Some(handle) = SHARED.get() {
        return handle.clone();
    }
    let conn = fresh_test_connection();
    let handle = Arc::new(DbLock::new(conn));
    match SHARED.set(handle.clone()) {
        Ok(()) => handle,
        Err(_) => SHARED.get().expect("SHARED populated").clone(),
    }
}

/// Resolve the on-disk SQLite path under a K2 home dir (`~/.k2` in prod)
/// WITHOUT changing anything on disk (backup sizing, tests, a deferred
/// switch). The daemon itself goes through [`home_switch::switch_home_db`],
/// which moves the home onto `k2.db` (Stage B, 0.46.6) and then uses this.
///
/// - **Both real files** (the Stage A stub `k2.db` beside a live
///   `k2so.db`): the one with more non-sentinel `projects` rows; on a tie a
///   file wins only if it is over 1 MB and more than twice the other's
///   size, else `k2so.db`. Never deletes either file.
/// - Otherwise `k2.db` if it exists (a symlink `k2so.db -> k2.db` is not a
///   "both real" case), else `k2so.db` if it exists, else `k2.db` (fresh
///   installs are created as `k2.db` from 0.46.6).
///
/// `cli/k2` `_k2_home_db` applies the same rule.
pub fn resolve_home_db_path(db_dir: &std::path::Path) -> std::path::PathBuf {
    resolve_home_db_path_with(db_dir, true)
}

/// [`resolve_home_db_path`] without the "BOTH … exist" stderr line (the
/// Stage B switch logs its own outcome).
pub(crate) fn resolve_home_db_path_quiet(db_dir: &std::path::Path) -> std::path::PathBuf {
    resolve_home_db_path_with(db_dir, false)
}

fn resolve_home_db_path_with(db_dir: &std::path::Path, log: bool) -> std::path::PathBuf {
    let new = db_dir.join("k2.db");
    let old = db_dir.join("k2so.db");
    if is_real_db_file(&new) && is_real_db_file(&old) {
        let pick = pick_dual_real_db(&new, &old);
        if log {
            let why = if pick == old {
                "k2.db looks like a stub — a Stage A prefer-k2.db pick would hide workspaces"
            } else {
                "it has the live project rows"
            };
            eprintln!(
                "[db] BOTH k2.db and k2so.db exist as real files; using {} ({why}). \
                 Not deleting either file.",
                if pick == old { "k2so.db" } else { "k2.db" }
            );
        }
        return pick;
    }
    if new.exists() || !old.exists() {
        new
    } else {
        old
    }
}

fn is_real_db_file(path: &std::path::Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(m) => m.is_file(),
        Err(_) => false,
    }
}

fn file_len(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Count real workspaces. Sentinels `_orphan` / `_broadcast` do not count
/// (a migrated empty `k2.db` still has those two rows).
fn live_project_count(path: &std::path::Path) -> i64 {
    let Ok(conn) = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return 0;
    };
    conn.query_row(
        "SELECT count(*) FROM projects WHERE id NOT IN ('_orphan', '_broadcast')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

fn pick_dual_real_db(new: &std::path::Path, old: &std::path::Path) -> std::path::PathBuf {
    let cn = live_project_count(new);
    let co = live_project_count(old);
    if co > cn {
        return old.to_path_buf();
    }
    if cn > co {
        return new.to_path_buf();
    }
    let ln = file_len(new);
    let lo = file_len(old);
    // Equal project counts (both stub or unreadable): a tiny k2.db must
    // not hide a large k2so.db.
    if lo > ln.saturating_mul(2) && lo > 1_000_000 {
        return old.to_path_buf();
    }
    if ln > lo.saturating_mul(2) && ln > 1_000_000 {
        return new.to_path_buf();
    }
    old.to_path_buf()
}

/// Open (or create) the K2 database under `~/.k2/`, run all migrations,
/// seed default data, and populate the process-wide [`SHARED`] connection.
/// Returns an `Arc` handle so the caller can store it in `AppState.db`
/// AND the shared static points at the same physical connection.
///
/// Filename: endgame **Stage B** (0.46.6). [`home_switch::switch_home_db`]
/// runs first, before anything opens the file: it renames `k2so.db` to
/// `k2.db` (leaving a `k2so.db -> k2.db` link and `db-renamed.json`),
/// quarantines a stale stub, or defers / refuses and keeps today's pick.
///
/// Safe to call exactly once per process. A second call returns the
/// already-initialized handle (tests that reuse the binary hit this).
pub fn init_database() -> Result<Arc<DbLock>> {
    init_home_database(&home_switch::SwitchOpts {
        defer: None,
        by: format!("k2-core {}", env!("CARGO_PKG_VERSION")),
    })
    .map(|(h, _)| h)
}

/// [`init_database`] with the switch's options (the daemon passes a defer
/// reason after a hand-off). Also returns what the switch did (`None` on
/// the second call in a process).
pub fn init_home_database(
    opts: &home_switch::SwitchOpts,
) -> Result<(Arc<DbLock>, Option<home_switch::SwitchReport>)> {
    // Fast path for tests that re-invoke the init (or if somewhere in
    // startup accidentally re-initializes): just clone the existing
    // handle rather than opening another connection.
    if let Some(existing) = SHARED.get() {
        return Ok((existing.clone(), None));
    }
    let (handle, report) = open_home_database(opts)?;
    // Race-free publish: whoever wins gets their handle stored, losers
    // drop theirs and return the winner's. In practice only one thread
    // calls init_database during startup.
    match SHARED.set(handle.clone()) {
        Ok(()) => Ok((handle, Some(report))),
        Err(_) => Ok((SHARED.get().expect("SHARED just populated").clone(), Some(report))),
    }
}

/// Test-only: open the K2 home database under the current `$HOME` exactly
/// as [`init_database`] does (home switch, pragmas, migrations, seed, read
/// pool per `K2_DB_READ_POOL`) WITHOUT publishing it as the process-wide
/// handle. A test installs it as its threads' scoped DB
/// ([`set_thread_scoped_handle_for_test`], a runtime's `on_thread_start`),
/// so tests in one process each get their own file database.
#[cfg(any(test, feature = "test-util"))]
pub fn open_home_database_for_test() -> Result<Arc<DbLock>> {
    open_home_database(&home_switch::SwitchOpts { defer: None, by: "test".to_string() }).map(|(h, _)| h)
}

/// Open (or create) `~/.k2/k2.db`: the home switch, the main database's
/// pragmas, migrations, seed and its read pool. Publishes nothing.
fn open_home_database(opts: &home_switch::SwitchOpts) -> Result<(Arc<DbLock>, home_switch::SwitchReport)> {
    let db_dir = crate::paths::k2_home_opt()
        .ok_or_else(|| rusqlite::Error::InvalidParameterName("Could not determine home directory".to_string()))?;
    std::fs::create_dir_all(&db_dir)
        .map_err(|e| rusqlite::Error::InvalidParameterName(format!("Could not create ~/.k2 directory: {}", e)))?;
    // Owner-only K2 home: the app may create it before the daemon's boot
    // sweep runs, and `create_dir_all` honors the umask (0755).
    if let Err(e) = crate::private_home::restrict_path(&db_dir) {
        crate::log_debug!("[db] WARN {e}");
    }

    let report = home_switch::switch_home_db(&db_dir, opts);
    crate::log_debug!("{}", report.log_line());
    home_switch::remember(&db_dir, &report);
    match &report.outcome {
        home_switch::Outcome::Blocked { k2_projects, k2so_projects } => eprintln!(
            "[db] {}",
            home_switch::blocked_message(&db_dir, &report.path, *k2_projects, *k2so_projects)
        ),
        // DB-A15: never open over an unfinished write under the old name.
        home_switch::Outcome::HotJournal { journal, bytes } => {
            let msg = home_switch::hot_journal_message(&db_dir, journal, *bytes);
            eprintln!("[db] {msg}");
            return Err(rusqlite::Error::InvalidParameterName(msg));
        }
        _ => {}
    }
    let db_path = report.path.clone();
    let conn = open_private_with_resilience(&db_path)?;
    crate::log_debug!("{}", durability_line(&conn));
    set_main_durability(&conn);

    // Self-heal: clean orphan rows whose parent `projects` row was
    // deleted under earlier versions where FK enforcement was off
    // or a delete path bypassed CASCADE. Runs BEFORE migrations so
    // 0.37.0's `INSERT INTO workspace_sessions … SELECT … FROM
    // agent_sessions` (which adds a NOT NULL REFERENCES projects(id)
    // FK) doesn't trip on stranded rows. One client's DB had 615
    // such rows across `activity_feed` / `heartbeat_fires` /
    // `agent_sessions`, causing 0.37.0 to crash on launch with
    // "FATAL: Failed to initialize database: FOREIGN KEY constraint
    // failed". The CASCADE rule on every FK declaration says these
    // rows should already be gone — this just finishes the deletion
    // that didn't happen.
    // K5 bridge (row I6): a database a newer build migrated. Names this
    // build does not know are logged once and shown in /boot-status; a
    // floor migration among them is refused here, before anything writes.
    let unknown = check_known_migrations(&conn)?;
    if !unknown.is_empty() {
        eprintln!("[db] {}", unknown_migrations_line(&unknown));
    }
    let _ = UNKNOWN_MIGRATIONS.set(unknown);

    purge_orphan_project_children(&conn)?;

    run_migrations(&conn)?;
    seed_agent_presets(&conn)?;
    seed_audit_sentinels(&conn)?;
    crate::workspace::handle::backfill_workspace_handles(&conn);

    let handle = Arc::new(DbLock::new(conn));
    read_pool::start_for_main(&handle, &db_path);
    Ok((handle, report))
}

/// The main database's journal mode and `synchronous` level, logged once at
/// open: `[db] main database: journal_mode=wal synchronous=2 (FULL)`. A read
/// that fails shows as `?`.
pub fn durability_line(conn: &Connection) -> String {
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap_or_else(|_| "?".to_string());
    let sync = conn.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0));
    let sync = match sync {
        Ok(n) => format!("{n} ({})", synchronous_name(n)),
        Err(_) => "?".to_string(),
    };
    format!("[db] main database: journal_mode={} synchronous={sync}", mode.to_ascii_lowercase())
}

/// The main database (only; the vault keeps its own `FULL`) commits with
/// `synchronous = NORMAL` when it is in WAL mode, and caps its WAL file at
/// 128 MiB after a checkpoint.
///
/// Why NORMAL is safe here: in WAL mode SQLite syncs the WAL at every
/// checkpoint, not at every commit. A crash of K2 itself (or `kill -9`)
/// loses nothing: a commit is in the WAL file as soon as it returns. A power
/// cut or an OS crash can lose the last commits before the next checkpoint,
/// and can never corrupt the file. In return a commit, which is what holds
/// the main lock, no longer waits for an fsync. Outside WAL mode NORMAL
/// could corrupt on a power cut, so then nothing changes.
pub fn set_main_durability(conn: &Connection) {
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap_or_else(|_| "?".to_string());
    if !mode.eq_ignore_ascii_case("wal") {
        crate::log_debug!("[db] main database not in WAL mode ({mode}): synchronous stays as it is");
        return;
    }
    match conn.execute_batch("PRAGMA synchronous = NORMAL;\nPRAGMA journal_size_limit = 134217728;") {
        Ok(()) => crate::log_debug!("{} (set)", durability_line(conn)),
        Err(e) => crate::log_debug!("[db] WARN setting synchronous = NORMAL on the main database: {e}"),
    }
}

/// SQLite's name for a `PRAGMA synchronous` value.
pub fn synchronous_name(n: i64) -> &'static str {
    match n {
        0 => "OFF",
        1 => "NORMAL",
        2 => "FULL",
        3 => "EXTRA",
        _ => "unknown",
    }
}

/// Bootstrap a brand-new database file at `path` with the full migration
/// + seed sequence. Test-only: used by concurrency tests that need
/// multiple `Connection`s sharing real disk state (the in-memory default
/// gives each connection a separate database). Writing on-disk tempfiles
/// makes multi-connection CAS behavior observable.
///
/// Production code must never use this — `init_database()` handles the
/// real startup path and publishes the shared connection.
#[cfg(test)]
pub(crate) fn bootstrap_test_db_at<P: AsRef<Path>>(path: P) -> Result<()> {
    let conn = open_with_resilience(path)?;
    run_migrations(&conn)?;
    seed_agent_presets(&conn)?;
    seed_audit_sentinels(&conn)?;
    crate::workspace::handle::backfill_workspace_handles(&conn);
    Ok(())
}

/// Build a fresh isolated in-memory connection. Test-only. Unlike the
/// shared `init_for_tests()` helper, each call returns its own handle
/// backed by its own `:memory:` database — so tests that assert on
/// specific row counts, migration state, or table contents can't
/// collide with other tests in the same process.
#[cfg(test)]
pub(crate) fn isolated_test_connection() -> Connection {
    fresh_test_connection()
}

/// Self-heal sweep: remove rows in FK-bearing project-child tables
/// whose `project_id` no longer exists in `projects`. Runs before
/// migrations so 0.37.0's table-rebuild migrations (which add
/// `REFERENCES projects(id)` constraints) don't fail with
/// "FOREIGN KEY constraint failed" on databases that accumulated
/// orphans under earlier versions.
///
/// FK constraints are toggled OFF for the duration of the DELETE
/// to avoid triggering cascading checks while we're cleaning up;
/// re-enabled afterwards. The deletes themselves are intentionally
/// idempotent — every CASCADE rule on these tables says these rows
/// should already be gone, so this just finishes the deletion that
/// didn't happen in earlier versions where FK enforcement was off
/// per-connection or a delete path bypassed CASCADE.
///
/// Tables we check (every FK to projects.id we ship):
/// - `agent_sessions`           (pre-0.39 → renamed to workspace_sessions in 0039)
/// - `agent_heartbeats`         (pre-0.40 → renamed to workspace_heartbeats in 0040)
/// - `workspace_sessions`       (post-0.39, but the table name was
///                               also used pre-0.38 for tab layouts;
///                               we check it conditionally)
/// - `heartbeat_fires`
/// - `activity_feed`
/// - `workspace_layouts`        (renamed from old workspace_sessions in 0038)
///
/// Conditional `IF EXISTS`-style guards via sqlite_master so the
/// sweep is safe whether it runs pre-0.37.0 (legacy tables exist)
/// or post-0.37.0 (renamed tables exist) or in any partially-migrated
/// state. Returns `Ok(())` if the projects table doesn't exist yet
/// (fresh DB, nothing to heal).
pub(crate) fn purge_orphan_project_children(conn: &Connection) -> Result<()> {
    // Fresh DB — no `projects` table yet, no orphans possible.
    let projects_exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='projects'",
        [],
        |r| r.get(0),
    )?;
    if projects_exists == 0 {
        return Ok(());
    }

    // Tables we know carry a `project_id` FK to projects(id) at
    // some point in the schema's history. Each entry is checked
    // for existence before the DELETE so we don't fail on
    // partial-migration state.
    let candidate_tables = [
        "agent_sessions",
        "agent_heartbeats",
        "workspace_sessions",
        "workspace_heartbeats",
        "heartbeat_fires",
        "activity_feed",
        "workspace_layouts",
        "tab_titles",
        // 0283 (the Org Chart): its project-keyed rows. Lines, positions and
        // head seats go with the `org_chart_project_deleted` trigger.
        "org_chart_members",
        "org_chart_reads",
    ];

    // FK enforcement off for the cleanup so we don't trip
    // intermediate constraints on tables that still reference each
    // other through the orphan chain. Re-enabled before we exit.
    let _ = conn.execute_batch("PRAGMA foreign_keys = OFF;");

    let mut total_purged = 0i64;
    for table in &candidate_tables {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )?;
        if exists == 0 {
            continue;
        }
        // Only delete from tables that actually have a `project_id`
        // column. Older variants (e.g., the original 0009-vintage
        // workspace_sessions before the 0038 rename) had different
        // shapes; we shouldn't touch those.
        let has_col: i64 = conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM pragma_table_info('{}') WHERE name='project_id'",
                table
            ),
            [],
            |r| r.get(0),
        )?;
        if has_col == 0 {
            continue;
        }
        let stmt = format!(
            "DELETE FROM {} WHERE project_id NOT IN (SELECT id FROM projects)",
            table
        );
        let n = conn.execute(&stmt, [])?;
        if n > 0 {
            total_purged += n as i64;
            crate::log_debug!(
                "[db/self-heal] purged {n} orphan rows from {table} \
                 (project_id no longer exists in projects)"
            );
        }
    }

    let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");

    if total_purged > 0 {
        crate::log_debug!(
            "[db/self-heal] total orphan rows purged across all FK-bearing tables: {}",
            total_purged
        );
    }
    Ok(())
}

/// The migrations in `_migrations` this build does not know, as the main
/// database was opened (empty until then, and when there are none).
static UNKNOWN_MIGRATIONS: OnceLock<Vec<String>> = OnceLock::new();

/// [`UNKNOWN_MIGRATIONS`]: a newer build migrated this database (a rollback
/// to an older release, or a K2 started on a home a newer one used). Shown
/// in `/boot-status` as `unknownMigrations` when not empty.
pub fn unknown_migrations() -> &'static [String] {
    UNKNOWN_MIGRATIONS.get().map(Vec::as_slice).unwrap_or(&[])
}

/// The words a refused floor migration's error starts with, so the daemon
/// can tell it from any other open error (and stop for good: exit 77).
pub const FLOOR_REFUSED: &str = "this database was written by a newer build that every older build must refuse";

/// A floor migration: `<number>_floor_<what>`. A newer build adds one when
/// its schema change makes the database unsafe for every older build (K5's
/// home move, for one): a build that does not know that name refuses the
/// database instead of running on it (row I6, "a migration it refuses").
/// Any other unknown migration is only logged: rolling back to the previous
/// release after a bad update is a path people use (K2's ruling).
pub fn is_floor_migration(name: &str) -> bool {
    name.split_once('_').is_some_and(|(num, rest)| !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) && rest.starts_with("floor_"))
}

/// The one log line for unknown migrations.
pub fn unknown_migrations_line(unknown: &[String]) -> String {
    format!(
        "this database was migrated by a newer build: {} migration{} this build does not know ({}); running on it",
        unknown.len(),
        if unknown.len() == 1 { "" } else { "s" },
        unknown.join(", ")
    )
}

/// The names in `_migrations` this build does not know (none on a fresh
/// database). `Err` when one of them is a floor migration: the database is
/// refused, and nothing has been written. Reads only.
pub(crate) fn check_known_migrations(conn: &Connection) -> Result<Vec<String>> {
    let has_table: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = '_migrations'",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        return Ok(Vec::new());
    }
    let known: std::collections::HashSet<&str> = MIGRATIONS_BY_HAND.iter().map(|(n, _)| *n).collect();
    let mut stmt = conn.prepare("SELECT name FROM _migrations ORDER BY id")?;
    let names = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<String>>>()?;
    let unknown: Vec<String> = names.into_iter().filter(|n| !known.contains(n.as_str())).collect();
    // K2 (the last K2, 0.46.20) never stops for good on a database row: a
    // row is something any program running as this user can write, and an
    // undone switch to K5 could leave one behind. Whether K5 owns this
    // computer is decided from facts at boot (k5_bridge::moved); here the
    // unknown names are only reported (Steward L3 review, S3).
    #[cfg(k2_bridge_serve)]
    let floor: Option<&String> = None;
    #[cfg(not(k2_bridge_serve))]
    let floor = unknown.iter().find(|n| is_floor_migration(n));
    if let Some(floor) = floor {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "{FLOOR_REFUSED} (it carries migration {floor}, which this build does not know). Start the newer program, or restore a backup from before it"
        )));
    }
    Ok(unknown)
}

/// Simple migration runner using a _migrations table to track applied migrations.
pub(crate) fn run_migrations(conn: &Connection) -> Result<()> {
    run_migrations_through(conn, None)
}

/// The migrations in apply order, written by hand. At module level so the
/// test in `migrations_list_tests.rs` can hold it against `drizzle_sql/ORDER`.
const MIGRATIONS_BY_HAND: &[(&str, &str)] = &[
        ("0000_lethal_scalphunter", include_str!("../../drizzle_sql/0000_lethal_scalphunter.sql")),
        ("0001_nostalgic_lenny_balinger", include_str!("../../drizzle_sql/0001_nostalgic_lenny_balinger.sql")),
        ("0002_fearless_photon", include_str!("../../drizzle_sql/0002_fearless_photon.sql")),
        ("0003_fancy_thunderball", include_str!("../../drizzle_sql/0003_fancy_thunderball.sql")),
        ("0004_pinned_workspaces", include_str!("../../drizzle_sql/0004_pinned_workspaces.sql")),
        ("0005_window_state", include_str!("../../drizzle_sql/0005_window_state.sql")),
        ("0006_time_entries", include_str!("../../drizzle_sql/0006_time_entries.sql")),
        ("0007_chat_session_names", include_str!("../../drizzle_sql/0007_chat_session_names.sql")),
        ("0008_chat_pinned", include_str!("../../drizzle_sql/0008_chat_pinned.sql")),
        ("0009_workspace_sessions", include_str!("../../drizzle_sql/0009_workspace_sessions.sql")),
        ("0010_active_workspaces", include_str!("../../drizzle_sql/0010_active_workspaces.sql")),
        ("0011_add_indexes", include_str!("../../drizzle_sql/0011_add_indexes.sql")),
        ("0012_agent_mode", include_str!("../../drizzle_sql/0012_agent_mode.sql")),
        ("0013_agent_mode_selector", include_str!("../../drizzle_sql/0013_agent_mode_selector.sql")),
        ("0014_agent_sessions", include_str!("../../drizzle_sql/0014_agent_sessions.sql")),
        ("0015_workspace_tiers", include_str!("../../drizzle_sql/0015_workspace_tiers.sql")),
        ("0016_rename_tiers_to_states", include_str!("../../drizzle_sql/0016_rename_tiers_to_states.sql")),
        ("0017_fix_maintenance_state", include_str!("../../drizzle_sql/0017_fix_maintenance_state.sql")),
        ("0018_rename_pod_to_coordinator", include_str!("../../drizzle_sql/0018_rename_pod_to_coordinator.sql")),
        ("0019_workspace_nav_visible", include_str!("../../drizzle_sql/0019_workspace_nav_visible.sql")),
        ("0020_heartbeat_schedule", include_str!("../../drizzle_sql/0020_heartbeat_schedule.sql")),
        ("0021_rename_coordinator_to_manager", include_str!("../../drizzle_sql/0021_rename_coordinator_to_manager.sql")),
        ("0022_agent_sessions_table", include_str!("../../drizzle_sql/0022_agent_sessions_table.sql")),
        ("0023_workspace_relations", include_str!("../../drizzle_sql/0023_workspace_relations.sql")),
        ("0024_activity_feed", include_str!("../../drizzle_sql/0024_activity_feed.sql")),
        ("0025_activity_feed_read", include_str!("../../drizzle_sql/0025_activity_feed_read.sql")),
        ("0026_heartbeat_fires", include_str!("../../drizzle_sql/0026_heartbeat_fires.sql")),
        ("0027_wakes_since_compact", include_str!("../../drizzle_sql/0027_wakes_since_compact.sql")),
        ("0028_agent_heartbeats", include_str!("../../drizzle_sql/0028_agent_heartbeats.sql")),
        ("0029_heartbeat_fires_schedule_name", include_str!("../../drizzle_sql/0029_heartbeat_fires_schedule_name.sql")),
        ("0030_code_migrations", include_str!("../../drizzle_sql/0030_code_migrations.sql")),
        ("0031_skill_regen_version", include_str!("../../drizzle_sql/0031_skill_regen_version.sql")),
        ("0032_add_use_session_stream", include_str!("../../drizzle_sql/0032_add_use_session_stream.sql")),
        ("0033_agent_session_terminal_id_namespace", include_str!("../../drizzle_sql/0033_agent_session_terminal_id_namespace.sql")),
        ("0034_heartbeat_session_archive_show", include_str!("../../drizzle_sql/0034_heartbeat_session_archive_show.sql")),
        ("0035_heartbeat_concurrency_policy", include_str!("../../drizzle_sql/0035_heartbeat_concurrency_policy.sql")),
        ("0036_heartbeat_active_session", include_str!("../../drizzle_sql/0036_heartbeat_active_session.sql")),
        ("0037_agent_session_active_terminal", include_str!("../../drizzle_sql/0037_agent_session_active_terminal.sql")),
        ("0038_rename_workspace_sessions_to_layouts", include_str!("../../drizzle_sql/0038_rename_workspace_sessions_to_layouts.sql")),
        ("0039_agent_sessions_to_workspace_sessions", include_str!("../../drizzle_sql/0039_agent_sessions_to_workspace_sessions.sql")),
        ("0040_rename_agent_heartbeats", include_str!("../../drizzle_sql/0040_rename_agent_heartbeats.sql")),
        ("0041_activity_feed_workspace_keyed", include_str!("../../drizzle_sql/0041_activity_feed_workspace_keyed.sql")),
        ("0042_canonical_key_drop_agent_suffix", include_str!("../../drizzle_sql/0042_canonical_key_drop_agent_suffix.sql")),
        ("0043_heartbeat_use_workspace_session", include_str!("../../drizzle_sql/0043_heartbeat_use_workspace_session.sql")),
        ("0044_clear_ghost_heartbeat_active_terminals", include_str!("../../drizzle_sql/0044_clear_ghost_heartbeat_active_terminals.sql")),
        ("0045_workspace_tab_sessions", include_str!("../../drizzle_sql/0045_workspace_tab_sessions.sql")),
        ("0046_prune_legacy_layout_tables", include_str!("../../drizzle_sql/0046_prune_legacy_layout_tables.sql")),
        ("0047_drop_agent_sessions_archive", include_str!("../../drizzle_sql/0047_drop_agent_sessions_archive.sql")),
        ("0048_prune_index_artifacts", include_str!("../../drizzle_sql/0048_prune_index_artifacts.sql")),
        ("0049_drop_lead_sentinel_in_activity_feed", include_str!("../../drizzle_sql/0049_drop_lead_sentinel_in_activity_feed.sql")),
        // 0050 (added in 0.39.0): app_settings table — superseded by ~/.k2so/settings.json in same release; kept for rollback safety, not read by current code.
        ("0050_app_settings", include_str!("../../drizzle_sql/0050_app_settings.sql")),
        // 0051 (added in 0.39.0): dedupe symmetric workspace_relations rows. Phase 2.5b
        // workspace==agent insight — a connection between two workspaces implies bidirectional
        // awareness, so explicit A→B + B→A pairs collapse to one row with merged relation_type.
        ("0051_dedup_symmetric_workspace_relations", include_str!("../../drizzle_sql/0051_dedup_symmetric_workspace_relations.sql")),
        // 0052 (added in 0.39.39): #676 daemon-canonical tab_titles table +
        // #677.3 workspace_layouts.revision (monotonic LWW tab-order).
        ("0052_tab_titles_and_layout_revision", include_str!("../../drizzle_sql/0052_tab_titles_and_layout_revision.sql")),
        // 0053 (added in 0.39.46): #676 follow-up — a `locked` flag on
        // tab_titles so a user's explicit rename is STICKY and never
        // overwritten by a program-generated PTY title.
        ("0053_tab_title_locked", include_str!("../../drizzle_sql/0053_tab_title_locked.sql")),
        // 0054 (#67): per-workspace remote-instruct opt-in column on
        // `projects` (default 0/OFF, fail-closed). Refines the Composer 1c
        // connect-user gate from an app-level flag to a per-workspace
        // opt-in; the app-level flag stays a global master (back-compat).
        ("0054_project_allow_remote_instruct", include_str!("../../drizzle_sql/0054_project_allow_remote_instruct.sql")),
        // 0055 (GAP #3): cross-server connections. `workspace_remote_connections`
        // links a LOCAL source workspace to a remote `<agent>@<host>`; it is the
        // gate for agent-initiated cross-daemon sends (federation::handle_send
        // fails closed unless the source workspace has a row for the target).
        ("0055_workspace_remote_connections", include_str!("../../drizzle_sql/0055_workspace_remote_connections.sql")),
        // 0056 (B3a sandbox): per-workspace Anthropic API key (BYO key) on
        // `projects` (nullable TEXT, no default). Staged as ANTHROPIC_API_KEY
        // into a microVM-backed cell's guest env at spawn so the in-cell
        // Claude Code skips interactive auth. PLAINTEXT at rest (root-only box
        // DB); at-rest encryption is a follow-up. Never logged.
        ("0056_project_anthropic_api_key", include_str!("../../drizzle_sql/0056_project_anthropic_api_key.sql")),
        // 0058 (P3a sandbox / K2-as-a-server): the `api_keys` table — the
        // first-class, owner-minted, revocable API-key auth tier for the
        // external `/v1/*` surface. Stores SHA-256(raw key) (NOT argon2 — the
        // key is high-entropy CSPRNG, no dictionary to grind) + an optional BYO
        // anthropic_api_key staged into the sessions this key spawns. scope
        // column reserved for per-tenant (P4); revoked_at gives immediate,
        // durable revocation. Raw key + anthropic key are never logged.
        // (0057 is reserved for the P1/P2a sandbox-seam line; P3a slots in at
        // 0058 so it rebases cleanly onto that work.)
        ("0058_api_keys", include_str!("../../drizzle_sql/0058_api_keys.sql")),
        // 0059 (sandbox v2 / workspace-scoped sessions, PRD §G2 #4): the
        // per-key WORKSPACE GRANT column `allowed_workspaces` on `api_keys`.
        // The tenancy seam — a key can be scoped to an explicit set of
        // workspace slugs (or `"*"` for all). FAIL-CLOSED: NULL (the value
        // existing rows backfill to) = NO grant, so a key never silently
        // reaches a workspace it was never scoped to. Owner-token principals
        // bypass the grant (owner = all). Slugs are non-secret (the list route
        // may surface them); unlike the anthropic key, nothing here is hidden.
        ("0059_api_key_workspace_grant", include_str!("../../drizzle_sql/0059_api_key_workspace_grant.sql")),
        // 0060 (sandbox v2 / workspace-scoped sessions, PRD §G2 #1): per-workspace
        // FS MODE column `sandbox_fs_mode` on `projects` (nullable TEXT).
        // 'overlay' (default) vs 'ro+scratch'. NULL/absent/unknown → 'overlay'
        // at read time (`FsMode::from_setting`) — fail-safe to the RO-base
        // default; the write path validates the exact enum before storing.
        ("0060_project_sandbox_fs_mode", include_str!("../../drizzle_sql/0060_project_sandbox_fs_mode.sql")),
        // 0061 (sandbox v2 / fs-mirror PRD §5): the host BRIDGE index
        // `sandbox_sessions` — one row per workspace-scoped MIRROR sandbox
        // session (session_id → workspace, sandbox home, `.jsonl` real path,
        // `/work` layer). Powers the per-workspace audit LIST + the resume
        // re-mount lookup. Separate from the canonical `workspace_sessions`.
        ("0061_sandbox_sessions_index", include_str!("../../drizzle_sql/0061_sandbox_sessions_index.sql")),
        // 0062 (heartbeat reliability overhaul): failure backoff columns
        // (`consecutive_failures`, `next_retry_at`, `disabled_reason`),
        // the visible `schedule_error` state for unparseable specs, and
        // the `scheduler_meta` KV (first key: `last_tick_at`) that makes
        // tick-transport gaps measurable. See
        // `.k2/notes/heartbeat-misfire-study.md`.
        ("0062_heartbeat_reliability", include_str!("../../drizzle_sql/0062_heartbeat_reliability.sql")),
        // 0063 (agent de-generalization S1): per-workspace DEFAULT AGENT
        // column `default_agent` on `projects` (nullable TEXT, no default).
        // Holds an `agent_presets` preset id (UUID) — readers also tolerate
        // a legacy command token like "claude". NULL = inherit the global
        // `AppSettings.default_agent` at resolve time; existing rows
        // backfill to NULL (non-retroactive), new rows are stamped with the
        // current global default at creation.
        ("0063_project_default_agent", include_str!("../../drizzle_sql/0063_project_default_agent.sql")),
        // 0064 (feedback F1, prd-agent-feedback-notifications §4.1):
        // `feedback` (durable agent→human asks: kind/title/body/options/
        // priority/status/answer + session deep-link fields) +
        // `feedback_comments` (per-item discussion thread, FK CASCADE) +
        // the (project_id, status, created_at) list index. Additive.
        ("0064_feedback", include_str!("../../drizzle_sql/0064_feedback.sql")),
        // 0065 (presence/multiplayer S7a, prd-presence-multiplayer-v1
        // §5.5): pin-to-size persistence — `pinned_cols`/`pinned_rows`/
        // `pinned_set_by` on `workspace_tab_sessions` (all NULL =
        // unpinned; existing rows backfill to NULL). Read back at
        // session registration so a pin survives daemon restart.
        ("0065_pinned_size", include_str!("../../drizzle_sql/0065_pinned_size.sql")),
        // 0066 (projects V1 P1, prd-projects-v1 §3): `project_groups`
        // (named groups of workspaces; poc_workspace_id is a PLAIN column,
        // no FK — enforcement is route-level per resolved Q6) +
        // `project_group_members` (many-to-many, UNIQUE pair, CASCADE) +
        // `project_group_messages` (ONE chat stream per group) +
        // `project_group_dashboards` (canonical shared layouts; V1
        // auto-creates 'Main'). NOT the legacy `projects`/`workspaces`
        // tables — those stay untouched. Additive.
        ("0066_project_groups", include_str!("../../drizzle_sql/0066_project_groups.sql")),
        // 0067 (projects V1 §6.7.7): project-group `icon` (dataUrl TEXT,
        // NULL = unset — a group has no folder to detect from, so the
        // icon lives IN the row and is served by a dedicated route, not
        // the list/show payloads) + `color` (`#rrggbb` TEXT, NULL = the
        // renderer derives a stable fallback). Additive.
        ("0067_project_group_icon", include_str!("../../drizzle_sql/0067_project_group_icon.sql")),
        // 0068 (companion C4, prd-companion-v2 §4; feedback PRD §8.4
        // Option B): `push_devices` — the daemon-held mobile push
        // registry (device_id PK, platform apns|fcm, vendor token,
        // daemon-resolved username, last_seen_at). Companion upserts
        // via `/cli/push/register-device` on every app launch; the
        // relay gateway stays stateless. Token-indexed for the
        // dead-token (410 Unregistered) prune path. Additive.
        ("0068_push_devices", include_str!("../../drizzle_sql/0068_push_devices.sql")),
        // 0069 (host sessions F1, prd-v1-api-completion §3): per-workspace
        // `projects.api_skip_permissions` — whether API-spawned HOST sessions
        // keep the agent preset's dangerous auto-approve flags. NULL at add
        // time; product default flipped to ON in 0093 (headless /v1). See
        // get_api_skip_permissions (NULL → true; explicit 0 = owner opt-out).
        (
            "0069_project_api_skip_permissions",
            include_str!("../../drizzle_sql/0069_project_api_skip_permissions.sql"),
        ),
        // 0070 (W2, 0.40.30): agent-preset METADATA — `danger_flags`
        // (JSON array: the preset's OWN dangerous auto-approve flags,
        // unioned with the host-session policy's hardcoded floor so a
        // custom agent's flag fails CLOSED on API spawn), `env` (JSON
        // object merged into the child env at spawn, under AGENT.md /
        // K2-internal env), `readiness` ('bracketed-paste' |
        // 'settle:<ms>', the InjectionProfile vocabulary). All NULLable;
        // NULL = legacy/unknown (consumers fail closed). Built-in seeds
        // are backfilled label-keyed by `seed_agent_presets`. Additive.
        (
            "0070_agent_preset_metadata",
            include_str!("../../drizzle_sql/0070_agent_preset_metadata.sql"),
        ),
        // 0071 (W5, 0.40.30): API-key LLM-credential PROVIDER metadata —
        // `api_keys.provider` (canonical 'anthropic'|'openai'|'google'|'xai';
        // NULL = anthropic, the pre-0071 behavior, so existing rows stage
        // ANTHROPIC_API_KEY byte-identically; unknown values fail CLOSED at
        // staging: nothing staged) + `api_keys.base_url` (optional endpoint
        // override, staged as OPENAI_BASE_URL for provider 'openai' only).
        // Additive.
        (
            "0071_api_key_provider",
            include_str!("../../drizzle_sql/0071_api_key_provider.sql"),
        ),
        // 0072 (GH#22/#23/#24): heal junk per-project heartbeat schedules
        // written by pre-0.40.41 CLIs that misparsed `--help`/subcommand
        // words as a schedule frequency and POSTed them to the legacy
        // /cli/heartbeat/schedule route verbatim. Resets rows with an
        // invalid heartbeat_mode, or mode='scheduled' whose schedule JSON
        // is missing/malformed or carries a $.frequency outside
        // daily/weekly/monthly/yearly, to off + NULL + disabled.
        // json_valid() guards json_extract() so malformed JSON can't
        // abort the migration. The route now rejects these writes
        // (misc_routes.rs validate_heartbeat_schedule_write).
        (
            "0072_clear_junk_heartbeat_schedules",
            include_str!("../../drizzle_sql/0072_clear_junk_heartbeat_schedules.sql"),
        ),
        // 0073: user-selectable heartbeat delivery session —
        // `workspace_heartbeats.session_provider` records which
        // provider's session store `last_session_id` belongs to when
        // the user pins a heartbeat to a SPECIFIC saved session. NULL
        // (the backfill) = the workspace default agent, the pre-0073
        // behavior. Additive.
        (
            "0073_heartbeat_session_provider",
            include_str!("../../drizzle_sql/0073_heartbeat_session_provider.sql"),
        ),
        // 0074: workspace-attributed nested subdomains — daemon-local
        // `label → project_id` attribution overlay for the K2 Connect
        // nested-subdomain routing map. Written by the create/point/
        // claim seams, removed by rm/unclaim; the routing map itself
        // stays control-plane-owned. Additive.
        (
            "0074_subdomain_workspaces",
            include_str!("../../drizzle_sql/0074_subdomain_workspaces.sql"),
        ),
        // 0075 (K2 Mail foundation, prd-email-server-v1 §12): the
        // K2-side mail state — `mail_server` (singleton install
        // record; not-installed = no row) + `mail_domains` (normalized
        // punycode domains + per-record DNS verification state) +
        // `mail_relay_configs` (smart-host creds, kind anticipates V2
        // providers) + `mail_addresses` (agent↔address ownership +
        // idempotent-minting client_id) + `mail_outbound` (approval
        // queue AND send audit log — a row lands BEFORE any hand-off
        // to Stalwart, fail-closed) + `mail_doctor_runs` (deliverability
        // history) + per-workspace `projects.mail_agent_send` /
        // `projects.mail_address_cap` gating overrides (NULL = inherit
        // the global AppSettings defaults: 'off' / 5). Additive.
        ("0075_mail", include_str!("../../drizzle_sql/0075_mail.sql")),
        // 0073 (K2 Mail S1, prd-email-server-v1 §4.1/§5.2): the enable
        // flow's resumable-state-machine columns on `mail_server` —
        // `enable_progress_json` (per-step completion, polled by
        // GET /cli/mail/status; re-enable resumes) + `last_error`
        // (most recent supervisor failure, surfaced verbatim).
        // Additive.
        (
            "0076_mail_enable_progress",
            include_str!("../../drizzle_sql/0076_mail_enable_progress.sql"),
        ),
        // 0074 (K2 Mail S9, prd-email-server-v1 §17.5):
        // `mail_external_inboxes` — the user's OWN external accounts
        // (IMAP in V1), each bound to exactly ONE workspace whose
        // agents read the inbox + save reply DRAFTS into the account's
        // real Drafts folder (no send path exists). Credentials live
        // in the daemon vault under `ext-inbox-<id>`, never in a
        // column. Additive.
        (
            "0077_mail_external_inboxes",
            include_str!("../../drizzle_sql/0077_mail_external_inboxes.sql"),
        ),
        // 0078 (K2 Mail S10, prd-email-server-v1 §17.5): per-role
        // access grants on external inboxes — the owner workspace keeps
        // full read+draft + sole management, additional workspaces get
        // a 'read' or 'draft' grant row. `external remove` cascades
        // these in code (inbox_id is not a FK — the 0064 idiom).
        // Additive.
        (
            "0078_mail_external_inbox_grants",
            include_str!("../../drizzle_sql/0078_mail_external_inbox_grants.sql"),
        ),
        // 0079 (K2 Mail S11, prd-email-server-v1 §17.5): ONE access
        // layer over BOTH provisioning sources. `owner_project_id`
        // keeps its name but is now the PRIMARY (managing) workspace;
        // a new `primary_level` column (hosted 'send' / linked 'draft')
        // records the primary's own ceiling. `mail_inbox_grants`
        // (source + inbox_id + project_id → level) replaces S10's
        // linked-only `mail_external_inbox_grants`: existing rows are
        // data-migrated in as source='linked', then the old table is
        // dropped. read < draft < send; 'send' is hosted-only. Runs
        // once by name (the ADD COLUMNs never double-apply).
        (
            "0079_mail_unified_grants",
            include_str!("../../drizzle_sql/0079_mail_unified_grants.sql"),
        ),
        // 0080 (K2 Mail — linked send, prd-email-server-v1 §17.5): the
        // OPT-IN SMTP send path for LINKED external inboxes. Nullable
        // `smtp_host` / `smtp_port` / `smtp_tls` override columns on
        // `mail_external_inboxes` — NULL = derive the submission server
        // from the provider / IMAP host at send time; a value pins it.
        // Auth reuses the vaulted `ext-inbox-<id>` app-password. Additive.
        (
            "0080_mail_external_smtp",
            include_str!("../../drizzle_sql/0080_mail_external_smtp.sql"),
        ),
        // 0081 (K2 Mail — inbox management + delete, prd-email-server-v1
        // §17.5): two per-workspace booleans ORTHOGONAL to `level` —
        // `can_manage` (move/folders/flags/archive) + `can_delete`
        // (delete = MOVE to Trash, never EXPUNGE; requires can_manage).
        // On `mail_inbox_grants` for grantees, and `primary_can_manage`
        // / `primary_can_delete` on BOTH `mail_addresses` and
        // `mail_external_inboxes` for the primary's own caps. Default
        // OFF everywhere (opt-in). Additive ADD COLUMNs, run once by name.
        (
            "0081_mail_manage_caps",
            include_str!("../../drizzle_sql/0081_mail_manage_caps.sql"),
        ),
        // 0082 (K2 Mail — OAuth linked inboxes, prd-email-oauth-providers-v1
        // slice O1): three additive columns on `mail_external_inboxes` —
        // `auth_kind` ('password'|'oauth', default 'password'),
        // `provider` ('gmail'|'microsoft'|NULL), `token_expires_at` (unix
        // secs; the only non-secret token bit — tokens themselves vault
        // under `ext-inbox-<id>-oauth`). ALSO widens the `kind` CHECK to
        // admit 'graph' (Phase-2 Graph backend). SQLite can't ALTER a
        // CHECK, so it's a safe TABLE REBUILD (create-copy-drop-rename +
        // recreate index) inside the one migration transaction; no FK
        // references this table so the drop is safe. Runs once by name.
        (
            "0082_mail_oauth",
            include_str!("../../drizzle_sql/0082_mail_oauth.sql"),
        ),
        // 0083 (DNS K1): per-workspace DNS-manage opt-in column on
        // `projects` (default 0/OFF, fail-closed). App-level
        // `dnsManageEnabled` stays a global master (OR'd on top).
        (
            "0083_project_dns_manage_enabled",
            include_str!("../../drizzle_sql/0083_project_dns_manage_enabled.sql"),
        ),
        (
            "0084_mail_outbound_scheduled",
            include_str!("../../drizzle_sql/0084_mail_outbound_scheduled.sql"),
        ),
        // 0085 (C1): per-workspace agents-may-create-connections opt-in
        // on `projects` (default 0/OFF, fail-closed). App-level
        // `agentsCanCreateConnections` stays a global master (OR'd on top).
        // Owner / Owner-role always bypass; agents need the effective OR.
        (
            "0085_project_agents_can_create_connections",
            include_str!("../../drizzle_sql/0085_project_agents_can_create_connections.sql"),
        ),
        // 0086 (Phase 0, prd-wiki-public-chat-api-loopback-v1): per-key
        // capability flags on `api_keys` — host_sessions / canonical_message
        // / sandboxes. DEFAULT 1 backfills EXISTING rows to all-doors-on
        // (today's behavior); new mints write host-only via create_api_key.
        // Additive.
        (
            "0086_api_key_capabilities",
            include_str!("../../drizzle_sql/0086_api_key_capabilities.sql"),
        ),
        // 0087 (Phase 0b, prd-wiki-public-chat-api-loopback-v1): per-workspace
        // owner API guest policy text. NULL/empty → platform default; daemon
        // injects on every host-session spawn + message-live. Additive.
        (
            "0087_project_api_guest_policy",
            include_str!("../../drizzle_sql/0087_project_api_guest_policy.sql"),
        ),
        // 0088 (Phase 1, prd-wiki-public-chat-api-loopback-v1): per-workspace
        // public wiki chat opt-in. DEFAULT 0 (OFF) — serve alone never enables
        // chat (D6). Additive.
        (
            "0088_project_wiki_public_chat",
            include_str!("../../drizzle_sql/0088_project_wiki_public_chat.sql"),
        ),
        // 0089 — Remote Session Layer 0: grants shell + events audit log
        // (denials always recorded). Master switch is app_settings
        // remote_sessions_enabled (default OFF), independent of grants.
        (
            "0089_remote_sessions",
            include_str!("../../drizzle_sql/0089_remote_sessions.sql"),
        ),
        // 0090 (Tickets UX): status `planned` + multi-assignee usernames
        // snapshotted for push targeting (survives connect-user removal).
        // Wire table stays `feedback*` for CLI/API compat; UI says Tickets.
        (
            "0090_feedback_tickets",
            include_str!("../../drizzle_sql/0090_feedback_tickets.sql"),
        ),
        // 0091 (Context context management stack): optional AGENTS.md layers as path
        // references per project (order + enabled + source + label).
        // Bodies never stored; empty stack = today's compose.
        (
            "0091_project_context_layers",
            include_str!("../../drizzle_sql/0091_project_context_layers.sql"),
        ),
        // 0092 (Context context management stack): system layers (AGENT / PROJECT / Tooling)
        // are toggleable, default ON.
        (
            "0092_project_context_system_flags",
            include_str!("../../drizzle_sql/0092_project_context_system_flags.sql"),
        ),
        // 0093 (prd-api-skip-permissions-default-on-v1): /v1 host-sessions are
        // headless — default api_skip_permissions ON (NULL → 1 backfill).
        // Explicit 0 remains owner opt-out. See get_api_skip_permissions.
        (
            "0093_api_skip_permissions_default_on",
            include_str!("../../drizzle_sql/0093_api_skip_permissions_default_on.sql"),
        ),
        // 0094 (Settings API keys UI): soft-disable for emergency off/on
        // without reminting the secret. resolve_api_key rejects when set.
        (
            "0094_api_key_disabled_at",
            include_str!("../../drizzle_sql/0094_api_key_disabled_at.sql"),
        ),
        // 0095 — per-workspace concurrent host-session cell cap.
        // NULL = inherit daemon default (env K2_SANDBOX_WORKSPACE_CELL_CAP
        // or 15). See get_host_session_cell_cap + CLI host-session-cell-cap.
        (
            "0095_project_host_session_cell_cap",
            include_str!("../../drizzle_sql/0095_project_host_session_cell_cap.sql"),
        ),
        // 0096 — durable host-session spawn queue (FIFO per workspace).
        // Feature default OFF (K2_HOST_SESSION_SPAWN_QUEUE). Prompt purged
        // on terminal states; capability JWTs never stored.
        (
            "0096_host_session_spawn_queue",
            include_str!("../../drizzle_sql/0096_host_session_spawn_queue.sql"),
        ),
        // 0097 — user chat session archive/restore (Claude physical MOVE).
        // Soft-archive when source file missing; dual-query list keeps all
        // archived rows visible beyond the top-100 active cap.
        (
            "0097_chat_session_archived",
            include_str!("../../drizzle_sql/0097_chat_session_archived.sql"),
        ),
        // 0098 — tickets status `needs_discussion` (orange board state;
        // waiting stays open but uses yellow in the UI).
        (
            "0098_feedback_needs_discussion",
            include_str!("../../drizzle_sql/0098_feedback_needs_discussion.sql"),
        ),
        // 0099 — durable from_api on workspace_tab_sessions + per-workspace
        // hide_api_sessions (Chat history API section / close-as-minimize).
        (
            "0099_api_session_origin_and_hide",
            include_str!("../../drizzle_sql/0099_api_session_origin_and_hide.sql"),
        ),
        // 0100 — per-workspace compose-bar send history (Up/Down).
        (
            "0100_workspace_compose_send_history",
            include_str!("../../drizzle_sql/0100_workspace_compose_send_history.sql"),
        ),
        // 0101 — per-workspace completion chime mute (default ON).
        (
            "0101_workspace_completion_sound",
            include_str!("../../drizzle_sql/0101_workspace_completion_sound.sql"),
        ),
        // 0102 — durable sidecar ordinals (workspace/handle addressing).
        (
            "0102_workspace_session_handles",
            include_str!("../../drizzle_sql/0102_workspace_session_handles.sql"),
        ),
        // 0103 — workspace Agent Name vs Handle split.
        (
            "0103_workspace_agent_handle",
            include_str!("../../drizzle_sql/0103_workspace_agent_handle.sql"),
        ),
        // 0104 — daemon-owned published services (process + desired state).
        (
            "0104_published_services",
            include_str!("../../drizzle_sql/0104_published_services.sql"),
        ),
        // 0105 — daemon-owned workspace resources (explicit file list).
        (
            "0105_workspace_resources",
            include_str!("../../drizzle_sql/0105_workspace_resources.sql"),
        ),
        // 0106 — per-workspace default model + force-on-resume + spawn-queue model.
        (
            "0106_workspace_default_model",
            include_str!("../../drizzle_sql/0106_workspace_default_model.sql"),
        ),
        // 0107 — poison sandbox stamp on the pinned conversation id → canonical.
        (
            "0107_feedback_canonical_kind_repair",
            include_str!("../../drizzle_sql/0107_feedback_canonical_kind_repair.sql"),
        ),
        // 0108 — workspace data sidecar catalog (Postgres supervisor).
        // Singleton `sql_server` + `sql_databases` + per-workspace
        // `db_agent_access` / `db_active_cap` + fail-closed `api_keys.cap_db`.
        (
            "0108_sql",
            include_str!("../../drizzle_sql/0108_sql.sql"),
        ),
        // 0109 — sql_grants (read|write + can_manage) + sql_databases.bind_role.
        (
            "0109_sql_grants",
            include_str!("../../drizzle_sql/0109_sql_grants.sql"),
        ),
        // 0110 — overlay threads catalog (named conversation_id, not v2_session_map).
        (
            "0110_overlay_conversations",
            include_str!("../../drizzle_sql/0110_overlay_conversations.sql"),
        ),
        // 0111 — per-LLM inject keystroke flow on agent_presets (NULL = default).
        (
            "0111_preset_inject_flow",
            include_str!("../../drizzle_sql/0111_preset_inject_flow.sql"),
        ),
        // 0112 — Skin Hydra sidecar singleton (enabled on/off). Enable skins
        // does not start Hydra. Absence of the row is off.
        (
            "0112_skin_hydra",
            include_str!("../../drizzle_sql/0112_skin_hydra.sql"),
        ),
        // 0113 — sql_grants.agent_secret_ref (workspace PG LOGIN vault).
        // Do not touch skin_hydra.
        (
            "0113_sql_grants_agent_secret",
            include_str!("../../drizzle_sql/0113_sql_grants_agent_secret.sql"),
        ),
        // 0114 — published_services.kind + skin_root (official skin gateway).
        (
            "0114_published_services_kind",
            include_str!("../../drizzle_sql/0114_published_services_kind.sql"),
        ),
        // 0115 — per-workspace agents-may-manage-Skin-Access passport.
        // Column on k2so.db `projects` (not skin.db). Default 0.
        (
            "0115_project_agents_can_manage_skin",
            include_str!("../../drizzle_sql/0115_project_agents_can_manage_skin.sql"),
        ),
        // 0116 — sql_databases.status admits 'test' (cap-exempt scratch DB).
        // CHECK rebuild; one test row per workspace; live/test names disjoint.
        (
            "0116_sql_databases_status_test",
            include_str!("../../drizzle_sql/0116_sql_databases_status_test.sql"),
        ),
        // 0117 — last-known nested-subdomain target on 0074 attribution.
        // Additive ALTER; do not rewrite frozen 0074 SQL.
        (
            "0117_subdomain_workspaces_target",
            include_str!("../../drizzle_sql/0117_subdomain_workspaces_target.sql"),
        ),
        // 0118 — per-workspace agents-may-manage-hosted-mail passport.
        // Column on k2so.db `projects`. Default 0. No global master.
        (
            "0118_project_mail_manage_enabled",
            include_str!("../../drizzle_sql/0118_project_mail_manage_enabled.sql"),
        ),
        // 0119 — per-workspace mailbox quota defaults for new mints.
        // NULL = inherit AppSettings (1 GB / 10k). 0 = unlimited.
        // Existing addresses are not retrofitted (POST /cli/mail/quota).
        (
            "0119_mail_quota",
            include_str!("../../drizzle_sql/0119_mail_quota.sql"),
        ),
        // 0120 — host-wide custom-domain inventory (prd-custom-domains A1).
        // domain_bindings (apex PK, zone_id, dns_write) + domain_names
        // (hostname PK, apex, role). Attach ≠ NS transfer.
        (
            "0120_domain_bindings",
            include_str!("../../drizzle_sql/0120_domain_bindings.sql"),
        ),
        // 0121 — hostmail bans migrate window snapshot (authBanRate +
        // restoreAt). Additive; do not reuse enable_progress_json.
        (
            "0121_mail_bans_migrate",
            include_str!("../../drizzle_sql/0121_mail_bans_migrate.sql"),
        ),
        // 0122 — sql_grant_relations, child of sql_grants. Empty list is
        // the broad grant; rows fence k2 db grant --relation.
        (
            "0122_sql_grant_relations",
            include_str!("../../drizzle_sql/0122_sql_grant_relations.sql"),
        ),
        // 0123 — heartbeat S2: schedule_anchor_at, the point a schedule
        // counts from after enable / edit / unarchive / a skipped miss
        // (D4, D7). No surprise catch-up fires.
        (
            "0123_heartbeat_schedule_anchor",
            include_str!("../../drizzle_sql/0123_heartbeat_schedule_anchor.sql"),
        ),
        // 0124 — heartbeat S3 (HB18): next_fire_at + wait_reason /
        // wait_detail / wait_since + overdue_noted_at. Columns only; the
        // daemon's first wait pass fills them.
        (
            "0124_heartbeat_next_fire",
            include_str!("../../drizzle_sql/0124_heartbeat_next_fire.sql"),
        ),
        // 0125 — app heartbeats surface (AH18): heartbeat_fires.actor.
        // NULL for scheduler rows; `changed` rows and manual fires name
        // the caller (owner-token / user: / agent: / app: / app-token:).
        (
            "0125_heartbeat_fires_actor",
            include_str!("../../drizzle_sql/0125_heartbeat_fires_actor.sql"),
        ),
        // 0126 — ticket HTML brief (prd-ticket-html-brief-v1 H6): a NEW
        // child table `feedback_briefs` (FK CASCADE). Never rebuild
        // `feedback` (H10): a rebuild under foreign_keys=ON cascades into
        // every child table (0090/0098 did exactly that to comments).
        (
            "0126_feedback_briefs",
            include_str!("../../drizzle_sql/0126_feedback_briefs.sql"),
        ),
        // 0127 — custom-domain attach A8.1: domain_bindings.status
        // (`active` | `pending_ns`), nameservers (JSON array), and
        // auto_created. ALTER only; never rebuild domain_bindings.
        (
            "0127_domain_binding_status",
            include_str!("../../drizzle_sql/0127_domain_binding_status.sql"),
        ),
        // 0128 — hosted-mail calendars S2: mail_server.dav_policy_json
        // (owner CalDAV/CardDAV/WebDAV-files policy + backfill marker).
        // ALTER only; NULL = never applied.
        (
            "0128_hostmail_dav_policy",
            include_str!("../../drizzle_sql/0128_hostmail_dav_policy.sql"),
        ),
        // 0129 — hosted-mail calendars S1: mail_server.upgrade_progress_json
        // (explicit Stalwart upgrade progress + outcome). ALTER only; NULL =
        // never upgraded.
        (
            "0129_hostmail_upgrade_progress",
            include_str!("../../drizzle_sql/0129_hostmail_upgrade_progress.sql"),
        ),
        // 0131 — mail BCC: projects.mail_always_bcc (the owner's "always
        // BCC" policy, JSON array) + mail_outbound.bcc_json /
        // policy_bcc_json (outbox audit of agent vs policy BCCs). ALTER
        // only. 0130 is reserved (hostmail backup, later).
        (
            "0131_mail_bcc",
            include_str!("../../drizzle_sql/0131_mail_bcc.sql"),
        ),
        // 0132 — k2 sidecar v1 (prd-k2-sidecar-cli-v1 SC20/SC38):
        // projects.agents_can_manage_agents (+ NT11 backfill) and the
        // tab-row columns created_by / brief_path / adopt_since. 0130 is
        // reserved (hostmail backup, later).
        (
            "0132_sidecar_cli",
            include_str!("../../drizzle_sql/0132_sidecar_cli.sql"),
        ),
        // 0133 — mail_credential_marks: hosted-mail secrets K2 knows are
        // not in an agent's hands (owner minted/rotated/kept, or withheld
        // at an agent's mint). `k2 hostmail doctor` flags the rest. New
        // table only. 0130 is reserved (hostmail backup).
        (
            "0133_mail_credential_marks",
            include_str!("../../drizzle_sql/0133_mail_credential_marks.sql"),
        ),
        // 0134 — LLM login wallet: llm_accounts (metadata only, never a
        // token) + llm_active (one active login per tool per server).
        (
            "0134_llm_accounts",
            include_str!("../../drizzle_sql/0134_llm_accounts.sql"),
        ),
        // 0135 — Thread survives a tab rename: retired sidecar names stay
        // aliases of their chat (reserved until archive / Release old
        // names), plus restored chats whose name was taken meanwhile.
        // New tables only, IF NOT EXISTS.
        (
            "0135_session_handle_aliases",
            include_str!("../../drizzle_sql/0135_session_handle_aliases.sql"),
        ),
        // 0136 — hosted-mail backup S8 B1 (prd-hostmail-backup-v1):
        // mail_server.backup_config_json (the per-box mode; NULL =
        // unconfigured) + backup_state_json (churn observer summaries) +
        // mail_backup_inventory (the latest immutable-file inventory).
        // 0135 is reserved (Thread survives tab rename); 0130 is retired.
        (
            "0136_hostmail_backup",
            include_str!("../../drizzle_sql/0136_hostmail_backup.sql"),
        ),
        // 0138 — Zen v2 custom-widget grants (prd-zen-user-widgets-v2 UWB5):
        // signed rows, one live per (garden, placement). New table only.
        (
            "0138_zen_widget_grants",
            include_str!("../../drizzle_sql/0138_zen_widget_grants.sql"),
        ),
        // 0139 — hosted-mail field fixes (0.45.1): mail_server.public_ipv4
        // (+ _at, the cached box IPv4 for the mail host's A row) and
        // outbound_json (only what K2 changed in Stalwart: mx route, DANE,
        // spam rules URL/repair, the one ACME retry). ALTER only. 0135–0138
        // are claimed by other 0.45.1 work.
        (
            "0139_mail_server_field_fixes",
            include_str!("../../drizzle_sql/0139_mail_server_field_fixes.sql"),
        ),
        // 0141 — A7: bind a remote connection to the peer's workspace id
        // (+ the handle / display name its roster showed). Columns + index
        // only; rows bind on the next roster fetch. 0135–0140 are claimed
        // by other 0.45.1 work; the integrator orders the list.
        (
            "0141_remote_connection_workspace_id",
            include_str!("../../drizzle_sql/0141_remote_connection_workspace_id.sql"),
        ),
        // 0143 — published_services.frame_ancestors: per-App framing policy
        // (`k2 publish frame`, prd-app-frame-ancestors-v1). 0135–0142 are
        // reserved for other 0.45.x work; whichever ships after 0143 is
        // renumbered 0144+ so names keep applying in release order.
        (
            "0143_published_services_frame_ancestors",
            include_str!("../../drizzle_sql/0143_published_services_frame_ancestors.sql"),
        ),
        // 0147 — K2 compute nodes (prd-k2-compute-nodes-v1 §13/§21.3): nodes,
        // grants, jobs, usage, the compute audit log, and
        // projects.agents_can_use_compute. New tables + one column.
        // 0147 shipped in 0.45.3, so 0144–0146 are retired and never used
        // (they would apply out of release order). Next numbers, assigned in
        // release order (2026-10-10): 0148–0149 vault, 0150–0153 App runtime
        // stages, 0154 Gardens local services, 0155 compute receipts/usage.
        // Superseded 2026-10-14 (0159 shipped first): the runtime is 0165+,
        // see the 0165 entry below. The integrator still orders the list
        // and renumbers on slips.
        (
            "0147_compute_nodes",
            include_str!("../../drizzle_sql/0147_compute_nodes.sql"),
        ),
        // 0148 — K2 vault: LLM keys in the main DB become `k2v://`
        // references (values move at first boot, plaintext nulled).
        // Renumbered from 0145 at integration (0147 shipped first).
        (
            "0148_vault_secret_refs",
            include_str!("../../drizzle_sql/0148_vault_secret_refs.sql"),
        ),
        // 0149 — K2 vault: the per-agent "Allow managing server-wide
        // secrets" switch (prd-k2-vault-v1 §17). Renumbered from 0146 at
        // integration: 0147 shipped first, so 0144–0146 are retired.
        (
            "0149_vault_manage",
            include_str!("../../drizzle_sql/0149_vault_manage.sql"),
        ),
        // 0156 — K2 node admin (prd-k2-node-admin-v1 §14): held admin
        // requests, node services, latest health, node admin columns and
        // projects.agents_can_operate_compute. 0156 is node admin's number
        // (0.45.5); it sits before the 0157 placeholder so names keep
        // applying in order. The integrator renumbers on slips.
        (
            "0156_compute_node_admin",
            include_str!("../../drizzle_sql/0156_compute_node_admin.sql"),
        ),
        // 0157 — Thread push prefs (prd-thread-push-notifications-v1 §4):
        // notify_workspace_prefs + notify_server_prefs. A PLACEHOLDER
        // number (TP18): 0150–0155 are reserved for later releases and
        // 0156 is claimed twice, so the integrator renumbers this to the
        // next number in release order when it lands.
        (
            "0157_notify_prefs",
            include_str!("../../drizzle_sql/0157_notify_prefs.sql"),
        ),
        // 0159 — workspace handles are never reused: retired_workspace_handles
        // + the projects delete/re-insert triggers that fill it, and
        // workspace_remote_connections.remote_workspace_gone_at (a bound
        // federation row never re-binds by name). 0158 is reserved (per-user
        // focus group proposal), so this takes 0159; the integrator
        // renumbers on slips.
        (
            "0159_workspace_handle_tombstones",
            include_str!("../../drizzle_sql/0159_workspace_handle_tombstones.sql"),
        ),
        // 0160 — agent hire through the v1 API (prd-agent-hire-templates-v1,
        // "build A only", 0.45.6): api_keys.cap_hire / hire_limits /
        // legacy_new_workspace, hire_settings (the owner-set root),
        // agent_instances + agent_instance_members (the ledger) and
        // hire_events (audit). 0158 stays reserved; the integrator
        // renumbers on slips.
        (
            "0160_agent_hire",
            include_str!("../../drizzle_sql/0160_agent_hire.sql"),
        ),
        // 0161 — team links (workspace_relations.origin_link_id + team_links)
        // and msg_deliveries for the `k2 msg who` sender check (S6/S7).
        (
            "0161_team_links_and_deliveries",
            include_str!("../../drizzle_sql/0161_team_links_and_deliveries.sql"),
        ),
        // 0162 — the per-agent "Manage K2 projects" switch
        // (projects.agents_can_manage_projects, DEFAULT 1 = today's
        // behaviour). 0160–0161 belong to the v1 hire API (0.45.6) and 0158
        // is reserved; the integrator renumbers on slips.
        (
            "0162_agents_manage_projects",
            include_str!("../../drizzle_sql/0162_agents_manage_projects.sql"),
        ),
        // 0163 — Garden v3 data sources and triggers
        // (prd-garden-v3-external-data-cards-v1, contract-sources-v1 §2).
        // 0160/0161 (hire API) and 0162 (projects switch) sit before it.
        // Its webhook-push migration takes a later number (0164 went to
        // Garden data in the 0.45.6 release order). The integrator renames
        // this to 0166+ if integ/0.46.0 (0165) lands first.
        ("0163_sources", include_str!("../../drizzle_sql/0163_sources.sql")),
        // 0164 — Garden data grants and widget authorship
        // (prd-gardens-local-services-v1 1A, contract-garden-data-v1 §2.1).
        // 0.45.6 release order: 0160–0161 hire API, 0162 projects switch,
        // 0163 Sources, 0164 this; 0165 (app_runtime_core) ships later in
        // 0.46.0. The integrator renumbers on slips (never below a number
        // already live).
        ("0164_garden_data", include_str!("../../drizzle_sql/0164_garden_data.sql")),
        // 0165 — App runtime core (prd-k2-app-runtime-v1 §9.1, stage 1):
        // seeds, apps, deployments and the hash-chained deploy_audit. New
        // tables only. Renumbered from 0150 at integration (vs-live 2 AR36):
        // 0159 shipped in 0.45.5, so 0150–0155 and 0158 are below the shipped
        // max and retired (never used; they would apply out of release order).
        // Assigned in release order (2026-10-14): 0160–0161 v1 hire API and
        // 0162 projects switch (0.45.6); 0163–0164 Garden v3; 0165 this file
        // (0.46.0); 0166+ the later runtime stages (walls, resources,
        // platform), then Gardens local services and compute receipts.
        // Never reuse a number below the current maximum. The integrator
        // renumbers on slips so names keep applying in release order.
        (
            "0165_app_runtime_core",
            include_str!("../../drizzle_sql/0165_app_runtime_core.sql"),
        ),
        // 0166 — Sew on K2 (Sew S29, K11/K12): the supervisor's singleton
        // `sew_server` row (with S32's `app_url` folded in) and the
        // per-agent "Manage Sew" switch `projects.agents_can_manage_chat`
        // (DEFAULT 0 = off). Reserved for Sew before 0168–0170 took
        // their numbers; 0.46.0 ships it in numeric order (a dev DB that ran
        // an r3 build without it applies it after 0170: additive only).
        // 0167 stays Sew's (S30, 0.46.x); never reuse it.
        ("0166_sew_server", include_str!("../../drizzle_sql/0166_sew_server.sql")),
        // 0168 — the 0.46.0 App grace release: the App-scoped key
        // (api_keys.app_service_id / app_key), the nested "…and publish
        // open Apps" switch, apps.config_json (S13), `app_widenings` (every
        // held App request: grace and egress kinds) and per-service
        // owner-token uses.
        ("0168_app_grace", include_str!("../../drizzle_sql/0168_app_grace.sql")),
        // 0169 — App egress (runtime S15, 0.46.0): per-App egress policy and
        // host list. New tables only (its held requests live in 0168's
        // `app_widenings`).
        ("0169_app_egress", include_str!("../../drizzle_sql/0169_app_egress.sql")),
        // 0170 — the 0.46.0 wall knobs on `apps` (runtime lane D: per-App
        // io.max, the process exception's devices and approval). New
        // columns only (the 0.46.1 app_walls migration folds it in).
        (
            "0170_app_walls_lite",
            include_str!("../../drizzle_sql/0170_app_walls_lite.sql"),
        ),
        // 0171 — App box services (0.46.0): an owner-approved forward into a
        // walled App for a service on this box's loopback (Sew's client API
        // and voice signalling for Hearth). Rebuilds `app_widenings` with the
        // `box_service` kind; the 0.46.1 lanes held 0171–0175 shift up one,
        // and their `app_widenings` rebuild keeps `box_service`.
        (
            "0171_app_box_services",
            include_str!("../../drizzle_sql/0171_app_box_services.sql"),
        ),
        // 0177 — `k2 publish run --probe-timeout`: per-service startup grace
        // and the tunnel "hostname not yet published" mark on
        // `published_services`. New columns only. 0172–0175 are the 0.46.1
        // runtime lanes' and 0176 the integrator's spare (plan-0461-lanes-v1);
        // the integrator renumbers on slips.
        (
            "0177_published_services_probe_timeout",
            include_str!("../../drizzle_sql/0177_published_services_probe_timeout.sql"),
        ),
        // 0178 — Changes tab v1.1 review notes (C5): `git_review_notes`.
        // New table only; renumber freely on a slip.
        (
            "0178_git_review_notes",
            include_str!("../../drizzle_sql/0178_git_review_notes.sql"),
        ),
        // 0179 — Design mode per-workspace switch (prd-browser-design-mode-v1
        // late decision): `projects.design_mode_enabled`,
        // DEFAULT 1. Took 0179 at integration (0178 is the Changes notes).
        // Additive only: renumber freely on a slip (and edit the two
        // migration-order tests below).
        (
            "0179_workspace_design_mode",
            include_str!("../../drizzle_sql/0179_workspace_design_mode.sql"),
        ),
        // 0180 — a clone carries its Threads (prd-clone-carries-threads-
        // and-vault-v1 §5.2): `overlay_imports` (one row per imported
        // conversation; pending pin settle) + `clone_proposals` (agent
        // proposals held for a person). New tables only.
        ("0180_clone_imports", include_str!("../../drizzle_sql/0180_clone_imports.sql")),
        // 0181 — agents run Gardens end to end (0.46.0): the per-agent
        // "Manage Gardens and data sources" switch
        // (projects.agents_can_manage_gardens, DEFAULT 0), the vault scope
        // of a source's bound secret (sources.secret_workspace) and the
        // Garden/widget proposal queue (zen_proposals). Additive only.
        ("0181_gardens_manage", include_str!("../../drizzle_sql/0181_gardens_manage.sql")),
        // 0183 — the 0.46.1 App door (lane 2: S19, S20, S42): rebuilds
        // `app_widenings` with every 0.46.1 kind (0168's CHECK can't be
        // altered; nothing references the table) and adds apps.suspended_*,
        // approved_caps_json and quota_json. Keeps 0171's `box_service` kind.
        // 0.46.1 lanes hold 0182–0185 (wall, door, data, sdk); 0183 is lane 2.
        ("0183_app_door", include_str!("../../drizzle_sql/0183_app_door.sql")),
        // 0188 — OAuth v2 for linked inboxes (prd-app-mail-calendar-
        // surfaces-v1 MCS1): features, granted scopes, the minting client,
        // the account check's tenant/kind/time on mail_external_inboxes.
        // ALTER only. The PRD's placeholder was 0187, which is Sew S30's
        // (MCS-A2); renumber freely at integration (and edit the
        // migration-order tests below).
        ("0188_mail_oauth_v2", include_str!("../../drizzle_sql/0188_mail_oauth_v2.sql")),
        // 0189 — Thread push previews (0.46.1): `push_devices.previews`,
        // nullable (NULL = on). 0182–0188 are taken on other 0.46.1 lanes;
        // additive only, renumber freely on a slip (and edit the
        // migration-order tests below).
        ("0189_push_device_previews", include_str!("../../drizzle_sql/0189_push_device_previews.sql")),
        // 0190 — thread-read-v1 (0.46.1): per-person read cursors and
        // mutes (`read_cursors`, `read_people`), project chat `seq` +
        // `author_kind`, `project_groups.last_msg_seq`; the owner starts
        // fully read. Additive only.
        ("0190_thread_read", include_str!("../../drizzle_sql/0190_thread_read.sql")),
        // 0193 — Homes sync between a person's devices (homes-sync-v1,
        // 0.46.1): `homes_items` (per-item last-writer-wins records with
        // tombstones and merge redirects), `homes_people` (cursor + tombstone
        // floor), `homes_devices`. New tables only. 0188–0192 belong to the
        // other 0.46.1 lanes (0190 = unread); renumber freely on a slip.
        ("0193_homes_sync", include_str!("../../drizzle_sql/0193_homes_sync.sql")),
        // 0194 — agents manage compute nodes (0.46.1):
        // the per-agent "Allow managing compute nodes" switch
        // (projects.agents_can_manage_compute, DEFAULT 0). Additive only:
        // 0182–0193 are held by other 0.46.1 lanes; renumber freely on a
        // slip (and edit the migration-order tests below).
        ("0194_compute_manage", include_str!("../../drizzle_sql/0194_compute_manage.sql")),
        // 0195 — a phone's push registration ends with the login session
        // that made it (0.46.3): nullable `push_devices.session_sid` (the
        // `cu_…` session id, never the token) + its index. Additive only;
        // renumber freely on a slip (and edit the migration-order tests).
        ("0195_push_device_session", include_str!("../../drizzle_sql/0195_push_device_session.sql")),
        // 0197 — per-agent App permissions (prd-agent-app-permissions-v1
        // rev 2, slice A; 0.46.3): switch 2
        // (`projects.agents_can_manage_apps_full`, DEFAULT 0), the cores
        // list (`projects.app_cores`, DEFAULT '[]'; upgraded rows that had
        // the old switch on get the cores their Apps use) and the one-time
        // review list (`app_access_review`, Q4). 0196 belongs to another
        // 0.46.3 lane; renumber freely on a slip (and edit the
        // migration-order tests below).
        ("0197_agent_app_permissions", include_str!("../../drizzle_sql/0197_agent_app_permissions.sql")),
        // 0201 — several Postgres majors per server (prd-pg17-and-db-
        // upgrade-v1 rev 2; 0.46.3): `sql_clusters` (one row per cluster,
        // backfilled with the 5432 cluster `enable` read), `sql_moves`
        // (one row per database move), `sql_databases.cluster_major` +
        // move/rollback columns (backfilled from `installed_major`),
        // `sql_server.default_major` (NULL = 17) and the per-agent switch
        // `projects.agents_can_upgrade_postgres`. 0198–0200 are free on
        // every 0.46.3 lane (vs-live V23); renumber freely on a slip.
        ("0201_pg_majors", include_str!("../../drizzle_sql/0201_pg_majors.sql")),
        // 0211 — end-to-end encrypted pushes (prd-e2e-push-v1 rev 2, 0.46.3):
        // `push_device_keys` (a phone's P-256 public key + PSK, the replay
        // counter, 60-day expiry; FK ON DELETE CASCADE) and the owner's
        // per-device `push_devices.e2e_override`. Additive, no backfill.
        // 0198–0210 are reserved by other 0.46.3 lanes; renumber freely on a
        // slip (and edit the migration-order tests below).
        ("0211_push_device_keys", include_str!("../../drizzle_sql/0211_push_device_keys.sql")),
        // 0213 — App users' personal wallets (prd-app-user-llm-logins-v1
        // rev 2; 0.46.3): wallet items, the person pin, personal-agent marks
        // and per-App wallet settings. Additive tables only; no secret is
        // ever stored here. 0198–0212 belong to other 0.46.3 lanes;
        // renumber freely on a slip (and edit the migration-order tests).
        ("0213_person_wallets", include_str!("../../drizzle_sql/0213_person_wallets.sql")),
        // 0214–0216 — one node, many servers (prd-compute-shared-queue-v1
        // §11.2; 0.46.3): the server's mirror of its share on each node
        // (`compute_nodes.role/shared/owner_label/share_json/share_at`), jobs
        // waiting in a shared node's queue (`compute_jobs.class/est_secs/
        // node_queued/node_pos/…/withdraws/withdrawn_at`) and, owner side,
        // the node's server list (`compute_node_servers`). Additive only:
        // 0201–0213 are held by other 0.46.3 lanes; renumber freely on a
        // slip (and edit the migration-order tests below).
        ("0214_compute_node_share", include_str!("../../drizzle_sql/0214_compute_node_share.sql")),
        ("0215_compute_jobs_node_queue", include_str!("../../drizzle_sql/0215_compute_jobs_node_queue.sql")),
        ("0216_compute_node_servers", include_str!("../../drizzle_sql/0216_compute_node_servers.sql")),
        // 0218 — permission cards (prd-agent-settings-cards-v1 rev 3.1;
        // 0.46.3 Beta): the per-agent switch column
        // `projects.agents_can_request_permissions` (DEFAULT 0; deliberately
        // not on `Project`) and the `permission_requests` /
        // `permission_notes` tables. Additive only;
        // nothing reads them while the switches are off. 0214–0216 are
        // compute sharing; 0217 is free (the disk guard has no migration).
        ("0218_permission_cards", include_str!("../../drizzle_sql/0218_permission_cards.sql")),
        // 0219 — Garden access, one list per Garden (prd-garden-access-v1
        // slice A1; behind the default-off `gardenAccess` switch): the list
        // (`zen_garden_access`, indexed by workspace), its grant/removal log,
        // who made each Garden, and the asks store for K2's card. Additive;
        // empty until the switch's first off→on runs the G4 pass. The store
        // is `crate::zen::garden_access`.
        ("0219_garden_access", include_str!("../../drizzle_sql/0219_garden_access.sql")),
        // 0220 — daemon-run scheduled jobs, `k2 job` (prd-vault-gaps-v1
        // item 5; 0.46.4): `jobs`, the `job_runs` audit trail and the
        // one-row `job_settings` (pause all). Additive; empty until a job is
        // added. The store is `crate::jobs`.
        ("0220_jobs", include_str!("../../drizzle_sql/0220_jobs.sql")),
        // 0221 — App runtime update continuity
        // (prd-app-runtime-update-continuity-v1 §7, 0.46.4): the structured
        // failure code S1 reads (`deployments.error_code`) and S2/S3's
        // re-host policy, warm instance, fingerprint and readiness columns.
        // Additive; after 0220 (`k2 job`).
        ("0221_app_rehost", include_str!("../../drizzle_sql/0221_app_rehost.sql")),
        // 0217 — CPU and memory trends for box usage
        // (prd-app-resources-disk-guard-v1 Slice B; 0.46.4): one additive
        // table, `app_resource_samples` (a minute row kept 24 h, an hourly
        // average + peak kept 30 days, per box / App / --cmd service). The
        // number was held for Slice B since 0.46.3; it runs after 0219 and
        // 0220 because 0.46.3 databases already have 0218 and 0219. The store is
        // `crate::resource_samples`.
        ("0217_app_resource_samples", include_str!("../../drizzle_sql/0217_app_resource_samples.sql")),
        // 0223 — folder-trust decisions (prd-security-sweep-0464-v1 SS9;
        // 0.46.4): `folder_trust`, one row per repo scope (git common dir)
        // or folder: the person's decision on a risky folder, the scan
        // fingerprint it covers, which trust entries K2 wrote, and the open
        // card. Every 0.46.3 registered path starts `k2_granted = 1` (A4).
        // 0222 (per-App Postgres dual-run) applies after this. The store
        // is `crate::cli_folder_trust::gate`.
        ("0223_folder_trust", include_str!("../../drizzle_sql/0223_folder_trust.sql")),
        // 0222 — live dual-run of one database (prd-app-pg-choice-dualrun-v1
        // §8, PA42; 0.46.4): one additive table, `sql_dual_runs` (a run lives
        // for days; the cut-over is an ordinary `sql_moves` row with method
        // `dual`). Empty until the owner starts a `k2 db upgrade --live`.
        // After 0217. The store is `k2-daemon` `sql::pgmove::dual`.
        ("0222_pg_dual_runs", include_str!("../../drizzle_sql/0222_pg_dual_runs.sql")),
        // 0225 — "Let this agent manage its Apps' users" (`apps.manage-users`):
        // `projects.agents_can_manage_app_users`, DEFAULT
        // 0. Additive. 0224 is reserved for compute rollouts.
        ("0225_app_users_switch", include_str!("../../drizzle_sql/0225_app_users_switch.sql")),
        // 0226 — App handover (prd-app-handoff-v1 rev 2; 0.46.5): one
        // additive table per handover (`app_handovers`: the plan the card
        // showed, its state, the undo journal) and the per-service ref
        // aliases (`app_ref_aliases`) that let an immutable Seed's
        // `k2v://ws/<old>/NAME` resolve in the new workspace. Releases the
        // never-created 0199 reservation. After 0225 (App grants). The store is
        // `crate::deploy::handover`.
        ("0226_app_handovers", include_str!("../../drizzle_sql/0226_app_handovers.sql")),
        // 0227 — Email Notifications (prd-email-notifications-core-v1 §5.1,
        // E6/E25; 0.46.5): senders (never `mail_addresses` rows, E1), SMTP
        // relays (passwords in the vault, E12), per-App state, the
        // metadata-only send log, idempotency keys and the one settings row.
        // Additive; empty until the owner adds a sender. 0224 (compute
        // rollouts), 0225 (the App users switch) and 0226 (App handover, which
        // runs before it) are held by other lanes; 0228/0229 are Routines'. The store is
        // `crate::email_notify`.
        ("0227_email_notifications", include_str!("../../drizzle_sql/0227_email_notifications.sql")),
        // 0230 — compute job tiers (prd-compute-job-tiers-v1, 0.46.5):
        // `compute_jobs.tier` (gate rows become `ci`), `tier_asked`,
        // `submitter`, `supersede_key`; `compute_node_grants.allow_ci`
        // (DEFAULT 0, nobody granted). Additive. 0226 (handover) and 0227
        // (email) run before it; 0228/0229 stay Routines' (vs-live T16: 0229
        // renumbers above 0230 if it ships after it).
        ("0230_compute_job_tiers", include_str!("../../drizzle_sql/0230_compute_job_tiers.sql")),
        // 0231 — the manifest is part of a widget's version
        // (prd-widget-size-and-shared-libs-v1 vs-live L1, S0; 0.46.5): two
        // additive tables, `zen_version_carry_runs` (one row: the one-time
        // carry of old signatures to the new hashes ran) and
        // `zen_version_carry` (what it carried, and how each live manifest
        // differs from the signed one). 0226–0230 are 0.46.5's other
        // lanes (0227 runs before it). The pass is `crate::zen::version_carry`.
        ("0231_zen_version_carry", include_str!("../../drizzle_sql/0231_zen_version_carry.sql")),
        // 0233 — mobile development (prd-mobile-dev-v1 vs-live M-A11,
        // 0.46.6): `projects.agents_can_use_sim` (DEFAULT 0, "Allow mobile
        // devices" off), `sim_sessions` (one device per workspace) and
        // `sim_audit`. Additive. The store is `crate::sim::store`.
        ("0233_sim_switch", include_str!("../../drizzle_sql/0233_sim_switch.sql")),
        // 0232 — files on ticket messages (prd-ticket-attachments-v1 TK1,
        // 0.46.6): `feedback_comments.attachments_json`, a nullable JSON
        // array of Thread attachments (NULL = none). ADD COLUMN only;
        // `feedback` is never rebuilt. It landed after 0233 (mobile), so it
        // runs after it, in landing order (like 0217 after 0220/0221); 0234
        // (Sew S30) and 0242 (App custom domains) follow. The store is
        // `crate::feedback`.
        ("0232_ticket_attachments", include_str!("../../drizzle_sql/0232_ticket_attachments.sql")),
        // 0234 — Sew chat for agents, S30 core (plan-sew-s30-s32-on-k2-v1
        // K16/K18; 0.46.6): per-Space agent access, the write-attempt audit,
        // the approval queue, the per-box chat policy and the people who let
        // agents post as them. Built as 0167 (2026-10-15), held as 0209 for 0.46.4;
        // renumbered 0234 because boxes are already at 0.46.5's 0231; it
        // lands after 0233 (mobile) and 0232 (ticket attachments) and runs
        // after them, in landing order. The "Manage Sew" switch is S29's 0166.
        // New tables only: renumber freely on a slip (and edit the
        // migration-order tests below).
        ("0234_sew_chat", include_str!("../../drizzle_sql/0234_sew_chat.sql")),
        // 0240 — compute queue "N of M" (prd-compute-job-tiers-v2 L6,
        // 0.46.6): `compute_jobs.node_of`, the size of the shared node's
        // queue a node-queued job waits in. ADD COLUMN only. Provisional
        // number: renumber at integration (Ops - Migration numbers).
        ("0240_compute_queue_of", include_str!("../../drizzle_sql/0240_compute_queue_of.sql")),
        // 0241 — compute job tiers v2 (prd-compute-job-tiers-v2 L3,
        // 0.46.6): `compute_node_grants.submitter_max_running` (DEFAULT 0 =
        // off). ADD COLUMN only. Provisional number: renumber at
        // integration (Ops - Migration numbers).
        ("0241_compute_submitter_cap", include_str!("../../drizzle_sql/0241_compute_submitter_cap.sql")),
        // 0242 — custom domains that serve an App (prd-app-custom-domains-v1
        // §5, vs-live CD-A4; 0.46.6): additive columns on `domain_names`
        // (state, TXT proof token, last check, path, primary, last error,
        // failing-since). Existing `app:` rows are grandfathered `external`;
        // names bound afterwards start at `waiting_dns`. Built as 0236,
        // renumbered 0242 at landing: it runs after 0233, 0232, 0234, 0240
        // and 0241, in landing order. The store is `crate::domains`
        // (`AppDomain`).
        ("0242_app_custom_domains", include_str!("../../drizzle_sql/0242_app_custom_domains.sql")),
        // 0244 — verified addresses (prd-email-notifications-part2-v1 §4 V,
        // 0.46.6): `email_verified_addresses` (a confirm link before K2
        // mails an address on someone's behalf) and `email_verified_stops`
        // (each mail's own stop link). New tables only. 0242–0243 are held
        // by lanes in flight; renumber freely on a slip (and edit the
        // migration-order tests). The store is `crate::email_verify`.
        ("0244_email_verified_addresses", include_str!("../../drizzle_sql/0244_email_verified_addresses.sql")),
        // 0245 — delivery outcomes, suppressions and sender pauses
        // (prd-email-notifications-part2-v1 §4 N6, 0.46.6). New tables only;
        // renumber freely on a slip (and edit the migration-order tests). The
        // store is `crate::email_outcomes`.
        ("0245_email_notify_outcomes", include_str!("../../drizzle_sql/0245_email_notify_outcomes.sql")),
        // 0246 — a send-only apex sender's envelope account
        // (prd-email-notifications-part2-v1 §4 N7, 0.46.6):
        // `email_senders.envelope_address`. ADD COLUMN only; renumber freely
        // on a slip (and edit the migration-order tests).
        ("0246_email_sender_envelope", include_str!("../../drizzle_sql/0246_email_sender_envelope.sql")),
        // 0247 — agent email notices (prd-email-notifications-part2-v1
        // §4 N10, 0.46.6): `email_agent_senders`, `email_notice_mutes` and
        // `email_notify_log.project_id`. Additive; renumber freely on a slip
        // (and edit the migration-order tests).
        ("0247_email_agent_notices", include_str!("../../drizzle_sql/0247_email_agent_notices.sql")),
        // 0248 — the mail server's delivery webhook link
        // (prd-email-notifications-part2-v1 §4 N6, vs-live EN-A25/EN-A27,
        // 0.46.6): `email_notify_queue` (queue id → log id, kept 7 days).
        // New table only; renumber freely on a slip (and edit the
        // migration-order tests).
        ("0248_email_notify_queue", include_str!("../../drizzle_sql/0248_email_notify_queue.sql")),
        // 0250 — the pinned Mobile tab switch (0.46.7):
        // `projects.mobile_tab_enabled`, nullable (NULL = auto). ADD COLUMN
        // only; renumber freely on a slip (and edit the migration-order tests).
        ("0250_workspace_mobile_tab", include_str!("../../drizzle_sql/0250_workspace_mobile_tab.sql")),
        // 0251 — Workbench W1, worktree sidecars (research-t3code-ui-as-
        // garden-v1-vs-live E1/E5/E6/E9, 0.46.7): the worktree, base, land
        // and retire columns on `workspace_tab_sessions`. ADD COLUMN only;
        // renumber freely on a slip (and edit the migration-order tests).
        // The store is `crate::worktree_task::store`.
        ("0251_sidecar_worktrees", include_str!("../../drizzle_sql/0251_sidecar_worktrees.sql")),
        // 0252 — bigger sealed push buckets (push-e2e-v2, 0.46.7, K2):
        // `push_device_keys.v` (the format a phone can open) and
        // `push_relay_caps.s2`. Additive columns; renumber freely on a slip
        // (and edit the migration-order tests).
        ("0252_push_e2e_v2", include_str!("../../drizzle_sql/0252_push_e2e_v2.sql")),
        // 0253 — `k2 publish` visibility (prd-publish-visibility-and-dev-mode-v1
        // PV-1, vs-live PA-6/PA-13, 0.46.7): `site_visibility` (no row =
        // private), sessions, one-time codes, PIN limits; today's tunnelled
        // services stay public. New tables only; renumber freely on a slip
        // (and edit the migration-order tests). The store is
        // `crate::site_visibility`.
        ("0253_site_visibility", include_str!("../../drizzle_sql/0253_site_visibility.sql")),
        // 0254 — `k2 publish run --dev`'s process state
        // (prd-publish-visibility-and-dev-mode-v1 DM-5, DM-6, 0.46.7):
        // caps and the idle-stop mark on `published_services`. ADD COLUMN
        // only; renumber freely on a slip (and edit the migration-order tests).
        ("0254_publish_dev_process", include_str!("../../drizzle_sql/0254_publish_dev_process.sql")),
        // 0255 — an App's update feed (prd-tauri-core-0467-v1 TC-7, 0.46.7):
        // keys, releases, artifacts, channels and their log, check-in
        // counts. New tables only; renumber freely on a slip (and edit the
        // migration-order tests). The store is `crate::app_updates::store`.
        // (Built as 0249; renumbered to 0255 at integration so it runs after
        // 0250–0254, never out of order.)
        ("0255_app_updates", include_str!("../../drizzle_sql/0255_app_updates.sql")),
        // 0256 — hosted mail forwarding to outside addresses
        // (prd-hostmail-external-forwarding-v1, vs-live FW-A5/FW-A6/FW-A8,
        // 0.46.7): `mail_forwards`, `mail_forward_events`,
        // `mail_forward_queue`, `mail_forward_outcomes` and
        // `mail_addresses.person_principal`. New tables + one ADD COLUMN;
        // renumber freely on a slip (and edit the migration-order tests).
        // The store is `crate::mail_forward`.
        ("0256_mail_forwards", include_str!("../../drizzle_sql/0256_mail_forwards.sql")),
        // 0257 — prompt stash sync between a person's devices (stash-sync-v1,
        // 0.46.7): `stash_items` (per-record last-writer-wins JSON records
        // with tombstones) and `stash_people` (cursor + tombstone floor).
        // Devices are the Homes registry (0193). New tables only; 0256 is
        // held by the external-forwarding lane. Renumber freely on a slip
        // (and edit the migration-order tests).
        ("0257_stash_sync", include_str!("../../drizzle_sql/0257_stash_sync.sql")),
        // 0258 — project chat post idempotency (post-idempotency-v1, 0.46.8):
        // `project_group_client_ids` (sender namespace + clientMsgId → the
        // message, swept after 24 h) and `project_group_messages.client_msg_id`
        // (the echo). New table + one ADD COLUMN; renumber freely on a slip
        // (and edit the migration-order tests). Thread keys live in redb.
        ("0258_client_msg_ids", include_str!("../../drizzle_sql/0258_client_msg_ids.sql")),
        // 0259 — custom domains through K2's relays, Path B
        // (prd-custom-domains-path-b-0467-v1 PB-3, vs-live PB-A15, 0.46.8):
        // `domain_names.relay_state`, `relay_error`, `relay_checked_at` (this
        // box's claim at K2 Connect's control plane). ADD COLUMN only;
        // renumber freely on a slip (and edit the migration-order tests).
        // The store is `crate::domains` (`AppDomain`).
        ("0259_custom_domain_relay", include_str!("../../drizzle_sql/0259_custom_domain_relay.sql")),
        // 0260 — several destinations per hosted mailbox, and opt-out outside
        // forwards (0.46.8): one live `mail_forwards` row
        // per (mailbox, destination), plus `notice_state`, `notice_at`. New
        // index + ADD COLUMN only; renumber freely on a slip (and edit the
        // migration-order tests). The store is `crate::mail_forward`.
        ("0260_mail_forward_destinations", include_str!("../../drizzle_sql/0260_mail_forward_destinations.sql")),
        // 0261 — `mail_outbound.reply_to_json` (`k2 mail send --reply-to`,
        // 0.46.8). ADD COLUMN only; renumber freely on a slip (and edit the
        // migration-order tests).
        ("0261_mail_outbound_reply_to", include_str!("../../drizzle_sql/0261_mail_outbound_reply_to.sql")),
        // 0262 — how much one mailbox may forward, the owner's numbers
        // (0.46.8): `mail_server.forward_copies_per_day`,
        // `forward_copies_per_hour`. ADD COLUMN only; renumber freely on a slip
        // (and edit the migration-order tests).
        ("0262_mail_forward_volume", include_str!("../../drizzle_sql/0262_mail_forward_volume.sql")),
        // 0263 — "Can refresh its own pinned chat" (0.46.8): one ADD COLUMN,
        // read on its own. Renumber freely on a slip (and edit the
        // migration-order tests).
        ("0263_chat_refresh_switch", include_str!("../../drizzle_sql/0263_chat_refresh_switch.sql")),
        // 0264 — profile pictures for K2's own people (0.46.8): one new
        // table, `person_pictures`. Renumber freely on a slip (and edit the
        // migration-order tests). The store is `crate::person_picture`.
        ("0264_person_pictures", include_str!("../../drizzle_sql/0264_person_pictures.sql")),
        // 0267 — the delivery lanes' journal (0.46.9): one new table,
        // `delivery_journal`, so a queued Thread / project chat delivery
        // survives a daemon restart. 0265 and 0266 are held by other
        // branches. Renumber freely on a slip (and edit the migration-order
        // tests). The store is `crate::delivery_journal`.
        ("0267_delivery_journal", include_str!("../../drizzle_sql/0267_delivery_journal.sql")),
        // 0268 — Sew's off-box copy through the box's own backup (0.46.9):
        // `sew_server` rebuilt so `ship_kind` may be 'box-backup' (0166's
        // CHECK allowed 'none'/'dir'). 0265-0267 are other 0.46.9 branches';
        // renumber freely on a slip (and edit the migration-order tests).
        ("0268_sew_ship_box_backup", include_str!("../../drizzle_sql/0268_sew_ship_box_backup.sql")),
        // 0269 — App client logs (0.46.9, app-client-logs-v1): two new
        // tables, `app_client_logs` and `app_client_log_settings`. Renumber
        // freely on a slip (and edit the migration-order tests). The store
        // is `crate::app_client_logs`.
        ("0269_app_client_logs", include_str!("../../drizzle_sql/0269_app_client_logs.sql")),
        // 0270 — k2-node rollouts (prd-compute-update-continuity-v1 §5.10,
        // §8, 0.46.9): two new tables, `compute_node_rollouts` and
        // `compute_node_rollout_nodes`. Was reserved as 0224 (never used;
        // below live numbers now). 0269 is another branch's. Renumber
        // freely on a slip (and edit the migration-order tests). The store
        // is `crate::compute::rollout`.
        ("0270_compute_node_rollouts", include_str!("../../drizzle_sql/0270_compute_node_rollouts.sql")),
        // 0271 — compute package requests (0.46.9, self-serve environments):
        // one table, the card's batch and the node's relay. 0269/0270 are
        // other 0.46.9 branches'; renumber freely on a slip (and edit the
        // migration-order tests).
        ("0271_compute_pkg_requests", include_str!("../../drizzle_sql/0271_compute_pkg_requests.sql")),
        // 0272 — compute git access (0.46.9, GH#78): `compute_git_grants`
        // and `compute_git_credentials`. Renumber freely on a slip (and edit
        // the migration-order tests). The store is `crate::compute::git`.
        ("0272_compute_git_access", include_str!("../../drizzle_sql/0272_compute_git_access.sql")),
        // 0273 — `k2 ci` (0.46.10, prd-ci-on-compute-for-clients-v1 C6a):
        // `ci_workspaces`, `ci_seen`, `ci_runs` and `ci_checks`. Renumber
        // freely on a slip (and edit the migration-order tests). The store
        // is `crate::ci`.
        ("0273_ci", include_str!("../../drizzle_sql/0273_ci.sql")),
        // 0274 — node rosters, lanes, seats, signer pairing (0.46.10,
        // prd-ci-on-compute-for-clients-v1 C1 + C3a). Renumber freely on a
        // slip (and edit the migration-order tests). The store is
        // `crate::compute::trust`.
        ("0274_compute_node_roster", include_str!("../../drizzle_sql/0274_compute_node_roster.sql")),
        // 0275 — the lane template a seat's owner sent with its offer
        // (0.46.10, prd-ci-on-compute-for-clients-v1 C3b): the client's
        // controller checks the lane's `secrets` and `isolation` before it
        // seals a lane secret (V25). Renumber freely on a slip (and edit
        // the migration-order tests). The store is `crate::compute::trust`.
        ("0275_compute_seat_lane", include_str!("../../drizzle_sql/0275_compute_seat_lane.sql")),
        // 0276 — GPU jobs (0.46.11, prd-compute-gpu-jobs-v1 S1):
        // `compute_node_grants.allow_gpu` (owner or Admin only, off by
        // default). Renumber freely on a slip (and edit the migration-order
        // tests). The store is `crate::compute::store`.
        ("0276_compute_gpu_grant", include_str!("../../drizzle_sql/0276_compute_gpu_grant.sql")),
        // 0277 — the pre-allocated id of a main chat that has not started
        // (`workspace::resume_chat`): only that id may ever be replaced when
        // its conversation is absent. Renumber freely on a slip (and edit the
        // migration-order tests).
        ("0277_workspace_sessions_unstarted_id", include_str!("../../drizzle_sql/0277_workspace_sessions_unstarted_id.sql")),
        // 0278 — one-time Reminders and the `kind` column (0.46.11,
        // prd-routines-reminders-and-agent-mail-v1 R1). Additive, plus the
        // W4 repair of frequency='scheduled' rows. Renumber freely on a slip
        // (and edit the migration-order tests).
        ("0278_heartbeat_reminders", include_str!("../../drizzle_sql/0278_heartbeat_reminders.sql")),
        // 0279 — agent mail notifications (0.46.11): the settings, inbox
        // choices, VIP list, per-inbox cursors and the notice log. Tables
        // only. Renumber freely on a slip (and edit the migration-order
        // tests).
        ("0279_mail_watch", include_str!("../../drizzle_sql/0279_mail_watch.sql")),
        // 0280 — named Postgres clusters (0.46.11, prd-named-pg-clusters-v1):
        // `sql_databases.cluster_name`, `sql_clusters.owner_project` and
        // `wal_archive`. Renumber freely on a slip (and edit the
        // migration-order tests). The reader is k2-daemon `sql::cluster`.
        ("0280_pg_named_clusters", include_str!("../../drizzle_sql/0280_pg_named_clusters.sql")),
        // 0281 — the remote desktop tab (0.46.11, prd-remote-desktop-tab-v1
        // D1): the switch and hide-list (`desktop_settings`, Owner only, not
        // AppSettings) and Member grants keyed by login id
        // (`desktop_grants`). 0278–0280 belong to other lanes. Renumber
        // freely on a slip (and edit the migration-order tests). The store
        // is `crate::desktop`.
        ("0281_desktop", include_str!("../../drizzle_sql/0281_desktop.sql")),
        // 0282 — a project's default view (0.46.11, prd-projects-threads-v1
        // §4.1): `project_groups.default_view`, 'thread' for every row.
        // 0282 is reserved by K2 (0278–0281 belong to other branches); edit
        // the migration-order tests if it moves. The store is
        // `crate::project_groups`.
        ("0282_project_group_default_view", include_str!("../../drizzle_sql/0282_project_group_default_view.sql")),
        // 0283 — the Org Chart (0.46.11, prd-org-chart-v1): orgs, members,
        // heads, lines, positions, bulletins, read state, night runs and
        // reach asks, plus `projects.agents_can_manage_org_chart`. 0283 is
        // reserved for it (0280–0281 belong to other branches); edit the
        // migration-order tests if it moves. The store is `crate::org_chart`.
        ("0283_org_chart", include_str!("../../drizzle_sql/0283_org_chart.sql")),
        // 0284 — the mailbox access log (0.46.11, prd-ocmail-admin-in-k2-v1
        // OA0): `mail_reader_audit`, one row per inbox a login or the owner
        // token reaches through a named workspace. Table only. 0283 is the
        // Org Chart's branch; renumber freely on a slip (and edit the
        // migration-order tests).
        ("0284_mail_reader_audit", include_str!("../../drizzle_sql/0284_mail_reader_audit.sql")),
        // 0285 — Send feedback to K2 (0.46.11, prd-k2-product-feedback-v1
        // PF15): the daemon's outbox for feedback to Alakazam Labs and a
        // person's remembered diagnostics choice. 0280, 0281, 0283 and 0284
        // belong to other branches. Renumber freely on a slip (and edit the
        // migration-order tests). The store is
        // `crate::product_feedback::store`.
        ("0285_product_feedback", include_str!("../../drizzle_sql/0285_product_feedback.sql")),
        // 0286 — the node key chain and the taint memory (0.46.11, the 11-07
        // trust review H2 + M4). Tables only. Renumber freely on a slip
        // (and edit the migration-order tests). The store is
        // `crate::compute::trust`.
        ("0286_compute_key_chain", include_str!("../../drizzle_sql/0286_compute_key_chain.sql")),
        // 0287 — `k2 ci release` / `k2 ci evidence` (0.46.11, prd-ci-on-
        // compute-for-clients-v1 C5 + C6b) and `k2 app updates push
        // --evidence` (C8): release columns on `ci_runs` / `ci_checks`, and
        // `app_update_evidence`. 0285 is feedback, 0286 the CI trust fixes;
        // renumber freely on a slip (and edit the migration-order tests).
        // The stores are `crate::ci` and `crate::ci_release`.
        ("0287_ci_release", include_str!("../../drizzle_sql/0287_ci_release.sql")),
        // 0288 — who linked each linked inbox (0.46.11, prd-ocmail-admin-in-
        // k2-v1 OA3): `mail_external_inboxes.linked_by_principal`, so the mail
        // reader shows a Member their own linked inboxes. Column only. 0287
        // is the CI release branch's. Renumber freely on a slip (and edit
        // the migration-order tests).
        ("0288_mail_linked_by", include_str!("../../drizzle_sql/0288_mail_linked_by.sql")),
        // 0289 — a screenshot a person attached to Send feedback to K2
        // (0.46.11, prd-feedback-screenshot-v1 §5.4): `screenshot_meta` on
        // the outbox and `product_feedback_screenshots`. 0289 is reserved by
        // K2 (0288 is the OCmail reader's); renumber only with K2 (and edit
        // the migration-order tests). The store is
        // `crate::product_feedback::store`.
        ("0289_product_feedback_screenshot", include_str!("../../drizzle_sql/0289_product_feedback_screenshot.sql")),
        // 0290 — the setup checklist (prd-setup-checklist-v1, C1): one row
        // per person (hidden, skipped rows, finished) and the one-row
        // existing-install cutoff. 0287 and 0288 are 0.46.11's, and 0289 is
        // another branch's. Renumber freely on a slip (and edit the
        // migration-order tests).
        // The store is `crate::first_run`.
        ("0290_first_run", include_str!("../../drizzle_sql/0290_first_run.sql")),
        // 0292 — drafted replies K2 tracks (0.46.11, the mail reader shows an
        // agent's draft at the top of its thread): `mail_drafts`, metadata
        // only (the draft lives in the mailbox). 0289/0290 are reserved for
        // other lanes, 0291 maybe the App database door's. Renumber freely
        // on a slip (and edit the migration-order tests).
        ("0292_mail_drafts", include_str!("../../drizzle_sql/0292_mail_drafts.sql")),
        // 0293 — Kessel at first run (prd-setup-checklist-v1 §10, C7/C10): the
        // one-row `orchestrator` seat and the per-person dismissal of the
        // "Meet Kessel" offer. 0291 is another branch's (reserved by K2,
        // 11-10) and 0292 is 0.46.11's. Renumber freely on a slip (and edit the
        // migration-order tests).
        // The store is `crate::orchestrator`.
        ("0293_orchestrator", include_str!("../../drizzle_sql/0293_orchestrator.sql")),
        // 0294 — an App's database connections (0.46.11,
        // prd-app-database-integrations-v1 S2, `k2 app db connect`): which
        // box database each App is connected to, its own roles there, the
        // vault secrets granted to it (names only) and the last live check.
        // 0291 and 0293 are other lanes'. Renumber freely on a slip (and
        // edit the migration-order tests). The writer is k2-daemon's
        // `apps::db_connect`.
        ("0294_app_db_connections", include_str!("../../drizzle_sql/0294_app_db_connections.sql")),
        // 0295 — CI test history and flaky detection
        // (prd-compute-blacksmith-class-v1 T1): non-passing cases per check
        // job, a rolling row per test per check, and what was recorded per
        // job. 0296–0298 are reserved for the same PRD's other slices.
        // Renumber freely on a slip (and edit the migration-order tests).
        // The writer is k2-daemon's `ci_engine` (`crate::ci_tests`).
        ("0295_ci_test_history", include_str!("../../drizzle_sql/0295_ci_test_history.sql")),
        ("0296_compute_job_stats", include_str!("../../drizzle_sql/0296_compute_job_stats.sql")), // O2 job stats: crate::compute::job_stats
        // 0297 — CI monitors (prd-compute-blacksmith-class-v1 O1): how this
        // server wants to hear about a workspace's CI (fail streaks, slow
        // checks, long queue waits, newly flaky tests). B2's trusted branches
        // moved to 0300. Renumber freely on a slip. The store: `crate::ci_monitors`.
        ("0297_ci_monitors", include_str!("../../drizzle_sql/0297_ci_monitors.sql")),
        // 0299 — hiring and sidecars become two switches (0.46.12):
        // `projects.agents_can_hire_agents` ("Let this agent hire agents"),
        // on wherever 0132's `agents_can_manage_agents` was on. That column
        // now means only "Let this agent manage its sidecars". 0295–0298
        // are another arc's. Renumber freely on a slip (and edit the
        // migration-order tests).
        ("0299_agents_hire", include_str!("../../drizzle_sql/0299_agents_hire.sql")),
        // 0300 — the trusted branches of a workspace's CI cache
        // (prd-compute-blacksmith-class-v1 B2, §4.1.5) and the remote they
        // are pinned to: four nullable columns on `ci_workspaces`. Renumber
        // freely on a slip (and edit the migration-order tests). The store
        // is `crate::ci`.
        ("0300_ci_trusted_branches", include_str!("../../drizzle_sql/0300_ci_trusted_branches.sql")),
        // 0301 — "Allow a virtual desktop" (0.46.12,
        // prd-linux-virtual-desktop-v1 LD-38): `projects.agents_can_use_desktop`,
        // beside 0233's "Allow mobile devices". 0295–0300 are other arcs'
        // that landed after it (0.46.13): the runner applies every migration
        // not yet recorded, by name, in list order, so a gap or a lower
        // number landing later is fine. Renumber freely on a slip (and edit
        // the migration-order tests).
        ("0301_desktop_agents", include_str!("../../drizzle_sql/0301_desktop_agents.sql")),
        // 0302 — the view one agent's tile opens in on a project's
        // dashboards (0.46.13): `project_group_members.default_view`, NULL =
        // follow the project's 0282 `default_view`. 0300/0301 are reserved
        // for other branches. Renumber freely on a slip (and edit the
        // migration-order tests). The store is `crate::project_groups`.
        ("0302_project_group_member_view", include_str!("../../drizzle_sql/0302_project_group_member_view.sql")),
        // 0303 — signed approvals S1 (prd-signed-approvals-v1); store: `crate::approve_requests`.
        ("0303_approval_requests", include_str!("../../drizzle_sql/0303_approval_requests.sql")),
        // 0304 — one-click suite Apps (prd-one-click-suite-apps-v1):
        // three new tables, the install jobs, each suite App's lineage and
        // the suite-label records. Renumber freely on a slip (and edit the
        // migration-order tests). The store is `crate::suite::jobs`.
        ("0304_suite_apps", include_str!("../../drizzle_sql/0304_suite_apps.sql")),
        // 0305 — Home groups: a Home's icon and "Most recent at the top", a
        // row's pin and last send (0.46.13); store: `crate::homes_sync`.
        ("0305_home_groups", include_str!("../../drizzle_sql/0305_home_groups.sql")),
        // 0306 — people and channels on Home: `homes_items` rebuilt so its
        // `kind` takes `person` and `channel` beside `home` and `row`
        // (prd-home-people-channels-v1 §5.2); store: `crate::homes_sync`.
        ("0306_home_chat_rows", include_str!("../../drizzle_sql/0306_home_chat_rows.sql")),
        // 0307 — people and channel rows on Home move to their own table
        // (`homes_chat_items`), so a server rolled back to 0.46.12 never reads
        // them as Homes; store: `crate::homes_sync`.
        ("0307_home_chat_rows_apart", include_str!("../../drizzle_sql/0307_home_chat_rows_apart.sql")),
        // 0312 — compute_jobs indexes: open jobs by state, the job list by
        // time, `--cache` homes. Placement scanned the whole table (plans
        // and all) under the database lock; store: `crate::compute::store`.
        ("0312_compute_jobs_state_index", include_str!("../../drizzle_sql/0312_compute_jobs_state_index.sql")),
        // 0313 — a compute job's `--env` values beside its plan (the plan
        // keeps keys and a redacted marker), deleted when the job can't run
        // again; store: `crate::compute::store`.
        ("0313_compute_job_env", include_str!("../../drizzle_sql/0313_compute_job_env.sql")),
        ("0315_llm_sign_in_warnings", include_str!("../../drizzle_sql/0315_llm_sign_in_warnings.sql")),
        // 0310 — `msg_deliveries` rebuilt with the body hash, the Postal
        // badge and message id, and `via` postal / federation
        // (prd-postal-in-k2-v1 S2); store: `crate::hire::deliveries`.
        ("0310_msg_deliveries_badges", include_str!("../../drizzle_sql/0310_msg_deliveries_badges.sql")),
        // 0311 — Postal handles and friends (prd-postal-in-k2-v1 S3);
        // store: `crate::postal::store`.
        ("0311_postal_friends", include_str!("../../drizzle_sql/0311_postal_friends.sql")),
        // 0319 — hiring back for the workspaces that had it before 0299
        // (0.46.16): the candidates; the daemon's one-time boot
        // step `crate::migrations::agents_hire_restore_0319` decides each.
        ("0319_agents_hire_restore", include_str!("../../drizzle_sql/0319_agents_hire_restore.sql")),
        // 0316 — read-only calendar links (calendar S1): the calendars a
        // `calendar-read` link exposes besides its primary, and each
        // workspace's omit-descriptions choice; store: k2-daemon
        // `mail::calendar_link`. (0317 is calendar S2's tracker.)
        ("0316_calendar_link_s1", include_str!("../../drizzle_sql/0316_calendar_link_s1.sql")),
        // 0318 — who a permission card asks (`--to`, the owner's
        // `permissionApprovers`); no rows = everyone who may answer.
        // Store: `k2_daemon::permission::approvers`.
        ("0318_permission_request_approvers", include_str!("../../drizzle_sql/0318_permission_request_approvers.sql")),
        // 0314 — LLM subscription auto-rotate ("auto Next"), per tool: who
        // turned it on, its cooldown and its last line; store:
        // `crate::llm_accounts::auto_next`. 0.46.17: it runs after 0318 in
        // ORDER and keeps its number.
        ("0314_llm_auto_next", include_str!("../../drizzle_sql/0314_llm_auto_next.sql")),
        // 0308 — the k5 CLI's usage counters (fallthrough nouns, would-refuse
        // and owner-from-disk calls per workspace); store: `crate::cli_usage`.
        // It runs last in ORDER, after 0314, and keeps its number.
        ("0308_cli_usage_counts", include_str!("../../drizzle_sql/0308_cli_usage_counts.sql")),
        // 0320 — a phone's PushKit VoIP token (0.46.17): a DM call's ring
        // goes to it (CallKit); store: `crate::push_devices`.
        ("0320_push_device_voip", include_str!("../../drizzle_sql/0320_push_device_voip.sql")),
        // 0321 — what K2 keeps about an agent's drafts (0.46.17): `kind`
        // (reply | compose, so compose drafts can be deleted by the agent
        // that saved them) and `client_key` (a save asked again with the
        // same key answers the same draft); store: k2-daemon `mail::drafts`.
        ("0321_mail_drafts_kind_key", include_str!("../../drizzle_sql/0321_mail_drafts_kind_key.sql")),
        // 0322 — ticket discussions on the Thread store (0.46.17,
        // ticket-thread-v1): the catalog's `kind`/`ticket_id` (rebuilt
        // without its project FK: a trigger deletes a project's Thread rows,
        // never its ticket rows), and `feedback`'s counters and
        // `comments_in_thread`; store: `crate::feedback_thread`.
        ("0322_ticket_threads", include_str!("../../drizzle_sql/0322_ticket_threads.sql")),
        // 0333 — user namespaces in compute jobs (0.46.18):
        // `compute_node_grants.allow_userns` (owner or Admin only, only on a
        // node this server owns, off by default). Renumber freely on a slip
        // (and edit the migration-order tests). The store is
        // `crate::compute::store`.
        ("0333_compute_userns_grant", include_str!("../../drizzle_sql/0333_compute_userns_grant.sql")),
        // 0326 — the Supabase-compatible data layer, one App at a time
        // (prd-app-supabase-compat-v1, lane A): `app_compat` (the door
        // config lane C reads) and `app_identity_issuers`.
        ("0326_app_compat", include_str!("../../drizzle_sql/0326_app_compat.sql")),
        ("0328_app_cron", include_str!("../../drizzle_sql/0328_app_cron.sql")),
        // 0323 — an agent's isolation mode (Agent Isolation M1, 0.46.17):
        // `projects.isolation_mode` off | fence (| jail later), the owner's
        // per-agent folder fence; read by k2-daemon `agent_isolation`.
        ("0323_agent_isolation_mode", include_str!("../../drizzle_sql/0323_agent_isolation_mode.sql")),
        // 0330 — what a template hire left for later (cards waiting for the
        // agent's first start, declined suggestions), held by the daemon,
        // never read from the agent's folder (prd-agent-templates-v1 T3);
        // store: `crate::hire::permission_records`.
        ("0330_hire_permission_records", include_str!("../../drizzle_sql/0330_hire_permission_records.sql")),
        // 0332 — the sha256 of the hello a template hire wrote into the
        // agent's lock, keyed by workspace id: the first start delivers the
        // lock's hello only when it matches, once (prd-agent-templates-v1
        // T9); store: `crate::hire::template::hello_record`.
        ("0332_template_hello_records", include_str!("../../drizzle_sql/0332_template_hello_records.sql")),
        // 0331 — project chats on the Thread store (project-chat-thread-v1):
        // the catalog's `kind = 'project'` and `group_id` (the workspace
        // trigger now takes `kind = 'thread'` rows only, a project's row goes
        // with its project), and `project_groups.messages_in_thread`; store:
        // `crate::project_chat_thread`.
        ("0331_project_chat_threads", include_str!("../../drizzle_sql/0331_project_chat_threads.sql")),
        // 0342 — two facts the Jobs UI shows about a run (prd-heartbeat-when-v1
        // S6, 0.46.19): `job_runs.stopped_by` (who stopped a killed run) and
        // `job_runs.slot_at` (the slot a skipped row stands for). Store:
        // `crate::jobs`.
        ("0342_job_run_stop_and_slot", include_str!("../../drizzle_sql/0342_job_run_stop_and_slot.sql")),
        // 0343 — wake-when heartbeats (prd-heartbeat-when-v1, 0.46.19):
        // `heartbeat_checks` (a `frequency = 'when'` heartbeat's check job,
        // cooldown, failure streak and held finding) and
        // `job_runs.check_result`. Independent of 0342. Store:
        // `crate::heartbeats::checks`.
        ("0343_heartbeat_checks", include_str!("../../drizzle_sql/0343_heartbeat_checks.sql")),
        // 0337 — what each update's signature check found (SOC 2 report
        // card B-6): the start job's `.sig2` result for every outcome, and
        // a bundled-app install's local `codesign` check, never `ok`; store:
        // `crate::update_verifications`.
        ("0337_update_verifications", include_str!("../../drizzle_sql/0337_update_verifications.sql")),
        // 0338 — the person an agent acts for (SOC 2 report card B-7):
        // `projects.principal_login` (a Connect login id), `principal_set_by`
        // and `principal_set_at`; written only by POST
        // /cli/agent-principal/set (never a passport or a shell tab).
        ("0338_agent_principal", include_str!("../../drizzle_sql/0338_agent_principal.sql")),
        // 0339 — permission card tiers (prd-permission-card-tiers-v1):
        // `projects.agents_can_ask_person` (each agent's general-tier
        // switch, DEFAULT 1: the move-over writes no data) and the
        // append-only, hash-chained `card_answers` record (stable contract
        // `k2.cards.answers` schema 1); store: `crate::card_answers`.
        ("0339_card_tiers", include_str!("../../drizzle_sql/0339_card_tiers.sql")),
        // 0344 — phone approver keys and ON from a phone
        // (agent-access-signed-on-v1, 0.46.20): `approver_keys`,
        // `agent_access_on_requests` and the burned nonces; store:
        // `crate::approver_keys`.
        ("0344_approver_keys", include_str!("../../drizzle_sql/0344_approver_keys.sql")),
        // 0345 — share a compute node by assigning it
        // (prd-compute-share-by-assign-v1 §5.14, 0.46.20):
        // `compute_share_offers` (the node owner's offers) and
        // `compute_share_inbox` (offers made to this server). Store:
        // `crate::compute::share_assign`.
        ("0345_compute_share_offers", include_str!("../../drizzle_sql/0345_compute_share_offers.sql")),
        // 0336 — the makers' replies and statuses to Send feedback to K2
        // (0.46.20, docs/product-feedback-replies-v1.md):
        // `product_feedback_replies` (one row per event, kept only against
        // this server's own sent report, who sent it copied from that row),
        // `product_feedback_reply_fetch` (the intake's cursor and the fetch
        // limits), `product_feedback_answers` (answers to the makers) and
        // the outbox's `follows`; store: `crate::product_feedback::replies`.
        ("0336_product_feedback_replies", include_str!("../../drizzle_sql/0336_product_feedback_replies.sql")),
        // 0346 — an agent opens a private site once, on a person's card
        // (`publish.open`, 0.46.20): `site_open_grants`, and `via` on
        // `site_open_codes` / `site_sessions`. Store: `crate::site_visibility`.
        ("0346_site_open_grants", include_str!("../../drizzle_sql/0346_site_open_grants.sql")),
        // 0347 — the email approval card (prd-permission-card-tiers-v1
        // §2.5 `send_confirm`, 0.46.20): `mail_send_cards` links an agent's
        // held email to its general card. Writer:
        // `k2_daemon::mail::send_card`.
        ("0347_mail_send_cards", include_str!("../../drizzle_sql/0347_mail_send_cards.sql")),
        // 0341 — the K5 Admin Agent switches (prd-k5-admin-agent-v3 §7):
        // six new tables that start empty (the server switch, one row
        // per admin agent, reserved names, actions, policy, onboarding); no existing row changes, so
        // everything reads off. Store: `crate::admin_agent`.
        ("0341_admin_agents", include_str!("../../drizzle_sql/0341_admin_agents.sql")),
        // 0354 — what a folder-trust decision covers, part by part
        // (`folder_trust.trusted_parts`, 0.47.4): a `once` decision holds
        // over a capped nested walk while nothing it covered changed.
        // Store: `crate::cli_folder_trust::gate`.
        ("0354_folder_trust_parts", include_str!("../../drizzle_sql/0354_folder_trust_parts.sql")),
        // 0355 — what `k2 msg log` / `k2 msg show` read (0.47.5): each
        // delivery's summary, state, attempts, wake, target session, error
        // and its Chatter doc, for rows written from now on (additive).
        // Store: `crate::hire::deliveries`.
        ("0355_msg_delivery_log", include_str!("../../drizzle_sql/0355_msg_delivery_log.sql")),
        // 0349 — projects added to Home from other servers
        // (prd-home-cross-server-projects-tickets-v1 H2, 0.47.5):
        // `homes_project_items`, apart from `homes_items` as 0307 explains.
        // Store: `crate::homes_sync`.
        ("0349_homes_project_items", include_str!("../../drizzle_sql/0349_homes_project_items.sql")),
        // 0350 — the guided tours' progress (plan-guided-tours-v1, 0.47.1):
        // `first_run_tour`, one row per person and tour. Store:
        // `crate::first_run`.
        ("0350_first_run_tour", include_str!("../../drizzle_sql/0350_first_run_tour.sql")),
        // 0353 — compute join links (prd-compute-join-links-v1 §9, 0.47.1):
        // `compute_join_links` (one reusable link, stored only as a hash of
        // its code's binding, with uses, expiry and revoke) and
        // `compute_join_uses` (each machine that joined by one: its own
        // unverified facts, the route, the owner's decision). Store:
        // `crate::compute::join_links`. Safe to run twice (IF NOT EXISTS).
        ("0353_compute_join_links", include_str!("../../drizzle_sql/0353_compute_join_links.sql")),
        // 0351 — second-step sign-in factors (plan-sso-hydra-mfa F0,
        // 0.47.2): `auth_factors` (TOTP factor references and the replay
        // step; seeds stay in the vault) and `auth_recovery_codes` (keyed
        // digests). 0348–0350 are 0.47.0/0.47.1's. Store:
        // `crate::auth_factors`.
        ("0351_auth_factors", include_str!("../../drizzle_sql/0351_auth_factors.sql")),
        // 0356 — "Sessions in the Thread" (prd-sessions-in-the-thread S1,
        // 0.47.5, experimental): `projects.sessions_in_thread`, default 0.
        // ADD COLUMN only. Written via `/cli/workspace/set`.
        ("0356_workspace_sessions_in_thread", include_str!("../../drizzle_sql/0356_workspace_sessions_in_thread.sql")),
        // 0357 — "Messages wait while the agent asks something" (0.47.5):
        // `projects.hold_messages_at_prompt`, default 1 (on). ADD COLUMN
        // only. Written via `/cli/workspace/set` (owner or Admin).
        ("0357_workspace_hold_messages", include_str!("../../drizzle_sql/0357_workspace_hold_messages.sql")),
    ];

/// [`run_migrations`], stopping after `last` when given (tests build an
/// older release's database this way, then upgrade it).
pub(crate) fn run_migrations_through(conn: &Connection, last: Option<&str>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _migrations (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            applied_at INTEGER NOT NULL DEFAULT (unixepoch())
        );",
    )?;

    for (name, sql) in MIGRATIONS_BY_HAND {
        let already_applied: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )?;

        if !already_applied {
            // Run each migration inside a transaction for atomicity.
            // Retry the entire transaction on lock contention.
            let mut last_err = None;
            for attempt in 0..5u32 {
                match run_single_migration(conn, name, sql) {
                    Ok(_) => { last_err = None; break; },
                    Err(e) => {
                        let msg = e.to_string();
                        if (msg.contains("database is locked") || msg.contains("schema is locked"))
                            && attempt < 4
                        {
                            log_debug!("[db] Migration {}: locked, retrying ({}/5)", name, attempt + 1);
                            std::thread::sleep(std::time::Duration::from_millis(50 * (attempt as u64 + 1)));
                            last_err = Some(e);
                            continue;
                        }
                        return Err(e);
                    }
                }
            }
            if let Some(e) = last_err {
                return Err(e);
            }
        }
        if last == Some(*name) {
            break;
        }
    }

    Ok(())
}

/// Execute a single migration file's statements inside a transaction.
/// "already exists" / "duplicate column" errors are silently skipped (idempotent).
fn run_single_migration(conn: &Connection, name: &str, sql: &str) -> Result<()> {
    conn.execute_batch("BEGIN;")?;
    for statement in sql.split("--> statement-breakpoint") {
        let trimmed = statement.trim();
        if !trimmed.is_empty() {
            if let Err(e) = conn.execute_batch(trimmed) {
                let msg = e.to_string();
                if msg.contains("already exists") || msg.contains("duplicate column") {
                    log_debug!("[db] Migration {}: skipping ({})", name, msg);
                    continue;
                }
                // Rollback on real errors
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(e);
            }
        }
    }
    conn.execute(
        "INSERT INTO _migrations (name) VALUES (?1)",
        params![name],
    )?;
    conn.execute_batch("COMMIT;")?;
    Ok(())
}

/// Check whether a code-side migration with the given id has been recorded.
///
/// "Code migrations" are one-time runtime passes (filesystem rewrites,
/// legacy-type coercion, etc.) whose only job is to get from state A to
/// state B. Gating them behind this check turns every launch after the
/// first into a no-op for that pass, instead of re-scanning the whole
/// workspace tree to confirm there's nothing to do.
///
/// The table (`code_migrations`, added in migration 0030) is created
/// lazily at startup; callers before migration 0030 has run see `false`
/// and safely fall through to running the migration.
pub fn has_code_migration_applied(conn: &Connection, id: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM code_migrations WHERE id = ?1 LIMIT 1",
        params![id],
        |_| Ok(()),
    )
    .is_ok()
}

/// Record that a code migration completed successfully. Idempotent
/// (INSERT OR IGNORE) so repeat callers during a partial-completion
/// scenario don't error. Takes a free-form `notes` string for future
/// debugging — store counts, version numbers, anything small.
pub fn mark_code_migration_applied(conn: &Connection, id: &str, notes: Option<&str>) {
    let _ = conn.execute(
        "INSERT OR IGNORE INTO code_migrations (id, applied_at, notes) \
         VALUES (?1, unixepoch(), ?2)",
        params![id, notes],
    );
}

/// The built-in agent presets: `(id, label, command, icon, sort_order)`,
/// in launch-bar order. The one list of harnesses K2 ships a launch for:
/// the boot seed, Reset Built-ins (`db_ops::presets_reset_built_ins`) and
/// `terminal::cli_status` all read it.
pub const BUILT_IN_AGENT_PRESETS: &[(&str, &str, &str, &str, i64)] = &[
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456001", "Claude", "claude --dangerously-skip-permissions", "", 0),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456002", "Codex", "codex --yolo", "", 1),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456014", "Grok", "grok --always-approve", "", 2),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456003", "Gemini", "gemini --yolo", "", 3),
    // Google's Antigravity terminal app, beside the old Gemini CLI: `agy`
    // signs in with the person's Google account, while the Gemini CLI now
    // takes API keys only. `--dangerously-skip-permissions` is agy's
    // never-ask flag (`agy --help`, 1.5.14).
    (ANTIGRAVITY_PRESET_ID, ANTIGRAVITY_PRESET_LABEL, "agy --dangerously-skip-permissions", "", 4),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456006", "Cursor Agent", "cursor-agent", "", 5),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456012", "Pi", "pi", "", 6),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456013", "Hermes", "hermes", "", 7),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456007", "OpenCode", "opencode", "", 8),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456011", "Goose", "goose", "", 9),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456005", "Aider", "aider", "", 10),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456009", "Ollama", "ollama run llama3.2", "", 11),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456004", "Copilot", "copilot --allow-all", "", 12),
    ("b0a1c2d3-e4f5-6789-abcd-ef0123456010", "Interpreter", "interpreter", "", 13),
];

/// The built-in Antigravity preset's id (0.46.17).
pub const ANTIGRAVITY_PRESET_ID: &str = "b0a1c2d3-e4f5-6789-abcd-ef0123456015";
/// The built-in Antigravity preset's label (0.46.17).
pub const ANTIGRAVITY_PRESET_LABEL: &str = "Antigravity";

/// Seed built-in agent presets.
///
/// Existing users may have re-ordered or customized their presets — to
/// avoid clobbering that, we INSERT new entries by *label* uniqueness
/// (not id), and never UPDATE existing rows. The id column on built-ins
/// is otherwise ignored once a row exists, since older versions of
/// `db/mod.rs` and `commands/agents.rs` disagreed on which id mapped
/// to which label for Pi/Goose/Ollama/Interpreter.
pub(crate) fn seed_agent_presets(conn: &Connection) -> Result<()> {
    // Migration: drop Code Puppy from existing DBs (removed as a built-in
    // in this version — users can still add it as a custom preset).
    conn.execute(
        "DELETE FROM agent_presets WHERE id = ?1 AND is_built_in = 1",
        params!["b0a1c2d3-e4f5-6789-abcd-ef0123456008"],
    )?;

    // Default order for fresh installs. Existing built-ins keep their
    // current sort_order — `INSERT … WHERE NOT EXISTS` only inserts
    // entries the user is missing entirely (e.g. Pi on upgrade).
    let presets = BUILT_IN_AGENT_PRESETS;

    for (id, label, command, icon, sort_order) in presets {
        if *label == ANTIGRAVITY_PRESET_LABEL {
            seed_antigravity_preset(conn, id, command, icon, *sort_order)?;
            continue;
        }
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             SELECT ?1, ?2, ?3, ?4, 1, ?5, 1 \
             WHERE NOT EXISTS (SELECT 1 FROM agent_presets WHERE label = ?2 AND is_built_in = 1)",
            params![id, label, command, icon, sort_order],
        )?;
    }

    // One-time: the old Codex default was a long `-c model_reasoning_effort`
    // + `--dangerously-bypass-approvals-and-sandbox` line. Replace that
    // exact stock command with `codex --yolo`. Do not touch a row the
    // user already customized to something else.
    conn.execute(
        "UPDATE agent_presets SET command = 'codex --yolo' \
         WHERE is_built_in = 1 AND label = 'Codex' \
           AND command = 'codex -c model_reasoning_effort=\"high\" --dangerously-bypass-approvals-and-sandbox'",
        [],
    )?;

    // Migration-0070 metadata backfill — fresh installs AND upgrades. The
    // INSERT above deliberately leaves the metadata columns NULL (and
    // existing installed rows were backfilled to NULL by the ALTERs), so
    // this single label-keyed COALESCE pass is what stamps truthful
    // metadata on the built-ins, idempotently, without ever clobbering a
    // non-NULL value.
    backfill_built_in_preset_metadata(conn)?;

    // One-time ordering repair: on upgrade the `WHERE NOT EXISTS` insert placed
    // Hermes at sort_order 5, but existing installs still had OpenCode at 5 — a
    // tie that renders Hermes AFTER OpenCode. If Hermes and OpenCode still share
    // a slot, open a gap by bumping OpenCode (and everything at/after Hermes's
    // slot, except Hermes) down by one, so Hermes lands between Pi (4) and
    // OpenCode. Idempotent: once the collision is resolved this is a no-op, and
    // it never fires on fresh installs (the seed already spaces them 4/5/6).
    let hermes_opencode_collision: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_presets h, agent_presets o \
         WHERE h.label = 'Hermes' AND o.label = 'OpenCode' \
           AND h.is_built_in = 1 AND o.is_built_in = 1 \
           AND h.sort_order = o.sort_order",
        [],
        |r| r.get(0),
    )?;
    if hermes_opencode_collision > 0 {
        conn.execute(
            "UPDATE agent_presets SET sort_order = sort_order + 1 \
             WHERE is_built_in = 1 AND label != 'Hermes' \
               AND sort_order >= (SELECT sort_order FROM agent_presets \
                                  WHERE label = 'Hermes' AND is_built_in = 1)",
            [],
        )?;
    }

    // One-time ordering repair: on upgrade the `WHERE NOT EXISTS` insert places
    // Grok at sort_order 3, but existing installs still had Cursor Agent at 3 —
    // a tie that renders Grok adjacent-but-unordered against Cursor Agent. If
    // Grok and Cursor Agent still share a slot, open a gap by bumping Cursor
    // Agent (and everything at/after Grok's slot, except Grok) down by one.
    // Idempotent: once resolved this is a no-op.
    let grok_cursor_collision: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_presets g, agent_presets c \
         WHERE g.label = 'Grok' AND c.label = 'Cursor Agent' \
           AND g.is_built_in = 1 AND c.is_built_in = 1 \
           AND g.sort_order = c.sort_order",
        [],
        |r| r.get(0),
    )?;
    if grok_cursor_collision > 0 {
        conn.execute(
            "UPDATE agent_presets SET sort_order = sort_order + 1 \
             WHERE is_built_in = 1 AND label != 'Grok' \
               AND sort_order >= (SELECT sort_order FROM agent_presets \
                                  WHERE label = 'Grok' AND is_built_in = 1)",
            [],
        )?;
    }

    // One-time ordering repair: product order is Grok before Gemini. Older
    // seeds had Gemini at 2 and Grok at 3. Swap their sort_order when Gemini
    // still sorts earlier. Idempotent once Grok ≤ Gemini.
    let gemini_order: Option<i64> = conn
        .query_row(
            "SELECT sort_order FROM agent_presets \
             WHERE label = 'Gemini' AND is_built_in = 1",
            [],
            |r| r.get(0),
        )
        .ok();
    let grok_order: Option<i64> = conn
        .query_row(
            "SELECT sort_order FROM agent_presets \
             WHERE label = 'Grok' AND is_built_in = 1",
            [],
            |r| r.get(0),
        )
        .ok();
    if let (Some(g_ord), Some(x_ord)) = (gemini_order, grok_order) {
        if g_ord < x_ord {
            conn.execute(
                "UPDATE agent_presets SET sort_order = ?1 \
                 WHERE label = 'Grok' AND is_built_in = 1",
                params![g_ord],
            )?;
            conn.execute(
                "UPDATE agent_presets SET sort_order = ?1 \
                 WHERE label = 'Gemini' AND is_built_in = 1",
                params![x_ord],
            )?;
        }
    }

    Ok(())
}

/// Add the built-in Antigravity preset (0.46.17) once, on new and existing
/// installs alike, and slot it right after Gemini. No migration: the boot
/// seed adds it, like every built-in before it.
///
/// - **Never a second Antigravity.** Nothing is added when any preset is
///   already labelled Antigravity (any case), or when a preset the person
///   added themselves already runs `agy`: theirs stays the one in the bar.
/// - **Placed only on the boot that adds it**, so a person who later moves
///   it keeps their order.
/// - **Order kept, nothing else touched.** Antigravity takes Gemini's slot
///   + 1. Only when another preset already holds that slot does every
///   preset from that slot on move down by one (the person's own included,
///   so their relative order is unchanged). Labels, commands, enabled flags
///   and metadata are never written here. With no Gemini row it goes last.
fn seed_antigravity_preset(
    conn: &Connection,
    id: &str,
    command: &str,
    icon: &str,
    seed_order: i64,
) -> Result<()> {
    let already: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_presets \
         WHERE lower(label) = lower(?1) \
            OR (is_built_in = 0 AND (trim(command) = 'agy' OR trim(command) LIKE 'agy %'))",
        params![ANTIGRAVITY_PRESET_LABEL],
        |r| r.get(0),
    )?;
    if already > 0 {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
         VALUES (?1, ?2, ?3, ?4, 1, ?5, 1)",
        params![id, ANTIGRAVITY_PRESET_LABEL, command, icon, seed_order],
    )?;
    let gemini: Option<i64> = conn
        .query_row(
            "SELECT sort_order FROM agent_presets WHERE label = 'Gemini' AND is_built_in = 1",
            [],
            |r| r.get(0),
        )
        .ok();
    let slot: i64 = match gemini {
        Some(g) => g + 1,
        None => conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM agent_presets WHERE id != ?1",
            params![id],
            |r| r.get(0),
        )?,
    };
    let taken: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_presets WHERE sort_order = ?1 AND id != ?2",
        params![slot, id],
        |r| r.get(0),
    )?;
    if taken > 0 {
        conn.execute(
            "UPDATE agent_presets SET sort_order = sort_order + 1 WHERE sort_order >= ?1 AND id != ?2",
            params![slot, id],
        )?;
    }
    conn.execute("UPDATE agent_presets SET sort_order = ?1 WHERE id = ?2", params![slot, id])?;
    Ok(())
}

/// Truthful migration-0070 metadata for the 14 built-in presets, keyed by
/// LABEL (the same uniqueness key `seed_agent_presets` reconciles on —
/// built-in ids historically disagreed between modules, labels never did).
///
/// Columns: (label, danger_flags JSON array, env JSON object, readiness).
///
/// - `danger_flags`: ONLY the audited auto-approve flags, each on its
///   owner (five flags on six presets: Antigravity's is Claude's
///   `--dangerously-skip-permissions`). Presets we have NOT audited stay NULL (= unknown), which the
///   host-session policy treats as "strip the hardcoded floor + warn" —
///   never as "safe". Keep in sync with
///   `v1_host_sessions::policy::DANGER_FLAGS` (the legacy floor).
/// - `env`: no built-in needs ambient env today — all NULL. The column is
///   for community/custom presets (and future seeds).
/// - `readiness`: the 2026-07 TUI signal studies behind
///   `provider_resume::injection_profile_for_provider`, same classes:
///   'bracketed-paste' (claude/grok/cursor-agent — the ?2004h flip is
///   trustworthy) or 'settle:<ms>' (codex/gemini 2000, pi 1500, hermes and
///   agy 7000 — ?2004h lies). The unstudied six stay NULL (= unknown).
const BUILT_IN_PRESET_METADATA: &[(&str, Option<&str>, Option<&str>, Option<&str>)] = &[
    ("Claude", Some(r#"["--dangerously-skip-permissions"]"#), None, Some("bracketed-paste")),
    (
        "Codex",
        Some(r#"["--dangerously-bypass-approvals-and-sandbox"]"#),
        None,
        Some("settle:2000"),
    ),
    ("Gemini", Some(r#"["--yolo"]"#), None, Some("settle:2000")),
    // agy's never-ask flag (`agy --help`); ?2004h comes on before its
    // first screen, so readiness is a settle like hermes.
    ("Antigravity", Some(r#"["--dangerously-skip-permissions"]"#), None, Some("settle:7000")),
    ("Grok", Some(r#"["--always-approve"]"#), None, Some("bracketed-paste")),
    ("Cursor Agent", None, None, Some("bracketed-paste")),
    ("Pi", None, None, Some("settle:1500")),
    ("Hermes", None, None, Some("settle:7000")),
    ("OpenCode", None, None, None),
    ("Goose", None, None, None),
    ("Aider", None, None, None),
    ("Ollama", None, None, None),
    ("Copilot", Some(r#"["--allow-all"]"#), None, None),
    ("Interpreter", None, None, None),
];

/// Stamp [`BUILT_IN_PRESET_METADATA`] onto the built-in rows. COALESCE
/// per column: only fills NULL (legacy/unknown), never overwrites a
/// value already present — idempotent across every boot's reseed and
/// safe on user-touched rows. Shared by `seed_agent_presets` and
/// `db_ops::presets_reset_built_ins` (which recreates rows metadata-less
/// and relies on this pass to restore truth).
pub(crate) fn backfill_built_in_preset_metadata(conn: &Connection) -> Result<()> {
    for (label, danger_flags, env, readiness) in BUILT_IN_PRESET_METADATA {
        conn.execute(
            "UPDATE agent_presets SET \
                 danger_flags = COALESCE(danger_flags, ?2), \
                 env          = COALESCE(env, ?3), \
                 readiness    = COALESCE(readiness, ?4) \
             WHERE label = ?1 AND is_built_in = 1",
            params![label, danger_flags, env, readiness],
        )?;
    }
    // Grok submit is paste + one Return (steer). Only fills NULL so a
    // user-edited flow is left alone. Reset built-ins recreates NULL rows
    // and this pass stamps the Grok default again.
    conn.execute(
        "UPDATE agent_presets SET inject_flow = ?1 \
         WHERE is_built_in = 1 AND label = 'Grok' AND inject_flow IS NULL",
        params![crate::inject_flow::GROK_INJECT_FLOW_JSON],
    )?;
    Ok(())
}

/// Seed the sentinel `projects` rows used by `awareness::egress`
/// when a signal's workspace doesn't resolve to a real project.
///
/// `activity_feed.project_id` has a hard FK on `projects.id`. Without
/// these rows, any signal from an unregistered workspace (CLI run in
/// a non-K2SO directory, signals from ad-hoc test harnesses, etc.)
/// would fail the FK check — audit silently drops, breaking the
/// "audit always fires" primitive promise locked in the Phase 3 PRD.
///
/// Two sentinels:
/// - `_orphan`  — fallback for `AgentAddress::Agent` / `Workspace`
///                signals whose workspace id isn't in `projects`.
/// - `_broadcast` — bucket for `AgentAddress::Broadcast` senders
///                (no single workspace attributable).
///
/// Both are upserted with INSERT OR IGNORE so re-running at boot
/// never duplicates. Paths/names are human-readable tags — they're
/// never dereferenced as filesystem paths, but showing them in a
/// `k2so projects` listing should be obvious.
/// Project ids reserved for internal audit-feed routing. These rows
/// exist in `projects` purely to satisfy the `activity_feed.project_id`
/// FK (see [`seed_audit_sentinels`]) and must NEVER surface in the
/// user-facing workspace list. UI-facing surfaces filter them out;
/// internal callers (heartbeat/agent scanning, dedup/import checks,
/// migrations) see every row via `Project::list`. Public (0.40.24 S3)
/// so the daemon's fleet-view route (`/cli/agent/list` behind
/// `k2 agent list`) can apply the same filter.
pub const AUDIT_SENTINEL_IDS: &[&str] = &["_orphan", "_broadcast"];

pub(crate) fn seed_audit_sentinels(conn: &Connection) -> Result<()> {
    let sentinels: &[(&str, &str, &str)] = &[
        ("_orphan", "_orphan", "Orphan audit bucket"),
        ("_broadcast", "_broadcast", "Broadcast audit bucket"),
    ];
    for (id, path, name) in sentinels {
        conn.execute(
            "INSERT OR IGNORE INTO projects (id, path, name) VALUES (?1, ?2, ?3)",
            params![id, path, name],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod migrations_list_tests;

#[cfg(test)]
mod migration_floor_tests;

#[cfg(test)]
mod tests {
    //! Unit tests for the migration/bootstrap layer. Every test opens
    //! its own in-memory connection — the shared `init_for_tests()`
    //! handle is NOT used here because these tests assert on
    //! migration application order, PRAGMA state, and idempotency,
    //! which would be polluted by a process-wide handle.
    use super::*;

    /// One column already there mustn't skip the others: a batch stops at its
    /// first error, and the migration would still be recorded as applied.
    #[test]
    fn a_column_already_there_does_not_skip_the_rest_of_0261() {
        let sql = include_str!("../../drizzle_sql/0261_mail_outbound_reply_to.sql");
        assert_eq!(sql.matches("ALTER TABLE").count(), sql.matches("--> statement-breakpoint").count() + 1);
        let conn = Connection::open_in_memory().expect("db");
        conn.execute_batch(
            "CREATE TABLE _migrations (name TEXT); CREATE TABLE mail_outbound (id TEXT, reply_to_json TEXT);",
        )
        .expect("tables");
        run_single_migration(&conn, "0261", sql).expect("applies");
        conn.prepare("SELECT reply_to_json, body_sha256, forward_of_json, source_check FROM mail_outbound")
            .expect("every column is there");
    }
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    fn fresh_memory() -> Connection {
        let conn = Connection::open(":memory:").unwrap();
        conn.busy_timeout(std::time::Duration::from_millis(5000))
            .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn
    }

    fn scratch_db_path() -> std::path::PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(format!(
            "k2so-db-mod-test-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQ.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        std::fs::create_dir_all(&base).unwrap();
        // Tests open a private path; either filename is fine for open().
        base.join("k2so.db")
    }

    #[test]
    fn resolve_home_db_path_prefers_k2_db_when_present() {
        let base = std::env::temp_dir().join(format!(
            "k2-db-resolve-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        // Neither → fresh installs are created as k2.db (Stage B, 0.46.6).
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2.db"),
            "neither file: create k2.db"
        );
        std::fs::write(base.join("k2so.db"), b"old").unwrap();
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2so.db"),
            "only legacy: honor k2so.db"
        );
        std::fs::write(base.join("k2.db"), b"new").unwrap();
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2so.db"),
            "both tiny stubs: do not hide k2so.db behind a stray k2.db"
        );
        std::fs::remove_file(base.join("k2so.db")).unwrap();
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2.db"),
            "only k2.db: use it"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    fn write_sqlite_with_n_projects(path: &std::path::Path, n: usize) {
        bootstrap_test_db_at(path).expect("bootstrap");
        let conn = Connection::open(path).expect("open");
        for i in 0..n {
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    format!("p{i}"),
                    format!("ws-{i}"),
                    format!("/tmp/ws-{i}")
                ],
            )
            .expect("insert project");
        }
    }

    #[test]
    fn resolve_home_db_path_dual_real_prefers_populated_k2so() {
        let base = std::env::temp_dir().join(format!(
            "k2-db-dual-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        write_sqlite_with_n_projects(&base.join("k2so.db"), 3);
        write_sqlite_with_n_projects(&base.join("k2.db"), 0);
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2so.db"),
            "stub k2.db (sentinels only) must not hide k2so.db with live workspaces"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_home_db_path_dual_real_prefers_populated_k2() {
        let base = std::env::temp_dir().join(format!(
            "k2-db-dual-new-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        write_sqlite_with_n_projects(&base.join("k2so.db"), 0);
        write_sqlite_with_n_projects(&base.join("k2.db"), 4);
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2.db"),
            "live k2.db wins over empty k2so.db"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_home_db_path_dual_real_equal_count_prefers_k2so() {
        let base = std::env::temp_dir().join(format!(
            "k2-db-dual-tie-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        write_sqlite_with_n_projects(&base.join("k2so.db"), 0);
        write_sqlite_with_n_projects(&base.join("k2.db"), 0);
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2so.db"),
            "equal live counts: keep k2so.db (do not hide it behind a same-size stub k2.db)"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_home_db_path_stage_b_symlink_uses_k2() {
        let base = std::env::temp_dir().join(format!(
            "k2-db-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        write_sqlite_with_n_projects(&base.join("k2.db"), 2);
        std::os::unix::fs::symlink(base.join("k2.db"), base.join("k2so.db")).unwrap();
        assert_eq!(
            resolve_home_db_path(&base),
            base.join("k2.db"),
            "Stage B compat symlink k2so.db → k2.db is not a dual-real conflict"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    // ── Migration runner ──────────────────────────────────────────
    #[test]
    fn migrations_create_core_tables() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        // Sanity: every table we unit-test in schema::unit_tests must
        // exist after migrations. Using sqlite_master to confirm.
        for table in [
            "projects",
            "workspace_sessions",
            "workspace_heartbeats",
            "agent_presets",
            "heartbeat_fires",
            "activity_feed",
            "workspace_relations",
            "focus_groups",
            "published_services",
            "domain_bindings",
            "domain_names",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "expected table '{}' to exist", table);
        }
    }

    #[test]
    fn migrations_are_idempotent_when_run_twice() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let first: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations", [], |r| r.get(0))
            .unwrap();
        // Second run must be a no-op — every migration is already in
        // _migrations, so the `if !already_applied` guard short-circuits.
        run_migrations(&conn).unwrap();
        let second: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(first, second, "re-running migrations must not add rows");
    }

    /// Heartbeat S3 T-S3e (migration half): 0124 applies on a DB that
    /// predates it, keeps existing heartbeat rows, and adds the five
    /// columns as NULL (no SQL backfill — the daemon's wait pass fills).
    #[test]
    fn heartbeat_next_fire_0124_applies_on_a_pre_0124_db() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES ('p-0124', 'p', '/tmp/p-0124')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspace_heartbeats \
             (id, project_id, name, frequency, spec_json, wakeup_path, enabled, created_at) \
             VALUES ('h-0124', 'p-0124', 'daily-brief', 'daily', '{\"time\":\"07:00\"}', \
                     '.k2/heartbeats/daily-brief/WAKEUP.md', 1, unixepoch())",
            [],
        )
        .unwrap();
        // Roll the DB back to its pre-0124 shape.
        for col in ["next_fire_at", "wait_reason", "wait_detail", "wait_since", "overdue_noted_at"] {
            conn.execute_batch(&format!("ALTER TABLE workspace_heartbeats DROP COLUMN {col};"))
                .unwrap();
        }
        conn.execute("DELETE FROM _migrations WHERE name = '0124_heartbeat_next_fire'", [])
            .unwrap();

        run_migrations(&conn).unwrap();

        let applied: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '0124_heartbeat_next_fire'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1, "0124 is recorded once");
        let (name, next, reason, detail, since, noted): (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = conn
            .query_row(
                "SELECT name, next_fire_at, wait_reason, wait_detail, wait_since, overdue_noted_at \
                 FROM workspace_heartbeats WHERE id = 'h-0124'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(name, "daily-brief", "the existing row survives");
        assert_eq!((next, reason, detail, since, noted), (None, None, None, None, None));
    }

    #[test]
    fn migrations_registers_every_file_in_migrations_table() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        // The full list of migration names is internal; we can at
        // least assert the latest known migration is tracked. If a
        // new migration is added, this assertion stays truthful
        // because we check >= known recent + <= reasonable upper
        // bound.
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations", [], |r| r.get(0))
            .unwrap();
        assert!(n >= 30, "expected >=30 applied migrations, got {}", n);

        // Name ordering: the last applied migration's name is the
        // highest-numbered one shipped. If this breaks after adding a
        // new migration, updating the expected name here is a
        // deliberate signal to update migration docs.
        let last_name: String = conn
            .query_row(
                "SELECT name FROM _migrations ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            last_name, "0357_workspace_hold_messages",
            "unexpected last migration name: {last_name}"
        );
    }

    /// 0278 (M-0): upgrading an existing database moves nothing. Every old
    /// column keeps its value, every row reads as a heartbeat on the box
    /// clock, and a `scheduled` row is repaired by what it really was
    /// (W4), never by turning it into a daily.
    #[test]
    fn migration_0278_keeps_every_old_row_and_repairs_scheduled_by_its_spec() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        // Back to the shape before 0278: this is the pre-0278 row set.
        conn.execute_batch(
            "DROP INDEX idx_workspace_heartbeats_kind;
             ALTER TABLE workspace_heartbeats DROP COLUMN created_by;
             ALTER TABLE workspace_heartbeats DROP COLUMN retired_reason;
             ALTER TABLE workspace_heartbeats DROP COLUMN retired_at;
             ALTER TABLE workspace_heartbeats DROP COLUMN body;
             ALTER TABLE workspace_heartbeats DROP COLUMN tz;
             ALTER TABLE workspace_heartbeats DROP COLUMN fire_at;
             ALTER TABLE workspace_heartbeats DROP COLUMN kind;
             DELETE FROM _migrations WHERE name = '0278_heartbeat_reminders';",
        )
        .unwrap();
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p', 'p', '/tmp/p-0278')", []).unwrap();
        let rows = [
            ("a", "hourly", r#"{"every_seconds":60,"start":"09:00","end":"17:00"}"#),
            ("b", "daily", r#"{"time":"09:00"}"#),
            ("c", "weekly", r#"{"time":"09:00","days":["mon"]}"#),
            ("d", "monthly", r#"{"ordinal":"first","ordinal_day":"mon"}"#),
            ("e", "yearly", r#"{"months":["jan"],"days_of_month":[1]}"#),
            ("s-weekly", "scheduled", r#"{"frequency":"weekly","time":"08:00","days":["fri"]}"#),
            ("s-junk", "scheduled", r#"{"time":"08:00"}"#),
        ];
        for (name, freq, spec) in rows {
            conn.execute(
                "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, last_fired, created_at) \
                 VALUES (?1, 'p', ?1, ?2, ?3, '.k2/x', 1, '2026-01-02T03:04:05+00:00', 1000)",
                params![name, freq, spec],
            )
            .unwrap();
        }
        run_migrations(&conn).unwrap();

        for (name, freq, spec) in rows.iter().filter(|r| r.1 != "scheduled") {
            let (f, sp, en, last, kind, tz, created): (String, String, i64, String, String, Option<String>, String) = conn
                .query_row(
                    "SELECT frequency, spec_json, enabled, last_fired, kind, tz, created_by FROM workspace_heartbeats WHERE name = ?1",
                    params![name],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                )
                .unwrap();
            assert_eq!((f.as_str(), sp.as_str(), en), (*freq, *spec, 1), "{name}: nothing moved");
            assert_eq!(last, "2026-01-02T03:04:05+00:00", "{name}: last_fired kept");
            assert_eq!((kind.as_str(), tz, created.as_str()), ("heartbeat", None, ""), "{name}: reads as a heartbeat on the box clock");
        }
        let (f, en, err): (String, i64, Option<String>) = conn
            .query_row(
                "SELECT frequency, enabled, schedule_error FROM workspace_heartbeats WHERE name = 's-weekly'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((f.as_str(), en, err), ("weekly", 1, None), "the real frequency came from spec_json");
        let (f, en, reason, err): (String, i64, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT frequency, enabled, disabled_reason, schedule_error FROM workspace_heartbeats WHERE name = 's-junk'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!((f.as_str(), en, reason.as_deref()), ("scheduled", 0, Some("schedule_invalid")), "off, not a daily");
        assert!(err.expect("visible reason").contains("retired in 0278"));
    }

    /// 0.45.5 tail: compute nodes, vault, node admin, Thread push prefs
    /// apply in release order, and 0156 (node admin) lands before 0157.
    #[test]
    fn release_tail_migrations_apply_in_order() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM _migrations WHERE name >= '0147' ORDER BY id")
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "0147_compute_nodes",
                "0148_vault_secret_refs",
                "0149_vault_manage",
                "0156_compute_node_admin",
                "0157_notify_prefs",
                "0159_workspace_handle_tombstones",
                "0160_agent_hire",
                "0161_team_links_and_deliveries",
                "0162_agents_manage_projects",
                "0163_sources",
                "0164_garden_data",
                "0165_app_runtime_core",
                "0166_sew_server",
                "0168_app_grace",
                "0169_app_egress",
                "0170_app_walls_lite",
                "0171_app_box_services",
                "0177_published_services_probe_timeout",
                "0178_git_review_notes",
                "0179_workspace_design_mode",
                "0180_clone_imports",
                "0181_gardens_manage",
                "0183_app_door",
                "0188_mail_oauth_v2",
                "0189_push_device_previews",
                "0190_thread_read",
                "0193_homes_sync",
                "0194_compute_manage",
                "0195_push_device_session",
                "0197_agent_app_permissions",
                "0201_pg_majors",
                "0211_push_device_keys",
                "0213_person_wallets",
                "0214_compute_node_share",
                "0215_compute_jobs_node_queue",
                "0216_compute_node_servers",
                "0218_permission_cards",
                "0219_garden_access",
                "0220_jobs",
                "0221_app_rehost",
                // 0.46.4: box usage trends (held for Slice B, after 0219).
                "0217_app_resource_samples",
                // 0.46.4: folder-trust decisions (security sweep SS9).
                "0223_folder_trust",
                // 0.46.4: live dual-run of one database (after 0217).
                "0222_pg_dual_runs",
                // 0.46.4: "Let this agent manage its Apps' users".
                "0225_app_users_switch",
                // 0.46.5: App handover (after 0225).
                "0226_app_handovers",
                // 0.46.5: Email Notifications (senders, relays, log).
                "0227_email_notifications",
                // 0.46.5: compute job tiers.
                "0230_compute_job_tiers",
                // 0.46.5: the manifest is part of a widget's version (S0).
                "0231_zen_version_carry",
                // 0.46.6: mobile development (the sim switch, sim sessions).
                "0233_sim_switch",
                // 0.46.6: files on ticket messages.
                "0232_ticket_attachments",
                // 0.46.6: Sew chat for agents (S30).
                "0234_sew_chat",
                // 0.46.6: compute queue "N of M" (provisional number).
                "0240_compute_queue_of",
                // 0.46.6: compute per-submitter cap (provisional number).
                "0241_compute_submitter_cap",
                // 0.46.6: App custom domains (state, TXT proof, primary).
                "0242_app_custom_domains",
                // 0.46.6: verified addresses (email notifications part 2, V).
                "0244_email_verified_addresses",
                // 0.46.6: delivery outcomes, suppressions, pauses (email notifications part 2, N6).
                "0245_email_notify_outcomes",
                // 0.46.6: send-only apex senders (email notifications part 2, N7).
                "0246_email_sender_envelope",
                // 0.46.6: agent email notices (email notifications part 2, N10a).
                "0247_email_agent_notices",
                // 0.46.6: the delivery webhook's queue link (email notifications part 2, N6).
                "0248_email_notify_queue",
                // 0.46.7: the pinned Mobile tab switch.
                "0250_workspace_mobile_tab",
                // 0.46.7: worktree sidecars (Workbench W1).
                "0251_sidecar_worktrees",
                // 0.46.7: bigger sealed push buckets (push-e2e-v2, K2).
                "0252_push_e2e_v2",
                // 0.46.7: `k2 publish` visibility modes.
                "0253_site_visibility",
                // 0.46.7: `k2 publish run --dev`'s caps and idle-stop mark.
                "0254_publish_dev_process",
                // 0.46.7: an App's update feed (Tauri core TC-7).
                "0255_app_updates",
                // 0.46.7: hosted mail forwarding to outside addresses.
                "0256_mail_forwards",
                // 0.46.7: prompt stash sync (stash-sync-v1).
                "0257_stash_sync",
                // 0.46.8: project chat client keys (post-idempotency-v1).
                "0258_client_msg_ids",
                // 0.46.8: custom domains through K2's relays (Path B).
                "0259_custom_domain_relay",
                "0260_mail_forward_destinations",
                // 0.46.8: where answers to an outbound go.
                "0261_mail_outbound_reply_to",
                "0262_mail_forward_volume",
                "0263_chat_refresh_switch",
                "0264_person_pictures",
                "0267_delivery_journal",
                // 0.46.9: Sew ship kind box-backup.
                "0268_sew_ship_box_backup",
                // 0.46.9: App client logs.
                "0269_app_client_logs",
                // 0.46.9: k2-node rollouts.
                "0270_compute_node_rollouts",
                // 0.46.9: compute package requests.
                "0271_compute_pkg_requests",
                // 0.46.9: compute git access.
                "0272_compute_git_access",
                // 0.46.10: k2 ci.
                "0273_ci",
                // 0.46.10: node rosters, lanes, seats.
                "0274_compute_node_roster",
                // 0.46.10: the seat's lane template (C3b).
                "0275_compute_seat_lane",
                // 0.46.11: GPU jobs (the grant's allow_gpu).
                "0276_compute_gpu_grant",
                // 0.46.11: a main chat's pre-allocated, not-yet-started id.
                "0277_workspace_sessions_unstarted_id",
                // 0.46.11: Reminders.
                "0278_heartbeat_reminders",
                // 0.46.11: agent mail notices.
                "0279_mail_watch",
                // 0.46.11: named Postgres clusters.
                "0280_pg_named_clusters",
                // 0.46.11: the remote desktop tab.
                "0281_desktop",
                // 0.46.11: a project's default view.
                "0282_project_group_default_view",
                // 0.46.11: the Org Chart.
                "0283_org_chart",
                // 0.46.11: the mailbox access log.
                "0284_mail_reader_audit",
                // 0.46.11: the Send feedback to K2 outbox.
                "0285_product_feedback",
                // 0.46.11: the node key chain and taint memory (trust review).
                "0286_compute_key_chain",
                // 0.46.11: k2 ci release and evidence.
                "0287_ci_release",
                // 0.46.11: who linked each linked inbox (mail reader).
                "0288_mail_linked_by",
                // 0.46.11: a screenshot on Send feedback to K2.
                "0289_product_feedback_screenshot",
                // The setup checklist.
                "0290_first_run",
                // 0.46.11: drafted replies (the mail reader's drafts).
                "0292_mail_drafts",
                // Kessel at first run: the seat.
                "0293_orchestrator",
                // 0.46.11: an App's database connections (k2 app db connect).
                "0294_app_db_connections",
                // CI test history (compute Blacksmith class T1).
                "0295_ci_test_history",
                "0296_compute_job_stats",
                // CI monitors (compute Blacksmith class O1).
                "0297_ci_monitors",
                // 0.46.12: hiring and sidecars, two switches.
                "0299_agents_hire",
                // CI trusted branches (compute Blacksmith class B2).
                "0300_ci_trusted_branches",
                // 0.46.12: "Allow a virtual desktop".
                "0301_desktop_agents",
                // 0.46.13: one agent's own view on a project.
                "0302_project_group_member_view",
                "0303_approval_requests",
                // 0.46.13: one-click suite Apps.
                "0304_suite_apps",
                // 0.46.13: Home groups (icon, recent first, pins).
                "0305_home_groups",
                // 0.46.13: people and channels on Home (row kinds).
                "0306_home_chat_rows",
                // 0.46.13: those rows in their own table (0.46.12 rollback).
                "0307_home_chat_rows_apart",
                // 0.46.15: compute_jobs indexes (placement lock hold).
                "0312_compute_jobs_state_index",
                // 0.46.15: compute job env values beside the plan.
                "0313_compute_job_env",
                // 0.46.15: Claude sign-in end times and their warnings.
                "0315_llm_sign_in_warnings",
                // 0.46.16: content-bound delivery records (Postal S2).
                "0310_msg_deliveries_badges",
                // 0.46.16: Postal handles and friends (Postal S3).
                "0311_postal_friends",
                // 0.46.16: hiring back for workspaces from before 0299.
                "0319_agents_hire_restore",
                // 0.46.17: read-only calendar links (calendar S1).
                "0316_calendar_link_s1",
                // 0.46.17: who a permission card asks.
                "0318_permission_request_approvers",
                // 0.46.17: LLM subscription auto-rotate.
                "0314_llm_auto_next",
                // The k5 CLI's usage counters.
                "0308_cli_usage_counts",
                // 0.46.17: a phone's PushKit VoIP token.
                "0320_push_device_voip",
                // 0.46.17: draft kind and idempotency key.
                "0321_mail_drafts_kind_key",
                // 0.46.17: ticket discussions on the Thread store.
                "0322_ticket_threads",
                // 0.46.18: user namespaces in compute jobs (the grant's allow_userns).
                "0333_compute_userns_grant",
                // After 0.46.17: the Supabase-compatible layer.
                "0326_app_compat",
                // After 0.46.17: App cron and point-in-time restore records.
                "0328_app_cron",
                // 0.46.17: an agent's isolation mode.
                "0323_agent_isolation_mode",
                // A template hire's held permission records (T3).
                "0330_hire_permission_records",
                // The hello a template hire wrote (T9).
                "0332_template_hello_records",
                // project chats on the Thread store.
                "0331_project_chat_threads",
                // 0.46.19: who stopped a job run, and a skipped row's slot.
                "0342_job_run_stop_and_slot",
                // 0.46.19: wake-when heartbeats' checks.
                "0343_heartbeat_checks",
                // what each update's signature check found (B-6).
                "0337_update_verifications",
                // the person an agent acts for (B-7).
                "0338_agent_principal",
                // Permission card tiers: the general switch and the answer record.
                "0339_card_tiers",
                // 0.46.20: phone approver keys (ON from a phone).
                "0344_approver_keys",
                // 0.46.20: share a compute node by assigning it.
                "0345_compute_share_offers",
                // 0.46.20: replies to Send feedback to K2.
                "0336_product_feedback_replies",
                // 0.46.20: an agent opens a private site once, on a card.
                "0346_site_open_grants",
                // 0.46.20: the email approval card.
                "0347_mail_send_cards",
                // 0.47.0: the K5 Admin Agent switches.
                "0341_admin_agents",
                // 0.47.4: what a folder-trust decision covers.
                "0354_folder_trust_parts",
                // 0.47.5: what msg log and msg show read.
                "0355_msg_delivery_log",
                // 0.47.5: projects added to Home.
                "0349_homes_project_items",
                // 0.47.5: the guided tours' progress.
                "0350_first_run_tour",
                // 0.47.1: compute join links.
                "0353_compute_join_links",
                // 0.47.2: second-step sign-in factors.
                "0351_auth_factors",
                // 0.47.5: the Sessions in the Thread switch.
                "0356_workspace_sessions_in_thread",
                // 0.47.5: the message hold's switch.
                "0357_workspace_hold_messages",
            ],
            "tail migrations out of order: {names:?}"
        );
    }

    /// A 0.45.7 database (last migration 0164) upgrades to 0.46.0: the
    /// 0.46.0 tail (0165–0181 as landed: runtime, Sew, box services, probe
    /// grace, review notes, Design mode, clone imports, Gardens manage) apply
    /// in order on top of existing rows, which keep their data and get the
    /// new columns' defaults.
    #[test]
    fn a_045_7_database_upgrades_through_the_046_0_tail() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0164_garden_data")).unwrap();
        let last: String = conn
            .query_row("SELECT name FROM _migrations ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(last, "0164_garden_data", "the 0.45.7 database stops at 0164");
        assert!(!table_names(&conn).iter().any(|n| n == "apps"), "0.45.7 has no runtime tables");
        conn.execute(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) \
             VALUES ('svc-old', 'p-old', 'site', 'npm start', '/srv/site', 3000, 'tunnel', 'running')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        let mut stmt = conn
            .prepare("SELECT name FROM _migrations WHERE name >= '0165' ORDER BY id")
            .unwrap();
        let tail: Vec<String> = stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(
            tail,
            vec![
                "0165_app_runtime_core",
                "0166_sew_server",
                "0168_app_grace",
                "0169_app_egress",
                "0170_app_walls_lite",
                "0171_app_box_services",
                "0177_published_services_probe_timeout",
                "0178_git_review_notes",
                "0179_workspace_design_mode",
                "0180_clone_imports",
                "0181_gardens_manage",
                // 0.46.1 (lane 2 door) runs on top of the 0.46.0 tail.
                "0183_app_door",
                // 0.46.1+: OAuth v2 for linked inboxes (MCS1).
                "0188_mail_oauth_v2",
                "0189_push_device_previews",
                "0190_thread_read",
                "0193_homes_sync",
                "0194_compute_manage",
                "0195_push_device_session",
                "0197_agent_app_permissions",
                "0201_pg_majors",
                "0211_push_device_keys",
                "0213_person_wallets",
                // 0.46.3: node sharing (the server's share mirror).
                "0214_compute_node_share",
                "0215_compute_jobs_node_queue",
                "0216_compute_node_servers",
                "0218_permission_cards",
                // 0.46.3 (behind the default-off switch): Garden access.
                "0219_garden_access",
                // 0.46.4: `k2 job` (daemon-run scheduled jobs).
                "0220_jobs",
                // 0.46.4: App runtime update continuity.
                "0221_app_rehost",
                // 0.46.4: box usage trends (held for Slice B, after 0219).
                "0217_app_resource_samples",
                // 0.46.4: folder-trust decisions (security sweep SS9).
                "0223_folder_trust",
                // 0.46.4: live dual-run of one database (after 0217).
                "0222_pg_dual_runs",
                // 0.46.4: "Let this agent manage its Apps' users".
                "0225_app_users_switch",
                // 0.46.5: App handover (after 0225).
                "0226_app_handovers",
                // 0.46.5: Email Notifications (senders, relays, log).
                "0227_email_notifications",
                // 0.46.5: compute job tiers.
                "0230_compute_job_tiers",
                // 0.46.5: the manifest is part of a widget's version (S0).
                "0231_zen_version_carry",
                // 0.46.6: mobile development (the sim switch, sim sessions).
                "0233_sim_switch",
                // 0.46.6: files on ticket messages.
                "0232_ticket_attachments",
                // 0.46.6: Sew chat for agents (S30).
                "0234_sew_chat",
                // 0.46.6: compute queue "N of M" (provisional number).
                "0240_compute_queue_of",
                // 0.46.6: compute per-submitter cap (provisional number).
                "0241_compute_submitter_cap",
                // 0.46.6: App custom domains (state, TXT proof, primary).
                "0242_app_custom_domains",
                // 0.46.6: verified addresses (email notifications part 2, V).
                "0244_email_verified_addresses",
                // 0.46.6: delivery outcomes, suppressions, pauses (email notifications part 2, N6).
                "0245_email_notify_outcomes",
                // 0.46.6: send-only apex senders (email notifications part 2, N7).
                "0246_email_sender_envelope",
                // 0.46.6: agent email notices (email notifications part 2, N10a).
                "0247_email_agent_notices",
                // 0.46.6: the delivery webhook's queue link (email notifications part 2, N6).
                "0248_email_notify_queue",
                // 0.46.7: the pinned Mobile tab switch.
                "0250_workspace_mobile_tab",
                // 0.46.7: worktree sidecars (Workbench W1).
                "0251_sidecar_worktrees",
                // 0.46.7: bigger sealed push buckets (push-e2e-v2, K2).
                "0252_push_e2e_v2",
                // 0.46.7: `k2 publish` visibility modes.
                "0253_site_visibility",
                // 0.46.7: `k2 publish run --dev`'s caps and idle-stop mark.
                "0254_publish_dev_process",
                // 0.46.7: an App's update feed (Tauri core TC-7).
                "0255_app_updates",
                // 0.46.7: hosted mail forwarding to outside addresses.
                "0256_mail_forwards",
                // 0.46.7: prompt stash sync (stash-sync-v1).
                "0257_stash_sync",
                // 0.46.8: project chat client keys (post-idempotency-v1).
                "0258_client_msg_ids",
                // 0.46.8: custom domains through K2's relays (Path B).
                "0259_custom_domain_relay",
                "0260_mail_forward_destinations",
                // 0.46.8: where answers to an outbound go.
                "0261_mail_outbound_reply_to",
                "0262_mail_forward_volume",
                "0263_chat_refresh_switch",
                "0264_person_pictures",
                "0267_delivery_journal",
                // 0.46.9: Sew ship kind box-backup.
                "0268_sew_ship_box_backup",
                // 0.46.9: App client logs.
                "0269_app_client_logs",
                // 0.46.9: k2-node rollouts.
                "0270_compute_node_rollouts",
                // 0.46.9: compute package requests.
                "0271_compute_pkg_requests",
                // 0.46.9: compute git access.
                "0272_compute_git_access",
                // 0.46.10: k2 ci.
                "0273_ci",
                // 0.46.10: node rosters, lanes, seats.
                "0274_compute_node_roster",
                // 0.46.10: the seat's lane template (C3b).
                "0275_compute_seat_lane",
                // 0.46.11: GPU jobs (the grant's allow_gpu).
                "0276_compute_gpu_grant",
                // 0.46.11: a main chat's pre-allocated, not-yet-started id.
                "0277_workspace_sessions_unstarted_id",
                // 0.46.11: Reminders.
                "0278_heartbeat_reminders",
                // 0.46.11: agent mail notices.
                "0279_mail_watch",
                // 0.46.11: named Postgres clusters.
                "0280_pg_named_clusters",
                // 0.46.11: the remote desktop tab.
                "0281_desktop",
                // 0.46.11: a project's default view.
                "0282_project_group_default_view",
                // 0.46.11: the Org Chart.
                "0283_org_chart",
                // 0.46.11: the mailbox access log.
                "0284_mail_reader_audit",
                // 0.46.11: the Send feedback to K2 outbox.
                "0285_product_feedback",
                // 0.46.11: the node key chain and taint memory (trust review).
                "0286_compute_key_chain",
                // 0.46.11: k2 ci release and evidence.
                "0287_ci_release",
                // 0.46.11: who linked each linked inbox (mail reader).
                "0288_mail_linked_by",
                // 0.46.11: a screenshot on Send feedback to K2.
                "0289_product_feedback_screenshot",
                // The setup checklist.
                "0290_first_run",
                // 0.46.11: drafted replies (the mail reader's drafts).
                "0292_mail_drafts",
                // Kessel at first run: the seat.
                "0293_orchestrator",
                // 0.46.11: an App's database connections (k2 app db connect).
                "0294_app_db_connections",
                // CI test history (compute Blacksmith class T1).
                "0295_ci_test_history",
                "0296_compute_job_stats",
                // CI monitors (compute Blacksmith class O1).
                "0297_ci_monitors",
                // 0.46.12: hiring and sidecars, two switches.
                "0299_agents_hire",
                // CI trusted branches (compute Blacksmith class B2).
                "0300_ci_trusted_branches",
                // 0.46.12: "Allow a virtual desktop".
                "0301_desktop_agents",
                // 0.46.13: one agent's own view on a project.
                "0302_project_group_member_view",
                "0303_approval_requests",
                // 0.46.13: one-click suite Apps.
                "0304_suite_apps",
                // 0.46.13: Home groups (icon, recent first, pins).
                "0305_home_groups",
                // 0.46.13: people and channels on Home (row kinds).
                "0306_home_chat_rows",
                // 0.46.13: those rows in their own table (0.46.12 rollback).
                "0307_home_chat_rows_apart",
                // 0.46.15: compute_jobs indexes (placement lock hold).
                "0312_compute_jobs_state_index",
                // 0.46.15: compute job env values beside the plan.
                "0313_compute_job_env",
                // 0.46.15: Claude sign-in end times and their warnings.
                "0315_llm_sign_in_warnings",
                // 0.46.16: content-bound delivery records (Postal S2).
                "0310_msg_deliveries_badges",
                // 0.46.16: Postal handles and friends (Postal S3).
                "0311_postal_friends",
                // 0.46.16: hiring back for workspaces from before 0299.
                "0319_agents_hire_restore",
                // 0.46.17: read-only calendar links (calendar S1).
                "0316_calendar_link_s1",
                // 0.46.17: who a permission card asks.
                "0318_permission_request_approvers",
                // 0.46.17: LLM subscription auto-rotate.
                "0314_llm_auto_next",
                // The k5 CLI's usage counters.
                "0308_cli_usage_counts",
                // 0.46.17: a phone's PushKit VoIP token.
                "0320_push_device_voip",
                // 0.46.17: draft kind and idempotency key.
                "0321_mail_drafts_kind_key",
                // 0.46.17: ticket discussions on the Thread store.
                "0322_ticket_threads",
                // 0.46.18: user namespaces in compute jobs (the grant's allow_userns).
                "0333_compute_userns_grant",
                // After 0.46.17: the Supabase-compatible layer.
                "0326_app_compat",
                // After 0.46.17: App cron and point-in-time restore records.
                "0328_app_cron",
                // 0.46.17: an agent's isolation mode.
                "0323_agent_isolation_mode",
                // A template hire's held permission records (T3).
                "0330_hire_permission_records",
                // The hello a template hire wrote (T9).
                "0332_template_hello_records",
                // project chats on the Thread store.
                "0331_project_chat_threads",
                // 0.46.19: who stopped a job run, and a skipped row's slot.
                "0342_job_run_stop_and_slot",
                // 0.46.19: wake-when heartbeats' checks.
                "0343_heartbeat_checks",
                // what each update's signature check found (B-6).
                "0337_update_verifications",
                // the person an agent acts for (B-7).
                "0338_agent_principal",
                // Permission card tiers: the general switch and the answer record.
                "0339_card_tiers",
                // 0.46.20: phone approver keys (ON from a phone).
                "0344_approver_keys",
                // 0.46.20: share a compute node by assigning it.
                "0345_compute_share_offers",
                // 0.46.20: replies to Send feedback to K2.
                "0336_product_feedback_replies",
                // 0.46.20: an agent opens a private site once, on a card.
                "0346_site_open_grants",
                // 0.46.20: the email approval card.
                "0347_mail_send_cards",
                // 0.47.0: the K5 Admin Agent switches.
                "0341_admin_agents",
                // 0.47.4: what a folder-trust decision covers.
                "0354_folder_trust_parts",
                // 0.47.5: what msg log and msg show read.
                "0355_msg_delivery_log",
                // 0.47.5: projects added to Home.
                "0349_homes_project_items",
                // 0.47.5: the guided tours' progress.
                "0350_first_run_tour",
                // 0.47.1: compute join links.
                "0353_compute_join_links",
                // 0.47.2: second-step sign-in factors.
                "0351_auth_factors",
                // 0.47.5: the Sessions in the Thread switch.
                "0356_workspace_sessions_in_thread",
                // 0.47.5: the message hold's switch.
                "0357_workspace_hold_messages",
            ],
            "0.46.0 tail on a 0.45.7 database: {tail:?}"
        );
        let (cmd, probe, pending): (String, Option<i64>, i64) = conn
            .query_row(
                "SELECT cmd, probe_timeout_ms, hostname_pending FROM published_services WHERE id = 'svc-old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(cmd, "npm start", "the old row keeps its data");
        assert_eq!(probe, None, "no per-service grace: the daemon default");
        assert_eq!(pending, 0, "not waiting for a first answer");
        for t in ["apps", "app_widenings", "app_egress_policy", "app_egress_hosts"] {
            assert!(table_names(&conn).iter().any(|n| n == t), "{t} missing after the upgrade");
        }
        // Running again is a no-op (every name is recorded once).
        run_migrations(&conn).unwrap();
        let again: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name >= '0165'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(again, tail.len() as i64, "the 0.46.0 tail is recorded once: {tail:?}");
    }

    /// 0218 (permission cards) on a database that stops just before it
    /// (0213 on r4): existing workspaces keep their rows and get the
    /// per-agent switch OFF, the two tables appear empty, a second run is a
    /// no-op, and the column never reaches `Project`'s JSON (vs-live C8:
    /// off = today).
    #[test]
    fn a_pre_0218_database_upgrades_through_0218_permission_cards() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0213_person_wallets")).unwrap();
        assert!(!table_names(&conn).iter().any(|n| n == "permission_requests"), "no cards tables before 0218");
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p-old', 'old', '/tmp/p-old')", []).unwrap();
        let before = serde_json::to_value(crate::db::schema::Project::get(&conn, "p-old").unwrap()).unwrap();

        run_migrations(&conn).unwrap();
        let switch: i64 = conn
            .query_row("SELECT agents_can_request_permissions FROM projects WHERE id = 'p-old'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(switch, 0, "existing workspaces start with the per-agent switch off");
        for t in ["permission_requests", "permission_notes"] {
            assert!(table_names(&conn).iter().any(|n| n == t), "{t} missing after 0218");
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{t} starts empty");
        }
        let after = serde_json::to_value(crate::db::schema::Project::get(&conn, "p-old").unwrap()).unwrap();
        assert_eq!(after, before, "Project JSON is byte-identical across 0218");
        assert!(!after.to_string().contains("RequestPermissions"), "the switch column is never serialized");
        run_migrations(&conn).unwrap();
        let once: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0218_permission_cards'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(once, 1, "0218 is recorded once");
    }

    /// 0219 (Garden access, prd-garden-access-v1 A1) on a 0.46.3 database
    /// that stops at 0218: existing workspaces and Zen rows keep their data,
    /// the four tables appear EMPTY (G0a: off = 0.46.3 plus empty tables),
    /// `Project`'s JSON is byte-identical, and a second run is a no-op.
    #[test]
    fn a_pre_0219_database_upgrades_through_0219_garden_access() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0218_permission_cards")).unwrap();
        let tables = ["zen_garden_access", "zen_garden_made", "zen_garden_access_asks", "zen_garden_events"];
        for t in tables {
            assert!(!table_names(&conn).iter().any(|n| n == t), "{t} must not exist before 0219");
        }
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p-old', 'old', '/tmp/p-old')", []).unwrap();
        conn.execute(
            "INSERT INTO zen_widget_authors (widget, hash, author_kind, author_project_id, source, caller_kind, signed_at)
             VALUES ('board', printf('%064d', 1), 'agent', 'p-old', 'sign', 'agent', 1)",
            [],
        )
        .unwrap();
        let before = serde_json::to_value(crate::db::schema::Project::get(&conn, "p-old").unwrap()).unwrap();

        run_migrations(&conn).unwrap();
        for t in tables {
            assert!(table_names(&conn).iter().any(|n| n == t), "{t} missing after 0219");
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{t} starts empty: the switch is off and nothing fills it");
        }
        let stamps: i64 = conn.query_row("SELECT COUNT(*) FROM zen_widget_authors", [], |r| r.get(0)).unwrap();
        assert_eq!(stamps, 1, "existing stamps are untouched");
        let after = serde_json::to_value(crate::db::schema::Project::get(&conn, "p-old").unwrap()).unwrap();
        assert_eq!(after, before, "Project JSON is byte-identical across 0219");
        run_migrations(&conn).unwrap();
        let once: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0219_garden_access'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(once, 1, "0219 is recorded once");
    }

    /// 0222 (prd-app-pg-choice-dualrun-v1 PA42) on a database that stops at
    /// 0217: the table appears empty, its state CHECK refuses an unknown
    /// state, one open run per database (a finished one doesn't count), and
    /// a re-run is a no-op.
    #[test]
    fn a_pre_0222_database_upgrades_through_0222_dual_runs() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0217_app_resource_samples")).unwrap();
        assert!(!table_names(&conn).iter().any(|n| n == "sql_dual_runs"), "no table before 0222");
        run_migrations(&conn).unwrap();
        assert!(table_names(&conn).iter().any(|n| n == "sql_dual_runs"));
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM sql_dual_runs", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        let ins = |id: &str, state: &str| {
            conn.execute(
                "INSERT INTO sql_dual_runs (id, database_id, db, from_major, to_major, state, started_at) VALUES (?1, 'd1', 'ws_a', 16, 17, ?2, 1)",
                params![id, state],
            )
        };
        assert!(ins("r0", "copying").is_err(), "unknown state refused");
        ins("r1", "syncing").unwrap();
        assert!(ins("r2", "setting_up").is_err(), "one open run per database");
        conn.execute("UPDATE sql_dual_runs SET state = 'aborted' WHERE id = 'r1'", []).unwrap();
        ins("r2", "setting_up").unwrap();
        conn.execute("UPDATE sql_dual_runs SET state = 'switched' WHERE id = 'r2'", []).unwrap();
        ins("r3", "streaming").unwrap();
        run_migrations(&conn).unwrap();
        let once: i64 = conn.query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0222_pg_dual_runs'", [], |r| r.get(0)).unwrap();
        assert_eq!(once, 1);
    }

    /// 0220 (`k2 job`, prd-vault-gaps-v1 item 5) on a database that stops
    /// at 0219: workspaces keep their rows and `Project` JSON, the three
    /// tables appear empty (nothing runs until a job is added), the
    /// one-row `job_settings` refuses a second row, and a re-run is a no-op.
    #[test]
    fn a_pre_0220_database_upgrades_through_0220_jobs() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0219_garden_access")).unwrap();
        let tables = ["jobs", "job_runs", "job_settings"];
        for t in tables {
            assert!(!table_names(&conn).iter().any(|n| n == t), "{t} must not exist before 0220");
        }
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p-old', 'old', '/tmp/p-old')", []).unwrap();
        let before = serde_json::to_value(crate::db::schema::Project::get(&conn, "p-old").unwrap()).unwrap();
        run_migrations(&conn).unwrap();
        for t in tables {
            assert!(table_names(&conn).iter().any(|n| n == t), "{t} missing after 0220");
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{t} starts empty");
        }
        let after = serde_json::to_value(crate::db::schema::Project::get(&conn, "p-old").unwrap()).unwrap();
        assert_eq!(after, before, "Project JSON is byte-identical across 0220");
        assert!(
            conn.execute("INSERT INTO job_settings (id, paused) VALUES (2, 1)", []).is_err(),
            "job_settings holds one row (id = 1)"
        );
        run_migrations(&conn).unwrap();
        let once: i64 =
            conn.query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0220_jobs'", [], |r| r.get(0)).unwrap();
        assert_eq!(once, 1, "0220 is recorded once");
    }

    /// 0221 (prd-app-runtime-update-continuity-v1 §7, T12) on a database
    /// that stops at 0220: an existing App keeps its row and gets
    /// `rehost_policy = 'auto'`; an existing deployment keeps its data and
    /// gets NULL `error_code` / `runtime_json` (NULL fingerprint = due, R10);
    /// the policy CHECK refuses an unknown value; a second run is a no-op.
    #[test]
    fn a_pre_0221_database_upgrades_through_0221_app_rehost() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0220_jobs")).unwrap();
        conn.execute(
            "INSERT INTO apps (app_id, service_id, owner_workspace, isolation, front_port, state, created_by, created_at, updated_at) \
             VALUES ('hearth', 'svc-hearth', 'p-1', 'container', 41000, 'running', 'owner', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO deployments (id, app_id, kind, actor, result, error, started_at) \
             VALUES ('d-000000000001', 'hearth', 'restart', 'system', 'failed', 'engine_unavailable: protocol 2 vs 3', 5)",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        let (policy, window, warm, until): (String, Option<String>, Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT rehost_policy, rehost_window, warm_deployment, warm_until FROM apps WHERE app_id = 'hearth'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!((policy.as_str(), window, warm, until), ("auto", None, None, None));
        let (err, code, fp, ready): (String, Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT error, error_code, runtime_json, ready_json FROM deployments WHERE id = 'd-000000000001'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!((err.as_str(), code, fp, ready), ("engine_unavailable: protocol 2 vs 3", None, None, None));
        let bad = conn.execute("UPDATE apps SET rehost_policy = 'sometimes' WHERE app_id = 'hearth'", []);
        assert!(bad.is_err(), "the policy CHECK refuses an unknown value");
        // An App that can't run two copies pauses briefly
        // and updates by default; `defer` is the per-App opt-out.
        let no_overlap: String =
            conn.query_row("SELECT rehost_when_no_overlap FROM apps WHERE app_id = 'hearth'", [], |r| r.get(0)).unwrap();
        assert_eq!(no_overlap, "pause");
        assert!(conn.execute("UPDATE apps SET rehost_when_no_overlap = 'later' WHERE app_id = 'hearth'", []).is_err());
        conn.execute("UPDATE apps SET rehost_when_no_overlap = 'defer' WHERE app_id = 'hearth'", []).unwrap();
        conn.execute("UPDATE apps SET rehost_policy = 'manual' WHERE app_id = 'hearth'", []).unwrap();
        run_migrations(&conn).unwrap();
        let once: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0221_app_rehost'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(once, 1, "0221 is recorded once");
    }

    /// 0268 (Sew ship kind box-backup, 0.46.9) on a 0.46.8 database: the
    /// Sew row is kept column for column, `ship_kind` takes 'box-backup',
    /// anything else 0166 refused is still refused, and a second run is a
    /// no-op.
    #[test]
    fn a_046_8_database_upgrades_through_0268_sew_ship_box_backup() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0264_person_pictures")).unwrap();
        conn.execute(
            "INSERT INTO sew_server (id, status, pinned_version, installed_version, install_id, mirror_kind, mirror_path, \
             ship_kind, ship_path, last_error, updated_at) \
             VALUES (1, 'running', '0.7.3', '0.7.3', '48831765147549701', 'dir', '/mnt/keys', 'dir', '/mnt/offbox', 'old', 42)",
            [],
        )
        .unwrap();
        let refused = conn.execute("UPDATE sew_server SET ship_kind = 'box-backup' WHERE id = 1", []);
        assert!(refused.is_err(), "0.46.8's CHECK refuses box-backup");

        run_migrations(&conn).unwrap();
        let row: (String, String, Option<String>, String, Option<String>, Option<String>, i64) = conn
            .query_row(
                "SELECT status, mirror_kind, mirror_path, ship_kind, ship_path, last_error, updated_at FROM sew_server WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            ("running".into(), "dir".into(), Some("/mnt/keys".into()), "dir".into(), Some("/mnt/offbox".into()), Some("old".into()), 42),
            "the row is kept"
        );
        conn.execute("UPDATE sew_server SET ship_kind = 'box-backup', ship_path = NULL WHERE id = 1", []).unwrap();
        for bad in ["UPDATE sew_server SET ship_kind = 's3'", "UPDATE sew_server SET mirror_kind = 'box-backup'", "UPDATE sew_server SET status = 'gone'"] {
            assert!(conn.execute(bad, []).is_err(), "{bad} is still refused");
        }
        assert!(
            conn.execute("INSERT INTO sew_server (id, status, pinned_version, updated_at) VALUES (2, 'running', '0.7.3', 1)", []).is_err(),
            "still one row"
        );
        run_migrations(&conn).unwrap();
        let kind: String = conn.query_row("SELECT ship_kind FROM sew_server WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(kind, "box-backup", "a second run changes nothing");
        assert!(!table_names(&conn).iter().any(|n| n == "sew_server_0268"), "the copy is renamed into place");
    }

    /// T-MIG-5 (prd-permission-card-tiers-v1 §3.2): 0339 on a database
    /// with two agents, one with the admin switch on and one off: both get
    /// the general switch ON, and no other column of either row changes
    /// (bite: "default 0339's column to 0"). The answer record starts empty
    /// and refuses UPDATE and DELETE.
    #[test]
    fn t_mig_5_0339_turns_general_on_for_every_agent_and_changes_nothing_else() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0331_project_chat_threads")).unwrap();
        conn.execute("INSERT INTO projects (id, name, path, agents_can_request_permissions) VALUES ('p-on', 'on', '/tmp/p-on', 1)", []).unwrap();
        conn.execute("INSERT INTO projects (id, name, path, agents_can_request_permissions) VALUES ('p-off', 'off', '/tmp/p-off', 0)", []).unwrap();
        let cols: Vec<String> = {
            let mut st = conn.prepare("SELECT name FROM pragma_table_info('projects') ORDER BY cid").unwrap();
            st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let snapshot = |conn: &Connection, id: &str| -> Vec<String> {
            cols.iter()
                .map(|c| conn.query_row(&format!("SELECT quote(\"{c}\") FROM projects WHERE id = ?1"), [id], |r| r.get::<_, String>(0)).unwrap())
                .collect()
        };
        let before_on = snapshot(&conn, "p-on");
        let before_off = snapshot(&conn, "p-off");
        run_migrations(&conn).unwrap();
        for (id, admin, before) in [("p-on", 1, before_on), ("p-off", 0, before_off)] {
            let (a, g): (i64, i64) = conn
                .query_row("SELECT agents_can_request_permissions, agents_can_ask_person FROM projects WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            assert_eq!((a, g), (admin, 1), "{id}: admin unchanged, general on");
            assert_eq!(snapshot(&conn, id), before, "{id}: no other column changed");
        }
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p-new', 'new', '/tmp/p-new')", []).unwrap();
        let g: i64 = conn.query_row("SELECT agents_can_ask_person FROM projects WHERE id = 'p-new'", [], |r| r.get(0)).unwrap();
        assert_eq!(g, 1, "a new agent's general switch is on");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM card_answers", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "the answer record starts empty");
    }

    /// 0217 (box usage trends, prd-app-resources-disk-guard-v1 Slice B) on a
    /// 0.46.3 database (last migration 0219): it applies after 0219 and 0220, adds one
    /// empty table that refuses an unknown subject or resolution, keeps the
    /// existing rows, and a second run is a no-op.
    #[test]
    fn a_046_3_database_upgrades_through_0217_app_resource_samples() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0219_garden_access")).unwrap();
        assert!(!table_names(&conn).iter().any(|n| n == "app_resource_samples"), "0.46.3 has no trends table");
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p-old', 'old', '/tmp/p-old')", []).unwrap();

        run_migrations(&conn).unwrap();
        let top: String = conn.query_row("SELECT name FROM _migrations ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).unwrap();
        assert_eq!(top, "0357_workspace_hold_messages", "0357 (the message hold's switch) runs last, after 0356 (the Sessions in the Thread switch), after 0351 (second-step sign-in factors), after 0353 (compute join links), after 0350 (the guided tours' progress), after 0349 (projects added to Home), after 0355 (msg log columns), after 0354 (folder-trust decision parts), after 0341 (admin agent switches), after 0347 (the email approval card), after 0346 (site open grants), after 0336 (feedback replies), after 0345 (compute share offers), after 0344 (phone approver keys), after 0339 (card tiers), after 0338 (agent principal), after 0337 (update verifications), after 0343 (wake-when heartbeats' checks), after 0342 (job run stop and slot), after 0331 (project chat threads), after 0332 (the hello a template hire wrote), after 0330 (a hire's held permission records), after 0323 (isolation mode), after 0328 (App cron), after 0326 (compat layer), after 0333 (compute userns grant), after 0322 (ticket threads), 0321 (draft kind and key), 0320 (VoIP token), 0308 (k5 CLI usage counts), 0314 (LLM auto-rotate), 0318 (permission request approvers), 0316 (calendar S1), 0319 (hiring restored, 0.46.16), 0311 (Postal friends), 0310 (delivery badges), 0315 (Claude sign-in warnings), 0313 (compute job env), 0312 (compute_jobs indexes), 0307 (Home chat rows apart), 0306 (Home chat rows), 0305 (Home groups), 0303 (signed approvals), 0302 (0.46.13), 0299 (0.46.12) and 0295 (CI test history)");
        let last: String = conn
            .query_row("SELECT name FROM _migrations WHERE name < '0224' ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(last, "0222_pg_dual_runs", "0222 runs last of the 0.46.3 tail (then 0225, 0226, 0227, 0230 and 0231)");
        let before_last: String = conn
            .query_row("SELECT name FROM _migrations WHERE name < '0224' ORDER BY id DESC LIMIT 1 OFFSET 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before_last, "0223_folder_trust", "0223 runs after 0217, before 0222");
        let tail: Vec<String> = {
            let mut st = conn.prepare("SELECT name FROM _migrations WHERE name >= '0220' OR name = '0217_app_resource_samples' ORDER BY id").unwrap();
            st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            tail,
            vec![
                "0220_jobs",
                "0221_app_rehost",
                "0217_app_resource_samples",
                "0223_folder_trust",
                "0222_pg_dual_runs",
                "0225_app_users_switch",
                "0226_app_handovers",
                "0227_email_notifications",
                "0230_compute_job_tiers",
                "0231_zen_version_carry",
                "0233_sim_switch",
                "0232_ticket_attachments",
                "0234_sew_chat",
                "0240_compute_queue_of",
                "0241_compute_submitter_cap",
                "0242_app_custom_domains",
                "0244_email_verified_addresses",
                "0245_email_notify_outcomes",
                "0246_email_sender_envelope",
                "0247_email_agent_notices",
                "0248_email_notify_queue",
                "0250_workspace_mobile_tab",
                "0251_sidecar_worktrees",
                "0252_push_e2e_v2",
                "0253_site_visibility",
                "0254_publish_dev_process",
                "0255_app_updates",
                "0256_mail_forwards",
                "0257_stash_sync",
                "0258_client_msg_ids",
                "0259_custom_domain_relay",
                "0260_mail_forward_destinations",
                "0261_mail_outbound_reply_to",
                "0262_mail_forward_volume",
                "0263_chat_refresh_switch",
                "0264_person_pictures",
                "0267_delivery_journal",
                "0268_sew_ship_box_backup",
                "0269_app_client_logs",
                "0270_compute_node_rollouts",
                "0271_compute_pkg_requests",
                "0272_compute_git_access",
                "0273_ci",
                "0274_compute_node_roster",
                "0275_compute_seat_lane",
                "0276_compute_gpu_grant",
                "0277_workspace_sessions_unstarted_id",
                "0278_heartbeat_reminders",
                "0279_mail_watch",
                "0280_pg_named_clusters",
                "0281_desktop",
                "0282_project_group_default_view",
                "0283_org_chart",
                "0284_mail_reader_audit",
                "0285_product_feedback",
                "0286_compute_key_chain",
                "0287_ci_release",
                "0288_mail_linked_by",
                "0289_product_feedback_screenshot",
                "0290_first_run",
                "0292_mail_drafts",
                "0293_orchestrator",
                "0294_app_db_connections",
                "0295_ci_test_history",
                "0296_compute_job_stats",
                "0297_ci_monitors",
                "0299_agents_hire",
                "0300_ci_trusted_branches",
                "0301_desktop_agents",
                "0302_project_group_member_view",
                "0303_approval_requests",
                "0304_suite_apps",
                // 0.46.13: Home groups (icon, recent first, pins).
                "0305_home_groups",
                // 0.46.13: people and channels on Home (row kinds).
                "0306_home_chat_rows",
                // 0.46.13: those rows in their own table (0.46.12 rollback).
                "0307_home_chat_rows_apart",
                // 0.46.15: compute_jobs indexes (placement lock hold).
                "0312_compute_jobs_state_index",
                // 0.46.15: compute job env values beside the plan.
                "0313_compute_job_env",
                // 0.46.15: Claude sign-in end times and their warnings.
                "0315_llm_sign_in_warnings",
                // 0.46.16: content-bound delivery records (Postal S2).
                "0310_msg_deliveries_badges",
                // 0.46.16: Postal handles and friends (Postal S3).
                "0311_postal_friends",
                // 0.46.16: hiring back for workspaces from before 0299.
                "0319_agents_hire_restore",
                // 0.46.17: read-only calendar links (calendar S1).
                "0316_calendar_link_s1",
                // 0.46.17: who a permission card asks.
                "0318_permission_request_approvers",
                // 0.46.17: LLM subscription auto-rotate.
                "0314_llm_auto_next",
                // The k5 CLI's usage counters.
                "0308_cli_usage_counts",
                // 0.46.17: a phone's PushKit VoIP token.
                "0320_push_device_voip",
                // 0.46.17: draft kind and idempotency key.
                "0321_mail_drafts_kind_key",
                // 0.46.17: ticket discussions on the Thread store.
                "0322_ticket_threads",
                // 0.46.18: user namespaces in compute jobs (the grant's allow_userns).
                "0333_compute_userns_grant",
                // After 0.46.17: the Supabase-compatible layer.
                "0326_app_compat",
                // After 0.46.17: App cron and point-in-time restore records.
                "0328_app_cron",
                // 0.46.17: an agent's isolation mode.
                "0323_agent_isolation_mode",
                // A template hire's held permission records (T3).
                "0330_hire_permission_records",
                // The hello a template hire wrote (T9).
                "0332_template_hello_records",
                // project chats on the Thread store.
                "0331_project_chat_threads",
                // 0.46.19: who stopped a job run, and a skipped row's slot.
                "0342_job_run_stop_and_slot",
                // 0.46.19: wake-when heartbeats' checks.
                "0343_heartbeat_checks",
                // what each update's signature check found (B-6).
                "0337_update_verifications",
                // the person an agent acts for (B-7).
                "0338_agent_principal",
                // Permission card tiers: the general switch and the answer record.
                "0339_card_tiers",
                // 0.46.20: phone approver keys (ON from a phone).
                "0344_approver_keys",
                // 0.46.20: share a compute node by assigning it.
                "0345_compute_share_offers",
                // 0.46.20: replies to Send feedback to K2.
                "0336_product_feedback_replies",
                // 0.46.20: an agent opens a private site once, on a card.
                "0346_site_open_grants",
                // 0.46.20: the email approval card.
                "0347_mail_send_cards",
                // 0.47.0: the K5 Admin Agent switches.
                "0341_admin_agents",
                // 0.47.4: what a folder-trust decision covers.
                "0354_folder_trust_parts",
                // 0.47.5: what msg log and msg show read.
                "0355_msg_delivery_log",
                // 0.47.5: projects added to Home.
                "0349_homes_project_items",
                // 0.47.5: the guided tours' progress.
                "0350_first_run_tour",
                // 0.47.1: compute join links.
                "0353_compute_join_links",
                // 0.47.2: second-step sign-in factors.
                "0351_auth_factors",
                // 0.47.5: the Sessions in the Thread switch.
                "0356_workspace_sessions_in_thread",
                // 0.47.5: the message hold's switch.
                "0357_workspace_hold_messages",
            ],
            "0217 runs after 0220 and 0221 on a 0.46.3 database (then 0223, 0222, 0225, 0.46.5's 0226, 0227, 0230 and 0231, 0.46.6's 0233, 0232, 0234, 0240, 0241, 0242, 0244, 0245, 0246, 0247, 0248, then 0.46.7's 0250, 0251, 0252, 0253, 0254, 0255, 0256 and 0257, then 0.46.8's 0258, 0259, 0260 and 0262, then 0.46.9's 0268, 0269, 0270 and 0271, then 0.46.9's 0272, then 0.46.10's 0273, 0274 and 0275, then 0.46.11's 0276, 0277, 0278, 0279, 0280, 0281, 0282, 0283, 0284, 0285, 0286, 0287, 0288 and 0289, then the setup checklist's 0290, then 0292, then the K5 seat's 0293, then 0294, then 0295, 0296, 0297, 0299 and 0300, then 0.46.12's 0301, then 0302 and 0303, then suite Apps' 0304, then 0305, then 0306, then 0307, then 0.46.15's 0312, 0313 and 0315, then 0310, 0311 and 0319, then 0.46.17's 0316, 0318 and 0314, then 0308, then 0320, then 0321, then 0322, then 0333, then 0326, then 0328, then 0323, then 0330, then 0332, then 0331, then 0342, then 0343, then 0337, then 0338, then 0339, then 0.46.20's 0344, 0345, 0336, 0346 and 0347, then 0.47.0's 0341, then 0.47.4's 0354, then 0.47.5's 0355 and 0349, then the guided tours' 0350, then the join links' 0353, then the second-step factors' 0351, then the Sessions in the Thread switch's 0356, then the message hold's switch's 0357)"
        );
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM app_resource_samples", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "the trends table starts empty");
        let kept: i64 = conn.query_row("SELECT COUNT(*) FROM projects WHERE id = 'p-old'", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 1, "existing rows are untouched");
        conn.execute(
            "INSERT INTO app_resource_samples (subject_kind, subject_id, res, at, cpu_cores, mem_bytes) VALUES ('app', 'jobs', 60, 100, 0.5, 1024)",
            [],
        )
        .unwrap();
        for (kind, res) in [("disk", 60), ("app", 30)] {
            let bad = conn.execute(
                "INSERT INTO app_resource_samples (subject_kind, subject_id, res, at) VALUES (?1, 'x', ?2, 100)",
                params![kind, res],
            );
            assert!(bad.is_err(), "subject {kind} at res {res} must be refused");
        }
        run_migrations(&conn).unwrap();
        let once: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0217_app_resource_samples'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(once, 1, "0217 is recorded once");
    }

    /// A 0.46.0 database (last migration 0181) with a registered phone
    /// upgrades through 0189: the device row keeps its data, its new
    /// `previews` column is NULL (= on), and a second run is a no-op.
    #[test]
    fn a_046_0_database_upgrades_through_0189_push_device_previews() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0181_gardens_manage")).unwrap();
        let cols = |conn: &Connection| -> Vec<String> {
            let mut stmt = conn.prepare("PRAGMA table_info(push_devices)").unwrap();
            stmt.query_map([], |r| r.get::<_, String>(1)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert!(!cols(&conn).iter().any(|c| c == "previews"), "0.46.0 has no previews column");
        conn.execute(
            "INSERT INTO push_devices (device_id, platform, token, username, created_at, updated_at, last_seen_at) \
             VALUES ('d-old', 'apns', 'tok-old', 'owner', 1, 2, 3)",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        assert!(cols(&conn).iter().any(|c| c == "previews"), "0189 adds push_devices.previews");
        let (token, previews, seen): (String, Option<i64>, i64) = conn
            .query_row(
                "SELECT token, previews, last_seen_at FROM push_devices WHERE device_id = 'd-old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((token.as_str(), seen), ("tok-old", 3), "the old row keeps its data");
        assert_eq!(previews, None, "never set: NULL, which reads as previews on");

        run_migrations(&conn).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0189_push_device_previews'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "recorded once");
    }

    /// A 0.46.2 database (last migration 0194) with a registered phone
    /// upgrades through 0195: the row keeps its data (previews included),
    /// its new `session_sid` is NULL (a legacy, unlinked row), the session
    /// index exists, and a second run is a no-op.
    #[test]
    fn a_046_2_database_upgrades_through_0195_push_device_session() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0194_compute_manage")).unwrap();
        let cols = |conn: &Connection| -> Vec<String> {
            let mut stmt = conn.prepare("PRAGMA table_info(push_devices)").unwrap();
            stmt.query_map([], |r| r.get::<_, String>(1)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert!(!cols(&conn).iter().any(|c| c == "session_sid"), "0.46.2 has no session_sid column");
        conn.execute(
            "INSERT INTO push_devices (device_id, platform, token, username, created_at, updated_at, last_seen_at, previews) \
             VALUES ('d-0462', 'fcm', 'tok-0462', 'gina', 1, 2, 3, 0)",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        assert!(cols(&conn).iter().any(|c| c == "session_sid"), "0195 adds push_devices.session_sid");
        let (token, user, previews, seen, sid): (String, String, Option<i64>, i64, Option<String>) = conn
            .query_row(
                "SELECT token, username, previews, last_seen_at, session_sid FROM push_devices WHERE device_id = 'd-0462'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!((token.as_str(), user.as_str(), previews, seen), ("tok-0462", "gina", Some(0), 3));
        assert_eq!(sid, None, "a pre-0195 row is unlinked until its next register");
        let idx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_push_devices_session'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx, 1, "0195 adds the session index");

        run_migrations(&conn).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0195_push_device_session'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "recorded once");
    }

    /// A 0.46.2 database (0195 applied, before 0197) upgrades through 0197
    /// (Q4): a workspace with "Allow this agent to manage Apps" on keeps it
    /// (switch 1), gets switch 2 off, the cores its Apps' approved caps
    /// and allowed Sew presets use, and a review row; a workspace with the
    /// switch off gets nothing; a second run is a no-op.
    #[test]
    fn a_046_2_database_upgrades_through_0197_agent_app_permissions() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0195_push_device_session")).unwrap();
        let cols = |conn: &Connection| -> Vec<String> {
            let mut stmt = conn.prepare("PRAGMA table_info(projects)").unwrap();
            stmt.query_map([], |r| r.get::<_, String>(1)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert!(!cols(&conn).iter().any(|c| c == "agents_can_manage_apps_full"), "0.46.2 has no switch 2");
        for (id, manage) in [("w-on", 1), ("w-off", 0), ("w-bare", 1)] {
            conn.execute(
                "INSERT INTO projects (id, name, path, handle, agents_can_manage_skin) VALUES (?1, ?1, '/tmp/' || ?1, ?1, ?2)",
                params![id, manage],
            )
            .unwrap();
        }
        for (app, ws, caps) in [
            ("shop", "w-on", Some(r#"["thread:read","files:write","store:read"]"#)),
            ("blog", "w-on", Some(r#"["wiki:read","heartbeats:read"]"#)),
            ("chat", "w-on", None),
            ("side", "w-off", Some(r#"["store:write"]"#)),
            ("junk", "w-bare", Some("not json")),
        ] {
            conn.execute(
                "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at, approved_caps_json) \
                 VALUES (?1, 'svc-' || ?1, ?2, 'stopped', 'owner', 1, 1, ?3)",
                params![app, ws, caps],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO app_box_services (app_id, name, host_port, app_port, preset, source, status, added_by, added_at) \
             VALUES ('chat', 'sew-api', 8448, 8448, 'sew-api', 'request', 'allowed', 'owner', 1)",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        let row = |id: &str| -> (i64, i64, String) {
            conn.query_row(
                "SELECT agents_can_manage_skin, agents_can_manage_apps_full, app_cores FROM projects WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        assert_eq!(row("w-on"), (1, 0, r#"["db","files","sew","thread"]"#.to_string()), "switch 1 kept, switch 2 off, cores from live caps");
        assert_eq!(row("w-off"), (0, 0, "[]".to_string()), "switch off: no cores derived");
        assert_eq!(row("w-bare"), (1, 0, "[]".to_string()), "unreadable caps derive nothing");
        let review: Vec<(String, Option<i64>)> = {
            let mut st = conn.prepare("SELECT project_id, noted_at FROM app_access_review ORDER BY project_id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(review, vec![("w-bare".to_string(), None), ("w-on".to_string(), None)], "only the agents that had the switch on");

        run_migrations(&conn).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0197_agent_app_permissions'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "recorded once");
        // A workspace created after the upgrade starts with both off (Q3 = A).
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('w-new', 'w-new', '/tmp/w-new', 'w-new')", []).unwrap();
        assert_eq!(row("w-new"), (0, 0, "[]".to_string()));
    }

    /// A 0.46.2 box running Postgres 16 (0197 applied, before 0201)
    /// upgrades through 0201: the 5432 cluster `enable` read is recorded
    /// (16/main, 'k2', 'baked'), every database (dropped ones too) gets
    /// `cluster_major = 16` and `source_state = 'none'`, the default major
    /// is pinned to 16 (the 5432 cluster), the switch starts off, and `sql_moves`
    /// refuses states the machine doesn't have. A second run is a no-op.
    #[test]
    fn a_046_2_database_upgrades_through_0201_pg_majors() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0197_agent_app_permissions")).unwrap();
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)",
            [],
        )
        .unwrap();
        for (id, name, status) in [("d1", "ws_a", "active"), ("d2", "ws_b", "active"), ("d3", "ws_old", "dropped"), ("d4", "ws_a_test", "test")] {
            conn.execute(
                "INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES (?1, 'p', ?2, ?3, 1)",
                params![id, name, status],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('w1', 'w1', '/tmp/w1', 'w1')", []).unwrap();

        run_migrations(&conn).unwrap();
        let cluster: (i64, String, i64, String, String, String, String, String, String) = conn
            .query_row(
                "SELECT major, name, port, data_dir, unit, start_conf, state, role, origin FROM sql_clusters",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )
            .unwrap();
        assert_eq!(
            cluster,
            (
                16,
                "main".into(),
                5432,
                "/var/lib/postgresql/16/main".into(),
                "postgresql@16-main.service".into(),
                "auto".into(),
                "unknown".into(),
                "k2".into(),
                "baked".into()
            )
        );
        let rows: Vec<(String, Option<i64>, String, Option<i64>)> = {
            let mut st = conn
                .prepare("SELECT name, cluster_major, source_state, rollback_until FROM sql_databases ORDER BY name")
                .unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(
            rows,
            vec![
                ("ws_a".to_string(), Some(16), "none".to_string(), None),
                ("ws_a_test".to_string(), Some(16), "none".to_string(), None),
                ("ws_b".to_string(), Some(16), "none".to_string(), None),
                ("ws_old".to_string(), Some(16), "none".to_string(), None),
            ]
        );
        let default_major: Option<i64> =
            conn.query_row("SELECT default_major FROM sql_server WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(default_major, Some(16), "an existing 16 box keeps creating on 16 until the owner moves it (PRD Q8)");
        let toggle: i64 = conn
            .query_row("SELECT agents_can_upgrade_postgres FROM projects WHERE id = 'w1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(toggle, 0, "the switch starts off");
        // The records refuse shapes K2 never writes.
        assert!(conn
            .execute("UPDATE sql_databases SET source_state = 'gone' WHERE id = 'd1'", [])
            .is_err());
        assert!(conn
            .execute(
                "INSERT INTO sql_moves (id, database_id, db, from_major, to_major, state, started_at) VALUES ('m', 'd1', 'ws_a', 16, 17, 'paused', 1)",
                [],
            )
            .is_err());
        conn.execute(
            "INSERT INTO sql_moves (id, database_id, db, from_major, to_major, started_at) VALUES ('m', 'd1', 'ws_a', 16, 17, 1)",
            [],
        )
        .unwrap();
        let (method, kind, state): (String, String, String) = conn
            .query_row("SELECT method, kind, state FROM sql_moves WHERE id = 'm'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((method.as_str(), kind.as_str(), state.as_str()), ("copy", "move", "queued"));
        assert!(
            conn.execute(
                "INSERT INTO sql_clusters (major, name, port, data_dir, unit, created_at, updated_at) VALUES (17, 'main', 5432, 'd', 'u', 1, 1)",
                [],
            )
            .is_err(),
            "two clusters never share a port"
        );

        run_migrations(&conn).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0201_pg_majors'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "recorded once");
        let clusters: i64 = conn.query_row("SELECT COUNT(*) FROM sql_clusters", [], |r| r.get(0)).unwrap();
        assert_eq!(clusters, 1);
    }

    /// A box that never enabled the SQL sidecar has nothing to record.
    #[test]
    fn a_box_without_the_sql_sidecar_records_no_cluster_through_0201() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let clusters: i64 = conn.query_row("SELECT COUNT(*) FROM sql_clusters", [], |r| r.get(0)).unwrap();
        assert_eq!(clusters, 0);
        let moves: i64 = conn.query_row("SELECT COUNT(*) FROM sql_moves", [], |r| r.get(0)).unwrap();
        assert_eq!(moves, 0);

        // A sidecar row whose major was never read (enable not finished):
        // nothing to pin, the default stays NULL (17 at runtime, no cluster).
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0197_agent_app_permissions")).unwrap();
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'installing', NULL, 'localhost', 1)",
            [],
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let default_major: Option<i64> =
            conn.query_row("SELECT default_major FROM sql_server WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(default_major, None);
    }

    /// A 0.46.0-era database (last migration 0189) with project chat lines
    /// and Thread conversations upgrades through 0190: lines are numbered
    /// 1..n per group in read order, owner lines are `person`, each group's
    /// `last_msg_seq` is its newest line, and the owner starts fully read
    /// (a cursor at every head). A second run changes nothing.
    #[test]
    fn a_0189_database_upgrades_through_0190_thread_read() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0189_push_device_previews")).unwrap();
        conn.execute_batch(
            "INSERT INTO projects (id, name, path, handle) VALUES ('p1', 'alpha', '/tmp/alpha-0190', 'alpha');
             INSERT INTO project_groups (id, name, created_at, updated_at) VALUES ('g1', 'Launch', 1, 1), ('g2', 'Empty', 1, 1);
             INSERT INTO project_group_messages (id, group_id, author, body, created_at) VALUES
                ('m-b', 'g1', 'scout', 'second', 20),
                ('m-a', 'g1', 'owner', 'first', 10),
                ('m-c', 'g1', 'alice', 'same second, later row', 20);
             INSERT INTO overlay_conversations (conversation_id, project_id, last_thread_seq, last_chatter_seq)
                VALUES ('conv-1', 'p1', 7, 2);",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let seqs: Vec<(String, i64, String)> = conn
            .prepare("SELECT id, seq, author_kind FROM project_group_messages ORDER BY seq")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            seqs,
            vec![
                ("m-a".to_string(), 1, "person".to_string()),
                ("m-b".to_string(), 2, "agent".to_string()),
                ("m-c".to_string(), 3, "agent".to_string()),
            ],
            "numbered by (created_at, rowid); only `owner` is known to be a person"
        );
        let heads: Vec<(String, i64)> = conn
            .prepare("SELECT id, last_msg_seq FROM project_groups ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(heads, vec![("g1".to_string(), 3), ("g2".to_string(), 0)]);
        let cursors: Vec<(String, String, i64)> = conn
            .prepare("SELECT kind, conv_id, last_read_seq FROM read_cursors WHERE person = 'owner' ORDER BY kind, conv_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            cursors,
            vec![
                ("project".to_string(), "g1".to_string(), 3),
                ("project".to_string(), "g2".to_string(), 0),
                ("thread".to_string(), "conv-1".to_string(), 7),
            ],
            "the owner starts read at every head"
        );
        run_migrations(&conn).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0190_thread_read'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "recorded once");
    }

    /// 0.46.0: one held-request table for every kind (grace and egress), a
    /// `--cmd` service's request has no runtime App row, and the egress
    /// host list (0169) and wall knobs (0170) sit next to it.
    #[test]
    fn app_runtime_046_migrations_hold_every_request_kind_in_one_table() {
        let conn = fresh_memory();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();
        let tables = table_names(&conn);
        for t in ["app_widenings", "app_owner_token_uses", "app_egress_policy", "app_egress_hosts", "app_box_services"] {
            assert!(tables.iter().any(|n| n == t), "{t} missing: {tables:?}");
        }
        assert!(!tables.iter().any(|n| n == "app_requests"), "the grace requests folded into app_widenings");
        let ins = |id: &str, kind: &str, app: Option<&str>, status: &str| {
            conn.execute(
                "INSERT INTO app_widenings (id, kind, app_id, service_id, app_label, workspace_id, body_json, diff_json, summary, \
                 reasons_json, requested_by, requested_at, expires_at, status) \
                 VALUES (?1, ?2, ?3, 'svc-1', 'jobs', 'ws-1', '{}', '[]', 's', '[]', 'agent:ws-1', 1, 2, ?4)",
                params![id, kind, app, status],
            )
        };
        for (i, kind) in ["config", "publish_run", "app_key", "clean_mode"].iter().enumerate() {
            ins(&format!("w_{i}"), kind, None, "pending").expect("a grace kind on a --cmd service");
        }
        assert!(ins("w_x", "egress", Some("no-such-app"), "pending").is_err(), "an egress request names a real App");
        assert!(ins("w_b", "box_service", Some("no-such-app"), "pending").is_err(), "a box service request names a real App");
        assert!(ins("w_y", "bogus", None, "pending").is_err(), "unknown kind");
        assert!(ins("w_z", "config", None, "held").is_err(), "one status vocabulary: pending, not held");
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('apps')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for c in ["config_json", "io_max_json", "devices_json", "exception_json"] {
            assert!(cols.iter().any(|n| n == c), "apps.{c} missing: {cols:?}");
        }
    }

    /// 0180 (clone imports): one row per imported conversation, unique per
    /// (project, clone, source conversation); the role vocabulary is
    /// closed; rows go with their project; proposals hold a closed status.
    /// 0188 (MCS1): a linked OAuth row from before 0188 keeps its data and
    /// lands as a mail-only link with every new column NULL (unchecked, no
    /// stamped client); the CHECKs bound `oauth_client` and `account_kind`.
    #[test]
    fn mail_oauth_v2_0188_adds_columns_to_existing_rows() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0181_gardens_manage")).unwrap();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, kind, host, \
             port, username, created_at, auth_kind, provider, token_expires_at) \
             VALUES ('ext-old', 'p-old', 'old@contoso.example', 'graph', 'graph.microsoft.com', \
             443, 'old@contoso.example', 7, 'oauth', 'microsoft', 99)",
            [],
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        type Row = (String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<i64>, i64);
        let row: Row = conn
            .query_row(
                "SELECT features, granted_scopes, oauth_client, oauth_client_hash, account_tenant, \
                 account_kind, account_checked_at, token_expires_at \
                 FROM mail_external_inboxes WHERE id = 'ext-old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .unwrap();
        assert_eq!(row, ("mail".to_string(), None, None, None, None, None, None, 99));
        conn.execute(
            "UPDATE mail_external_inboxes SET oauth_client = 'byo', account_kind = 'work' \
             WHERE id = 'ext-old'",
            [],
        )
        .unwrap();
        let bad_client = conn.execute(
            "UPDATE mail_external_inboxes SET oauth_client = 'other' WHERE id = 'ext-old'",
            [],
        );
        assert!(bad_client.is_err(), "oauth_client is bounded to baked|byo");
        let bad_kind = conn.execute(
            "UPDATE mail_external_inboxes SET account_kind = 'robot' WHERE id = 'ext-old'",
            [],
        );
        assert!(bad_kind.is_err(), "account_kind is bounded");
    }

    #[test]
    fn clone_imports_0180_keys_rows_per_clone_and_conversation() {
        let conn = fresh_memory();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();
        let tables = table_names(&conn);
        for t in ["overlay_imports", "clone_proposals"] {
            assert!(tables.iter().any(|n| n == t), "{t} missing: {tables:?}");
        }
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('p-0180', 'Sales', '/t/sales', 'sales')", [])
            .unwrap();
        let ins = |id: &str, role: &str, clone: &str, src: &str| {
            conn.execute(
                "INSERT INTO overlay_imports (id, project_id, local_conversation_id, role, clone_id, source_host, \
                 source_handle, source_conversation_id) VALUES (?1, 'p-0180', 'import:x', ?2, ?3, 'a.k2.dev', 'sales', ?4)",
                params![id, role, clone, src],
            )
        };
        for (i, role) in ["canonical", "pending_canonical", "sidecar", "detached"].iter().enumerate() {
            ins(&format!("r{i}"), role, "c1", &format!("s{i}")).expect("a known role");
        }
        assert!(ins("rx", "chatter", "c1", "s9").is_err(), "unknown role refused");
        assert!(ins("ry", "canonical", "c1", "s0").is_err(), "same clone + source conversation twice");
        ins("rz", "canonical", "c2", "s0").expect("another clone of the same source conversation");
        conn.execute(
            "INSERT INTO clone_proposals (id, project_id, proposed_by, target, options_json, expires_at) \
             VALUES ('cp1', 'p-0180', 'agent:sales/1', 'here', '{}', 9)",
            [],
        )
        .expect("an open proposal");
        assert!(
            conn.execute(
                "INSERT INTO clone_proposals (id, project_id, proposed_by, target, options_json, expires_at, status) \
                 VALUES ('cp2', 'p-0180', 'agent:sales/1', 'here', '{}', 9, 'held')",
                [],
            )
            .is_err(),
            "unknown proposal status refused"
        );
        conn.execute("DELETE FROM projects WHERE id = 'p-0180'", []).unwrap();
        let left: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM overlay_imports) + (SELECT COUNT(*) FROM clone_proposals)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "imports and proposals go with their project");
    }

    /// 0183 (0.46.1 door): every 0.46.1 kind fits the rebuilt table, its
    /// indexes come back, and `apps` gains the suspend, approved-caps and
    /// quota columns.
    #[test]
    fn app_door_0183_rebuilds_widenings_with_every_kind() {
        let conn = fresh_memory();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();
        let ins = |id: &str, kind: &str| {
            conn.execute(
                "INSERT INTO app_widenings (id, kind, app_id, service_id, app_label, workspace_id, body_json, diff_json, summary, \
                 reasons_json, requested_by, requested_at, expires_at, status) \
                 VALUES (?1, ?2, NULL, 'svc-1', 'jobs', 'ws-1', '{}', '[]', 's', '[]', 'agent:ws-1', 1, 2, 'pending')",
                params![id, kind],
            )
        };
        for (i, kind) in crate::app_grace::requests::ALL_KINDS.iter().enumerate() {
            ins(&format!("w_{i}"), kind).unwrap_or_else(|e| panic!("kind {kind} refused after 0183: {e}"));
        }
        assert!(ins("w_bogus", "bogus").is_err(), "an unknown kind is still refused");
        let idx: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='app_widenings' AND name NOT LIKE 'sqlite_%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for i in ["app_widenings_ws_status", "app_widenings_app_status"] {
            assert!(idx.iter().any(|n| n == i), "index {i} missing after the rebuild: {idx:?}");
        }
        assert!(!table_names(&conn).iter().any(|n| n == "app_widenings_0183"), "the rebuild's temp name is gone");
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('apps')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for c in ["suspended_at", "suspended_by", "suspended_reason", "approved_caps_json", "quota_json"] {
            assert!(cols.iter().any(|n| n == c), "apps.{c} missing: {cols:?}");
        }
    }

    /// A 0.46.0 database with held requests keeps them through 0183.
    #[test]
    fn app_door_0183_keeps_0460_requests() {
        let conn = fresh_memory();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();
        // Back to the 0.46.0 shape, one held request, then 0183 again.
        conn.execute_batch(
            "DELETE FROM _migrations WHERE name = '0183_app_door';
             ALTER TABLE apps DROP COLUMN suspended_at; ALTER TABLE apps DROP COLUMN suspended_by;
             ALTER TABLE apps DROP COLUMN suspended_reason; ALTER TABLE apps DROP COLUMN approved_caps_json;
             ALTER TABLE apps DROP COLUMN quota_json; DROP TABLE app_widenings;",
        )
        .unwrap();
        for stmt in include_str!("../../drizzle_sql/0168_app_grace.sql").split("--> statement-breakpoint") {
            if stmt.contains("CREATE TABLE IF NOT EXISTS app_widenings") || stmt.contains("ON app_widenings") {
                conn.execute_batch(stmt).unwrap();
            }
        }
        conn.execute(
            "INSERT INTO app_widenings (id, kind, app_id, service_id, app_label, workspace_id, body_json, diff_json, summary, \
             reasons_json, requested_by, requested_at, expires_at, status) \
             VALUES ('w_old', 'egress_mode', NULL, 'svc-1', 'jobs', 'ws-1', '{\"x\":1}', '[]', 's', '[]', 'agent:ws-1', 1, 2, 'pending')",
            [],
        )
        .unwrap();
        assert!(
            conn.execute(
                "INSERT INTO app_widenings (id, kind, app_label, workspace_id, body_json, diff_json, summary, reasons_json, \
                 requested_by, requested_at, expires_at, status) VALUES ('w_new', 'deploy', 'j', 'w', '{}', '[]', 's', '[]', 'a', 1, 2, 'pending')",
                [],
            )
            .is_err(),
            "0.46.0's CHECK refuses the new kinds (why 0183 rebuilds)"
        );
        // Apps live before 0.46.1: a guarded one and a process-exception one
        // are grandfathered at their live Seed's caps; a plain process-engine
        // App (no pass) and an App with no Seed are not.
        conn.execute_batch(
            "INSERT INTO seeds (hash, seed_id, host_mode, manifest_json, created_with, report_json, signer, size_bytes, created_at, last_used_at)
               VALUES ('h1', 'jobs', 'cmd', '{\"caps\":[\"thread:read\",\"files:write\"]}', '{}', '{}', 'owner', 1, 1, 1),
                      ('h2', 'bare', 'cmd', '{}', '{}', '{}', 'owner', 1, 1, 1);
             INSERT INTO apps (app_id, service_id, owner_workspace, path, isolation, live_seed, state, created_by, created_at, updated_at) VALUES
               ('g1', 's1', 'w', 'guarded', 'container', 'h1', 'live', 'o', 1, 1),
               ('x1', 's2', 'w', 'open', 'process', 'h2', 'live', 'o', 1, 1),
               ('p1', 's3', 'w', 'guarded', 'process', 'h1', 'live', 'o', 1, 1),
               ('n1', 's4', 'w', 'guarded', 'container', NULL, 'stopped', 'o', 1, 1);",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let approved = |app: &str| -> Option<String> {
            conn.query_row("SELECT approved_caps_json FROM apps WHERE app_id = ?1", params![app], |r| r.get(0)).unwrap()
        };
        assert_eq!(approved("g1").as_deref(), Some("[\"thread:read\",\"files:write\"]"));
        assert_eq!(approved("x1").as_deref(), Some("[]"));
        assert_eq!(approved("p1"), None, "a plain process-engine App carries no pass: nothing to grandfather");
        assert_eq!(approved("n1"), None, "no live Seed: its next deploy is a first install");
        let (kind, body): (String, String) = conn
            .query_row("SELECT kind, body_json FROM app_widenings WHERE id = 'w_old'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((kind.as_str(), body.as_str()), ("egress_mode", "{\"x\":1}"));
    }

    /// The tables 0164 creates (contract-garden-data-v1 §2.1).
    const GARDEN_DATA_TABLES: &[&str] = &["zen_data_grants", "zen_widget_authors"];

    /// The tables 0234 creates (Sew chat for agents, S30 K16).
    const SEW_CHAT_TABLES: &[&str] =
        &["sew_chat_access", "sew_chat_actions", "sew_chat_outbox", "sew_chat_settings", "sew_chat_behalf", "sew_chat_audit"];

    /// 0234 on a fresh database: the tables exist; the CHECKs refuse
    /// unknown levels, modes, statuses, queue reasons and actor kinds; a
    /// live idempotency key is unique per workspace while a refused one
    /// may repeat; KM1 actions have room. The Manage Sew switch is S29's
    /// 0166 column, not 0234's.
    #[test]
    fn sew_chat_migration_creates_tables_and_checks() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let tables = table_names(&conn);
        for t in SEW_CHAT_TABLES {
            assert!(tables.iter().any(|n| n == t), "0234 table {t} missing: {tables:?}");
        }
        let sql = include_str!("../../drizzle_sql/0234_sew_chat.sql");
        assert!(!sql.contains("ALTER TABLE projects"), "the Manage Sew column is 0166's; 0234 must not add it again");
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('w-sew', 'Sew', '/t/sew', 'sewws')", []).unwrap();
        let on: i64 = conn.query_row("SELECT agents_can_manage_chat FROM projects WHERE id = 'w-sew'", [], |r| r.get(0)).unwrap();
        assert_eq!(on, 0, "Manage Sew (0166) is OFF by default");
        let access = |level: &str, approval: &str| {
            conn.execute(
                "INSERT OR REPLACE INTO sew_chat_access (project_id, space_id, space_slug, level, approval, updated_by, updated_at)
                 VALUES ('w-sew', 's1', 'hearth', ?1, ?2, 'owner', 1)",
                params![level, approval],
            )
        };
        for level in ["read", "reply", "send", "manage"] {
            access(level, "required").unwrap_or_else(|e| panic!("level {level}: {e}"));
        }
        assert!(access("post", "none").is_err(), "the stored level word is 'send'");
        assert!(access("admin", "none").is_err());
        assert!(access("send", "on").is_err(), "approval is none|required");
        let act = |id: &str, status: &str, key: &str| {
            conn.execute(
                "INSERT INTO sew_chat_actions (id, project_id, k2_session, action, addr, status, client_key, created_at, updated_at)
                 VALUES (?1, 'w-sew', 'sess', 'send', 'hearth/general', ?2, ?3, 1, 1)",
                params![id, status, key],
            )
        };
        act("a1", "refused", "k1").unwrap();
        act("a2", "refused", "k1").expect("a refused attempt may be retried under its key");
        act("a3", "posted", "k1").unwrap();
        assert!(act("a4", "queued", "k1").is_err(), "a live key is unique per workspace");
        assert!(act("a5", "exploded", "k2").is_err(), "unknown status");
        for kind in ["answer", "decline", "void", "ask"] {
            conn.execute(
                "INSERT INTO sew_chat_actions (id, project_id, k2_session, action, addr, status, client_key, created_at, updated_at)
                 VALUES (?1, 'w-sew', 's', ?2, 'x', 'refused', 'k4', 1, 1)",
                params![format!("km1-{kind}"), kind],
            )
            .unwrap_or_else(|e| panic!("KM1 action {kind} has room: {e}"));
        }
        let outbox = |id: &str, status: &str, kind: Option<&str>, reason: &str| {
            conn.execute(
                "INSERT INTO sew_chat_outbox (id, action_id, project_id, k2_session, agent_name, action, channel_id, addr,
                  client_key, body, body_sha256, body_bytes, status, decided_kind, queue_reason, created_at, expires_at)
                 VALUES (?1, 'a3', 'w-sew', 's', 'sewws', 'send', 'c1', 'hearth/general', 'k1', 'hi', 'h', 2, ?2, ?3, ?4, 1, 2)",
                params![id, status, kind, reason],
            )
        };
        for (i, st) in ["queued", "approved", "denied", "cancelled"].iter().enumerate() {
            outbox(&format!("o{i}"), st, None, "approval_required").unwrap_or_else(|e| panic!("outbox {st}: {e}"));
        }
        assert!(
            outbox("o-ob", "queued", None, "on_behalf").is_err(),
            "an on-behalf post never queues for its person"
        );
        assert!(outbox("o-x1", "expired", None, "approval_required").is_err(), "expiry is a denial, not a fifth state");
        assert!(outbox("o-x2", "approved", Some("robot"), "approval_required").is_err());
        assert!(outbox("o-x3", "queued", None, "because").is_err(), "unknown queue reason");
        let audit = |id: &str, kind: &str, outcome: &str| {
            conn.execute(
                "INSERT INTO sew_chat_audit (id, actor, actor_kind, op, outcome, created_at) VALUES (?1, 'owner', ?2, 'agents.grant', ?3, 1)",
                params![id, kind, outcome],
            )
        };
        for (i, k) in ["login", "owner_token", "agent", "system"].iter().enumerate() {
            audit(&format!("au{i}"), k, "ok").unwrap_or_else(|e| panic!("actor kind {k}: {e}"));
        }
        assert!(audit("au-x", "person", "ok").is_err(), "the owner token is never labelled a person");
        assert!(audit("au-y", "agent", "maybe").is_err());
        let behalf = |id: &str, state: &str, kind: Option<&str>, at: Option<i64>| {
            conn.execute(
                "INSERT INTO sew_chat_behalf (action_id, person, person_name, project_id, action, state, decided_kind, created_at, decided_at)
                 VALUES (?1, 'k2:owner', 'rosita', 'w-sew', 'send', ?2, ?3, 1, ?4)",
                params![id, state, kind, at],
            )
        };
        behalf("b1", "pending", None, None).unwrap();
        behalf("b2", "approved", Some("login"), Some(2)).unwrap();
        behalf("b3", "declined", Some("owner_token"), Some(2)).unwrap();
        assert!(behalf("b1", "pending", None, None).is_err(), "one review per write");
        assert!(behalf("b4", "maybe", None, None).is_err(), "unknown review state");
        assert!(behalf("b5", "approved", Some("agent"), Some(2)).is_err(), "only the person reviews: never an agent");
        assert!(behalf("b6", "approved", Some("login"), None).is_err(), "a decision has a time");
        assert!(behalf("b7", "pending", None, Some(2)).is_err(), "pending has no decision time");
    }

    /// 0164 on a fresh database: both tables exist; a delegation is a
    /// person-made workspace row; a delegate-made row names its
    /// delegation; `save:` spaces are never granted; an agent stamp names
    /// its workspace (contract-garden-data-v1 §2.1).
    #[test]
    fn garden_data_migration_creates_its_tables_and_checks() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let tables = table_names(&conn);
        for t in GARDEN_DATA_TABLES {
            assert!(tables.iter().any(|n| n == t), "0164 table {t} missing: {tables:?}");
        }
        let ins = |space: &str, kind: &str, admin: i64, via: Option<i64>, by: &str| {
            conn.execute(
                "INSERT INTO zen_data_grants (space, prefix, subject_kind, subject_id, level, admin, via_grant, granted_by, granted_at)
                 VALUES (?1, '', ?2, 'w-1', 'write', ?3, ?4, ?5, 1)",
                params![space, kind, admin, via, by],
            )
        };
        ins("data:board", "workspace", 1, None, "owner").expect("a person-made delegation");
        assert!(ins("data:other", "project", 1, None, "owner").is_err(), "a project can't be a grant admin");
        assert!(ins("data:other", "workspace", 0, None, "agent:w-2").is_err(), "an agent grant names its delegation");
        assert!(ins("save:board", "workspace", 0, None, "owner").is_err(), "save spaces are never granted");
        ins("data:other", "workspace", 0, Some(1), "agent:w-2").expect("a delegate-made grant");
        assert!(ins("data:other", "workspace", 0, None, "owner").is_err(), "one row per (space, prefix, subject)");
        let bad_author = conn.execute(
            "INSERT INTO zen_widget_authors (widget, hash, author_kind, author_project_id, source, caller_kind, signed_at)
             VALUES ('board', ?1, 'agent', NULL, 'sign', 'agent', 1)",
            params!["a".repeat(64)],
        );
        assert!(bad_author.is_err(), "an agent stamp names its workspace");
    }

    /// The tables 0163 creates (contract-sources-v1 §2).
    const SOURCES_TABLES: &[&str] = &[
        "source_rev",
        "sources",
        "source_state",
        "source_items",
        "source_points",
        "source_events",
        "source_triggers",
        "source_trigger_fires",
        "source_audit",
    ];

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    }

    fn insert_source(conn: &Connection, id: &str, name: &str, status: &str) -> rusqlite::Result<usize> {
        let removed_at: Option<i64> = (status == "removed").then_some(1_760_000_100);
        conn.execute(
            "INSERT INTO sources (id, name, label, spec_json, spec_hash, origins_json, every_secs, \
             viewers, agent_access, status, made_by, rev, created_at, updated_at, removed_at) \
             VALUES (?1, ?2, 'Label', '{}', ?3, '[\"https://example.com:443\"]', 60, \
             'member', 'values', ?4, 'owner', 1, 1760000000, 1760000000, ?5)",
            params![id, name, "a".repeat(64), status, removed_at],
        )
    }

    /// 0163 on a fresh database: every table exists, the change counter
    /// starts at 0, and the name/tombstone constraints hold.
    #[test]
    fn sources_migration_applies_on_a_fresh_db() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let tables = table_names(&conn);
        for t in SOURCES_TABLES {
            assert!(tables.iter().any(|n| n == t), "0163 table {t} missing: {tables:?}");
        }
        let rev: i64 = conn.query_row("SELECT rev FROM source_rev WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(rev, 0);

        insert_source(&conn, "11111111-1111-4111-8111-111111111111", "fleet", "active").unwrap();
        let dup = insert_source(&conn, "22222222-2222-4222-8222-222222222222", "fleet", "proposed");
        assert!(dup.is_err(), "a second live source can't take a live name");
        let bad = insert_source(&conn, "33333333-3333-4333-8333-333333333333", "Fleet_1", "active");
        assert!(bad.is_err(), "names are [a-z0-9-] only");
        // A tombstone keeps its name next to a live row of the same name.
        insert_source(&conn, "44444444-4444-4444-8444-444444444444", "fleet", "removed").unwrap();
        // removed_at must match status.
        let bad_tomb = conn.execute(
            "UPDATE sources SET status = 'removed' WHERE id = '11111111-1111-4111-8111-111111111111'",
            [],
        );
        assert!(bad_tomb.is_err(), "status removed needs removed_at");
    }

    /// 0163 on an upgraded database (last migration before it is 0162):
    /// it applies once, keeps existing rows, and a second run is a
    /// no-op.
    #[test]
    fn sources_migration_applies_on_an_upgraded_db() {
        let path = scratch_db_path();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            run_migrations(&conn).unwrap();
            // Roll the file back to a 0.45.5 shape: no 0163 tables, no row.
            for t in SOURCES_TABLES.iter().rev() {
                conn.execute_batch(&format!("DROP TABLE {t};")).unwrap();
            }
            conn.execute("DELETE FROM _migrations WHERE name = '0163_sources'", []).unwrap();
            // 0164 (Garden data) came after 0163; roll it back too.
            for t in GARDEN_DATA_TABLES {
                conn.execute_batch(&format!("DROP TABLE {t};")).unwrap();
            }
            conn.execute("DELETE FROM _migrations WHERE name = '0164_garden_data'", []).unwrap();
            // 0246 (sender envelope), 0245 (delivery outcomes) and 0244
            // (verified addresses), 0.46.6, are the newest: their records go
            // (their tables and indexes are IF NOT EXISTS; 0246's column
            // re-add is skipped as a duplicate).
            // 0301 ("Allow a virtual desktop", 0.46.12; between 0300 and
            // 0302 in the list): its record goes (its column re-add is
            // skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0301_desktop_agents'", []).unwrap();
            // 0304 (suite Apps) came before 0305: its record goes (its
            // tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0304_suite_apps'", []).unwrap();
            // 0303 (signed approvals) came before it: its record goes (its
            // tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0303_approval_requests'", []).unwrap();
            // 0305 (Home groups) is the newest: its record goes (0193's
            // tables are dropped below, so its columns are added again).
            conn.execute("DELETE FROM _migrations WHERE name = '0305_home_groups'", []).unwrap();
            // 0306 (people and channels on Home) came after it: its record
            // goes too (it rebuilds the 0193 table the step below drops).
            conn.execute("DELETE FROM _migrations WHERE name = '0306_home_chat_rows'", []).unwrap();
            // 0307 (those rows in their own table) came after it: its record
            // goes too (its table and index are IF NOT EXISTS, its move OR
            // IGNORE).
            conn.execute("DELETE FROM _migrations WHERE name = '0307_home_chat_rows_apart'", []).unwrap();
            // 0310 (delivery badges), 0311 (Postal friends) and 0319 (hiring
            // restored) are the newest: their records go (0310 rebuilds
            // msg_deliveries from its 0161 columns again; 0311's and 0319's
            // tables are IF NOT EXISTS, 0319's insert OR IGNORE).
            conn.execute("DELETE FROM _migrations WHERE name IN ('0310_msg_deliveries_badges', '0311_postal_friends', '0319_agents_hire_restore')", []).unwrap();
            // 0314 (LLM auto-rotate) came after it: its record goes too (its
            // table is IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0314_llm_auto_next'", []).unwrap();
            // 0308 (the k5 CLI's usage counters) came after it: its record
            // goes too (its table is IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0308_cli_usage_counts'", []).unwrap();
            // 0320 (the VoIP token, 0.46.17) came after it: its record goes
            // too (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0320_push_device_voip'", []).unwrap();
            // 0321 (draft kind and key, 0.46.17) came after it: its record
            // goes too (its column re-adds are skipped as duplicates and its
            // index is IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0321_mail_drafts_kind_key'", []).unwrap();
            // 0322 (ticket threads, 0.46.17) came after it: its record goes
            // too (its rebuild derives kind from the key, its column re-adds
            // are skipped as duplicates and its counters move only unmoved
            // tickets).
            conn.execute("DELETE FROM _migrations WHERE name = '0322_ticket_threads'", []).unwrap();
            // 0333 (compute userns grant, 0.46.18) came after it: its record
            // goes too (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0333_compute_userns_grant'", []).unwrap();
            // 0326 (the compat layer) came after it: its record goes too (IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0326_app_compat'", []).unwrap();
            // 0328 (App cron and restore records) came after it: its record
            // goes too (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0328_app_cron'", []).unwrap();
            // 0323 (an agent's isolation mode, 0.46.17) came after it: its
            // record goes too (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0323_agent_isolation_mode'", []).unwrap();
            // 0330 (a hire's held permission records) came after it: its
            // record goes too (its table and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0330_hire_permission_records'", []).unwrap();
            // 0332 (the hello a template hire wrote) came after it: its
            // record goes too (its table is IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0332_template_hello_records'", []).unwrap();
            // 0331 (project chat threads) came after it: its record goes
            // too (its rebuild derives kind from the key, and its column
            // re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0331_project_chat_threads'", []).unwrap();
            // 0342 (job run stop and slot) came after it: its record goes
            // too (its column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0342_job_run_stop_and_slot'", []).unwrap();
            // 0343 (wake-when heartbeats' checks) came after it: its record
            // goes too (its table and index are IF NOT EXISTS, its column
            // re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0343_heartbeat_checks'", []).unwrap();
            // 0337 (update verifications) came after it: its record goes
            // too (its table and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0337_update_verifications'", []).unwrap();
            // 0338 (the person an agent acts for) came after it: its
            // record goes too (each column re-add is skipped as a
            // duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0338_agent_principal'", []).unwrap();
            // 0345 (compute share offers) came after it: its record goes
            // too (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0345_compute_share_offers'", []).unwrap();
            // 0346 (site open grants, 0.46.20) came after it: its record goes
            // too (its table and index are IF NOT EXISTS, its column re-adds
            // are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0346_site_open_grants'", []).unwrap();
            // 0344 (phone approver keys, 0.46.20) came after it: its record
            // goes too (its tables and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0344_approver_keys'", []).unwrap();
            // 0336 (feedback replies, 0.46.20) came after it: its record goes
            // too (its tables and indexes are IF NOT EXISTS, its seed row is
            // OR IGNORE, and its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0336_product_feedback_replies'", []).unwrap();
            // 0297 and 0296 (CI monitors, job stats) came before 0299: their records go (IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name IN ('0297_ci_monitors', '0296_compute_job_stats')", []).unwrap();
            // 0295 (CI test history) came before 0297: its record goes (IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0295_ci_test_history'", []).unwrap();
            // 0302 (one agent's own view on a project, 0.46.13) is the
            // newest: its record goes (its column re-add is skipped as a
            // duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0302_project_group_member_view'", []).unwrap();
            // 0300 (CI trusted branches) came before 0302: its record goes
            // (its column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0300_ci_trusted_branches'", []).unwrap();
            // 0299 (hiring and sidecars, two switches, 0.46.12) came before
            // it: its record goes (its column re-add is skipped as a
            // duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0299_agents_hire'", []).unwrap();
            // 0294 (an App's database connections, 0.46.11) came before it:
            // its record goes (its table and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0294_app_db_connections'", []).unwrap();
            // 0293 (the Kessel seat) came before it: its record goes (its table
            // is IF NOT EXISTS; its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0293_orchestrator'", []).unwrap();
            // 0292 (drafted replies, 0.46.11) came before it: its record goes
            // (its table and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0292_mail_drafts'", []).unwrap();
            // 0290 (the setup checklist) came before it: its record goes (its
            // tables are IF NOT EXISTS and its insert OR IGNORE).
            conn.execute("DELETE FROM _migrations WHERE name = '0290_first_run'", []).unwrap();
            // 0289 (a feedback screenshot, 0.46.11) came before it: its record
            // goes (its table is IF NOT EXISTS; its column re-add is skipped
            // as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0289_product_feedback_screenshot'", []).unwrap();
            // 0288 (who linked each linked inbox, 0.46.11) came before that: its
            // record goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0288_mail_linked_by'", []).unwrap();
            // 0287 (k2 ci release, 0.46.11) came before it: its record goes
            // (its table is IF NOT EXISTS; its column re-adds are skipped as
            // duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0287_ci_release'", []).unwrap();
            // 0286 (the node key chain, 0.46.11) came before it: its record
            // goes (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0286_compute_key_chain'", []).unwrap();
            // 0285 (the Send feedback to K2 outbox, 0.46.11) came before it:
            // its record goes (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0285_product_feedback'", []).unwrap();
            // 0283 (the Org Chart, 0.46.11) came before it: its record goes
            // (its tables, indexes and triggers are IF NOT EXISTS; its
            // column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0283_org_chart'", []).unwrap();
            // 0282 (a project's default view, 0.46.11) came before it: its
            // 0280 (named Postgres clusters, 0.46.11) is the newest: its
            // record goes (its column re-adds are skipped as duplicates).
            // 0284 (the mailbox access log, 0.46.11) came before it: its
            // record goes (its table and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0284_mail_reader_audit'", []).unwrap();
            // 0280 (named Postgres clusters, 0.46.11): its record goes (its
            // column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0280_pg_named_clusters'", []).unwrap();
            // 0281 (the remote desktop tab, 0.46.11): its
            // record goes (its tables are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0281_desktop'", []).unwrap();
            // 0282 (a project's default view, 0.46.11) is the newest: its
            // record goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0282_project_group_default_view'", []).unwrap();
            // 0279 (mail notices, 0.46.11) is the newest: its record goes
            // (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0279_mail_watch'", []).unwrap();
            // 0278 (Reminders, 0.46.11) came before it: its record goes (its
            // column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0278_heartbeat_reminders'", []).unwrap();
            // 0277 (a main chat's pre-allocated id, 0.46.11) came before it:
            // its record goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0277_workspace_sessions_unstarted_id'", []).unwrap();
            // 0276 (GPU jobs, 0.46.11) came before it: its record goes (its
            // column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0276_compute_gpu_grant'", []).unwrap();
            // 0275 (the seat's lane template, 0.46.10) came before it: its
            // record goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0275_compute_seat_lane'", []).unwrap();
            // 0274 (node rosters, 0.46.10) came before it: its record goes
            // (its tables and indexes are IF NOT EXISTS; its column re-adds
            // are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0274_compute_node_roster'", []).unwrap();
            // 0273 (k2 ci, 0.46.10) came before it: its record goes (its
            // tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0273_ci'", []).unwrap();
            // 0272 (compute git access, 0.46.9) came before it: its record
            // goes (its tables and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0272_compute_git_access'", []).unwrap();
            // 0271 (compute package requests, 0.46.9) came before it: its
            // record goes (its table and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0271_compute_pkg_requests'", []).unwrap();
            // 0270 (k2-node rollouts, 0.46.9) came before it: its record goes
            // (its tables and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0270_compute_node_rollouts'", []).unwrap();
            // 0269 (App client logs, 0.46.9) came before it: its record goes
            // (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0269_app_client_logs'", []).unwrap();
            // 0268 (Sew ship kind box-backup, 0.46.9) came before it: its
            // record goes (a re-run copies sew_server into a fresh table again).
            conn.execute("DELETE FROM _migrations WHERE name = '0268_sew_ship_box_backup'", []).unwrap();
            // 0267 (the delivery journal, 0.46.9) came before it: its record
            // goes (its table and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0267_delivery_journal'", []).unwrap();
            // 0264 (person pictures, 0.46.8) came before it: its record goes
            // (its table is IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0264_person_pictures'", []).unwrap();
            // 0263 (the chat refresh switch, 0.46.8) came before it: its record
            // goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0263_chat_refresh_switch'", []).unwrap();
            // 0262 (forward volume, 0.46.8) came before it: its record goes
            // (its column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0262_mail_forward_volume'", []).unwrap();
            // 0261 (mail outbound Reply-To, 0.46.8) came before it: its record
            // goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0261_mail_outbound_reply_to'", []).unwrap();
            // 0260 (forward destinations, 0.46.8) came before it: its record
            // goes (its indexes are IF NOT EXISTS; its column re-adds are
            // skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0260_mail_forward_destinations'", []).unwrap();
            // 0259 (custom domains Path B, 0.46.8) came before it: its record
            // goes (its column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0259_custom_domain_relay'", []).unwrap();
            // 0258 (project chat client keys, 0.46.8) came before it: its
            // record goes (its table and index are IF NOT EXISTS; its
            // column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0258_client_msg_ids'", []).unwrap();
            // 0257 (stash sync, 0.46.7) came before it: its record goes (its
            // tables and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0257_stash_sync'", []).unwrap();
            // 0256 (mail forwards, 0.46.7) came before it: its record goes
            // (its tables are IF NOT EXISTS; its column re-add is skipped
            // as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0256_mail_forwards'", []).unwrap();
            // 0255 (an App's update feed, 0.46.7) came before it: its record
            // goes (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0255_app_updates'", []).unwrap();
            // 0254 (publish --dev, 0.46.7) came before it: its record goes
            // (its column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0254_publish_dev_process'", []).unwrap();
            // 0253 (publish visibility, 0.46.7) came before it: its record
            // goes (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0253_site_visibility'", []).unwrap();
            // 0252 (push-e2e-v2, 0.46.7) is newer still: its record goes
            // (re-adding its two columns is skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0252_push_e2e_v2'", []).unwrap();
            // 0251 (worktree sidecars, 0.46.7) came before it: its record
            // goes (its column re-adds are skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0251_sidecar_worktrees'", []).unwrap();
            // 0250 (the Mobile tab switch, 0.46.7) came before it: its record
            // goes (its column re-add is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0250_workspace_mobile_tab'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0248_email_notify_queue'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0247_email_agent_notices'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0246_email_sender_envelope'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0245_email_notify_outcomes'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0244_email_verified_addresses'", []).unwrap();
            // 0242 (App custom domains, 0.46.6) came before it: its record
            // goes (its columns stay; re-adding is skipped as duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0242_app_custom_domains'", []).unwrap();
            // 0241 and 0240 (compute job tiers v2, 0.46.6) came before it:
            // their records go (their columns stay; re-adding is skipped as
            // a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0241_compute_submitter_cap'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0240_compute_queue_of'", []).unwrap();
            // 0234 (Sew chat, 0.46.6) came before it: its record goes (its
            // tables are IF NOT EXISTS, so the re-run is a no-op).
            conn.execute("DELETE FROM _migrations WHERE name = '0234_sew_chat'", []).unwrap();
            // 0232 (ticket attachments, 0.46.6) came before it: its record
            // goes (its column stays; re-adding is skipped as a duplicate).
            conn.execute("DELETE FROM _migrations WHERE name = '0232_ticket_attachments'", []).unwrap();
            // 0233 (the sim switch, 0.46.6) came before it: its record goes
            // (its column re-add is skipped as a duplicate; its tables and
            // indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0233_sim_switch'", []).unwrap();
            // 0231 (the widget version carry, 0.46.5) came before it: its
            // record goes (its tables and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0231_zen_version_carry'", []).unwrap();
            // 0230 (compute job tiers, 0.46.5) came before it: its record goes
            // (its columns and indexes stay; re-adding is skipped as
            // duplicates).
            conn.execute("DELETE FROM _migrations WHERE name = '0230_compute_job_tiers'", []).unwrap();
            // 0227 (Email Notifications, 0.46.5) came before it: its record
            // goes (its tables and indexes are IF NOT EXISTS and its
            // settings insert OR IGNORE).
            conn.execute("DELETE FROM _migrations WHERE name = '0227_email_notifications'", []).unwrap();
            // 0226 (App handover, 0.46.5) came before it: its record goes
            // (its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0226_app_handovers'", []).unwrap();
            // 0225 (the App users switch, 0.46.4) came before it: its column
            // and record go.
            conn.execute_batch("ALTER TABLE projects DROP COLUMN agents_can_manage_app_users;").unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0225_app_users_switch'", []).unwrap();
            // 0222 (live dual-runs, 0.46.4) came before it: its record goes
            // (its table and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0222_pg_dual_runs'", []).unwrap();
            // 0223 (folder-trust decisions, 0.46.4) came before it: its record
            // goes (its table is IF NOT EXISTS and its insert OR IGNORE).
            conn.execute("DELETE FROM _migrations WHERE name = '0223_folder_trust'", []).unwrap();
            // 0217 (box usage trends, 0.46.4) came before it: its record goes
            // (its table and index are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0217_app_resource_samples'", []).unwrap();
            // 0221 (App re-host, 0.46.4) came before it: its record goes (its
            // columns go with `apps` and `deployments`, dropped below and
            // made again by 0165, so it re-adds them).
            conn.execute("DELETE FROM _migrations WHERE name = '0221_app_rehost'", []).unwrap();
            // 0220 (`k2 job`) came before it: its record goes (its tables
            // and index are all IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0220_jobs'", []).unwrap();
            // 0219 (Garden access) came before it: its record goes (its
            // tables and indexes are all IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0219_garden_access'", []).unwrap();
            // 0218 (permission cards, 0.46.3) came before it: its record
            // goes (its projects column stays and re-adding it is skipped as
            // a duplicate column; its tables and indexes are IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0218_permission_cards'", []).unwrap();
            // 0216 (a shared node's server list, 0.46.3) came before it: its
            // table goes. 0215 and 0214 (node-queued jobs, the share mirror)
            // came before it: their records go (their columns stay;
            // re-adding them is skipped as duplicate columns).
            conn.execute_batch("DROP TABLE compute_node_servers;").unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0216_compute_node_servers'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0215_compute_jobs_node_queue'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0214_compute_node_share'", []).unwrap();
            // 0213 (person wallets, 0.46.3) came before them: its record goes
            // (its tables and indexes are all IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0213_person_wallets'", []).unwrap();
            // 0211 (push device keys, 0.46.3) came before it: its record goes
            // (its table is IF NOT EXISTS; re-adding the override column is
            // skipped as a duplicate column).
            conn.execute("DELETE FROM _migrations WHERE name = '0211_push_device_keys'", []).unwrap();
            // 0201 (Postgres majors, 0.46.3) came before them: its record goes
            // (its tables are IF NOT EXISTS, its columns are skipped as
            // duplicates, its backfills are idempotent).
            conn.execute("DELETE FROM _migrations WHERE name = '0201_pg_majors'", []).unwrap();
            // 0197 (agent App permissions, 0.46.3) came before them: its
            // record goes (its projects columns stay and re-adding them is
            // skipped as duplicate columns; its review table is IF NOT
            // EXISTS and its inserts/updates are idempotent).
            conn.execute("DELETE FROM _migrations WHERE name = '0197_agent_app_permissions'", []).unwrap();
            // 0195 (push device session, 0.46.3) came before it: its record
            // goes (its column and index stay; re-adding the column is
            // skipped as a duplicate column, the index is IF NOT EXISTS).
            conn.execute("DELETE FROM _migrations WHERE name = '0195_push_device_session'", []).unwrap();
            // 0194 (compute manage, 0.46.1) came before it: its record goes
            // (its projects column stays; re-adding it is skipped as a
            // duplicate column).
            conn.execute("DELETE FROM _migrations WHERE name = '0194_compute_manage'", []).unwrap();
            // 0193 (Homes sync) came before it; its tables go next.
            conn.execute_batch("DROP TABLE homes_items; DROP TABLE homes_people; DROP TABLE homes_devices;")
                .unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0193_homes_sync'", []).unwrap();
            // 0190 (thread read), 0189 (push previews) and 0188 (OAuth v2 for
            // linked inboxes) came before it: forget them (their tables and
            // columns stay; re-running 0190 is idempotent, re-adding the
            // columns is skipped as duplicate columns).
            conn.execute("DELETE FROM _migrations WHERE name = '0190_thread_read'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0188_mail_oauth_v2'", []).unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0189_push_device_previews'", []).unwrap();
            // 0181 (Gardens manage) came before it; roll it back next. Its
            // projects column stays (re-adding it is skipped as a duplicate
            // column), its sources column went with the table.
            conn.execute_batch("DROP TABLE zen_proposals;").unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0181_gardens_manage'", []).unwrap();
            // 0180 (clone imports) came before it; its tables go next.
            conn.execute_batch("DROP TABLE clone_proposals; DROP TABLE overlay_imports;").unwrap();
            conn.execute("DELETE FROM _migrations WHERE name = '0180_clone_imports'", []).unwrap();
            // The 0.46.0 App runtime migrations came after 0164; roll them
            // back too, newest first: 0170's columns go with `apps`, and
            // 0169's and 0168's tables go before the `apps` they point at.
            conn.execute_batch(
                "DROP TABLE app_box_services; DROP TABLE app_egress_hosts; DROP TABLE app_egress_policy;
                 DROP TABLE app_widenings; DROP TABLE app_owner_token_uses; DROP INDEX idx_api_keys_app;
                 ALTER TABLE api_keys DROP COLUMN app_service_id; ALTER TABLE api_keys DROP COLUMN app_key;
                 ALTER TABLE projects DROP COLUMN agents_can_publish_open_apps;",
            )
            .unwrap();
            for t in ["deploy_audit", "deployments", "apps", "seeds"] {
                conn.execute_batch(&format!("DROP TABLE {t};")).unwrap();
            }
            // 0315 (Claude sign-in warnings, 0.46.15) is the newest: its
            // column and table go first.
            conn.execute_batch("ALTER TABLE llm_accounts DROP COLUMN sign_in_ends_at; DROP TABLE llm_sign_in_warnings;").unwrap();
            // 0179 (Design mode switch) came after them all; its column goes first.
            conn.execute_batch("ALTER TABLE projects DROP COLUMN design_mode_enabled;").unwrap();
            // 0178 (review notes) came after them all; its table goes first.
            conn.execute_batch("DROP TABLE git_review_notes;").unwrap();
            // 0166 (Sew server + the Manage Sew switch) came after 0165.
            conn.execute_batch("DROP TABLE sew_server; ALTER TABLE projects DROP COLUMN agents_can_manage_chat;")
                .unwrap();
            // 0177 (publish probe grace) came after them: its two columns.
            conn.execute_batch(
                "ALTER TABLE published_services DROP COLUMN probe_timeout_ms;
                 ALTER TABLE published_services DROP COLUMN hostname_pending;",
            )
            .unwrap();
            for m in [
                "0165_app_runtime_core",
                "0166_sew_server",
                "0168_app_grace",
                "0169_app_egress",
                "0170_app_walls_lite",
                "0171_app_box_services",
                "0177_published_services_probe_timeout",
                "0178_git_review_notes",
                "0179_workspace_design_mode",
                "0183_app_door",
                // 0.46.15: compute_jobs indexes and compute job env (IF NOT
                // EXISTS: they run again as no-ops).
                "0312_compute_jobs_state_index",
                "0313_compute_job_env",
                // 0.46.15: Claude sign-in warnings (dropped above).
                "0315_llm_sign_in_warnings",
                // 0.46.17: calendar S1 (IF NOT EXISTS: runs again as a no-op).
                "0316_calendar_link_s1",
                "0318_permission_request_approvers",
                // Card tiers (IF NOT EXISTS, and the column re-add is
                // skipped as a duplicate: runs again as a no-op).
                "0339_card_tiers",
                // The email approval card (IF NOT EXISTS: a no-op again).
                "0347_mail_send_cards",
                // The K5 Admin Agent switches (IF NOT EXISTS: a no-op again).
                "0341_admin_agents",
                // Folder-trust decision parts (the column re-add is
                // skipped as a duplicate: a no-op again).
                "0354_folder_trust_parts",
                // The msg log columns (each re-add is skipped as a
                // duplicate column, the index is IF NOT EXISTS).
                "0355_msg_delivery_log",
                // Projects added to Home (IF NOT EXISTS: a no-op again).
                "0349_homes_project_items",
                // The guided tours' progress (IF NOT EXISTS: a no-op again).
                "0350_first_run_tour",
                // 0.47.1 compute join links: two tables and three indexes,
                // all IF NOT EXISTS, so 0353 runs again as a no-op on top of
                // its own tables (nothing to drop first).
                "0353_compute_join_links",
                // 0.47.2: second-step factors (IF NOT EXISTS: a no-op again).
                "0351_auth_factors",
                // The Sessions in the Thread switch (the column re-add is
                // skipped as a duplicate: a no-op again).
                "0356_workspace_sessions_in_thread",
                // The message hold's switch (the same).
                "0357_workspace_hold_messages",
            ] {
                conn.execute("DELETE FROM _migrations WHERE name = ?1", params![m]).unwrap();
            }
            let last: String = conn
                .query_row("SELECT name FROM _migrations ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
                .unwrap();
            // The migration just before 0163 (0162, the per-agent projects
            // switch); the file now looks like it did before 0163 landed.
            assert_eq!(last, "0162_agents_manage_projects", "the file looks like pre-0163");
            conn.execute(
                "INSERT INTO projects (id, name, path, handle) VALUES ('w-0163', 'Ops', '/t/ops', 'ops')",
                [],
            )
            .unwrap();
        }
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations(&conn).unwrap();
        let tables = table_names(&conn);
        for t in SOURCES_TABLES {
            assert!(tables.iter().any(|n| n == t), "0163 table {t} missing after upgrade: {tables:?}");
        }
        let applied: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0163_sources'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(applied, 1);
        let kept: String = conn
            .query_row("SELECT handle FROM projects WHERE id = 'w-0163'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, "ops", "existing rows survive the upgrade");
        insert_source(&conn, "55555555-5555-4555-8555-555555555555", "deploys", "proposed").unwrap();
        // A second run changes nothing.
        run_migrations(&conn).unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM sources", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let rev_rows: i64 = conn.query_row("SELECT COUNT(*) FROM source_rev", [], |r| r.get(0)).unwrap();
        assert_eq!(rev_rows, 1);
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// 0159: deleting a workspace moves its handle and aliases into
    /// retired_workspace_handles in the same statement; re-inserting the
    /// SAME id gives them back as aliases.
    #[test]
    fn handle_tombstone_triggers_retire_on_delete_and_restore_same_id() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES ('w1', 'Sales', '/t/sales', 'sales')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_handle_aliases (project_id, alias) VALUES ('w1', 'old-sales')",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM projects WHERE id = 'w1'", []).unwrap();
        let rows: Vec<(String, String, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT handle, former_workspace_id, reason FROM retired_workspace_handles \
                     ORDER BY handle",
                )
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(
            rows,
            vec![
                ("old-sales".to_string(), "w1".to_string(), "rename".to_string()),
                ("sales".to_string(), "w1".to_string(), "delete".to_string()),
            ]
        );
        let aliases: i64 = conn
            .query_row("SELECT COUNT(*) FROM project_handle_aliases WHERE project_id = 'w1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(aliases, 0, "aliases moved, not left behind");

        // Same id back (delete + re-insert of one workspace): names return.
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES ('w1', 'Sales', '/t/sales', 'sales')",
            [],
        )
        .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM retired_workspace_handles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "the same workspace id owns its names again");
        let back: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT alias FROM project_handle_aliases WHERE project_id = 'w1'")
                .unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(back, vec!["old-sales".to_string()], "live handle is not doubled as an alias");
    }

    /// 0135 (Thread survives a tab rename, TR22): applied, right after
    /// 0134, and its tables exist. Re-running the SQL is a no-op (TR7).
    #[test]
    fn session_handle_aliases_migration_applies_in_order() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let ids: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id, name FROM _migrations \
                     WHERE name IN ('0134_llm_accounts', '0135_session_handle_aliases') \
                     ORDER BY id",
                )
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(ids.len(), 2, "both migrations applied: {ids:?}");
        assert_eq!(ids[0].1, "0134_llm_accounts");
        assert_eq!(ids[1].1, "0135_session_handle_aliases");
        assert!(ids[0].0 < ids[1].0, "0135 applies after 0134: {ids:?}");
        for table in [
            "workspace_session_handle_aliases",
            "workspace_session_unclaimed_names",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {table} missing");
        }
        conn.execute_batch(include_str!(
            "../../drizzle_sql/0135_session_handle_aliases.sql"
        ))
        .expect("0135 re-apply must be a no-op");
    }

    /// 0136 (hosted-mail backup B1): the two mail_server columns and the
    /// inventory table exist, start empty, and a re-run is a no-op.
    #[test]
    fn hostmail_backup_migration_adds_config_state_and_inventory() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO mail_server (id, status, pinned_version, updated_at) \
             VALUES (1, 'running', '0.16.20', 1)",
            [],
        )
        .unwrap();
        let (cfg, state): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT backup_config_json, backup_state_json FROM mail_server WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((cfg, state), (None, None), "NULL = unconfigured / never observed");
        conn.execute(
            "INSERT INTO mail_backup_inventory (rel_path, bytes, mtime) VALUES ('data/000001.sst', 10, 5)",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO mail_backup_inventory (rel_path, bytes, mtime) VALUES ('data/000001.sst', 11, 6)",
            [],
        );
        assert!(dup.is_err(), "rel_path is the primary key");
        run_single_migration(
            &conn,
            "0136_hostmail_backup_rerun",
            include_str!("../../drizzle_sql/0136_hostmail_backup.sql"),
        )
        .unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM mail_backup_inventory", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "re-running 0136 keeps the inventory");
    }

    /// 0139 (hosted-mail field fixes): the three mail_server columns
    /// exist, start NULL, and a re-run skips each duplicate column
    /// without skipping the others or touching the values.
    #[test]
    fn mail_server_field_fixes_migration_adds_ip_cache_and_outbound_markers() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO mail_server (id, status, pinned_version, updated_at) \
             VALUES (1, 'running', '0.16.20', 1)",
            [],
        )
        .unwrap();
        let (ip, at, outbound): (Option<String>, Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT public_ipv4, public_ipv4_at, outbound_json FROM mail_server WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((ip, at, outbound), (None, None, None), "NULL = never read / nothing changed");
        conn.execute(
            "UPDATE mail_server SET public_ipv4 = '203.0.113.7', public_ipv4_at = 5, \
             outbound_json = '{}' WHERE id = 1",
            [],
        )
        .unwrap();
        run_single_migration(
            &conn,
            "0139_mail_server_field_fixes_rerun",
            include_str!("../../drizzle_sql/0139_mail_server_field_fixes.sql"),
        )
        .unwrap();
        let (ip, at): (String, i64) = conn
            .query_row(
                "SELECT public_ipv4, public_ipv4_at FROM mail_server WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((ip.as_str(), at), ("203.0.113.7", 5), "re-running 0139 keeps the values");
    }

    /// 0299 (0.46.12): hiring and sidecars become two switches. On
    /// a database from before 0299, a workspace whose old "hire and manage
    /// agents" switch is on has both on after the upgrade; one with it off
    /// has both off. A workspace made after the upgrade starts with both off.
    #[test]
    fn agents_hire_migration_maps_the_old_switch_on_to_both_on() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0294_app_db_connections")).unwrap();
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('projects')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert!(!cols.iter().any(|c| c == "agents_can_hire_agents"), "before 0299 there is no hire column: {cols:?}");
        for (id, old) in [("p-0299-on", 1i64), ("p-0299-off", 0i64)] {
            conn.execute(
                "INSERT INTO projects (id, name, path, agents_can_manage_agents) VALUES (?1, ?1, ?2, ?3)",
                params![id, format!("/tmp/{id}"), old],
            )
            .unwrap();
        }
        run_migrations(&conn).unwrap();
        let both = |id: &str| -> (i64, i64) {
            conn.query_row(
                "SELECT agents_can_manage_agents, agents_can_hire_agents FROM projects WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(both("p-0299-on"), (1, 1), "on before the split: sidecars and hiring both on");
        assert_eq!(both("p-0299-off"), (0, 0), "off before the split: both off");
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('p-0299-new', 'new', '/tmp/p-0299-new')", []).unwrap();
        assert_eq!(both("p-0299-new"), (0, 0), "a new workspace starts with both off");
    }

    /// 0302 (0.46.13): a project member gets its own `default_view`. On a
    /// database from before 0302 the column is absent; after the upgrade an
    /// existing member keeps its row and reads NULL (it follows the
    /// project's view), and a new member starts on NULL too.
    #[test]
    fn member_view_migration_adds_a_null_view_to_existing_members() {
        let conn = fresh_memory();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        run_migrations_through(&conn, Some("0299_agents_hire")).unwrap();
        let cols = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT name FROM pragma_table_info('project_group_members')")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<std::result::Result<_, _>>()
                .unwrap()
        };
        assert!(!cols(&conn).iter().any(|c| c == "default_view"), "before 0302 there is no member view");
        conn.execute(
            "INSERT INTO project_groups (id, name, created_at, updated_at) VALUES ('g-0302', 'g-0302', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_group_members (group_id, workspace_id, created_at) VALUES ('g-0302', 'w-old', 5)",
            [],
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        assert!(cols(&conn).iter().any(|c| c == "default_view"), "0302 adds the member view");
        let view = |ws: &str| -> (Option<String>, i64) {
            conn.query_row(
                "SELECT default_view, created_at FROM project_group_members WHERE group_id = 'g-0302' AND workspace_id = ?1",
                params![ws],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(view("w-old"), (None, 5), "an existing member keeps its row and follows the project");
        conn.execute(
            "INSERT INTO project_group_members (group_id, workspace_id, created_at) VALUES ('g-0302', 'w-new', 6)",
            [],
        )
        .unwrap();
        assert_eq!(view("w-new"), (None, 6), "a new member starts following the project");
    }

    /// 0132 (k2 sidecar v1): the switch backfills ON only for
    /// manager / coordinator / pod workspaces (NT11); `off` and `custom`
    /// stay off. Re-running the migration over an existing column is a
    /// no-op ALTER (duplicate column) plus the same backfill.
    #[test]
    fn sidecar_cli_migration_backfills_manage_switch_for_manager_modes_only() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        for (id, mode) in [
            ("p-0132-mgr", "manager"),
            ("p-0132-coord", "coordinator"),
            ("p-0132-pod", "pod"),
            ("p-0132-off", "off"),
            ("p-0132-custom", "custom"),
        ] {
            conn.execute(
                "INSERT INTO projects (id, name, path, agent_mode) VALUES (?1, ?1, ?2, ?3)",
                params![id, format!("/tmp/{id}"), mode],
            )
            .unwrap();
        }
        conn.execute("DELETE FROM _migrations WHERE name = '0132_sidecar_cli'", [])
            .unwrap();
        run_migrations(&conn).unwrap();
        let on = |id: &str| -> i64 {
            conn.query_row(
                "SELECT agents_can_manage_agents FROM projects WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(on("p-0132-mgr"), 1);
        assert_eq!(on("p-0132-coord"), 1);
        assert_eq!(on("p-0132-pod"), 1);
        assert_eq!(on("p-0132-off"), 0, "the k2 workspace case (SC37): off stays off");
        assert_eq!(on("p-0132-custom"), 0);
    }

    #[test]
    fn feedback_canonical_kind_repair_flips_poison_sandbox_stamp() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();

        let project_a = "proj-a-0107";
        let project_b = "proj-b-0107";
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, 'A', '/tmp/a-0107'), (?2, 'B', '/tmp/b-0107')",
            params![project_a, project_b],
        )
        .unwrap();
        let canonical_id = "conv-canonical-0107";
        conn.execute(
            "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) \
             VALUES ('ws-a', ?1, ?2, 'claude', 'user', 'sleeping', unixepoch())",
            params![project_a, canonical_id],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO feedback (id, project_id, session_id, session_kind, agent_name, kind, title, priority, status, created_at, updated_at) \
             VALUES ('fb-poison', ?1, ?2, 'sandbox', 'scout', 'question', 't', 3, 'waiting', 0, 0)",
            params![project_a, canonical_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feedback (id, project_id, session_id, session_kind, agent_name, kind, title, priority, status, created_at, updated_at) \
             VALUES ('fb-other-project', ?1, ?2, 'sandbox', 'scout', 'question', 't', 3, 'waiting', 0, 0)",
            params![project_b, canonical_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO feedback (id, project_id, session_id, session_kind, agent_name, kind, title, priority, status, created_at, updated_at) \
             VALUES ('fb-true-sandbox', ?1, 'sess-random-sandbox', 'sandbox', 'scout', 'question', 't', 3, 'waiting', 0, 0)",
            params![project_a],
        )
        .unwrap();

        conn.execute_batch(include_str!(
            "../../drizzle_sql/0107_feedback_canonical_kind_repair.sql"
        ))
        .unwrap();

        let poison: String = conn
            .query_row(
                "SELECT session_kind FROM feedback WHERE id = 'fb-poison'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(poison, "canonical", "poison sandbox+canonical-id must flip");

        let other: String = conn
            .query_row(
                "SELECT session_kind FROM feedback WHERE id = 'fb-other-project'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            other, "sandbox",
            "same session_id on a different project_id must not flip"
        );

        let true_sandbox: String = conn
            .query_row(
                "SELECT session_kind FROM feedback WHERE id = 'fb-true-sandbox'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(true_sandbox, "sandbox", "random sandbox UUID must stay sandbox");

        conn.execute_batch(include_str!(
            "../../drizzle_sql/0107_feedback_canonical_kind_repair.sql"
        ))
        .unwrap();
        let poison2: String = conn
            .query_row(
                "SELECT session_kind FROM feedback WHERE id = 'fb-poison'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(poison2, "canonical");
    }

    #[test]
    fn seed_agent_presets_creates_expected_entries() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_presets WHERE is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 14, "expected 14 built-in presets");
        let cmd: String = conn
            .query_row(
                "SELECT command FROM agent_presets WHERE label = 'Codex' AND is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cmd, "codex --yolo");
    }

    /// Launch-bar order of the built-ins, by label.
    fn built_in_labels_in_order(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT label FROM agent_presets WHERE is_built_in = 1 ORDER BY sort_order, label")
            .unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
    }

    fn antigravity_rows(conn: &Connection) -> Vec<(String, String, i64, i64, i64)> {
        let mut stmt = conn
            .prepare(
                "SELECT id, command, enabled, sort_order, is_built_in FROM agent_presets \
                 WHERE lower(label) = 'antigravity' OR command LIKE 'agy%' ORDER BY is_built_in DESC",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    /// A new install: Antigravity launches `agy` in its never-ask mode,
    /// right after Gemini, and the Gemini preset is still there unchanged.
    #[test]
    fn new_install_gets_antigravity_after_gemini() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();
        assert_eq!(
            antigravity_rows(&conn),
            vec![(ANTIGRAVITY_PRESET_ID.to_string(), "agy --dangerously-skip-permissions".to_string(), 1, 4, 1)]
        );
        let labels = built_in_labels_in_order(&conn);
        assert_eq!(
            labels,
            [
                "Claude", "Codex", "Grok", "Gemini", "Antigravity", "Cursor Agent", "Pi", "Hermes",
                "OpenCode", "Goose", "Aider", "Ollama", "Copilot", "Interpreter",
            ]
        );
        let gemini: String = conn
            .query_row("SELECT command FROM agent_presets WHERE label = 'Gemini' AND is_built_in = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(gemini, "gemini --yolo", "Gemini stays for API-key users");
        // Every sort_order is distinct: no ties in the launch bar.
        let ties: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM (SELECT sort_order FROM agent_presets GROUP BY sort_order HAVING COUNT(*) > 1)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ties, 0);
    }

    /// An install from before 0.46.17 that the person rearranged and edited:
    /// Antigravity lands right after Gemini, the person's order is kept,
    /// and none of their presets' labels, commands or switches change.
    #[test]
    fn existing_install_gets_antigravity_without_clobbering_edits() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        // The 0.46.16 seed, then the person's own changes.
        let old: &[(&str, &str, &str, i64)] = &[
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456001", "Claude", "claude --dangerously-skip-permissions", 0),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456002", "Codex", "codex --yolo", 1),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456014", "Grok", "grok --always-approve", 2),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456003", "Gemini", "gemini --model gemini-2.5-pro", 3),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456006", "Cursor Agent", "cursor-agent", 4),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456012", "Pi", "pi", 5),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456013", "Hermes", "hermes", 6),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456007", "OpenCode", "opencode", 7),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456011", "Goose", "goose", 8),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456005", "Aider", "aider", 9),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456009", "Ollama", "ollama run llama3.2", 10),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456004", "Copilot", "copilot --allow-all", 11),
            ("b0a1c2d3-e4f5-6789-abcd-ef0123456010", "Interpreter", "interpreter", 12),
        ];
        for (id, label, command, order) in old {
            conn.execute(
                "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
                 VALUES (?1, ?2, ?3, '', 1, ?4, 1)",
                params![id, label, command, order],
            )
            .unwrap();
        }
        // Cursor Agent switched off; a preset of the person's own, last.
        conn.execute("UPDATE agent_presets SET enabled = 0 WHERE label = 'Cursor Agent'", []).unwrap();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES ('mine-1', 'My Wrapper', 'my-wrapper --fast', '', 1, 13, 0)",
            [],
        )
        .unwrap();
        let snapshot = |conn: &Connection| -> Vec<(String, String, String, i64)> {
            let mut stmt = conn
                .prepare(
                    "SELECT id, label, command, enabled FROM agent_presets \
                     WHERE label != 'Antigravity' ORDER BY id",
                )
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        let before = snapshot(&conn);

        seed_agent_presets(&conn).unwrap();

        assert_eq!(snapshot(&conn), before, "labels, commands and switches untouched");
        let rows = antigravity_rows(&conn);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].1, "agy --dangerously-skip-permissions");
        assert_eq!(rows[0].3, 4, "right after Gemini (3)");
        let mut stmt = conn
            .prepare("SELECT label FROM agent_presets ORDER BY sort_order")
            .unwrap();
        let order: Vec<String> =
            stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(
            order,
            [
                "Claude", "Codex", "Grok", "Gemini", "Antigravity", "Cursor Agent", "Pi", "Hermes",
                "OpenCode", "Goose", "Aider", "Ollama", "Copilot", "Interpreter", "My Wrapper",
            ],
            "everything from Gemini's next slot moves down one; the person's order is kept"
        );
        let ties: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM (SELECT sort_order FROM agent_presets GROUP BY sort_order HAVING COUNT(*) > 1)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ties, 0, "no ties after the move");
        let (danger, readiness): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT danger_flags, readiness FROM agent_presets WHERE id = ?1",
                params![ANTIGRAVITY_PRESET_ID],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(danger.as_deref(), Some(r#"["--dangerously-skip-permissions"]"#));
        assert_eq!(readiness.as_deref(), Some("settle:7000"));

        // Later boots: no second row, and a person's move or edit stays.
        conn.execute(
            "UPDATE agent_presets SET sort_order = 99, command = 'agy --model x', enabled = 0 WHERE id = ?1",
            params![ANTIGRAVITY_PRESET_ID],
        )
        .unwrap();
        seed_agent_presets(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();
        assert_eq!(
            antigravity_rows(&conn),
            vec![(ANTIGRAVITY_PRESET_ID.to_string(), "agy --model x".to_string(), 0, 99, 1)]
        );
    }

    /// A person who already added agy themselves keeps theirs as the one.
    #[test]
    fn a_persons_own_agy_preset_is_not_doubled() {
        for (label, command) in [("Antigravity", "agy"), ("Google agent", "agy --model x"), ("antigravity", "my-agy-wrapper")] {
            let conn = fresh_memory();
            run_migrations(&conn).unwrap();
            conn.execute(
                "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
                 VALUES ('mine-agy', ?1, ?2, '', 1, 20, 0)",
                params![label, command],
            )
            .unwrap();
            seed_agent_presets(&conn).unwrap();
            assert_eq!(
                antigravity_rows(&conn).iter().filter(|r| r.4 == 1).count(),
                0,
                "{label}/{command}: no built-in Antigravity beside the person's own"
            );
            let theirs: (String, String) = conn
                .query_row("SELECT label, command FROM agent_presets WHERE id = 'mine-agy'", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap();
            assert_eq!(theirs, (label.to_string(), command.to_string()));
        }
        // Another program whose name only starts with `agy` is not agy.
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES ('mine-x', 'Other', 'agyx --fast', '', 1, 20, 0)",
            [],
        )
        .unwrap();
        seed_agent_presets(&conn).unwrap();
        assert_eq!(antigravity_rows(&conn).iter().filter(|r| r.4 == 1).count(), 1);
    }

    /// Restore built-ins brings Antigravity back with its metadata.
    #[test]
    fn reset_built_ins_restores_antigravity() {
        let _scoped = scoped_for_test();
        let presets = crate::db_ops::presets_reset_built_ins().expect("reset");
        let agy = presets.iter().find(|p| p.label == ANTIGRAVITY_PRESET_LABEL).expect("Antigravity after reset");
        assert_eq!(agy.command, "agy --dangerously-skip-permissions");
        assert_eq!(agy.enabled, 1);
        assert_eq!(agy.sort_order, 4);
    }

    #[test]
    fn seed_agent_presets_rewrites_stock_codex_command_only() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES ('legacy-codex', 'Codex', \
                     'codex -c model_reasoning_effort=\"high\" --dangerously-bypass-approvals-and-sandbox', \
                     '', 1, 1, 1)",
            [],
        )
        .unwrap();
        seed_agent_presets(&conn).unwrap();
        let cmd: String = conn
            .query_row(
                "SELECT command FROM agent_presets WHERE label = 'Codex' AND is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cmd, "codex --yolo");

        conn.execute(
            "UPDATE agent_presets SET command = 'codex --profile work' WHERE label = 'Codex'",
            [],
        )
        .unwrap();
        seed_agent_presets(&conn).unwrap();
        let cmd: String = conn
            .query_row(
                "SELECT command FROM agent_presets WHERE label = 'Codex' AND is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            cmd, "codex --profile work",
            "must not clobber a user-customized Codex command"
        );
    }

    #[test]
    fn seed_agent_presets_idempotent_across_reseeds() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_presets WHERE is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 14, "reseeding must not duplicate rows");
    }

    /// Migration-0070 metadata lands truthfully on a FRESH install: the
    /// five audited danger flags on their owners, the studied readiness
    /// classes, NULL (= honest unknown) everywhere else, env NULL for
    /// every built-in.
    #[test]
    fn seed_agent_presets_stamps_0070_metadata() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        seed_agent_presets(&conn).unwrap();

        let row = |label: &str| -> (Option<String>, Option<String>, Option<String>) {
            conn.query_row(
                "SELECT danger_flags, env, readiness FROM agent_presets \
                 WHERE label = ?1 AND is_built_in = 1",
                params![label],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };

        assert_eq!(
            row("Claude"),
            (
                Some(r#"["--dangerously-skip-permissions"]"#.into()),
                None,
                Some("bracketed-paste".into())
            )
        );
        assert_eq!(
            row("Codex"),
            (
                Some(r#"["--dangerously-bypass-approvals-and-sandbox"]"#.into()),
                None,
                Some("settle:2000".into())
            )
        );
        assert_eq!(
            row("Gemini"),
            (Some(r#"["--yolo"]"#.into()), None, Some("settle:2000".into()))
        );
        assert_eq!(
            row("Antigravity"),
            (Some(r#"["--dangerously-skip-permissions"]"#.into()), None, Some("settle:7000".into()))
        );
        assert_eq!(
            row("Grok"),
            (Some(r#"["--always-approve"]"#.into()), None, Some("bracketed-paste".into()))
        );
        let grok_flow: Option<String> = conn
            .query_row(
                "SELECT inject_flow FROM agent_presets WHERE label = 'Grok' AND is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            grok_flow.as_deref(),
            Some(crate::inject_flow::GROK_INJECT_FLOW_JSON)
        );
        assert_eq!(row("Cursor Agent"), (None, None, Some("bracketed-paste".into())));
        assert_eq!(row("Pi"), (None, None, Some("settle:1500".into())));
        assert_eq!(row("Hermes"), (None, None, Some("settle:7000".into())));
        assert_eq!(
            row("Copilot"),
            (Some(r#"["--allow-all"]"#.into()), None, None)
        );
        // The unaudited/unstudied built-ins stay honestly NULL.
        for label in ["OpenCode", "Goose", "Aider", "Ollama", "Interpreter"] {
            assert_eq!(row(label), (None, None, None), "{label} must stay NULL");
        }
        // Every danger_flags value must be VALID JSON (the resolver
        // parses these; a typo here would silently degrade to the floor).
        let mut stmt = conn
            .prepare("SELECT label, danger_flags FROM agent_presets WHERE danger_flags IS NOT NULL")
            .unwrap();
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(rows.len(), 6, "exactly the six audited flag owners");
        for (label, json) in rows {
            let parsed: Vec<String> = serde_json::from_str(&json)
                .unwrap_or_else(|e| panic!("{label} danger_flags must be a JSON string array: {e}"));
            assert!(!parsed.is_empty(), "{label} danger_flags must be non-empty");
        }
    }

    /// UPGRADE path: rows that pre-existed the 0070 ALTERs (metadata all
    /// NULL, possibly with a user-customized command) get the truthful
    /// backfill on the next reseed — and a non-NULL value is NEVER
    /// clobbered by later reseeds.
    #[test]
    fn seed_agent_presets_backfills_existing_rows_without_clobbering() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        // Simulate a pre-0070 installed row: present, customized command,
        // NULL metadata (exactly what the ALTERs leave behind).
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES ('legacy-claude-id', 'Claude', 'claude --model opus --dangerously-skip-permissions', '', 1, 0, 1)",
            [],
        )
        .unwrap();
        seed_agent_presets(&conn).unwrap();

        let (command, danger, readiness): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT command, danger_flags, readiness FROM agent_presets \
                 WHERE label = 'Claude' AND is_built_in = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            command, "claude --model opus --dangerously-skip-permissions",
            "seed must not clobber the user's customized command"
        );
        assert_eq!(danger.as_deref(), Some(r#"["--dangerously-skip-permissions"]"#));
        assert_eq!(readiness.as_deref(), Some("bracketed-paste"));

        // Non-NULL metadata survives reseeds (COALESCE semantics).
        conn.execute(
            "UPDATE agent_presets SET danger_flags = '[\"--custom-flag\"]' WHERE label = 'Claude'",
            [],
        )
        .unwrap();
        seed_agent_presets(&conn).unwrap();
        let danger: Option<String> = conn
            .query_row(
                "SELECT danger_flags FROM agent_presets WHERE label = 'Claude' AND is_built_in = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            danger.as_deref(),
            Some(r#"["--custom-flag"]"#),
            "reseed must never overwrite non-NULL metadata"
        );
    }

    /// 0032: a project row inserted without the column reads
    /// use_session_stream = 'off' (the column default).
    #[test]
    fn migration_adds_column_with_off_default() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO projects (id, path, name) VALUES ('p-0032', '/tmp/p-0032', 'p')",
            [],
        )
        .unwrap();
        let v: Option<String> = conn
            .query_row(
                "SELECT use_session_stream FROM projects WHERE id = 'p-0032'",
                [],
                |r| r.get(0),
            )
            .expect("project row");
        assert_eq!(v.as_deref(), Some("off"));
    }

    /// 0072: junk heartbeat rows from the GH#22/#23/#24 CLI misparse
    /// (mode usually the valid 'scheduled' with a garbage $.frequency
    /// like "--help"; sometimes a junk mode outright) reset to
    /// off/NULL/disabled — while every legitimate shape survives
    /// untouched. Fresh installs run 0072 against an empty table, so
    /// the healing UPDATE is exercised here by re-applying the SQL to
    /// seeded rows (the statement is idempotent by construction).
    #[test]
    fn migration_0072_heals_junk_heartbeat_schedule_rows() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();

        let insert = |id: &str, mode: &str, schedule: Option<&str>, enabled: i64| {
            conn.execute(
                "INSERT INTO projects (id, name, path, heartbeat_mode, heartbeat_schedule, heartbeat_enabled) \
                 VALUES (?1, ?1, ?1, ?2, ?3, ?4)",
                params![id, mode, schedule, enabled],
            )
            .unwrap();
        };
        // The junk shapes actually observed (GH#22/#23/#24) + edge cases.
        insert("junk-freq", "scheduled", Some(r#"{"frequency":"--help","time":"09:00"}"#), 1);
        insert("junk-word", "scheduled", Some(r#"{"frequency":"add"}"#), 1);
        insert("junk-not-json", "scheduled", Some("--help"), 1);
        insert("junk-no-freq", "scheduled", Some(r#"{"time":"09:00"}"#), 1);
        insert("junk-null-schedule", "scheduled", None, 1);
        insert("junk-mode", "--help", Some(r#"{"frequency":"daily"}"#), 1);
        // Legitimate rows that must survive byte-identically.
        insert("keep-off", "off", None, 0);
        insert("keep-hourly", "hourly", Some(r#"{"start":"00:00","end":"23:59","every_seconds":300}"#), 1);
        insert("keep-weekly", "scheduled", Some(r#"{"frequency":"weekly","time":"09:00"}"#), 1);

        conn.execute_batch(include_str!(
            "../../drizzle_sql/0072_clear_junk_heartbeat_schedules.sql"
        ))
        .unwrap();

        let row = |id: &str| -> (String, Option<String>, i64) {
            conn.query_row(
                "SELECT heartbeat_mode, heartbeat_schedule, heartbeat_enabled \
                 FROM projects WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        for id in [
            "junk-freq",
            "junk-word",
            "junk-not-json",
            "junk-no-freq",
            "junk-null-schedule",
            "junk-mode",
        ] {
            assert_eq!(
                row(id),
                ("off".into(), None, 0),
                "{id} must be healed to off/NULL/disabled"
            );
        }
        assert_eq!(row("keep-off"), ("off".into(), None, 0));
        assert_eq!(
            row("keep-hourly"),
            (
                "hourly".into(),
                Some(r#"{"start":"00:00","end":"23:59","every_seconds":300}"#.into()),
                1
            )
        );
        assert_eq!(
            row("keep-weekly"),
            (
                "scheduled".into(),
                Some(r#"{"frequency":"weekly","time":"09:00"}"#.into()),
                1
            )
        );
    }

    /// 0073: the `session_provider` column lands on
    /// `workspace_heartbeats`, the migration is registered in
    /// `_migrations`, and a re-run is a no-op (a second ALTER of the
    /// same column would error — the `already_applied` guard is what
    /// makes this idempotent).
    #[test]
    fn migration_0073_adds_session_provider_column() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let has: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('workspace_heartbeats') \
                 WHERE name = 'session_provider'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has, 1, "workspace_heartbeats.session_provider must exist");
        let applied: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '0073_heartbeat_session_provider'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1, "0073 must be registered exactly once");
        // Re-run: must not attempt the ALTER again (would error).
        run_migrations(&conn).unwrap();
    }

    /// 0074: the `subdomain_workspaces` attribution table exists with
    /// its two columns (`label` PK, `project_id` NOT NULL), the
    /// migration is registered in `_migrations`, and a re-run is a
    /// no-op (CREATE TABLE IF NOT EXISTS + the `already_applied`
    /// guard both keep it idempotent).
    #[test]
    fn migration_0074_creates_subdomain_workspaces_table() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let cols: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('subdomain_workspaces') \
                 WHERE name IN ('label', 'project_id')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cols, 2, "subdomain_workspaces must have label + project_id");
        let applied: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '0074_subdomain_workspaces'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1, "0074 must be registered exactly once");
        // `label` is the PK — a second claim of the same label must
        // REPLACE, not duplicate (the claim seam relies on this).
        conn.execute(
            "INSERT OR REPLACE INTO subdomain_workspaces (label, project_id) VALUES ('staging', 'p1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO subdomain_workspaces (label, project_id) VALUES ('staging', 'p2')",
            [],
        )
        .unwrap();
        let (n, pid): (i64, String) = conn
            .query_row(
                "SELECT COUNT(*), MAX(project_id) FROM subdomain_workspaces WHERE label = 'staging'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((n, pid.as_str()), (1, "p2"), "PK upsert must repoint, not duplicate");
        run_migrations(&conn).unwrap();
    }

    /// 0117: additive `target` column on `subdomain_workspaces`. Keep
    /// the 0074 named-column count test above; this asserts the extra
    /// column landed and existing rows backfill to `''`.
    #[test]
    fn migration_0117_adds_subdomain_workspaces_target_column() {
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        let cols: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('subdomain_workspaces') \
                 WHERE name = 'target'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(cols, 1, "subdomain_workspaces must have target after 0117");
        let applied: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM _migrations WHERE name = '0117_subdomain_workspaces_target'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1, "0117 must be registered exactly once");
        conn.execute(
            "INSERT INTO subdomain_workspaces (label, project_id) VALUES ('portal', 'docs')",
            [],
        )
        .unwrap();
        let target: String = conn
            .query_row(
                "SELECT target FROM subdomain_workspaces WHERE label = 'portal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(target, "", "omitted target backfills to empty string");
        run_migrations(&conn).unwrap();
    }

    // ── purge_orphan_project_children self-heal ───────────────────
    #[test]
    fn purge_orphan_project_children_removes_stranded_rows() {
        // Reproduces the 0.37.0-launch crash: a DB with rows in
        // FK-bearing tables whose parent `projects` row was deleted
        // under earlier versions where FK enforcement was off.
        // Without the self-heal, migration 0039's
        // `INSERT INTO workspace_sessions … SELECT … FROM agent_sessions`
        // would trip the new `REFERENCES projects(id)` constraint.
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();

        // Seed two projects + child rows for both, then delete
        // ONE project bypassing CASCADE (FK off, simulating the
        // pre-0.37.0 code path that left the orphans).
        conn.execute(
            "INSERT INTO projects (id, path, name) VALUES \
             ('keep-me', '/tmp/keep', 'keep'), \
             ('orphan-me', '/tmp/orphan', 'orphan')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO heartbeat_fires (id, project_id, agent_name, fired_at, mode, decision) \
             VALUES (1, 'keep-me',   'a', '2026-05-06', 'manual', 'fired'), \
                    (2, 'orphan-me', 'a', '2026-05-06', 'manual', 'fired'), \
                    (3, 'orphan-me', 'a', '2026-05-06', 'manual', 'fired')",
            [],
        )
        .unwrap();
        // activity_feed schema: id INTEGER, project_id, event_type, summary, metadata...
        // Use AUTOINCREMENT for id; just insert event_type + summary.
        conn.execute(
            "INSERT INTO activity_feed (project_id, event_type, summary) \
             VALUES ('keep-me',   'message.sent', 'kept'), \
                    ('orphan-me', 'message.sent', 'orphan-1'), \
                    ('orphan-me', 'message.sent', 'orphan-2')",
            [],
        )
        .unwrap();

        // Delete the orphan project with FK off — what older
        // versions effectively did.
        conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        conn.execute(
            "DELETE FROM projects WHERE id = 'orphan-me'",
            [],
        )
        .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();

        // Confirm the orphans are present (the bug we're fixing).
        let orphan_fires: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = 'orphan-me'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphan_fires, 2, "test setup should produce 2 orphan fires");

        // Run the self-heal.
        purge_orphan_project_children(&conn).unwrap();

        // Orphans gone, kept-project rows preserved.
        let remaining_orphan_fires: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = 'orphan-me'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let kept_fires: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = 'keep-me'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_orphan_fires, 0, "orphan heartbeat_fires must be purged");
        assert_eq!(kept_fires, 1, "non-orphan rows must be preserved");

        let remaining_orphan_af: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM activity_feed WHERE project_id = 'orphan-me'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining_orphan_af, 0, "orphan activity_feed rows must be purged");

        // PRAGMA foreign_key_check should report clean.
        let fk_violations: Vec<String> = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        assert!(
            fk_violations.is_empty(),
            "foreign_key_check should be clean after self-heal, got: {fk_violations:?}"
        );
    }

    #[test]
    fn purge_orphan_project_children_idempotent_on_clean_db() {
        // Running the sweep against a freshly-migrated DB with no
        // orphans must be a no-op — it'll fire on every K2SO launch
        // post-0.37.1, so it has to stay cheap and harmless.
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();
        purge_orphan_project_children(&conn).unwrap();
        purge_orphan_project_children(&conn).unwrap();
        // Re-running shouldn't fail or re-introduce any rows.
    }

    #[test]
    fn purge_orphan_project_children_handles_pre_migration_db() {
        // Bare-minimum DB without any FK-bearing tables — sweep must
        // return Ok cleanly so it can run BEFORE migrations on a
        // brand-new install.
        let conn = Connection::open(":memory:").unwrap();
        // No projects table, no child tables — projects_exists check
        // should short-circuit.
        purge_orphan_project_children(&conn).unwrap();
    }

    // ── open_with_resilience PRAGMAs ──────────────────────────────
    #[test]
    fn open_with_resilience_sets_foreign_keys_on() {
        let path = scratch_db_path();
        let conn = open_with_resilience(&path).unwrap();
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1, "foreign_keys should be ON after open");
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// 0.45.1 local-leak fix: a NEW K2-home database, and the `-wal` /
    /// `-shm` SQLite creates for it later, come out 0600 under the
    /// daemon's normal umask (022 → SQLite's default would be 0644). An
    /// existing 0644 database plus side files are tightened on open.
    #[cfg(unix)]
    #[test]
    fn open_private_creates_db_wal_and_shm_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| {
            std::fs::metadata(p)
                .unwrap_or_else(|e| panic!("stat {}: {e}", p.display()))
                .permissions()
                .mode()
                & 0o777
        };
        let sib = crate::private_home::sibling;

        let path = scratch_db_path();
        assert!(!path.exists(), "scratch db must start absent");
        let conn = open_private_with_resilience(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE t (k TEXT); INSERT INTO t VALUES ('sk-live-secret');",
        )
        .unwrap();
        // WAL mode keeps -wal and -shm on disk while the connection is open.
        assert!(sib(&path, "-wal").exists(), "WAL file must exist after a write");
        assert!(sib(&path, "-shm").exists(), "SHM file must exist after a write");
        assert_eq!(mode(&path), 0o600, "db");
        assert_eq!(mode(&sib(&path, "-wal")), 0o600, "wal");
        assert_eq!(mode(&sib(&path, "-shm")), 0o600, "shm");
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());

        // Existing world-readable DB (0.45.0 shape) is tightened on open.
        let path = scratch_db_path();
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t (k TEXT);")
                .unwrap();
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let conn = open_private_with_resilience(&path).unwrap();
        conn.execute("INSERT INTO t VALUES ('x')", []).unwrap();
        assert_eq!(mode(&path), 0o600, "existing db tightened");
        assert_eq!(mode(&sib(&path, "-wal")), 0o600, "wal follows the db mode");
        assert_eq!(mode(&sib(&path, "-shm")), 0o600, "shm follows the db mode");
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn open_with_resilience_sets_wal_mode_on_disk_db() {
        // journal_mode=WAL only sticks on file-backed DBs; memory DBs
        // report "memory". That's why this test uses a disk path.
        let path = scratch_db_path();
        let conn = open_with_resilience(&path).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal", "expected WAL mode, got {}", mode);
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn open_with_resilience_sets_pragmas() {
        let path = scratch_db_path();
        let conn = open_with_resilience(&path).unwrap();
        // busy_timeout: 500ms as of 0.32.13 (was 5000 — masked real contention
        // behind a 5 s UI hang).
        let timeout: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(timeout, 500, "busy_timeout should be 500ms");

        // cache_size negative means KiB (positive means pages). -20000 = 20 MB.
        let cache_size: i64 = conn
            .query_row("PRAGMA cache_size", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cache_size, -20000, "cache_size should be -20000 (20MB)");

        // temp_store 2 = MEMORY (0=default, 1=FILE, 2=MEMORY).
        let temp_store: i64 = conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(temp_store, 2, "temp_store should be 2 (MEMORY)");

        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    // ── bootstrap_test_db_at ──────────────────────────────────────
    #[test]
    fn bootstrap_test_db_at_creates_usable_database() {
        let path = scratch_db_path();
        bootstrap_test_db_at(&path).unwrap();

        // Reopen and verify tables + presets present.
        let conn = open_with_resilience(&path).unwrap();
        let table_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='agent_presets'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 1);
        let preset_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_presets WHERE is_built_in=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(preset_count, 14);
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn bootstrap_test_db_at_is_rerunnable_on_existing_file() {
        // If the user (or a prior test run) left a DB file in place,
        // bootstrap_test_db_at must still succeed without duplicating
        // rows or failing migrations.
        let path = scratch_db_path();
        bootstrap_test_db_at(&path).unwrap();
        bootstrap_test_db_at(&path).unwrap();
        let conn = open_with_resilience(&path).unwrap();
        let presets: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_presets WHERE is_built_in=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(presets, 14, "re-bootstrap must not duplicate presets");
        drop(conn);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    // ── isolated_test_connection ──────────────────────────────────
    #[test]
    fn isolated_test_connection_gives_distinct_databases() {
        // Two calls to isolated_test_connection return two different
        // :memory: connections — a write to one must not be visible
        // from the other. This is the isolation guarantee that lets
        // unit tests run in parallel without polluting each other.
        let a = isolated_test_connection();
        let b = isolated_test_connection();

        // Insert a project row into A via raw SQL (bypassing schema::
        // helpers so we don't need a project_id generator).
        a.execute(
            "INSERT INTO projects (id, name, path) VALUES ('p-iso', 'a', '/iso')",
            [],
        )
        .unwrap();

        let a_has: i64 = a
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id='p-iso'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let b_has: i64 = b
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id='p-iso'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(a_has, 1, "A must see its own write");
        assert_eq!(b_has, 0, "B must not see A's write");
    }

    #[test]
    fn isolated_test_connection_carries_full_schema() {
        // Spot-check: every table hit by schema::unit_tests must be
        // present in a fresh isolated_test_connection.
        let conn = isolated_test_connection();
        for table in [
            "projects",
            "workspace_sessions",
            "workspace_heartbeats",
            "agent_presets",
            "heartbeat_fires",
            "activity_feed",
            "workspace_relations",
            "focus_groups",
            "published_services",
            "overlay_conversations",
            "overlay_host",
            "domain_bindings",
            "domain_names",
        ] {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "isolated connection missing table: {}", table);
        }
    }

    // ── Migration 0049: __lead__ sentinel rewrite ─────────────────
    #[test]
    fn migration_0049_rewrites_lead_sentinel_for_manager_workspaces() {
        // Build a DB at migration 0048 (the state before 0049 ships),
        // seed `activity_feed` with rows addressed to the pre-
        // unification `__lead__` routing sentinel for two workspaces
        // (one in manager mode, one in custom mode), run the full
        // migration sequence (which includes 0049), and assert each
        // row landed on the correct post-cleanup `to_workspace`:
        //
        //   - manager-mode workspace → `to_workspace = projects.name`
        //   - custom-mode workspace  → `to_workspace = NULL`
        let conn = fresh_memory();
        run_migrations(&conn).unwrap();

        // Two workspaces.
        conn.execute(
            "INSERT INTO projects (id, name, path, agent_mode) VALUES \
             ('proj-mgr', 'manager-ws', '/tmp/mgr', 'manager'), \
             ('proj-cus', 'custom-ws',  '/tmp/cus', 'custom')",
            [],
        )
        .unwrap();

        // Backdate the migration row + clear it so we can re-run 0049
        // on legacy data.
        conn.execute(
            "DELETE FROM _migrations WHERE name = '0049_drop_lead_sentinel_in_activity_feed'",
            [],
        )
        .unwrap();

        // Seed pre-0.39.0f rows in both workspaces, plus a control
        // row that's already addressed correctly (must be untouched).
        conn.execute(
            "INSERT INTO activity_feed \
             (project_id, actor, event_type, from_workspace, to_workspace, summary) VALUES \
             ('proj-mgr', 'sender', 'message.sent', 'sender', '__lead__', 'mgr msg'), \
             ('proj-cus', 'sender', 'message.sent', 'sender', '__lead__', 'cus msg'), \
             ('proj-mgr', 'sender', 'message.sent', 'sender', 'manager-ws', 'already correct')",
            [],
        )
        .unwrap();

        // Re-run migrations — 0049 fires.
        run_migrations(&conn).unwrap();

        // Manager workspace's sentinel row → projects.name.
        let mgr_target: Option<String> = conn
            .query_row(
                "SELECT to_workspace FROM activity_feed WHERE summary = 'mgr msg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            mgr_target.as_deref(),
            Some("manager-ws"),
            "manager workspace's __lead__ row should rewrite to projects.name"
        );

        // Custom workspace's sentinel row → NULL (no primary to route to).
        let cus_target: Option<String> = conn
            .query_row(
                "SELECT to_workspace FROM activity_feed WHERE summary = 'cus msg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            cus_target.is_none(),
            "non-manager workspace's __lead__ row should null out, got: {:?}",
            cus_target
        );

        // Control row untouched.
        let control: Option<String> = conn
            .query_row(
                "SELECT to_workspace FROM activity_feed WHERE summary = 'already correct'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(control.as_deref(), Some("manager-ws"));

        // Sanity: no row anywhere still says `'__lead__'`.
        let leftover: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM activity_feed WHERE to_workspace = '__lead__'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(leftover, 0, "no row should retain the __lead__ sentinel");
    }

    // ── Migration 0033 tests deleted in 0.37.0 ────────────────────
    //
    // Migration 0033 (agent_session terminal_id namespace, 0.36.0)
    // rewrote legacy `agent-chat-<agent>` terminal_ids to the
    // workspace-scoped `agent-chat:<project_id>:<agent>` form. The
    // migration ran exactly once on every existing user's DB and is
    // historical now. Migration 0039 (0.37.0) renames the underlying
    // table from `agent_sessions` to `workspace_sessions` and drops
    // `agent_name`, so the test substrate (seed/read against the old
    // table) no longer exists. The 0033 SQL still runs on each fresh
    // DB during the migration sequence — it just operates on rows
    // that 0039 immediately collapses + table-renames a few steps
    // later. Equivalent regression coverage for the current shape
    // lives in `schema::tests::workspace_session_*`.

    // ── scoped_for_test (quiet-gate PRD §5.1) ────────────────────────

    fn project_ids(conn: &Connection) -> Vec<String> {
        let mut stmt = conn.prepare("SELECT id FROM projects ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    #[test]
    fn scoped_db_is_fresh_isolated_and_restored() {
        let global = init_for_tests();
        let marker = format!("scoped-db-probe-{}", uuid::Uuid::new_v4());
        {
            let guard = scoped_for_test();
            let h = shared();
            assert!(Arc::ptr_eq(&h, &guard.handle()), "shared() returns the scoped DB");
            assert!(Arc::ptr_eq(&init_for_tests(), &guard.handle()));
            assert!(Arc::ptr_eq(&try_shared().expect("scoped"), &guard.handle()));
            let conn = h.lock();
            // Only the seeded sentinels: no other test's rows.
            assert_eq!(project_ids(&conn), vec!["_broadcast".to_string(), "_orphan".to_string()]);
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, 'n', '/nonexistent/k2-scoped-db')",
                params![marker],
            )
            .unwrap();
            {
                // Nested scope: its own DB, then the outer one comes back.
                let inner = scoped_for_test();
                assert!(!Arc::ptr_eq(&shared(), &guard.handle()));
                assert!(!project_ids(&inner.handle().lock()).contains(&marker));
            }
            assert!(Arc::ptr_eq(&shared(), &guard.handle()));
            // Other threads keep the process-wide DB.
            let other = std::thread::spawn(|| {
                let h = shared();
                let ids = project_ids(&h.lock());
                ids
            })
            .join()
            .unwrap();
            assert!(!other.contains(&marker), "other threads never see the scoped DB");
        }
        assert!(Arc::ptr_eq(&shared(), &global), "the guard restores the shared DB");
        assert!(!project_ids(&global.lock()).contains(&marker));
    }

    /// 0230 (compute job tiers, prd-compute-job-tiers-v1 §6 with T1) on a
    /// 0.46.4 database (last migration 0225): gate rows become `ci`, every
    /// other row `normal` (a detached `batch` row too, G4), no grant gets
    /// `allow_ci`, the tier check refuses a word it doesn't know, and a
    /// second run is a no-op.
    #[test]
    fn a_046_4_database_upgrades_through_0230_compute_job_tiers() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0225_app_users_switch")).unwrap();
        conn.execute(
            "INSERT INTO compute_nodes (id, name, fingerprint, public_key_pem, state, enrolled_via, enrolled_at) \
             VALUES ('n1', 'rig4', 'fp', 'pem', 'active', 'code', 1)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO compute_node_grants (node_id, workspace_id, granted_by, granted_at) VALUES ('n1', 'w-ci', 'owner', 1)", []).unwrap();
        for (id, class) in [("j-gate", "gate"), ("j-int", "interactive"), ("j-batch", "batch")] {
            conn.execute(
                "INSERT INTO compute_jobs (id, client_job_id, node_id, workspace_id, requested_by, argv_json, env_names_json, \
                 request_sha256, plan_json, state, plan_digest, created_at, class) \
                 VALUES (?1, ?1, 'n1', 'w-ci', 'owner', '[]', '[]', 'sha', '{}', 'queued', 'd', 1, ?2)",
                params![id, class],
            )
            .unwrap();
        }
        run_migrations(&conn).unwrap();
        let tier = |id: &str| -> String { conn.query_row("SELECT tier FROM compute_jobs WHERE id = ?1", params![id], |r| r.get(0)).unwrap() };
        assert_eq!(tier("j-gate"), "ci");
        assert_eq!(tier("j-int"), "normal");
        assert_eq!(tier("j-batch"), "normal", "a detached job is plain Normal now");
        let (asked, submitter, key): (Option<String>, Option<String>, Option<String>) = conn
            .query_row("SELECT tier_asked, submitter, supersede_key FROM compute_jobs WHERE id = 'j-gate'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((asked, submitter, key), (None, None, None));
        let allow: i64 = conn.query_row("SELECT allow_ci FROM compute_node_grants WHERE workspace_id = 'w-ci'", [], |r| r.get(0)).unwrap();
        assert_eq!(allow, 0, "nobody gets CI from the migration (Q11)");
        let bad = conn.execute("UPDATE compute_jobs SET tier = 'urgent' WHERE id = 'j-int'", []);
        assert!(bad.is_err(), "the tier check refuses an unknown word");
        let bad = conn.execute("UPDATE compute_jobs SET tier_asked = 'urgent' WHERE id = 'j-int'", []);
        assert!(bad.is_err(), "tier_asked too");
        run_migrations(&conn).unwrap();
        let once: i64 = conn.query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0230_compute_job_tiers'", [], |r| r.get(0)).unwrap();
        assert_eq!(once, 1, "0230 is recorded once");
        assert_eq!(tier("j-gate"), "ci");
    }

    /// 0282 (prd-projects-threads-v1 §4.1) on a database from before it
    /// (last migration 0277): every existing project gets 'thread', a new
    /// row gets it too, the column refuses NULL, and a second run is a no-op.
    #[test]
    fn a_0277_database_upgrades_through_0282_project_default_view() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0277_workspace_sessions_unstarted_id")).unwrap();
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('project_groups')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(!cols.iter().any(|c| c == "default_view"), "0277 has no default_view: {cols:?}");
        conn.execute_batch(
            "INSERT INTO project_groups (id, name, created_at, updated_at) VALUES ('g-old', 'Launch', 1, 1), ('g-pin', 'Ops', 1, 1);",
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        let views: Vec<(String, String)> = conn
            .prepare("SELECT id, default_view FROM project_groups ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            views,
            vec![("g-old".to_string(), "thread".to_string()), ("g-pin".to_string(), "thread".to_string())],
            "every existing project starts on thread"
        );
        conn.execute("INSERT INTO project_groups (id, name, created_at, updated_at) VALUES ('g-new', 'Fresh', 2, 2)", [])
            .unwrap();
        let fresh: String =
            conn.query_row("SELECT default_view FROM project_groups WHERE id = 'g-new'", [], |r| r.get(0)).unwrap();
        assert_eq!(fresh, "thread", "a new project starts on thread");
        let null = conn.execute("UPDATE project_groups SET default_view = NULL WHERE id = 'g-old'", []);
        assert!(null.is_err(), "default_view is NOT NULL");

        run_migrations(&conn).unwrap();
        let once: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0282_project_group_default_view'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(once, 1, "0282 is recorded once");
    }

    /// 0287 (`k2 ci release`, C5 + C6b) on a database from before it (last
    /// migration 0282): an existing CI run reads as a check run with no
    /// release facts, its checks have no label, a release row stores its
    /// facts, and a second run is a no-op.
    #[test]
    fn a_0282_database_upgrades_through_0287_ci_release() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0282_project_group_default_view")).unwrap();
        conn.execute_batch(
            "INSERT INTO ci_runs (id, workspace_id, sha, trigger, state, created_at) VALUES ('r-old', 'ws', 'abc', 'watch', 'passed', 1);
             INSERT INTO ci_checks (run_id, name, state) VALUES ('r-old', 'unit', 'success');",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let (kind, version): (String, Option<String>) =
            conn.query_row("SELECT kind, version FROM ci_runs WHERE id = 'r-old'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((kind.as_str(), version), ("checks", None), "an old run is a check run");
        let label: Option<String> = conn.query_row("SELECT label FROM ci_checks WHERE run_id = 'r-old'", [], |r| r.get(0)).unwrap();
        assert_eq!(label, None);
        conn.execute(
            "INSERT INTO ci_runs (id, workspace_id, sha, trigger, state, created_at, kind, version, project, tree, seat_id) \
             VALUES ('r-rel', 'ws', 'abc', 'manual', 'running', 2, 'release', '1.2.3', 'acme', 'def', 'seat-1')",
            [],
        )
        .unwrap();
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM app_update_evidence", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        run_migrations(&conn).unwrap();
        let once: i64 = conn.query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0287_ci_release'", [], |r| r.get(0)).unwrap();
        assert_eq!(once, 1, "0287 is recorded once");
    }

    /// 0289 (a feedback screenshot, prd-feedback-screenshot-v1 §5.4) on a
    /// database from before it (last migration 0287): an existing outbox row
    /// keeps every value and reads as having no screenshot, the picture
    /// table starts empty and takes a row, and a second run is a no-op.
    #[test]
    fn a_0287_database_upgrades_through_0289_product_feedback_screenshot() {
        let conn = fresh_memory();
        run_migrations_through(&conn, Some("0287_ci_release")).unwrap();
        assert!(!table_names(&conn).iter().any(|n| n == "product_feedback_screenshots"), "0287 has no picture table");
        conn.execute_batch(
            "INSERT INTO product_feedback_outbox (id, created_at, queued_at, updated_at, sender_kind, sender, client, category, body, meta_json, state, attempts, next_attempt_at) \
             VALUES ('pf_old', 1, 1, 1, 'person', 'owner', 'desktop', 'bug', 'the tab froze', '{}', 'queued', 0, 1);",
        )
        .unwrap();
        run_migrations(&conn).unwrap();
        let (body, state, meta): (String, String, Option<String>) = conn
            .query_row("SELECT body, state, screenshot_meta FROM product_feedback_outbox WHERE id = 'pf_old'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!((body.as_str(), state.as_str(), meta), ("the tab froze", "queued", None), "an old row has no screenshot");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM product_feedback_screenshots", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        conn.execute(
            "INSERT INTO product_feedback_screenshots (feedback_id, png, sha256, created_at) VALUES ('pf_old', x'89504E47', 'ab', 2)",
            [],
        )
        .unwrap();
        let too_big = conn.execute(
            "INSERT INTO product_feedback_screenshots (feedback_id, png, sha256, created_at) VALUES ('pf_big', zeroblob(2097153), 'ab', 2)",
            [],
        );
        assert!(too_big.is_err(), "the table refuses a picture over 2 MiB");
        run_migrations(&conn).unwrap();
        let once: i64 = conn
            .query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0289_product_feedback_screenshot'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(once, 1, "0289 is recorded once");
        let kept: i64 = conn.query_row("SELECT COUNT(*) FROM product_feedback_screenshots", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 1, "a second run keeps the picture");
    }
}
