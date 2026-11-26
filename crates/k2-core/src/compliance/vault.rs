//! What collectors may ask of the vault (pack §2.5 R-1, §3.8).
//!
//! - [`VaultMetaReader`]: grant and status metadata only. It has no decrypt
//!   method and no key, so a collector can't decrypt even by mistake
//!   (T-RED-5). It is not the daemon's `LocalVault` handle.
//! - [`VaultChainCheck`]: the audit-chain verify that runs inside `k2-vault`
//!   on a read-only WAL snapshot, in bounded, resumable passes, and returns
//!   only a result ([`ChainCheck`]): never a row, never the key. The daemon
//!   wires `k2-vault`'s `LocalVault::verify_audit_chain_at`
//!   (`k2_daemon::compliance_reads`); a build without it keeps
//!   [`NoVaultChainCheck`], which reads unknown.
//! - **S-1** ([`VaultChainCheck::last_full_check`], [`confirm_walk`]): on a
//!   chain longer than one pass, a row changed or deleted after the walk
//!   read it isn't seen by that walk. So a walk's `Ok` is a pass only once
//!   the vault's own full check (open, the minute tick, a rekey), started
//!   after the walk finished, has reported clean. Until then the line
//!   reads "checking"; if that check found a row, the line is a gap at it.
//!   That check covers rows *changed* after the walk read them; deleted or
//!   truncated newest rows are caught by the walk's own end-of-chain read
//!   against the header. A middle row deleted after the walk read it is
//!   caught by the vault's own full check, which S-1 waits for; tested by
//!   `k2_daemon::compliance_reads::tests::compliance_vault_middle_row_deleted_after_the_walk_is_a_gap_at_its_seq`.
//!
//! A collector can't decrypt through the reader:
//!
//! ```compile_fail
//! fn leak(r: &dyn k2_core::compliance::VaultMetaReader) {
//!     let _ = r.decrypt("OPENAI_KEY");
//! }
//! ```
//!
//! ```compile_fail
//! fn leak(r: &dyn k2_core::compliance::VaultMetaReader) {
//!     let _ = r.key();
//! }
//! ```

use std::time::Instant;

use serde_json::{json, Value};

use super::framework::CollectError;
use super::Status;

/// Vault status fields a collector may keep (R-10 allow-list).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultStatusMeta {
    pub key_home: Option<String>,
    pub tamper: Option<bool>,
    pub locked: bool,
}

/// One grant's metadata (R-1): never a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantMeta {
    pub grant_id: String,
    pub secret_id: String,
    pub consumer: String,
    pub delivery: String,
    pub granted_by: String,
    pub granted_at: i64,
    pub expires_at: Option<i64>,
}

/// Metadata-only vault reader. Add metadata methods only; never a decrypt,
/// key or value method.
pub trait VaultMetaReader: Send + Sync {
    fn status(&self) -> Result<VaultStatusMeta, CollectError>;
    fn grants(&self) -> Result<Vec<GrantMeta>, CollectError>;
}

/// No vault wired: every read is `source_missing`.
pub struct NoVaultMeta;

impl VaultMetaReader for NoVaultMeta {
    fn status(&self) -> Result<VaultStatusMeta, CollectError> {
        Err(CollectError::unavailable("the vault isn't available"))
    }
    fn grants(&self) -> Result<Vec<GrantMeta>, CollectError> {
        Err(CollectError::unavailable("the vault isn't available"))
    }
}

/// How the chain broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakKind {
    /// A sequence number is missing.
    Gap,
    /// A row's MAC or `prev_mac` doesn't match.
    Changed,
}

/// Why the chain couldn't be checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainUnknown {
    /// The vault is locked (no keys).
    Locked,
    /// This build has no snapshot verify.
    NotOnThisBuild,
    /// The snapshot couldn't be read.
    ReadFailed,
}

/// The one thing that leaves `k2-vault`: the verify's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainCheck {
    /// Every row checked; `rows` in the chain.
    Ok { rows: u64 },
    /// The first bad row.
    BrokenAt { seq: i64, kind: BreakKind },
    /// Stopped at the deadline: `checked` of `total` rows (M = the chain's
    /// size when the run started).
    Incomplete { checked: u64, total: u64 },
    Unknown { why: ChainUnknown },
}

/// What the vault's own full audit check found (S-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullCheckOutcome {
    Clean,
    /// The first row missing or not verifying; 0 is the vault record's
    /// header.
    Tamper { seq: i64 },
    /// It couldn't read the record.
    Failed,
}

/// The vault's own full audit check, last run: when it started (before it
/// read any row) and what it found. Metadata only: no key, no row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultFullCheck {
    pub started: Instant,
    pub outcome: FullCheckOutcome,
}

/// Whether the vault's own full check confirms a walk (S-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    /// A check started after the walk finished reported clean.
    Clean,
    /// A check started after the walk finished found this row (0: the
    /// header).
    Tamper { seq: i64 },
    /// No check has both started after the walk and finished cleanly or
    /// with a finding: none yet, one that started before the walk finished
    /// (it may have read a row before it was changed), or one that couldn't
    /// read the record.
    Waiting,
}

/// S-1: a walk that finished at `walk_finished` is confirmed only by the
/// vault's own full check that started strictly after it.
pub fn confirm_walk(walk_finished: Instant, check: Option<VaultFullCheck>) -> Confirmation {
    match check {
        Some(c) if c.started > walk_finished => match c.outcome {
            FullCheckOutcome::Clean => Confirmation::Clean,
            FullCheckOutcome::Tamper { seq } => Confirmation::Tamper { seq },
            FullCheckOutcome::Failed => Confirmation::Waiting,
        },
        _ => Confirmation::Waiting,
    }
}

/// The vault record's header is missing or fails its MAC (a break at seq 0).
pub const HEADER_REASON: &str = "The vault record's header doesn't verify.";

/// Reason for an unfinished verify (§3.8).
pub const INCOMPLETE_REASON: &str = "The vault record wasn't fully checked in time. Run the checks again.";

impl ChainCheck {
    /// An unfinished verify never reads pass; a break reads gap.
    pub fn status(&self) -> Status {
        match self {
            ChainCheck::Ok { .. } => Status::Pass,
            ChainCheck::BrokenAt { .. } => Status::Gap,
            ChainCheck::Incomplete { .. } | ChainCheck::Unknown { .. } => Status::Unknown,
        }
    }

    pub fn reason(&self) -> String {
        match self {
            ChainCheck::Ok { rows } => format!("The vault record's chain checks out ({rows} rows)."),
            ChainCheck::BrokenAt { seq: 0, kind: BreakKind::Changed } => HEADER_REASON.to_string(),
            ChainCheck::BrokenAt { seq, kind: BreakKind::Gap } => {
                format!("The vault record's chain is broken: row {seq} is missing.")
            }
            ChainCheck::BrokenAt { seq, kind: BreakKind::Changed } => {
                format!("The vault record's chain is broken: row {seq} was changed.")
            }
            ChainCheck::Incomplete { .. } => INCOMPLETE_REASON.to_string(),
            ChainCheck::Unknown { why: ChainUnknown::Locked } => {
                "The vault is locked, so its record couldn't be checked.".to_string()
            }
            ChainCheck::Unknown { why: ChainUnknown::NotOnThisBuild } => {
                "This server can't check the vault record yet.".to_string()
            }
            ChainCheck::Unknown { why: ChainUnknown::ReadFailed } => {
                "The vault record couldn't be read.".to_string()
            }
        }
    }

    /// The detail line: "check incomplete (N of M rows)".
    pub fn detail(&self) -> Option<String> {
        match self {
            ChainCheck::Incomplete { checked, total } => Some(format!("check incomplete ({checked} of {total} rows)")),
            _ => None,
        }
    }

    /// Facts for the evidence item (N and M go in facts).
    pub fn facts(&self) -> Value {
        match self {
            ChainCheck::Ok { rows } => json!({"result": "ok", "rows": rows}),
            ChainCheck::BrokenAt { seq, kind } => json!({
                "result": "broken",
                "brokenAt": seq,
                "kind": match kind { BreakKind::Gap => "gap", BreakKind::Changed => "changed" },
            }),
            ChainCheck::Incomplete { checked, total } => json!({"result": "incomplete", "checked": checked, "total": total}),
            ChainCheck::Unknown { why } => json!({
                "result": "unknown",
                "why": match why {
                    ChainUnknown::Locked => "locked",
                    ChainUnknown::NotOnThisBuild => "not_on_this_build",
                    ChainUnknown::ReadFailed => "read_failed",
                },
            }),
        }
    }
}

/// The vault chain verify, run inside `k2-vault` on a read-only snapshot.
/// Implementations must stop by `deadline` and return
/// [`ChainCheck::Incomplete`] rather than run on; each run starts from the
/// first row.
pub trait VaultChainCheck: Send + Sync {
    fn verify_audit_chain_at(&self, deadline: Instant) -> ChainCheck;

    /// The vault's own full audit check, last run (S-1): metadata only,
    /// no key and no row. `None`: none yet, the vault is locked, or this
    /// build can't tell (then a walk's `Ok` is never a pass).
    fn last_full_check(&self) -> Option<VaultFullCheck> {
        None
    }
}

/// Not wired on this build: unknown.
pub struct NoVaultChainCheck;

impl VaultChainCheck for NoVaultChainCheck {
    fn verify_audit_chain_at(&self, _deadline: Instant) -> ChainCheck {
        ChainCheck::Unknown { why: ChainUnknown::NotOnThisBuild }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §3.8: ok passes, a break is gap, an unfinished verify is unknown with
    /// "check incomplete (N of M rows)" and N, M in facts.
    #[test]
    fn chain_results_map_to_status() {
        assert_eq!(ChainCheck::Ok { rows: 9 }.status(), Status::Pass);
        let broken = ChainCheck::BrokenAt { seq: 41, kind: BreakKind::Changed };
        assert_eq!(broken.status(), Status::Gap);
        assert!(broken.reason().contains("41"));
        let inc = ChainCheck::Incomplete { checked: 10_000, total: 25_000 };
        assert_eq!(inc.status(), Status::Unknown);
        assert_eq!(inc.reason(), INCOMPLETE_REASON);
        assert_eq!(inc.detail().as_deref(), Some("check incomplete (10000 of 25000 rows)"));
        assert_eq!(inc.facts()["checked"], 10_000);
        assert_eq!(inc.facts()["total"], 25_000);
        let none = NoVaultChainCheck.verify_audit_chain_at(Instant::now());
        assert_eq!(none.status(), Status::Unknown);
        assert_eq!(NoVaultChainCheck.last_full_check(), None);
    }

    /// Cosmetic (Steward): a missing or bad header (a break at seq 0)
    /// reads as the header, never as "row 0 was changed".
    #[test]
    fn a_bad_header_reads_as_the_header() {
        let r = ChainCheck::BrokenAt { seq: 0, kind: BreakKind::Changed }.reason();
        assert_eq!(r, "The vault record's header doesn't verify.");
        assert!(!r.contains("row 0"), "{r}");
        assert!(ChainCheck::BrokenAt { seq: 7, kind: BreakKind::Changed }.reason().contains("row 7 was changed"));
    }

    /// S-1: only a full check that started after the walk finished counts.
    #[test]
    fn only_a_full_check_started_after_the_walk_confirms_it() {
        let before = Instant::now();
        let walk = before + std::time::Duration::from_millis(5);
        let after = walk + std::time::Duration::from_millis(5);
        let at = |started, outcome| Some(VaultFullCheck { started, outcome });
        assert_eq!(confirm_walk(walk, at(after, FullCheckOutcome::Clean)), Confirmation::Clean);
        assert_eq!(confirm_walk(walk, at(after, FullCheckOutcome::Tamper { seq: 9 })), Confirmation::Tamper { seq: 9 });
        assert_eq!(confirm_walk(walk, at(after, FullCheckOutcome::Failed)), Confirmation::Waiting);
        assert_eq!(confirm_walk(walk, at(before, FullCheckOutcome::Clean)), Confirmation::Waiting, "started before the walk finished");
        assert_eq!(confirm_walk(walk, at(walk, FullCheckOutcome::Clean)), Confirmation::Waiting, "started as the walk finished");
        assert_eq!(confirm_walk(walk, None), Confirmation::Waiting);
    }
}
