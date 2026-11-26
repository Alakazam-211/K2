//! B-3i Agents: what agents build, R0 part (pack §4.10):
//! `agents.built_tools_inventory` (W1), `agents.built_versions_approved`
//! (W2) and `agents.built_tools_access` (W4), one collector,
//! `agents.built_tools@1`.
//!
//! TSC: CC6.1, CC8.1 (software changes are authorised and recorded),
//! CC6.3, CC6.6 (access held is approved). Agent Actor Controls AAC-13
//! (K5 PRD).
//!
//! Agent-built: `apps.created_by`, `deployments.actor`, `jobs.created_by`
//! and `workspace_heartbeats.created_by` starting `agent:`, and the
//! `published_services` of an agent-built App. `agent:<x>` holds the
//! agent's handle, so each handle is resolved to a workspace id at
//! collection time and the id is what the item records; a handle that
//! matches no workspace or more than one is unresolved (unknown), never
//! guessed. Kept per R-4: `deploy_audit` `seq, subject_kind, subject_id,
//! event, actor, on_behalf_of, at, hash`; `app_widenings` `id, kind,
//! app_id, workspace_id, requested_by, status, decided_by, decided_at,
//! confirm_via, requested_at, expires_at`; vault grants as metadata only.

use std::collections::HashMap;

use rusqlite::Connection;
use serde_json::{json, Value};

use super::agent_behaviour::BEHAVIOUR_ID;
use super::agents_common::{
    actor_facts, headline, is_person, labelled, parse_actor, resolve_principals, secs_or_ms, self_report, Accounts, Actor,
    FenceView, HandleAt, HandleIndex, PrincipalInfo,
};
use super::common::{collected, columns, day_of, db_err, read_projects, s, table_exists};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, Subject};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status, SubjectKind};

pub const BUILT_TOOLS_INVENTORY: CheckDef = CheckDef {
    id: "agents.built_tools_inventory",
    area: Area::Agents,
    group: Some("build"),
    title: "Tools agents built have a named person",
    criteria: &["CC6.1", "CC8.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Set the person the building agent acts for in its workspace settings.",
};
pub const BUILT_VERSIONS_APPROVED: CheckDef = CheckDef {
    id: "agents.built_versions_approved",
    area: Area::Agents,
    group: Some("build"),
    title: "Each live version of an agent-built App was approved by a person",
    criteria: &["CC8.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Review the App's live version and redeploy it yourself, or approve it when it next asks.",
};
pub const BUILT_TOOLS_ACCESS: CheckDef = CheckDef {
    id: "agents.built_tools_access",
    area: Area::Agents,
    group: Some("build"),
    title: "Access agent-built tools hold was approved by a person",
    criteria: &["CC6.3", "CC6.6"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Review the access the tool holds in Settings → Apps → <app> → Access.",
};

static CHECKS: [CheckDef; 3] = [BUILT_TOOLS_INVENTORY, BUILT_VERSIONS_APPROVED, BUILT_TOOLS_ACCESS];

pub const BUILT_TOOLS_ID: &str = "agents.built_tools";

/// An agent's own non-loosening widening (`access::self_apply`, K2 Q10).
pub const SWITCH_2: &str = "switch-2";
/// W4's reason for a widening the agent approved under its own switch.
pub const SWITCH_2_REASON: &str = "Approved by the agent's own switch, which an Owner/Admin turned on.";
/// `app_widenings.status` values (0168).
const WIDENING_STATUSES: &[&str] = &["pending", "approved", "denied", "withdrawn", "expired", "failed"];

const APPS_SQL: &str =
    "SELECT app_id, service_id, owner_workspace, live_deployment, live_tree_hash, live_seed, created_by, created_at FROM apps ORDER BY app_id";
const DEPLOY_SQL: &str =
    "SELECT id, app_id, actor, tree_hash, to_seed, result, started_at, live_at FROM deployments ORDER BY app_id, started_at, id";
const SERVICES_SQL: &str = "SELECT id, project_id, name FROM published_services ORDER BY id";
const JOBS_SQL: &str = "SELECT id, workspace_id, name, created_by FROM jobs ORDER BY id";
const AUDIT_SQL: &str = "SELECT seq, subject_kind, subject_id, event, actor, on_behalf_of, at, hash FROM deploy_audit \
     WHERE subject_kind = 'app' AND event = 'widening_approved' ORDER BY seq";
const WIDEN_SQL: &str = "SELECT id, kind, app_id, workspace_id, requested_by, status, decided_by, decided_at, confirm_via, requested_at, expires_at \
     FROM app_widenings ORDER BY requested_at, id";

/// The author of a tool, resolved by handle to a workspace id.
fn author_facts(
    created_by: &str,
    idx: &HandleIndex,
    names: &HashMap<String, String>,
    principals: &HashMap<String, PrincipalInfo>,
    accounts: &Accounts,
    fence: &FenceView,
) -> Value {
    let (handle, resolved) = match parse_actor(created_by) {
        Actor::Agent(h) => {
            let r = idx.now(&h);
            (Some(h), Some(r))
        }
        _ => (None, None),
    };
    let (resolution, ws) = match resolved {
        None => ("missing", None),
        Some(HandleAt::Ws(ws)) => ("id", Some(ws)),
        Some(HandleAt::NoMatch { ambiguous: true }) => ("ambiguous", None),
        Some(_) => ("none", None),
    };
    let info = ws.as_ref().and_then(|w| principals.get(w));
    json!({
        "createdBy": created_by,
        "handle": handle,
        "resolution": resolution,
        "workspaceId": ws,
        "agent": ws.as_ref().and_then(|w| names.get(w)),
        "principal": info.map(PrincipalInfo::facts),
        "principalName": info.and_then(|i| i.login.as_deref()).map(|l| accounts.display(l)),
        "authorUnfenced": ws.as_ref().is_none_or(|w| fence.unfenced(w)),
    })
}

fn opt_ms(v: Option<i64>) -> Option<i64> {
    v.map(secs_or_ms)
}

/// `agents.built_tools@1`.
pub struct BuiltTools;

impl Collector for BuiltTools {
    fn id(&self) -> &'static str {
        BUILT_TOOLS_ID
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Agents
    }
    fn checks(&self) -> &'static [CheckDef] {
        &CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let conn = ctx.open_k2_db()?;
        let (projects, psql) = read_projects(&conn)?;
        let (principals, pq) = resolve_principals(&conn, &projects)?;
        let (idx, hq) = HandleIndex::read(&conn, &projects)?;
        let fence = FenceView::read(&ctx.fence, &projects);
        let accounts = Accounts::read(&ctx.k2_home);
        let names: HashMap<String, String> = projects.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
        let mut queries = vec![psql, pq, hq];
        let author = |created_by: &str| author_facts(created_by, &idx, &names, &principals, &accounts, &fence);

        let tables = read_tables(&conn, &mut queries)?;
        drop(conn);
        let grants = ctx.vault_meta.grants().ok();

        let mut tools = Vec::new();
        // Apps: agent-built by `created_by`, or by an agent's deploy.
        for app in &tables.apps {
            let deps: Vec<&Dep> = tables.deps.iter().filter(|d| d.app_id == app.id).collect();
            let agent_dep = deps.iter().rev().find(|d| matches!(parse_actor(&d.actor), Actor::Agent(_)));
            let by = if matches!(parse_actor(&app.created_by), Actor::Agent(_)) {
                app.created_by.clone()
            } else if let Some(d) = agent_dep {
                d.actor.clone()
            } else {
                continue;
            };
            let current = app.live_deployment.as_ref().and_then(|live| deps.iter().position(|d| &d.id == live));
            let current_facts = current.map(|i| {
                let d = deps[i];
                json!({
                    "deploymentId": d.id,
                    "n": i + 1,
                    "hash": app.live_tree_hash.clone().or_else(|| d.tree_hash.clone()).or_else(|| app.live_seed.clone()),
                    "actor": actor_facts(&d.actor, &accounts),
                    "startedAt": opt_ms(Some(d.started_at)),
                })
            });
            // Approvals since the version before the live one.
            let since = current.and_then(|i| i.checked_sub(1)).map(|p| deps[p].started_at).unwrap_or(i64::MIN);
            let approvals: Vec<Value> = tables
                .approvals
                .iter()
                .filter(|a| a.subject_id == app.id && a.at >= since)
                .map(|a| json!({"seq": a.seq, "at": opt_ms(Some(a.at)), "hash": a.hash, "by": actor_facts(&a.actor, &accounts)}))
                .collect();
            let first = deps.iter().filter(|d| d.live_at.is_some()).map(|d| d.started_at).min();
            let services: Vec<Value> = tables
                .services
                .iter()
                .filter(|sv| app.service_id.as_deref() == Some(sv.0.as_str()))
                .map(|sv| json!({"id": sv.0, "workspaceId": sv.1, "name": sv.2}))
                .collect();
            let mut consumers = vec![app.id.clone(), format!("app:{}", app.id)];
            if let Some(sid) = &app.service_id {
                consumers.extend([sid.clone(), format!("published_service:{sid}"), format!("service:{sid}")]);
            }
            let widenings: Vec<Value> = tables
                .widenings
                .iter()
                .filter(|w| w.app_id.as_deref() == Some(app.id.as_str()))
                .map(|w| {
                    json!({
                        "id": w.id,
                        "kind": w.kind,
                        "status": w.status,
                        "requestedBy": w.requested_by,
                        "decidedBy": w.decided_by,
                        "decidedAt": opt_ms(w.decided_at),
                        "confirmVia": w.confirm_via,
                        "decidedByPerson": w.decided_by.as_deref().is_some_and(is_person),
                        "workspaceId": w.workspace_id,
                    })
                })
                .collect();
            tools.push(json!({
                "toolId": format!("app:{}", app.id),
                "kind": "app",
                "name": app.id,
                "workspaceId": app.owner_ws,
                "author": author(&by),
                "firstDeployedAt": opt_ms(first),
                "currentVersion": current_facts,
                "versionApprovals": approvals,
                "services": services,
                "widenings": widenings,
                "vaultGrants": grants_for(grants.as_deref(), &consumers),
            }));
        }
        // Jobs and heartbeats: agent-built by `created_by` (an empty one is
        // listed with its author missing).
        for j in &tables.jobs {
            if !matches!(parse_actor(&j.3), Actor::Agent(_) | Actor::Missing) {
                continue;
            }
            let consumers = vec![format!("job:{}/{}", j.1, j.0), format!("{}/{}", j.1, j.0)];
            tools.push(json!({
                "toolId": format!("job:{}", j.0),
                "kind": "job",
                "name": j.2,
                "workspaceId": j.1,
                "author": author(&j.3),
                "vaultGrants": grants_for(grants.as_deref(), &consumers),
            }));
        }
        for h in &tables.heartbeats {
            if !matches!(parse_actor(&h.3), Actor::Agent(_) | Actor::Missing) {
                continue;
            }
            tools.push(json!({
                "toolId": format!("heartbeat:{}", h.0),
                "kind": "heartbeat",
                "name": h.2,
                "workspaceId": h.1,
                "author": author(&h.3),
            }));
        }
        Ok(collected(
            json!({
                "anyAgentUnfenced": fence.any_unfenced,
                "vaultReadable": grants.is_some(),
                "tools": tools,
            }),
            format!("{}; vault grants metadata", queries.join("; ")),
            SourceKind::Table,
            "k2.db:apps, deployments, published_services, jobs, workspace_heartbeats, deploy_audit, app_widenings; vault.db:grants",
            vec![
                "deploy_audit.payload_json (never read)".into(),
                "app_widenings.body_json, diff_json, summary, reasons_json, reason, decision_reason, result_json (never read)".into(),
                "jobs.argv_json, cwd; published_services.cmd, cwd; workspace_heartbeats.body (never read)".into(),
                "vault grants: values never read".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        let any = facts.get("anyAgentUnfenced").and_then(Value::as_bool).unwrap_or(true);
        let vault_readable = facts.get("vaultReadable").and_then(Value::as_bool).unwrap_or(false);
        let tools = facts.get("tools").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        let mut w1 = Vec::new();
        let mut w2 = Vec::new();
        let mut w4 = Vec::new();
        for t in tools {
            let a = t.get("author").cloned().unwrap_or(Value::Null);
            let name = s(t, "name").unwrap_or("");
            let agent = s(&a, "agent").unwrap_or("");
            let owner = a.pointer("/principal/login").and_then(Value::as_str).map(str::to_string);
            let subject = Subject::new(SubjectKind::Tool, s(t, "toolId").unwrap_or(""), name, owner);
            let sr = self_report(
                (!agent.is_empty()).then_some(agent),
                a.get("authorUnfenced").and_then(Value::as_bool).unwrap_or(true),
                any,
            );
            // W1
            let by = s(&a, "createdBy").unwrap_or("");
            let source = a.pointer("/principal/source").and_then(Value::as_str).unwrap_or("none");
            let r = match s(&a, "resolution") {
                Some("missing") => CheckResult::item(BUILT_TOOLS_INVENTORY.id, subject.clone(), Status::Unknown, "No author on record for this tool."),
                Some("ambiguous") => CheckResult::item(
                    BUILT_TOOLS_INVENTORY.id,
                    subject.clone(),
                    Status::Unknown,
                    format!("Its author `{by}` matches more than one workspace, so it can't be tied to an agent."),
                ),
                Some("id") => match source {
                    "field" | "hirer" | "ledger_user" | "ledger_owner_token" => {
                        let person = s(&a, "principalName").map(|p| format!(", which acts for `{p}`")).unwrap_or_else(|| ", which has a named person on record".into());
                        CheckResult::item(BUILT_TOOLS_INVENTORY.id, subject.clone(), Status::Pass, format!("Built by `{agent}`{person}."))
                    }
                    "asserted" => CheckResult::item(
                        BUILT_TOOLS_INVENTORY.id,
                        subject.clone(),
                        Status::Unknown,
                        format!("Built by `{agent}`; asserted: its only record of a person is an app's own claim."),
                    ),
                    _ => CheckResult::item(BUILT_TOOLS_INVENTORY.id, subject.clone(), Status::Gap, format!("Built by `{agent}`, which has no named person on record."))
                        .with_fix(format!("`{name}` was built by `{agent}`, which has no named person. Set one in its workspace settings.")),
                },
                _ => CheckResult::item(
                    BUILT_TOOLS_INVENTORY.id,
                    subject.clone(),
                    Status::Unknown,
                    format!("Its author `{by}` matches no workspace, so it can't be tied to an agent."),
                ),
            };
            w1.push(labelled(r, sr.clone()));

            // W2: the live version of an agent-built App.
            if let Some(cur) = t.get("currentVersion").filter(|c| c.is_object()) {
                let n = cur.get("n").and_then(Value::as_u64).unwrap_or(0);
                let rated = |v: &Value| v.get("rating").and_then(Value::as_str) == Some("approver");
                let approval = t
                    .get("versionApprovals")
                    .and_then(Value::as_array)
                    .and_then(|v| v.iter().rev().find(|e| e.get("by").is_some_and(rated)));
                let deployer = cur.get("actor").filter(|v| rated(v));
                let r = if let Some(e) = approval {
                    let when = e.get("at").and_then(Value::as_i64).map(|a| format!(" on {}", day_of(a))).unwrap_or_default();
                    CheckResult::item(
                        BUILT_VERSIONS_APPROVED.id,
                        subject.clone(),
                        Status::Pass,
                        format!("v{n} approved by `{}`{when}.", e.pointer("/by/by").and_then(Value::as_str).unwrap_or("?")),
                    )
                } else if let Some(d) = deployer {
                    CheckResult::item(
                        BUILT_VERSIONS_APPROVED.id,
                        subject.clone(),
                        Status::Pass,
                        format!("v{n} deployed by `{}`.", s(d, "by").unwrap_or("?")),
                    )
                } else {
                    CheckResult::item(BUILT_VERSIONS_APPROVED.id, subject.clone(), Status::Unknown, format!("No approval on record for `{name}` v{n}."))
                        .with_fix(format!("Review `{name}` v`{n}` and redeploy it yourself, or approve it when it next asks."))
                };
                w2.push(labelled(r, sr.clone()));
            }

            // W4: apps and jobs (the tools that can hold grants).
            if s(t, "kind") == Some("heartbeat") {
                continue;
            }
            let mut gaps = Vec::new();
            let mut unknown = Vec::new();
            let mut switch2 = false;
            for g in t.get("vaultGrants").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                if !g.get("byPerson").and_then(Value::as_bool).unwrap_or(false) {
                    gaps.push(format!(
                        "vault grant `{}` was made by `{}`, not a person",
                        s(g, "secretId").unwrap_or("?"),
                        s(g, "grantedBy").unwrap_or("?")
                    ));
                }
            }
            for w in t.get("widenings").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                let status = s(w, "status").unwrap_or("");
                let wid = s(w, "id").unwrap_or("?");
                if !WIDENING_STATUSES.contains(&status) {
                    unknown.push(format!("widening `{wid}` has a status this check doesn't know"));
                    continue;
                }
                if status != "approved" {
                    // Pending and closed widenings aren't in effect (K2 Q10).
                    continue;
                }
                if s(w, "confirmVia") == Some(SWITCH_2) {
                    switch2 = true;
                } else if !w.get("decidedByPerson").and_then(Value::as_bool).unwrap_or(false) {
                    gaps.push(format!("widening `{wid}` is in effect, approved by `{}`, not a person", s(w, "decidedBy").unwrap_or("nobody")));
                }
            }
            if switch2 {
                // Link B3's evidence for the switch this rests on.
                let _ = ctx.facts_of(BEHAVIOUR_ID);
            }
            let id = BUILT_TOOLS_ACCESS.id;
            let r = if !gaps.is_empty() {
                CheckResult::item(id, subject.clone(), Status::Gap, format!("{}.", capitalise(&gaps.join("; "))))
                    .with_fix(format!("Review the access `{name}` holds in Settings → Apps → `{name}` → Access."))
            } else if !unknown.is_empty() {
                CheckResult::item(id, subject.clone(), Status::Unknown, format!("{}.", capitalise(&unknown.join("; "))))
            } else if !vault_readable {
                CheckResult::item(id, subject.clone(), Status::Unknown, "The vault's grants couldn't be read.")
            } else if switch2 {
                CheckResult::item(id, subject.clone(), Status::Pass, SWITCH_2_REASON)
            } else {
                CheckResult::item(id, subject.clone(), Status::Pass, "Every grant and widening it holds was approved by a person.")
            };
            w4.push(labelled(r, sr));
        }
        let mut out = Vec::new();
        for (def, mut items, pass, none) in [
            (BUILT_TOOLS_INVENTORY, w1, "Every agent-built tool has a named person.", "No agent-built tools on this server."),
            (BUILT_VERSIONS_APPROVED, w2, "Every live version of an agent-built App was approved by a person.", "No agent-built App is deployed."),
            (BUILT_TOOLS_ACCESS, w4, "The access agent-built tools hold was approved by a person.", "No agent-built tools on this server."),
        ] {
            let mut head = headline(def.id, &items, pass, none);
            if head.status != Status::Gap {
                head.fix = None;
            }
            items.insert(0, head);
            out.extend(items);
        }
        out
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Vault grants to one of `consumers` (metadata only, R-1).
fn grants_for(grants: Option<&[crate::compliance::vault::GrantMeta]>, consumers: &[String]) -> Value {
    let Some(gs) = grants else { return Value::Null };
    Value::Array(
        gs.iter()
            .filter(|g| consumers.iter().any(|c| *c == g.consumer))
            .map(|g| {
                json!({
                    "grantId": g.grant_id,
                    "secretId": g.secret_id,
                    "consumer": g.consumer,
                    "delivery": g.delivery,
                    "grantedBy": g.granted_by,
                    "grantedAt": g.granted_at,
                    "expiresAt": g.expires_at,
                    "byPerson": is_person(&g.granted_by),
                })
            })
            .collect(),
    )
}

struct AppRow {
    id: String,
    service_id: Option<String>,
    owner_ws: String,
    live_deployment: Option<String>,
    live_tree_hash: Option<String>,
    live_seed: Option<String>,
    created_by: String,
}

struct Dep {
    id: String,
    app_id: String,
    actor: String,
    tree_hash: Option<String>,
    started_at: i64,
    live_at: Option<i64>,
}

struct Approval {
    seq: i64,
    subject_id: String,
    actor: String,
    at: i64,
    hash: String,
}

struct Widening {
    id: String,
    kind: String,
    app_id: Option<String>,
    workspace_id: String,
    requested_by: String,
    status: String,
    decided_by: Option<String>,
    decided_at: Option<i64>,
    confirm_via: Option<String>,
}

#[derive(Default)]
struct Tables {
    apps: Vec<AppRow>,
    deps: Vec<Dep>,
    /// (id, project id, name)
    services: Vec<(String, String, String)>,
    /// (id, workspace id, name, created_by)
    jobs: Vec<(String, String, String, String)>,
    /// (id, project id, name, created_by)
    heartbeats: Vec<(String, String, String, String)>,
    approvals: Vec<Approval>,
    widenings: Vec<Widening>,
}

fn read_tables(conn: &Connection, queries: &mut Vec<String>) -> Result<Tables, CollectError> {
    let mut t = Tables::default();
    if table_exists(conn, "apps")? {
        let mut st = conn.prepare(APPS_SQL).map_err(db_err)?;
        let rows = st
            .query_map([], |r| {
                Ok(AppRow {
                    id: r.get(0)?,
                    service_id: r.get(1)?,
                    owner_ws: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    live_deployment: r.get(3)?,
                    live_tree_hash: r.get(4)?,
                    live_seed: r.get(5)?,
                    created_by: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                })
            })
            .map_err(db_err)?;
        t.apps = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(APPS_SQL.into());
    }
    if table_exists(conn, "deployments")? {
        let mut st = conn.prepare(DEPLOY_SQL).map_err(db_err)?;
        let rows = st
            .query_map([], |r| {
                Ok(Dep {
                    id: r.get(0)?,
                    app_id: r.get(1)?,
                    actor: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    tree_hash: r.get(3)?,
                    started_at: r.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    live_at: r.get(7)?,
                })
            })
            .map_err(db_err)?;
        t.deps = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(DEPLOY_SQL.into());
    }
    if table_exists(conn, "published_services")? {
        let mut st = conn.prepare(SERVICES_SQL).map_err(db_err)?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(db_err)?;
        t.services = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(SERVICES_SQL.into());
    }
    if table_exists(conn, "jobs")? {
        let mut st = conn.prepare(JOBS_SQL).map_err(db_err)?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, Option<String>>(3)?.unwrap_or_default())))
            .map_err(db_err)?;
        t.jobs = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(JOBS_SQL.into());
    }
    if table_exists(conn, "workspace_heartbeats")? {
        let have = columns(conn, "workspace_heartbeats")?;
        let has = |c: &str| have.iter().any(|h| h == c);
        let by = if has("created_by") { "created_by" } else { "''" };
        let mut wh = Vec::new();
        if has("kind") {
            wh.push("kind <> 'mail_digest'");
        }
        if has("retired_at") {
            wh.push("retired_at IS NULL");
        }
        let filter = if wh.is_empty() { String::new() } else { format!(" WHERE {}", wh.join(" AND ")) };
        let sql = format!("SELECT id, project_id, name, {by} FROM workspace_heartbeats{filter} ORDER BY id");
        let mut st = conn.prepare(&sql).map_err(db_err)?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, Option<String>>(3)?.unwrap_or_default())))
            .map_err(db_err)?;
        t.heartbeats = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(sql);
    }
    if table_exists(conn, "deploy_audit")? {
        let mut st = conn.prepare(AUDIT_SQL).map_err(db_err)?;
        let rows = st
            .query_map([], |r| {
                Ok(Approval {
                    seq: r.get(0)?,
                    subject_id: r.get(2)?,
                    actor: r.get(4)?,
                    at: r.get(6)?,
                    hash: r.get(7)?,
                })
            })
            .map_err(db_err)?;
        t.approvals = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(AUDIT_SQL.into());
    }
    if table_exists(conn, "app_widenings")? {
        let mut st = conn.prepare(WIDEN_SQL).map_err(db_err)?;
        let rows = st
            .query_map([], |r| {
                Ok(Widening {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    app_id: r.get(2)?,
                    workspace_id: r.get(3)?,
                    requested_by: r.get(4)?,
                    status: r.get(5)?,
                    decided_by: r.get(6)?,
                    decided_at: r.get(7)?,
                    confirm_via: r.get(8)?,
                })
            })
            .map_err(db_err)?;
        t.widenings = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        queries.push(WIDEN_SQL.into());
    }
    Ok(t)
}
