//! B-3 collector tests (build pack §10.1). Every check gets a pass, a gap
//! (where its rule has one) and an unknown fixture; each test names the
//! pack tests it covers. Fixtures use neutral names (`alex`, `dana`, `lee`,
//! `sales`, `server-01`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{json, Value};

use super::common::SWITCH_COLUMNS;
use super::{access, availability, backups, change, encryption, logging, patching, vendors};
use super::{r0_collectors, DaemonReads, NftRead, OsCommand, OsOutput, SudoListOutput, SudoRequest, TunnelFlags, PRIVILEGE_COLLECTOR};
use crate::app_settings::AppSettings;
use crate::compliance::fence::{FenceSource, FenceState, LiveSession, SessionKind};
use crate::compliance::framework::{CheckResult, CollectError, Collector, EvalCtx, Platform, SELF_REPORTED_RECORD};
use crate::compliance::runner::{Engine, RunEnv, RunOutcome, RunRequest, RunScope};
use crate::compliance::store::{EvidenceRow, StoredResult};
use crate::compliance::vault::{
    BreakKind, ChainCheck, ChainUnknown, FullCheckOutcome, GrantMeta, VaultChainCheck, VaultFullCheck, VaultMetaReader,
    VaultStatusMeta,
};
use crate::compliance::view::build_card;
use crate::compliance::{OwnerLabel, OwnerMode, Status, SubjectKind};

pub(super) const HOUR: i64 = 3_600_000;
pub(super) const DAY: i64 = 24 * HOUR;

// ── fixtures ─────────────────────────────────────────────────────────

pub(super) struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let p = crate::test_env::unique_temp_path(tag);
        std::fs::create_dir_all(&p).expect("temp dir");
        Self(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What the daemon would hand in. `tunnel_json` makes [`DaemonReads::tunnel`]
/// parse that file into the real `TunnelConfig` and keep the booleans.
/// `sudo` is a fake `sudo -n -l` (no real `sudo` ever runs in a test); each
/// request it gets is recorded in `sudo_calls`.
#[derive(Clone)]
pub(super) struct Reads {
    pub boot: Option<Value>,
    pub update: Option<Value>,
    pub doctor: Option<Value>,
    pub tunnel: Option<TunnelFlags>,
    pub tunnel_json: Option<PathBuf>,
    pub sudo: Option<SudoListOutput>,
    pub sudo_calls: Arc<Mutex<Vec<SudoRequest>>>,
    pub card_verify: Option<Value>,
    /// Fake OS commands by `"<program> <args…>"`; a command not here is
    /// missing (`source_missing`). Each command asked for is recorded in
    /// `os_calls` (B-11; no real command ever runs).
    pub os: HashMap<String, OsOutput>,
    pub os_calls: Arc<Mutex<Vec<OsCommand>>>,
    /// The fake system root (apt lists, dnf caches, mountinfo).
    pub sys_root: PathBuf,
    /// What the root helper's `compliance nft-input-policy` gives.
    pub nft: NftRead,
    pub nft_calls: Arc<Mutex<u32>>,
    /// The provider firewall record (`None`: unreadable).
    pub firewall: Option<Value>,
}

/// The key a fake OS command is found by.
pub(super) fn os_key(cmd: &OsCommand) -> String {
    format!("{} {}", cmd.program, cmd.args.join(" "))
}

/// A command that exited 0 with `stdout`.
pub(super) fn os_ok(stdout: &str) -> OsOutput {
    OsOutput { exit_code: Some(0), stdout: stdout.to_string(), ..OsOutput::default() }
}

/// The helper's reply with these `(family, table, chain, policy)` input
/// chains and legacy table names.
pub(super) fn nft_reply(chains: &[(&str, &str, &str, &str)], v4: &[&str], v6: &[&str]) -> NftRead {
    let chains: Vec<Value> = chains
        .iter()
        .map(|(f, t, c, p)| json!({"family": f, "table": t, "chain": c, "hook": "input", "policy": p}))
        .collect();
    NftRead::Reply(json!({"chains": chains, "legacy": {"ipv4": v4, "ipv6": v6}, "bytes": 512}))
}

/// The provider record with no ack.
pub(super) fn firewall_owner() -> Value {
    json!({"managedBy": "owner", "upstream": null, "viewHash": "sha256:0000000000000000000000000000000000000000000000000000000000000000"})
}

/// `sudo -n -l` output listing `entries` (each `(run-as) TAGS: cmd`).
pub(super) fn sudo_out(entries: &[&str]) -> SudoListOutput {
    let mut out = String::from("Matching Defaults entries for svc on server-01:\n    env_reset, !requiretty\n\nUser svc may run the following commands on server-01:\n");
    for e in entries {
        out.push_str("    ");
        out.push_str(e);
        out.push('\n');
    }
    SudoListOutput { exit_code: Some(0), stdout: out, ..SudoListOutput::default() }
}

/// K2's own root-helper line (Linux), as `sudo -l` prints it.
pub(super) const ROOT_HELPER_LINE: &str = "(root) NOPASSWD: /usr/local/libexec/k2-root-helper";

impl DaemonReads for Reads {
    fn boot_status(&self) -> Result<Value, CollectError> {
        self.boot.clone().ok_or(CollectError::unavailable("no boot status in this fixture"))
    }
    fn update_latest(&self) -> Result<Value, CollectError> {
        self.update.clone().ok_or(CollectError::unavailable("no update check in this fixture"))
    }
    fn vault_doctor(&self) -> Result<Value, CollectError> {
        self.doctor.clone().ok_or(CollectError::unavailable("no vault doctor in this fixture"))
    }
    fn tunnel(&self) -> Result<TunnelFlags, CollectError> {
        if let Some(p) = &self.tunnel_json {
            let raw = std::fs::read_to_string(p)
                .map_err(|_| CollectError::new(crate::compliance::ErrorCode::ReadFailed, "the tunnel config couldn't be read"))?;
            let cfg: crate::tunnel::config::TunnelConfig = serde_json::from_str(&raw)
                .map_err(|_| CollectError::new(crate::compliance::ErrorCode::ParseFailed, "the tunnel config isn't valid"))?;
            return Ok(TunnelFlags::from_config(cfg));
        }
        self.tunnel.ok_or(CollectError::unavailable("no tunnel in this fixture"))
    }
    fn sudo_list(&self, req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
        if let Ok(mut calls) = self.sudo_calls.lock() {
            calls.push(*req);
        }
        self.sudo.clone().ok_or(CollectError::unavailable("no sudo in this fixture"))
    }
    fn card_answers_verify(&self) -> Result<Value, CollectError> {
        self.card_verify.clone().ok_or(CollectError::unavailable("no card answers check in this fixture"))
    }
    fn os_command(&self, cmd: &OsCommand) -> Result<OsOutput, CollectError> {
        if let Ok(mut calls) = self.os_calls.lock() {
            calls.push(*cmd);
        }
        self.os.get(&os_key(cmd)).cloned().ok_or(CollectError::unavailable("no such command in this fixture"))
    }
    fn system_root(&self) -> PathBuf {
        self.sys_root.clone()
    }
    fn nft_input_policy(&self) -> NftRead {
        if let Ok(mut n) = self.nft_calls.lock() {
            *n += 1;
        }
        self.nft.clone()
    }
    fn firewall_view(&self) -> Result<Value, CollectError> {
        self.firewall.clone().ok_or(CollectError::unavailable("no firewall view in this fixture"))
    }
}

#[derive(Clone)]
pub(super) struct Meta {
    pub status: Option<VaultStatusMeta>,
    pub grants: Option<Vec<GrantMeta>>,
}

impl VaultMetaReader for Meta {
    fn status(&self) -> Result<VaultStatusMeta, CollectError> {
        self.status.clone().ok_or(CollectError::unavailable("no vault in this fixture"))
    }
    fn grants(&self) -> Result<Vec<GrantMeta>, CollectError> {
        self.grants.clone().ok_or(CollectError::unavailable("no vault in this fixture"))
    }
}

/// S-1: the vault's own full check, as the fake reports it.
#[derive(Clone, Copy, Debug)]
pub(super) enum FullFake {
    /// None has run (or it never finishes).
    None,
    /// One that started after the walk finished.
    After(FullCheckOutcome),
    /// One that started before the walk (when the fake was made).
    Before(FullCheckOutcome),
}

pub(super) struct Chain {
    pub result: ChainCheck,
    pub called: Arc<AtomicBool>,
    /// Walks run.
    pub walks: Arc<AtomicUsize>,
    pub full: Arc<Mutex<FullFake>>,
    /// Reads of the full check.
    pub full_reads: Arc<AtomicUsize>,
    pub made: Instant,
}

impl VaultChainCheck for Chain {
    fn verify_audit_chain_at(&self, _deadline: Instant) -> ChainCheck {
        self.called.store(true, Ordering::SeqCst);
        self.walks.fetch_add(1, Ordering::SeqCst);
        self.result
    }

    fn last_full_check(&self) -> Option<VaultFullCheck> {
        self.full_reads.fetch_add(1, Ordering::SeqCst);
        match *self.full.lock().unwrap_or_else(|p| p.into_inner()) {
            FullFake::None => None,
            // Later than any walk this fake has finished.
            FullFake::After(outcome) => Some(VaultFullCheck { started: Instant::now() + Duration::from_secs(1), outcome }),
            FullFake::Before(outcome) => Some(VaultFullCheck { started: self.made, outcome }),
        }
    }
}

pub(super) struct Fences(pub Vec<LiveSession>);

impl FenceSource for Fences {
    fn live_sessions(&self) -> Result<Vec<LiveSession>, CollectError> {
        Ok(self.0.clone())
    }
}

pub(super) struct Rig {
    _dir: TempDir,
    pub home: PathBuf,
    pub reads: Reads,
    pub meta: Meta,
    pub chain: ChainCheck,
    pub chain_called: Arc<AtomicBool>,
    pub walks: Arc<AtomicUsize>,
    /// The vault's own full check (S-1); by default a clean one after the
    /// walk, so a whole chain passes.
    pub full: Arc<Mutex<FullFake>>,
    pub full_reads: Arc<AtomicUsize>,
    pub fences: Option<Vec<LiveSession>>,
    pub mode: OwnerMode,
    pub settings: AppSettings,
    pub now: i64,
    pub started: Option<i64>,
    /// Linux unless a test says otherwise (the B-11 macOS reads).
    pub platform: Platform,
}

impl Rig {
    pub fn new() -> Self {
        let dir = TempDir::new("compliance-collectors");
        let home = dir.0.join(".k2");
        std::fs::create_dir_all(&home).expect("home");
        let sys_root = dir.0.join("sys");
        std::fs::create_dir_all(&sys_root).expect("sys root");
        let now = crate::compliance::now_ms();
        Self {
            _dir: dir,
            home,
            reads: Reads {
                boot: Some(json!({"version": "0.47.0", "listen": {"lan": false}, "instanceId": "inst-1", "serverId": "0123456789abcdef"})),
                update: Some(json!({
                    "current": "0.47.0",
                    "installKind": "standalone",
                    "latestKnown": {"version": "0.47.0", "checkedAt": now / 1000 - 3600},
                })),
                doctor: Some(json!({"ok": true, "findings": []})),
                tunnel: Some(TunnelFlags::default()),
                tunnel_json: None,
                sudo: Some(sudo_out(&[ROOT_HELPER_LINE])),
                sudo_calls: Arc::new(Mutex::new(Vec::new())),
                card_verify: None,
                os: HashMap::new(),
                os_calls: Arc::new(Mutex::new(Vec::new())),
                sys_root,
                nft: nft_reply(&[("inet", "filter", "input", "drop")], &[], &[]),
                nft_calls: Arc::new(Mutex::new(0)),
                firewall: Some(firewall_owner()),
            },
            meta: Meta {
                status: Some(VaultStatusMeta { key_home: Some("keychain".into()), tamper: Some(false), locked: false }),
                grants: Some(Vec::new()),
            },
            chain: ChainCheck::Ok { rows: 12 },
            chain_called: Arc::new(AtomicBool::new(false)),
            walks: Arc::new(AtomicUsize::new(0)),
            full: Arc::new(Mutex::new(FullFake::After(FullCheckOutcome::Clean))),
            full_reads: Arc::new(AtomicUsize::new(0)),
            fences: Some(Vec::new()),
            mode: OwnerMode::SelfHosted,
            settings: AppSettings::default(),
            now,
            started: Some(now - 5 * HOUR),
            platform: Platform::Linux,
        }
    }

    pub fn env(&self, enabled: bool) -> RunEnv {
        let mut env = RunEnv::new(self.home.clone());
        env.platform = self.platform;
        env.owner_mode = self.mode;
        env.server_id = "0123456789abcdef".into();
        env.daemon_started_at_ms = self.started;
        let meta: Arc<dyn VaultMetaReader> = Arc::new(self.meta.clone());
        env.vault_meta = meta;
        let chain: Arc<dyn VaultChainCheck> = Arc::new(Chain {
            result: self.chain,
            called: Arc::clone(&self.chain_called),
            walks: Arc::clone(&self.walks),
            full: Arc::clone(&self.full),
            full_reads: Arc::clone(&self.full_reads),
            made: Instant::now(),
        });
        env.vault_chain = chain;
        let fences: Arc<dyn FenceSource> = match &self.fences {
            Some(s) => Arc::new(Fences(s.clone())),
            None => Arc::new(crate::compliance::NoFenceSource),
        };
        env.fences = fences;
        let mut s = self.settings.clone();
        s.compliance.enabled = enabled;
        let settings: Arc<dyn Fn() -> AppSettings + Send + Sync> = Arc::new(move || s.clone());
        env.settings = settings;
        let now = self.now;
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || now);
        env.now = clock;
        env
    }

    /// S-1: what the vault's own full check reports from now on (engines
    /// already made see it too).
    pub fn set_full(&self, f: FullFake) {
        *self.full.lock().unwrap_or_else(|p| p.into_inner()) = f;
    }

    pub fn collectors(&self) -> Vec<Arc<dyn Collector>> {
        r0_collectors(Arc::new(self.reads.clone()))
    }

    /// An in-memory run of every R0 collector (so cross-collector facts
    /// are there, as in a real run).
    pub fn run(&self) -> RunOutcome {
        Engine::new(self.env(false), self.collectors())
            .run_now(RunRequest::ephemeral("login:alex", RunScope::All))
            .expect("run")
    }

    pub fn write(&self, name: &str, body: &str) {
        let p = self.home.join(name);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).expect("dir");
        }
        std::fs::write(p, body).expect("write fixture");
    }

    pub fn db(&self) -> Connection {
        let c = Connection::open(self.home.join("k2.db")).expect("k2.db");
        let sw = SWITCH_COLUMNS.iter().map(|c| format!("{c} INTEGER NOT NULL DEFAULT 0")).collect::<Vec<_>>().join(",\n  ");
        c.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS projects (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL, handle TEXT,
  principal_login TEXT, principal_set_by TEXT, principal_set_at INTEGER,
  default_agent TEXT, default_model TEXT,
  {sw}
);
CREATE TABLE IF NOT EXISTS deploy_audit (
  seq INTEGER PRIMARY KEY, subject_kind TEXT NOT NULL, subject_id TEXT NOT NULL, event TEXT NOT NULL,
  actor TEXT NOT NULL, on_behalf_of TEXT, payload_json TEXT NOT NULL, prev_hash TEXT NOT NULL,
  hash TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS llm_accounts (
  id TEXT PRIMARY KEY, tool TEXT NOT NULL, label TEXT NOT NULL, kind TEXT NOT NULL DEFAULT 'subscription',
  position INTEGER NOT NULL DEFAULT 0, created_by TEXT, created_at INTEGER NOT NULL, last_used_at INTEGER,
  state TEXT NOT NULL DEFAULT 'not_set_up', detail TEXT, email TEXT, org TEXT, plan TEXT, expires_at INTEGER,
  refreshed_at INTEGER, usage_json TEXT, usage_checked_at INTEGER, removed_at INTEGER
);
CREATE TABLE IF NOT EXISTS agent_presets (
  id TEXT PRIMARY KEY, label TEXT NOT NULL, command TEXT NOT NULL, icon TEXT, enabled INTEGER DEFAULT 1 NOT NULL,
  sort_order INTEGER DEFAULT 0 NOT NULL, is_built_in INTEGER DEFAULT 0 NOT NULL, created_at INTEGER DEFAULT 0 NOT NULL,
  env TEXT
);"
        ))
        .expect("schema");
        c
    }

    /// The B-6 table, from its migration.
    pub fn db_with_verifications(&self) -> Connection {
        let c = self.db();
        c.execute_batch(include_str!("../../../drizzle_sql/0337_update_verifications.sql")).expect("0337");
        c
    }

    pub fn project(&self, c: &Connection, id: &str, handle: &str, path: &str) {
        c.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, handle, path, handle],
        )
        .expect("project");
    }
}

pub(super) fn fenced(ws: &str) -> LiveSession {
    LiveSession { kind: SessionKind::Agent, workspace_id: Some(ws.into()), start_dir: None, fence: FenceState::Fenced { mode: "block".into() } }
}

pub(super) fn unfenced(ws: &str) -> LiveSession {
    LiveSession { kind: SessionKind::Agent, workspace_id: Some(ws.into()), start_dir: None, fence: FenceState::NoRecord }
}

pub(super) fn rows<'a>(out: &'a RunOutcome, check: &str) -> Vec<&'a StoredResult> {
    out.results.iter().filter(|r| r.check_id == check).collect()
}

/// A check's server (headline) row.
pub(super) fn head(out: &RunOutcome, check: &str) -> (Status, String) {
    let r = rows(out, check)
        .into_iter()
        .find(|r| r.subject_kind == SubjectKind::Server)
        .unwrap_or_else(|| panic!("no server row for {check}: {:#?}", rows(out, check)));
    (r.status, r.reason.clone())
}

pub(super) fn evidence<'a>(out: &'a RunOutcome, collector: &str) -> &'a EvidenceRow {
    out.evidence.iter().find(|e| e.collector_id == collector).unwrap_or_else(|| panic!("no evidence for {collector}"))
}

pub(super) fn server(results: &[CheckResult]) -> &CheckResult {
    results.iter().find(|r| r.subject.kind == SubjectKind::Server).expect("a server line")
}

fn ts(ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc.timestamp_millis_opt(ms).single().expect("time").to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub(super) fn audit_line(at: i64, event: &str, user: &str, outcome: &str, ip: &str) -> String {
    json!({"ts": ts(at), "event": event, "user": user, "outcome": outcome, "ingress": "lan", "ip": ip, "client": "web"}).to_string()
}

pub(super) fn users_file(users: &[(&str, &str, &str, bool)]) -> String {
    let list: Vec<Value> = users
        .iter()
        .map(|(id, name, role, disabled)| {
            json!({
                "id": id, "username": name, "password_hash": "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA",
                "created_at": "2026-01-02T03:04:05Z", "disabled": disabled, "role": role, "token_epoch": 0,
            })
        })
        .collect();
    json!({"users": list}).to_string()
}

fn day_ms(day: &str) -> i64 {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").expect("date").and_hms_opt(12, 0, 0).expect("time").and_utc().timestamp_millis()
}

fn eval(c: &dyn Collector, facts: Value, ctx: &EvalCtx) -> Vec<CheckResult> {
    c.evaluate(&facts, ctx)
}

// ── the list ─────────────────────────────────────────────────────────

/// `r0_collectors` registers every B-3a–j collector once, with the check
/// ids of the pack's catalogue (§4).
#[test]
fn the_r0_list_has_every_catalogue_check_once() {
    let rig = Rig::new();
    let cs = rig.collectors();
    let ids: Vec<&str> = cs.iter().map(|c| c.id()).collect();
    let mut dedup = ids.clone();
    dedup.sort();
    dedup.dedup();
    assert_eq!(dedup.len(), ids.len(), "collector ids are unique: {ids:?}");
    let mut checks: Vec<&str> = cs.iter().flat_map(|c| c.checks().iter().map(|d| d.id)).collect();
    checks.sort();
    let mut want = vec![
        "access.named_logins",
        "access.mfa_admins",
        "access.sso",
        "access.lockout_password",
        "access.login_log_complete",
        "access.standing_grants",
        "change.binary_verified",
        "change.signed_packages",
        "change.deploy_chain",
        "logging.chains_verify",
        "logging.retention",
        "backups.snapshot_fresh",
        "backups.restore_drill",
        "patching.k2_version",
        "patching.os_updates",
        "encryption.connect_tls",
        "encryption.disk",
        "encryption.firewall",
        "encryption.lan_http",
        "encryption.vault_kek",
        "availability.disk_free",
        "availability.uptime",
        "agents.isolation",
        "agents.named_principal",
        "agents.no_plaintext_secrets",
        "agents.no_owner_token_or_sudo",
        "agents.sensitive_approved",
        "agents.elevated_approved",
        "agents.built_tools_inventory",
        "agents.built_versions_approved",
        "agents.built_tools_access",
        "vendors.register",
    ];
    want.sort();
    assert_eq!(checks, want);
    for c in &cs {
        for d in c.checks() {
            assert_eq!(d.area, c.area(), "{} is in its collector's area", d.id);
            assert_eq!(d.owner_self, OwnerLabel::Platform, "{}: every R0 check is platform on a self-hosted server", d.id);
            assert!(!d.fix.is_empty() && !d.title.is_empty() && !d.criteria.is_empty(), "{}", d.id);
            assert_eq!(d.group.is_some(), d.area == crate::compliance::Area::Agents, "{}: only Agents checks have a group", d.id);
        }
    }
}

/// A full run on a fresh home never fails a collector it can't read: each
/// check still gets a row (unknown when its source is missing).
#[test]
fn a_full_run_on_an_empty_home_gives_every_check_a_row() {
    let mut rig = Rig::new();
    rig.reads.boot = None;
    rig.reads.update = None;
    let out = rig.run();
    for c in rig.collectors() {
        for d in c.checks() {
            assert!(!rows(&out, d.id).is_empty(), "{} has no row", d.id);
        }
    }
    assert_eq!(head(&out, "access.named_logins").0, Status::Unknown, "T-ACC-3: connect-users.json missing");
    assert_eq!(head(&out, "patching.k2_version").0, Status::Unknown);
}

// ── B-3a Access ──────────────────────────────────────────────────────

/// T-ACC-1, T-ACC-2, T-ACC-3: named logins pass, a generic name is a gap
/// naming it, a missing file is unknown.
#[test]
fn named_logins_pass_gap_and_unknown() {
    let rig = Rig::new();
    rig.write(access::USERS_FILE, &users_file(&[("u_1", "alex", "owner", false), ("u_2", "dana", "admin", false), ("u_3", "lee", "member", false)]));
    let (st, why) = head(&rig.run(), "access.named_logins");
    assert_eq!(st, Status::Pass, "T-ACC-1: {why}");
    assert!(why.contains("alex") && why.contains("dana"), "the reason lists Owner and Admin logins: {why}");

    rig.write(
        access::USERS_FILE,
        &users_file(&[("u_1", "alex", "owner", false), ("u_4", "admin", "member", false), ("u_5", "guest", "member", true)]),
    );
    let out = rig.run();
    let (st, why) = head(&out, "access.named_logins");
    assert_eq!(st, Status::Gap, "T-ACC-2");
    assert!(why.contains("`admin`") && !why.contains("guest"), "names the enabled generic login only: {why}");
    let item = rows(&out, "access.named_logins").into_iter().find(|r| r.subject_name == "admin").expect("admin item");
    assert_eq!(item.fix.as_deref(), Some("Give each person their own login and disable `admin`."));

    std::fs::remove_file(rig.home.join(access::USERS_FILE)).expect("rm");
    assert_eq!(head(&rig.run(), "access.named_logins").0, Status::Unknown, "T-ACC-3");
}

/// T-ACC-17: on a hosted server `k2cloud` is an expected Alakazam login
/// with its own item labelled `alakazam`; on a self-hosted server it gets
/// nothing special.
#[test]
fn the_ops_login_is_labelled_alakazam_on_a_hosted_server() {
    let mut rig = Rig::new();
    rig.mode = OwnerMode::Hosted;
    rig.write(access::USERS_FILE, &users_file(&[("u_9", "k2cloud", "owner", false), ("u_1", "alex", "owner", false)]));
    let out = rig.run();
    let (st, why) = head(&out, "access.named_logins");
    assert_eq!(st, Status::Pass, "{why}");
    let ops = rows(&out, "access.named_logins").into_iter().find(|r| r.subject_name == "k2cloud").expect("k2cloud item");
    assert_eq!(ops.status, Status::Pass, "not flagged");
    assert!(ops.reason.contains("This server is run by a hosting provider."), "{}", ops.reason);
    assert!(!ops.reason.contains("Alakazam") && !why.contains("Alakazam"), "names no provider: {} / {why}", ops.reason);
    assert!(why.contains("This server is run by a hosting provider"), "{why}");
    assert!(ops.reason.contains("break-glass"), "ties it to break-glass: {}", ops.reason);
    let cs = rig.collectors();
    let card = build_card(&cs, &out.results, rig.now, OwnerMode::Hosted);
    let check = card.iter().find(|c| c.id == "access.named_logins").expect("check");
    assert_eq!(check.owner_label, OwnerLabel::Client);
    let item = check.items.iter().find(|i| i.subject_name == "k2cloud").expect("item view");
    assert_eq!(item.owner_label, Some(OwnerLabel::Alakazam));
    assert_eq!(serde_json::to_value(item).expect("json")["ownerLabel"], "alakazam");

    let mut rig2 = Rig::new();
    rig2.mode = OwnerMode::SelfHosted;
    rig2.write(access::USERS_FILE, &users_file(&[("u_9", "k2cloud", "owner", false), ("u_1", "alex", "owner", false)]));
    let out2 = rig2.run();
    assert!(rows(&out2, "access.named_logins").iter().all(|r| r.subject_kind == SubjectKind::Server), "no special item on a self server");
    let card2 = build_card(&rig2.collectors(), &out2.results, rig2.now, OwnerMode::SelfHosted);
    assert!(card2.iter().flat_map(|c| c.items.iter()).all(|i| i.owner_label.is_none()));
    let (st2, why2) = head(&out2, "access.named_logins");
    assert_eq!((st2, why2.as_str()), (Status::Pass, "Owner: k2cloud, alex. Admins: none."), "self-hosted reads as before");
}

/// M1: on a hosted server whose only Owner is the operations login, no
/// named person owns it: unknown, never "Owner: k2cloud. Pass", and the
/// reason names no provider.
#[test]
fn a_hosted_server_with_only_the_ops_owner_is_unknown() {
    let mut rig = Rig::new();
    rig.mode = OwnerMode::Hosted;
    rig.write(access::USERS_FILE, &users_file(&[("u_9", "k2cloud", "owner", false)]));
    let (st, why) = head(&rig.run(), "access.named_logins");
    assert_eq!(st, Status::Unknown, "{why}");
    assert!(why.contains("hosting provider's operations login") && !why.contains("Alakazam"), "{why}");
    let mut rig = Rig::new();
    rig.mode = OwnerMode::SelfHosted;
    rig.write(access::USERS_FILE, &users_file(&[("u_9", "k2cloud", "owner", false)]));
    let (st, why) = head(&rig.run(), "access.named_logins");
    assert_eq!((st, why.as_str()), (Status::Pass, "Owner: k2cloud. Admins: none."), "self-hosted: a login like any other");
}

/// T-ACC-4 to T-ACC-7: MFA detected by the settings field; default build
/// reads unknown.
#[test]
fn mfa_reads_unknown_without_the_field_and_follows_policy_with_it() {
    let rig = Rig::new();
    rig.write(access::USERS_FILE, &users_file(&[("u_1", "alex", "owner", false)]));
    let (st, why) = head(&rig.run(), "access.mfa_admins");
    assert_eq!(st, Status::Unknown, "T-ACC-4");
    assert!(why.starts_with("MFA isn't available"), "{why}");

    let c = access::Mfa;
    let ctx = EvalCtx::new(rig.now);
    let users = json!([
        {"username": "alex", "role": "owner", "disabled": false, "mfa": {"enrolledAt": 1, "method": "totp"}},
        {"username": "dana", "role": "admin", "disabled": false, "mfa": {"enrolledAt": 2, "method": "totp"}},
        {"username": "lee", "role": "member", "disabled": false},
    ]);
    let r = eval(&c, json!({"mfaOnThisBuild": true, "mfaPolicy": "admins", "users": users}), &ctx);
    assert_eq!(server(&r).status, Status::Pass, "T-ACC-5");
    let r = eval(&c, json!({"mfaOnThisBuild": true, "mfaPolicy": "optional", "users": users}), &ctx);
    assert_eq!(server(&r).status, Status::Gap, "T-ACC-6");
    let mut u2 = users.clone();
    u2[1].as_object_mut().expect("obj").remove("mfa");
    let r = eval(&c, json!({"mfaOnThisBuild": true, "mfaPolicy": "admins", "users": u2}), &ctx);
    assert_eq!(server(&r).status, Status::Gap, "T-ACC-7");
    assert!(server(&r).reason.contains("`dana`"), "{}", server(&r).reason);
}

/// T-ACC-8, T-ACC-9: no identity provider passes; a stale re-check is a
/// gap; unreadable config is unknown.
#[test]
fn sso_passes_when_unused_and_flags_a_stale_recheck() {
    let rig = Rig::new();
    let (st, why) = head(&rig.run(), "access.sso");
    assert_eq!((st, why.as_str()), (Status::Pass, "SSO isn't in use. It's optional."), "T-ACC-8");
    let c = access::Sso;
    let ctx = EvalCtx::new(rig.now);
    let r = eval(&c, json!({"configReadable": true, "connections": [{"name": "idp-1", "lastCheckOk": true, "lastCheckAt": rig.now - 30 * HOUR}]}), &ctx);
    assert_eq!(server(&r).status, Status::Gap, "T-ACC-9");
    let r = eval(&c, json!({"configReadable": true, "connections": [{"name": "idp-1", "lastCheckOk": true, "lastCheckAt": rig.now - HOUR}]}), &ctx);
    assert_eq!(server(&r).status, Status::Pass);
    let r = eval(&c, json!({"configReadable": false}), &ctx);
    assert_eq!(server(&r).status, Status::Unknown);
}

/// T-ACC-10, T-ACC-11: the default policy passes and cites the lockout
/// constants; min length 6 is a gap; a broken file is unknown.
#[test]
fn lockout_and_password_policy() {
    let rig = Rig::new();
    rig.write(access::USERS_FILE, &users_file(&[("u_1", "alex", "owner", false)]));
    let (st, why) = head(&rig.run(), "access.lockout_password");
    assert_eq!(st, Status::Pass, "T-ACC-10: {why}");
    assert!(why.contains("5 failures") && why.contains("15 min") && why.contains("length 8"), "{why}");

    let mut v: Value = serde_json::from_str(&users_file(&[("u_1", "alex", "owner", false)])).expect("json");
    v["policy"] = json!({"minLength": 6, "requireSpecial": false, "requireNumber": false, "requireUppercase": false});
    rig.write(access::USERS_FILE, &v.to_string());
    let (st, why) = head(&rig.run(), "access.lockout_password");
    assert_eq!(st, Status::Gap, "T-ACC-11: {why}");

    rig.write(access::USERS_FILE, "{not json");
    assert_eq!(head(&rig.run(), "access.lockout_password").0, Status::Unknown);
}

/// T-ACC-12, T-ACC-15: the login log always reads unknown; a typed name
/// with no account is stored as `unknown_username`, a real one kept; only
/// daily /24 and /48 counts, never a full IP.
#[test]
fn login_log_maps_typed_names_and_keeps_only_prefix_counts() {
    let rig = Rig::new();
    rig.write(access::USERS_FILE, &users_file(&[("u_1", "alex", "owner", false), ("u_2", "dana", "admin", false)]));
    let typed = format!("hunter2-{}", uuid::Uuid::new_v4().simple());
    let at = rig.now - 2 * HOUR;
    let log = [
        audit_line(at, "login", &typed, "bad_creds", "203.0.113.7"),
        audit_line(at + 1000, "login", "dana", "bad_creds", "2001:db8:1:2::9"),
        audit_line(at + 2000, "login", "alex", "ok", "203.0.113.8"),
    ]
    .join("\n");
    rig.write(access::AUTH_LOG, &format!("{log}\n"));
    let out = rig.run();
    let (st, why) = head(&out, "access.login_log_complete");
    assert_eq!(st, Status::Unknown, "T-ACC-12");
    assert!(why.starts_with("Login history can't be shown as complete"), "{why}");
    let ev = evidence(&out, "access.user_events");
    let events = ev.facts["events"].as_array().expect("events");
    assert_eq!(events[0]["user"], access::UNKNOWN_USERNAME, "no text, no hash");
    assert_eq!(events[1]["user"], "dana");
    assert_eq!(events[2]["user"], "alex");
    assert_eq!(events[0]["outcome"], "bad_creds");
    assert_eq!(events[0]["ingress"], "lan");
    assert!(events[0].get("ip").is_none() && events[0].get("client").is_none());
    let day = crate::app_audit::day_of(at);
    assert_eq!(ev.facts["failedPerPrefixPerDay"][&day]["203.0.113.0/24"], 1);
    assert_eq!(ev.facts["failedPerPrefixPerDay"][&day]["2001:db8:1::/48"], 1);
    assert_eq!(ev.facts["unknownUsernamePerDay"][&day], 1);
    assert_eq!(ev.facts["failedPerDay"][&day], 2);
    let all = format!("{:?}{:?}", out.evidence, out.results);
    for needle in [typed.as_str(), "203.0.113.7", "203.0.113.8", "2001:db8:1:2::9"] {
        assert!(!all.contains(needle), "{needle} reached the evidence");
    }
    assert!(ev.window_start.is_some() && ev.window_end.is_some(), "the log's window is recorded");
}

/// T-ACC-18: every writer's typed name maps to `unknown_username`; the
/// literal passes through; the mapping runs whatever the version.
#[test]
fn every_failed_writer_maps_typed_names_whatever_the_version() {
    let mut rig = Rig::new();
    rig.reads.boot = Some(json!({"version": "0.47.9"}));
    rig.write(access::USERS_FILE, &users_file(&[("u_1", "alex", "owner", false)]));
    let at = rig.now - HOUR;
    let cases = [
        ("login", "bad_creds"),
        ("device-pair-check", "bad_creds"),
        ("device-pair", "bad_creds"),
        ("device-password-ticket", "bad_creds"),
        ("login", "locked"),
        ("login", "rate_limited"),
        ("voice-chat-shared", "bad_creds"),
    ];
    let canaries: Vec<String> = cases.iter().map(|_| format!("typed-{}", uuid::Uuid::new_v4().simple())).collect();
    let mut lines: Vec<String> =
        cases.iter().zip(&canaries).enumerate().map(|(i, ((ev, oc), c))| audit_line(at + i as i64, ev, c, oc, "-")).collect();
    lines.push(audit_line(at + 100, "login", access::UNKNOWN_USERNAME, "bad_creds", "-"));
    rig.write(access::AUTH_LOG, &lines.join("\n"));
    let out = rig.run();
    let ev = evidence(&out, "access.user_events");
    let events = ev.facts["events"].as_array().expect("events");
    assert_eq!(events.len(), cases.len() + 1);
    assert!(events.iter().all(|e| e["user"] == access::UNKNOWN_USERNAME), "{events:?}");
    let all = format!("{:?}{:?}", out.evidence, out.results);
    for c in &canaries {
        assert!(!all.contains(c.as_str()), "a typed name reached the evidence");
    }
    assert_eq!(access::stored_user("Alex", true, &["alex".to_string()].into_iter().collect()), "alex");
    assert_eq!(access::ip_prefix("::ffff:198.51.100.23").as_deref(), Some("198.51.100.0/24"));
    assert_eq!(access::ip_prefix("[2001:db8::1]:443").as_deref(), Some("2001:db8::/48"));
    assert_eq!(access::ip_prefix("-"), None);
}

/// T-ACC-13, T-ACC-14, T-ACC-16: standing grants derived from switches
/// and vault grants; `agents_can_request_permissions` isn't one.
#[test]
fn standing_grants_pass_gap_and_unknown() {
    let mut rig = Rig::new();
    let c = rig.db();
    rig.project(&c, "ws_sales", "sales", "/srv/sales");
    let expiring = GrantMeta {
        grant_id: "vg_0".into(),
        secret_id: "MAPS_KEY".into(),
        consumer: "ws_sales".into(),
        delivery: "env".into(),
        granted_by: "login:alex".into(),
        granted_at: day_ms("2026-07-01"),
        expires_at: Some(day_ms("2027-01-01")),
    };
    rig.meta.grants = Some(vec![expiring.clone()]);
    let (st, why) = head(&rig.run(), "access.standing_grants");
    assert_eq!(st, Status::Pass, "T-ACC-13: {why}");

    c.execute("UPDATE projects SET agents_can_request_permissions = 1 WHERE id = 'ws_sales'", []).expect("on");
    let out = rig.run();
    assert_eq!(head(&out, "access.standing_grants").0, Status::Pass, "T-ACC-16");
    let ask = evidence(&out, "access.grants").facts["canAsk"].clone();
    assert_eq!(ask[0]["agent"], "sales");
    assert_eq!(ask[0]["note"], "can ask for access");

    c.execute("UPDATE projects SET agents_can_manage_vault = 1 WHERE id = 'ws_sales'", []).expect("on");
    rig.write(access::AUTH_LOG, &audit_line(day_ms("2026-09-01"), "agent-access-set", "login:dana", "ok sales vault_manage=true", "-"));
    let standing = GrantMeta { grant_id: "vg_1".into(), secret_id: "OPENAI_KEY".into(), delivery: "fetch".into(), granted_at: day_ms("2026-08-14"), expires_at: None, ..expiring.clone() };
    rig.meta.grants = Some(vec![expiring.clone(), standing]);
    let out = rig.run();
    let (st, why) = head(&out, "access.standing_grants");
    assert_eq!(st, Status::Gap, "T-ACC-14");
    assert!(why.starts_with("2 standing grants have no expiry or review on record."), "{why}");
    assert!(why.contains("Oldest: 2026-08-14") && why.contains("login:alex"), "{why}");
    let sw = rows(&out, "access.standing_grants").into_iter().find(|r| r.subject_id == "ws_sales:agents_can_manage_vault").expect("switch item");
    assert_eq!(sw.reason, "No expiry. Turned on 2026-09-01 by login:dana.");
    assert!(rows(&out, "access.standing_grants").iter().all(|r| !r.subject_id.contains("request_permissions")));

    c.execute("UPDATE projects SET agents_can_manage_vault = 0, agents_can_request_permissions = 0", []).expect("off");
    rig.meta.grants = None;
    assert_eq!(head(&rig.run(), "access.standing_grants").0, Status::Unknown, "vault grants unreadable");
    drop(c);
    std::fs::remove_file(rig.home.join("k2.db")).expect("rm");
    assert_eq!(head(&rig.run(), "access.standing_grants").0, Status::Unknown, "k2.db missing");
}

// ── B-3b Change ──────────────────────────────────────────────────────

fn verification(c: &Connection, version: &str, source: &str, result: &str, applied: Option<i64>) {
    c.execute(
        "INSERT INTO update_verifications (version, platform, asset, sig_key_id, source, result, started_by, verified_at, applied_at, install_kind) \
         VALUES (?1, 'linux-x86_64', 'k2-daemon-linux-x86_64', 'key-2', ?2, ?3, 'login:u_1', 1, ?4, 'standalone')",
        rusqlite::params![version, source, result, applied],
    )
    .expect("verification row");
}

/// T-CHG-1, T-CHG-2, T-CHG-3, T-CHG-8: the B-6 record for the running
/// version; self-reported while any agent is unfenced, status kept.
#[test]
fn binary_verified_from_the_update_record() {
    let mut rig = Rig::new();
    let c = rig.db();
    rig.project(&c, "ws_sales", "sales", "/srv/sales");
    rig.fences = Some(vec![fenced("ws_sales")]);
    let (st, why) = head(&rig.run(), "change.binary_verified");
    assert_eq!((st, why.as_str()), (Status::Unknown, change::NO_RECORD_REASON), "T-CHG-1: no table");

    let c = rig.db_with_verifications();
    assert_eq!(head(&rig.run(), "change.binary_verified").0, Status::Unknown, "no record for the running version");
    verification(&c, "0.46.9", "start_job", "ok", Some(5));
    verification(&c, "0.47.0", "start_job", "ok", Some(5));
    let out = rig.run();
    let r = rows(&out, "change.binary_verified")[0];
    assert_eq!(r.status, Status::Pass, "T-CHG-2: {}", r.reason);
    assert!(!r.self_reported, "every agent fenced");

    rig.fences = Some(vec![unfenced("ws_sales")]);
    let out = rig.run();
    let r = rows(&out, "change.binary_verified")[0];
    assert_eq!(r.status, Status::Pass, "T-CHG-8: the status is kept");
    assert!(r.self_reported);
    assert!(r.reason.contains(SELF_REPORTED_RECORD), "{}", r.reason);
    assert!(evidence(&out, "change.update_verify").self_reported);

    verification(&c, "0.47.0", "start_job", "bad_sig", None);
    assert_eq!(head(&rig.run(), "change.binary_verified").0, Status::Gap, "T-CHG-3");
    verification(&c, "0.47.0", "start_job", "ok", None);
    assert_eq!(head(&rig.run(), "change.binary_verified").0, Status::Unknown, "ok but not applied");
}

/// T-CHG-9, T-CHG-10: bundled-app records never pass: `codesign_ok` reads
/// unknown with "signature verified"; failed is a gap; error unknown.
#[test]
fn bundled_app_records_never_pass() {
    let mut rig = Rig::new();
    rig.fences = Some(Vec::new());
    let c = rig.db_with_verifications();
    verification(&c, "0.47.0", "app_updater", "codesign_ok", None);
    let (st, why) = head(&rig.run(), "change.binary_verified");
    assert_eq!(st, Status::Unknown, "T-CHG-9");
    assert!(why.contains("signature verified"), "{why}");
    verification(&c, "0.47.0", "app_updater", "codesign_failed", None);
    assert_eq!(head(&rig.run(), "change.binary_verified").0, Status::Gap, "T-CHG-10 failed");
    verification(&c, "0.47.0", "app_updater", "codesign_error", None);
    assert_eq!(head(&rig.run(), "change.binary_verified").0, Status::Unknown, "T-CHG-10 error");
    // The store refuses `ok` for an app_updater row (B-6's CHECK).
    assert!(c
        .execute(
            "INSERT INTO update_verifications (version, platform, source, result, verified_at, install_kind) VALUES ('0.47.0', 'macos', 'app_updater', 'ok', 1, 'bundled-app')",
            [],
        )
        .is_err());
}

/// T-CHG-4, T-CHG-5, T-CHG-5b, T-CHG-5c: the install kind.
#[test]
fn signed_packages_by_install_kind() {
    let mut rig = Rig::new();
    for (kind, want) in [
        (json!("standalone"), Status::Pass),
        (json!("unknown"), Status::Pass),
        (json!("bundled-app"), Status::Pass),
        (json!("package"), Status::Gap),
        (json!("tarball"), Status::Unknown),
        (Value::Null, Status::Unknown),
    ] {
        rig.reads.update = Some(json!({"installKind": kind, "latestKnown": null}));
        let (st, why) = head(&rig.run(), "change.signed_packages");
        assert_eq!(st, want, "{kind}: {why}");
        if kind == "unknown" {
            assert_eq!(why, "Install kind not identified; updates use the signed path.", "T-CHG-5b");
        }
        if kind == "package" {
            assert_eq!(why, "This install was checked only against an unsigned checksum list.", "T-CHG-4");
        }
    }
    rig.reads.update = None;
    assert_eq!(head(&rig.run(), "change.signed_packages").0, Status::Unknown, "T-CHG-5: source missing");
}

/// T-CHG-6, T-CHG-7: the deploy chain verifies; an edited row is a gap
/// naming its seq; the payload never reaches evidence.
#[test]
fn deploy_chain_pass_gap_and_unknown() {
    let rig = Rig::new();
    let c = rig.db();
    let secret = format!("payload-{}", uuid::Uuid::new_v4().simple());
    for i in 0..3 {
        crate::deploy::audit::append(&c, "app", "app-1", "deployed", "login:alex", None, &json!({"n": i, "note": secret})).expect("append");
    }
    let out = rig.run();
    let (st, why) = head(&out, "change.deploy_chain");
    assert_eq!(st, Status::Pass, "T-CHG-6: {why}");
    assert!(why.contains("3 deploy records verify"), "{why}");
    assert!(!format!("{:?}", out.evidence).contains(&secret), "payload_json never kept");

    c.execute("UPDATE deploy_audit SET actor = 'login:lee' WHERE seq = 2", []).expect("edit");
    let (st, why) = head(&rig.run(), "change.deploy_chain");
    assert_eq!(st, Status::Gap, "T-CHG-7");
    assert!(why.contains("seq 2"), "{why}");

    c.execute_batch("DROP TABLE deploy_audit").expect("drop");
    assert_eq!(head(&rig.run(), "change.deploy_chain").0, Status::Unknown);
}

// ── B-3c Logging ─────────────────────────────────────────────────────

fn app_call(at: i64) -> crate::app_audit::Call {
    crate::app_audit::Call {
        at_ms: at,
        app_id: "app-1".into(),
        seed: None,
        actor: "app".into(),
        on_behalf_of: None,
        verb: "GET /x".into(),
        room: None,
        result: 200,
        code: None,
        bytes_in: 1,
        bytes_out: 2,
        latency_ms: 3,
    }
}

/// T-LOG-1, T-LOG-2, T-LOG-3, T-LOG-4, T-LOG-10, T-LOG-14: every store
/// verifies; a vault break, an App audit break and a doctor tamper are
/// gaps naming the store; a locked vault and an unfinished verify are
/// unknown, never pass.
#[test]
fn audit_chains_pass_gap_and_unknown() {
    let mut rig = Rig::new();
    let db = rig.db();
    crate::deploy::audit::append(&db, "app", "app-1", "deployed", "login:alex", None, &json!({})).expect("append");
    let app_db = rig.home.join("apps").join("app-audit.db");
    let app = crate::app_audit::open(&app_db).expect("app audit");
    let at = rig.now - HOUR;
    crate::app_audit::append(&app, &[app_call(at), app_call(at + 1)]).expect("calls");

    let out = rig.run();
    let (st, why) = head(&out, "logging.chains_verify");
    assert_eq!(st, Status::Pass, "T-LOG-1: {why}");
    assert!(rig.chain_called.load(Ordering::SeqCst), "the vault chain goes through VaultChainCheck");

    rig.chain = ChainCheck::BrokenAt { seq: 120, kind: BreakKind::Changed };
    let out = rig.run();
    let (st, why) = head(&out, "logging.chains_verify");
    assert_eq!(st, Status::Gap, "T-LOG-2");
    let vault = rows(&out, "logging.chains_verify").into_iter().find(|r| r.subject_id == "vault").expect("vault item");
    assert!(vault.reason.contains("row 120") && vault.subject_name.contains("Vault"), "{why}");

    rig.chain = ChainCheck::Incomplete { checked: 30_000, total: 50_000 };
    let out = rig.run();
    let vault = rows(&out, "logging.chains_verify").into_iter().find(|r| r.subject_id == "vault").expect("vault item");
    assert_eq!(vault.status, Status::Unknown, "T-LOG-10, T-LOG-14");
    assert!(vault.reason.contains("check incomplete (30000 of 50000 rows)"), "{}", vault.reason);
    let f = &evidence(&out, "logging.chains").facts["vault"]["chain"];
    assert_eq!((f["checked"].as_u64(), f["total"].as_u64()), (Some(30_000), Some(50_000)));
    assert_ne!(head(&out, "logging.chains_verify").0, Status::Pass);

    rig.chain = ChainCheck::Ok { rows: 12 };
    rig.meta.status = Some(VaultStatusMeta { key_home: Some("keychain".into()), tamper: None, locked: true });
    rig.chain_called.store(false, Ordering::SeqCst);
    let out = rig.run();
    assert_eq!(head(&out, "logging.chains_verify").0, Status::Unknown, "T-LOG-4");
    assert!(!rig.chain_called.load(Ordering::SeqCst), "a locked vault isn't verified");

    rig.meta.status = Some(VaultStatusMeta { key_home: Some("keychain".into()), tamper: Some(false), locked: false });
    rig.reads.doctor = Some(json!({"findings": [{"level": "error", "code": "vault_tamper", "message": "row 9"}]}));
    assert_eq!(head(&rig.run(), "logging.chains_verify").0, Status::Gap, "doctor vault_tamper");
    rig.reads.doctor = Some(json!({"findings": []}));

    app.execute("UPDATE calls SET actor = 'agent:ws_x' WHERE seq = 2", []).expect("tamper");
    let out = rig.run();
    let (st, why) = head(&out, "logging.chains_verify");
    assert_eq!(st, Status::Gap, "T-LOG-3");
    assert!(why.contains(&crate::app_audit::day_of(at)), "names the day: {why}");

    let out = Rig { chain: ChainCheck::Unknown { why: ChainUnknown::NotOnThisBuild }, ..Rig::new() }.run();
    assert_eq!(head(&out, "logging.chains_verify").0, Status::Unknown, "the stubbed vault call reads unknown");
}

/// T-LOG-5, T-LOG-6, T-LOG-9, B-9: retention against the target.
#[test]
fn retention_against_the_target() {
    let now = crate::compliance::now_ms();
    let c = logging::Retention;
    let facts = |oldest: Option<i64>| {
        json!({
            "authAudit": match oldest { Some(o) => json!({"present": true, "oldestKeptMs": o, "rotated": true}), None => json!({"present": false}) },
            "appAudit": {"callDays": 30, "summaryDays": 365, "failureDays": 90},
            "deployAudit": "kept for good",
            "vaultAudit": "kept for good",
            "evidenceMinDays": 365,
        })
    };
    let ctx_for = |days: u32| {
        let mut s = AppSettings::default();
        s.compliance.retention_days = days;
        EvalCtx::new(now).with_settings(Arc::new(s))
    };
    let r = eval(&c, facts(Some(now - 41 * DAY - HOUR)), &ctx_for(365));
    assert_eq!(server(&r).status, Status::Gap, "T-LOG-5");
    assert!(server(&r).reason.contains("auth-audit keeps 41 days"), "{}", server(&r).reason);
    let app = r.iter().find(|x| x.subject.id == "app_audit").expect("app item");
    assert_eq!(app.status, Status::Gap, "T-LOG-9");
    assert!(app.reason.contains("calls 30 d, summaries 365 d, failures 90 d"), "{}", app.reason);
    for id in ["deploy_audit", "vault_audit"] {
        let x = r.iter().find(|x| x.subject.id == id).expect("item");
        assert_eq!(x.status, Status::Pass, "T-LOG-9");
        assert!(x.reason.contains("kept for good"));
    }
    let r = eval(&c, facts(Some(now - 41 * DAY)), &ctx_for(30));
    assert_eq!(server(&r).status, Status::Pass, "T-LOG-6, B-9: lowering the target flips it");
    let r = eval(&c, facts(None), &ctx_for(30));
    assert_eq!(server(&r).status, Status::Unknown, "no auth records: retention can't be told");

    let rig = Rig::new();
    rig.write(access::AUTH_LOG, &audit_line(rig.now - 41 * DAY - HOUR, "login", "alex", "ok", "-"));
    rig.write(access::AUTH_LOG_OLD, "");
    let (st, why) = head(&rig.run(), "logging.retention");
    assert_eq!(st, Status::Gap, "{why}");
    assert!(why.contains("auth-audit keeps 41 days"), "{why}");
}

// ── B-3d Backups ─────────────────────────────────────────────────────

/// T-BAK-1: both checks unknown with the enrol fix.
#[test]
fn backups_read_unknown_without_the_source() {
    let out = Rig::new().run();
    for id in ["backups.snapshot_fresh", "backups.restore_drill"] {
        let r = rows(&out, id)[0];
        assert_eq!(r.status, Status::Unknown);
        assert_eq!(r.reason, backups::NO_SOURCE_REASON);
        assert_eq!(r.fix.as_deref(), Some("Ask your provider to enrol this server in backups."));
    }
}

// ── B-3e Patching ────────────────────────────────────────────────────

fn pat(running: &str, latest: Option<&str>, previous: Option<&str>, age_days: i64, now: i64) -> Value {
    json!({
        "running": running,
        "airgap": false,
        "latestKnown": latest.map(|l| json!({"version": l, "checkedAtMs": now - age_days * DAY - HOUR, "previous": previous})),
    })
}

/// T-PAT-1 to T-PAT-4, T-PAT-9 to T-PAT-11: latest or latest − 1, with and
/// without `previous`; a null or stale cache, an air-gapped box and a new
/// release line without `previous` are unknown.
#[test]
fn k2_version_rules() {
    let now = crate::compliance::now_ms();
    let c = patching::K2Version::new(Arc::new(NoReads));
    let ctx = EvalCtx::new(now);
    let st = |f: Value| server(&eval(&c, f, &ctx)).status;
    assert_eq!(st(pat("0.47.0", Some("0.47.1"), None, 0, now)), Status::Pass, "T-PAT-1");
    assert_eq!(st(pat("0.47.0", Some("0.47.3"), None, 0, now)), Status::Gap, "T-PAT-2");
    assert_eq!(st(pat("0.47.0", None, None, 0, now)), Status::Unknown, "T-PAT-3");
    assert_eq!(st(pat("0.47.0", Some("0.47.0"), None, 9, now)), Status::Unknown, "T-PAT-4");
    assert_eq!(st(pat("0.47.3", Some("0.48.0"), None, 0, now)), Status::Unknown, "T-PAT-9");
    assert_eq!(st(pat("0.47.3", Some("0.48.0"), Some("0.47.3"), 0, now)), Status::Pass, "T-PAT-10");
    assert_eq!(st(pat("0.47.3", Some("0.48.0"), Some("0.47.5"), 0, now)), Status::Gap, "T-PAT-11");
    assert_eq!(st(pat("0.47.4", Some("0.47.4"), None, 0, now)), Status::Pass);
    let mut air = pat("0.47.0", Some("0.47.0"), None, 0, now);
    air["airgap"] = json!(true);
    assert_eq!(st(air), Status::Unknown, "air-gapped");

    let mut rig = Rig::new();
    rig.reads.update = Some(json!({"installKind": "standalone", "latestKnown": {"version": "0.47.3", "checkedAt": rig.now / 1000 - 60}}));
    assert_eq!(head(&rig.run(), "patching.k2_version").0, Status::Gap, "checkedAt in seconds is read as such");
}

/// A `DaemonReads` that has nothing (pure `evaluate` tests).
struct NoReads;

impl DaemonReads for NoReads {
    fn boot_status(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("none"))
    }
    fn update_latest(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("none"))
    }
    fn vault_doctor(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("none"))
    }
    fn sudo_list(&self, _req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
        Err(CollectError::unavailable("none"))
    }
    fn os_command(&self, _cmd: &OsCommand) -> Result<OsOutput, CollectError> {
        Err(CollectError::unavailable("none"))
    }
    fn nft_input_policy(&self) -> NftRead {
        NftRead::Unavailable
    }
    fn firewall_view(&self) -> Result<Value, CollectError> {
        Err(CollectError::unavailable("none"))
    }
}

// ── B-3f Encryption ──────────────────────────────────────────────────

pub(super) fn cert_pem(days_valid: i64) -> String {
    let kp = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
    let mut params = rcgen::CertificateParams::new(vec!["server-01.example".to_string()]).expect("params");
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(days_valid);
    params.self_signed(&kp).expect("cert").pem()
}

fn in_use() -> TunnelFlags {
    TunnelFlags { connectable: true, enabled: true, e2e: true, token_unreadable: false }
}

/// T-ENC-1 to T-ENC-4: cert expiry when the tunnel is in use; not in use
/// or relay-terminated passes with the pack's reasons; a locked token,
/// a missing cert while in use, and garbage PEM read unknown.
#[test]
fn connect_tls_pass_gap_and_unknown() {
    let mut rig = Rig::new();
    rig.reads.tunnel = Some(in_use());
    rig.write(encryption::CERT_FILE, &cert_pem(60));
    let (st, why) = head(&rig.run(), "encryption.connect_tls");
    assert_eq!(st, Status::Pass, "T-ENC-1: {why}");
    rig.write(encryption::CERT_FILE, &cert_pem(10));
    assert_eq!(head(&rig.run(), "encryption.connect_tls").0, Status::Gap, "T-ENC-2");

    std::fs::remove_file(rig.home.join(encryption::CERT_FILE)).expect("rm");
    rig.reads.tunnel = Some(TunnelFlags::default());
    let (st, why) = head(&rig.run(), "encryption.connect_tls");
    assert_eq!((st, why.as_str()), (Status::Pass, "No tunnel cert in use."), "T-ENC-3");

    rig.reads.tunnel = Some(TunnelFlags { e2e: false, ..in_use() });
    let (st, why) = head(&rig.run(), "encryption.connect_tls");
    assert_eq!(st, Status::Pass, "T-ENC-3b");
    assert_eq!(why, format!("TLS ends at the {} Connect relay. The relay can read the traffic.", crate::brand::PRODUCT_NAME));

    rig.reads.tunnel = Some(TunnelFlags { token_unreadable: true, ..TunnelFlags::default() });
    assert_eq!(head(&rig.run(), "encryption.connect_tls").0, Status::Unknown, "T-ENC-3c: not \"no tunnel\"");

    // T-ENC-3d: in use (from the real tunnel.json), cert missing; the token
    // is found nowhere.
    let token = format!("tok_{}", uuid::Uuid::new_v4().simple());
    rig.write("tunnel.json", &json!({"token": token, "server_addr": "relay.example", "enabled": true, "e2e": true}).to_string());
    rig.reads.tunnel_json = Some(rig.home.join("tunnel.json"));
    let out = rig.run();
    assert_eq!(head(&out, "encryption.connect_tls").0, Status::Unknown, "T-ENC-3d");
    assert_eq!(evidence(&out, "net.tls").facts["tunnel"]["connectable"], true);
    assert!(!format!("{:?}{:?}", out.evidence, out.results).contains(&token), "the tunnel token reached the evidence");

    rig.write(encryption::CERT_FILE, "-----BEGIN CERTIFICATE-----\nnot a cert\n-----END CERTIFICATE-----\n");
    assert_eq!(head(&rig.run(), "encryption.connect_tls").0, Status::Unknown, "T-ENC-4");
    rig.reads.tunnel_json = None;
    rig.reads.tunnel = Some(TunnelFlags::default());
    assert_eq!(head(&rig.run(), "encryption.connect_tls").0, Status::Unknown, "T-ENC-4: garbage reads unknown even when not in use");
}

/// T-ENC-5, T-ENC-6: LAN access off passes, on is a gap; unreadable is
/// unknown.
#[test]
fn lan_http_pass_gap_and_unknown() {
    let mut rig = Rig::new();
    assert_eq!(head(&rig.run(), "encryption.lan_http").0, Status::Pass, "T-ENC-5");
    rig.reads.boot = Some(json!({"version": "0.47.0", "listen": {"lan": true}}));
    let (st, why) = head(&rig.run(), "encryption.lan_http");
    assert_eq!((st, why.as_str()), (Status::Gap, "LAN access is plain HTTP."), "T-ENC-6");
    rig.reads.boot = Some(json!({"version": "0.47.0"}));
    assert_eq!(head(&rig.run(), "encryption.lan_http").0, Status::Unknown);
}

/// T-ENC-7, T-ENC-7b, T-ENC-8, T-ENC-9: key home, the doctor's
/// `key_is_a_file`, and the sudo half from `agents.privilege` facts;
/// `agentsCanRead` is never an input.
#[test]
fn vault_kek_pass_gap_and_unknown() {
    let now = crate::compliance::now_ms();
    let c = encryption::VaultConfig::new(Arc::new(NoReads));
    let ok_sudo = json!({"sudo": {"result": "ok", "other": []}});
    let ctx = EvalCtx::new(now).with_facts(PRIVILEGE_COLLECTOR, "ev_priv", ok_sudo.clone());
    let f = |home: &str| json!({"keyHome": home, "statusReadable": true, "keyIsAFile": false, "agentsCanRead": "yes"});
    let r = eval(&c, f("keychain"), &ctx);
    assert_eq!(server(&r).status, Status::Pass, "T-ENC-7");
    assert!(server(&r).reason.contains("Keychain"), "{}", server(&r).reason);
    let r = eval(&c, f("keeper"), &ctx);
    assert_eq!(server(&r).status, Status::Pass, "T-ENC-7b");
    assert!(server(&r).reason.contains("agents with admin rights can still reach it"));
    assert_eq!(server(&eval(&c, f("file"), &ctx)).status, Status::Gap, "T-ENC-8");
    let mut kf = f("keychain");
    kf["keyIsAFile"] = json!(true);
    assert_eq!(server(&eval(&c, kf, &ctx)).status, Status::Gap, "doctor key_is_a_file");
    let other = EvalCtx::new(now).with_facts(
        PRIVILEGE_COLLECTOR,
        "ev_priv",
        json!({"sudo": {"result": "other", "other": [{"runAs": "root", "nopasswd": true, "command": "/bin/bash"}]}}),
    );
    let r = eval(&c, f("keychain"), &other);
    assert_eq!(server(&r).status, Status::Gap, "T-ENC-9");
    assert!(server(&r).reason.contains("/bin/bash"));
    assert_eq!(server(&eval(&c, f("keychain"), &EvalCtx::new(now))).status, Status::Unknown, "no sudo facts: unknown");
    assert_eq!(server(&eval(&c, json!({"statusReadable": false}), &ctx)).status, Status::Unknown, "status unreadable");

    // End to end with `agents.privilege` (B-3h): K2's own helper line only
    // passes; another NOPASSWD entry is a gap naming it; no sudo read is
    // unknown; a file key home is a gap whatever sudo says.
    let mut rig = Rig::new();
    let out = rig.run();
    assert_eq!(head(&out, "encryption.vault_kek").0, Status::Pass, "{:?}", head(&out, "encryption.vault_kek"));
    let r = rows(&out, "encryption.vault_kek");
    let priv_ev = &evidence(&out, PRIVILEGE_COLLECTOR).id;
    assert!(r[0].related_evidence.contains(priv_ev), "the sudo half links agents.privilege's evidence");
    rig.reads.sudo = Some(sudo_out(&[ROOT_HELPER_LINE, "(root) NOPASSWD: /bin/bash"]));
    let (st, why) = head(&rig.run(), "encryption.vault_kek");
    assert_eq!(st, Status::Gap);
    assert!(why.contains("/bin/bash"), "{why}");
    rig.reads.sudo = None;
    assert_eq!(head(&rig.run(), "encryption.vault_kek").0, Status::Unknown);
    rig.meta.status = Some(VaultStatusMeta { key_home: Some("file".into()), tamper: Some(false), locked: false });
    assert_eq!(head(&rig.run(), "encryption.vault_kek").0, Status::Gap);
}

// ── B-3g Availability ────────────────────────────────────────────────

/// T-AV-1, T-AV-2, T-AV-4: free space and the disk-guard mode.
#[test]
fn disk_free_pass_gap_and_unknown() {
    let now = crate::compliance::now_ms();
    let c = availability::Capacity;
    let ctx = EvalCtx::new(now);
    let f = |pct: f64, mode: &str| json!({"freePct": pct, "mode": mode, "modeSource": "setting"});
    assert_eq!(server(&eval(&c, f(35.0, "on"), &ctx)).status, Status::Pass, "T-AV-1");
    assert_eq!(server(&eval(&c, f(12.0, "warn"), &ctx)).status, Status::Gap, "T-AV-2");
    let r = eval(&c, f(35.0, "off"), &ctx);
    assert_eq!(server(&r).status, Status::Gap, "T-AV-4");
    assert!(server(&r).reason.starts_with("Disk alerts are off."));
    assert_eq!(server(&r).fix.as_deref(), Some(availability::ALERTS_OFF_FIX));
    assert_eq!(server(&eval(&c, json!({}), &ctx)).status, Status::Unknown);

    let rig = Rig::new();
    rig.write("disk-guard.json", r#"{"mode":"on"}"#);
    rig.write("compliance/blob", &"x".repeat(1234));
    let out = rig.run();
    let facts = &evidence(&out, "avail.capacity").facts;
    assert!(facts["freePct"].is_number() && facts["mode"].is_string(), "{facts}");
    assert_eq!(facts["lines"]["warnPct"], 85);
    assert_eq!(facts["complianceStoreBytes"], 1234, "the store's size is in the facts (§2.6)");
}

/// T-AV-3: uptime always unknown; the start time is read in-daemon.
#[test]
fn uptime_is_always_unknown() {
    let rig = Rig::new();
    let out = rig.run();
    let (st, why) = head(&out, "availability.uptime");
    assert_eq!((st, why.as_str()), (Status::Unknown, availability::UPTIME_REASON), "T-AV-3");
    let f = &evidence(&out, "avail.uptime").facts;
    assert_eq!(f["uptimeMs"], 5 * HOUR);
    assert_eq!(f["instanceId"], "inst-1");
}

// ── B-3j Vendors ─────────────────────────────────────────────────────

/// T-VEN-1: two accounts, both listed; unknown.
#[test]
fn vendors_are_listed_and_read_unknown() {
    let rig = Rig::new();
    let c = rig.db();
    let mail = format!("{}@example.com", uuid::Uuid::new_v4().simple());
    for (id, tool) in [("la_1", "claude"), ("la_2", "codex")] {
        c.execute(
            "INSERT INTO llm_accounts (id, tool, label, created_at, state, email) VALUES (?1, ?2, 'main', 1, 'signed_in', ?3)",
            rusqlite::params![id, tool, mail],
        )
        .expect("account");
    }
    c.execute("INSERT INTO agent_presets (id, label, command) VALUES ('p_1', 'Claude Code', 'claude --flag')", []).expect("preset");
    rig.project(&c, "ws_sales", "sales", "/srv/sales");
    c.execute("UPDATE projects SET default_agent = 'p_1' WHERE id = 'ws_sales'", []).expect("default");
    let out = rig.run();
    let (st, why) = head(&out, "vendors.register");
    assert_eq!((st, why.as_str()), (Status::Unknown, vendors::REASON), "T-VEN-1");
    let items = rows(&out, "vendors.register");
    let names: Vec<&str> = items.iter().filter(|r| r.subject_kind == SubjectKind::Vendor).map(|r| r.subject_name.as_str()).collect();
    assert!(names.contains(&"Anthropic") && names.contains(&"OpenAI"), "{names:?}");
    let anthropic = items.iter().find(|r| r.subject_name == "Anthropic").expect("item");
    assert!(anthropic.reason.contains("sales"), "{}", anthropic.reason);
    let all = format!("{:?}", out.evidence);
    assert!(!all.contains(&mail) && !all.contains("--flag"), "email and preset command never kept");
}

// ── copy (§10.2) ─────────────────────────────────────────────────────

/// T-COPY-1, T-COPY-2 for the collectors: no fixed string makes a claim
/// or a release promise, and every gap has a fix.
#[test]
fn collector_copy_makes_no_claims() {
    let deny = [
        "compliant", "certified", "certification", "guaranteed", "planned", "coming", "arrive", "arrives", "ships", "soon",
        "attest", "r1", "r0",
    ];
    let phrases = ["works today", "will arrive", "soc 2 ready", "audit-ready", "0.47", "0.46"];
    // `fixed`: a string in the binary. A version read from the server and
    // put in a reason is allowed (T-COPY-1).
    let check = |text: &str, what: &str, fixed: bool| {
        let lower = text.to_ascii_lowercase();
        let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').collect();
        for d in deny {
            assert!(!words.contains(&d), "{what} contains {d:?}: {text}");
        }
        for p in phrases {
            if fixed || !p.starts_with("0.") {
                assert!(!lower.contains(p), "{what} contains {p:?}: {text}");
            }
        }
    };
    // S-1's waiting lines, which a default run doesn't reach.
    for r in [logging::CHECKING_REASON, logging::UNCONFIRMED_REASON] {
        check(r, "logging.chains_verify", true);
    }
    let rig = Rig::new();
    for c in rig.collectors() {
        for d in c.checks() {
            check(d.title, d.id, true);
            check(d.fix, d.id, true);
        }
    }
    let out = rig.run();
    for r in &out.results {
        check(&r.reason, &r.check_id, false);
        if let Some(f) = &r.fix {
            check(f, &r.check_id, false);
        }
    }
    let card = build_card(&rig.collectors(), &out.results, rig.now, OwnerMode::SelfHosted);
    for v in &card {
        if v.status == Status::Gap {
            assert!(v.fix.as_deref().is_some_and(|f| !f.is_empty()), "T-COPY-2: {} has a fix", v.id);
        }
    }
}

