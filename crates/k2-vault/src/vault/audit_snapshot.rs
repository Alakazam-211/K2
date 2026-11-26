//! The SOC 2 report card's vault chain check (build pack
//! `build-k5-report-card-r0-v1` §3.8). **[Steward]**
//!
//! [`LocalVault::verify_audit_chain_at`] checks what the vault's own checks
//! check (`verify_chain`, `verify_all` and `verify_audit_full`: no row with
//! `seq <= 0`, no gap from row 1, each row's MAC and its `prev_mac` link,
//! and a chain that ends at the MAC'd header's signed head, its `audit_seq`
//! and `audit_mac`) without the vault's connection lock, so agents' secret
//! fetches never wait on it:
//!
//! - It opens `vault.db` itself on a second, read-only connection.
//!   `vault.db` is WAL, so each read sees one consistent snapshot, takes no
//!   vault lock and blocks no writer. Nothing is copied to disk: no temp
//!   file, no backup API, nothing to sweep.
//! - The header first: one read transaction takes the header (its MAC
//!   checked with the header key), `MIN(seq)` and the last row. That head
//!   is the walk's target and is kept for the whole check. A header that is
//!   missing or fails its MAC is a break at seq 0.
//! - Bounded passes ([`PASS_LIMITS`]: 10,000 rows or 250 ms, whichever
//!   comes first). Each pass is one statement; when it ends its read
//!   snapshot is let go, so checkpoints can run between passes. A pass
//!   still running at its limit is stopped with the connection's interrupt
//!   handle.
//! - Resumable: the next pass starts after the last verified row. The
//!   resume point (that row's seq and MAC) stays here.
//! - The head check: the walk must reach the target head's seq, and that
//!   row's MAC must be the head's `audit_mac`. Stopping short is a gap at
//!   the first missing row, so deleting the newest rows (before the check
//!   or between passes) never reads as a pass. Then a second read
//!   transaction re-reads the header and the chain's ends: the last row
//!   must be the header's head (as `verify_all` requires) and the row the
//!   walk verified last, and row 1 must still be the first.
//! - Appends while it runs: the vault writes each audit row and the
//!   header's new head in one transaction, so a header that moved forward
//!   is new rows, not a break. The walk goes on from where it stopped to
//!   the new head (each new row chained from the old head's MAC) and
//!   re-reads the header again, until the header stays put or the deadline
//!   comes (then it is incomplete, never a false gap).
//! - Rows that vanish during the check are a gap: past the resume point the
//!   next pass finds the hole, and the newest rows or row 1 going missing
//!   shows in the final read.
//! - **Known limit, closed by S-1.** On a chain longer than one pass, a row
//!   changed or deleted after the walk read it isn't seen by this walk:
//!   its `Ok` alone would be a pass that an unfenced agent could time. So
//!   `Ok` is never the report card's pass by itself. The card stores a pass
//!   only once the vault's own full check ([`LocalVault::last_full_audit_check`],
//!   run at open, on the minute tick and after a rekey), *started after the
//!   walk finished*, has reported clean; until then the line reads
//!   "checking". If that check finds a row that doesn't verify, the stored
//!   result is a gap at the row it names. S-1 waits for the vault's own
//!   check to cover rows *changed* after the walk read them (a changed row
//!   breaks the MAC chain), at most about a minute later, without a second
//!   walk. Deleted or truncated newest rows (and a missing row 1) are
//!   caught by this walk's own end-of-chain read against the header; a
//!   plain tail cut is also caught by the vault's own minute check
//!   (`verify_audit_full` checks that the chain ends at the header's
//!   signed head). Still open: a header rollback (an earlier, validly
//!   MAC'd header put back with the newest rows cut), until K2's vault fix
//!   lands and the report card also compares against the KeyStore anchor
//!   (a later item).
//! - At most once per check, before a pass, a `-wal` file past
//!   [`WAL_CHECKPOINT_BYTES`] gets a passive checkpoint on a short-lived
//!   connection of its own (never the vault's, so still no vault lock).
//! - The audit and header keys are copied under a short `keys` read lock
//!   (it blocks only a rekey, never a fetch) and dropped (zeroized) when
//!   the check ends. The keys, the rows and the resume point never leave
//!   this crate: the caller gets only an [`AuditChainCheck`], which is
//!   `Copy` and holds integers and a tag, never a row or any text.
//! - Not finished by `deadline`: [`AuditChainCheck::Incomplete`], N rows
//!   checked of M (M = the chain's highest seq, `MAX(seq)`, when the check
//!   started). A break found before then is still a break.
//! - [`FullAuditCheck`]: when the vault's own full check last started and
//!   what it found (clean, the first bad row, or couldn't read). Metadata
//!   only: `Copy`, an instant and integers; no key, no row, no text.

use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

use rusqlite::OpenFlags;

use super::*;

/// How one pass is bounded: at most `rows` rows and at most `time`,
/// whichever comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassLimits {
    pub rows: u64,
    pub time: Duration,
}

/// The pack's bounds (§3.8). A caller may ask for smaller passes, never
/// larger ones.
pub const PASS_LIMITS: PassLimits = PassLimits { rows: 10_000, time: Duration::from_millis(250) };

/// A `-wal` file past this gets a checkpoint (at most one per check).
pub const WAL_CHECKPOINT_BYTES: u64 = 64 * 1024 * 1024;

/// A `-wal` file past this is a warning on the report card's last-run line
/// (the daemon shows it). It never changes a check's status.
pub const WAL_WARN_BYTES: u64 = 256 * 1024 * 1024;

/// How the chain broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditBreak {
    /// A row is missing (`seq` is the first missing one). This includes
    /// the newest rows: a chain that stops short of the header's signed
    /// head. A row with `seq <= 0` is a gap at 1, as `verify_chain` says.
    Gap,
    /// A row's MAC or its `prev_mac` link doesn't match, or the chain
    /// doesn't end on the header's signed head (`seq` is the head's seq; a
    /// row past the head is `seq` = head + 1). Seq 0 is the header itself:
    /// missing, or failing its MAC.
    Changed,
}

/// The one thing that leaves `k2-vault`. `Copy`, so it can't carry a row,
/// a key or any text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditChainCheck {
    /// Every row checked, ending at the header's signed head; `rows` in
    /// the chain.
    Ok { rows: u64 },
    /// The first bad row.
    BrokenAt { seq: i64, kind: AuditBreak },
    /// Stopped at the deadline: `checked` of `total` rows (`total` is the
    /// highest seq when the check started).
    Incomplete { checked: u64, total: u64 },
    /// The snapshot couldn't be read, or the vault was rekeyed while it was
    /// being checked. No error text crosses.
    ReadFailed,
}

/// The vault's own full audit check (`verify_audit_full`: open, the minute
/// tick, a rekey), as the report card reads it (S-1). `Copy`: no row, no
/// key, no text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FullAuditCheck {
    /// When the check started, before it took a lock or read a row: every
    /// row it checked was read after this instant.
    pub started: Instant,
    pub outcome: FullAuditOutcome,
}

/// What the vault's own full check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullAuditOutcome {
    /// Every row from 1 verified, ending at the header's signed head.
    Clean,
    /// The first row that is missing or doesn't verify (a row past the
    /// head is head + 1). Seq 0 is the header: missing, or failing its MAC.
    Tamper { seq: i64 },
    /// The record couldn't be read (the vault flags it as tamper too).
    Failed,
}

/// The vault's audit-check bookkeeping: rows the agent-policy checks
/// verified (tests), and the last full check.
#[derive(Default)]
pub(super) struct AuditChecks {
    pub(super) rows_verified: std::sync::atomic::AtomicU64,
    pub(super) last_full: Mutex<Option<FullAuditCheck>>,
}

impl AuditChecks {
    /// Keep a full check's result (S-1): the check that *started* later is
    /// kept, whatever order checks finish in (a tick and a rekey can run
    /// one each at once). So a clean check that started earlier, and may
    /// have read a row before it was changed, never replaces a finding
    /// from one that started after it. Same start: a finding wins.
    pub(super) fn record_full(&self, new: FullAuditCheck) {
        let mut last = self.last_full.lock();
        let keep_old = matches!(*last, Some(old) if !replaces(&old, &new));
        if !keep_old {
            *last = Some(new);
        }
    }
}

/// Whether `new` replaces the kept `old` ([`AuditChecks::record_full`]).
fn replaces(old: &FullAuditCheck, new: &FullAuditCheck) -> bool {
    let tamper = |c: &FullAuditCheck| matches!(c.outcome, FullAuditOutcome::Tamper { .. });
    match new.started.cmp(&old.started) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => tamper(new) || !tamper(old),
    }
}

/// Tests only (the `test-util` probe): a step of the check a test can act
/// on. Carries no row and no key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStep {
    /// Before pass `n` (from 1), after the deadline check. The probe's
    /// answer, `Some(k)`, interrupts this pass after `k` rows, as the time
    /// limit's interrupt would.
    Pass(u32),
    /// The check's one passive checkpoint ran.
    Checkpoint,
}

/// Where the next pass starts: the last verified row and its MAC.
struct Resume {
    seq: i64,
    mac: Vec<u8>,
}

/// The header's signed head: its `audit_seq` and `audit_mac`.
#[derive(Clone)]
struct Head {
    seq: i64,
    mac: Vec<u8>,
}

/// One read transaction's view: the MAC-checked header's head, the lowest
/// seq, and the last row (the highest seq and its MAC).
struct Ends {
    head: Head,
    min: Option<i64>,
    last: Option<(i64, Vec<u8>)>,
}

enum Pass {
    /// Stopped at its row or time limit; there may be more rows.
    More,
    /// No more rows up to the target head.
    Done,
    Broken(i64, AuditBreak),
}

/// Why a check stopped early.
enum Stop {
    Broken(i64, AuditBreak),
    Failed,
}

impl From<rusqlite::Error> for Stop {
    fn from(_: rusqlite::Error) -> Stop {
        Stop::Failed
    }
}

/// What the final read says about a walk that reached its target head.
enum Settle {
    Ok,
    /// The header moved forward (rows appended): walk on to this head.
    Moved(Head),
    Broken(i64, AuditBreak),
}

const PASS_SQL: &str = "SELECT seq, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac \
                        FROM audit WHERE seq > ?1 AND seq <= ?2 ORDER BY seq LIMIT ?3";

impl LocalVault {
    /// The report card's chain check, in passes of [`PASS_LIMITS`], until
    /// done or `deadline`. Each call starts from the first row.
    pub fn verify_audit_chain_at(&self, deadline: Instant) -> AuditChainCheck {
        self.verify_audit_chain_with(deadline, PASS_LIMITS)
    }

    /// [`Self::verify_audit_chain_at`] with smaller passes (tests). Limits
    /// are clamped to 1 row and 1 ms at least, and never past
    /// [`PASS_LIMITS`].
    pub fn verify_audit_chain_with(&self, deadline: Instant, limits: PassLimits) -> AuditChainCheck {
        self.snapshot_check(deadline, limits, WAL_CHECKPOINT_BYTES, &mut |_: CheckStep| None)
    }

    /// Tests: [`Self::verify_audit_chain_with`] with a `-wal` checkpoint
    /// threshold of the test's own and a probe called at each
    /// [`CheckStep`] (deleting or appending rows between passes, a rekey
    /// mid-check, an interrupt mid-pass, counting checkpoints).
    #[cfg(any(test, feature = "test-util"))]
    pub fn verify_audit_chain_probed(
        &self,
        deadline: Instant,
        limits: PassLimits,
        wal_checkpoint_bytes: u64,
        probe: &mut dyn FnMut(CheckStep) -> Option<u64>,
    ) -> AuditChainCheck {
        self.snapshot_check(deadline, limits, wal_checkpoint_bytes, probe)
    }

    /// The vault's own full audit check that started last, of those that
    /// finished (one that finishes later but started earlier doesn't
    /// replace it; same start, a finding wins): when it started and what
    /// it found; `None` before the first. Takes no key and reads no row.
    pub fn last_full_audit_check(&self) -> Option<FullAuditCheck> {
        *self.audit_checks.last_full.lock()
    }

    /// The size of `vault.db-wal` now, in bytes (0 when there is none).
    pub fn audit_wal_bytes(&self) -> u64 {
        file_len(&self.dir.join("vault.db-wal"))
    }

    fn snapshot_check(&self, deadline: Instant, limits: PassLimits, wal_bytes: u64, probe: &mut dyn FnMut(CheckStep) -> Option<u64>) -> AuditChainCheck {
        let limits = PassLimits { rows: limits.rows.clamp(1, PASS_LIMITS.rows), time: limits.time.clamp(Duration::from_millis(1), PASS_LIMITS.time) };
        let path = self.dir.join("vault.db");
        let Ok(conn) = open_snapshot_reader(&path) else { return AuditChainCheck::ReadFailed };
        // Short read lock: it blocks only a rekey. The copies are zeroized
        // on drop and never leave this function.
        let (audit_key, header_key) = {
            let k = self.keys.read();
            (k.audit.duplicate(), k.header.duplicate())
        };
        match check(&conn, &path, &audit_key, &header_key, deadline, limits, wal_bytes, probe) {
            Ok(done) => done,
            Err(Stop::Failed) => AuditChainCheck::ReadFailed,
            Err(Stop::Broken(seq, kind)) => {
                // A rekey re-signs every row (and a key rotation re-signs
                // the header): one during this check makes good rows look
                // changed. Say "couldn't read" rather than report a break
                // that isn't there. `Key32`'s compare is constant-time.
                let k = self.keys.read();
                if k.audit != audit_key || k.header != header_key {
                    return AuditChainCheck::ReadFailed;
                }
                AuditChainCheck::BrokenAt { seq, kind }
            }
        }
    }
}

/// The whole check: the header first, passes to its head, the final read;
/// on again while the header moves forward. `Ok` is a finished answer (a
/// pass or incomplete); a break goes back through the rekey test.
#[allow(clippy::too_many_arguments)]
fn check(
    conn: &Connection,
    path: &Path,
    key: &Key32,
    header_key: &Key32,
    deadline: Instant,
    limits: PassLimits,
    wal_bytes: u64,
    probe: &mut dyn FnMut(CheckStep) -> Option<u64>,
) -> std::result::Result<AuditChainCheck, Stop> {
    let first = read_ends(conn, header_key)?;
    first_row(&first)?;
    let total = first.last.as_ref().map_or(0, |l| l.0.max(0) as u64);
    let mut target = first.head;
    let mut at = Resume { seq: 0, mac: vec![0u8; 32] };
    let mut checked = 0u64;
    let mut pass = 0u32;
    let mut checkpointed = false;
    loop {
        if Instant::now() >= deadline {
            return Ok(AuditChainCheck::Incomplete { checked, total });
        }
        pass += 1;
        let stop_after = probe(CheckStep::Pass(pass));
        if !checkpointed && file_len(&path.with_file_name("vault.db-wal")) > wal_bytes {
            checkpointed = true;
            checkpoint(path);
            let _ = probe(CheckStep::Checkpoint);
        }
        let end = (Instant::now() + limits.time).min(deadline);
        match one_pass(conn, key, &mut at, &mut checked, limits.rows, target.seq, end, stop_after)? {
            Pass::More => continue,
            Pass::Broken(seq, kind) => return Err(Stop::Broken(seq, kind)),
            Pass::Done => {}
        }
        reached_head(&at, &target)?;
        match settle(&at, &read_ends(conn, header_key)?) {
            Settle::Ok => return Ok(AuditChainCheck::Ok { rows: checked }),
            Settle::Moved(head) => target = head,
            Settle::Broken(seq, kind) => return Err(Stop::Broken(seq, kind)),
        }
    }
}

/// The head check: no more rows up to `target`, so the walk must stand on
/// the target's seq with its MAC. Short of it, the newest rows are gone.
fn reached_head(at: &Resume, target: &Head) -> std::result::Result<(), Stop> {
    if at.seq < target.seq {
        return Err(Stop::Broken(at.seq + 1, AuditBreak::Gap));
    }
    if target.seq > 0 && at.mac != target.mac {
        return Err(Stop::Broken(target.seq, AuditBreak::Changed));
    }
    Ok(())
}

/// The final read after the walk reached its target: the header moved on
/// (walk on), or the last row is the header's head and the row the walk
/// verified last (pass), or something went missing or doesn't match.
fn settle(at: &Resume, e: &Ends) -> Settle {
    if let Err(Stop::Broken(seq, kind)) = first_row(e) {
        return Settle::Broken(seq, kind);
    }
    let h = &e.head;
    if h.seq > at.seq {
        return Settle::Moved(h.clone());
    }
    match &e.last {
        None if h.seq == 0 && at.seq == 0 => Settle::Ok,
        None => Settle::Broken(1, AuditBreak::Gap),
        // The newest rows went missing during the check.
        Some((s, _)) if *s < h.seq => Settle::Broken(s + 1, AuditBreak::Gap),
        // A row past the head (the vault writes both in one transaction).
        Some((s, _)) if *s > h.seq => Settle::Broken(h.seq + 1, AuditBreak::Changed),
        Some((_, m)) if h.seq > 0 && *m != h.mac => Settle::Broken(h.seq, AuditBreak::Changed),
        // The header went back to an older head: rows the walk saw are gone.
        Some(_) if h.seq < at.seq => Settle::Broken(h.seq + 1, AuditBreak::Gap),
        Some(_) if h.seq > 0 && at.mac != h.mac => Settle::Broken(h.seq, AuditBreak::Changed),
        Some(_) => Settle::Ok,
    }
}

/// Row 1 is the first: a row with `seq <= 0` (never read by the walk,
/// which starts after 0) is a gap at 1, as `verify_chain` reports it; so
/// is a first row past 1.
fn first_row(e: &Ends) -> std::result::Result<(), Stop> {
    match e.min {
        Some(m) if m != 1 => Err(Stop::Broken(1, AuditBreak::Gap)),
        _ => Ok(()),
    }
}

/// The header (its MAC checked with the header key), `MIN(seq)` and the
/// last row, in one read transaction (one snapshot). Each is one index
/// lookup: no full-table scan.
fn read_ends(conn: &Connection, header_key: &Key32) -> std::result::Result<Ends, Stop> {
    let tx = conn.unchecked_transaction()?;
    let Some((h, mac)) = load_header(&tx).map_err(|_| Stop::Failed)? else { return Err(Stop::Broken(0, AuditBreak::Changed)) };
    if !hmac_verify(header_key, &h.mac_input(), &mac) {
        return Err(Stop::Broken(0, AuditBreak::Changed));
    }
    let min: Option<i64> = tx.query_row("SELECT MIN(seq) FROM audit", [], |r| r.get(0))?;
    let last: Option<(i64, Vec<u8>)> =
        tx.query_row("SELECT seq, row_mac FROM audit ORDER BY seq DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    // Read-only: dropping the transaction rolls it back.
    drop(tx);
    Ok(Ends { head: Head { seq: h.audit_seq as i64, mac: h.audit_mac }, min, last })
}

fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// A read-only connection to `vault.db` (`mode=ro`). Never the vault's own.
fn open_snapshot_reader(path: &Path) -> rusqlite::Result<Connection> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    c.busy_timeout(Duration::from_millis(250))?;
    Ok(c)
}

/// A passive checkpoint (it waits for no reader or writer) on a
/// short-lived connection of its own.
fn checkpoint(db: &Path) {
    if let Ok(c) = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX) {
        let _ = c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    }
}

/// One pass, stopped with the interrupt handle if it is still running at
/// `end`. Rows verified before an interrupt count; the next pass resumes.
#[allow(clippy::too_many_arguments)]
fn one_pass(
    conn: &Connection,
    key: &Key32,
    at: &mut Resume,
    checked: &mut u64,
    rows: u64,
    head: i64,
    end: Instant,
    stop_after: Option<u64>,
) -> rusqlite::Result<Pass> {
    let handle = conn.get_interrupt_handle();
    std::thread::scope(|s| {
        let (done, wait) = channel::<()>();
        s.spawn(move || {
            if let Err(RecvTimeoutError::Timeout) = wait.recv_timeout(end.saturating_duration_since(Instant::now())) {
                // A late interrupt with no statement running is cleared by
                // SQLite when the next statement starts.
                handle.interrupt();
            }
        });
        let r = walk(conn, key, at, checked, rows, head, end, stop_after);
        drop(done);
        match r {
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::OperationInterrupted => Ok(Pass::More),
            other => other,
        }
    })
}

/// Up to `rows` rows after `at` and up to `head`, each checked as
/// `verify_chain` does. The statement (and its read snapshot) ends when
/// this returns.
#[allow(clippy::too_many_arguments)]
fn walk(
    conn: &Connection,
    key: &Key32,
    at: &mut Resume,
    checked: &mut u64,
    rows: u64,
    head: i64,
    end: Instant,
    stop_after: Option<u64>,
) -> rusqlite::Result<Pass> {
    let mut st = conn.prepare(PASS_SQL)?;
    let mut q = st.query(params![at.seq, head, rows as i64])?;
    let mut n = 0u64;
    while let Some(r) = q.next()? {
        let seq: i64 = r.get(0)?;
        if seq != at.seq + 1 {
            return Ok(Pass::Broken(at.seq + 1, AuditBreak::Gap));
        }
        let e = Entry {
            secret_id: r.get(2)?,
            version: r.get(3)?,
            action: r.get(4)?,
            actor: r.get(5)?,
            consumer: r.get(6)?,
            target_host: r.get(7)?,
            outcome: r.get(8)?,
            count: r.get::<_, i64>(9)? as u64,
        };
        let t: String = r.get(1)?;
        let p: Vec<u8> = r.get(10)?;
        let m: Vec<u8> = r.get(11)?;
        if p != at.mac || !hmac_verify(key, &audit::row_input(seq as u64, &t, &e, &p), &m) {
            return Ok(Pass::Broken(seq, AuditBreak::Changed));
        }
        at.seq = seq;
        at.mac = m;
        *checked += 1;
        n += 1;
        if at.seq >= head {
            return Ok(Pass::Done);
        }
        if stop_after == Some(n) {
            // Tests (the probe): interrupt mid-pass; the next step fails
            // with "interrupted", as the time limit's interrupt would.
            conn.get_interrupt_handle().interrupt();
        } else if Instant::now() >= end {
            return Ok(Pass::More);
        }
    }
    Ok(if n < rows { Pass::Done } else { Pass::More })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(started: Instant, outcome: FullAuditOutcome) -> FullAuditCheck {
        FullAuditCheck { started, outcome }
    }

    /// S-1 (Steward N-a): two full checks overlap (a tick and a rekey).
    /// The one that started later is kept, whichever finishes last: a clean
    /// check that started earlier but finished later never replaces the
    /// later-started check's finding. Same start: the finding wins.
    #[test]
    fn full_check_kept_is_the_one_that_started_later() {
        let early = Instant::now();
        let late = early + Duration::from_millis(5);
        let later = late + Duration::from_millis(5);
        let tamper = FullAuditOutcome::Tamper { seq: 3 };

        // The later-started check finds row 3 and finishes first; the
        // earlier-started clean one finishes after it.
        let c = AuditChecks::default();
        c.record_full(at(late, tamper));
        c.record_full(at(early, FullAuditOutcome::Clean));
        assert_eq!(*c.last_full.lock(), Some(at(late, tamper)), "a clean that started earlier never replaces it");
        c.record_full(at(early, FullAuditOutcome::Failed));
        assert_eq!(*c.last_full.lock(), Some(at(late, tamper)));

        // Same start: the finding wins, in either finishing order.
        c.record_full(at(late, FullAuditOutcome::Clean));
        assert_eq!(*c.last_full.lock(), Some(at(late, tamper)), "same start, clean finishing last");
        let d = AuditChecks::default();
        d.record_full(at(late, FullAuditOutcome::Clean));
        d.record_full(at(late, tamper));
        assert_eq!(*d.last_full.lock(), Some(at(late, tamper)), "same start, the finding finishing last");

        // A check that started later replaces it, in order.
        c.record_full(at(later, FullAuditOutcome::Clean));
        assert_eq!(*c.last_full.lock(), Some(at(later, FullAuditOutcome::Clean)));
        let e = AuditChecks::default();
        e.record_full(at(early, FullAuditOutcome::Clean));
        e.record_full(at(late, tamper));
        assert_eq!(*e.last_full.lock(), Some(at(late, tamper)));
    }
}
