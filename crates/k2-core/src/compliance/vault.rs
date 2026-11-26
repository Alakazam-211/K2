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
    }
}
