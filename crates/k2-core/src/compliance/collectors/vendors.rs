//! B-3j Vendors (pack §4.11): `vendors.register`.
//!
//! TSC: CC9.2 (vendor and business partner risk), C1.1 (AAC-10).
//!
//! A generated list: the LLM tools signed in on this server
//! (`llm_accounts.tool`), the agent presets in use, and each agent's
//! default agent and model. Vendor reviews aren't recorded, so the check
//! always reads unknown. Kept per account: `id, tool, kind, state` (never
//! email, org, plan or usage); per preset: `id, label` (never the command
//! or env).

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::common::{collected, columns, db_err, read_projects, s, table_exists};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, Subject};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status, SubjectKind};

pub const REGISTER: CheckDef = CheckDef {
    id: "vendors.register",
    area: Area::Vendors,
    group: None,
    title: "Vendors are listed and reviewed",
    criteria: &["CC9.2", "C1.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Keep each vendor's security report on file.",
};

static CHECKS: [CheckDef; 1] = [REGISTER];

/// The reason the check always shows.
pub const REASON: &str = "Vendor list generated. Vendor reviews aren't recorded on this server.";

const ACCOUNTS_SQL: &str = "SELECT id, tool, kind, state FROM llm_accounts WHERE removed_at IS NULL ORDER BY tool, position";
const PRESETS_SQL: &str = "SELECT id, label FROM agent_presets";

/// The company behind each LLM tool K2 signs in to.
pub fn tool_vendor(tool: &str) -> &'static str {
    match tool {
        "claude" => "Anthropic",
        "codex" => "OpenAI",
        "grok" => "xAI",
        "gemini" => "Google",
        _ => "Other",
    }
}

/// `vendors.register@1`
pub struct Register;

impl Collector for Register {
    fn id(&self) -> &'static str {
        "vendors.register"
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Vendors
    }
    fn checks(&self) -> &'static [CheckDef] {
        &CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let conn = ctx.open_k2_db()?;
        let mut accounts = Vec::new();
        if table_exists(&conn, "llm_accounts")? && columns(&conn, "llm_accounts")?.iter().any(|c| c == "removed_at") {
            let mut st = conn.prepare(ACCOUNTS_SQL).map_err(db_err)?;
            let rows = st
                .query_map([], |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "tool": r.get::<_, String>(1)?,
                        "kind": r.get::<_, Option<String>>(2)?,
                        "state": r.get::<_, Option<String>>(3)?,
                    }))
                })
                .map_err(db_err)?;
            accounts = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        }
        let mut presets: BTreeMap<String, String> = BTreeMap::new();
        if table_exists(&conn, "agent_presets")? {
            let mut st = conn.prepare(PRESETS_SQL).map_err(db_err)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_err)?;
            for row in rows {
                let (id, label) = row.map_err(db_err)?;
                presets.insert(id, label);
            }
        }
        let (projects, proj_sql) = read_projects(&conn)?;
        let agents: Vec<Value> = projects
            .iter()
            .map(|p| {
                json!({
                    "workspaceId": p.id,
                    "agent": p.name,
                    "defaultAgent": p.default_agent.as_ref().map(|a| presets.get(a).cloned().unwrap_or_else(|| a.clone())),
                    "defaultModel": p.default_model,
                })
            })
            .collect();
        let in_use: Vec<Value> = projects
            .iter()
            .filter_map(|p| p.default_agent.as_ref())
            .filter_map(|a| presets.get(a).map(|l| json!({"id": a, "label": l})))
            .collect();
        Ok(collected(
            json!({"llmAccounts": accounts, "presetsInUse": in_use, "agents": agents}),
            format!("{ACCOUNTS_SQL}; {PRESETS_SQL}; {proj_sql}"),
            SourceKind::Table,
            "k2.db:llm_accounts, agent_presets, projects",
            vec![
                "llm_accounts: label, email, org, plan, usage_json, detail (never read)".into(),
                "agent_presets: command, env (never read)".into(),
                "projects.path".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let id = REGISTER.id;
        let empty = Vec::new();
        // vendor -> (tools, agents using it)
        let mut vendors: BTreeMap<&'static str, (Vec<String>, Vec<String>)> = BTreeMap::new();
        for a in facts.get("llmAccounts").and_then(Value::as_array).unwrap_or(&empty) {
            let tool = s(a, "tool").unwrap_or("");
            let e = vendors.entry(tool_vendor(tool)).or_default();
            if !e.0.iter().any(|t| t == tool) {
                e.0.push(tool.to_string());
            }
        }
        for ag in facts.get("agents").and_then(Value::as_array).unwrap_or(&empty) {
            let name = s(ag, "agent").unwrap_or("").to_string();
            let preset = s(ag, "defaultAgent").unwrap_or("").to_ascii_lowercase();
            for (tool, vendor) in [("claude", "Anthropic"), ("codex", "OpenAI"), ("grok", "xAI"), ("gemini", "Google")] {
                if preset.contains(tool) {
                    let e = vendors.entry(vendor).or_default();
                    if !e.1.contains(&name) {
                        e.1.push(name.clone());
                    }
                }
            }
        }
        let mut out = vec![CheckResult::server(id, Status::Unknown, REASON)];
        for (vendor, (tools, agents)) in vendors {
            let mut reason = format!("Tools: {}.", if tools.is_empty() { "none signed in".to_string() } else { tools.join(", ") });
            if !agents.is_empty() {
                reason.push_str(&format!(" Used by: {}.", agents.join(", ")));
            }
            reason.push_str(" No review on record.");
            out.push(CheckResult::item(id, Subject::new(SubjectKind::Vendor, vendor, vendor, None), Status::Unknown, reason));
        }
        out
    }
}
