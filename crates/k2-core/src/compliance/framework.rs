//! The collector contract (pack §3.1, §3.5).
//!
//! A [`Collector`] has two halves: [`Collector::collect`] reads one source
//! and returns already-redacted raw bytes plus parsed facts;
//! [`Collector::evaluate`] is pure (facts in, results out, no I/O), so every
//! rule is tested from fixtures. The runner builds the evidence item from
//! [`Collected`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::fence::FenceSnapshot;
use super::vault::{VaultChainCheck, VaultMetaReader};
use super::{Area, OwnerLabel, OwnerMode, SourceKind, Status, SubjectKind};
use crate::app_settings::AppSettings;

/// Default per-collector timeout (§3.3).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Default freshness window for daily collectors: 24 h + 2 h grace (§3.4).
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(26 * 3600);
/// `busy_timeout` on the read-only `k2.db` connection (§3.1).
pub const K2_DB_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
/// Follow-up runs one first run may lead to, in a row (S-1): each run asks
/// for at most one, and the second follow-up asks for none.
pub const MAX_FOLLOW_UPS: u8 = 2;

/// One check on the card.
#[derive(Clone, Copy, Debug)]
pub struct CheckDef {
    /// `access.mfa_admins`
    pub id: &'static str,
    pub area: Area,
    /// Agents only: `setup` | `use` | `build`.
    pub group: Option<&'static str>,
    pub title: &'static str,
    /// TSC criteria, e.g. `["CC6.1"]`.
    pub criteria: &'static [&'static str],
    /// Label on a self-hosted server (every R0 check: `platform`).
    pub owner_self: OwnerLabel,
    /// Label on a server Alakazam rents to a client.
    pub owner_hosted: OwnerLabel,
    /// Default fix line (a result may override it).
    pub fix: &'static str,
}

impl CheckDef {
    /// The owner label for this server (§3.7).
    pub fn owner_label(&self, mode: OwnerMode) -> OwnerLabel {
        match mode {
            OwnerMode::SelfHosted => self.owner_self,
            OwnerMode::Hosted => self.owner_hosted,
        }
    }
}

/// Where this daemon runs. The fence is Linux only, so every macOS session
/// is unfenced (§3.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Other
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::MacOs => "macos",
            Platform::Linux => "linux",
            Platform::Windows => "windows",
            Platform::Other => "other",
        }
    }
}

/// Why a collector failed. A fixed list: the `error` column, route errors and
/// CLI errors are built only from these codes and `'static` messages, so raw
/// stderr, SQL error text and file contents can never reach them (R-9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// The source isn't on this build or server (outcome `unavailable`).
    SourceMissing,
    ReadFailed,
    ParseFailed,
    QueryFailed,
    CommandFailed,
    VaultLocked,
    /// The collector ran past its timeout (outcome `timeout`).
    Timeout,
    /// The run hit its 5 minute cap before the collector finished.
    RunCap,
    /// `collect` panicked.
    Panic,
    /// `evaluate` panicked.
    EvaluatePanic,
    /// The recorded query failed the `SELECT *` lint (R-6).
    Lint,
    /// The framework couldn't start or store the collector.
    Internal,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::SourceMissing => "source_missing",
            ErrorCode::ReadFailed => "read_failed",
            ErrorCode::ParseFailed => "parse_failed",
            ErrorCode::QueryFailed => "query_failed",
            ErrorCode::CommandFailed => "command_failed",
            ErrorCode::VaultLocked => "vault_locked",
            ErrorCode::Timeout => "timeout",
            ErrorCode::RunCap => "run_cap",
            ErrorCode::Panic => "panic",
            ErrorCode::EvaluatePanic => "evaluate_panic",
            ErrorCode::Lint => "lint",
            ErrorCode::Internal => "internal",
        }
    }

    /// The evidence `outcome` this code is stored with.
    pub fn outcome(self) -> super::Outcome {
        match self {
            ErrorCode::SourceMissing => super::Outcome::Unavailable,
            ErrorCode::Timeout | ErrorCode::RunCap => super::Outcome::Timeout,
            _ => super::Outcome::Failed,
        }
    }
}

/// A collector's failure: a code and a fixed message. The message is
/// `'static` on purpose (R-9): no runtime text can be put in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollectError {
    pub code: ErrorCode,
    pub message: &'static str,
}

impl CollectError {
    pub const fn new(code: ErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }

    /// The source isn't on this build or server.
    pub const fn unavailable(message: &'static str) -> Self {
        Self::new(ErrorCode::SourceMissing, message)
    }

    /// The `error` column text: `<code>: <message>`.
    pub fn column_text(&self) -> String {
        format!("{}: {}", self.code.as_str(), self.message)
    }
}

impl std::fmt::Display for CollectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.column_text())
    }
}

/// What [`Collector::collect`] returns.
#[derive(Clone, Debug)]
pub struct Collected {
    /// Raw evidence bytes, already redacted (§2.5).
    pub raw: Vec<u8>,
    /// `application/json` or `text/plain`.
    pub media_type: &'static str,
    /// The exact read, re-runnable (named columns only, R-6).
    pub query: String,
    pub source_kind: SourceKind,
    /// e.g. `~/.k2/connect-users.json`, `k2.db:permission_requests`.
    pub source_ref: String,
    /// Parsed facts.
    pub facts: Value,
    /// Field paths dropped or hashed (R-7).
    pub redactions: Vec<String>,
    /// Period covered, for a log source: (start, end) unix ms.
    pub window: Option<(i64, i64)>,
}

/// A collector: one source, one evidence item per run, results for its
/// checks.
pub trait Collector: Send + Sync {
    /// `access.users`
    fn id(&self) -> &'static str;
    /// Bumped when the rules change; older evidence then reads unknown.
    fn version(&self) -> u32;
    fn area(&self) -> Area;
    /// Freshness window (default 26 h).
    fn window(&self) -> Duration {
        DEFAULT_WINDOW
    }
    fn timeout(&self) -> Duration {
        DEFAULT_TIMEOUT
    }
    fn checks(&self) -> &'static [CheckDef];
    /// Read the source. Returns raw bytes (already redacted) and parsed facts.
    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError>;
    /// Pure: facts (+ facts from other collectors) -> results. No I/O. Every
    /// check in [`Collector::checks`] must get at least one result; a check
    /// left without one reads unknown.
    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult>;
    /// Pure, from this run's facts: ask for one follow-up run of this
    /// collector's checks this long after the run (S-1: the vault chain
    /// waiting for the vault's own check). Persisted runs only; the
    /// runner drops it once [`MAX_FOLLOW_UPS`] follow-ups have run, and
    /// the scheduler drops it while compliance is off. Default: none.
    fn follow_up_after(&self, _facts: &Value) -> Option<Duration> {
        None
    }
    /// Whether this collector's results depend on the owner split (a
    /// rented server reads its operations login differently). While the
    /// split is unknown, none of its checks shows a pass.
    fn depends_on_owner_split(&self) -> bool {
        false
    }

    /// An item whose owner label differs from its check's, e.g. the
    /// `k2cloud` login on a hosted server (§4.1: labelled `alakazam` while
    /// `access.named_logins` is `client`). Derived from the binary's rules
    /// on every read, never stored. Default: none.
    fn item_owner(&self, _check_id: &str, _kind: SubjectKind, _subject_name: &str, _mode: OwnerMode) -> Option<OwnerLabel> {
        None
    }
}

/// What a collector may read (§3.1). One per collector per run; it carries
/// that collector's deadline.
pub struct CollectCtx {
    /// The K2 home (`~/.k2`).
    pub k2_home: PathBuf,
    pub now_ms: i64,
    pub platform: Platform,
    pub settings: Arc<AppSettings>,
    pub owner_mode: OwnerMode,
    /// The daemon's start time, read in-daemon (C-6), when the daemon gave it.
    pub daemon_started_at_ms: Option<i64>,
    /// Metadata only: no decrypt method, no key (R-1).
    pub vault_meta: Arc<dyn VaultMetaReader>,
    /// The vault chain check on a read-only snapshot inside `k2-vault` (§3.8).
    pub vault_chain: Arc<dyn VaultChainCheck>,
    /// Live session fence state, read once per run (§3.6).
    pub fence: Arc<FenceSnapshot>,
    /// 0 for a first run; n for the nth follow-up in a row (S-1), at most
    /// [`MAX_FOLLOW_UPS`].
    pub follow_up: u8,
    deadline: Instant,
    interrupts: Mutex<Vec<rusqlite::InterruptHandle>>,
}

impl CollectCtx {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        k2_home: PathBuf,
        now_ms: i64,
        platform: Platform,
        settings: Arc<AppSettings>,
        owner_mode: OwnerMode,
        daemon_started_at_ms: Option<i64>,
        vault_meta: Arc<dyn VaultMetaReader>,
        vault_chain: Arc<dyn VaultChainCheck>,
        fence: Arc<FenceSnapshot>,
        deadline: Instant,
    ) -> Self {
        Self {
            k2_home,
            now_ms,
            platform,
            settings,
            owner_mode,
            daemon_started_at_ms,
            vault_meta,
            vault_chain,
            fence,
            follow_up: 0,
            deadline,
            interrupts: Mutex::new(Vec::new()),
        }
    }

    /// The nth follow-up in a row (0: a first run).
    pub fn with_follow_up(mut self, n: u8) -> Self {
        self.follow_up = n;
        self
    }

    /// When this collector's time is up. Pass it to anything that can stop
    /// early (the vault chain check, subprocess waits).
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Time left before the deadline (zero once it has passed).
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// A read-only connection to `k2.db` (`mode=ro`, `busy_timeout` 2 s).
    /// The runner interrupts it at the deadline. A missing database is
    /// `source_missing`.
    pub fn open_k2_db(&self) -> Result<rusqlite::Connection, CollectError> {
        let path = crate::db::resolve_home_db_path(&self.k2_home);
        self.open_db_ro(&path)
    }

    /// A read-only connection to any SQLite file, registered for interrupt.
    pub fn open_db_ro(&self, path: &Path) -> Result<rusqlite::Connection, CollectError> {
        use rusqlite::OpenFlags;
        if !path.is_file() {
            return Err(CollectError::unavailable("the database isn't on this server"));
        }
        let conn = rusqlite::Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| CollectError::new(ErrorCode::ReadFailed, "couldn't open the database read-only"))?;
        conn.busy_timeout(K2_DB_BUSY_TIMEOUT)
            .map_err(|_| CollectError::new(ErrorCode::ReadFailed, "couldn't set the busy timeout"))?;
        if let Ok(mut v) = self.interrupts.lock() {
            v.push(conn.get_interrupt_handle());
        }
        Ok(conn)
    }

    /// Stop every SQLite read this collector has open (the runner calls it at
    /// the deadline).
    pub(crate) fn interrupt_all(&self) {
        if let Ok(v) = self.interrupts.lock() {
            for h in v.iter() {
                h.interrupt();
            }
        }
    }
}

/// What [`Collector::evaluate`] may use: no I/O.
pub struct EvalCtx {
    pub now_ms: i64,
    pub owner_mode: OwnerMode,
    pub settings: Arc<AppSettings>,
    pub fence: Arc<FenceSnapshot>,
    /// Facts of other collectors: collector id -> (evidence id, facts).
    others: HashMap<String, (String, Value)>,
    used: Mutex<Vec<String>>,
}

impl EvalCtx {
    /// A context for fixtures: self-hosted, default settings, fence unread.
    pub fn new(now_ms: i64) -> Self {
        Self {
            now_ms,
            owner_mode: OwnerMode::SelfHosted,
            settings: Arc::new(AppSettings::default()),
            fence: Arc::new(FenceSnapshot::unreadable(Platform::current())),
            others: HashMap::new(),
            used: Mutex::new(Vec::new()),
        }
    }

    pub fn with_owner_mode(mut self, mode: OwnerMode) -> Self {
        self.owner_mode = mode;
        self
    }

    pub fn with_settings(mut self, settings: Arc<AppSettings>) -> Self {
        self.settings = settings;
        self
    }

    pub fn with_fence(mut self, fence: Arc<FenceSnapshot>) -> Self {
        self.fence = fence;
        self
    }

    /// Add another collector's facts (and the evidence id they came from).
    pub fn with_facts(mut self, collector_id: &str, evidence_id: &str, facts: Value) -> Self {
        self.others.insert(collector_id.to_string(), (evidence_id.to_string(), facts));
        self
    }

    /// Another collector's latest facts in this run. Reading them records
    /// that evidence id as related evidence on every result.
    pub fn facts_of(&self, collector_id: &str) -> Option<&Value> {
        let (ev, facts) = self.others.get(collector_id)?;
        if let Ok(mut used) = self.used.lock() {
            if !used.contains(ev) {
                used.push(ev.clone());
            }
        }
        Some(facts)
    }

    /// Evidence ids read through [`EvalCtx::facts_of`].
    pub fn related_evidence(&self) -> Vec<String> {
        self.used.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

/// What a result line is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub kind: SubjectKind,
    /// Workspace id, login id, app id; `-` for the server.
    pub id: String,
    pub name: String,
    /// The login that owns the subject (Member filtering); None for server
    /// lines.
    pub owner: Option<String>,
}

/// Subject id of a server line.
pub const SERVER_SUBJECT_ID: &str = "-";

impl Subject {
    pub fn server() -> Self {
        Self { kind: SubjectKind::Server, id: SERVER_SUBJECT_ID.to_string(), name: "This server".to_string(), owner: None }
    }

    pub fn new(kind: SubjectKind, id: impl Into<String>, name: impl Into<String>, owner: Option<String>) -> Self {
        Self { kind, id: id.into(), name: name.into(), owner }
    }
}

/// One result of [`Collector::evaluate`]: one check, one subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckResult {
    pub check_id: &'static str,
    pub subject: Subject,
    pub status: Status,
    /// One plain line.
    pub reason: String,
    /// Overrides the check's default fix line.
    pub fix: Option<String>,
    /// The subject is an unfenced agent, or the record is one an unfenced
    /// agent could write (§3.6).
    pub self_reported: bool,
}

impl CheckResult {
    /// A server line.
    pub fn server(check_id: &'static str, status: Status, reason: impl Into<String>) -> Self {
        Self::item(check_id, Subject::server(), status, reason)
    }

    pub fn item(check_id: &'static str, subject: Subject, status: Status, reason: impl Into<String>) -> Self {
        Self { check_id, subject, status, reason: reason.into(), fix: None, self_reported: false }
    }

    pub fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    pub fn with_self_reported(mut self, self_reported: bool) -> Self {
        self.self_reported = self_reported;
        self
    }
}

/// Reason for a self-reported record in the Agents area (B-6 / B-7 records).
pub const SELF_REPORTED_RECORD: &str = "Self-reported: agents that aren't fenced can write this record.";

/// Reason for a self-reported agent line whose rule holds.
pub fn self_reported_agent_reason(agent_name: &str) -> String {
    format!("Self-reported: `{agent_name}` isn't fenced, so it could have changed this record.")
}

/// The self-reported rule (§3.6): in the Agents area a self-reported item
/// can't pass. If its rule holds it reads unknown; a failing rule stays gap.
/// Other areas keep the status and show the label.
pub fn apply_self_reported(area: Area, r: &mut CheckResult) {
    if area != Area::Agents || !r.self_reported || r.status != Status::Pass {
        return;
    }
    r.status = Status::Unknown;
    r.reason = if r.subject.kind == SubjectKind::Agent {
        self_reported_agent_reason(&r.subject.name)
    } else {
        SELF_REPORTED_RECORD.to_string()
    };
}
