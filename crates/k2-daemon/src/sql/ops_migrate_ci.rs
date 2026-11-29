//! Supabase's migration ledger (T4) and one migration from CI as SQL text
//! (T5), beside ops.rs (ratchet): `k2 db migrate --sql` and an App key's
//! `POST /v1/apps/<id>/db/migrate`, and the ledger row an imported Supabase
//! database gets for every migration K2 applies.

use super::*;

// ── Supabase's migration ledger (T4) ─────────────────────────────────

/// Does `db` keep Supabase's `supabase_migrations.schema_migrations` (an
/// imported Supabase database, `k2 db import supabase`)?
pub(crate) fn has_supabase_ledger(ops: &dyn SystemOps, db: &str, user: &str, password: &str) -> Result<bool, OpsError> {
    let out = exec_as(ops, db, user, password, "SELECT to_regclass('supabase_migrations.schema_migrations') IS NOT NULL;")?;
    Ok(out.trim() == "t")
}

/// A Supabase version (`YYYYMMDDHHMMSS`, UTC) for a migration K2 applies
/// from a file: now, or the second after the newest recorded when that is
/// later (versions only ever grow, as the Supabase CLI expects). A newest
/// version that isn't a timestamp gets the next number.
pub(crate) fn next_version_after(max: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    const F: &str = "%Y%m%d%H%M%S";
    let n = now.format(F).to_string();
    let max = max.trim();
    match (max.parse::<u64>(), n.parse::<u64>()) {
        (Ok(m), Ok(v)) if v <= m => match chrono::NaiveDateTime::parse_from_str(max, F) {
            Ok(t) if max.len() == 14 => (t + chrono::Duration::seconds(1)).format(F).to_string(),
            _ => (m + 1).to_string(),
        },
        _ => n,
    }
}

pub(super) fn next_supabase_version(ops: &dyn SystemOps, db: &str, user: &str, password: &str) -> Result<String, OpsError> {
    let max = exec_as(
        ops,
        db,
        user,
        password,
        "SELECT coalesce((max(version::numeric) FILTER (WHERE version ~ '^[0-9]{1,20}$'))::text, '') FROM supabase_migrations.schema_migrations;",
    )?;
    Ok(next_version_after(&max, chrono::Utc::now()))
}

/// The ledger row for one migration: its version, name and its SQL as the
/// one statement Supabase's CLI would have recorded. `lenient`: a version
/// already there is left as it is (`ON CONFLICT DO NOTHING`); strict, the
/// duplicate fails the transaction it is in.
pub(crate) fn supabase_ledger_sql(version: &str, name: &str, sql: &str, lenient: bool) -> String {
    format!(
        "INSERT INTO supabase_migrations.schema_migrations (version, name, statements) VALUES ({}, {}, ARRAY[{}]){};",
        pg_quote_literal(version),
        pg_quote_literal(name),
        pg_quote_literal(sql),
        if lenient { " ON CONFLICT (version) DO NOTHING" } else { "" }
    )
}

// ── one migration from CI, as SQL text (T5) ──────────────────────────

/// Cap on one migration's SQL (the App-key route's body cap is above it).
pub const MIGRATE_SQL_MAX: usize = 4 * 1024 * 1024;

/// A CI migration's version (Supabase's 14-digit timestamp, or any run of
/// 1 to 20 digits) and name (letters, digits, `_`, `-`; 1 to 100).
pub(crate) fn check_ci_migration(version: &str, name: &str) -> Result<(), OpsError> {
    if version.is_empty() || version.len() > 20 || !version.bytes().all(|b| b.is_ascii_digit()) {
        return Err(OpsError::Usage(format!("--version is the migration's number, digits only (Supabase's 20240101120000): got {version:?}")));
    }
    if name.is_empty() || name.len() > 100 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(OpsError::Usage(format!("--name is the migration's name: letters, digits, _ and - (create_profiles): got {name:?}")));
    }
    Ok(())
}

/// The statement's own text: from where pg_query says it starts to its
/// end (`stmt_len` 0: the rest of the text), trimmed.
fn stmt_text<'a>(sql: &'a str, raw: &pg_query::protobuf::RawStmt) -> Result<&'a str, OpsError> {
    let start = usize::try_from(raw.stmt_location).map_err(|_| OpsError::Usage("the migration's statements didn't parse".into()))?;
    let end = if raw.stmt_len == 0 { sql.len() } else { start + usize::try_from(raw.stmt_len).unwrap_or(0) };
    sql.get(start..end).map(str::trim).ok_or_else(|| OpsError::Usage("the migration's statements didn't parse".into()))
}

/// A top-level transaction-control statement, as pg_query found it.
fn tx_kind(raw: &pg_query::protobuf::RawStmt) -> Option<(pg_query::protobuf::TransactionStmtKind, bool)> {
    match raw.stmt.as_ref().and_then(|n| n.node.as_ref()) {
        Some(pg_query::NodeEnum::TransactionStmt(t)) => pg_query::protobuf::TransactionStmtKind::try_from(t.kind).ok().map(|k| (k, t.chain)),
        _ => None,
    }
}

/// The migration's SQL as K2 runs it inside its own transaction: an outer
/// `BEGIN; … COMMIT;` (as many migration files have) is taken off; any
/// other transaction control at the top level is refused, since it would
/// end K2's transaction early and leave a half-applied, unrecorded
/// migration. The statements are Postgres's own (pg_query, PostgreSQL
/// 17's grammar), so a quote, a dollar quote or an `E'…'` escape can't hide
/// one, and a plpgsql `BEGIN`/`END` or a `BEGIN ATOMIC` body is never one.
/// SAVEPOINT, RELEASE and ROLLBACK TO stay inside K2's transaction.
pub(crate) fn migration_body(sql: &str) -> Result<String, OpsError> {
    use pg_query::protobuf::TransactionStmtKind as K;
    let parsed = parse_migration(sql)?;
    let stmts = &parsed.protobuf.stmts;
    if stmts.is_empty() {
        return Err(OpsError::Usage("the migration has no SQL statement".into()));
    }
    let n = stmts.len();
    let opens = matches!(tx_kind(&stmts[0]), Some((K::TransStmtBegin | K::TransStmtStart, _)));
    let closes = matches!(tx_kind(&stmts[n - 1]), Some((K::TransStmtCommit, false)));
    let wrapped = n >= 2 && opens && closes;
    let inner = if wrapped { &stmts[1..n - 1] } else { &stmts[..] };
    for raw in inner {
        if let Some((k, _)) = tx_kind(raw) {
            if !matches!(k, K::TransStmtSavepoint | K::TransStmtRelease | K::TransStmtRollbackTo) {
                let w: String = stmt_text(sql, raw)?.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
                return Err(OpsError::Usage(format!(
                    "the migration runs inside one transaction {} opens and records: take {w} out (an outer BEGIN; … COMMIT; is fine)",
                    k2_core::brand::PRODUCT_NAME
                )));
            }
        }
    }
    if !wrapped {
        return Ok(sql.to_string());
    }
    if inner.is_empty() {
        return Err(OpsError::Usage("the migration has no SQL statement inside its BEGIN; … COMMIT;".into()));
    }
    // From the first inner statement's start to the last one's end, as
    // written (a trailing comment can't swallow the end: the `;` goes on
    // its own line).
    let start = usize::try_from(inner[0].stmt_location).map_err(|_| OpsError::Usage("the migration's statements didn't parse".into()))?;
    let last = &inner[inner.len() - 1];
    let end = usize::try_from(last.stmt_location).unwrap_or(0) + usize::try_from(last.stmt_len).unwrap_or(0);
    let text = sql.get(start..end).ok_or_else(|| OpsError::Usage("the migration's statements didn't parse".into()))?;
    Ok(format!("{}\n;\n", text.trim()))
}

/// The migration parsed with PostgreSQL 17's grammar (pg_query, the guest
/// doors' parser). Postgres parses a whole simple query before it runs any
/// of it, so a migration that doesn't parse would change nothing anyway.
pub(crate) fn parse_migration(sql: &str) -> Result<pg_query::ParseResult, OpsError> {
    pg_query::parse(sql).map_err(|e| OpsError::Usage(format!("the migration doesn't parse (PostgreSQL 17's grammar): {e}")))
}

/// A CI migration never changes database- or role-wide settings
/// (`ALTER DATABASE … SET`, `ALTER ROLE … SET`, their RESET forms): every
/// later connection to the database would start with them, K2's own
/// included, and some (`standard_conforming_strings`, `backslash_quote`)
/// change how SQL text is read. Found by statement type, not by text.
/// [`settings_unchanged_sql`] stops the same change made any other way
/// (`DO … EXECUTE`, a function).
pub(crate) fn refuse_setting_changes(parsed: &pg_query::ParseResult) -> Result<(), OpsError> {
    for raw in &parsed.protobuf.stmts {
        let what = match raw.stmt.as_ref().and_then(|n| n.node.as_ref()) {
            Some(pg_query::NodeEnum::AlterDatabaseSetStmt(s)) => Some(("ALTER DATABASE", s.setstmt.as_ref().map(|v| v.name.clone()))),
            Some(pg_query::NodeEnum::AlterRoleSetStmt(s)) => Some(("ALTER ROLE", s.setstmt.as_ref().map(|v| v.name.clone()))),
            _ => None,
        };
        if let Some((verb, name)) = what {
            let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| "ALL".into());
            return Err(OpsError::Usage(format!(
                "{verb} … SET/RESET {name}: a CI migration can't change database- or role-wide settings; they stay as {} set them",
                k2_core::brand::PRODUCT_NAME
            )));
        }
    }
    Ok(())
}

/// The database's and its roles' stored settings (`pg_db_role_setting`:
/// this database's rows and every role-wide one), as one md5. Hex only, so
/// it reads the same under any setting. Every function, operator and type
/// is pg_catalog's by name: the migration runs in this session first and
/// may leave its own `md5()` (or `||`, `=`) ahead in `search_path`.
pub(crate) const SETTINGS_MD5_SQL: &str = "SELECT pg_catalog.md5(COALESCE(pg_catalog.string_agg(\
     s.setdatabase::pg_catalog.text OPERATOR(pg_catalog.||) '/' OPERATOR(pg_catalog.||) s.setrole::pg_catalog.text \
     OPERATOR(pg_catalog.||) '=' OPERATOR(pg_catalog.||) pg_catalog.array_to_string(s.setconfig, pg_catalog.chr(31)), \
     pg_catalog.chr(30) ORDER BY s.setdatabase, s.setrole), '')) FROM pg_catalog.pg_db_role_setting s \
     WHERE s.setdatabase OPERATOR(pg_catalog.=) 0::pg_catalog.oid OR s.setdatabase OPERATOR(pg_catalog.=) \
     (SELECT d.oid FROM pg_catalog.pg_database d WHERE d.datname OPERATOR(pg_catalog.=) pg_catalog.current_database())";

/// K2's own statements after the migration's run with this `search_path`,
/// whatever the migration set: pg_catalog's names only (and the session's
/// own temp schema last, never ahead of them).
const PIN_SEARCH_PATH_LOCAL: &str = "SET LOCAL search_path = pg_catalog, pg_temp;";

/// A user-defined deferrable constraint trigger in this database (this
/// session's own temp schema counts, other sessions' don't). A foreign
/// key's triggers are internal and run Postgres's own checks, never user
/// code. The same query as the App lane's run strings
/// (`one_query.rs`, lane-definer-wrapper): MERGE NOTE: one copy when the
/// branches meet.
pub(crate) const DEFERRABLE_TRIGGER_SQL: &str = "SELECT 1 FROM pg_catalog.pg_trigger t JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) t.tgrelid \
     JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) c.relnamespace WHERE t.tgdeferrable AND NOT t.tgisinternal \
     AND (NOT pg_catalog.starts_with(n.nspname::pg_catalog.text, 'pg_temp') OR n.oid OPERATOR(pg_catalog.=) pg_catalog.pg_my_temp_schema())";

/// The last statements of a CI migration's transaction: `search_path`
/// back to pg_catalog's; every deferred trigger the migration queued fires
/// now (`SET CONSTRAINTS ALL IMMEDIATE`: a constraint trigger made
/// `DEFERRABLE INITIALLY DEFERRED` would otherwise run at COMMIT, after the
/// check); the stored settings must be what they were before it began
/// ([`SETTINGS_MD5_SQL`]); and the database must have no user-defined
/// deferrable constraint trigger ([`DEFERRABLE_TRIGGER_SQL`]: one could
/// defer itself again while it fires and run at COMMIT, after the check).
/// Else the whole migration rolls back.
pub(crate) fn settings_unchanged_sql(md5_before: &str) -> String {
    debug_assert!(md5_before.bytes().all(|b| b.is_ascii_hexdigit()));
    let trigger_sql = DEFERRABLE_TRIGGER_SQL.replacen(
        "SELECT 1 FROM",
        "SELECT pg_catalog.format('%I.%I', c.relname, t.tgname) INTO k2_found FROM",
        1,
    );
    format!(
        "{PIN_SEARCH_PATH_LOCAL}\nSET CONSTRAINTS ALL IMMEDIATE;\nDO $k2_settings$ DECLARE k2_found pg_catalog.text; BEGIN \
         IF NOT (({SETTINGS_MD5_SQL}) OPERATOR(pg_catalog.=) '{md5_before}'::pg_catalog.text) THEN \
         RAISE EXCEPTION 'a CI migration can''t change database- or role-wide settings (ALTER DATABASE/ROLE … SET)'; END IF; \
         {trigger_sql} LIMIT 1; \
         IF k2_found IS NOT NULL THEN RAISE EXCEPTION 'this database has a deferrable constraint trigger (%); a CI migration can''t run beside one: \
         it could run at COMMIT, after the settings check. Drop it, or make it NOT DEFERRABLE', k2_found; END IF; END $k2_settings$;"
    )
}

/// Every CI migration connection reads SQL text the one way K2's own
/// quoting and the migration's parse assume.
const MIGRATE_OPTIONS: &str = "-c standard_conforming_strings=on -c backslash_quote=safe_encoding";

/// The longest a CI migration runs, all of it: past it K2 cancels it on
/// the server (nothing is applied or recorded). Each statement is capped
/// the same way (`statement_timeout`), and K2's own cap holds even when
/// the migration turns that off.
pub(crate) const MIGRATE_TIME_CAP: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// The longest one statement waits for a lock another session holds
/// (`lock_timeout`): the migration then fails, changes nothing, and CI
/// can run it again.
pub(crate) const MIGRATE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2 * 60);
/// After a cancel, how long K2 waits for the server's answer.
const CANCEL_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(test)]
static TEST_CAPS: std::sync::Mutex<Option<(std::time::Duration, std::time::Duration)>> = std::sync::Mutex::new(None);

/// Tests: shorter caps (whole migration, lock wait) until `None`.
#[cfg(test)]
pub(crate) fn set_test_caps(caps: Option<(std::time::Duration, std::time::Duration)>) {
    *TEST_CAPS.lock().unwrap_or_else(|e| e.into_inner()) = caps;
}

fn caps() -> (std::time::Duration, std::time::Duration) {
    #[cfg(test)]
    if let Some(c) = *TEST_CAPS.lock().unwrap_or_else(|e| e.into_inner()) {
        return c;
    }
    (MIGRATE_TIME_CAP, MIGRATE_LOCK_WAIT)
}

/// The connection's startup options: how text is read, and the caps.
pub(crate) fn migrate_options(cap: std::time::Duration, lock_wait: std::time::Duration) -> String {
    format!("{MIGRATE_OPTIONS} -c statement_timeout={}ms -c lock_timeout={}ms", cap.as_millis(), lock_wait.as_millis())
}

/// The whole script as `user` on `db`, in one transaction, sent to
/// Postgres as one simple query (tokio-postgres's `batch_execute`; the
/// server runs a multi-statement query as one implicit transaction): any
/// error rolls every statement back, and the answer is Postgres's.
///
/// Never through psql: psql reads a script's backslash meta-commands
/// outside quotes (`\!` runs a shell command on this server, `\c` connects
/// elsewhere, `\o`, `\w` and `\copy` write files, `\i` reads them), and
/// this text comes from an App's CI. Postgres itself has no such commands:
/// a backslash there is a syntax error.
///
/// The connection pins how SQL text is read ([`MIGRATE_OPTIONS`]: a
/// startup option, which no stored setting overrides), and the script's
/// last statement checks the stored settings didn't move
/// ([`settings_unchanged_sql`]). It runs at most [`MIGRATE_TIME_CAP`] and
/// waits at most [`MIGRATE_LOCK_WAIT`] for any one lock.
fn exec_on_server(db: &str, user: &str, password: &str, script: &str) -> Result<(), OpsError> {
    let port = cluster_of(db)?.port;
    let (cap, lock_wait) = caps();
    std::thread::scope(|s| {
        s.spawn(|| -> Result<(), OpsError> {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| OpsError::Engine(format!("migration runtime: {e}")))?;
            rt.block_on(async {
                let mut cfg = tokio_postgres::Config::new();
                cfg.host("127.0.0.1")
                    .port(port)
                    .user(user)
                    .password(password)
                    .dbname(db)
                    .options(migrate_options(cap, lock_wait))
                    .application_name(&format!("{} migrate", k2_core::brand::CLI_NAME))
                    .connect_timeout(std::time::Duration::from_secs(10));
                let (client, conn) = cfg.connect(tokio_postgres::NoTls).await.map_err(|e| pg_engine(&e))?;
                let driver = tokio::spawn(conn);
                let cancel = client.cancel_token();
                let ran = {
                    let run = async {
                        let before: String = client.query_one(SETTINGS_MD5_SQL, &[]).await.map_err(|e| pg_engine(&e))?.get(0);
                        if before.len() != 32 || !before.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return Err(OpsError::Engine(format!("the database's settings didn't read as an md5: {before:?}")));
                        }
                        let full = format!("{script}\n{}", settings_unchanged_sql(&before));
                        client.batch_execute(&full).await.map_err(|e| pg_engine(&e))
                    };
                    tokio::pin!(run);
                    tokio::select! {
                        r = &mut run => r,
                        () = tokio::time::sleep(cap) => {
                            // Cancel on the server, then take its answer: a
                            // migration that finished just now keeps its Ok.
                            let _ = cancel.cancel_query(tokio_postgres::NoTls).await;
                            match tokio::time::timeout(CANCEL_GRACE, &mut run).await {
                                Ok(Ok(())) => Ok(()),
                                Ok(Err(e)) => Err(OpsError::Engine(format!(
                                    "the migration ran past {} s and was stopped: nothing was applied or recorded\n{}",
                                    cap.as_secs(),
                                    e.hint()
                                ))),
                                Err(_) => Err(OpsError::Engine(format!(
                                    "the migration ran past {} s; the server didn't answer the stop within {} s: read _k2_migrations before running it again",
                                    cap.as_secs(),
                                    CANCEL_GRACE.as_secs()
                                ))),
                            }
                        }
                    }
                };
                drop(client);
                let _ = driver.await;
                ran
            })
        })
        .join()
        .unwrap_or_else(|_| Err(OpsError::Engine("the migration's thread stopped".into())))
    })
}

/// Postgres's own error, as psql would print it (`ERROR:  …`, then its
/// detail and hint).
fn pg_engine(e: &tokio_postgres::Error) -> OpsError {
    match e.as_db_error() {
        Some(d) => {
            let mut m = format!("ERROR:  {}", d.message());
            if let Some(x) = d.detail() {
                m.push_str(&format!("\nDETAIL:  {x}"));
            }
            if let Some(x) = d.hint() {
                m.push_str(&format!("\nHINT:  {x}"));
            }
            OpsError::Engine(m)
        }
        None => OpsError::Engine(format!("database connection: {e}")),
    }
}

/// The script [`migrate_sql`] runs: the migration, then its row in
/// `_k2_migrations` and (an imported Supabase database) in Supabase's
/// ledger, strict, so a reused version fails the whole transaction.
pub(crate) fn migrate_sql_script(body: &str, k2_version: &str, checksum: &str, ledger: Option<(&str, &str)>) -> String {
    let mut s = String::with_capacity(body.len() + 256);
    s.push_str(body);
    s.push_str("\n;\n");
    // K2's ledger rows go where K2 reads them, whatever search_path the
    // migration left.
    s.push_str(PIN_SEARCH_PATH_LOCAL);
    s.push('\n');
    s.push_str(&format!("INSERT INTO public._k2_migrations (version, checksum) VALUES ({}, {});\n", pg_quote_literal(k2_version), pg_quote_literal(checksum)));
    if let Some((version, name)) = ledger {
        s.push_str(&supabase_ledger_sql(version, name, body, false));
        s.push('\n');
    }
    s
}

/// `k2 db migrate --sql - --version V --name N [--db D]`, and an App key's
/// `POST /v1/apps/<id>/db/migrate` (scope `migrate`): one migration as SQL
/// text from CI, run as the database's migrator in one transaction
/// through the migration gate (no CREATE ROLE, no FORCE RLS), recorded in
/// `_k2_migrations` as `<version>_<name>` and, on an imported Supabase
/// database, in `supabase_migrations.schema_migrations` under `version`.
/// The same SQL again is a no-op; other SQL under the same version and
/// name is a checksum mismatch. A failure answers Postgres's error and
/// changes nothing.
pub(crate) fn migrate_sql(ops: &dyn SystemOps, secrets: &dyn SecretStore, row: &DbRow, version: &str, name: &str, sql: &str) -> Result<serde_json::Value, OpsError> {
    require_running()?;
    refuse_if_moving(&row.name)?;
    check_ci_migration(version, name)?;
    if sql.len() > MIGRATE_SQL_MAX {
        return Err(OpsError::Usage(format!("a migration is at most {} MiB of SQL", MIGRATE_SQL_MAX / (1024 * 1024))));
    }
    let body = migration_body(sql)?;
    refuse_user_migration_sql(&body)?;
    refuse_setting_changes(&parse_migration(&body)?)?;
    let (user, pw) = migrator_creds(secrets, row)?;
    ensure_migrations_table(ops, &row.name, &user, &pw)?;
    let k2_version = format!("{version}_{name}");
    let checksum = migration_checksum(sql.as_bytes());
    let applied = load_applied_checksums(ops, &row.name, &user, &pw)?;
    if let Some(prev) = applied.get(&k2_version) {
        if prev == &checksum {
            return Ok(serde_json::json!({ "ok": true, "applied": [], "noop": true, "version": version, "name": name, "db": row.name }));
        }
        return Err(OpsError::ChecksumMismatch(format!("migration {k2_version} already applied with checksum {prev}, this SQL is {checksum} — refuse")));
    }
    let ledger = has_supabase_ledger(ops, &row.name, &user, &pw)?;
    let script = migrate_sql_script(&body, &k2_version, &checksum, ledger.then_some((version, name)));
    exec_on_server(&row.name, &user, &pw, &script)?;
    privilege_sync_for_row(ops, secrets, row)?;
    seal_k2_internal_tables(ops, &cluster_of(&row.name)?, &row.name)?;
    let mut ledgers = vec!["_k2_migrations"];
    if ledger {
        ledgers.push("supabase_migrations.schema_migrations");
    }
    Ok(serde_json::json!({ "ok": true, "applied": [k2_version], "noop": false, "version": version, "name": name, "db": row.name, "ledgers": ledgers }))
}
