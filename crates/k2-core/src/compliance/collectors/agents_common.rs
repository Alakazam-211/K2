//! Shared pieces of the Agents-area collectors (pack §4.8–§4.10, build
//! items B-3h, B-3i): the logins and their roles, who an actor label
//! names, the hire relation and the person an agent acts for, handles to
//! workspace ids, the switch table, live fence state per agent, the §3.6
//! self-reported rule, and the daemon user's `sudo -n -l` read.
//!
//! Every helper here reads; none writes. Control ideas come from the
//! public AICPA Trust Services Criteria named on each check; nothing here
//! comes from a compliance vendor.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{json, Value};

use super::common::{columns, db_err, read_json, s, table_exists, Project};
use crate::compliance::fence::{AgentFence, FenceSnapshot, FenceState, SessionKind, NO_RECORD};
use crate::compliance::framework::{
    self_reported_agent_reason, CheckResult, CollectError, ErrorCode, Platform, SELF_REPORTED_RECORD,
};
use crate::compliance::{rollup, Status};

// ── logins ───────────────────────────────────────────────────────────

/// One login from `connect-users.json`: id, name and role only (R-2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Account {
    pub id: String,
    pub username: String,
    /// Lower case: `owner`, `admin`, `member`, ...
    pub role: String,
}

impl Account {
    pub fn is_owner_or_admin(&self) -> bool {
        self.role == "owner" || self.role == "admin"
    }
}

/// The logins, keyed by lower-case name and by id. Unreadable: empty and
/// `readable = false`, so no login rates as an approver (the safe side).
#[derive(Clone, Debug, Default)]
pub(super) struct Accounts {
    by_name: HashMap<String, Account>,
    by_id: HashMap<String, Account>,
    pub readable: bool,
}

impl Accounts {
    pub fn read(home: &Path) -> Self {
        let Ok(Some(v)) = read_json(&home.join(super::access::USERS_FILE)) else { return Self::default() };
        let mut out = Self { readable: true, ..Self::default() };
        for u in v.get("users").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            let name = s(u, "username").unwrap_or("").trim().to_string();
            if name.is_empty() {
                continue;
            }
            let id = s(u, "id").filter(|i| !i.is_empty()).unwrap_or(name.as_str()).to_string();
            let role = s(u, "role").unwrap_or("").to_ascii_lowercase();
            let a = Account { id: id.clone(), username: name.clone(), role };
            out.by_name.insert(name.to_ascii_lowercase(), a.clone());
            out.by_id.insert(id, a);
        }
        out
    }

    pub fn by_name(&self, name: &str) -> Option<&Account> {
        self.by_name.get(&name.trim().to_ascii_lowercase())
    }

    pub fn by_id(&self, id: &str) -> Option<&Account> {
        self.by_id.get(id)
    }

    /// A login id as people read it: its name, else the id itself.
    pub fn display(&self, id: &str) -> String {
        self.by_id(id).map(|a| a.username.clone()).unwrap_or_else(|| id.to_string())
    }
}

// ── actor labels ─────────────────────────────────────────────────────

/// Who an actor label names. K2 writes several forms: `owner` and
/// `owner-token` (the owner token), `login:<n>`, `user:<n>` and
/// `owner:<n>` (a login), `agent:<handle>[/<session>]`, `shell:<handle>`,
/// `api-key:<id>`, `system`; `permission_requests.answered_by` holds a
/// bare login name (C-2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Actor {
    OwnerToken,
    Login(String),
    /// An agent, by handle (never an id: handles are resolved separately).
    Agent(String),
    /// Anything else (`shell:`, `api-key:`, an unknown prefix).
    Other(String),
    /// Empty or `-`.
    Missing,
}

pub(super) fn parse_actor(raw: &str) -> Actor {
    let t = raw.trim();
    if t.is_empty() || t == "-" {
        return Actor::Missing;
    }
    if t == "owner" || t == "owner-token" {
        return Actor::OwnerToken;
    }
    for p in ["login:", "user:", "owner:"] {
        if let Some(n) = t.strip_prefix(p) {
            return if n.trim().is_empty() { Actor::Other(t.to_string()) } else { Actor::Login(n.trim().to_string()) };
        }
    }
    if let Some(rest) = t.strip_prefix("agent:") {
        let handle = rest.split('/').next().unwrap_or("").trim();
        return if handle.is_empty() { Actor::Other(t.to_string()) } else { Actor::Agent(handle.to_string()) };
    }
    if t.contains(':') || t == "system" {
        return Actor::Other(t.to_string());
    }
    Actor::Login(t.to_string())
}

/// How an actor rates as an approver of an elevated change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rating {
    /// The owner token, or an Owner or Admin login.
    Approver,
    /// A Member (or lower) login, an agent, a shell tab, an API key.
    Below,
    /// A login that isn't on this server (or the login list can't be read).
    UnknownLogin,
}

impl Rating {
    pub fn as_str(self) -> &'static str {
        match self {
            Rating::Approver => "approver",
            Rating::Below => "below_admin",
            Rating::UnknownLogin => "unknown_login",
        }
    }
}

pub(super) fn rate(actor: &Actor, accounts: &Accounts) -> Rating {
    match actor {
        Actor::OwnerToken => Rating::Approver,
        Actor::Login(n) => match accounts.by_name(n) {
            Some(a) if a.is_owner_or_admin() => Rating::Approver,
            Some(_) => Rating::Below,
            None => Rating::UnknownLogin,
        },
        Actor::Agent(_) | Actor::Other(_) => Rating::Below,
        Actor::Missing => Rating::UnknownLogin,
    }
}

/// An actor for facts: its kind, the label as K2 wrote it, and the role
/// and login id of a login (never anything else).
pub(super) fn actor_facts(raw: &str, accounts: &Accounts) -> Value {
    let a = parse_actor(raw);
    let (kind, role, id) = match &a {
        Actor::OwnerToken => ("owner_token", None, None),
        Actor::Login(n) => {
            let acc = accounts.by_name(n);
            ("login", acc.map(|x| x.role.clone()), acc.map(|x| x.id.clone()))
        }
        Actor::Agent(_) => ("agent", None, None),
        Actor::Other(_) => ("other", None, None),
        Actor::Missing => ("missing", None, None),
    };
    json!({"by": raw.trim(), "kind": kind, "role": role, "loginId": id, "rating": rate(&a, accounts).as_str()})
}

/// Whether a `granted_by` / `decided_by` names a person (the owner token
/// or a login), not an agent or the system.
pub(super) fn is_person(raw: &str) -> bool {
    let t = raw.trim();
    t == "owner" || t == "owner-token" || ["login:", "user:", "owner:"].iter().any(|p| t.strip_prefix(p).is_some_and(|n| !n.trim().is_empty()))
}

// ── switches ─────────────────────────────────────────────────────────

/// One per-agent switch: its `agent-access-set` toggle name, its
/// `projects` column, and its permission-card action (K2 Q9; the `SWITCHES`
/// array, `crates/k2-daemon/src/permission/actions/switches.rs`). K2's
/// shared toggle table in `k2-core` replaces this copy once it lands.
#[derive(Clone, Copy, Debug)]
pub(super) struct Toggle {
    pub toggle: &'static str,
    pub column: &'static str,
    pub action: Option<&'static str>,
}

pub(super) const TOGGLES: &[Toggle] = &[
    Toggle { toggle: "agents_hire", column: "agents_can_hire_agents", action: Some("agents.hire") },
    Toggle { toggle: "agents_manage", column: "agents_can_manage_agents", action: Some("agents.manage") },
    Toggle { toggle: "vault_manage", column: "agents_can_manage_vault", action: Some("vault.manage") },
    Toggle { toggle: "chat_refresh", column: "agents_can_refresh_chat", action: None },
    Toggle { toggle: "permission_cards", column: "agents_can_request_permissions", action: None },
    Toggle { toggle: "projects_manage", column: "agents_can_manage_projects", action: Some("projects.manage") },
    Toggle { toggle: "chat_manage", column: "agents_can_manage_chat", action: Some("chat.manage") },
    Toggle { toggle: "compute_manage", column: "agents_can_manage_compute", action: Some("compute.manage") },
    Toggle { toggle: "compute_operate", column: "agents_can_operate_compute", action: Some("compute.operate") },
    Toggle { toggle: "compute", column: "agents_can_use_compute", action: Some("compute.use") },
    Toggle { toggle: "app_users", column: "agents_can_manage_app_users", action: Some("apps.manage-users") },
    Toggle { toggle: "gardens_manage", column: "agents_can_manage_gardens", action: Some("gardens.manage") },
    Toggle { toggle: "org_chart_manage", column: "agents_can_manage_org_chart", action: Some("organization.manage") },
    Toggle { toggle: "db_upgrade", column: "agents_can_upgrade_postgres", action: None },
    Toggle { toggle: "apps_build", column: "agents_can_manage_skin", action: Some("apps.build") },
    // `apps_manage` is `apps_build`'s name before 0197's rename.
    Toggle { toggle: "apps_manage", column: "agents_can_manage_skin", action: None },
    Toggle { toggle: "apps_manage_full", column: "agents_can_manage_apps_full", action: Some("apps.manage-full") },
    Toggle { toggle: "apps_open", column: "agents_can_publish_open_apps", action: None },
    Toggle { toggle: "sim", column: "agents_can_use_sim", action: Some("sim.use") },
    Toggle { toggle: "desktop", column: "agents_can_use_desktop", action: Some("desktop.use") },
    // The first-run starter set names this switch by its column.
    Toggle { toggle: "agents_can_create_connections", column: "agents_can_create_connections", action: None },
];

pub(super) fn column_of_toggle(toggle: &str) -> Option<&'static str> {
    TOGGLES.iter().find(|t| t.toggle == toggle).map(|t| t.column)
}

/// A card action's switch column and direction: `agents.hire` turns
/// `agents_can_hire_agents` on, `agents.hire-off` turns it off.
pub(super) fn switch_of_action(action: &str) -> Option<(&'static str, bool)> {
    let (base, on) = match action.strip_suffix("-off") {
        Some(b) => (b, false),
        None => (action, true),
    };
    TOGGLES.iter().find(|t| t.action == Some(base)).map(|t| (t.column, on))
}

/// The toggle name people know a column by (the first that writes it).
pub(super) fn toggle_of_column(column: &str) -> Option<&'static str> {
    TOGGLES.iter().find(|t| t.column == column).map(|t| t.toggle)
}

// ── the person an agent acts for ─────────────────────────────────────

/// Where an agent's named person comes from (§4.8, K2 Q1, C-4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PrincipalInfo {
    /// `field` (B-7) | `hirer` (inherited, depth ≤ 4) | `ledger_user` |
    /// `ledger_owner_token` | `asserted` | `none` | `hirer_unnamed`.
    pub source: &'static str,
    /// The login id the agent acts for (B-7, or inherited): `subject_owner`.
    pub login: Option<String>,
    /// Workspace ids up the hire chain, nearest first.
    pub via: Vec<String>,
    /// The ledger's `actor` label for this agent's live hire.
    pub ledger_actor: Option<String>,
    /// Whether the ledger row carries the app-asserted `on_behalf_of`
    /// (only the flag is kept; the text is never stored).
    pub on_behalf_of_set: bool,
}

impl PrincipalInfo {
    /// A named person is on record (B-7, a person's hire, or a hirer that
    /// has one).
    pub fn named(&self) -> bool {
        matches!(self.source, "field" | "hirer" | "ledger_user" | "ledger_owner_token")
    }

    pub fn facts(&self) -> Value {
        json!({
            "source": self.source,
            "login": self.login,
            "via": self.via,
            "ledgerActor": self.ledger_actor,
            "onBehalfOfSet": self.on_behalf_of_set,
        })
    }
}

/// Hire chains are followed this deep (K2 Q1).
pub(super) const HIRE_DEPTH: usize = 4;

/// The live hire ledger row of each workspace (C-1's join).
pub(super) const LEDGER_SQL: &str = "SELECT m.workspace_id, i.id, i.actor, i.on_behalf_of, i.created_at \
     FROM agent_instance_members m JOIN agent_instances i ON i.id = m.instance_id \
     WHERE m.status = 'live' AND i.status <> 'failed' ORDER BY i.created_at DESC, i.id DESC";

/// Each agent's named person. Returns the map and the queries run.
pub(super) fn resolve_principals(
    conn: &Connection,
    projects: &[Project],
) -> Result<(HashMap<String, PrincipalInfo>, String), CollectError> {
    // ws -> (actor, on_behalf_of set): the newest live hire.
    let mut ledger: HashMap<String, (String, bool)> = HashMap::new();
    let has_ledger = table_exists(conn, "agent_instances")? && table_exists(conn, "agent_instance_members")?;
    if has_ledger {
        let mut st = conn.prepare(LEDGER_SQL).map_err(db_err)?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (ws, actor, obo) = row.map_err(db_err)?;
            ledger.entry(ws).or_insert((actor.unwrap_or_default(), obo.is_some_and(|o| !o.trim().is_empty())));
        }
    }
    let fields: HashMap<&str, Option<&String>> = projects.iter().map(|p| (p.id.as_str(), p.principal.as_ref())).collect();
    let mut out = HashMap::new();
    for p in projects {
        let mut seen = HashSet::new();
        out.insert(p.id.clone(), resolve_one(&p.id, &fields, &ledger, 0, &mut seen));
    }
    let query = if has_ledger {
        format!("SELECT id, principal_login FROM projects; {LEDGER_SQL}")
    } else {
        "SELECT id, principal_login FROM projects (no hire ledger on this build)".to_string()
    };
    Ok((out, query))
}

fn resolve_one(
    ws: &str,
    fields: &HashMap<&str, Option<&String>>,
    ledger: &HashMap<String, (String, bool)>,
    depth: usize,
    seen: &mut HashSet<String>,
) -> PrincipalInfo {
    seen.insert(ws.to_string());
    let field = fields.get(ws).copied().flatten().filter(|l| !l.trim().is_empty());
    let row = ledger.get(ws);
    let ledger_actor = row.map(|r| r.0.clone());
    let obo = row.is_some_and(|r| r.1);
    let base = |source: &'static str| PrincipalInfo { source, login: None, via: Vec::new(), ledger_actor: ledger_actor.clone(), on_behalf_of_set: obo };
    if let Some(l) = field {
        return PrincipalInfo { login: Some(l.clone()), ..base("field") };
    }
    let Some((actor, _)) = row else { return base("none") };
    let t = actor.trim();
    if t == "owner-token" || t == "owner" {
        return base("ledger_owner_token");
    }
    if t.strip_prefix("user:").is_some_and(|n| !n.trim().is_empty()) {
        return base("ledger_user");
    }
    if let Some(hirer) = t.strip_prefix("agent:").map(str::trim).filter(|h| !h.is_empty()) {
        if depth + 1 > HIRE_DEPTH || seen.contains(hirer) {
            return base("hirer_unnamed");
        }
        let up = resolve_one(hirer, fields, ledger, depth + 1, seen);
        if up.named() {
            let mut via = vec![hirer.to_string()];
            via.extend(up.via);
            return PrincipalInfo { login: up.login, via, ..base("hirer") };
        }
        if up.source == "asserted" {
            return base("asserted");
        }
        return PrincipalInfo { via: vec![hirer.to_string()], ..base("hirer_unnamed") };
    }
    // `api-key:<id>`, or anything else: only the app's own claim.
    base("asserted")
}

// ── handles ──────────────────────────────────────────────────────────

/// What a handle named in a record resolves to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HandleAt {
    Ws(String),
    /// No workspace, or more than one.
    NoMatch { ambiguous: bool },
    /// The handle has been held by another workspace, or its holder can't
    /// be shown to have held it at the record's time (C-c).
    ChangedHands,
}

/// Reason when a handle changed hands since a record (K2 11-25, C-c).
pub(super) const CHANGED_HANDS: &str =
    "This agent's name has changed hands since the event, so the approval can't be matched.";

/// Workspaces by handle, with what K2 keeps of earlier handles: aliases
/// (`project_handle_aliases`, 0103), retired handles
/// (`retired_workspace_handles`, 0159) and `projects.created_at`. K2 keeps
/// no dated handle history, so a holder that was ever renamed can't be
/// shown to have held the handle at an earlier time.
#[derive(Clone, Debug, Default)]
pub(super) struct HandleIndex {
    /// Lower-case handle (or name, when no handle) -> workspace ids.
    holders: HashMap<String, Vec<String>>,
    /// Lower-case alias -> workspace ids that hold it as an earlier name.
    aliases: HashMap<String, Vec<String>>,
    /// Lower-case retired handle -> the workspace that had it.
    retired: HashMap<String, String>,
    /// Workspace -> created (unix ms).
    created_ms: HashMap<String, i64>,
    /// Workspaces renamed at some time (an alias that isn't a spelling of
    /// the current handle).
    renamed: HashSet<String>,
}

impl HandleIndex {
    pub fn read(conn: &Connection, projects: &[Project]) -> Result<(Self, String), CollectError> {
        let mut idx = HandleIndex::default();
        let mut queries = vec!["SELECT id, COALESCE(handle, name) FROM projects".to_string()];
        for p in projects {
            idx.holders.entry(p.name.trim().to_ascii_lowercase()).or_default().push(p.id.clone());
        }
        if columns(conn, "projects")?.iter().any(|c| c == "created_at") {
            let sql = "SELECT id, created_at FROM projects";
            let mut st = conn.prepare(sql).map_err(db_err)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))).map_err(db_err)?;
            for row in rows {
                let (id, at) = row.map_err(db_err)?;
                if let Some(at) = at {
                    idx.created_ms.insert(id, secs_or_ms(at));
                }
            }
            queries.push(sql.to_string());
        }
        if table_exists(conn, "project_handle_aliases")? {
            let sql = "SELECT project_id, alias FROM project_handle_aliases";
            let mut st = conn.prepare(sql).map_err(db_err)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_err)?;
            let current: HashMap<&str, String> = projects.iter().map(|p| (p.id.as_str(), p.name.trim().to_ascii_lowercase())).collect();
            for row in rows {
                let (id, alias) = row.map_err(db_err)?;
                let a = alias.trim().to_ascii_lowercase();
                if a.is_empty() {
                    continue;
                }
                let spelling = crate::workspace_session_handles::slugify_address_token(&alias).unwrap_or_default();
                if current.get(id.as_str()).is_some_and(|h| *h != a && *h != spelling) {
                    idx.renamed.insert(id.clone());
                }
                idx.aliases.entry(a).or_default().push(id);
            }
            queries.push(sql.to_string());
        }
        if table_exists(conn, "retired_workspace_handles")? {
            let sql = "SELECT handle, former_workspace_id FROM retired_workspace_handles";
            let mut st = conn.prepare(sql).map_err(db_err)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_err)?;
            for row in rows {
                let (h, id) = row.map_err(db_err)?;
                idx.retired.insert(h.trim().to_ascii_lowercase(), id);
            }
            queries.push(sql.to_string());
        }
        Ok((idx, queries.join("; ")))
    }

    /// The workspace that held `handle` at `at_ms` (an event's time), as
    /// far as K2's records can show it.
    pub fn at(&self, handle: &str, at_ms: Option<i64>) -> HandleAt {
        let h = handle.trim().to_ascii_lowercase();
        let holders = self.holders.get(&h).map(Vec::as_slice).unwrap_or(&[]);
        let earlier: Vec<&String> = self.aliases.get(&h).map(|v| v.iter().collect()).unwrap_or_default();
        match holders {
            [] => {
                if !earlier.is_empty() || self.retired.contains_key(&h) {
                    HandleAt::ChangedHands
                } else {
                    HandleAt::NoMatch { ambiguous: false }
                }
            }
            [ws] => {
                let other_held_it = earlier.iter().any(|w| *w != ws)
                    || self.retired.get(&h).is_some_and(|w| w != ws);
                let too_new = match (at_ms, self.created_ms.get(ws)) {
                    (Some(at), Some(created)) => *created > at,
                    (None, _) => true,
                    _ => false,
                };
                if other_held_it || too_new || self.renamed.contains(ws) {
                    HandleAt::ChangedHands
                } else {
                    HandleAt::Ws(ws.clone())
                }
            }
            _ => HandleAt::NoMatch { ambiguous: true },
        }
    }

    /// Every workspace that holds `handle` now or kept it as an earlier
    /// name: the lines a changed-hands record is about.
    pub fn candidates(&self, handle: &str) -> Vec<String> {
        let h = handle.trim().to_ascii_lowercase();
        let mut out: Vec<String> = self.holders.get(&h).cloned().unwrap_or_default();
        for w in self.aliases.get(&h).map(Vec::as_slice).unwrap_or(&[]) {
            if !out.contains(w) {
                out.push(w.clone());
            }
        }
        out
    }

    /// The workspace `handle` names now (W1: resolved at collection time).
    /// A handle held now by one workspace and kept as an earlier name by
    /// another matches more than one, so it has no match.
    pub fn now(&self, handle: &str) -> HandleAt {
        let h = handle.trim().to_ascii_lowercase();
        let mut ids: Vec<&String> = self.holders.get(&h).map(|v| v.iter().collect()).unwrap_or_default();
        for w in self.aliases.get(&h).map(Vec::as_slice).unwrap_or(&[]) {
            if !ids.contains(&w) {
                ids.push(w);
            }
        }
        match ids.as_slice() {
            [] => HandleAt::NoMatch { ambiguous: false },
            [ws] => HandleAt::Ws((*ws).clone()),
            _ => HandleAt::NoMatch { ambiguous: true },
        }
    }
}

/// A stored time as unix ms: K2 writes seconds in most tables and ms in a
/// few; a value below 10^11 is read as seconds.
pub(super) fn secs_or_ms(v: i64) -> i64 {
    if v.abs() < 100_000_000_000 {
        v.saturating_mul(1000)
    } else {
        v
    }
}

// ── fence state per agent ────────────────────────────────────────────

/// One agent's live fence state as facts: `fenced` | `unfenced` |
/// `not_running` | `unknown`, and the reason for `unfenced`.
pub(super) fn fence_word(f: &AgentFence) -> (&'static str, Option<String>) {
    match f {
        AgentFence::Fenced => ("fenced", None),
        AgentFence::Unfenced { reason } => ("unfenced", Some(reason.clone())),
        AgentFence::NotRunning => ("not_running", None),
        AgentFence::Unknown => ("unknown", None),
    }
}

/// The live fence state of every agent, read once.
#[derive(Clone, Debug)]
pub(super) struct FenceView {
    pub per_ws: HashMap<String, AgentFence>,
    /// Any agent counts as unfenced (§3.6: not running and unreadable
    /// count too).
    pub any_unfenced: bool,
    pub readable: bool,
}

impl FenceView {
    pub fn read(fence: &FenceSnapshot, projects: &[Project]) -> Self {
        let roots = roots(projects);
        let per_ws: HashMap<String, AgentFence> = projects.iter().map(|p| (p.id.clone(), fence.agent(&p.id, &roots))).collect();
        let any_unfenced = per_ws.values().any(AgentFence::counts_as_unfenced);
        Self { per_ws, any_unfenced, readable: fence.is_readable() }
    }

    pub fn of(&self, ws: &str) -> AgentFence {
        self.per_ws.get(ws).cloned().unwrap_or(AgentFence::Unknown)
    }

    /// `ws` counts as unfenced (a workspace not on record counts too).
    pub fn unfenced(&self, ws: &str) -> bool {
        self.per_ws.get(ws).is_none_or(AgentFence::counts_as_unfenced)
    }
}

/// Workspace roots for mapping session folders (paths stay in memory).
pub(super) fn roots(projects: &[Project]) -> Vec<(String, PathBuf)> {
    projects.iter().map(|p| (p.id.clone(), p.path.clone())).collect()
}

/// A session's kind for facts.
pub(super) fn session_kind(k: SessionKind) -> &'static str {
    match k {
        SessionKind::Agent => "agent",
        SessionKind::Tab => "tab",
        SessionKind::Worktree => "worktree chat",
    }
}

/// A session's own fence state for facts (macOS: always unfenced).
pub(super) fn session_fence(f: &FenceState, platform: Platform) -> (&'static str, String) {
    if platform == Platform::MacOs {
        return ("unfenced", crate::compliance::fence::MAC_UNFENCED.to_string());
    }
    match f {
        FenceState::Fenced { .. } => ("fenced", String::new()),
        FenceState::Unfenced { reason } => ("unfenced", reason.clone()),
        FenceState::NoRecord => ("unfenced", NO_RECORD.to_string()),
    }
}

/// The user's home folder for `~/…` paths: the K2 home's parent, else the
/// OS's home folder.
pub(super) fn homes(k2_home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = k2_home.parent() {
        out.push(p.to_path_buf());
    }
    if let Some(h) = crate::paths::home_dir() {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// A path for evidence (R-4): relative to its workspace, else `~/…`
/// against the first home that holds it.
pub(super) fn evidence_path(path: &Path, homes: &[PathBuf], roots: &[(String, PathBuf)]) -> (Option<String>, String) {
    let ws = roots.iter().map(|(i, p)| (i.as_str(), p.as_path()));
    let first = homes.first().map(PathBuf::as_path).unwrap_or(Path::new(""));
    let (id, stored) = crate::compliance::redact::redact_path(path, first, ws);
    if id.is_some() || stored.starts_with('~') {
        return (id, stored);
    }
    for h in homes.iter().skip(1) {
        if crate::compliance::redact::under(path, h) {
            return (None, crate::compliance::redact::home_to_tilde(path, h));
        }
    }
    (None, stored)
}

// ── the self-reported rule (§3.6) ────────────────────────────────────

/// The §3.6 reason for an Agents-area line, when it is self-reported: the
/// line's own agent isn't fenced, or (for a record in `k2.db` or `~/.k2`)
/// any agent isn't.
pub(super) fn self_report(agent: Option<&str>, agent_unfenced: bool, any_unfenced: bool) -> Option<String> {
    match agent {
        Some(name) if agent_unfenced => Some(self_reported_agent_reason(name)),
        _ if any_unfenced || agent_unfenced => Some(SELF_REPORTED_RECORD.to_string()),
        _ => None,
    }
}

/// Apply the self-reported label: a pass becomes unknown with the label's
/// reason; a gap or unknown keeps its status and gains the label.
pub(super) fn labelled(r: CheckResult, why: Option<String>) -> CheckResult {
    match why {
        None => r,
        Some(why) => {
            let mut r = r.with_self_reported(true);
            if r.status == Status::Pass {
                r.status = Status::Unknown;
                r.reason = why;
            }
            r
        }
    }
}

/// A check's headline line: the worst of its items, naming the items
/// behind a gap or unknown. `none` is the pass reason with no items.
pub(super) fn headline(check_id: &'static str, items: &[CheckResult], pass: &str, none: &str) -> CheckResult {
    if items.is_empty() {
        return CheckResult::server(check_id, Status::Pass, none);
    }
    let status = rollup(items.iter().map(|r| r.status));
    let names = |st: Status| -> String {
        let mut v: Vec<String> = Vec::new();
        for r in items.iter().filter(|r| r.status == st) {
            let n = format!("`{}`", r.subject.name);
            if !v.contains(&n) {
                v.push(n);
            }
        }
        let more = v.len().saturating_sub(10);
        v.truncate(10);
        if more > 0 {
            v.push(format!("and {more} more"));
        }
        v.join(", ")
    };
    let reason = match status {
        Status::Pass => pass.to_string(),
        Status::Gap => {
            let unknown = items.iter().filter(|r| r.status == Status::Unknown).count();
            let tail = if unknown > 0 { format!(" {unknown} more can't be told.") } else { String::new() };
            format!("Gaps: {}.{tail}", names(Status::Gap))
        }
        Status::Unknown => format!("Can't be told for {}.", names(Status::Unknown)),
    };
    let fix = (status == Status::Gap)
        .then(|| items.iter().find(|r| r.status == Status::Gap).and_then(|r| r.fix.clone()))
        .flatten();
    let r = CheckResult::server(check_id, status, reason);
    match fix {
        Some(f) => r.with_fix(f),
        None => r,
    }
}

// ── sudo (§4.8, R-8) ─────────────────────────────────────────────────

/// The daemon's own non-root `sudo -n -l` (the same `/usr/bin/sudo` K2
/// runs for its helper), in the C locale, with a 5 s timeout. A wide
/// `COLUMNS` keeps sudo from wrapping its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SudoRequest {
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub env: &'static [(&'static str, &'static str)],
    pub timeout: Duration,
}

pub const SUDO_REQUEST: SudoRequest = SudoRequest {
    program: "/usr/bin/sudo",
    args: &["-n", "-l"],
    env: &[("LC_ALL", "C"), ("LANG", "C"), ("COLUMNS", "4096")],
    timeout: Duration::from_secs(5),
};

/// What the run gave. `stderr` is only matched against fixed phrases in
/// this module; it is never stored, logged or put in an error (R-9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SudoListOutput {
    /// None when it was killed (a timeout) or stopped by a signal.
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// `program` with links resolved (`/usr/bin/sudo` can point at sudo-rs).
    pub resolved_program: Option<String>,
}

/// Bytes read from each of sudo's output streams.
const SUDO_MAX_BYTES: usize = 256 * 1024;

/// Kills the child if it is still running when dropped.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn pipe_reader<R: Read + Send + 'static>(r: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    if let Some(r) = r {
        let _ = std::thread::Builder::new().name("k2-compliance-sudo-read".into()).spawn(move || {
            let mut buf = Vec::new();
            let _ = r.take(SUDO_MAX_BYTES as u64).read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
    }
    rx
}

/// Run `req` (the daemon wiring's [`super::DaemonReads::sudo_list`] calls
/// this with [`SUDO_REQUEST`]). Never as root, never through the root
/// helper; stdin is closed, so sudo can't ask for a password; the child is
/// killed at the timeout and on drop.
pub fn sudo_list_in_daemon(req: &SudoRequest) -> Result<SudoListOutput, CollectError> {
    use std::process::{Command, Stdio};
    if !Path::new(req.program).exists() {
        return Err(CollectError::unavailable("sudo isn't installed on this server"));
    }
    let resolved_program = std::fs::canonicalize(req.program).ok().map(|p| p.to_string_lossy().into_owned());
    let mut cmd = Command::new(req.program);
    cmd.args(req.args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in req.env {
        cmd.env(k, v);
    }
    let mut child = KillOnDrop(cmd.spawn().map_err(|_| CollectError::new(ErrorCode::CommandFailed, "sudo couldn't be started"))?);
    let out_rx = pipe_reader(child.0.stdout.take());
    let err_rx = pipe_reader(child.0.stderr.take());
    let deadline = Instant::now() + req.timeout;
    let mut timed_out = false;
    let exit_code = loop {
        match child.0.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.0.kill();
                let _ = child.0.wait();
                timed_out = true;
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err(CollectError::new(ErrorCode::CommandFailed, "sudo couldn't be waited for")),
        }
    };
    let grace = Duration::from_millis(500);
    let stdout = out_rx.recv_timeout(grace).unwrap_or_default();
    let stderr = err_rx.recv_timeout(grace).unwrap_or_default();
    Ok(SudoListOutput {
        exit_code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        timed_out,
        resolved_program,
    })
}

/// One command of a parsed entry (kept in memory; R-8 decides what is
/// stored).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SudoCmd {
    pub nopasswd: bool,
    pub path: String,
    pub has_args: bool,
}

/// One `(run-as) TAGS: cmd, cmd` line of `sudo -l`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SudoEntry {
    pub run_as: String,
    pub commands: Vec<SudoCmd>,
}

/// Why `sudo -n -l` couldn't be read (each reads unknown, never pass).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SudoUnread {
    Timeout,
    Password,
    Failed,
    Parse,
    SudoRs,
    Locale,
    Unavailable,
}

impl SudoUnread {
    pub fn as_str(self) -> &'static str {
        match self {
            SudoUnread::Timeout => "timeout",
            SudoUnread::Password => "password",
            SudoUnread::Failed => "failed",
            SudoUnread::Parse => "parse",
            SudoUnread::SudoRs => "sudo_rs",
            SudoUnread::Locale => "locale",
            SudoUnread::Unavailable => "unavailable",
        }
    }

    pub fn reason(why: &str) -> &'static str {
        match why {
            "timeout" => "The sudo check timed out (it can wait on a directory service).",
            "password" => "sudo asked for a password, so its rules couldn't be listed.",
            "parse" => "sudo's list couldn't be read.",
            "sudo_rs" => "This server runs sudo-rs, whose list this check can't read.",
            "locale" => "sudo's list wasn't in the C locale, so it couldn't be read.",
            "unavailable" => "sudo couldn't be run on this server.",
            _ => "The sudo check failed.",
        }
    }
}

/// What the run means: no rights, the entries, or why it can't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SudoParse {
    NoRights,
    Entries(Vec<SudoEntry>),
}

fn is_tag(tok: &str) -> bool {
    !tok.is_empty() && tok.chars().all(|c| c.is_ascii_uppercase() || c == '_')
}

/// Split on commas that aren't escaped (`\,`).
fn split_commands(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for c in s.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            cur.push(c);
            esc = true;
        } else if c == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn parse_entry(raw: &str) -> Result<SudoEntry, SudoUnread> {
    let t = raw.trim();
    let inner = t.strip_prefix('(').ok_or(SudoUnread::Parse)?;
    let close = inner.find(')').ok_or(SudoUnread::Parse)?;
    let run_as = inner[..close].trim().to_string();
    if run_as.is_empty() {
        return Err(SudoUnread::Parse);
    }
    let rest = &inner[close + 1..];
    let mut nopasswd = false;
    let mut commands = Vec::new();
    for item in split_commands(rest) {
        let mut s = item.trim();
        // Tags (`NOPASSWD:`, `SETENV:` ...) and options (`ROLE=x`,
        // `TIMEOUT=y` ...); tags carry on to later commands of the line.
        loop {
            if let Some((tag, after)) = s.split_once(':') {
                if is_tag(tag.trim()) && !tag.contains(char::is_whitespace) {
                    match tag.trim() {
                        "NOPASSWD" => nopasswd = true,
                        "PASSWD" => nopasswd = false,
                        _ => {}
                    }
                    s = after.trim_start();
                    continue;
                }
            }
            let first = s.split_whitespace().next().unwrap_or("");
            if let Some((k, _)) = first.split_once('=') {
                if is_tag(k) {
                    s = s[first.len()..].trim_start();
                    continue;
                }
            }
            break;
        }
        let mut toks = s.split_whitespace();
        let mut path = toks.next().unwrap_or("");
        if ["sha224:", "sha256:", "sha384:", "sha512:"].iter().any(|p| path.starts_with(p)) {
            path = toks.next().unwrap_or("");
        }
        if path.is_empty() {
            return Err(SudoUnread::Parse);
        }
        if path.starts_with('!') {
            // A negated command takes a right away; it grants nothing.
            continue;
        }
        let has_args = toks.next().is_some();
        commands.push(SudoCmd { nopasswd, path: path.to_string(), has_args });
    }
    Ok(SudoEntry { run_as, commands })
}

/// Parse `sudo -n -l` (C locale, original sudo). `Defaults` lines and the
/// header's host name are never parsed or kept (R-8).
pub(super) fn parse_sudo_list(out: &SudoListOutput) -> Result<SudoParse, SudoUnread> {
    if out.timed_out {
        return Err(SudoUnread::Timeout);
    }
    let text = format!("{}\n{}", out.stdout, out.stderr);
    if out.resolved_program.as_deref().is_some_and(|p| p.contains("sudo-rs") || p.contains("/cargo/"))
        || text.contains("sudo-rs")
    {
        return Err(SudoUnread::SudoRs);
    }
    if text.contains("may not run sudo on") {
        return Ok(SudoParse::NoRights);
    }
    if out.exit_code != Some(0) {
        if text.contains("password is required") {
            return Err(SudoUnread::Password);
        }
        return Err(SudoUnread::Failed);
    }
    let mut lines = out.stdout.lines();
    let mut found = false;
    for l in lines.by_ref() {
        if l.starts_with("User ") && l.contains(" may run the following commands on ") {
            found = true;
            break;
        }
    }
    if !found {
        return Err(if out.stdout.chars().any(|c| !c.is_ascii()) { SudoUnread::Locale } else { SudoUnread::Parse });
    }
    let mut raws: Vec<String> = Vec::new();
    for l in lines {
        if l.trim().is_empty() {
            continue;
        }
        if !l.starts_with(char::is_whitespace) {
            return Err(SudoUnread::Parse);
        }
        let t = l.trim();
        if t.starts_with('(') {
            raws.push(t.to_string());
        } else if let Some(last) = raws.last_mut() {
            // A wrapped line carries on the entry above.
            last.push(' ');
            last.push_str(t);
        } else {
            return Err(SudoUnread::Parse);
        }
    }
    raws.iter().map(|r| parse_entry(r)).collect::<Result<Vec<_>, _>>().map(SudoParse::Entries)
}

/// K2's own sudoers lines, excluded by exact match (K2 Q29): (platform,
/// run-as, command path). `_k2sign` lines are on release Macs only.
pub(super) const K2_SUDO_LINES: &[(Platform, &str, &str)] = &[
    (Platform::Linux, "root", "/usr/local/libexec/k2-root-helper"),
    (Platform::MacOs, "root", "/Library/PrivilegedHelperTools/dev.k2.power-helper"),
    (Platform::MacOs, "_k2sign", "/usr/local/libexec/k2sign/k2sign"),
    (Platform::MacOs, "_k2sign", "/usr/local/libexec/k2-signer/k2-signer"),
];

/// Sudoers lines older K2 helpers left (K2 Q29): never excluded; they get
/// their own reason. (name, run-as, command paths in order).
pub(super) const LEFTOVER_SUDO_LINES: &[(&str, &str, &[&str])] = &[
    ("pg helper", "root", &["/usr/local/libexec/k2-pg-helper"]),
    ("mail helper", "root", &["/usr/local/libexec/k2-mail-helper"]),
    ("mail sidecar", "root", &["/usr/bin/systemctl", "/usr/bin/chown", "/usr/sbin/useradd"]),
];

fn exact(c: &SudoCmd, path: &str) -> bool {
    c.nopasswd && !c.has_args && c.path == path && !c.path.contains(['*', '?', '['])
}

/// Which K2 line an entry is, if any.
fn k2_line(e: &SudoEntry, platform: Platform) -> bool {
    K2_SUDO_LINES.iter().any(|(p, run_as, path)| {
        *p == platform && e.run_as == *run_as && e.commands.len() == 1 && exact(&e.commands[0], path)
    })
}

fn leftover_line(e: &SudoEntry) -> Option<&'static str> {
    LEFTOVER_SUDO_LINES.iter().find_map(|(name, run_as, paths)| {
        let same = e.run_as == *run_as
            && e.commands.len() == paths.len()
            && paths.iter().all(|p| e.commands.iter().filter(|c| exact(c, p)).count() == 1);
        same.then_some(*name)
    })
}

/// The sudo facts (R-8: per entry only run-as, NOPASSWD and command path).
/// `result`: `ok` (no NOPASSWD entry other than K2's own lines), `other`,
/// or `unknown`. Leftover K2 lines count as `other` for the vault key
/// check, and are listed apart for their own reason.
pub(super) fn sudo_facts(run: Result<SudoListOutput, CollectError>, platform: Platform) -> Value {
    let parsed = match run {
        Ok(out) => parse_sudo_list(&out),
        Err(_) => Err(SudoUnread::Unavailable),
    };
    let entries = match parsed {
        Err(why) => return json!({"result": "unknown", "why": why.as_str(), "other": [], "leftover": [], "k2Lines": []}),
        Ok(SudoParse::NoRights) => Vec::new(),
        Ok(SudoParse::Entries(e)) => e,
    };
    let mut other = Vec::new();
    let mut leftover = Vec::new();
    let mut k2 = Vec::new();
    let mut password_only = 0usize;
    for e in &entries {
        if k2_line(e, platform) {
            let c = &e.commands[0];
            k2.push(json!({"runAs": e.run_as, "nopasswd": c.nopasswd, "command": c.path}));
            continue;
        }
        if let Some(name) = leftover_line(e) {
            let cmds: Vec<&str> = e.commands.iter().map(|c| c.path.as_str()).collect();
            leftover.push(json!({"line": name, "runAs": e.run_as, "nopasswd": true, "command": cmds.join(", ")}));
            for c in &e.commands {
                other.push(json!({"runAs": e.run_as, "nopasswd": true, "command": c.path, "leftover": name}));
            }
            continue;
        }
        let mut any = false;
        for c in e.commands.iter().filter(|c| c.nopasswd) {
            any = true;
            other.push(json!({"runAs": e.run_as, "nopasswd": true, "command": c.path}));
        }
        if !any {
            password_only += 1;
        }
    }
    let result = if other.is_empty() { "ok" } else { "other" };
    json!({
        "result": result,
        "why": Value::Null,
        "other": other,
        "leftover": leftover,
        "k2Lines": k2,
        "passwordEntries": password_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_labels_parse() {
        assert_eq!(parse_actor("owner"), Actor::OwnerToken);
        assert_eq!(parse_actor("owner-token"), Actor::OwnerToken);
        assert_eq!(parse_actor("login:alex"), Actor::Login("alex".into()));
        assert_eq!(parse_actor("user:dana"), Actor::Login("dana".into()));
        assert_eq!(parse_actor("owner:alex"), Actor::Login("alex".into()));
        assert_eq!(parse_actor("alex"), Actor::Login("alex".into()));
        assert_eq!(parse_actor("agent:sales/s1"), Actor::Agent("sales".into()));
        assert_eq!(parse_actor("agent:sales"), Actor::Agent("sales".into()));
        assert_eq!(parse_actor("api-key:k1"), Actor::Other("api-key:k1".into()));
        assert_eq!(parse_actor("shell:sales"), Actor::Other("shell:sales".into()));
        assert_eq!(parse_actor("system"), Actor::Other("system".into()));
        assert_eq!(parse_actor(""), Actor::Missing);
        assert!(is_person("login:alex") && is_person("owner") && !is_person("agent:ws_sales") && !is_person("login:"));
    }

    #[test]
    fn switch_actions_map_both_ways() {
        assert_eq!(switch_of_action("agents.hire"), Some(("agents_can_hire_agents", true)));
        assert_eq!(switch_of_action("agents.hire-off"), Some(("agents_can_hire_agents", false)));
        assert_eq!(switch_of_action("dns.manage"), None);
        assert_eq!(column_of_toggle("apps_build"), Some("agents_can_manage_skin"));
        assert_eq!(toggle_of_column("agents_can_manage_skin"), Some("apps_build"));
        // Every switch column the card reads has a toggle (K2 Q9).
        for c in super::super::common::SWITCH_COLUMNS {
            assert!(TOGGLES.iter().any(|t| t.column == *c), "{c} has no toggle");
        }
    }

    fn out(stdout: &str) -> SudoListOutput {
        SudoListOutput { exit_code: Some(0), stdout: stdout.into(), ..SudoListOutput::default() }
    }

    #[test]
    fn sudo_list_parses_tags_wraps_and_args() {
        let o = out("Matching Defaults entries for svc on box:\n    env_reset, mail_badpass\n\nUser svc may run the following commands on box:\n    (root) NOPASSWD: /usr/local/libexec/k2-root-helper\n    (ALL : ALL) ALL\n    (root) NOPASSWD: SETENV: /bin/ls -la, PASSWD: /bin/cat\n    (root) NOPASSWD: /usr/bin/systemctl,\n        /usr/bin/chown\n");
        let SudoParse::Entries(e) = parse_sudo_list(&o).expect("parses") else { panic!("entries") };
        assert_eq!(e.len(), 4);
        assert_eq!(e[0], SudoEntry { run_as: "root".into(), commands: vec![SudoCmd { nopasswd: true, path: "/usr/local/libexec/k2-root-helper".into(), has_args: false }] });
        assert_eq!(e[1].run_as, "ALL : ALL");
        assert!(!e[1].commands[0].nopasswd);
        assert_eq!(e[2].commands, vec![
            SudoCmd { nopasswd: true, path: "/bin/ls".into(), has_args: true },
            SudoCmd { nopasswd: false, path: "/bin/cat".into(), has_args: false },
        ]);
        assert_eq!(e[3].commands.len(), 2, "a wrapped line joins the entry above");
        assert_eq!(parse_sudo_list(&SudoListOutput { exit_code: Some(1), stdout: "Sorry, user svc may not run sudo on box.\n".into(), ..Default::default() }), Ok(SudoParse::NoRights));
        assert_eq!(parse_sudo_list(&SudoListOutput { exit_code: Some(1), stderr: "sudo: a password is required\n".into(), ..Default::default() }), Err(SudoUnread::Password));
        assert_eq!(parse_sudo_list(&SudoListOutput { timed_out: true, ..Default::default() }), Err(SudoUnread::Timeout));
        assert_eq!(parse_sudo_list(&out("garbage\n")), Err(SudoUnread::Parse));
        assert_eq!(parse_sudo_list(&out("Benutzer svc darf die folgenden Befehle ausführen:\n")), Err(SudoUnread::Locale));
    }
}
