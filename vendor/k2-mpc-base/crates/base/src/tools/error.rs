//! Tool errors and the exit codes every verb maps to, in one place.

use crate::session::SessionError;

/// Exit codes (one table for every verb).
pub mod exit {
    /// Success. For `diff`: no differences.
    pub const OK: u8 = 0;
    /// The tool's own "no": grep found nothing, a patch didn't apply, diff found
    /// differences, a write conflicted.
    pub const NO: u8 = 1;
    /// Bad usage, an unsupported flag, a refused command (`sed e/w/r/R/W`, a backup
    /// suffix, a backreference in a pattern).
    pub const USAGE: u8 = 2;
    /// Refused: the caller lacks the right.
    pub const REFUSED: u8 = 3;
    /// Not found: no such doc, or live editing is off for it.
    pub const NOT_FOUND: u8 = 4;
    /// Held: a permission card pending or `approvals_backlog` (the same code as usage).
    pub const HELD: u8 = 2;
    /// Leased by someone else (tier 0), or claimed by someone else (amendment 13: a new
    /// overlapping claim, or an agent's edit under `ClaimPolicy::Respect`). The same
    /// meaning: another participant holds it for now; retry after the time left, or wait.
    pub const LEASED: u8 = 5;
    /// The store is unavailable (disk full, fsync failure): nothing acked.
    pub const STORE: u8 = 6;
    /// Link lost mid-verb (federation; the host's).
    pub const LINK_LOST: u8 = 7;
    /// Too old: `revert_too_old`, `base_expired`. Never retry the same request.
    pub const TOO_OLD: u8 = 8;
}

/// Why a tool call was refused before it changed anything. Every variant exits 2
/// ([`ToolError::exit`]); nothing is ever applied.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ToolError {
    /// A flag, command or syntax outside the supported subset. `hint` says what to use.
    #[error("{flag}: not supported ({hint})")]
    Unsupported { flag: String, hint: String },
    /// Supported syntax the tools refuse on purpose: `sed` commands that touch other files
    /// or run commands (`e`, `w`, `r`, `R`, `W`), backup suffixes (`-i.bak`: versions replace
    /// backups), backreferences in a pattern.
    #[error("{what}: refused ({reason})")]
    Refused { what: String, reason: String },
    /// Bad usage: a missing operand, a bad number, a malformed script, pattern or patch.
    #[error("{0}")]
    Usage(String),
    /// The call would exceed a bound (output size, regex size, work).
    #[error("limit: {0}")]
    Limit(String),
    /// An address refused with its own id and details (`crate::addr`): an ambiguous name or
    /// value (`MPC-E170`, `details.candidates`). Its message is the verb's own line. Made by
    /// [`ToolError::address`], for exit-2 ids only.
    #[error("{}", .0.message())]
    Address(Box<crate::errors::ErrorReport>),
}

impl ToolError {
    /// The exit code: always [`exit::USAGE`] (2).
    pub fn exit(&self) -> u8 {
        exit::USAGE
    }

    /// [`ToolError::Unsupported`] (for packs' own verbs too).
    pub fn unsupported(flag: impl Into<String>, hint: impl Into<String>) -> Self {
        ToolError::Unsupported {
            flag: flag.into(),
            hint: hint.into(),
        }
    }

    /// [`ToolError::Refused`].
    pub fn refused(what: impl Into<String>, reason: impl Into<String>) -> Self {
        ToolError::Refused {
            what: what.into(),
            reason: reason.into(),
        }
    }

    /// [`ToolError::Usage`].
    pub fn usage(msg: impl Into<String>) -> Self {
        ToolError::Usage(msg.into())
    }

    /// [`ToolError::Address`]: `report` is an address refusal whose id exits 2
    /// ([`crate::addr::ambiguous`]); any other id is a kit bug and panics.
    pub fn address(report: crate::errors::ErrorReport) -> Self {
        assert_eq!(
            report.exit(),
            exit::USAGE,
            "{}: an address refusal through ToolError exits 2",
            report.id()
        );
        ToolError::Address(Box::new(report))
    }
}

/// Error from [`crate::session::Session::run_tool`]: the tool refused the call, or the
/// session did. Nothing was applied either way.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolRunError {
    #[error(transparent)]
    Tool(#[from] ToolError),
    #[error(transparent)]
    Session(#[from] SessionError),
}

impl ToolRunError {
    /// The exit code for this error (see [`session_exit`]).
    pub fn exit(&self) -> u8 {
        match self {
            ToolRunError::Tool(e) => e.exit(),
            ToolRunError::Session(e) => session_exit(e),
        }
    }
}

/// The exit code for a session error: the requirements' one table (`docs/SESSIONS.md`).
/// Total: every variant is listed, so a new one doesn't compile until it is mapped.
///
/// Anything that says "the thing you named doesn't exist" (a doc, version, change, approval,
/// blob or blob space) is **4**, wherever it comes from (the session, the store, the blob
/// store); real store failures (I/O, a damaged record, a newer format, the lock) are **6**
/// (`store_exit`).
pub fn session_exit(e: &SessionError) -> u8 {
    use crate::blob::BlobError;
    // the plant: a native refusal's exit moved off its standard twin's
    if crate::beta_plant::planted("native-exit-drift")
        && matches!(e, SessionError::NativeNoTier0 { .. })
    {
        return exit::USAGE;
    }
    match e {
        SessionError::Forbidden { .. }
        | SessionError::NotCommentAuthor { .. }
        | SessionError::Watching { .. }
        | SessionError::Doc(crate::doc::DocError::Unaccepted | crate::doc::DocError::Quarantined) => {
            exit::REFUSED
        }
        SessionError::NotFound(_)
        | SessionError::Declined(_)
        | SessionError::PackMismatch { .. }
        | SessionError::NoSuchChange(_)
        | SessionError::VersionNoCarrier { .. }
        | SessionError::NoApproval { .. }
        | SessionError::NoBlobStore
        | SessionError::NotIndexed { .. }
        | SessionError::NoAnnotation { .. }
        | SessionError::Deleted
        | SessionError::NoClaim(_)
        | SessionError::UnknownElem { .. }
        | SessionError::BlobRefUnknown { .. }
        | SessionError::OpenedUnknown { .. }
        | SessionError::NativeNoTier0 { .. }
        | SessionError::Blob(BlobError::CacheKeyDestroyed { .. })
        | SessionError::Blob(BlobError::NotFound(_) | BlobError::TooLarge { .. }) => {
            exit::NOT_FOUND
        }
        SessionError::NotJoined { .. }
        | SessionError::RateLimited { .. }
        | SessionError::BadParticipant(_)
        | SessionError::BadPosition(_)
        | SessionError::LinesUnknown { .. }
        | SessionError::BadEdit(_)
        | SessionError::BadApproval(_)
        | SessionError::BadPath(_)
        | SessionError::SaveTicketInvalid
        | SessionError::NoLease
        | SessionError::BadClaim(_)
        | SessionError::SelectionTooLarge { .. }
        | SessionError::AtLimit { .. }
        | SessionError::KeyedAtLimit { .. }
        | SessionError::PackRefused(_)
        | SessionError::BaseUnrendered { .. }
        | SessionError::NeedsBase
        | SessionError::IndexUnsupported
        | SessionError::AgentWriteRefused
        | SessionError::NeedsLease { .. }
        | SessionError::BaseWeakKey { .. }
        | SessionError::BadPlan { .. }
        | SessionError::Strayed { .. }
        | SessionError::OutputUnreadable { .. }
        | SessionError::VerbTooLarge { .. }
        | SessionError::RevertUnsupported { .. }
        | SessionError::BadAnnotation(_)
        | SessionError::AnnotationCap { .. }
        | SessionError::WritersFull { .. }
        | SessionError::KeyNotOwn { .. }
        | SessionError::KeySpaceFull { .. }
        | SessionError::OpenedNoFile
        | SessionError::NativeBetaOff
        | SessionError::EngineSwitchMismatch { .. }
        | SessionError::EngineSwitchPending
        | SessionError::EngineSwitchNonePending
        | SessionError::EngineSwitchBetaOff
        | SessionError::NativeTextCap { .. }
        | SessionError::LiveFileCap { .. }
        | SessionError::Doc(_) => exit::USAGE,
        SessionError::Held { .. } | SessionError::ClaimContended { .. } => exit::HELD,
        SessionError::Leased { .. }
        | SessionError::Claimed { .. }
        | SessionError::ElemsClaimed(_)
        | SessionError::NodesClaimed(_)
        | SessionError::HoldUnindexable { .. } => exit::LEASED,
        SessionError::IndexRead(r) => r.exit(),
        SessionError::Store(e) | SessionError::Blob(BlobError::Store(e)) => store_exit(e),
        SessionError::EngineMismatch { .. }
        | SessionError::NativeEngineMissing { .. }
        | SessionError::EngineSwitchNeedsEngine { .. } => exit::STORE,
        SessionError::RevertTooOld { .. }
        | SessionError::BaseExpired { .. }
        | SessionError::OpenedGone { .. } => exit::TOO_OLD,
        SessionError::Stale { .. }
        | SessionError::NotAsPreviewed { .. }
        | SessionError::KeysReissued { .. }
        | SessionError::BaseAcrossUnprovenSave { .. }
        | SessionError::BaseMoved { .. }
        | SessionError::RevertConflict { .. }
        | SessionError::IndexPending { .. }
        | SessionError::FacetConflict(_)
        | SessionError::Disk(_)
        | SessionError::SaveMismatch { .. }
        | SessionError::Blob(_)
        | SessionError::Pack(_)
        | SessionError::PairingMismatch { .. }
        | SessionError::Unloaded
        | SessionError::Released
        | SessionError::Closed { .. }
        | SessionError::EngineSwitchBusy { .. }
        | SessionError::Broken(_) => exit::NO,
    }
}

/// The exit code for a store error (inside [`SessionError::Store`], or the blob store's
/// `BlobError::Store`): **4** when the thing named doesn't exist (no doc,
/// version, approval, blob or blob space; a purged version), **2** for the current blob
/// version (purge: write or restore another first), **6** for real store failures.
fn store_exit(e: &crate::store::StoreError) -> u8 {
    use crate::store::StoreError as S;
    match e {
        S::NoDoc(_)
        | S::NoVersion(..)
        | S::NoApproval(..)
        | S::NoBlobSpace
        | S::NoBlob(_)
        | S::BlobRefUnknown(_)
        | S::PurgedVersion(..) => exit::NOT_FOUND,
        // an engine switch's refusals at the store: the session's own exits
        S::CurrentVersion(..) | S::SwitchPending { .. } | S::SwitchNonePending { .. } => {
            exit::USAGE
        }
        S::MarksLost(_) => exit::TOO_OLD,
        // grouped commits: the store is reopened at the next tick or flush; retry (and a
        // switch whose store's salt was made meanwhile)
        S::Recovering | S::SwitchSaltMade { .. } => exit::NO,
        S::Db(_)
        | S::Newer { .. }
        | S::NeverWritten { .. }
        | S::UnknownFeatures { .. }
        | S::NativeWithoutEngine
        | S::RewriteNewer { .. }
        | S::ForeignEngine { .. }
        | S::NativeEngineMissing { .. }
        | S::SwitchNeedsEngine { .. }
        | S::NativeFormatUnread { .. }
        | S::NativeSnapshotRefused { .. }
        | S::EntryEngineRefused { .. }
        | S::EngineStampRefused { .. }
        | S::NonceReused { .. }
        | S::PurgeDocOpen { .. }
        | S::CutPendingRecords { .. }
        | S::CutDocOpen { .. }
        | S::NewerData { .. }
        | S::Corrupt(_)
        | S::ClockOverflow(_)
        | S::KeyTaken(_)
        | S::Locked
        | S::NamedVersion(..)
        | S::KeyChange
        | S::LogMoved(..)
        | S::NoRandom(_)
        | S::ChunkGone
        | S::ChunkedPurge => exit::STORE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Need, SessionError};

    /// One table. `session_exit` lists every variant (a new one doesn't compile
    /// until mapped); this pins the codes.
    #[test]
    fn exit_code_table_is_total() {
        use crate::blob::BlobError;
        use crate::store::StoreError as S;
        let cases: Vec<(SessionError, u8)> = vec![
            (
                SessionError::Forbidden {
                    need: Need::History,
                },
                3,
            ),
            (SessionError::NoSuchChange(9), 4),
            (SessionError::VersionNoCarrier { version: 9 }, 4),
            (SessionError::Deleted, 4),
            (SessionError::NoBlobStore, 4),
            (SessionError::RateLimited { retry_after_ms: 1 }, 2),
            (
                SessionError::Held {
                    reason: "approvals_backlog",
                },
                2,
            ),
            (SessionError::NoLease, 2),
            (
                SessionError::Leased {
                    holder: "h".into(),
                    name: "H".into(),
                    expires_ms: 1,
                },
                5,
            ),
            (SessionError::Store(S::Locked), 6),
            (SessionError::Store(S::Recovering), 1),
            // purge: the current blob version is refused (2); a purged one is gone (4)
            (SessionError::Store(S::CurrentVersion(1, 2)), 2),
            (SessionError::Store(S::PurgedVersion(1, 2)), 4),
            (SessionError::RevertTooOld { seq: 1 }, 8),
            // a raw keyed write under a row or column the table doesn't know: as the grid
            // verbs' unknown key (MPC-E805)
            (
                SessionError::UnknownElem {
                    root: "rows",
                    key: "r2".into(),
                    dropped: None,
                },
                4,
            ),
            (
                SessionError::Stale {
                    expected: 1,
                    actual: 2,
                },
                1,
            ),
            (SessionError::Unloaded, 1),
            (SessionError::Closed { reason: "core_off" }, 1),
            (SessionError::BadApproval("x".into()), 2),
            (
                SessionError::NotJoined {
                    conn: crate::session::ConnId::fresh(),
                },
                2,
            ),
            (SessionError::Blob(BlobError::TooLarge { limit: 1 }), 4),
            (SessionError::Blob(BlobError::Damaged("ab".into())), 1),
            (SessionError::Blob(BlobError::Io("x".into())), 1),
            (SessionError::Blob(BlobError::NoRandom("x".into())), 1),
            (
                SessionError::Blob(BlobError::CacheKeyDestroyed { generation: 3 }),
                4,
            ),
            // amendment 13: claims
            (
                SessionError::Claimed {
                    id: crate::session::ClaimId::new(1),
                    by: "b".into(),
                    name: "B".into(),
                    lines: (1, 2),
                    remaining_ms: 5,
                    note: None,
                },
                5,
            ),
            (SessionError::NoClaim(None), 4),
            (
                SessionError::NoClaim(Some(crate::session::ClaimId::new(3))),
                4,
            ),
            (
                SessionError::ClaimContended {
                    id: crate::session::ClaimId::new(1),
                    waiters: 1,
                    remaining_ms: 5,
                },
                2,
            ),
            (SessionError::BadClaim("x".into()), 2),
            // switching a doc's engine (MPC-E191 to E196): busy is a retry; a refusal of the
            // call as asked is usage; an old copy this build can't restore is the store's
            (
                SessionError::EngineSwitchBusy {
                    why: "another live instance holds the doc".into(),
                },
                1,
            ),
            (
                SessionError::EngineSwitchMismatch {
                    check: crate::store::SwitchCheck::Commit,
                    root: None,
                },
                2,
            ),
            (SessionError::EngineSwitchPending, 2),
            (SessionError::EngineSwitchNonePending, 2),
            (
                SessionError::EngineSwitchNeedsEngine {
                    stored: "native".into(),
                    stored_format: 1,
                },
                6,
            ),
            (SessionError::EngineSwitchBetaOff, 2),
            (SessionError::Store(S::SwitchPending { doc: 3 }), 2),
            (SessionError::Store(S::SwitchNonePending { doc: 3 }), 2),
            (SessionError::Store(S::SwitchSaltMade { doc: 3 }), 1),
            (
                SessionError::Store(S::SwitchNeedsEngine {
                    doc: 3,
                    stored: "native".into(),
                    stored_format: 1,
                }),
                6,
            ),
        ];
        for (e, code) in cases {
            assert_eq!(session_exit(&e), code, "{e:?}");
        }
        assert_eq!(exit::TOO_OLD, 8);
    }

    /// v0.3.1: everything that means "the thing you named doesn't exist" exits 4 (not 6),
    /// from the session, the store or the blob store; real store failures stay 6.
    #[test]
    fn missing_things_exit_4_and_store_failures_exit_6() {
        use crate::blob::BlobError;
        use crate::store::{DocKey, StoreError as S};
        let missing: Vec<SessionError> = vec![
            SessionError::NotFound(DocKey {
                space: "s".into(),
                path: "p".into(),
            }),
            SessionError::NoSuchChange(3),
            SessionError::NoApproval { seq: 3 },
            SessionError::NoBlobStore,
            SessionError::Deleted,
            SessionError::Blob(BlobError::NotFound("ab".into())),
        ];
        let missing_in_store = [
            S::NoDoc(1),
            S::NoVersion(1, 2),
            S::NoApproval(1, 2),
            S::NoBlobSpace,
            S::NoBlob("ab".into()),
            S::BlobRefUnknown("ab".into()),
            S::PurgedVersion(1, 2),
        ];
        let failures = [
            S::Db("disk full".into()),
            S::Newer { found: 9 },
            S::NeverWritten { found: 7 },
            S::UnknownFeatures {
                found: 8,
                unknown: 1 << 5,
            },
            S::NativeWithoutEngine,
            S::RewriteNewer { found: 8 },
            S::ForeignEngine {
                stored: format!("{}-0.1", crate::engine::NATIVE_ENGINE_NAME),
                stored_format: 1,
            },
            S::NativeEngineMissing {
                stored: crate::engine::NATIVE_ENGINE_NAME.into(),
                stored_format: 1,
            },
            S::NonceReused { doc: 3 },
            S::PurgeDocOpen { doc: 3 },
            S::CutPendingRecords { doc: 3, changes: 2 },
            S::CutDocOpen { doc: 3 },
            S::NativeFormatUnread {
                stored: crate::engine::NATIVE_ENGINE_NAME.into(),
                found: 2,
                oldest: 1,
                newest: 1,
            },
            S::NativeSnapshotRefused {
                doc: 3,
                stored: crate::engine::NATIVE_ENGINE_NAME.into(),
                stored_format: 1,
            },
            S::EntryEngineRefused {
                doc: 3,
                entry: "Yrs",
                stored: crate::engine::NATIVE_ENGINE_NAME.into(),
                stored_format: 1,
            },
            S::EngineStampRefused {
                doc: 3,
                entry: "Yrs",
                asked: crate::engine::NATIVE_ENGINE_NAME.into(),
                asked_format: 1,
            },
            S::Corrupt("log entry"),
            S::ClockOverflow(1 << 32),
            S::KeyTaken(DocKey {
                space: "s".into(),
                path: "p".into(),
            }),
            S::Locked,
            S::NamedVersion(1, 2),
            S::KeyChange,
            S::LogMoved(1, 2, 3),
            S::NoRandom("x".into()),
            S::ChunkGone,
            S::ChunkedPurge,
        ];
        for e in &missing {
            assert_eq!(session_exit(e), exit::NOT_FOUND, "{e:?}");
        }
        for e in missing_in_store {
            assert_eq!(
                session_exit(&SessionError::Store(e.clone())),
                exit::NOT_FOUND,
                "Store({e:?})"
            );
            assert_eq!(
                session_exit(&SessionError::Blob(BlobError::Store(e.clone()))),
                exit::NOT_FOUND,
                "Blob(Store({e:?}))"
            );
        }
        for e in failures {
            assert_eq!(
                session_exit(&SessionError::Store(e.clone())),
                exit::STORE,
                "Store({e:?})"
            );
            assert_eq!(
                session_exit(&SessionError::Blob(BlobError::Store(e.clone()))),
                exit::STORE,
                "Blob(Store({e:?}))"
            );
        }
        assert_eq!(
            session_exit(&SessionError::Store(S::CurrentVersion(1, 2))),
            exit::USAGE
        );
    }
}
