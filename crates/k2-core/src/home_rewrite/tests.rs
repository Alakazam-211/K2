//! The stored-path rewrite on temp homes: one row per store item in its
//! old form, a moved workspace beside it, a crash at each journal step
//! with a resume and a rollback, and the k2 brand moving nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};

use super::*;
use crate::home_move::{DaemonLock, FixedHomeNames, MoveEnv, NoMarker};

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("k5-rewrite-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn k5() -> FixedHomeNames {
    FixedHomeNames { moves: true, new: ".k5".into(), old: ".k2".into() }
}

struct Env;
impl MoveEnv for Env {
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String> {
        crate::home_move::lock_daemon_file(home)
    }
    fn free_bytes(&self, _dir: &Path) -> std::io::Result<u64> {
        Ok(u64::MAX)
    }
    fn same_volume(&self, _a: &Path, _b: &Path) -> std::io::Result<bool> {
        Ok(true)
    }
}

struct CrashAt(Step);
impl Checkpoint for CrashAt {
    fn at(&self, step: &Step) -> Result<(), RewriteError> {
        if *step == self.0 {
            Err(RewriteError::Crashed(step.clone()))
        } else {
            Ok(())
        }
    }
}

static N: AtomicI64 = AtomicI64::new(1);

/// Insert a row setting `set`, every other required column a dummy
/// (CHECK constraints are off for the fixture). Returns its rowid.
fn insert(conn: &Connection, table: &str, set: &[(&str, Value)]) -> i64 {
    let cols: Vec<(String, String, bool, bool)> = conn
        .prepare(&format!("SELECT name, type, \"notnull\", dflt_value IS NULL FROM pragma_table_info('{table}')"))
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get::<_, i64>(3)? != 0)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(!cols.is_empty(), "no table {table}");
    let mut names = Vec::new();
    let mut vals = Vec::new();
    for (name, ty, notnull, nodefault) in cols {
        if let Some((_, v)) = set.iter().find(|(c, _)| *c == name) {
            names.push(name);
            vals.push(v.clone());
        } else if let Some(v) = valid(table, &name) {
            names.push(name);
            vals.push(v);
        } else if notnull && nodefault {
            let n = N.fetch_add(1, Ordering::Relaxed);
            names.push(name);
            vals.push(if ty.to_uppercase().contains("INT") { Value::Integer(n) } else { Value::Text(format!("d{n}")) });
        }
    }
    for (c, _) in set {
        assert!(names.iter().any(|n| n == c), "{table} has no column {c}");
    }
    let q = vec!["?"; names.len()].join(", ");
    let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    conn.execute(&format!("INSERT INTO \"{table}\" ({}) VALUES ({q})", quoted.join(", ")), params_from_iter(vals.iter()))
        .unwrap_or_else(|e| panic!("{table}: {e}"));
    conn.last_insert_rowid()
}

/// Values the tables' CHECK constraints accept (the rewrite's UPDATE checks
/// the whole row, so the fixture's rows must be valid ones).
fn valid(table: &str, col: &str) -> Option<Value> {
    let v = |s: &str| Some(Value::Text(s.to_string()));
    match (table, col) {
        ("published_services", "expose") => v("local"),
        ("published_services", "desired") => v("stopped"),
        ("git_review_notes", "side") => v("new"),
        ("git_review_notes", "start_line" | "end_line") => Some(Value::Integer(1)),
        ("host_session_spawn_queue", "kind") => v("cold"),
        ("host_session_spawn_queue", "status") => v("queued"),
        ("agent_instance_members", "status") => v("live"),
        ("hire_settings" | "sew_server", "id") => Some(Value::Integer(1)),
        ("sew_server", "status") => v("running"),
        ("app_handovers", "state") => v("offered"),
        ("deploy_audit", "subject_kind") => v("app"),
        _ => None,
    }
}

fn t(s: &str) -> Value {
    Value::Text(s.to_string())
}

/// One fixture value: where it is, what it was, what it must become.
#[derive(Debug, Clone)]
struct Row {
    store: &'static str,
    table: &'static str,
    column: &'static str,
    rowid: i64,
    old: String,
    new: String,
}

const P: &str = "proj-moved";
const C: &str = "conv-1";

/// A K2 home under `user`, every store with old-form rows, and a
/// workspace at `<user>/ws` whose `.k2` has moved to `.k5` (as row I5
/// leaves it). Returns the rows and their expected new forms.
fn fixture(user: &Path) -> Vec<Row> {
    let h = user.to_string_lossy().into_owned();
    let home = user.join(".k2");
    std::fs::create_dir_all(&home).unwrap();
    let ws = user.join("ws");
    std::fs::create_dir_all(ws.join(".k5/wiki")).unwrap();
    std::os::unix::fs::symlink(ws.join(".k5"), ws.join(".k2")).unwrap();
    let w = ws.to_string_lossy().into_owned();
    let mut rows = Vec::new();

    // k2.db, through the real migrations.
    let conn = Connection::open(home.join("k2.db")).unwrap();
    crate::db::run_migrations(&conn).expect("migrations");
    // The runner leaves foreign keys on; the fixture's rows name parents
    // it never makes, and dummies don't meet CHECKs (the rewrite needs
    // neither: it changes one path column of rows that exist).
    conn.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON;").unwrap();
    insert(&conn, "projects", &[("id", t(P)), ("path", t(&w))]);
    insert(&conn, "feedback", &[("id", t("fb-1")), ("project_id", t(P))]);
    insert(&conn, "overlay_conversations", &[("conversation_id", t(C)), ("project_id", t(P)), ("kind", t("thread"))]);
    let mut add = |table: &'static str, column: &'static str, extra: &[(&str, Value)], old: String, new: String| {
        let mut set: Vec<(&str, Value)> = extra.to_vec();
        set.push((column, t(&old)));
        let rowid = insert(&conn, table, &set);
        rows.push(Row { store: "k2.db", table, column, rowid, old, new });
    };
    let by_p = [("project_id", t(P))];
    for it in sqlite::MAIN {
        if it.table == "sew_server" {
            continue; // one row only (id = 1): below
        }
        let (old, new) = match it.form {
            sqlite::Form::Abs => (format!("{h}/.k2/data/{}-{}", it.table, it.column), format!("{h}/.k5/data/{}-{}", it.table, it.column)),
            sqlite::Form::AbsOrRel => (format!(".k2/heartbeats/{}/WAKEUP.md", it.table), format!(".k5/heartbeats/{}/WAKEUP.md", it.table)),
            _ => continue,
        };
        let extra: &[(&str, Value)] = match it.project {
            Some("t.project_id") => &by_p,
            Some("t.workspace_id") => &[("workspace_id", t(P))],
            _ => &[],
        };
        add(it.table, it.column, extra, old, new);
    }
    // Old absolute rows of a relative column, the old home's other name,
    // a moved workspace's absolute path (a key column), near-misses.
    add("workspace_heartbeats", "wakeup_path", &by_p, format!("{w}/.k2/heartbeats/abs/WAKEUP.md"), format!("{w}/.k5/heartbeats/abs/WAKEUP.md"));
    add("job_runs", "log_path", &[], format!("{h}/.k2so/jobs/a.log"), format!("{h}/.k5/jobs/a.log"));
    add("workspace_resources", "file_path", &[], format!("{w}/.k2/notes/a.md"), format!("{w}/.k5/notes/a.md"));
    add("job_runs", "log_path", &[], format!("{h}/.k2x/a.log"), format!("{h}/.k2x/a.log"));
    add("workspace_resources", "file_path", &[], format!("{w}/.k2-old/a.md"), format!("{w}/.k2-old/a.md"));
    // A relative row of a workspace that did not move stays.
    add("project_context_layers", "path", &[("project_id", t("proj-still"))], ".k2/wiki/_Index.md".into(), ".k2/wiki/_Index.md".into());
    // JSON: only the named keys change, every other byte kept.
    add(
        "feedback_comments",
        "attachments_json",
        &[("feedback_id", t("fb-1"))],
        r#"[{"kind":"file","path":".k2/reports/a.html","name":"a.html"}]"#.into(),
        r#"[{"kind":"file","path":".k5/reports/a.html","name":"a.html"}]"#.into(),
    );
    add(
        "workspace_layouts",
        "layout_json",
        &by_p,
        format!(r#"{{"panes":[{{"kind":"file","filePath":"{w}/.k2/wiki/X.md","note":"{w}/.k2/keep"}}], "cwd":"{w}"}}"#),
        format!(r#"{{"panes":[{{"kind":"file","filePath":"{w}/.k5/wiki/X.md","note":"{w}/.k2/keep"}}], "cwd":"{w}"}}"#),
    );
    add(
        "project_group_dashboards",
        "layout_json",
        &[],
        format!(r#"{{"htmlDoc":{{"filePath":"{w}/.k2/reports/r.html"}},"z":2}}"#),
        format!(r#"{{"htmlDoc":{{"filePath":"{w}/.k5/reports/r.html"}},"z":2}}"#),
    );
    add(
        "app_handovers",
        "journal_json",
        &[],
        format!(r#"{{"folderPath":"{h}/.k2/apps/a1","x":1}}"#),
        format!(r#"{{"folderPath":"{h}/.k5/apps/a1","x":1}}"#),
    );
    let (mirror, ship) = (format!("{h}/.k2/sew/mirror"), format!("{h}/.k2/sew/ship"));
    let sew = insert(&conn, "sew_server", &[("mirror_path", t(&mirror)), ("ship_path", t(&ship))]);
    for (column, old) in [("mirror_path", mirror), ("ship_path", ship)] {
        rows.push(Row { store: "k2.db", table: "sew_server", column, rowid: sew, new: old.replace("/.k2/", "/.k5/"), old });
    }
    // deploy_audit is hash-chained: never rewritten.
    let audit = insert(&conn, "deploy_audit", &[("payload_json", t(&format!(r#"{{"folder":"{h}/.k2/apps/a1"}}"#)))]);
    rows.push(Row {
        store: "k2.db",
        table: "deploy_audit",
        column: "payload_json",
        rowid: audit,
        old: format!(r#"{{"folder":"{h}/.k2/apps/a1"}}"#),
        new: format!(r#"{{"folder":"{h}/.k2/apps/a1"}}"#),
    });
    drop(conn);

    // usage/tokens.sqlite.
    std::fs::create_dir_all(home.join("usage")).unwrap();
    let tok = Connection::open(home.join("usage/tokens.sqlite")).unwrap();
    tok.execute_batch(
        "CREATE TABLE turns (turn_key TEXT PRIMARY KEY, workspace_path TEXT NOT NULL DEFAULT '', harness TEXT NOT NULL);
         CREATE TABLE scanned_files (path TEXT PRIMARY KEY, size INTEGER NOT NULL, carry TEXT NOT NULL DEFAULT '{}');",
    )
    .unwrap();
    let codex = format!("codex:{h}/.k2/llm-accounts/codex/1/s.jsonl@42");
    let id = insert(&tok, "turns", &[("turn_key", t(&codex)), ("workspace_path", t(&format!("{h}/.k2/sidecars/x"))), ("harness", t("codex"))]);
    rows.push(Row { store: "usage/tokens.sqlite", table: "turns", column: "turn_key", rowid: id, old: codex.clone(), new: codex.replace("/.k2/", "/.k5/") });
    rows.push(Row {
        store: "usage/tokens.sqlite",
        table: "turns",
        column: "workspace_path",
        rowid: id,
        old: format!("{h}/.k2/sidecars/x"),
        new: format!("{h}/.k5/sidecars/x"),
    });
    let sf = format!("{h}/.k2/llm-accounts/claude/1/projects/a.jsonl");
    let carry = format!(r#"{{"cwd":"{h}/.k2/llm-accounts/claude/1","n":3}}"#);
    let id = insert(&tok, "scanned_files", &[("path", t(&sf)), ("size", Value::Integer(1)), ("carry", t(&carry))]);
    rows.push(Row { store: "usage/tokens.sqlite", table: "scanned_files", column: "path", rowid: id, old: sf.clone(), new: sf.replace("/.k2/", "/.k5/") });
    rows.push(Row { store: "usage/tokens.sqlite", table: "scanned_files", column: "carry", rowid: id, old: carry.clone(), new: carry.replace("/.k2/", "/.k5/") });
    drop(tok);

    // skin.db: a room's folders.
    let skin = Connection::open(home.join("skin.db")).unwrap();
    skin.execute_batch("CREATE TABLE roles (id TEXT PRIMARY KEY, name TEXT NOT NULL, room_paths TEXT);").unwrap();
    let rp = format!(r#"{{"{P}":{{"read":[".k2/wiki","src"],"uploadDir":".k2/inbox"}},"other":{{"read":[".k2/wiki"]}}}}"#);
    let rp_new = format!(r#"{{"{P}":{{"read":[".k5/wiki","src"],"uploadDir":".k5/inbox"}},"other":{{"read":[".k2/wiki"]}}}}"#);
    let id = insert(&skin, "roles", &[("id", t("r1")), ("name", t("guest")), ("room_paths", t(&rp))]);
    rows.push(Row { store: "skin.db", table: "roles", column: "room_paths", rowid: id, old: rp, new: rp_new });
    drop(skin);

    // k2-threads.redb: a Thread post with an attachment.
    let db = redb::Database::create(home.join("k2-threads.redb")).unwrap();
    let body = r#"{"id":"d1","kind":"post","from":"x","createdAt":1,"attachments":[{"kind":"file","path":".k2/wiki/a.md","name":"a.md","size":1,"mime":"text/markdown","modifiedAt":1}]}"#;
    let w_ = db.begin_write().unwrap();
    {
        let mut docs = w_.open_table(THREADS_DOCS).unwrap();
        docs.insert("d1", body.as_bytes()).unwrap();
        let mut th = w_.open_table(THREADS_THREAD).unwrap();
        th.insert(format!("{C}/{:020}", 1).as_str(), "d1").unwrap();
    }
    w_.commit().unwrap();
    rows.push(Row { store: "k2-threads.redb", table: "docs", column: "body", rowid: 0, old: body.into(), new: body.replace(".k2/wiki", ".k5/wiki") });
    rows
}

const THREADS_DOCS: redb::TableDefinition<&str, &[u8]> = redb::TableDefinition::new("docs");
const THREADS_THREAD: redb::TableDefinition<&str, &str> = redb::TableDefinition::new("thread");

/// Each fixture value as it is now, in `home`.
fn current(home: &Path, rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            if r.store == "k2-threads.redb" {
                let db = redb::Database::open(home.join(r.store)).unwrap();
                let rt = db.begin_read().unwrap();
                let docs = rt.open_table(THREADS_DOCS).unwrap();
                let v = docs.get("d1").unwrap().unwrap();
                String::from_utf8(v.value().to_vec()).unwrap()
            } else {
                let conn = Connection::open(home.join(r.store)).unwrap();
                conn.query_row(&format!("SELECT \"{}\" FROM \"{}\" WHERE rowid = ?1", r.column, r.table), [r.rowid], |x| x.get(0))
                    .unwrap_or_else(|e| panic!("{} {}.{}: {e}", r.store, r.table, r.column))
            }
        })
        .collect()
}

fn olds(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|r| r.old.clone()).collect()
}

fn news(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|r| r.new.clone()).collect()
}

fn assert_values(home: &Path, rows: &[Row], want: &[String], why: &str) {
    let got = current(home, rows);
    for ((r, g), w) in rows.iter().zip(&got).zip(want) {
        assert_eq!(g, w, "{why}: {} {}.{}", r.store, r.table, r.column);
    }
}

fn boot(user: &Path, cp: &dyn Checkpoint) -> Result<BootMove, String> {
    at_boot_in(user, &k5(), &Env, "K5 test", &Boot { extra: &[], before_rewrite: &|_| {}, cp })
}

/// Every column of the main list is a real column of today's schema (a
/// rename in a migration would otherwise skip it silently).
#[test]
fn every_main_item_is_a_column_of_the_migrated_schema() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::run_migrations(&conn).unwrap();
    for it in sqlite::MAIN {
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2", [it.table, it.column], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "{}.{} is not in the schema", it.table, it.column);
        assert!(!sqlite::NEVER.contains(&it.table));
    }
    assert_eq!(sqlite::MAIN.len() + sqlite::TOKENS.len() + sqlite::SKIN.len(), 35, "the column list changed: update the survey's count");
    // A key column changes after the table's other columns (changes find
    // their row by the key as planned).
    for list in [sqlite::MAIN, sqlite::TOKENS, sqlite::SKIN] {
        let keys = [("turns", "turn_key"), ("scanned_files", "path"), ("workspace_resources", "file_path"), ("folder_trust", "scope")];
        for (i, it) in list.iter().enumerate() {
            if keys.contains(&(it.table, it.column)) {
                assert!(list[i + 1..].iter().all(|later| later.table != it.table), "{}.{} is a key: list it last", it.table, it.column);
            }
        }
    }
}

#[test]
fn the_move_rewrites_every_item_once_and_a_second_run_changes_nothing() {
    let user = tmp("all");
    let rows = fixture(&user);
    let BootMove::Moved { home, report } = boot(&user, &NoCrash).expect("boot") else { panic!("moved") };
    assert_eq!(home, user.join(".k5"));
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_values(&home, &rows, &news(&rows), "after the move");
    let changed = rows.iter().filter(|r| r.old != r.new).count();
    assert_eq!(report.total_changed(), changed, "{report:?}");
    let phase = || crate::home_move::read_record(&home).unwrap().unwrap().phase;
    assert_eq!(phase(), crate::home_move::Phase::Rewritten, "the marker waits for ready");
    assert!(crate::home_move::finish_after_ready_at(&home, &NoMarker).unwrap());
    assert_eq!(phase(), crate::home_move::Phase::Done);
    // The next boot's straggler pass finds nothing.
    let BootMove::AlreadyMoved { report: Some(again), .. } = boot(&user, &NoCrash).unwrap() else { panic!("again") };
    assert_eq!(again.total_changed(), 0, "{again:?}");
    assert_values(&home, &rows, &news(&rows), "after a second run");
    // A row written later through an old path is caught at the next boot.
    let conn = Connection::open(home.join("k2.db")).unwrap();
    let late = format!("{}/.k2/jobs/late.log", user.display());
    conn.execute("UPDATE job_runs SET log_path = ?1 WHERE rowid = ?2", rusqlite::params![late, rows[0].rowid]).unwrap();
    drop(conn);
    let BootMove::AlreadyMoved { report: Some(r), .. } = boot(&user, &NoCrash).unwrap() else { panic!("stragglers") };
    assert_eq!(r.total_changed(), 1);
    std::fs::remove_dir_all(&user).unwrap();
}

#[test]
fn rollback_restores_every_old_value_and_the_folder() {
    let user = tmp("back");
    let rows = fixture(&user);
    boot(&user, &NoCrash).unwrap();
    let (report, back) = rollback_home_move(&user, &k5(), &Env, &[], &NoMarker).expect("rollback");
    assert!(report.failed.is_empty());
    assert_eq!(back.home, user.join(".k2"));
    assert!(std::fs::symlink_metadata(user.join(".k5")).is_err());
    assert_values(&user.join(".k2"), &rows, &olds(&rows), "after the rollback");
    std::fs::remove_dir_all(&user).unwrap();
}

/// K2 0.46.20's Move back (Q19): after a real move, the rows naming
/// `~/.k5` are counted without changing anything; the journal's rollback
/// puts them back, and then none are left. With the journal lost, the
/// count still finds them (Move back refuses and points to K5).
#[test]
fn q19_rows_under_the_moved_home_are_counted_and_the_rollback_clears_them() {
    let user = tmp("count");
    let rows = fixture(&user);
    let before_move = rows_under(&user.join(".k2"), &user, ".k5", ".k2").unwrap();
    assert_eq!(before_move, 0, "no row names ~/.k5 before the move");
    boot(&user, &NoCrash).unwrap();
    let home = user.join(".k5");
    // The home's own rows (the moved workspace's rows name ws/.k5, not
    // ~/.k5).
    let moved = rows_under(&home, &user, ".k5", ".k2").unwrap();
    assert!(moved > 0, "{moved}");
    assert_values(&home, &rows, &news(&rows), "counting changes nothing");
    // The journal lost: the rows are still found.
    let j = journal::path(&home);
    let aside = j.with_extension("aside");
    std::fs::rename(&j, &aside).unwrap();
    assert_eq!(rows_under(&home, &user, ".k5", ".k2").unwrap(), moved);
    std::fs::rename(&aside, &j).unwrap();
    // The rollback, then nothing left.
    let report = rollback(&home, &[]).unwrap();
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(rows_under(&home, &user, ".k5", ".k2").unwrap(), 0);
    assert_values(&home, &rows, &olds(&rows), "after the rollback");
    std::fs::remove_dir_all(&user).unwrap();
}

/// A value changed since the rewrite is not put back (only the
/// rewrite's own values are).
#[test]
fn rollback_skips_a_value_changed_since() {
    let user = tmp("since");
    let rows = fixture(&user);
    boot(&user, &NoCrash).unwrap();
    let home = user.join(".k5");
    let conn = Connection::open(home.join("k2.db")).unwrap();
    conn.execute("UPDATE job_runs SET log_path = 'changed' WHERE rowid = ?1", [rows[0].rowid]).unwrap();
    drop(conn);
    let report = rollback(&home, &[]).unwrap();
    assert_eq!(report.undone["k2.db"].skipped, 1, "{report:?}");
    let mut want = olds(&rows);
    want[0] = "changed".into();
    assert_values(&home, &rows, &want, "after the rollback");
    std::fs::remove_dir_all(&user).unwrap();
}

fn steps() -> Vec<Step> {
    let mut v = Vec::new();
    for s in ["k2.db", "usage/tokens.sqlite", "skin.db", "k2-threads.redb"] {
        v.push(Step::Journaled(s.into()));
        v.push(Step::Applied(s.into()));
        v.push(Step::Committed(s.into()));
    }
    v.push(Step::Done);
    v
}

/// A crash at each journal step; the next boot resumes and every value
/// ends in its new form.
#[test]
fn a_crash_at_each_journal_step_resumes_at_the_next_boot() {
    for step in steps() {
        let user = tmp("crash-resume");
        let rows = fixture(&user);
        let err = boot(&user, &CrashAt(step.clone())).expect_err("crashes");
        assert!(err.contains("stopped at"), "{step:?}: {err}");
        // The Steward's S2: the error says the home has moved (the daemon's
        // log line is the error's text), never "nothing is half-moved".
        assert!(err.contains("the home moved to") && err.contains("the next start finishes it"), "{step:?}: {err}");
        let rec = crate::home_move::read_record(&user.join(".k5")).unwrap().unwrap();
        assert_eq!(rec.phase, crate::home_move::Phase::Linked, "{step:?}: the move waits for its rewrite");
        let BootMove::Moved { home, report } = boot(&user, &NoCrash).unwrap() else { panic!("{step:?}: resumed") };
        assert!(report.failed.is_empty(), "{step:?}");
        assert_values(&home, &rows, &news(&rows), &format!("{step:?}: resumed"));
        std::fs::remove_dir_all(&user).unwrap();
    }
}

/// A crash at each journal step, then a rollback: every value and the
/// folder are as before the move.
#[test]
fn a_crash_at_each_journal_step_rolls_back() {
    for step in steps() {
        let user = tmp("crash-back");
        let rows = fixture(&user);
        boot(&user, &CrashAt(step.clone())).expect_err("crashes");
        rollback_home_move(&user, &k5(), &Env, &[], &NoMarker).unwrap_or_else(|e| panic!("{step:?}: {e}"));
        assert!(std::fs::symlink_metadata(user.join(".k5")).is_err(), "{step:?}");
        assert_values(&user.join(".k2"), &rows, &olds(&rows), &format!("{step:?}: rolled back"));
        std::fs::remove_dir_all(&user).unwrap();
    }
}

/// With brand k2, nothing moves and no value changes.
#[test]
fn with_brand_k2_nothing_moves_or_changes() {
    let user = tmp("k2");
    let rows = fixture(&user);
    let k2 = FixedHomeNames { moves: false, new: ".k5".into(), old: ".k2".into() };
    let r = at_boot_in(&user, &k2, &Env, "K2 test", &Boot { extra: &[], before_rewrite: &|_| panic!("never under k2"), cp: &NoCrash })
        .unwrap();
    assert!(matches!(r, BootMove::NotThisBuild), "{r:?}");
    assert!(std::fs::symlink_metadata(user.join(".k5")).is_err());
    assert!(std::fs::symlink_metadata(user.join(".k2")).unwrap().is_dir());
    assert!(!crate::home_move::move_dir(&user.join(".k2")).exists(), "no journal");
    assert_values(&user.join(".k2"), &rows, &olds(&rows), "brand k2");
    // And the build's own brand answer: only k5 moves.
    let brand = crate::home_move::BrandHomeNames;
    assert_eq!(crate::home_move::HomeNames::moves_home(&brand), crate::brand::BRAND_ID == "k5");
    std::fs::remove_dir_all(&user).unwrap();
}

/// A refused move (a daemon on the home) changes no value either.
#[test]
fn a_refused_move_changes_nothing() {
    let user = tmp("refused");
    let rows = fixture(&user);
    let held = crate::home_move::lock_daemon_file(&user.join(".k2")).unwrap();
    assert!(matches!(boot(&user, &NoCrash).unwrap(), BootMove::Refused(_)));
    drop(held);
    assert_values(&user.join(".k2"), &rows, &olds(&rows), "refused");
    std::fs::remove_dir_all(&user).unwrap();
}

#[test]
fn the_rule_matches_old_prefixes_only() {
    let ws = MovedWorkspace { project_id: "p".into(), root: "/w".into(), old_names: vec![".k2".into()], new_name: ".k5".into() };
    let r = Rule::new(vec![("/u/.k2".into(), "/u/.k5".into()), ("/u/.k2so".into(), "/u/.k5".into())], vec![ws]);
    let cases: BTreeMap<&str, Option<&str>> = [
        ("/u/.k2", Some("/u/.k5")),
        ("/u/.k2/a", Some("/u/.k5/a")),
        ("/u/.k2so/a", Some("/u/.k5/a")),
        ("/u/.k2x/a", None),
        ("/u/.k5/a", None),
        ("/w/.k2/wiki/a.md", Some("/w/.k5/wiki/a.md")),
        ("/w/.k2-old", None),
        ("/ww/.k2/a", None),
    ]
    .into_iter()
    .collect();
    for (v, want) in cases {
        assert_eq!(r.abs(v).as_deref(), want, "{v}");
    }
    assert_eq!(r.rel(Some("p"), ".k2/wiki/a").as_deref(), Some(".k5/wiki/a"));
    assert_eq!(r.rel(Some("p"), ".k2").as_deref(), Some(".k5"));
    assert_eq!(r.rel(Some("p"), ".k2x/a"), None);
    assert_eq!(r.rel(Some("other"), ".k2/wiki/a"), None, "a workspace that didn't move");
    assert_eq!(r.rel(None, ".k2/wiki/a"), None);
    let home = Rule::for_home(Path::new("/u"), ".k2", ".k5", Vec::new());
    assert_eq!(home.abs("/u/.k2so/x").as_deref(), Some("/u/.k5/x"));
    assert_eq!(home.needles(), vec![".k2so".to_string(), ".k2".to_string()]);
}

#[test]
fn a_torn_last_journal_line_is_dropped_and_a_bad_middle_line_is_an_error() {
    let home = tmp("journal");
    let mut j = Journal::open(&home).unwrap();
    j.append(&[Line::Done { run: "a".into() }]).unwrap();
    drop(j);
    let p = journal::path(&home);
    let mut text = std::fs::read_to_string(&p).unwrap();
    text.push_str("{\"t\":\"do");
    std::fs::write(&p, &text).unwrap();
    assert_eq!(journal::read_all(&home).unwrap(), vec![Line::Done { run: "a".into() }]);
    text.push_str("\n{\"t\":\"done\",\"run\":\"b\"}\n");
    std::fs::write(&p, &text).unwrap();
    assert!(journal::read_all(&home).is_err());
    std::fs::remove_dir_all(&home).unwrap();
}

/// A workspace the workspace move (row I5) moved is found by its link, or
/// by its journal (`.k5/moved-from-k2.json`) once the link is gone; one
/// that never moved is not.
#[test]
fn moved_workspaces_come_from_the_link_or_the_move_journal() {
    let user = tmp("ws-journal");
    let db = user.join("k2.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE projects (id TEXT PRIMARY KEY, path TEXT NOT NULL);").unwrap();
    let mk = |name: &str| {
        let root = user.join(name);
        std::fs::create_dir_all(&root).unwrap();
        conn.execute("INSERT INTO projects (id, path) VALUES (?1, ?2)", rusqlite::params![name, root.to_string_lossy()]).unwrap();
        root
    };
    let linked = mk("linked");
    std::fs::create_dir_all(linked.join(".k5")).unwrap();
    std::os::unix::fs::symlink(linked.join(".k5"), linked.join(".k2")).unwrap();
    let unlinked = mk("unlinked");
    std::fs::create_dir_all(unlinked.join(".k5")).unwrap();
    std::fs::write(unlinked.join(".k5/moved-from-k2.json"), br#"{"marker":"k5-workspace-move","v":1,"movedFrom":".k2","movedTo":".k5"}"#).unwrap();
    let still = mk("still");
    std::fs::create_dir_all(still.join(".k2")).unwrap();
    drop(conn);
    let mut got: Vec<(String, Vec<String>)> =
        moved_workspaces(&db, ".k5").unwrap().into_iter().map(|w| (w.project_id, w.old_names)).collect();
    got.sort();
    assert_eq!(got, vec![("linked".to_string(), vec![".k2".to_string()]), ("unlinked".to_string(), vec![".k2".to_string()])]);
    std::fs::remove_dir_all(&user).unwrap();
}

/// The step between the move and the rewrite (the workspace move) runs
/// once the home has moved, and a workspace it moves is rewritten in the
/// same pass.
#[test]
fn the_workspace_move_hook_runs_between_the_move_and_the_rewrite() {
    let user = tmp("hook");
    let rows = fixture(&user);
    // Undo the fixture's workspace move: the hook does it.
    let ws = user.join("ws");
    std::fs::remove_file(ws.join(".k2")).unwrap();
    std::fs::rename(ws.join(".k5"), ws.join(".k2")).unwrap();
    let ran = std::cell::Cell::new(0);
    let hook = |home: &Path| {
        assert!(home.ends_with(".k5") && home.join("k2.db").is_file(), "the home has moved first");
        std::fs::rename(ws.join(".k2"), ws.join(".k5")).unwrap();
        std::os::unix::fs::symlink(ws.join(".k5"), ws.join(".k2")).unwrap();
        ran.set(ran.get() + 1);
    };
    let r = at_boot_in(&user, &k5(), &Env, "K5 test", &Boot { extra: &[], before_rewrite: &hook, cp: &NoCrash }).unwrap();
    let BootMove::Moved { home, .. } = r else { panic!("{r:?}") };
    assert_eq!(ran.get(), 1);
    assert_values(&home, &rows, &news(&rows), "the workspace moved by the hook is rewritten");
    std::fs::remove_dir_all(&user).unwrap();
}

// The move lock (the Steward's shape A, 12-02): K5's undo when the folder
// can't be renamed back.

/// The real machine, except every folder rename fails (as an open file
/// inside the folder makes it fail on Windows).
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
struct StuckEnv;
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
impl MoveEnv for StuckEnv {
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String> {
        crate::home_move::lock_daemon_file(home)
    }
    fn free_bytes(&self, _dir: &Path) -> std::io::Result<u64> {
        Ok(u64::MAX)
    }
    fn same_volume(&self, _a: &Path, _b: &Path) -> std::io::Result<bool> {
        Ok(true)
    }
    fn rename_dir(&self, _from: &Path, _to: &Path) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    }
}

/// The marker as a file in the home (L3's `takeover.json`).
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
struct FileMarker;
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
impl crate::home_move::HomeMarker for FileMarker {
    fn write_moved(&self, real_home: &Path, _record: &crate::home_move::MoveRecord) -> std::io::Result<()> {
        std::fs::write(real_home.join(crate::takeover_marker::MARKER_FILE), b"{}")
    }
    fn remove(&self, real_home: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(real_home.join(crate::takeover_marker::MARKER_FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
#[test]
fn an_undo_whose_folder_cant_move_puts_the_link_and_marker_back_and_k5_rewrites_again() {
    let user = tmp("undo-stuck");
    let rows = fixture(&user);
    boot(&user, &NoCrash).unwrap();
    let marker = user.join(".k5").join(crate::takeover_marker::MARKER_FILE);
    std::fs::write(&marker, b"{\"m\":1}").unwrap();
    let err = rollback_home_move(&user, &k5(), &StuckEnv, &[], &FileMarker).expect_err("the folder can't move");
    assert!(err.contains("the marker is back") && err.contains("links to"), "{err}");
    assert!(std::fs::symlink_metadata(user.join(".k2")).unwrap().file_type().is_symlink(), "~/.k2 links to ~/.k5 again");
    assert_eq!(std::fs::read(&marker).unwrap(), b"{\"m\":1}");
    // The stored paths stay rolled back; through the link they reach the
    // same files. K5's next boot rewrites them again (stragglers).
    assert_values(&user.join(".k2"), &rows, &olds(&rows), "rolled back, read through the link");
    let BootMove::AlreadyMoved { report: Some(_), .. } = boot(&user, &NoCrash).unwrap() else { panic!("the straggler pass runs") };
    assert_values(&user.join(".k5"), &rows, &news(&rows), "rewritten again at K5's next boot");
    std::fs::remove_dir_all(&user).unwrap();
}
