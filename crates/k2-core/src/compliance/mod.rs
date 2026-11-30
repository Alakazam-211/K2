//! K5 SOC 2 report card, R0: the evidence store and the collector framework
//! (build pack `build-k5-report-card-r0-v1` §2, §3, §8; items B-1, B-2).
//!
//! **Off by default.** `compliance.enabled` (Owner only) is false on every
//! server until the Owner turns it on. While it is off the scheduler never
//! starts, nothing is written to `~/.k2/compliance/` (the folder isn't
//! created), and the only thing that runs is an on-demand, in-memory run
//! ([`RunRequest::ephemeral`]) when someone opens the report card. Turning it
//! off again stops the scheduler and keeps the evidence already stored.
//!
//! - [`store`]: `~/.k2/compliance/` (`compliance.db` plus sha256-addressed
//!   blobs), prune and retention (§2.6), and the purge's storage side (§2.7).
//! - [`framework`]: the [`Collector`] trait (`collect` reads, `evaluate` is
//!   pure), the check definitions and the result shape.
//! - [`runner`]: the [`Engine`]: one run at a time, collectors on their own
//!   threads (at most 4 at once), per-collector timeouts, `catch_unwind`, a
//!   5 minute run cap. A failing collector reads unknown and never fails the
//!   run.
//! - [`schedule`]: daily at 03:00 local plus jitter, 5 minutes after start
//!   when the last full run is over 24 h old; only while enabled.
//! - [`follow_up`]: the one-check follow-up runs a collector asks for
//!   (S-1), at most [`framework::MAX_FOLLOW_UPS`] in a row; only while
//!   enabled.
//! - [`view`]: staleness applied on every read, roll-up, the §3.5 JSON shape.
//! - [`fence`]: live fence state and the self-reported rule (§3.6).
//! - [`vault`]: the metadata-only vault reader and the vault chain-check
//!   interface (§3.8); the real `k2-vault` calls are a later item.
//! - [`collectors`]: the R0 collectors (§4, B-3) and [`r0_collectors`], the
//!   one list the daemon registers.
//! - [`redact`]: framework-level redaction (§2.5): JSON allow-lists, home
//!   paths as `~/…`, whole-component path matching, the `SELECT *` lint.
//!
//! Nothing here depends on the permission-card tiers (general / admin);
//! nothing here makes a compliance claim. R0 evidence is an
//! [`LABEL_UNSIGNED`] snapshot.

pub mod collectors;
pub mod fence;
pub mod follow_up;
pub mod framework;
pub mod redact;
pub mod runner;
pub mod schedule;
pub mod store;
pub mod vault;
pub mod view;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_follow_up;

pub use crate::app_settings::ComplianceSettings;
pub use collectors::{
    nft_input_policy_via_helper, os_command_in_daemon, r0_collectors, sudo_list_in_daemon, DaemonReads, NftFailure, NftRead,
    NoDaemonReads, OsCommand, OsOutput, SudoListOutput, SudoRequest, TunnelFlags, COMPLIANCE_MIN_PROTOCOL,
    NFT_INPUT_POLICY_ARGV, SUDO_REQUEST,
};
pub use fence::{AgentFence, FenceSnapshot, FenceSource, FenceState, LiveSession, NoFenceSource, SessionKind};
pub use framework::{
    CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx, Platform, Subject, MAX_FOLLOW_UPS,
};
pub use runner::{Engine, EngineError, FollowUp, FollowUpSink, OwnerSplit, RunEnv, RunLimits, RunOutcome, RunRequest, RunScope, RunStart};
pub use schedule::Scheduler;
pub use store::{
    EvidenceRow, PruneReport, PurgeCounts, PurgeError, PurgeReason, PurgeRecord, PurgeRequest, PurgeScope,
    PurgeState, RunRow, Store, StoreError, StoredResult,
};
pub use vault::{
    confirm_walk, BreakKind, ChainCheck, ChainUnknown, Confirmation, FullCheckOutcome, GrantMeta, NoVaultChainCheck, NoVaultMeta,
    VaultChainCheck, VaultFullCheck, VaultMetaReader, VaultStatusMeta,
};
pub use view::{build_card, build_check_view, effective_status, CheckView, ItemView};

/// The folder under the K2 home: `~/.k2/compliance`.
pub const DIR_NAME: &str = "compliance";
/// Every R0 evidence item carries this label (no signing until the ledger).
pub const LABEL_UNSIGNED: &str = "unsigned snapshot";

/// `~/.k2/compliance` (not created here).
pub fn default_root() -> std::path::PathBuf {
    crate::paths::k2_home().join(DIR_NAME)
}

/// Unix ms now.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Unix ms as RFC 3339 UTC with `Z`, second precision (route JSON times).
pub fn rfc3339(ms: i64) -> String {
    use chrono::TimeZone;
    match chrono::Utc.timestamp_millis_opt(ms).single() {
        Some(t) => t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        None => String::new(),
    }
}

macro_rules! wire_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
        pub enum $name { $($(#[$vm])* #[serde(rename = $s)] $v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub fn as_str(self) -> &'static str { match self { $($name::$v => $s),+ } }
            pub fn from_wire(s: &str) -> Option<Self> { match s { $($s => Some($name::$v),)+ _ => None } }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.as_str()) }
        }
    };
}
pub(crate) use wire_enum;

wire_enum!(
    /// A card area (§2.3 `area`).
    Area {
        Access => "access",
        Change => "change",
        Logging => "logging",
        Backups => "backups",
        Patching => "patching",
        Encryption => "encryption",
        Availability => "availability",
        Agents => "agents",
        Vendors => "vendors",
    }
);

wire_enum!(
    /// A check's status. R0 has only these three; there is no `n/a`.
    Status {
        Pass => "pass",
        Gap => "gap",
        Unknown => "unknown",
    }
);

impl Status {
    /// Roll-up order: gap > unknown > pass.
    fn rank(self) -> u8 {
        match self {
            Status::Pass => 0,
            Status::Unknown => 1,
            Status::Gap => 2,
        }
    }

    /// The worse of two statuses.
    pub fn worst(self, other: Status) -> Status {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }
}

/// The worst status of `statuses`; pass when there are none (a check with
/// no items reads pass with a reason, §3.5).
pub fn rollup(statuses: impl IntoIterator<Item = Status>) -> Status {
    statuses.into_iter().fold(Status::Pass, Status::worst)
}

wire_enum!(
    /// What a result line is about (§2.4 `subject_kind`).
    SubjectKind {
        Server => "server",
        Login => "login",
        Agent => "agent",
        Tool => "tool",
        Store => "store",
        Grant => "grant",
        Vendor => "vendor",
    }
);

wire_enum!(
    /// Where evidence was read from (§2.3 `source_kind`).
    SourceKind {
        File => "file",
        Table => "table",
        Route => "route",
        Function => "function",
        Command => "command",
        Constant => "constant",
    }
);

wire_enum!(
    /// How a collector run ended (§2.3 `outcome`).
    Outcome {
        Ok => "ok",
        Failed => "failed",
        Timeout => "timeout",
        /// The source isn't on this build or this server.
        Unavailable => "unavailable",
    }
);

wire_enum!(
    /// Why a run happened (§2.2 `trigger`).
    Trigger {
        Schedule => "schedule",
        Startup => "startup",
        Manual => "manual",
        /// A one-check follow-up the framework queued after a run (S-1).
        FollowUp => "follow-up",
        Prune => "prune",
        Purge => "purge",
    }
);

wire_enum!(
    /// A run's state (§2.2 `state`).
    RunState {
        Running => "running",
        Ok => "ok",
        /// Some collectors failed.
        Partial => "partial",
        Failed => "failed",
    }
);

wire_enum!(
    /// Who owns a check (PRD §3.3, pack §3.7).
    OwnerLabel {
        /// K2 collects it.
        Platform => "platform",
        Operator => "operator",
        Inherited => "inherited",
        /// On a server Alakazam rents to a client: Alakazam's part.
        Alakazam => "alakazam",
        /// On a server Alakazam rents to a client: the client's part.
        Client => "client",
    }
);

wire_enum!(
    /// Whether this server is self-hosted or rented to a client (§3.7). The
    /// daemon decides it from the root-owned hosted-claim marker and hands it
    /// in; k2-core never reads the marker itself.
    OwnerMode {
        SelfHosted => "self",
        Hosted => "hosted",
    }
);
