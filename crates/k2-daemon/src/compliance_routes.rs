//! The SOC 2 report card's daemon routes and wiring (build pack
//! `build-k5-report-card-r0-v1` §5, §1.4, §2.7; build item B-4).
//! **[Steward]**: the role filter and the purge.
//!
//! Routes (exact paths; ids go in `?id=`, the policy table matches exact
//! paths only):
//!
//! | Route | Method | Who |
//! |---|---|---|
//! | `/cli/compliance/card` | GET | Member and up; an agent passport (own lines) |
//! | `/cli/compliance/check?id=` | GET | same |
//! | `/cli/compliance/evidence?id=[&raw=1]` | GET | same; raw only for the Owner and Admins |
//! | `/cli/compliance/run` | POST | Owner, Admin; never a passport |
//! | `/cli/compliance/runs` | GET | Owner, Admin; never a passport |
//! | `/cli/compliance/settings` | POST | the Owner only |
//! | `/cli/compliance/purge` | POST | the Owner, plus a fresh vault confirm |
//! | `/cli/compliance/ledger`, `/auditors`, `/devices` | GET | Member and up: `{"available": false}` |
//!
//! - **Off by default** (§1.4). While `compliance.enabled` is off no
//!   scheduler runs and nothing is written to `~/.k2/compliance/`; `run`
//!   does an on-demand run that isn't saved and answers with the card.
//!   Only the Owner turns it on or off, through `settings` (an audited
//!   `compliance-setting` line); the generic settings write refuses the
//!   `compliance` key, and a settings reset leaves it as it is.
//! - **The owner token takes this computer's own user check** on every
//!   `settings` change (Steward F-2): any unfenced agent can read the owner
//!   token. It passes `connect_users_routes::owner_login_gate` (kind
//!   `compliance-setting`, bound to the exact change in its canonical form,
//!   `compliance-setting:enabled=false,retentionDays=365`: see
//!   `presence::compliance_setting_pairs`); its changes are audited as
//!   `owner-token+presence`. An Owner login doesn't take it.
//! - **Role filter** (§5.2): one function, [`filter_for`], from the caller
//!   the daemon validated, never from anything the caller sends. Every
//!   caller kind is named and the match has no wildcard arm, so a new kind
//!   fails to compile until it is placed. A Member sees the items whose
//!   `subject_owner` is their login id; an agent (and a shell tab started at
//!   a workspace root) sees its own workspace's agent items. Server-level
//!   checks and evidence are a 404 for both, with the same body as an id
//!   that doesn't exist. Own lines lose their weak-spot detail.
//! - **Purge** (§2.7): the Owner asks; the server stores the scope and
//!   builds the confirm text from it; nothing is deleted until the Owner
//!   sends `{purgeId, confirmToken}` (a fresh vault confirm for the
//!   `compliance-purge` action, bound to that purge id, single use, 60 s).
//!   No fallback while the vault is closed. The note never reaches
//!   `auth-audit.jsonl`. The confirm text starts with who asked and names
//!   no evidence id, so the 160-character sheet and phone card always
//!   show the owner-token warning (Steward F-1).
//! - **Evidence reads** for a Member or an agent are an allow-list:
//!   `{id, collector, collectedAt, staleAfter, outcome, selfReported,
//!   facts: null, raw: null, rawNote}`; nothing else of the row.
//! - **Agents** read the three GET routes (`session_token` `ALLOW_EXACT`,
//!   exact arms on the cell socket). `run`, `runs`, `settings` and `purge`
//!   are not agent verbs, and the handlers refuse a passport on them too.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use k2_core::compliance::{
    self as cc, rfc3339, rollup, Area, CheckView, Collector, ComplianceSettings, Engine, EngineError, Outcome, OwnerMode, OwnerSplit,
    PurgeError, PurgeReason, PurgeRecord, PurgeRequest, PurgeScope, PurgeState, RunEnv, RunOutcome, RunRequest, RunRow,
    RunScope, RunStart, RunState, Scheduler, Status, Store, SubjectKind, Trigger,
};
use k2_core::connect_users::Role;
use serde_json::{json, Map, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;
use crate::vault_routes::presence;
use k2_core::product_name;

pub const ROUTE_CARD: &str = "/cli/compliance/card";
pub const ROUTE_CHECK: &str = "/cli/compliance/check";
pub const ROUTE_EVIDENCE: &str = "/cli/compliance/evidence";
pub const ROUTE_RUN: &str = "/cli/compliance/run";
pub const ROUTE_RUNS: &str = "/cli/compliance/runs";
pub const ROUTE_SETTINGS: &str = "/cli/compliance/settings";
pub const ROUTE_PURGE: &str = "/cli/compliance/purge";
pub const ROUTE_LEDGER: &str = "/cli/compliance/ledger";
pub const ROUTE_AUDITORS: &str = "/cli/compliance/auditors";
pub const ROUTE_DEVICES: &str = "/cli/compliance/devices";

/// Every route this module answers.
pub const ROUTES: &[&str] = &[
    ROUTE_CARD,
    ROUTE_CHECK,
    ROUTE_EVIDENCE,
    ROUTE_RUN,
    ROUTE_RUNS,
    ROUTE_SETTINGS,
    ROUTE_PURGE,
    ROUTE_LEDGER,
    ROUTE_AUDITORS,
    ROUTE_DEVICES,
];

/// The POST-only routes (each handler starts `if !is_post { 405 }`).
pub const POST_ROUTES: &[&str] = &[ROUTE_RUN, ROUTE_SETTINGS, ROUTE_PURGE];

/// The agent verbs: exactly these reads (`ALLOW_EXACT`, cell arms). 0.47.2
/// (C-257): the three views not built yet answer an agent `{available:
/// false}` as they answer people. The run log, a run, the settings and a
/// purge never are.
pub const AGENT_ROUTES: &[&str] = &[ROUTE_CARD, ROUTE_CHECK, ROUTE_EVIDENCE, ROUTE_LEDGER, ROUTE_AUDITORS, ROUTE_DEVICES];

/// The vault confirm action a purge needs (in `vault_routes`'
/// `CONFIRM_ACTIONS`); the token is bound to the purge id.
pub const PURGE_CONFIRM_ACTION: &str = "compliance-purge";
/// `auth-audit.jsonl` event of a purge (request, confirm, refusal).
pub const PURGE_EVENT: &str = "compliance-purge";
/// `auth-audit.jsonl` event of the Owner's setting change.
pub const SETTING_EVENT: &str = "compliance-setting";
/// Who changed a setting with the owner token: only after this computer's
/// own user check.
pub const OWNER_TOKEN_PRESENCE: &str = crate::agent_principal::OWNER_TOKEN_PRESENCE;
/// The longest confirm text the vault's Touch ID sheet and the phone card
/// show whole.
pub const CONFIRM_SHOWN_CHARS: usize = 160;

/// Request bodies here are small.
pub const MAX_BODY: usize = 16 * 1024;
/// `runs?limit=` default and cap.
pub const RUNS_DEFAULT: u32 = 20;
pub const RUNS_MAX: u32 = 200;
/// Evidence ids one purge may name.
pub const PURGE_MAX_IDS: usize = 200;

/// The card's banner, on every view (PRD §7.1).
pub const BANNER: &str = "Readiness view. A SOC 2 report is issued only by an independent CPA firm. 'Pass' means evidence was found when this check last ran; it is not an audit opinion.";
/// Why raw evidence is absent for a Member or an agent.
pub const RAW_NOTE: &str = "Raw evidence covers the whole server and is for Owners and Admins.";
/// The purge reply's instruction line.
pub const PURGE_CONFIRM_LINE: &str = "Confirm in person with Touch ID or your password. Nothing is removed until then.";
/// What a purge can't reach (listed in its reply).
pub const PURGE_NOT_REACHED: &[&str] = &["backups", "daemon logs"];

pub fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

/// The dispatcher's one arm for the report card: `/cli/compliance/*`
/// ([`is_route`]) and B-7's `/cli/agent-principal/set`.
pub fn is_dispatched(path: &str) -> bool {
    is_route(path) || path == crate::agent_principal::ROUTE
}

// ── wiring ──────────────────────────────────────────────────────────────

/// The collectors the report card runs: every R0 collector, reading this
/// daemon in-process through [`crate::compliance_reads::LiveReads`].
/// Nothing else in the daemon names a collector.
pub fn compliance_collectors() -> Vec<Arc<dyn Collector>> {
    cc::r0_collectors(Arc::new(crate::compliance_reads::LiveReads::daemon()))
}

static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();
static SCHEDULER: OnceLock<Scheduler> = OnceLock::new();

/// Whether this server is rented to a client (§3.7): the root-owned
/// hosted-claim marker (read by metadata only, no link followed) while the
/// first-owner claim is still open, OR the durable claim record once it was
/// made (0.46.19 removes the marker after the claim; a partner's claim
/// writes the same record).
pub fn owner_mode() -> OwnerMode {
    owner_split().mode
}

/// The claim record as read for the owner split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClaimRead {
    Claimed,
    Unclaimed,
    /// `connect-users.json` isn't there: its claim record can't be read, so
    /// a removed store never turns a rented server into a self-hosted one.
    StoreMissing,
    /// It is there but can't be read or parsed.
    StoreUnreadable,
}

/// The card's note: the login store is missing, and an earlier run saw it
/// (or its claim record) on this server.
pub const CLAIM_STORE_MISSING: &str =
    "The login store (connect-users.json) is missing, but an earlier check saw it on this server. It is treated as run by a hosting provider until the store is back.";
/// The card's note: the login store is missing, and the record of earlier
/// checks (compliance.db) is there but can't be read (Steward S1, 0.46.20).
pub const CLAIM_RECORD_UNREADABLE: &str =
    "The login store (connect-users.json) is missing, and the record of earlier checks can't be read. It is treated as run by a hosting provider until the store is back.";
/// The card's note: the login store is missing, no run saw it, and the
/// sign-in log shows logins were used here.
pub const CLAIM_STORE_MISSING_LOGINS: &str =
    "The login store (connect-users.json) is missing, and the sign-in log shows logins were used here. Whether a hosting provider runs this server can't be told, so checks that depend on it can't pass until the store is back.";
/// The card's note: a box with no login store and no sign of a login.
pub const NO_LOGINS_YET: &str =
    "No logins yet: this server has no login store (connect-users.json), and nothing shows a login was ever used here.";
/// The card's note when the claim store can't be read.
pub const CLAIM_STORE_UNREADABLE: &str =
    "The login store (connect-users.json) can't be read, so this server can't show it was never rented. It is treated as run by a hosting provider until the store reads again.";
/// What the owner split can't tell apart (the card's `notCovered`).
pub const OWNER_SPLIT_NOT_COVERED: &str =
    "A server whose login store, compliance store and sign-in log were all deleted together reads as having no logins yet.";
/// The second gap (Steward S2, 0.46.20): a compliance store from before
/// 0.46.20 recorded nothing about the login store.
pub const OWNER_SPLIT_NOT_COVERED_OLD_STORE: &str =
    "On a server upgraded from before 0.46.20, a login store and sign-in log removed before its first check on 0.46.20 read as no logins yet: the older compliance store recorded nothing about the login store.";

fn claim_read() -> ClaimRead {
    if !k2_core::connect_users::store_present() {
        return ClaimRead::StoreMissing;
    }
    match k2_core::connect_users::first_owner_claimed() {
        Ok(Some(_)) => ClaimRead::Claimed,
        Ok(None) => ClaimRead::Unclaimed,
        Err(_) => ClaimRead::StoreUnreadable,
    }
}

/// What the split is decided from. `seen_before` and `logins_used` are read
/// only when the login store is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitFacts {
    /// The trusted hosted-claim marker.
    pub marker: bool,
    pub claim: ClaimRead,
    /// A kept compliance run saw the login store or its claim record.
    pub seen_before: bool,
    /// compliance.db is there but can't be read (treated as seen).
    pub record_unreadable: bool,
    /// The sign-in log shows a login (not the owner token) was used here.
    pub logins_used: bool,
}

/// [`owner_mode`] with the card's note: read now, every time.
pub fn owner_split() -> OwnerSplit {
    let (path, uid) = crate::first_owner_claim::marker_location();
    let marker = crate::first_owner_claim::marker_ok(&path, uid).is_ok();
    let claim = claim_read();
    let (seen_before, record_unreadable, logins_used) = if claim == ClaimRead::StoreMissing {
        // `None`: nothing at compliance.db's path, so no run saw it.
        let saw = cc::store::runs_saw_login_store(&k2_core::compliance::default_root());
        (saw == Some(cc::store::RunsSaw::Seen), saw == Some(cc::store::RunsSaw::Unreadable), k2_core::auth_audit::shows_a_login())
    } else {
        (false, false, false)
    };
    split_from(SplitFacts { marker, claim, seen_before, record_unreadable, logins_used })
}

/// The owner split rule (§3.7, 0.46.20):
/// - the marker or the claim record: hosted;
/// - a login store that can't be read: hosted;
/// - a missing login store that a kept run saw: hosted, with a note;
/// - a missing login store and a record of earlier checks that can't be
///   read: hosted, with its own note (fail closed);
/// - a missing store no run saw, with logins used here (the sign-in log):
///   unknown. No claim that needs "self-hosted" is made (the labels read
///   hosted) and no split-dependent check shows a pass;
/// - a missing store and no sign of a login: no logins yet (self-hosted,
///   unclaimed), with a note;
/// - a store that reads as never claimed: self-hosted.
pub(crate) fn split_from(f: SplitFacts) -> OwnerSplit {
    let store_seen = Some(matches!(f.claim, ClaimRead::Claimed | ClaimRead::Unclaimed | ClaimRead::StoreUnreadable));
    let claim_seen = Some(f.claim == ClaimRead::Claimed);
    let split = |mode, unknown, note| OwnerSplit { mode, unknown, note, store_seen, claim_seen };
    if f.marker || f.claim == ClaimRead::Claimed {
        return split(OwnerMode::Hosted, false, None);
    }
    match f.claim {
        ClaimRead::Unclaimed => split(OwnerMode::SelfHosted, false, None),
        ClaimRead::StoreUnreadable => split(OwnerMode::Hosted, false, Some(CLAIM_STORE_UNREADABLE)),
        ClaimRead::StoreMissing if f.seen_before => split(OwnerMode::Hosted, false, Some(CLAIM_STORE_MISSING)),
        ClaimRead::StoreMissing if f.record_unreadable => split(OwnerMode::Hosted, false, Some(CLAIM_RECORD_UNREADABLE)),
        ClaimRead::StoreMissing if f.logins_used => split(OwnerMode::Hosted, true, Some(CLAIM_STORE_MISSING_LOGINS)),
        ClaimRead::StoreMissing => split(OwnerMode::SelfHosted, false, Some(NO_LOGINS_YET)),
        ClaimRead::Claimed => split(OwnerMode::Hosted, false, None),
    }
}

/// The daemon's wall-clock start (B-8), unix ms.
fn daemon_started_at_ms() -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(crate::boot_status::started_at()).ok().map(|t| t.timestamp_millis())
}

/// What the daemon hands the engine: this daemon's version, the real
/// server id, the owner-split mode (so a rented server shows its hosted
/// owner labels), the start time, and the vault's metadata reader and
/// snapshot chain check (`compliance_reads`).
pub fn run_env() -> RunEnv {
    let mut env = RunEnv::new(k2_core::paths::k2_home());
    env.k2_version = env!("CARGO_PKG_VERSION").to_string();
    env.server_id = crate::boot_status::server_id().unwrap_or_default();
    env.owner_mode = owner_mode();
    env.owner_split_now = Some(Arc::new(owner_split));
    env.daemon_started_at_ms = daemon_started_at_ms();
    env.vault_meta = Arc::new(crate::compliance_reads::LiveVaultMeta::daemon());
    env.vault_chain = Arc::new(crate::compliance_reads::LiveVaultChain::daemon());
    // TODO: K2's per-session `FenceState` record. Until it lands
    // the fence source stays the framework's `NoFenceSource`: the fence
    // state reads unknown, never fenced.
    env
}

/// The process's engine (made on first use; creating it touches nothing
/// on disk).
pub fn engine() -> Arc<Engine> {
    #[cfg(test)]
    if let Some(e) = test_engine::current() {
        return e;
    }
    Arc::clone(ENGINE.get_or_init(|| Arc::new(Engine::new(run_env(), compliance_collectors()))))
}

/// Tests: the process's engine keeps the store folder of the first
/// caller's home for good, and a test's home is removed when it ends. A
/// test that reaches [`engine`] installs its own for its thread instead.
#[cfg(test)]
pub(crate) mod test_engine {
    use std::cell::RefCell;
    use std::sync::Arc;

    use super::{compliance_collectors, run_env, Engine};

    thread_local! {
        static SLOT: RefCell<Option<Arc<Engine>>> = const { RefCell::new(None) };
    }

    pub(super) fn current() -> Option<Arc<Engine>> {
        SLOT.with(|s| s.borrow().clone())
    }

    /// The daemon's engine for the current home ([`run_env`] and
    /// [`compliance_collectors`], as [`super::engine`] makes it) serves this
    /// thread's [`super::engine`] until the guard drops.
    pub(crate) fn for_this_home() -> Guard {
        let e = Arc::new(Engine::new(run_env(), compliance_collectors()));
        Guard { prev: SLOT.with(|s| s.replace(Some(e))) }
    }

    /// Puts back what the thread had before.
    pub(crate) struct Guard {
        prev: Option<Arc<Engine>>,
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let prev = self.prev.take();
            SLOT.with(|s| *s.borrow_mut() = prev);
        }
    }
}

/// Boot: build the engine and the scheduler, and start the scheduler when
/// compliance is on. Off (the default) nothing starts.
pub fn boot() {
    let engine = engine();
    let handle = match tokio::runtime::Handle::try_current() {
        Ok(h) => h,
        Err(_) => {
            k2_core::log_debug!("[compliance] no async runtime at boot; the scheduler didn't start");
            return;
        }
    };
    SCHEDULER.get_or_init(|| boot_scheduler(engine, handle));
}

/// [`boot`]'s scheduler for `engine`, started only when the saved settings
/// turn compliance on (a fresh box has none: off).
fn boot_scheduler(engine: Arc<Engine>, handle: tokio::runtime::Handle) -> Scheduler {
    let sched = Scheduler::new(engine, handle);
    sched.apply(&k2_core::app_settings::load().compliance);
    sched
}

/// After a settings change (`/cli/settings/update`, which never changes
/// `compliance`, and the Owner's own route): start or stop the scheduler to
/// match. A reset leaves `compliance` as it is.
pub fn settings_changed(settings: &ComplianceSettings) {
    if let Some(s) = SCHEDULER.get() {
        s.apply(settings);
    }
}

/// What a handler works with (tests pass their own engine, scheduler and
/// vault).
pub struct Ctx<'a> {
    pub engine: &'a Arc<Engine>,
    pub scheduler: Option<&'a Scheduler>,
    /// The open vault (purge only); `None` = closed.
    pub vault: Option<Arc<k2_vault::LocalVault>>,
}

// ── callers ─────────────────────────────────────────────────────────────

/// Every caller kind a compliance route can see (§5.2).
///
/// A paired server (federation envelope), an auditor (no auditor credential
/// exists in R0), a grid stream token and any other token reach these
/// routes as [`Viewer::Unrecognised`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Viewer {
    /// The owner daemon token.
    OwnerToken,
    /// A Connect login, at its current role (Voice & Chat only included).
    Login { username: String, role: Role },
    /// An agent's passport (TCP or the cell socket), on an agent verb.
    Agent { workspace_id: String },
    /// A person's shell-tab passport; `workspace_id` is empty unless the tab
    /// started exactly at a workspace root.
    Shell { workspace_id: String },
    /// An App pass or App guest (`k2skn_`).
    AppPass,
    /// An API key (`k2sk_`).
    ApiKey,
    /// An API cell's passport.
    ApiPassport,
    /// A remote-session grant (`k2rs_`).
    RemoteGrant,
    /// A real passport on a route that isn't an agent verb.
    PassportOffVerb,
    /// No credential, or one this server doesn't know.
    Unrecognised,
}

impl Viewer {
    /// `owner-token` | `login:<username>` | `agent:<id>` | ….
    pub fn label(&self) -> String {
        match self {
            Viewer::OwnerToken => "owner-token".into(),
            Viewer::Login { username, .. } => format!("login:{username}"),
            Viewer::Agent { workspace_id } => format!("agent:{workspace_id}"),
            Viewer::Shell { workspace_id } => format!("shell:{workspace_id}"),
            Viewer::AppPass => "app-pass".into(),
            Viewer::ApiKey => "api-key".into(),
            Viewer::ApiPassport => "api-passport".into(),
            Viewer::RemoteGrant => "remote-grant".into(),
            Viewer::PassportOffVerb => "passport".into(),
            Viewer::Unrecognised => "-".into(),
        }
    }

    fn is_owner(&self) -> bool {
        matches!(self, Viewer::OwnerToken | Viewer::Login { role: Role::Owner, .. })
    }

    fn is_admin(&self) -> bool {
        matches!(self, Viewer::OwnerToken | Viewer::Login { role: Role::Owner | Role::Admin, .. })
    }
}

/// A passport's caller as a viewer. A passport never classifies as the
/// owner or a login; if one ever did it is refused.
fn from_caller(c: Caller) -> Viewer {
    match c {
        Caller::Agent(a) => Viewer::Agent { workspace_id: a.project_id },
        Caller::Shell { project_id } => Viewer::Shell { workspace_id: project_id },
        Caller::WrongCredential => Viewer::ApiPassport,
        Caller::Owner | Caller::Login { .. } | Caller::AdminAgent(_) | Caller::Invalid => Viewer::Unrecognised,
    }
}

/// Classify a TCP caller. A passport counts only on an agent verb (the
/// three GET routes); anywhere else it is [`Viewer::PassportOffVerb`].
pub fn viewer_from_tcp(path: &str, query: &str, bearer: Option<&str>, owner_token: &str) -> Viewer {
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    if presented.is_empty() {
        return Viewer::Unrecognised;
    }
    if k2_core::skin::is_skin_token(presented) {
        return Viewer::AppPass;
    }
    if presented.starts_with("k2sk_") {
        return Viewer::ApiKey;
    }
    if presented.starts_with("k2rs_") {
        return Viewer::RemoteGrant;
    }
    if crate::routes::http::ct_eq_token(presented, owner_token) {
        return Viewer::OwnerToken;
    }
    if let Some(username) = k2_core::connect_users::validate_session(presented) {
        // An unreadable role fails closed to the lowest.
        let role = k2_core::connect_users::role_for_user(&username).unwrap_or(Role::VoiceChat);
        return Viewer::Login { username, role };
    }
    if let Some(v) = crate::session_token::require_hook(presented, path) {
        return from_caller(crate::sidecar_routes::caller_from_hook(&v));
    }
    if crate::session_token::validate_hook(presented).is_some() {
        return Viewer::PassportOffVerb;
    }
    Viewer::Unrecognised
}

/// Classify a cell-socket caller (its passport already validated on an
/// agent verb).
pub fn viewer_from_cell(session_id: &str, principal: &crate::session_token::HookPrincipal) -> Viewer {
    from_caller(crate::sidecar_routes::caller_from_session(session_id, principal))
}

// ── answers ─────────────────────────────────────────────────────────────

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        202 => "202 Accepted",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        410 => "410 Gone",
        413 => "413 Payload Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(code: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(code), content_type: "application/json", body: v.to_string() }
}

fn refuse(code: u16, err: &str, hint: impl Into<String>) -> CliResponse {
    answer(code, json!({ "error": { "code": err, "hint": hint.into() } }))
}

/// The answer to a caller that isn't a credential here: the same body an
/// unknown passport gets, so a shell tab outside a workspace root can't
/// tell it apart from a bad token.
pub fn not_a_credential() -> CliResponse {
    CliResponse { status: "403 Forbidden", content_type: "application/json", body: r#"{"error":"Invalid or missing auth token"}"#.to_string() }
}

/// One body for an id that doesn't exist and an id the caller may not see.
pub fn check_not_found() -> CliResponse {
    refuse(404, "not_found", "no such check")
}

/// One body for an evidence id that doesn't exist and one the caller may
/// not see.
pub fn evidence_not_found() -> CliResponse {
    refuse(404, "not_found", "no such evidence")
}

/// A store failure, with a fixed message (R-9: no SQL or file text).
fn store_unavailable() -> CliResponse {
    refuse(503, "store_unavailable", "the compliance store can't be read right now")
}

fn engine_error(e: &EngineError) -> CliResponse {
    match e {
        EngineError::Disabled => refuse(409, "compliance_off", "compliance is off on this server; the Owner turns it on"),
        EngineError::AlreadyRunning(_) => refuse(409, "already_running", "a run is going"),
        EngineError::UnknownCheck => refuse(404, "unknown_check", "no such check"),
        EngineError::Spawn => refuse(503, "run_not_started", "the run couldn't start"),
        EngineError::Store(_) => store_unavailable(),
    }
}

fn audit(event: &str, user: &str, outcome: impl Into<String>, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, user, outcome, ingress, "-", "cli"));
}

// ── the role filter [Steward] ───────────────────────────────────────────

/// The viewer's role on the card (`viewer.role`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerRole {
    Owner,
    Admin,
    Member,
    Agent,
}

impl ViewerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            ViewerRole::Owner => "owner",
            ViewerRole::Admin => "admin",
            ViewerRole::Member => "member",
            ViewerRole::Agent => "agent",
        }
    }
}

/// What a caller may see on the GET routes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Everything, with full reasons (the owner token, the Owner, Admins).
    Server { role: ViewerRole },
    /// A Member's own lines: items whose `subject_owner` is this login id
    /// (`ConnectUser.id`, never the username). `None`: no id on record, so
    /// nothing.
    Member { login_id: Option<String> },
    /// An agent's own lines (also a shell tab started at that workspace's
    /// root): agent items whose subject is this workspace id.
    Workspace { workspace_id: String },
}

impl Scope {
    pub fn role(&self) -> ViewerRole {
        match self {
            Scope::Server { role } => *role,
            Scope::Member { .. } => ViewerRole::Member,
            Scope::Workspace { .. } => ViewerRole::Agent,
        }
    }

    pub fn is_server(&self) -> bool {
        matches!(self, Scope::Server { .. })
    }
}

/// A login's id (`ConnectUser.id`).
fn login_id_of(username: &str) -> Option<String> {
    k2_core::connect_users::user_uuid(username).ok().flatten().filter(|id| !id.is_empty())
}

/// The scope of a caller (§5.2). Every caller kind is named; there is no
/// wildcard arm, so a new kind fails to compile until it is placed here.
/// Nothing a caller sends and no switch of an agent's (Admin-tier or not)
/// is read: only the validated credential.
pub fn scope_for(viewer: &Viewer) -> Result<Scope, CliResponse> {
    const PEOPLE_AND_AGENTS: &str = "the report card is for the server's people and its agents, never an App pass, an API key or a remote-session grant";
    match viewer {
        Viewer::OwnerToken => Ok(Scope::Server { role: ViewerRole::Owner }),
        Viewer::Login { role: Role::Owner, .. } => Ok(Scope::Server { role: ViewerRole::Owner }),
        Viewer::Login { role: Role::Admin, .. } => Ok(Scope::Server { role: ViewerRole::Admin }),
        Viewer::Login { role: Role::Member, username } => Ok(Scope::Member { login_id: login_id_of(username) }),
        Viewer::Login { role: Role::VoiceChat, .. } => Err(refuse(403, "role_required", "a Member login or above reads the report card")),
        Viewer::Agent { workspace_id } if !workspace_id.trim().is_empty() => Ok(Scope::Workspace { workspace_id: workspace_id.clone() }),
        Viewer::Agent { .. } => Err(not_a_credential()),
        // A tab at a workspace root sees what that workspace's agent sees;
        // any other tab (a subfolder, the home folder) is refused. Never
        // the owner, whatever K2 does elsewhere with shell tabs.
        Viewer::Shell { workspace_id } if !workspace_id.trim().is_empty() => Ok(Scope::Workspace { workspace_id: workspace_id.clone() }),
        Viewer::Shell { .. } => Err(not_a_credential()),
        Viewer::AppPass => Err(refuse(403, "wrong_credential", PEOPLE_AND_AGENTS)),
        Viewer::ApiKey => Err(refuse(403, "wrong_credential", PEOPLE_AND_AGENTS)),
        Viewer::ApiPassport => Err(refuse(403, "wrong_credential", PEOPLE_AND_AGENTS)),
        Viewer::RemoteGrant => Err(refuse(403, "wrong_credential", PEOPLE_AND_AGENTS)),
        Viewer::PassportOffVerb => Err(refuse(403, "wrong_credential", "this route isn't an agent verb")),
        Viewer::Unrecognised => Err(not_a_credential()),
    }
}

/// The plain own-line copy (§5.2): status only, no weak-spot detail
/// (readable tokens, sudo entries, firewall facts, other agents' state).
/// Collectors don't yet give per-check own-line templates, so every own
/// line reads the same plain words for its status.
pub fn own_line(status: Status) -> (&'static str, Option<&'static str>) {
    match status {
        Status::Pass => ("Evidence was found for this when the checks last ran.", None),
        Status::Gap => ("This needs attention.", Some("Ask an Owner or Admin for the details and the fix.")),
        Status::Unknown => ("This couldn't be confirmed from the evidence on hand.", Some("Ask an Owner or Admin to run the checks again.")),
    }
}

/// Keep each check's items that `mine` accepts, with plain own lines; a
/// check left with no items is dropped (never shown as a pass). The
/// header is rebuilt from the kept items only.
fn own_checks(checks: Vec<CheckView>, mine: impl Fn(&cc::ItemView) -> bool) -> Vec<CheckView> {
    let mut out = Vec::new();
    for mut c in checks {
        let mut items: Vec<cc::ItemView> = c.items.drain(..).filter(|i| mine(i)).collect();
        if items.is_empty() {
            continue;
        }
        for i in &mut items {
            let (reason, fix) = own_line(i.status);
            i.reason = reason.to_string();
            i.fix = if i.status == Status::Gap { fix.map(str::to_string) } else { None };
        }
        c.status = rollup(items.iter().map(|i| i.status));
        let (reason, fix) = own_line(c.status);
        c.reason = reason.to_string();
        c.fix = fix.map(str::to_string);
        let mut ids: Vec<String> = Vec::new();
        for i in &items {
            if let Some(e) = &i.evidence_id {
                if !ids.contains(e) {
                    ids.push(e.clone());
                }
            }
        }
        c.evidence_id = ids.first().cloned();
        c.related_evidence_ids = ids.into_iter().skip(1).collect();
        c.self_reported = items.iter().any(|i| i.self_reported);
        c.items = items;
        out.push(c);
    }
    out
}

/// Apply a scope to the card's checks.
pub fn apply_scope(scope: &Scope, checks: Vec<CheckView>) -> Vec<CheckView> {
    match scope {
        Scope::Server { .. } => checks,
        Scope::Member { login_id: None } => Vec::new(),
        Scope::Member { login_id: Some(id) } => {
            own_checks(checks, |i| i.subject_kind != SubjectKind::Server && i.subject_owner.as_deref() == Some(id.as_str()))
        }
        Scope::Workspace { workspace_id } => {
            own_checks(checks, |i| i.subject_kind == SubjectKind::Agent && i.subject_id == *workspace_id)
        }
    }
}

/// The role filter shared by the three GET routes: the caller's scope and
/// what it may see of `checks`.
pub fn filter_for(viewer: &Viewer, checks: Vec<CheckView>) -> Result<(Scope, Vec<CheckView>), CliResponse> {
    let scope = scope_for(viewer)?;
    let seen = apply_scope(&scope, checks);
    Ok((scope, seen))
}

/// Evidence ids the caller's own items cite.
fn own_evidence_ids(checks: &[CheckView]) -> BTreeSet<String> {
    checks.iter().flat_map(|c| c.items.iter()).filter_map(|i| i.evidence_id.clone()).collect()
}

// ── the card ────────────────────────────────────────────────────────────

pub fn area_title(a: Area) -> &'static str {
    match a {
        Area::Access => "Access",
        Area::Change => "Change",
        Area::Logging => "Logging",
        Area::Backups => "Backups",
        Area::Patching => "Patching",
        Area::Encryption => "Encryption",
        Area::Availability => "Availability",
        Area::Agents => "Agents",
        Area::Vendors => "Vendors",
    }
}

fn counts(statuses: impl IntoIterator<Item = Status>) -> Value {
    let (mut p, mut g, mut u) = (0u32, 0u32, 0u32);
    for s in statuses {
        match s {
            Status::Pass => p += 1,
            Status::Gap => g += 1,
            Status::Unknown => u += 1,
        }
    }
    json!({ "pass": p, "gap": g, "unknown": u })
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: buf is valid for buf.len() - 1 bytes; the last byte stays 0.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len() - 1) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let s: String = String::from_utf8_lossy(&buf[..end]).chars().filter(|c| !c.is_control()).collect();
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

#[cfg(not(unix))]
fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `publicHost` when set, else the host name.
fn server_name() -> String {
    crate::boot_status::public_host().or_else(host_name).unwrap_or_else(|| "this server".to_string())
}

/// The areas, in card order, each with its checks (an area with none is
/// left out).
fn areas_json(checks: &[CheckView]) -> Vec<Value> {
    let mut out = Vec::new();
    for a in Area::ALL {
        let mine: Vec<&CheckView> = checks.iter().filter(|c| c.area == *a).collect();
        if mine.is_empty() {
            continue;
        }
        let status = rollup(mine.iter().map(|c| c.status));
        let why = mine.iter().find(|c| c.status == status).map(|c| c.reason.clone()).unwrap_or_default();
        out.push(json!({
            "area": a.as_str(),
            "title": area_title(*a),
            "status": status.as_str(),
            "why": why,
            "counts": counts(mine.iter().map(|c| c.status)),
            "checks": mine.iter().map(|c| serde_json::to_value(c).unwrap_or(Value::Null)).collect::<Vec<_>>(),
        }));
    }
    out
}

/// The card body (`ComplianceCard`). `split` is the one the checks were
/// built with (read once per card or run), never read again here.
pub fn card_json(engine: &Engine, scope: &Scope, checks: &[CheckView], split: &OwnerSplit, last_run: Value, now_ms: i64) -> Value {
    let env = engine.env();
    let seen = if scope.is_server() { "server" } else { "own" };
    json!({
        "server": server_name(),
        "serverId": env.server_id,
        "asOf": rfc3339(now_ms),
        "banner": BANNER,
        "enabled": engine.enabled(),
        "viewer": { "role": scope.role().as_str(), "scope": seen },
        "ownerSplit": split.wire(),
        "ownerSplitNote": split.note,
        "notCovered": [OWNER_SPLIT_NOT_COVERED, OWNER_SPLIT_NOT_COVERED_OLD_STORE],
        "lastRun": last_run,
        "summary": counts(checks.iter().map(|c| c.status)),
        "areas": areas_json(checks),
    })
}

/// A failed collector of a run, for the last-run line.
fn failed_collectors(evidence: &[cc::EvidenceRow]) -> Vec<Value> {
    evidence
        .iter()
        .filter(|e| e.outcome != Outcome::Ok)
        .map(|e| {
            json!({
                "collector": format!("{}@{}", e.collector_id, e.collector_version),
                "error": e.error.clone().unwrap_or_else(|| e.outcome.as_str().to_string()),
            })
        })
        .collect()
}

/// Run-log warnings in a run's note.
fn run_warnings(note: Option<&str>) -> Vec<String> {
    let Some(v) = note.and_then(|n| serde_json::from_str::<Value>(n).ok()) else { return Vec::new() };
    match v.get("warning").and_then(Value::as_str) {
        Some("store_over_1gib") => vec!["The evidence store is over 1 GiB.".to_string()],
        _ => Vec::new(),
    }
}

fn collectors_in_scope(engine: &Engine, scope: &str) -> usize {
    if scope == RunScope::All.as_wire() {
        return engine.collectors().len();
    }
    engine.collectors().iter().filter(|c| c.checks().iter().any(|d| d.id == scope)).count()
}

/// The newest collector run (`ComplianceRun`), or null. Members and agents
/// get the line without which collectors failed or the store warnings.
fn last_run_json(engine: &Engine, store: Option<&Store>, server: bool) -> Result<Value, CliResponse> {
    let Some(store) = store else { return Ok(Value::Null) };
    let runs = store.runs(50).map_err(|_| store_unavailable())?;
    let Some(r) = runs.into_iter().find(|r| matches!(r.trigger, Trigger::Schedule | Trigger::Startup | Trigger::Manual)) else {
        return Ok(Value::Null);
    };
    let total = if r.state == RunState::Running {
        collectors_in_scope(engine, &r.scope) as u32
    } else {
        r.collectors_ok + r.collectors_failed
    };
    let mut v = json!({
        "runId": r.run_id,
        "trigger": r.trigger.as_str(),
        "state": r.state.as_str(),
        "startedAt": rfc3339(r.started_at),
        "finishedAt": r.finished_at.map(rfc3339),
        "collectorsOk": r.collectors_ok,
        "collectorsFailed": r.collectors_failed,
        "collectorsTotal": total,
        "persisted": true,
    });
    if server {
        let ev = store.run_evidence(&r.run_id).map_err(|_| store_unavailable())?;
        v["failedCollectors"] = json!(failed_collectors(&ev));
        let mut warnings = run_warnings(r.note.as_deref());
        warnings.extend(crate::compliance_reads::wal_warning(r.started_at, r.finished_at).map(str::to_string));
        v["warnings"] = json!(warnings);
    }
    Ok(v)
}

/// The stored card (staleness applied), the split it was built with, the
/// store and the clock.
fn stored_card(engine: &Engine) -> Result<(Vec<CheckView>, OwnerSplit, Option<Store>, i64), CliResponse> {
    let (checks, split) = engine.read_card_and_split().map_err(|e| engine_error(&e))?;
    let store = engine.existing_store().map_err(|e| engine_error(&e))?;
    Ok((checks, split, store, (engine.env().now)()))
}

/// `GET /cli/compliance/card[?area=&status=]`.
fn card(ctx: &Ctx, viewer: &Viewer, params: &HashMap<String, String>) -> CliResponse {
    if let Err(r) = scope_for(viewer) {
        return r;
    }
    let area = match params.get("area").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(a) => match Area::from_wire(a) {
            Some(a) => Some(a),
            None => return refuse(400, "bad_request", "area is one of access, change, logging, backups, patching, encryption, availability, agents, vendors"),
        },
        None => None,
    };
    let status = match params.get("status").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(s) => match Status::from_wire(s) {
            Some(s) => Some(s),
            None => return refuse(400, "bad_request", "status is pass, gap or unknown"),
        },
        None => None,
    };
    let (checks, split, store, now) = match stored_card(ctx.engine) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let (scope, mut seen) = match filter_for(viewer, checks) {
        Ok(x) => x,
        Err(r) => return r,
    };
    seen.retain(|c| area.is_none_or(|a| c.area == a) && status.is_none_or(|s| c.status == s));
    let last = match last_run_json(ctx.engine, store.as_ref(), scope.is_server()) {
        Ok(v) => v,
        Err(r) => return r,
    };
    answer(200, card_json(ctx.engine, &scope, &seen, &split, last, now))
}

/// `GET /cli/compliance/check?id=`.
fn check(ctx: &Ctx, viewer: &Viewer, params: &HashMap<String, String>) -> CliResponse {
    if let Err(r) = scope_for(viewer) {
        return r;
    }
    let Some(id) = params.get("id").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return refuse(400, "bad_request", "name the check: ?id=<check id>");
    };
    let (checks, _, _, _) = match stored_card(ctx.engine) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let (_, seen) = match filter_for(viewer, checks) {
        Ok(x) => x,
        Err(r) => return r,
    };
    match seen.into_iter().find(|c| c.id == id) {
        Some(c) => answer(200, serde_json::to_value(&c).unwrap_or(Value::Null)),
        None => check_not_found(),
    }
}

fn evidence_json(e: &cc::EvidenceRow) -> Value {
    json!({
        "id": e.id,
        "collector": format!("{}@{}", e.collector_id, e.collector_version),
        "runId": e.run_id,
        "query": e.query,
        "source": { "kind": e.source_kind.as_str(), "ref": e.source_ref },
        "collectedAt": rfc3339(e.collected_at),
        "staleAfter": rfc3339(e.stale_after),
        "outcome": e.outcome.as_str(),
        "error": e.error,
        "label": e.label,
        "selfReported": e.self_reported,
        "rawSha256": e.raw_sha256,
        "rawSize": e.raw_size,
        "rawMediaType": e.raw_media_type,
        "redactions": e.redactions,
        "facts": e.facts,
    })
}

/// The keys a Member or an agent gets of an evidence row: an allow-list,
/// so a field added to the row later never reaches them.
pub const OWN_EVIDENCE_KEYS: &[&str] = &["id", "collector", "collectedAt", "staleAfter", "outcome", "selfReported", "facts", "raw", "rawNote"];

/// A Member's or an agent's evidence body: exactly [`OWN_EVIDENCE_KEYS`].
/// The query, the source, the error, the label, the redactions and the raw
/// hash and size are left out. Facts are one blob per collector about every
/// subject: never trimmed to "their part" (that would leak). Raw never.
fn own_evidence_json(e: &cc::EvidenceRow) -> Value {
    json!({
        "id": e.id,
        "collector": format!("{}@{}", e.collector_id, e.collector_version),
        "collectedAt": rfc3339(e.collected_at),
        "staleAfter": rfc3339(e.stale_after),
        "outcome": e.outcome.as_str(),
        "selfReported": e.self_reported,
        "facts": Value::Null,
        "raw": Value::Null,
        "rawNote": RAW_NOTE,
    })
}

/// `GET /cli/compliance/evidence?id=[&raw=1]`.
fn evidence(ctx: &Ctx, viewer: &Viewer, params: &HashMap<String, String>) -> CliResponse {
    if let Err(r) = scope_for(viewer) {
        return r;
    }
    let Some(id) = params.get("id").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return refuse(400, "bad_request", "name the evidence: ?id=<evidence id>");
    };
    let want_raw = params.get("raw").is_some_and(|r| matches!(r.trim(), "1" | "true" | "yes"));
    let (checks, _, store, _) = match stored_card(ctx.engine) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let (scope, seen) = match filter_for(viewer, checks) {
        Ok(x) => x,
        Err(r) => return r,
    };
    // A Member or agent reaches only ids their own items cite; anything
    // else (server-level ones included) is the unknown-id answer.
    if !scope.is_server() && !own_evidence_ids(&seen).contains(&id) {
        return evidence_not_found();
    }
    let Some(store) = store else { return evidence_not_found() };
    let row = match store.evidence(&id) {
        Ok(Some(r)) => r,
        Ok(None) => return evidence_not_found(),
        Err(_) => return store_unavailable(),
    };
    if !scope.is_server() {
        return answer(200, own_evidence_json(&row));
    }
    let mut v = evidence_json(&row);
    if want_raw {
        let raw = match row.raw_sha256.as_deref() {
            Some(h) => match store.read_blob(h) {
                Ok(b) => b.map(|b| String::from_utf8_lossy(&b).into_owned()),
                Err(_) => return store_unavailable(),
            },
            None => None,
        };
        v["raw"] = json!(raw);
    }
    answer(200, v)
}

// ── run, runs ───────────────────────────────────────────────────────────

/// Owner, Admin or the owner token; every other caller is refused (a
/// Member, an agent, a shell tab, any non-person credential).
fn admin_only(viewer: &Viewer) -> Result<(), CliResponse> {
    if viewer.is_admin() {
        return Ok(());
    }
    Err(match viewer {
        Viewer::Unrecognised => not_a_credential(),
        _ => refuse(403, "admin_only", "the Owner or an Admin runs the checks and reads the run log"),
    })
}

fn run_json_line(r: &RunRow) -> Value {
    json!({
        "runId": r.run_id,
        "trigger": r.trigger.as_str(),
        "triggeredBy": r.triggered_by,
        "scope": r.scope,
        "startedAt": rfc3339(r.started_at),
        "finishedAt": r.finished_at.map(rfc3339),
        "state": r.state.as_str(),
        "collectorsOk": r.collectors_ok,
        "collectorsFailed": r.collectors_failed,
        "k2Version": r.k2_version,
        "serverId": r.server_id,
        "note": r.note.as_deref().and_then(|n| serde_json::from_str::<Value>(n).ok()),
    })
}

/// The ephemeral run's `lastRun` line.
fn ephemeral_run_json(out: &RunOutcome, started: i64, finished: i64) -> Value {
    json!({
        "runId": out.run_id,
        "trigger": Trigger::Manual.as_str(),
        "state": out.state.as_str(),
        "startedAt": rfc3339(started),
        "finishedAt": rfc3339(finished),
        "collectorsOk": out.collectors_ok,
        "collectorsFailed": out.collectors_failed,
        "collectorsTotal": out.collectors_ok + out.collectors_failed,
        "failedCollectors": failed_collectors(&out.evidence),
        "warnings": Vec::<String>::new(),
        "persisted": false,
    })
}

/// `POST /cli/compliance/run {check?, persist?}`. While compliance is off
/// the run is on demand and not saved, whatever `persist` says, and the
/// answer carries the card; while on, `persist` defaults to true.
fn run(ctx: &Ctx, viewer: &Viewer, is_post: bool, body: &[u8]) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    if let Err(r) = admin_only(viewer) {
        return r;
    }
    let v: Value = if body.iter().all(u8::is_ascii_whitespace) {
        json!({})
    } else {
        match serde_json::from_slice(body) {
            Ok(v @ Value::Object(_)) => v,
            _ => return refuse(400, "bad_request", "the body is JSON: {\"check\": \"<id>\", \"persist\": true|false}"),
        }
    };
    if let Some(k) = v.as_object().and_then(|o| o.keys().find(|k| !matches!(k.as_str(), "check" | "persist"))) {
        return refuse(400, "bad_request", format!("unknown field \"{k}\"; send check and persist only"));
    }
    let scope = match v.get("check") {
        None | Some(Value::Null) => RunScope::All,
        Some(Value::String(s)) if s.trim().is_empty() => RunScope::All,
        Some(Value::String(s)) => RunScope::Check(s.trim().to_string()),
        Some(_) => return refuse(400, "bad_request", "check is a check id"),
    };
    let persist_asked = match v.get("persist") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return refuse(400, "bad_request", "persist is true or false"),
    };
    let enabled = ctx.engine.enabled();
    let persist = enabled && persist_asked.unwrap_or(true);
    let by = viewer.label();
    let scope_wire = scope.as_wire().to_string();
    if persist {
        return match ctx.engine.start_run(RunRequest::manual(by, scope)) {
            Ok(RunStart::Started(id)) | Ok(RunStart::AlreadyRunning(id)) => {
                answer(202, json!({ "runId": id, "state": RunState::Running.as_str(), "scope": scope_wire, "persisted": true }))
            }
            Err(e) => engine_error(&e),
        };
    }
    let started = (ctx.engine.env().now)();
    match ctx.engine.run_now(RunRequest::ephemeral(by, scope)) {
        Ok(out) => {
            let finished = (ctx.engine.env().now)();
            // The split this run read at its start (S3), with the hold.
            let checks = out.held_card(ctx.engine.collectors(), finished);
            let (scope, seen) = match filter_for(viewer, checks) {
                Ok(x) => x,
                Err(r) => return r,
            };
            let card = card_json(ctx.engine, &scope, &seen, &out.split, ephemeral_run_json(&out, started, finished), finished);
            answer(200, json!({ "runId": out.run_id, "state": out.state.as_str(), "scope": scope_wire, "persisted": false, "card": card }))
        }
        Err(EngineError::AlreadyRunning(id)) => {
            answer(202, json!({ "runId": id, "state": RunState::Running.as_str(), "scope": scope_wire, "persisted": false }))
        }
        Err(e) => engine_error(&e),
    }
}

/// `GET /cli/compliance/runs[?limit=20]` (max 200).
fn runs(ctx: &Ctx, viewer: &Viewer, params: &HashMap<String, String>) -> CliResponse {
    if let Err(r) = admin_only(viewer) {
        return r;
    }
    let limit = match params.get("limit").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        None => RUNS_DEFAULT,
        Some(s) => match s.parse::<u32>() {
            Ok(n) if n >= 1 => n.min(RUNS_MAX),
            _ => return refuse(400, "bad_request", format!("limit is 1 to {RUNS_MAX}")),
        },
    };
    let store = match ctx.engine.existing_store() {
        Ok(s) => s,
        Err(e) => return engine_error(&e),
    };
    let rows = match store.as_ref().map(|s| s.runs(limit)).transpose() {
        Ok(r) => r.unwrap_or_default(),
        Err(_) => return store_unavailable(),
    };
    answer(200, json!({ "runs": rows.iter().map(run_json_line).collect::<Vec<_>>() }))
}

// ── the Owner's setting ─────────────────────────────────────────────────

/// The canonical change a settings body names (what the owner token's check
/// is bound to): `key=value` pairs sorted by key, joined by `,`.
pub fn setting_change(partial: &Map<String, Value>) -> String {
    let mut pairs: Vec<String> = partial.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    pairs.join(",")
}

/// `POST /cli/compliance/settings {enabled?, retentionDays?, osPatchDays?,
/// confirmToken?}`. The Owner only (the owner token or an Owner login);
/// never an Admin, a Member, a shell tab or an agent. The owner token takes
/// this computer's own user check first (`owner_login_gate`, kind
/// `compliance-setting`, bound to the exact change); its refusal is
/// returned unchanged. Each change is one `compliance-setting` line in
/// `auth-audit.jsonl`; the scheduler follows at once.
fn settings(ctx: &Ctx, viewer: &Viewer, is_post: bool, body: &[u8], ingress: &str) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    if !viewer.is_owner() {
        if !matches!(viewer, Viewer::Unrecognised) {
            audit(SETTING_EVENT, &viewer.label(), "refused: owner_only", ingress);
        }
        return match viewer {
            Viewer::Unrecognised => not_a_credential(),
            _ => refuse(
                403,
                "owner_only",
                concat!("only the server's Owner turns compliance on or off and sets its days, from their own login or a terminal outside ", product_name!()),
            ),
        };
    }
    let v: Value = match serde_json::from_slice(body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return refuse(400, "bad_request", "the body is JSON: {\"enabled\": true|false, \"retentionDays\": n, \"osPatchDays\": n}"),
    };
    let mut obj = v.as_object().cloned().unwrap_or_default();
    let confirm_token = match obj.remove("confirmToken") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) => Some(t),
        Some(_) => return refuse(400, "bad_request", "confirmToken is the token from this computer's own user check"),
    };
    if obj.is_empty() {
        return refuse(400, "bad_request", "send enabled, retentionDays or osPatchDays");
    }
    let mut partial = Map::new();
    for (k, val) in &obj {
        match k.as_str() {
            "enabled" => {
                let Some(b) = val.as_bool() else { return refuse(400, "bad_request", "enabled is true or false") };
                partial.insert(k.clone(), json!(b));
            }
            "retentionDays" | "osPatchDays" => {
                let (lo, hi) = if k == "retentionDays" {
                    k2_core::app_settings::COMPLIANCE_RETENTION_DAYS_RANGE
                } else {
                    k2_core::app_settings::COMPLIANCE_OS_PATCH_DAYS_RANGE
                };
                let Some(n) = val.as_u64().filter(|n| *n <= u64::from(u32::MAX)) else {
                    return refuse(400, "bad_request", format!("{k} is a whole number of days"));
                };
                if !(u64::from(lo)..=u64::from(hi)).contains(&n) {
                    return refuse(400, "bad_request", format!("{k} is {lo} to {hi} days"));
                }
                partial.insert(k.clone(), json!(n));
            }
            other => {
                return refuse(400, "bad_request", format!("unknown field \"{other}\"; send enabled, retentionDays or osPatchDays (and confirmToken)"))
            }
        }
    }
    // The owner token: this computer's own user check for this exact change
    // first (Steward F-2). Any unfenced agent can read the owner token.
    let by = if matches!(viewer, Viewer::OwnerToken) {
        let change = setting_change(&partial);
        if let Err(r) = crate::connect_users_routes::owner_login_gate(presence::COMPLIANCE_SETTING, &change, confirm_token.as_deref()) {
            let code = serde_json::from_str::<Value>(&r.body)
                .ok()
                .and_then(|b| b.pointer("/error/code").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| "presence".to_string());
            audit(SETTING_EVENT, &viewer.label(), format!("refused: {code} {}:{change}", presence::COMPLIANCE_SETTING), ingress);
            return r;
        }
        OWNER_TOKEN_PRESENCE.to_string()
    } else {
        viewer.label()
    };
    let before = k2_core::app_settings::load().compliance;
    let merged = match k2_core::app_settings::update(json!({ "compliance": Value::Object(partial) })) {
        Ok(m) => m,
        Err(e) => return refuse(400, "bad_request", e),
    };
    let after = merged.compliance;
    if let Some(s) = ctx.scheduler {
        s.apply(&after);
    } else {
        settings_changed(&after);
    }
    let mut changes = Vec::new();
    if before.enabled != after.enabled {
        changes.push(format!("enabled {} -> {}", before.enabled, after.enabled));
    }
    if before.retention_days != after.retention_days {
        changes.push(format!("retentionDays {} -> {}", before.retention_days, after.retention_days));
    }
    if before.os_patch_days != after.os_patch_days {
        changes.push(format!("osPatchDays {} -> {}", before.os_patch_days, after.os_patch_days));
    }
    let changed = !changes.is_empty();
    if changed {
        audit(SETTING_EVENT, &by, format!("ok {}", changes.join(", ")), ingress);
    }
    answer(
        200,
        json!({
            "ok": true,
            "changed": changed,
            "enabled": after.enabled,
            "retentionDays": after.retention_days,
            "osPatchDays": after.os_patch_days,
        }),
    )
}

// ── purge [Steward] ─────────────────────────────────────────────────────

/// The owner token's warning, first in every confirm text it asks for.
pub const OWNER_TOKEN_ASKED: &str = "Asked with the owner token, which an agent may hold.";
/// The longest login name and collector id a confirm text shows whole
/// (longer ones end in `…`), so the text never passes
/// [`CONFIRM_SHOWN_CHARS`].
const CONFIRM_LOGIN_CHARS: usize = 32;
const CONFIRM_COLLECTOR_CHARS: usize = 24;

/// At most `max` characters of `s`, without control characters; a longer
/// one ends in `…`.
fn clip(s: &str, max: usize) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The confirm text, built only from the stored pending purge: the step
/// first, a verb (macOS shows its sheet as "<app> is trying to <text>"):
/// how many items from where; then who asked (the owner token's warning,
/// inside the 160-character Touch ID sheet and phone card: the collector
/// and login are clipped so the whole text fits), and the reason code.
/// Never an evidence id, client text or the note (Steward F-1); the ids
/// are in the route's JSON. At most [`CONFIRM_SHOWN_CHARS`] characters.
pub fn purge_confirm_text(rec: &PurgeRecord) -> String {
    let who = if rec.via_owner_token {
        OWNER_TOKEN_ASKED.to_string()
    } else {
        match rec.by.strip_prefix("login:") {
            Some(name) => format!("Asked by login {}.", clip(name, CONFIRM_LOGIN_CHARS)),
            None => format!("Asked by {}.", clip(&rec.by, CONFIRM_LOGIN_CHARS)),
        }
    };
    let n = rec.counts.evidence;
    let items = if n == 1 { "1 evidence item".to_string() } else { format!("{n} evidence items") };
    let from = match &rec.collector_id {
        Some(c) => format!("collector {}", clip(c, CONFIRM_COLLECTOR_CHARS)),
        None => "the compliance store".to_string(),
    };
    format!("delete {items} from {from}. {who} Reason: {}.", rec.reason.as_str())
}

/// The vault confirm sheet's words for a `compliance-purge` confirm
/// (`vault_routes::bound_step`): `None` for any other action; `Err` (no
/// token is minted) unless `secret_id` names a purge awaiting confirmation.
pub fn confirm_reason(action: &str, secret_id: Option<&str>) -> Option<Result<String, &'static str>> {
    if action != PURGE_CONFIRM_ACTION {
        return None;
    }
    let e = engine();
    Some(confirm_reason_at(&e.env().store_root, cc::now_ms(), secret_id))
}

/// [`confirm_reason`] against a store folder and a clock (tests).
pub fn confirm_reason_at(root: &Path, now_ms: i64, secret_id: Option<&str>) -> Result<String, &'static str> {
    const NOT_PENDING: &str = "no purge is waiting for confirmation under that id";
    let id = secret_id.map(str::trim).filter(|s| !s.is_empty()).ok_or("secretId (the purge id) is required")?;
    let store = Store::open_existing(root).map_err(|_| "the compliance store can't be read right now")?.ok_or(NOT_PENDING)?;
    let _ = store.expire_purges(now_ms);
    match store.purge(id) {
        Ok(Some(rec)) if rec.state == PurgeState::AwaitingConfirmation && now_ms <= rec.expires_at => Ok(purge_confirm_text(&rec)),
        Ok(_) => Err(NOT_PENDING),
        Err(_) => Err("the compliance store can't be read right now"),
    }
}

fn purge_error(e: &PurgeError) -> CliResponse {
    match e {
        PurgeError::NotFound => refuse(404, "not_found", "no such purge"),
        PurgeError::NotPending(PurgeState::Expired) => refuse(410, "expired", "the purge expired before it was confirmed; ask again"),
        PurgeError::NotPending(s) => refuse(409, "not_pending", format!("the purge is {s}, not awaiting confirmation")),
        PurgeError::Expired => refuse(410, "expired", "the purge expired before it was confirmed; ask again"),
        PurgeError::EmptyScope => evidence_not_found(),
        PurgeError::UnknownEvidence => evidence_not_found(),
        PurgeError::NoteTooLong => refuse(400, "bad_request", format!("the note is at most {} characters", cc::store::PURGE_NOTE_MAX_CHARS)),
        PurgeError::Store(_) => store_unavailable(),
    }
}

/// The vault stamp a confirm token is bound to (the person confirming).
fn confirm_stamp(viewer: &Viewer) -> String {
    match viewer {
        Viewer::Login { username, .. } => format!("connect:{username}"),
        _ => "owner".to_string(),
    }
}

fn purge_record_json(rec: &PurgeRecord) -> Value {
    json!({
        "purgeId": rec.purge_id,
        "state": rec.state.as_str(),
        "at": rfc3339(rec.done_at.unwrap_or(rec.at)),
        "by": rec.by,
        "viaOwnerToken": rec.via_owner_token,
        "reasonCode": rec.reason.as_str(),
        "note": rec.note,
        "collector": rec.collector_id,
        "evidenceIds": rec.evidence_ids,
        "blobSha256": rec.blob_sha256,
        "counts": rec.counts,
        "notReached": PURGE_NOT_REACHED,
    })
}

fn purge_counts_line(rec: &PurgeRecord) -> String {
    format!(
        "{} viaOwnerToken={} reason={} evidence={} blobs={} results={}",
        rec.purge_id,
        rec.via_owner_token,
        rec.reason.as_str(),
        rec.counts.evidence,
        rec.counts.blobs,
        rec.counts.results
    )
}

/// `POST /cli/compliance/purge`. Two calls (§2.7):
///
/// 1. `{evidenceIds | collector, reasonCode, note?}`: the Owner asks; the
///    scope is resolved and stored (`awaiting_confirmation`, 10 minutes);
///    the answer carries the server's confirm text. Nothing is deleted.
/// 2. `{purgeId, confirmToken}` and nothing else: a fresh vault confirm for
///    `compliance-purge` bound to that purge id. The scope comes only from
///    the stored purge; any other field is a 400 and nothing is deleted.
///
/// The Owner only (owner token or Owner login), never an Admin, a Member,
/// a shell tab or an agent. A closed vault answers 503 at either step: no
/// Owner-only fallback.
fn purge(ctx: &Ctx, viewer: &Viewer, is_post: bool, body: &[u8], ingress: &str) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    if !viewer.is_owner() {
        if !matches!(viewer, Viewer::Unrecognised) {
            audit(PURGE_EVENT, &viewer.label(), "refused: owner_only", ingress);
        }
        return match viewer {
            Viewer::Unrecognised => not_a_credential(),
            _ => refuse(403, "owner_only", "only the server's Owner purges evidence, with a fresh in-person confirm"),
        };
    }
    let obj = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(o)) => o,
        _ => return refuse(400, "bad_request", "the body is JSON: {\"evidenceIds\": [...] | \"collector\": \"<id>\", \"reasonCode\": \"...\", \"note\": \"...\"}, then {\"purgeId\": \"...\", \"confirmToken\": \"...\"}"),
    };
    // A field that doesn't belong is a 400 before the vault is looked at
    // (a closed vault is a 503 only for a well-formed call).
    let confirming = obj.contains_key("purgeId");
    if confirming {
        // The scope is only the stored purge's: any field but these two is
        // refused before anything is checked or taken.
        if let Some(k) = obj.keys().find(|k| !matches!(k.as_str(), "purgeId" | "confirmToken")) {
            return refuse(400, "extra_field", format!("a purge confirm sends purgeId and confirmToken only (got \"{k}\"); its scope is the stored purge's"));
        }
    } else if let Some(k) = obj.keys().find(|k| !matches!(k.as_str(), "evidenceIds" | "collector" | "reasonCode" | "note")) {
        return refuse(400, "bad_request", format!("unknown field \"{k}\"; send evidenceIds or collector, reasonCode and note"));
    }
    let Some(vault) = ctx.vault.clone() else {
        return refuse(503, "vault_closed", "the vault isn't open, so a purge can't be confirmed in person; nothing was removed");
    };
    if confirming {
        return purge_confirm(ctx, viewer, &obj, &vault, ingress);
    }
    purge_request(ctx, viewer, &obj, ingress)
}

/// The request step (its fields already checked by [`purge`]).
fn purge_request(ctx: &Ctx, viewer: &Viewer, obj: &Map<String, Value>, ingress: &str) -> CliResponse {
    let scope = match (obj.get("evidenceIds"), obj.get("collector")) {
        (Some(_), Some(_)) => return refuse(400, "bad_request", "name evidenceIds or a collector, not both"),
        (Some(Value::Array(ids)), None) => {
            let mut out = Vec::new();
            for id in ids {
                match id.as_str().map(str::trim).filter(|s| !s.is_empty() && s.len() <= 64) {
                    Some(s) => out.push(s.to_string()),
                    None => return refuse(400, "bad_request", "evidenceIds is a list of evidence ids"),
                }
            }
            if out.is_empty() || out.len() > PURGE_MAX_IDS {
                return refuse(400, "bad_request", format!("name 1 to {PURGE_MAX_IDS} evidence ids"));
            }
            PurgeScope::EvidenceIds(out)
        }
        (None, Some(Value::String(c))) if !c.trim().is_empty() && c.trim().len() <= 64 => PurgeScope::Collector(c.trim().to_string()),
        _ => return refuse(400, "bad_request", "name the evidence: evidenceIds [...] or collector \"<id>\""),
    };
    let reason = match obj.get("reasonCode").and_then(Value::as_str).and_then(PurgeReason::from_wire) {
        Some(r) => r,
        None => return refuse(400, "bad_request", "reasonCode is secret_value, typed_password, customer_data or other"),
    };
    let note = match obj.get("note") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(_) => return refuse(400, "bad_request", "note is a short line of text"),
    };
    let store = match Store::open_existing(&ctx.engine.env().store_root) {
        Ok(Some(s)) => s,
        Ok(None) => return evidence_not_found(),
        Err(_) => return store_unavailable(),
    };
    let via_owner_token = matches!(viewer, Viewer::OwnerToken);
    let req = PurgeRequest { scope, reason, note, by: viewer.label(), via_owner_token };
    let now = (ctx.engine.env().now)();
    let rec = match store.request_purge(&req, now) {
        Ok(r) => r,
        Err(e) => return purge_error(&e),
    };
    audit(PURGE_EVENT, &viewer.label(), format!("requested {}", purge_counts_line(&rec)), ingress);
    answer(
        202,
        json!({
            "purgeId": rec.purge_id,
            "state": rec.state.as_str(),
            "expiresAt": rfc3339(rec.expires_at),
            "viaOwnerToken": rec.via_owner_token,
            "counts": rec.counts,
            "confirmAction": PURGE_CONFIRM_ACTION,
            "confirmText": purge_confirm_text(&rec),
            "confirm": PURGE_CONFIRM_LINE,
        }),
    )
}

/// The confirm step: `{purgeId, confirmToken}` only ([`purge`] refused
/// any other field).
fn purge_confirm(ctx: &Ctx, viewer: &Viewer, obj: &Map<String, Value>, vault: &k2_vault::LocalVault, ingress: &str) -> CliResponse {
    let Some(purge_id) = obj.get("purgeId").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return refuse(400, "bad_request", "purgeId is the id the purge request answered with");
    };
    let Some(token) = obj.get("confirmToken").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return answer(
            403,
            json!({ "error": { "code": "vault_confirm_required", "hint": PURGE_CONFIRM_LINE }, "purgeId": purge_id, "action": PURGE_CONFIRM_ACTION }),
        );
    };
    // Single use, 60 s, bound to (compliance-purge, this purge id, this
    // person); a failed take still burns the token.
    if vault.confirm.take(token, PURGE_CONFIRM_ACTION, Some(purge_id), &confirm_stamp(viewer)).is_err() {
        audit(PURGE_EVENT, &viewer.label(), format!("refused: vault_confirm_required {purge_id}"), ingress);
        return refuse(403, "vault_confirm_required", "confirm again for this purge (a confirm works once, for 60 seconds, for the compliance-purge action and this purge id)");
    }
    let store = match Store::open_existing(&ctx.engine.env().store_root) {
        Ok(Some(s)) => s,
        Ok(None) => return refuse(404, "not_found", "no such purge"),
        Err(_) => return store_unavailable(),
    };
    let env = ctx.engine.env();
    let rec = match store.execute_purge(purge_id, (env.now)(), &env.k2_version, &env.server_id) {
        Ok(r) => r,
        Err(e) => return purge_error(&e),
    };
    // Never the note: it stays in compliance_purges.
    audit(PURGE_EVENT, &viewer.label(), format!("done {}", purge_counts_line(&rec)), ingress);
    answer(200, purge_record_json(&rec))
}

// ── not in this version ─────────────────────────────────────────────────

/// `GET /cli/compliance/{ledger,auditors,devices}`: not built yet, so the
/// same `{available: false}` for every viewer (0.47.2, C-257: an agent too).
fn not_available(viewer: &Viewer) -> CliResponse {
    match scope_for(viewer) {
        Ok(_) => answer(200, json!({ "available": false })),
        Err(r) => r,
    }
}

// ── dispatch ────────────────────────────────────────────────────────────

/// Every route, with the context given (tests pass their own).
pub fn handle_with(ctx: &Ctx, path: &str, viewer: Viewer, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    if is_post && !POST_ROUTES.contains(&path) {
        // A POST to a read: the reads change nothing.
        return CliResponse::method_not_allowed();
    }
    match path {
        ROUTE_CARD => card(ctx, &viewer, params),
        ROUTE_CHECK => check(ctx, &viewer, params),
        ROUTE_EVIDENCE => evidence(ctx, &viewer, params),
        ROUTE_RUN => run(ctx, &viewer, is_post, body),
        ROUTE_RUNS => runs(ctx, &viewer, params),
        ROUTE_SETTINGS => settings(ctx, &viewer, is_post, body, ingress),
        ROUTE_PURGE => purge(ctx, &viewer, is_post, body, ingress),
        ROUTE_LEDGER | ROUTE_AUDITORS | ROUTE_DEVICES => not_available(&viewer),
        _ => refuse(404, "not_found", "no such compliance route"),
    }
}

/// Every route, against the daemon's engine, scheduler and vault.
pub fn handle(path: &str, viewer: Viewer, is_post: bool, body: &[u8], params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    let engine = engine();
    let vault = if path == ROUTE_PURGE { crate::vault::get().ok() } else { None };
    let ctx = Ctx { engine: &engine, scheduler: SCHEDULER.get(), vault };
    handle_with(&ctx, path, viewer, is_post, body, params, ingress)
}

/// The dispatcher's arm ([`is_dispatched`]): B-7's route to
/// [`crate::agent_principal::serve_tcp`], every other to [`serve_tcp`].
pub(crate) async fn dispatch(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    if path == crate::agent_principal::ROUTE {
        return crate::agent_principal::serve_tcp(stream, buf, is_post, query, bearer, owner_token).await;
    }
    serve_tcp(stream, buf, is_post, path, query, bearer, owner_token).await
}

/// The TCP door's arm for every compliance route. `true`: the dispatcher
/// ends the connection (an over-cap body).
pub(crate) async fn serve_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    use tokio::io::AsyncReadExt;
    let post_only = POST_ROUTES.contains(&path);
    if post_only != is_post {
        let _ = stream.read(buf).await;
        let r = CliResponse::method_not_allowed();
        crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
        // A POST to a read left its body unread: end the connection.
        return is_post;
    }
    let body = if is_post {
        match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(refused) => {
                let r = refuse(413, "body_too_large", "request bodies here are at most 16 KiB");
                crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return true;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let viewer = viewer_from_tcp(path, query, bearer, owner_token);
    let params = crate::routes::http::parse_params(path, query);
    let p = path.to_string();
    let r = tokio::task::spawn_blocking(move || handle(&p, viewer, is_post, &body, &params, "cli"))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

#[cfg(test)]
#[path = "compliance_routes_tests.rs"]
mod tests;
