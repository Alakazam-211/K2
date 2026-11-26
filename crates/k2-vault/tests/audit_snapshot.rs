//! The report card's vault chain check on a read-only snapshot (build
//! pack `build-k5-report-card-r0-v1` §3.8). Fakes only: FakeKeyStore,
//! temp dirs.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_vault::confirm::KdfCost;
use k2_vault::fsutil::TestDir;
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::keystore::KeyStore;
use k2_vault::vault::{AuditBreak, AuditChainCheck, PassLimits, PASS_LIMITS};
use k2_vault::*;

/// Text written into one audit row; it must never show up in a result.
const ROW_TEXT: &str = "consumer-row-text-5d1c";

fn far() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

/// A vault with the create row plus `notes` more audit rows.
fn vault_with_rows(t: &TestDir, notes: usize) -> LocalVault {
    let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
    let v = LocalVault::open(t.path().join("vault"), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open vault");
    for i in 0..notes {
        v.audit_note("test-note", &Actor::Owner, &format!("{ROW_TEXT}-{i}")).expect("note");
    }
    v
}

/// A second connection to `vault.db`, as someone editing the file would.
fn edit(t: &TestDir) -> rusqlite::Connection {
    rusqlite::Connection::open(t.path().join("vault/vault.db")).expect("db")
}

fn rows(t: &TestDir) -> u64 {
    edit(t).query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0)).expect("count") as u64
}

fn names(dir: &std::path::Path) -> BTreeSet<String> {
    std::fs::read_dir(dir).expect("dir").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

/// A whole chain is ok, with every row counted, and agrees with the full
/// in-lock verify.
#[test]
fn audit_snapshot_check_is_ok_on_a_whole_chain() {
    let t = TestDir::new("snap-ok");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t);
    assert!(n >= 7, "the create row and six notes: {n}");
    assert_eq!(v.verify_audit_chain_at(far()), AuditChainCheck::Ok { rows: n });
    v.verify_audit_chain().expect("the full verify agrees");
}

/// Passes resume after the last verified row: one row per pass still
/// checks the whole chain once.
#[test]
fn audit_snapshot_check_resumes_across_small_passes() {
    let t = TestDir::new("snap-resume");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t);
    let one = PassLimits { rows: 1, time: PASS_LIMITS.time };
    assert_eq!(v.verify_audit_chain_with(far(), one), AuditChainCheck::Ok { rows: n });
}

/// An edited row is "broken at seq N, changed", in one pass or many.
#[test]
fn audit_snapshot_check_finds_a_changed_row() {
    let t = TestDir::new("snap-changed");
    let v = vault_with_rows(&t, 6);
    edit(&t).execute("UPDATE audit SET actor = 'someone-else' WHERE seq = 4", []).expect("edit");
    let want = AuditChainCheck::BrokenAt { seq: 4, kind: AuditBreak::Changed };
    assert_eq!(v.verify_audit_chain_at(far()), want);
    assert_eq!(v.verify_audit_chain_with(far(), PassLimits { rows: 1, time: PASS_LIMITS.time }), want);
    // A relinked row (its prev_mac pointed elsewhere) is a change too.
    let t2 = TestDir::new("snap-relinked");
    let v2 = vault_with_rows(&t2, 4);
    edit(&t2).execute("UPDATE audit SET prev_mac = zeroblob(32) WHERE seq = 3", []).expect("relink");
    assert_eq!(v2.verify_audit_chain_at(far()), AuditChainCheck::BrokenAt { seq: 3, kind: AuditBreak::Changed });
}

/// A deleted row is "broken at seq N, gap", N the first missing row.
#[test]
fn audit_snapshot_check_finds_a_gap() {
    let t = TestDir::new("snap-gap");
    let v = vault_with_rows(&t, 6);
    edit(&t).execute("DELETE FROM audit WHERE seq = 3", []).expect("delete");
    assert_eq!(v.verify_audit_chain_at(far()), AuditChainCheck::BrokenAt { seq: 3, kind: AuditBreak::Gap });
    // A missing first row too.
    let t2 = TestDir::new("snap-gap-first");
    let v2 = vault_with_rows(&t2, 2);
    edit(&t2).execute("DELETE FROM audit WHERE seq = 1", []).expect("delete");
    assert_eq!(v2.verify_audit_chain_at(far()), AuditChainCheck::BrokenAt { seq: 1, kind: AuditBreak::Gap });
}

/// No budget left: incomplete, 0 of M rows, never ok.
#[test]
fn audit_snapshot_check_is_incomplete_with_a_tiny_budget() {
    let t = TestDir::new("snap-budget");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t);
    let tiny = PassLimits { rows: 1, time: Duration::from_millis(1) };
    let past = Instant::now().checked_sub(Duration::from_millis(5)).unwrap_or_else(Instant::now);
    for deadline in [Instant::now(), past] {
        assert_eq!(v.verify_audit_chain_with(deadline, tiny), AuditChainCheck::Incomplete { checked: 0, total: n });
        assert_eq!(v.verify_audit_chain_at(deadline), AuditChainCheck::Incomplete { checked: 0, total: n });
    }
}

/// The snapshot reader doesn't wait for a writer holding `vault.db`, and
/// the vault keeps writing while (and after) it reads.
#[test]
fn audit_snapshot_check_reads_while_a_writer_holds_the_db() {
    let t = TestDir::new("snap-writer");
    let v = vault_with_rows(&t, 3);
    let n = rows(&t);
    let w = edit(&t);
    w.execute_batch("BEGIN IMMEDIATE").expect("hold the write lock");
    let started = Instant::now();
    assert_eq!(v.verify_audit_chain_at(far()), AuditChainCheck::Ok { rows: n });
    assert!(started.elapsed() < Duration::from_secs(5), "it never waited for the writer");
    w.execute_batch("ROLLBACK").expect("release");
    v.audit_note("test-note", &Actor::Owner, "after").expect("the vault still writes");
    assert_eq!(v.verify_audit_chain_at(far()), AuditChainCheck::Ok { rows: n + 1 });
}

/// No copy on disk: the vault folder holds the same files after a check.
#[test]
fn audit_snapshot_check_writes_no_copy() {
    let t = TestDir::new("snap-nocopy");
    let v = vault_with_rows(&t, 3);
    let dir = t.path().join("vault");
    let before = names(&dir);
    let _ = v.verify_audit_chain_at(far());
    let _ = v.verify_audit_chain_with(far(), PassLimits { rows: 1, time: PASS_LIMITS.time });
    assert_eq!(names(&dir), before);
    assert!(v.audit_wal_bytes() < k2_vault::vault::WAL_WARN_BYTES);
}

/// No row and no key leave `k2-vault`: the result is `Copy` (so it can't
/// hold a `String`, a `Vec` or a `Key32`), and every field is named here by
/// type, so a field added to it fails this test's build. A row's text
/// never shows in a result.
#[test]
fn audit_snapshot_check_result_carries_no_row_or_key() {
    fn plain_data<T: Copy + Send + Sync + 'static>() {}
    plain_data::<AuditChainCheck>();
    plain_data::<AuditBreak>();
    assert!(std::mem::size_of::<AuditChainCheck>() <= 24, "integers and a tag only");

    let t = TestDir::new("snap-surface");
    let v = vault_with_rows(&t, 3);
    let ok = v.verify_audit_chain_at(far());
    edit(&t).execute("UPDATE audit SET consumer = ?1 WHERE seq = 2", [format!("{ROW_TEXT}-edited")]).expect("edit");
    let broken = v.verify_audit_chain_at(far());
    let incomplete = v.verify_audit_chain_at(Instant::now());
    for r in [ok, broken, incomplete, AuditChainCheck::ReadFailed] {
        match r {
            AuditChainCheck::Ok { rows } => {
                let _: u64 = rows;
            }
            AuditChainCheck::BrokenAt { seq, kind } => {
                let _: i64 = seq;
                let _: AuditBreak = kind;
            }
            AuditChainCheck::Incomplete { checked, total } => {
                let _: (u64, u64) = (checked, total);
            }
            AuditChainCheck::ReadFailed => {}
        }
        let shown = format!("{r:?}");
        assert!(!shown.contains(ROW_TEXT) && !shown.contains("test-note") && !shown.contains("owner"), "{shown}");
    }
    assert_eq!(broken, AuditChainCheck::BrokenAt { seq: 2, kind: AuditBreak::Changed });
}
