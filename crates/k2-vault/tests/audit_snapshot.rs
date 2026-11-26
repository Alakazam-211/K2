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
use k2_vault::vault::{AuditBreak, AuditChainCheck, CheckStep, FullAuditCheck, FullAuditOutcome, PassLimits, PASS_LIMITS};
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

/// One row per pass, so a probe can act between passes.
fn one_row() -> PassLimits {
    PassLimits { rows: 1, time: PASS_LIMITS.time }
}

/// A `-wal` threshold no test file reaches: no checkpoint.
const NO_CHECKPOINT: u64 = u64::MAX;

/// The newest rows deleted before the run: the chain stops short of the
/// header's signed head, a gap at the first missing row, never ok.
#[test]
fn audit_snapshot_check_finds_deleted_newest_rows() {
    let t = TestDir::new("snap-tail");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t) as i64;
    edit(&t).execute("DELETE FROM audit WHERE seq > ?1", [n - 2]).expect("delete the newest two");
    let want = AuditChainCheck::BrokenAt { seq: n - 1, kind: AuditBreak::Gap };
    assert_eq!(v.verify_audit_chain_at(far()), want);
    assert_eq!(v.verify_audit_chain_with(far(), one_row()), want);
    // Only the newest row.
    let t2 = TestDir::new("snap-tail-one");
    let v2 = vault_with_rows(&t2, 3);
    let n2 = rows(&t2) as i64;
    edit(&t2).execute("DELETE FROM audit WHERE seq = ?1", [n2]).expect("delete the newest");
    assert_eq!(v2.verify_audit_chain_at(far()), AuditChainCheck::BrokenAt { seq: n2, kind: AuditBreak::Gap });
}

/// The newest rows deleted between passes: a gap, never ok.
#[test]
fn audit_snapshot_check_finds_rows_deleted_between_passes() {
    let t = TestDir::new("snap-tail-mid");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t) as i64;
    let db = edit(&t);
    let mut probe = |s: CheckStep| {
        if s == CheckStep::Pass(3) {
            db.execute("DELETE FROM audit WHERE seq > ?1", [n - 2]).expect("delete the newest two");
        }
        None
    };
    let r = v.verify_audit_chain_probed(far(), one_row(), NO_CHECKPOINT, &mut probe);
    assert_eq!(r, AuditChainCheck::BrokenAt { seq: n - 1, kind: AuditBreak::Gap });
    // Every row after the ones already verified: the next pass finds none.
    let t2 = TestDir::new("snap-tail-rest");
    let v2 = vault_with_rows(&t2, 6);
    let db2 = edit(&t2);
    let mut probe2 = |s: CheckStep| {
        if s == CheckStep::Pass(3) {
            db2.execute("DELETE FROM audit WHERE seq >= 3", []).expect("delete the rest");
        }
        None
    };
    let r2 = v2.verify_audit_chain_probed(far(), one_row(), NO_CHECKPOINT, &mut probe2);
    assert_eq!(r2, AuditChainCheck::BrokenAt { seq: 3, kind: AuditBreak::Gap });
}

/// Rows the vault appends while the check runs (the header moves forward
/// with them) are walked too: ok with every row, never a false gap.
#[test]
fn audit_snapshot_check_follows_rows_appended_during_it() {
    let t = TestDir::new("snap-append");
    let v = vault_with_rows(&t, 4);
    for (limits, at) in [(PASS_LIMITS, 1u32), (one_row(), 3)] {
        let mut probe = |s: CheckStep| {
            if s == CheckStep::Pass(at) {
                for i in 0..3 {
                    v.audit_note("test-note", &Actor::Owner, &format!("during-{i}")).expect("note");
                }
            }
            None
        };
        let r = v.verify_audit_chain_probed(far(), limits, NO_CHECKPOINT, &mut probe);
        assert_eq!(r, AuditChainCheck::Ok { rows: rows(&t) }, "appended before pass {at}");
    }
    v.verify_audit_chain().expect("the full verify agrees");
}

/// A row with `seq <= 0` is a gap at 1, as `verify_chain` says.
#[test]
fn audit_snapshot_check_finds_a_row_below_one() {
    for (name, seq) in [("snap-zero", 0i64), ("snap-negative", -3)] {
        let t = TestDir::new(name);
        let v = vault_with_rows(&t, 3);
        edit(&t)
            .execute(
                "INSERT INTO audit (seq, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac) \
                 SELECT ?1, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac FROM audit WHERE seq = 1",
                [seq],
            )
            .expect("a row below 1");
        let want = AuditChainCheck::BrokenAt { seq: 1, kind: AuditBreak::Gap };
        assert_eq!(v.verify_audit_chain_at(far()), want, "seq {seq}");
        assert_eq!(v.verify_audit_chain_with(far(), one_row()), want, "seq {seq}");
        assert!(v.verify_audit_chain().is_err(), "verify_chain reports it too");
    }
}

/// A rekey during the check (it re-signs every row) reads as "couldn't
/// read", never as a break; a fresh check after it is ok.
#[test]
fn audit_snapshot_check_reads_failed_on_a_rekey_mid_check() {
    let t = TestDir::new("snap-rekey");
    let v = vault_with_rows(&t, 4);
    let mut probe = |s: CheckStep| {
        if s == CheckStep::Pass(2) {
            v.rekey(&Actor::Owner, &HumanProof::Confirmed { method: "t".into() }).expect("rekey");
        }
        None
    };
    assert_eq!(v.verify_audit_chain_probed(far(), one_row(), NO_CHECKPOINT, &mut probe), AuditChainCheck::ReadFailed);
    assert_eq!(v.verify_audit_chain_at(far()), AuditChainCheck::Ok { rows: rows(&t) });
}

/// Every pass interrupted after one row: the next pass resumes after it,
/// and the whole chain checks out, one row per pass.
#[test]
fn audit_snapshot_check_resumes_after_an_interrupted_pass() {
    let t = TestDir::new("snap-interrupt");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t);
    let three = PassLimits { rows: 3, time: PASS_LIMITS.time };
    let mut passes = 0u64;
    let mut probe = |s: CheckStep| {
        if let CheckStep::Pass(p) = s {
            passes = u64::from(p);
        }
        Some(1)
    };
    assert_eq!(v.verify_audit_chain_probed(far(), three, NO_CHECKPOINT, &mut probe), AuditChainCheck::Ok { rows: n });
    assert_eq!(passes, n, "each interrupted pass kept its one row and the next resumed after it");
}

/// Incomplete's total is the highest seq (`MAX(seq)`, one index lookup),
/// not a row count (a whole-table scan).
#[test]
fn audit_snapshot_check_total_is_the_highest_seq() {
    let t = TestDir::new("snap-total");
    let v = vault_with_rows(&t, 6);
    let n = rows(&t);
    edit(&t).execute("DELETE FROM audit WHERE seq = 3", []).expect("delete");
    assert_eq!(rows(&t), n - 1);
    assert_eq!(v.verify_audit_chain_at(Instant::now()), AuditChainCheck::Incomplete { checked: 0, total: n });
}

/// A `-wal` that stays over the threshold gets one passive checkpoint per
/// check, not one before every pass.
#[test]
fn audit_snapshot_check_checkpoints_at_most_once() {
    let t = TestDir::new("snap-checkpoint");
    let v = vault_with_rows(&t, 6);
    assert!(v.audit_wal_bytes() > 0, "the vault's -wal has frames");
    let (mut passes, mut checkpoints) = (0u32, 0u32);
    let mut probe = |s: CheckStep| {
        match s {
            CheckStep::Pass(_) => passes += 1,
            CheckStep::Checkpoint => checkpoints += 1,
        }
        None
    };
    let r = v.verify_audit_chain_probed(far(), one_row(), 0, &mut probe);
    assert_eq!(r, AuditChainCheck::Ok { rows: rows(&t) });
    assert!(passes > 1, "{passes} passes");
    assert_eq!(checkpoints, 1);
}

// ── S-1: the vault's own full check, as the report card reads it ─────────

/// The last full check's start and outcome, after `tick` (the minute
/// check). Panics if there is none.
fn ticked(v: &LocalVault) -> FullAuditCheck {
    // The full check runs first, whatever the rest of the tick does.
    let _ = v.tick();
    v.last_full_audit_check().expect("a full check ran")
}

/// S-1: the full check records when it started and what it found. A row
/// changed after the walk read it is the walk's `Ok`, and the next full
/// check (started after the walk finished) names that row. (S-1 relies on
/// it for changed rows and a deleted middle row, the first missing seq;
/// truncation is the walk's own end-of-chain read. The rows-deleted cases
/// below pin what the record says when its walk meets them.) The record is `Copy` metadata: an instant and
/// integers.
#[test]
fn full_audit_check_records_its_start_and_the_row_it_found() {
    let t = TestDir::new("full-check");
    let v = vault_with_rows(&t, 6);
    let at_open = v.last_full_audit_check().expect("open runs the full check");
    assert_eq!(at_open.outcome, FullAuditOutcome::Clean);

    assert!(matches!(v.verify_audit_chain_at(far()), AuditChainCheck::Ok { .. }));
    let walk_finished = Instant::now();
    assert!(at_open.started < walk_finished, "the open-time check started before the walk");
    let clean = ticked(&v);
    assert!(clean.started > walk_finished, "the tick's check started after the walk finished");
    assert_eq!(clean.outcome, FullAuditOutcome::Clean);

    // Changed after the walk read it.
    edit(&t).execute("UPDATE audit SET actor = 'someone-else' WHERE seq = 4", []).expect("edit");
    assert_eq!(ticked(&v).outcome, FullAuditOutcome::Tamper { seq: 4 });

    // A row deleted: the record names the first missing seq.
    let t2 = TestDir::new("full-check-gap");
    let v2 = vault_with_rows(&t2, 6);
    assert!(matches!(v2.verify_audit_chain_at(far()), AuditChainCheck::Ok { .. }));
    edit(&t2).execute("DELETE FROM audit WHERE seq = 3", []).expect("delete");
    assert_eq!(ticked(&v2).outcome, FullAuditOutcome::Tamper { seq: 3 });

    // The newest rows deleted: the first missing one.
    let t3 = TestDir::new("full-check-tail");
    let v3 = vault_with_rows(&t3, 4);
    let n = rows(&t3) as i64;
    edit(&t3).execute("DELETE FROM audit WHERE seq = ?1", [n]).expect("delete the newest");
    assert_eq!(ticked(&v3).outcome, FullAuditOutcome::Tamper { seq: n });

    // The header failing its MAC is seq 0.
    let t4 = TestDir::new("full-check-header");
    let v4 = vault_with_rows(&t4, 2);
    edit(&t4).execute("UPDATE header SET created_at = 'not-when' WHERE id = 1", []).expect("edit the header");
    assert_eq!(ticked(&v4).outcome, FullAuditOutcome::Tamper { seq: 0 });

    // The record carries nothing but an instant and an outcome.
    let shown = format!("{:?}", ticked(&v));
    assert!(!shown.contains(ROW_TEXT) && !shown.contains("someone-else"), "{shown}");
}
