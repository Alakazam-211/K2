//! The answer record's store (prd-permission-card-tiers-v1 §7, §11.3:
//! T-AUD-3, 4, 5, 9, 10; the unanchored count and a cut
//! below the last anchor).

use super::*;
use parking_lot::Mutex;

fn mem() -> Connection {
    let conn = Connection::open(":memory:").expect("open");
    crate::db::run_migrations(&conn).expect("migrate");
    conn
}

/// A test vault: anchors kept in memory; `locked` refuses writes and reads;
/// `broken` is a vault whose own audit log fails its header check.
#[derive(Default)]
struct TestVault {
    anchors: Mutex<Vec<(i64, String)>>,
    locked: std::sync::atomic::AtomicBool,
    broken: std::sync::atomic::AtomicBool,
}

impl AnchorSink for TestVault {
    fn write(&self, seq: i64, hash: &str) -> Result<(), String> {
        if self.locked.load(Ordering::SeqCst) {
            return Err("vault locked".into());
        }
        self.anchors.lock().push((seq, hash.to_string()));
        Ok(())
    }
    fn read(&self) -> AnchorRead {
        if self.locked.load(Ordering::SeqCst) {
            return AnchorRead::Unavailable;
        }
        if self.broken.load(Ordering::SeqCst) {
            return AnchorRead::Broken;
        }
        AnchorRead::Anchors(self.anchors.lock().clone())
    }
}

/// A temp home and the test vault as the anchor sink. The sink guard is
/// first, so it puts back the sink it found before the home goes.
struct Fixture {
    _sink: AnchorSinkGuard,
    _home: crate::test_env::TempHome,
    vault: Arc<TestVault>,
}

fn fixture() -> Fixture {
    let home = crate::test_env::TempHome::new();
    let vault = Arc::new(TestVault::default());
    let sink = AnchorSinkGuard::set(Some(vault.clone() as Arc<dyn AnchorSink>));
    Fixture { _sink: sink, _home: home, vault }
}

/// A fixed, fully filled row (the golden's input).
pub(crate) fn sample(i: i64) -> NewRow {
    NewRow {
        event: event::ANSWERED.into(),
        at: 1_790_000_000 + i,
        tier: "admin".into(),
        kind: "permission".into(),
        action: Some("compute.use".into()),
        card_id: Some(format!("doc-{i}")),
        request_id: Some(format!("pr_{i}")),
        batch_id: None,
        conversation_id: Some("conv-1".into()),
        asked_by_kind: "agent".into(),
        asked_by_workspace_id: Some("ws-1".into()),
        asked_by_session_id: Some("sess-1".into()),
        on_behalf_of: Some("owner".into()),
        on_behalf_of_source: "owner_default".into(),
        target_workspace_id: None,
        asked_for_kind: Some("owner".into()),
        asked_for_id: Some("owner".into()),
        approver_kind: "owner_token".into(),
        approver_id: "owner".into(),
        approver_name: None,
        approver_role: Some("owner".into()),
        auth_method: "owner_token".into(),
        proof: "click".into(),
        key_id: None,
        alg: None,
        surface: "desktop".into(),
        surface_source: "claimed".into(),
        place: "thread".into(),
        ingress: Some("loopback".into()),
        decision: "approved".into(),
        answer_index: Some(0),
        answer_sha256: Some(sha256_hex(b"Allow")),
        shown_sha256: sha256_hex(b"shown"),
        shown_confirmed: 1,
        params_sha256: Some(sha256_hex(b"params")),
        scope_kind: "workspace".into(),
        scope_ref: Some("ws-1".into()),
        grant: "once".into(),
        expires_at: None,
        outcome: "applied".into(),
        revokes_row_id: None,
        revoked_at: None,
        revoked_by: None,
        revoke_via: None,
        client_version: Some("0.0.0-test".into()),
        session_minted_by: None,
        card_origin: Some("agent".into()),
    }
}

/// T-AUD-9: the schema contract. Column names, order, types and
/// nullability are pinned against the table, and the canonical bytes of a
/// fixed row against a golden hash, so a silent change fails CI.
#[test]
fn t_aud_9_the_schema_contract_is_pinned() {
    let conn = mem();
    let mut st = conn.prepare("SELECT name, type, \"notnull\" FROM pragma_table_info('card_answers') ORDER BY cid").unwrap();
    let got: Vec<(String, String, bool)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? == 0))).unwrap().map(|r| r.unwrap()).collect();
    let want: Vec<(String, String, bool)> = COLUMNS.iter().map(|(n, t, null)| (n.to_string(), t.to_string(), *null)).collect();
    // `seq` is an INTEGER PRIMARY KEY: SQLite reports it nullable.
    let got: Vec<_> = got.into_iter().map(|(n, t, null)| if n == "seq" { (n, t, false) } else { (n, t, null) }).collect();
    assert_eq!(got, want, "card_answers columns drifted from the k2.cards.answers schema 1 contract");
    let canon = canonical(SCHEMA, "ca_01JGOLDEN0000000000000000", &sample(1));
    assert_eq!(
        chain(GENESIS, &canon),
        "33bfc88a7493aa8950feb11e57fcc6a7ba6f3d6469bcbba6bf35976f5babefad",
        "the canonical bytes of schema 1 changed: {canon}"
    );
}

/// T-AUD-3: UPDATE and DELETE raise; and no daemon source issues either
/// against the table (grep over both crates' sources).
#[test]
fn t_aud_3_the_table_is_append_only() {
    let _f = fixture();
    let conn = mem();
    let r = append(&conn, &sample(1)).expect("append");
    let up = conn.execute("UPDATE card_answers SET decision = 'denied' WHERE seq = ?1", [r.seq]);
    assert!(up.unwrap_err().to_string().contains("append-only"));
    let del = conn.execute("DELETE FROM card_answers WHERE seq = ?1", [r.seq]);
    assert!(del.unwrap_err().to_string().contains("append-only"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut hits = Vec::new();
    for dir in [
        "k2-core/src",
        "k2-daemon/src",
        "k2-daemon-ctx/src",
        "k2-docs/src",
        "k2-sql/src",
        "k2-desktop/src",
    ] {
        walk(&root.join(dir), &mut |path, text| {
            let lower = text.to_ascii_lowercase();
            for bad in ["update card_answers", "delete from card_answers", "insert into card_answers"] {
                if lower.contains(bad) && !path.ends_with("card_answers.rs") && !path.ends_with("card_answers_tests.rs") {
                    hits.push(format!("{}: {bad}", path.display()));
                }
            }
        });
    }
    assert!(hits.is_empty(), "only k2_core::card_answers writes the table: {hits:?}");
}

fn walk(dir: &std::path::Path, f: &mut dyn FnMut(&std::path::Path, &str)) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {dir:?}: {e}")) {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, f);
        } else if p.extension().is_some_and(|x| x == "rs") {
            f(&p, &std::fs::read_to_string(&p).unwrap());
        }
    }
}

/// T-AUD-4: an edited row is `broken` at its seq; a removed row is
/// `broken`; a consistent rewrite of the whole chain is `anchor_mismatch`
/// against the vault anchor (bite: "drop prev_hash from the hash input").
#[test]
fn t_aud_4_the_chain_catches_edits_removals_and_rewrites() {
    let f = fixture();
    let conn = mem();
    for i in 1..=5 {
        append(&conn, &sample(i)).expect("append");
    }
    let ok = verify(&conn, 0, Budget::default());
    assert_eq!((ok.kind.as_str(), ok.rows, ok.total, ok.anchors.as_str()), ("ok", 5, 5, "checked"), "{ok:?}");
    assert_eq!(ok.last_anchor_seq, Some(5), "every append anchors");
    assert_eq!(ok.unanchored_rows, 0);
    // The first row's prev_hash is the genesis and the second links to it.
    let (p1, h1, p2): (String, String, String) = conn
        .query_row(
            "SELECT a.prev_hash, a.hash, b.prev_hash FROM card_answers a, card_answers b WHERE a.seq = 1 AND b.seq = 2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(p1, GENESIS);
    assert_eq!(p2, h1);

    conn.execute_batch("DROP TRIGGER card_answers_no_update; DROP TRIGGER card_answers_no_delete;").unwrap();
    conn.execute("UPDATE card_answers SET decision = 'denied' WHERE seq = 3", []).unwrap();
    let edited = verify(&conn, 0, Budget::default());
    assert_eq!((edited.kind.as_str(), edited.broken_at), ("broken", Some(3)), "{edited:?}");
    conn.execute("UPDATE card_answers SET decision = 'approved' WHERE seq = 3", []).unwrap();
    assert_eq!(verify(&conn, 0, Budget::default()).kind, "ok", "restored");

    conn.execute("DELETE FROM card_answers WHERE seq = 2", []).unwrap();
    let removed = verify(&conn, 0, Budget::default());
    assert_eq!((removed.kind.as_str(), removed.broken_at), ("broken", Some(3)), "{removed:?}");

    // A consistent rewrite: re-chain every remaining row with an edit.
    let rows = page(&conn, &Filter { limit: 500, ..Default::default() }).unwrap();
    conn.execute("DELETE FROM card_answers", []).unwrap();
    let mut prev = GENESIS.to_string();
    for row in rows {
        let mut d = row.data.clone();
        d.decision = "denied".into();
        let hash = chain(&prev, &canonical(row.schema, &row.row_id, &d));
        // Tests only: the triggers are dropped.
        insert_raw(&conn, row.seq, row.schema, &row.row_id, &d, &prev, &hash);
        prev = hash;
    }
    let rewritten = verify(&conn, 0, Budget::default());
    assert_eq!(rewritten.kind, "anchor_mismatch", "{rewritten:?}");
    drop(f);
}

/// Insert a row bypassing [`append`] (tests of tampering only).
fn insert_raw(conn: &Connection, seq: i64, schema: i64, row_id: &str, d: &NewRow, prev: &str, hash: &str) {
    let canon: Vec<J> = serde_json::from_str(&canonical(schema, row_id, d)).unwrap();
    let mut vals: Vec<rusqlite::types::Value> = vec![seq.into()];
    for v in canon {
        vals.push(match v {
            J::Null => rusqlite::types::Value::Null,
            J::String(s) => s.into(),
            J::Number(n) => n.as_i64().expect("int").into(),
            other => panic!("unexpected {other}"),
        });
    }
    vals.push(prev.to_string().into());
    vals.push(hash.to_string().into());
    let marks: Vec<String> = (1..=vals.len()).map(|i| format!("?{i}")).collect();
    conn.execute(&format!("INSERT INTO card_answers VALUES ({})", marks.join(", ")), rusqlite::params_from_iter(vals)).unwrap();
}

/// A table cut below the last anchor is detected (`truncated`).
#[test]
fn a_cut_below_the_last_anchor_is_truncated() {
    let _f = fixture();
    let conn = mem();
    for i in 1..=4 {
        append(&conn, &sample(i)).expect("append");
    }
    conn.execute_batch("DROP TRIGGER card_answers_no_delete;").unwrap();
    conn.execute("DELETE FROM card_answers WHERE seq >= 3", []).unwrap();
    let cut = verify(&conn, 0, Budget::default());
    assert_eq!((cut.kind.as_str(), cut.broken_at, cut.total), ("truncated", Some(3), 2), "{cut:?}");
}

/// While the vault is locked nothing is anchored and the
/// unanchored rows are counted; the next append after unlock anchors the
/// newer head and covers them.
#[test]
fn unanchored_rows_are_counted_while_the_vault_is_locked() {
    let f = fixture();
    let conn = mem();
    append(&conn, &sample(1)).expect("append");
    f.vault.locked.store(true, Ordering::SeqCst);
    append(&conn, &sample(2)).expect("append");
    append(&conn, &sample(3)).expect("append");
    let locked = verify(&conn, 0, Budget::default());
    assert_eq!((locked.kind.as_str(), locked.anchors.as_str()), ("ok", "unavailable"), "{locked:?}");
    f.vault.locked.store(false, Ordering::SeqCst);
    let before = verify(&conn, 0, Budget::default());
    assert_eq!((before.last_anchor_seq, before.unanchored_rows), (Some(1), 2), "{before:?}");
    assert_eq!(anchor_head(&conn), Some(3), "the head is anchored at unlock");
    let after = verify(&conn, 0, Budget::default());
    assert_eq!((after.last_anchor_seq, after.unanchored_rows), (Some(3), 0), "{after:?}");
    // Each head got one jsonl line (the head the tick anchored was tried
    // already when it was appended).
    let lines = crate::auth_audit::read_all().unwrap().into_iter().filter(|l| l["event"] == AUDIT_ANCHOR).count();
    assert_eq!(lines, 3, "one jsonl line per head: 3 appends");
}

/// The header check: a vault whose own audit log fails it (a
/// cut tail) makes the record's check FAIL (`anchors_broken`), never
/// `unavailable` and never `ok`.
#[test]
fn a_broken_vault_log_fails_the_check() {
    let f = fixture();
    let conn = mem();
    for i in 1..=3 {
        append(&conn, &sample(i)).expect("append");
    }
    assert_eq!(verify(&conn, 0, Budget::default()).kind, "ok");
    f.vault.broken.store(true, Ordering::SeqCst);
    let v = verify(&conn, 0, Budget::default());
    assert_eq!((v.kind.as_str(), v.anchors.as_str(), v.unanchored_rows), ("anchors_broken", "broken", 3), "{v:?}");
}

/// A vault that stays locked writes the anchor's jsonl line once per
/// head, not once a minute.
#[test]
fn a_locked_vault_logs_each_head_once() {
    let f = fixture();
    let conn = mem();
    f.vault.locked.store(true, Ordering::SeqCst);
    append(&conn, &sample(1)).expect("append");
    for _ in 0..5 {
        assert_eq!(anchor_head(&conn), None, "the vault is locked");
    }
    let lines = crate::auth_audit::read_all().unwrap().into_iter().filter(|l| l["event"] == AUDIT_ANCHOR).count();
    assert_eq!(lines, 1, "one line for the one head, however often the tick tries");
}

/// T-AUD-5: the walk stops at its budget with `incomplete` and resumes to
/// `ok`.
#[test]
fn t_aud_5_verify_has_a_budget_and_resumes() {
    let _f = fixture();
    let _no_sink = AnchorSinkGuard::set(None);
    let conn = mem();
    conn.execute_batch("BEGIN").unwrap();
    for i in 1..=25_000 {
        append(&conn, &sample(i)).expect("append");
    }
    conn.execute_batch("COMMIT").unwrap();
    let first = verify(&conn, 0, Budget::default());
    assert_eq!((first.kind.as_str(), first.total), ("incomplete", 25_000), "{first:?}");
    assert!(first.rows > 0 && first.rows <= 10_000, "{first:?}");
    let mut after = first.resume_after_seq.expect("resume point");
    let mut walked = first.rows;
    loop {
        let next = verify(&conn, after, Budget::default());
        walked += next.rows;
        if next.kind == "ok" {
            break;
        }
        assert_eq!(next.kind, "incomplete", "{next:?}");
        after = next.resume_after_seq.expect("resume");
    }
    assert_eq!(walked, 25_000);
}

/// T-AUD-10: a forced write failure is loud: `append_logged` answers
/// None, the jsonl line is written and `missing_writes` counts it.
#[test]
fn t_aud_10_a_write_failure_is_loud_and_counted() {
    let _f = fixture();
    let conn = mem();
    let before = verify(&conn, 0, Budget::default()).missing_writes;
    fail_next_write();
    assert!(append_logged(&conn, &sample(1)).is_none());
    let lines: Vec<String> = crate::auth_audit::read_all()
        .unwrap()
        .into_iter()
        .filter(|l| l["event"] == AUDIT_WRITE_FAILED)
        .map(|l| l["outcome"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(lines, vec![format!("{AUDIT_WRITE_FAILED} doc-1")]);
    assert_eq!(verify(&conn, 0, Budget::default()).missing_writes, before + 1);
}

/// The store's own rules: an App user's name is never stored;
/// `revoked_*` only on a revoked row.
#[test]
fn app_user_names_are_never_stored_and_revoked_fields_follow_the_event() {
    let _f = fixture();
    let conn = mem();
    let mut r = sample(1);
    r.approver_kind = "app_user".into();
    r.approver_id = "app:shop:p-123".into();
    r.approver_name = Some("dana".into());
    r.revoked_by = Some("x".into());
    append(&conn, &r).expect("append");
    let mut rv = sample(2);
    rv.event = event::REVOKED.into();
    rv.revokes_row_id = Some("ca_x".into());
    append(&conn, &rv).expect("append");
    let rows = page(&conn, &Filter { limit: 10, ..Default::default() }).unwrap();
    assert_eq!(rows[0].data.approver_name, None);
    assert_eq!(rows[0].data.revoked_by, None);
    assert_eq!((rows[1].data.revoked_at, rows[1].data.revoked_by.as_deref()), (Some(rows[1].data.at), Some("owner")));
    let only_ws = page(&conn, &Filter { limit: 10, workspace: Some("nope".into()), ..Default::default() }).unwrap();
    assert!(only_ws.is_empty());
}

/// Whether the installed anchor sink is `want` (the same object, or both
/// none).
fn sink_is(want: Option<&Arc<dyn AnchorSink>>) -> bool {
    match (&*sink_cell().read(), want) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::as_ptr(a) as *const () == Arc::as_ptr(b) as *const (),
        _ => false,
    }
}

/// The sink guard puts back the sink it found: after a nested guard (the
/// env lock is re-entrant, so a holder can take it again), and after a
/// test that panics while it holds one.
#[test]
fn a_sink_guard_puts_back_the_sink_it_found() {
    let _env = crate::test_env::lock();
    let before = sink_cell().read().clone();
    let outer_sink: Arc<dyn AnchorSink> = Arc::new(TestVault::default());
    let inner_sink: Arc<dyn AnchorSink> = Arc::new(TestVault::default());
    let outer = AnchorSinkGuard::set(Some(Arc::clone(&outer_sink)));
    {
        let _inner = AnchorSinkGuard::set(Some(Arc::clone(&inner_sink)));
        assert!(sink_is(Some(&inner_sink)), "the inner guard's sink is installed");
    }
    assert!(sink_is(Some(&outer_sink)), "the inner guard put back the outer sink");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _g = AnchorSinkGuard::set(Some(Arc::clone(&inner_sink)));
        panic!("a test panics while it holds the sink guard");
    }));
    assert!(panicked.is_err(), "the closure panicked");
    assert!(sink_is(Some(&outer_sink)), "the panicking test's guard put back the outer sink");
    drop(outer);
    assert!(sink_is(before.as_ref()), "the outer guard put back the sink it found");
}

/// While one test's sink guard lives, another test's guard on another
/// thread waits for it: the other test can't install its sink, so neither
/// sees the other's, until the first guard drops.
#[test]
fn a_sink_guard_keeps_another_tests_guard_out_until_it_drops() {
    let first: Arc<dyn AnchorSink> = Arc::new(TestVault::default());
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let guard = AnchorSinkGuard::set(Some(Arc::clone(&first)));
    let other = {
        let released = Arc::clone(&released);
        std::thread::spawn(move || {
            let second: Arc<dyn AnchorSink> = Arc::new(TestVault::default());
            let _g = AnchorSinkGuard::set(Some(Arc::clone(&second)));
            assert!(released.load(Ordering::SeqCst), "the other test's guard got in while the first one lived");
            assert!(sink_is(Some(&second)), "the other test sees its own sink");
        })
    };
    // Time for the other thread to try: a guard that doesn't hold the
    // lock lets it in here, and the checks below and in it fail.
    std::thread::sleep(Duration::from_millis(300));
    assert!(sink_is(Some(&first)), "the first test still sees its own sink");
    released.store(true, Ordering::SeqCst);
    drop(guard);
    other.join().expect("the other test's guard waited, then saw its own sink");
}
