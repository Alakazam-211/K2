//! The SOC 2 report card's vault chain check (build pack
//! `build-k5-report-card-r0-v1` §3.8). **[Steward]**
//!
//! [`LocalVault::verify_audit_chain_at`] checks what `verify_chain` checks
//! (no gap from row 1, each row's MAC and its `prev_mac` link) without the
//! vault's connection lock, so agents' secret fetches never wait on it:
//!
//! - It opens `vault.db` itself on a second, read-only connection.
//!   `vault.db` is WAL, so each read sees one consistent snapshot, takes no
//!   vault lock and blocks no writer. Nothing is copied to disk: no temp
//!   file, no backup API, nothing to sweep.
//! - Bounded passes ([`PASS_LIMITS`]: 10,000 rows or 250 ms, whichever
//!   comes first). Each pass is one statement; when it ends its read
//!   snapshot is let go, so checkpoints can run between passes. A pass
//!   still running at its limit is stopped with the connection's interrupt
//!   handle.
//! - Resumable: the next pass starts after the last verified row. The
//!   resume point (that row's seq and MAC) stays here.
//! - Before each pass, a `-wal` file past [`WAL_CHECKPOINT_BYTES`] gets a
//!   passive checkpoint on a short-lived connection of its own (never the
//!   vault's, so still no vault lock).
//! - The audit key is copied under a short `keys` read lock (it blocks
//!   only a rekey, never a fetch) and dropped (zeroized) when the check
//!   ends. The key, the rows and the resume point never leave this crate:
//!   the caller gets only an [`AuditChainCheck`], which is `Copy` and holds
//!   integers and a tag, never a row or any text.
//! - Not finished by `deadline`: [`AuditChainCheck::Incomplete`], N rows
//!   checked of M (M = the chain's rows when the check started). A break
//!   found before then is still a break.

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

/// A `-wal` file past this gets a checkpoint before the next pass.
pub const WAL_CHECKPOINT_BYTES: u64 = 64 * 1024 * 1024;

/// A `-wal` file past this is a warning on the report card's last-run line
/// (the daemon shows it). It never changes a check's status.
pub const WAL_WARN_BYTES: u64 = 256 * 1024 * 1024;

/// How the chain broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditBreak {
    /// A row is missing (`seq` is the first missing one).
    Gap,
    /// A row's MAC or its `prev_mac` link doesn't match.
    Changed,
}

/// The one thing that leaves `k2-vault`. `Copy`, so it can't carry a row,
/// a key or any text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditChainCheck {
    /// Every row checked; `rows` in the chain.
    Ok { rows: u64 },
    /// The first bad row.
    BrokenAt { seq: i64, kind: AuditBreak },
    /// Stopped at the deadline: `checked` of `total` rows.
    Incomplete { checked: u64, total: u64 },
    /// The snapshot couldn't be read, or the vault was rekeyed while it was
    /// being checked. No error text crosses.
    ReadFailed,
}

/// Where the next pass starts: the last verified row and its MAC.
struct Resume {
    seq: i64,
    mac: Vec<u8>,
}

enum Pass {
    /// Stopped at its row or time limit; there may be more rows.
    More,
    /// Reached the end of the chain.
    Done,
    Broken(i64, AuditBreak),
}

const PASS_SQL: &str = "SELECT seq, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac \
                        FROM audit WHERE seq > ?1 ORDER BY seq LIMIT ?2";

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
        let rows = limits.rows.clamp(1, PASS_LIMITS.rows);
        let time = limits.time.clamp(Duration::from_millis(1), PASS_LIMITS.time);
        let path = self.dir.join("vault.db");
        let Ok(conn) = open_snapshot_reader(&path) else { return AuditChainCheck::ReadFailed };
        let Ok(total) = conn.query_row("SELECT COUNT(*) FROM audit", [], |r| r.get::<_, i64>(0)) else {
            return AuditChainCheck::ReadFailed;
        };
        let total = total.max(0) as u64;
        // Short read lock: it blocks only a rekey. The copy is zeroized on
        // drop and never leaves this function.
        let key = self.keys.read().audit.duplicate();
        let mut at = Resume { seq: 0, mac: vec![0u8; 32] };
        let mut checked = 0u64;
        loop {
            let start = Instant::now();
            if start >= deadline {
                return AuditChainCheck::Incomplete { checked, total };
            }
            checkpoint_if_big(&path);
            let end = (start + time).min(deadline);
            match one_pass(&conn, &key, &mut at, &mut checked, rows, end) {
                Ok(Pass::More) => {}
                Ok(Pass::Done) => return AuditChainCheck::Ok { rows: checked },
                Ok(Pass::Broken(seq, kind)) => {
                    // A rekey re-signs every row: one during this check
                    // makes good rows look changed. Say "couldn't read"
                    // rather than report a break that isn't there.
                    if self.keys.read().audit.as_bytes() != key.as_bytes() {
                        return AuditChainCheck::ReadFailed;
                    }
                    return AuditChainCheck::BrokenAt { seq, kind };
                }
                Err(_) => return AuditChainCheck::ReadFailed,
            }
        }
    }

    /// The size of `vault.db-wal` now, in bytes (0 when there is none).
    pub fn audit_wal_bytes(&self) -> u64 {
        file_len(&self.dir.join("vault.db-wal"))
    }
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

/// A `-wal` past [`WAL_CHECKPOINT_BYTES`]: a passive checkpoint (it waits
/// for no reader or writer) on a short-lived connection of its own.
fn checkpoint_if_big(db: &Path) {
    if file_len(&db.with_file_name("vault.db-wal")) <= WAL_CHECKPOINT_BYTES {
        return;
    }
    if let Ok(c) = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX) {
        let _ = c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()));
    }
}

/// One pass, stopped with the interrupt handle if it is still running at
/// `end`. Rows verified before an interrupt count; the next pass resumes.
fn one_pass(conn: &Connection, key: &Key32, at: &mut Resume, checked: &mut u64, rows: u64, end: Instant) -> rusqlite::Result<Pass> {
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
        let r = walk(conn, key, at, checked, rows, end);
        drop(done);
        match r {
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::OperationInterrupted => Ok(Pass::More),
            other => other,
        }
    })
}

/// Up to `rows` rows after `at`, each checked as `verify_chain` does. The
/// statement (and its read snapshot) ends when this returns.
fn walk(conn: &Connection, key: &Key32, at: &mut Resume, checked: &mut u64, rows: u64, end: Instant) -> rusqlite::Result<Pass> {
    let mut st = conn.prepare(PASS_SQL)?;
    let mut q = st.query(params![at.seq, rows as i64])?;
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
        if Instant::now() >= end {
            return Ok(Pass::More);
        }
    }
    Ok(if n < rows { Pass::Done } else { Pass::More })
}
