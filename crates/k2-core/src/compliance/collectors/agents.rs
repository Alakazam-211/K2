//! B-3h Agents: set-up (pack §4.8): `agents.isolation`, `agents.register`,
//! `vault.plaintext_scan`, `agents.privilege`.
//!
//! TSC: CC6.1 (logical access, protect information assets), CC6.6
//! (boundary protection), CC6.8 (prevent unauthorised software), CC1.3
//! and CC6.2 (registration: each agent names the person it acts for),
//! CC6.3 (least privilege), CC6.7, C1.1 (confidential information).
//! Agent Actor Controls AAC-2, AAC-6, AAC-7 (K5 PRD).
//!
//! "Fenced" comes from each live session's fence record (§3.6, F-1),
//! never from `projects.isolation_mode`, which is kept only as the
//! intended-mode fact. Every agent line follows the self-reported rule
//! (§3.6). The owner-token half reads no file: only the live fence state.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use super::agents_common::{
    evidence_path, fence_word, headline, homes, labelled, resolve_principals, roots, self_report, session_fence,
    session_kind, sudo_facts, Accounts, FenceView, PrincipalInfo, SudoUnread, SUDO_REQUEST,
};
use super::common::{collected, columns, db_err, read_projects, s, DaemonReads, Project, PRIVILEGE_COLLECTOR};
use crate::compliance::fence::{display_dir, NOT_RUNNING, NO_RECORD};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, ErrorCode, EvalCtx, Platform, Subject};
use crate::compliance::{Area, OwnerLabel, OwnerMode, SourceKind, Status, SubjectKind};
use crate::{cli_name, product_name};

pub const ISOLATION: CheckDef = CheckDef {
    id: "agents.isolation",
    area: Area::Agents,
    group: Some("setup"),
    title: "Agents run fenced",
    criteria: &["CC6.1", "CC6.6", "CC6.8"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Turn on isolation for the agent in its workspace settings, then restart it.",
};
pub const NAMED_PRINCIPAL: CheckDef = CheckDef {
    id: "agents.named_principal",
    area: Area::Agents,
    group: Some("setup"),
    title: "Each agent has a named person it acts for",
    criteria: &["CC1.3", "CC6.2"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Set the person the agent acts for in its workspace settings.",
};
pub const NO_PLAINTEXT_SECRETS: CheckDef = CheckDef {
    id: "agents.no_plaintext_secrets",
    area: Area::Agents,
    group: Some("setup"),
    title: "No plaintext secrets in agent workspaces",
    criteria: &["CC6.1", "CC6.7", "C1.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: concat!("Move the secrets into the vault: `", cli_name!(), " vault import <path>`."),
};
pub const NO_OWNER_TOKEN_OR_SUDO: CheckDef = CheckDef {
    id: "agents.no_owner_token_or_sudo",
    area: Area::Agents,
    group: Some("setup"),
    title: "Agents can't reach the owner token or passwordless sudo",
    criteria: &["CC6.1", "CC6.3"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Turn on isolation for the agent in its workspace settings, then restart it.",
};

static ISOLATION_CHECKS: [CheckDef; 1] = [ISOLATION];
static REGISTER_CHECKS: [CheckDef; 1] = [NAMED_PRINCIPAL];
static PLAINTEXT_CHECKS: [CheckDef; 1] = [NO_PLAINTEXT_SECRETS];
static PRIVILEGE_CHECKS: [CheckDef; 1] = [NO_OWNER_TOKEN_OR_SUDO];

/// The isolation fix for one agent (Steward 11-25).
pub fn isolation_fix(agent: &str) -> String {
    format!("Turn on isolation for `{agent}` in its workspace settings, then restart it.")
}

/// The macOS fix: no release promise (K2 Q7, S-18, T-COPY-1).
pub fn mac_fix() -> String {
    format!(
        "Folder fences aren't available for Macs on this {} build. Run the agent on a Linux server to fence it.",
        crate::brand::PRODUCT_NAME
    )
}

/// The `agents.isolation` server item for sessions in no workspace.
pub const UNMAPPED_ID: &str = "unmapped-sessions";
pub const UNMAPPED_NAME: &str = "Sessions not tied to a workspace";
pub const UNMAPPED_FIX: &str =
    "Check the sessions listed. Start agents from their workspace folder, and close sessions that aren't needed.";
/// Reason when the session list can't be read.
pub const FENCE_UNREADABLE: &str = "Live sessions couldn't be read, so the fence state is unknown.";

/// Every agent's base facts: id, name, the login it acts for, its fence.
fn agent_facts(p: &Project, principal: Option<&PrincipalInfo>, fence: &FenceView) -> serde_json::Map<String, Value> {
    let (word, why) = fence_word(&fence.of(&p.id));
    let mut m = serde_json::Map::new();
    m.insert("workspaceId".into(), json!(p.id));
    m.insert("name".into(), json!(p.name));
    m.insert("owner".into(), json!(principal.and_then(|i| i.login.clone())));
    m.insert("fence".into(), json!(word));
    m.insert("fenceReason".into(), json!(why));
    m.insert("agentUnfenced".into(), json!(fence.unfenced(&p.id)));
    m
}

/// An agent line's subject from its facts.
fn agent_subject(a: &Value) -> Subject {
    Subject::new(
        SubjectKind::Agent,
        s(a, "workspaceId").unwrap_or(""),
        s(a, "name").unwrap_or(""),
        s(a, "owner").map(str::to_string),
    )
}

fn list(facts: &Value, key: &str) -> Vec<Value> {
    facts.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// The fence line for one agent (isolation, owner token): pass, gap or
/// unknown from the fence state alone.
fn fence_result(check_id: &'static str, a: &Value, platform: &str, gap_tail: &str, pass: &str) -> CheckResult {
    let name = s(a, "name").unwrap_or("");
    let subject = agent_subject(a);
    match s(a, "fence") {
        Some("fenced") => CheckResult::item(check_id, subject, Status::Pass, pass),
        Some("unfenced") => {
            let why = s(a, "fenceReason").unwrap_or(NO_RECORD);
            let short = why.trim_end_matches('.');
            let intended = s(a, "intendedMode").filter(|m| *m != "off");
            let (reason, fix) = if platform == Platform::MacOs.as_str() {
                (format!("{short}{gap_tail}"), mac_fix())
            } else if let Some(mode) = intended {
                let detail = if why == NO_RECORD { "no record" } else { short };
                (
                    format!("Isolation is set to `{mode}`, but a live session runs unfenced ({detail}); it started before the change{gap_tail}"),
                    isolation_fix(name),
                )
            } else if why == NO_RECORD {
                (format!("A live session runs {why}{gap_tail}"), isolation_fix(name))
            } else {
                (format!("A live session runs unfenced: {short}{gap_tail}"), isolation_fix(name))
            };
            let reason = if reason.ends_with('.') { reason } else { format!("{reason}.") };
            CheckResult::item(check_id, subject, Status::Gap, reason).with_fix(fix)
        }
        Some("not_running") => CheckResult::item(check_id, subject, Status::Unknown, NOT_RUNNING),
        _ => CheckResult::item(check_id, subject, Status::Unknown, FENCE_UNREADABLE),
    }
}

// ── agents.isolation ─────────────────────────────────────────────────

/// `agents.isolation@1`: each live session's fence record (§3.6).
pub struct Isolation;

impl Collector for Isolation {
    fn id(&self) -> &'static str {
        "agents.isolation"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Agents
    }
    fn checks(&self) -> &'static [CheckDef] {
        &ISOLATION_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let conn = ctx.open_k2_db()?;
        let (projects, sql) = read_projects(&conn)?;
        let (principals, pq) = resolve_principals(&conn, &projects)?;
        // The intended mode is a fact only; a read error leaves it null.
        let mut intended: HashMap<String, String> = HashMap::new();
        let mut intended_readable = false;
        if columns(&conn, "projects")?.iter().any(|c| c == "isolation_mode") {
            let q = conn.prepare("SELECT id, isolation_mode FROM projects").and_then(|mut st| {
                let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
                rows.collect::<Result<Vec<_>, _>>()
            });
            if let Ok(rows) = q {
                intended_readable = true;
                for (id, mode) in rows {
                    intended.insert(id, mode.unwrap_or_else(|| "off".into()));
                }
            }
        }
        drop(conn);
        let fence = FenceView::read(&ctx.fence, &projects);
        let agents: Vec<Value> = projects
            .iter()
            .map(|p| {
                let mut m = agent_facts(p, principals.get(&p.id), &fence);
                m.insert("intendedMode".into(), json!(intended.get(&p.id)));
                Value::Object(m)
            })
            .collect();
        let rts = roots(&projects);
        let home = homes(&ctx.k2_home);
        let home0 = home.first().cloned().unwrap_or_default();
        let unmapped: Vec<Value> = ctx
            .fence
            .unmapped(&rts)
            .into_iter()
            .map(|sess| {
                let (state, why) = session_fence(&sess.fence, ctx.platform);
                let dir = sess.start_dir.as_deref().map(|d| display_dir(d, &home0));
                json!({"kind": session_kind(sess.kind), "dir": dir, "fence": state, "fenceReason": why})
            })
            .collect();
        Ok(collected(
            json!({
                "platform": ctx.platform.as_str(),
                "fenceReadable": fence.readable,
                "anyAgentUnfenced": fence.any_unfenced,
                "intendedModeReadable": intended_readable,
                "agents": agents,
                "unmapped": unmapped,
            }),
            format!("live sessions' fence records (FenceSource); {sql}; SELECT id, isolation_mode FROM projects; {pq}"),
            SourceKind::Function,
            "live session fence records, k2.db:projects",
            vec!["projects.path (used to map sessions to workspaces, never kept)".into(), "session terminal content (never read)".into()],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = ISOLATION.id;
        let platform = s(facts, "platform").unwrap_or("");
        let mut items = Vec::new();
        for a in list(facts, "agents") {
            let r = fence_result(id, &a, platform, "", "Every live session runs fenced.");
            let why = flag(&a, "agentUnfenced").then(|| crate::compliance::framework::self_reported_agent_reason(s(&a, "name").unwrap_or("")));
            items.push(labelled(r, why));
        }
        let unmapped = list(facts, "unmapped");
        if !unmapped.is_empty() {
            let bad: Vec<String> = unmapped
                .iter()
                .filter(|u| s(u, "fence") != Some("fenced"))
                .map(|u| {
                    let dir = s(u, "dir").map(|d| format!(" in `{d}`")).unwrap_or_default();
                    format!("{}{dir} ({})", s(u, "kind").unwrap_or("session"), s(u, "fenceReason").unwrap_or(NO_RECORD))
                })
                .collect();
            let subject = Subject::new(SubjectKind::Server, UNMAPPED_ID, UNMAPPED_NAME, None);
            items.push(if bad.is_empty() {
                CheckResult::item(id, subject, Status::Pass, "Every session not tied to a workspace runs fenced.")
            } else {
                CheckResult::item(id, subject, Status::Gap, format!("Unfenced sessions not tied to a workspace: {}.", bad.join("; ")))
                    .with_fix(UNMAPPED_FIX)
            });
        }
        let mut head = if !flag(facts, "fenceReadable") && !items.is_empty() {
            CheckResult::server(id, Status::Unknown, FENCE_UNREADABLE)
        } else {
            headline(id, &items, "Every running agent runs fenced.", "No agents on this server.")
        };
        if head.status != Status::Gap {
            head.fix = None;
        }
        items.insert(0, head);
        items
    }
}

// ── agents.register ──────────────────────────────────────────────────

/// `agents.register@1`: the B-7 principal field, else the hire ledger
/// (`agent_instance_members` joined to `agent_instances`, C-1), with a
/// hirer's person inherited up to 4 deep. `.k2/agent/template.lock` is
/// agent-writable and never read.
pub struct Register;

impl Collector for Register {
    fn id(&self) -> &'static str {
        "agents.register"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Agents
    }
    fn checks(&self) -> &'static [CheckDef] {
        &REGISTER_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let conn = ctx.open_k2_db()?;
        let (projects, sql) = read_projects(&conn)?;
        let (principals, pq) = resolve_principals(&conn, &projects)?;
        let set: HashMap<String, (Option<String>, Option<i64>)> = if columns(&conn, "projects")?.iter().any(|c| c == "principal_set_by") {
            let mut st = conn.prepare("SELECT id, principal_set_by, principal_set_at FROM projects").map_err(db_err)?;
            let rows = st
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?)))
                .map_err(db_err)?;
            let mut m = HashMap::new();
            for row in rows {
                let (id, by, at) = row.map_err(db_err)?;
                m.insert(id, (by, at));
            }
            m
        } else {
            HashMap::new()
        };
        drop(conn);
        let accounts = Accounts::read(&ctx.k2_home);
        let names: HashMap<&str, &str> = projects.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
        let fence = FenceView::read(&ctx.fence, &projects);
        let agents: Vec<Value> = projects
            .iter()
            .map(|p| {
                let info = principals.get(&p.id);
                let mut m = agent_facts(p, info, &fence);
                if let Some(i) = info {
                    m.insert("principal".into(), i.facts());
                    m.insert("principalName".into(), json!(i.login.as_deref().map(|l| accounts.display(l))));
                    m.insert(
                        "hirerNames".into(),
                        json!(i.via.iter().map(|w| names.get(w.as_str()).copied().unwrap_or(w.as_str())).collect::<Vec<_>>()),
                    );
                }
                let (by, at) = set.get(&p.id).cloned().unwrap_or((None, None));
                m.insert("principalSetBy".into(), json!(by));
                m.insert("principalSetAt".into(), json!(at));
                Value::Object(m)
            })
            .collect();
        Ok(collected(
            json!({"anyAgentUnfenced": fence.any_unfenced, "agents": agents}),
            format!("{sql}; SELECT id, principal_set_by, principal_set_at FROM projects; {pq}"),
            SourceKind::Table,
            "k2.db:projects, k2.db:agent_instances, k2.db:agent_instance_members",
            vec![
                "agent_instances.on_behalf_of (kept only as set yes / no; app-asserted)".into(),
                "projects.path".into(),
                ".k2/agent/template.lock (never read: agent-writable)".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = NAMED_PRINCIPAL.id;
        let any = flag(facts, "anyAgentUnfenced");
        let mut items = Vec::new();
        for a in list(facts, "agents") {
            let name = s(&a, "name").unwrap_or("");
            let p = a.get("principal").cloned().unwrap_or(Value::Null);
            let person = s(&a, "principalName").unwrap_or("");
            let ledger = s(&p, "ledgerActor").unwrap_or("");
            let hirer = a.pointer("/hirerNames/0").and_then(Value::as_str).unwrap_or("");
            let (status, reason) = match s(&p, "source") {
                Some("field") => (Status::Pass, format!("Acts for `{person}`, set in its workspace settings.")),
                Some("hirer") if !person.is_empty() => (Status::Pass, format!("Acts for `{person}`, through the agent that hired it (`{hirer}`).")),
                Some("hirer") => (Status::Pass, format!("Hired by `{hirer}`, whose own hire names a person.")),
                Some("ledger_user") => (Status::Pass, format!("Hired by the login `{}`.", ledger.trim_start_matches("user:"))),
                Some("ledger_owner_token") => (Status::Pass, "Hired with the owner token.".to_string()),
                Some("asserted") => (
                    Status::Unknown,
                    format!("Asserted: the only record is an app's own claim (`{ledger}`), which isn't checked."),
                ),
                Some("hirer_unnamed") => (
                    Status::Gap,
                    format!("No creator recorded: hired by `{hirer}`, and no named person is on record up the hire chain."),
                ),
                _ => (Status::Gap, "No creator recorded: no named person and no hire record.".to_string()),
            };
            let r = CheckResult::item(id, agent_subject(&a), status, reason)
                .with_fix(format!("`{name}` has no named person it acts for. Set one in its workspace settings."));
            items.push(labelled(r, self_report(Some(name), flag(&a, "agentUnfenced"), any)));
        }
        let mut head = headline(id, &items, "Every agent has a named person it acts for.", "No agents on this server.");
        if head.status != Status::Gap {
            head.fix = None;
        }
        items.insert(0, head);
        items
    }
}

// ── vault.plaintext_scan ─────────────────────────────────────────────

/// Doctor codes this check reads (K2 Q17).
const PLAINTEXT_CODES: &[&str] = &["plaintext_env", "cli_credential_file"];
/// The doctor's "stopped early" finding.
const SCAN_CAPPED: &str = "env_scan_capped";
/// The server item for findings outside every workspace.
pub const HOME_ID: &str = "home-folder";
pub const HOME_NAME: &str = "The daemon user's home folder";

/// The fix for a plaintext finding (C-5: there is no `--fix`).
pub fn plaintext_fix(code: &str, path: &str) -> String {
    if code == "cli_credential_file" {
        format!("Move the login in `{path}` into the vault and remove the file (`{} vault doctor` shows how).", crate::brand::CLI_NAME)
    } else {
        format!("Move the secrets in `{path}` into the vault: `{} vault import {path}`.", crate::brand::CLI_NAME)
    }
}

/// `vault.plaintext_scan@1`: vault doctor findings `plaintext_env` and
/// `cli_credential_file`, mapped to a workspace by the longest
/// `projects.path` prefix by whole folder components (C-d). Stored per
/// finding: level, code, workspace id, path (relative or `~/…`), R-4.
pub struct PlaintextScan {
    reads: Arc<dyn DaemonReads>,
}

impl PlaintextScan {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for PlaintextScan {
    fn id(&self) -> &'static str {
        "vault.plaintext_scan"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Agents
    }
    fn checks(&self) -> &'static [CheckDef] {
        &PLAINTEXT_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let body = self.reads.vault_doctor()?;
        let Some(raw) = body.get("findings").and_then(Value::as_array) else {
            return Err(CollectError::new(ErrorCode::ParseFailed, "the vault doctor's findings couldn't be read"));
        };
        let conn = ctx.open_k2_db()?;
        let (projects, sql) = read_projects(&conn)?;
        let (principals, _) = resolve_principals(&conn, &projects)?;
        drop(conn);
        let rts = roots(&projects);
        let home = homes(&ctx.k2_home);
        let mut findings = Vec::new();
        let mut other = 0usize;
        let mut capped = false;
        for f in raw {
            let code = s(f, "code").unwrap_or("");
            if code == SCAN_CAPPED {
                capped = true;
            }
            if !PLAINTEXT_CODES.contains(&code) {
                other += 1;
                continue;
            }
            let (ws, path) = match s(f, "path").filter(|p| !p.trim().is_empty()) {
                Some(p) => {
                    let (ws, stored) = evidence_path(Path::new(p), &home, &rts);
                    (ws, Some(stored))
                }
                None => (None, None),
            };
            findings.push(json!({"level": s(f, "level"), "code": code, "workspaceId": ws, "path": path}));
        }
        let fence = FenceView::read(&ctx.fence, &projects);
        let agents: Vec<Value> = projects.iter().map(|p| Value::Object(agent_facts(p, principals.get(&p.id), &fence))).collect();
        Ok(collected(
            json!({
                "findings": findings,
                "otherFindings": other,
                "scanCapped": capped,
                "anyAgentUnfenced": fence.any_unfenced,
                "agents": agents,
            }),
            format!("fn vault doctor findings[] with code plaintext_env | cli_credential_file: level, code, path; {sql}"),
            SourceKind::Function,
            "/cli/vault/doctor (in-daemon)",
            vec![
                "vault-doctor:findings[].message".into(),
                "vault-doctor:findings[].path (kept relative to its workspace, or as ~/…)".into(),
                "vault-doctor: every other field, and findings with other codes (counted)".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = NO_PLAINTEXT_SECRETS.id;
        let any = flag(facts, "anyAgentUnfenced");
        let capped = flag(facts, "scanCapped");
        let findings = list(facts, "findings");
        let mut items = Vec::new();
        let gap_for = |subject: Subject, mine: &[&Value]| -> CheckResult {
            let paths: Vec<String> = mine.iter().map(|f| format!("`{}`", s(f, "path").unwrap_or("(no path given)"))).collect();
            let fixes: Vec<String> = mine
                .iter()
                .filter_map(|f| s(f, "path").map(|p| plaintext_fix(s(f, "code").unwrap_or(""), p)))
                .collect();
            let r = CheckResult::item(id, subject, Status::Gap, format!("Plaintext secrets in {}.", paths.join(", ")));
            if fixes.is_empty() {
                r
            } else {
                r.with_fix(fixes.join(" "))
            }
        };
        for a in list(facts, "agents") {
            let ws = s(&a, "workspaceId").unwrap_or("");
            let name = s(&a, "name").unwrap_or("");
            let mine: Vec<&Value> = findings.iter().filter(|f| s(f, "workspaceId") == Some(ws)).collect();
            let r = if !mine.is_empty() {
                gap_for(agent_subject(&a), &mine)
            } else if capped {
                CheckResult::item(id, agent_subject(&a), Status::Unknown, "The vault doctor stopped before it read every file, so this workspace may not be fully checked.")
            } else {
                CheckResult::item(id, agent_subject(&a), Status::Pass, "No plaintext secrets found in this workspace.")
            };
            items.push(labelled(r, self_report(Some(name), flag(&a, "agentUnfenced"), false)));
        }
        let home: Vec<&Value> = findings.iter().filter(|f| s(f, "workspaceId").is_none()).collect();
        let subject = Subject::new(SubjectKind::Server, HOME_ID, HOME_NAME, None);
        let r = if !home.is_empty() {
            gap_for(subject, &home)
        } else {
            CheckResult::item(id, subject, Status::Pass, "No CLI login files or plaintext secrets found outside the workspaces.")
        };
        items.push(labelled(r, self_report(None, false, any)));
        let mut head = headline(id, &items, "No plaintext secrets found.", "No plaintext secrets found.");
        if head.status != Status::Gap {
            head.fix = None;
        }
        items.insert(0, head);
        items
    }
}

// ── agents.privilege ─────────────────────────────────────────────────

/// The sudo item (a server item; `alakazam` on a rented server).
pub const SUDO_ID: &str = "sudo";
pub const SUDO_NAME: &str = "Passwordless sudo for the daemon's user";

/// When K2's own heal removes the leftover sudoers lines. Set only after
/// the Steward reviews that heal's diff (§4.8); internal, never shown.
/// Unset: every running version counts as older.
pub const LEFTOVER_SUDOERS_REMOVED_IN: Option<(u64, u64, u64)> = None;

/// The leftover line's own sentence (§4.8, T-AG-22).
pub fn leftover_sentence() -> String {
    let p = crate::brand::PRODUCT_NAME;
    format!("A sudoers line left by an older {p} helper; {p} doesn't use it any more.")
}

/// The leftover line's fix, gated on the running version (T-AG-22–24):
/// no release number in either text.
pub fn leftover_fix(line: &str, running: Option<(u64, u64, u64)>, removed_in: Option<(u64, u64, u64)>) -> String {
    let p = crate::brand::PRODUCT_NAME;
    let past = matches!((running, removed_in), (Some(r), Some(cut)) if r >= cut);
    if past {
        format!(
            "Remove the sudoers line `{line}`. {} This line was changed after {p} wrote it, so {p} left it in place. Review it and remove it if nothing uses it.",
            leftover_sentence()
        )
    } else {
        format!("Remove the sudoers line `{line}`. {} Updating {p} removes it.", leftover_sentence())
    }
}

/// `agents.privilege@1`: the owner token (live fence state only; no file
/// is opened) and the daemon user's `sudo -n -l` (a server item). Its
/// `sudo` facts feed `encryption.vault_kek`.
pub struct Privilege {
    reads: Arc<dyn DaemonReads>,
}

impl Privilege {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }

    /// The sudo item from the `sudo` facts.
    fn sudo_item(sudo: &Value, running: Option<(u64, u64, u64)>) -> CheckResult {
        let id = NO_OWNER_TOKEN_OR_SUDO.id;
        let subject = Subject::new(SubjectKind::Server, SUDO_ID, SUDO_NAME, None);
        match s(sudo, "result") {
            Some("ok") => CheckResult::item(
                id,
                subject,
                Status::Pass,
                format!("No passwordless sudo entry for the user {} runs as, other than {}'s own helper lines.", product_name!(), product_name!()),
            ),
            Some("other") => {
                let mut reasons = Vec::new();
                let mut fixes = Vec::new();
                for e in sudo.get("other").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                    if e.get("leftover").is_some() {
                        continue;
                    }
                    let cmd = s(e, "command").unwrap_or("");
                    let run_as = s(e, "runAs").unwrap_or("");
                    reasons.push(format!("`{cmd}` as `{run_as}`"));
                    fixes.push(format!(
                        "Remove the passwordless sudo entry for `{cmd}` for the user {} runs as. Leave {}'s own helper line in place.",
                        product_name!(),
                        product_name!()
                    ));
                }
                for l in sudo.get("leftover").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                    let line = format!("{} NOPASSWD {}", s(l, "runAs").unwrap_or(""), s(l, "command").unwrap_or(""));
                    reasons.push(format!("`{line}`: {}", leftover_sentence()));
                    fixes.push(leftover_fix(&line, running, LEFTOVER_SUDOERS_REMOVED_IN));
                }
                let listed = reasons.join("; ");
                CheckResult::item(id, subject, Status::Gap, format!("Other passwordless sudo entries: {}.", listed.trim_end_matches('.')))
                    .with_fix(fixes.join(" "))
            }
            _ => CheckResult::item(id, subject, Status::Unknown, SudoUnread::reason(s(sudo, "why").unwrap_or(""))),
        }
    }
}

impl Collector for Privilege {
    fn id(&self) -> &'static str {
        PRIVILEGE_COLLECTOR
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Agents
    }
    fn checks(&self) -> &'static [CheckDef] {
        &PRIVILEGE_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        // The sudo half runs even when k2.db can't be read: it is a server
        // item, and `vault.config` reads it.
        let sudo = sudo_facts(self.reads.sudo_list(&SUDO_REQUEST), ctx.platform);
        let (agents, any, sql) = match ctx.open_k2_db().and_then(|conn| {
            let (projects, sql) = read_projects(&conn)?;
            let (principals, _) = resolve_principals(&conn, &projects)?;
            Ok((projects, principals, sql))
        }) {
            Ok((projects, principals, sql)) => {
                let fence = FenceView::read(&ctx.fence, &projects);
                let agents: Vec<Value> =
                    projects.iter().map(|p| Value::Object(agent_facts(p, principals.get(&p.id), &fence))).collect();
                (Some(agents), fence.any_unfenced, sql)
            }
            Err(_) => (None, true, "k2.db:projects (unreadable)".to_string()),
        };
        Ok(collected(
            json!({
                "platform": ctx.platform.as_str(),
                "runningVersion": env!("CARGO_PKG_VERSION"),
                "anyAgentUnfenced": any,
                "agentsReadable": agents.is_some(),
                "agents": agents.unwrap_or_default(),
                "sudo": sudo,
            }),
            format!(
                "cmd {} {} (env {}; timeout {} s); live sessions' fence records; {sql}",
                SUDO_REQUEST.program,
                SUDO_REQUEST.args.join(" "),
                SUDO_REQUEST.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "),
                SUDO_REQUEST.timeout.as_secs()
            ),
            SourceKind::Command,
            "sudo -n -l (the daemon's user), live session fence records",
            vec![
                "sudo -l: Defaults lines, host names, command arguments (only run-as, NOPASSWD and the command path are kept)".into(),
                "sudo stderr (never kept)".into(),
                "the owner token (never read: only the live fence state is used)".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = NO_OWNER_TOKEN_OR_SUDO.id;
        let platform = s(facts, "platform").unwrap_or("");
        let mut items = Vec::new();
        for a in list(facts, "agents") {
            let r = fence_result(
                id,
                &a,
                platform,
                ", so it can read the owner token",
                "Every live session runs fenced, so it can't read the owner token.",
            );
            let why = flag(&a, "agentUnfenced").then(|| crate::compliance::framework::self_reported_agent_reason(s(&a, "name").unwrap_or("")));
            items.push(labelled(r, why));
        }
        if !flag(facts, "agentsReadable") {
            items.push(CheckResult::server(id, Status::Unknown, "The agents couldn't be read, so the owner-token half can't be told."));
        }
        let running = s(facts, "runningVersion").and_then(super::common::parse_version);
        let sudo = facts.get("sudo").cloned().unwrap_or(Value::Null);
        items.push(Self::sudo_item(&sudo, running));
        let mut head = headline(
            id,
            &items,
            "No agent can read the owner token, and the daemon's user has no other passwordless sudo.",
            "No agents on this server.",
        );
        if head.status != Status::Gap {
            head.fix = None;
        }
        // The headline names the items; when the agents couldn't be read
        // the unknown server line above is the headline.
        if items.iter().any(|r| r.subject.kind == SubjectKind::Server && r.subject.id == crate::compliance::framework::SERVER_SUBJECT_ID) {
            return items;
        }
        items.insert(0, head);
        items
    }

    fn item_owner(&self, check_id: &str, kind: SubjectKind, subject_name: &str, mode: OwnerMode) -> Option<OwnerLabel> {
        (check_id == NO_OWNER_TOKEN_OR_SUDO.id && mode == OwnerMode::Hosted && kind == SubjectKind::Server && subject_name == SUDO_NAME)
            .then_some(OwnerLabel::Alakazam)
    }
}
