//! The K5 Admin Agent's guard core (prd-k5-admin-agent-v3): an agent the
//! owner lets manage other agents' permissions, never another admin agent
//! and never itself.
//!
//! What lives here, so every front-end reads one truth:
//!
//! - [`prereqs`]: the rules the switch needs before it can be turned on
//!   anywhere (§4.17 L-1). Until each lands, its stub says `false`, and
//!   the whole feature reads off whatever is stored.
//! - The server switch and the per-agent switch (migration 0341), read
//!   fail closed (C-10.3, C-10.4): an unreadable switch is off for an
//!   actor and on for a target.
//! - [`TABLE`]: every writer of per-agent state, each marked
//!   [`Class::Direct`], [`Class::CardOrTick`], [`Class::CardOnly`] or
//!   [`Class::PersonOnly`] per direction (C-2). A writer not in the table
//!   is person only ([`class_of`]).
//! - [`may`]: what an admin agent may do with one writer on one target.
//! - [`touches_admin_agent`]: the check the ordinary verbs make (C-5.3).
//! - Who hired whom, for the Member and lineage rules (C-7).
//!
//! The switch is never written by `/cli/settings/update`, an environment
//! variable, a brand file, a template or a migration (C-10.1, C-10.2): its
//! only writers are [`set_server`] and [`set_agent`], which the daemon's
//! own owner-checked routes call.

use rusqlite::{params, Connection, OptionalExtension};

/// The rules the feature needs in the same build before it can be turned
/// on anywhere (§4.17 L-1). Each rule's own code provides its `enforced()`;
/// until it lands, the stub here returns `false`, and that rule's landing
/// commit replaces the stub with a call to it. Never a version string.
pub mod prereqs {
    /// C-0.4: owner-only verbs in agent sessions refuse with the card line
    /// and never send the owner token. STUB until that rule lands.
    pub fn owner_only_verbs_refuse_in_sessions() -> bool {
        false
    }

    /// C-0.3: a fenced hirer's hires are fenced. STUB until that rule lands.
    pub fn fenced_hirer_rule() -> bool {
        false
    }

    /// Both rules are in this build.
    pub fn met() -> bool {
        #[cfg(any(test, feature = "test-util"))]
        if let Some(v) = forced::get() {
            return v;
        }
        owner_only_verbs_refuse_in_sessions() && fenced_hirer_rule()
    }

    /// Tests only: read the rules as present (or not) on this thread, so
    /// the on-paths can be exercised in a build where they can't be
    /// reached. Never in a release build; no environment variable.
    #[cfg(any(test, feature = "test-util"))]
    pub mod forced {
        use std::cell::Cell;

        thread_local! {
            static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
        }

        pub fn get() -> Option<bool> {
            FORCED.with(Cell::get)
        }

        /// Read as `on` until the guard drops.
        pub fn set(on: bool) -> Guard {
            let before = FORCED.with(|f| f.replace(Some(on)));
            Guard { before }
        }

        pub struct Guard {
            before: Option<bool>,
        }

        impl Drop for Guard {
            fn drop(&mut self) {
                FORCED.with(|f| f.set(self.before));
            }
        }
    }
}

/// The refusal codes the daemon answers with.
pub mod codes {
    /// The server switch can't be turned on in this build (L-1).
    pub const NOT_AVAILABLE: &str = "admin_agents_not_available";
    /// The server switch is off.
    pub const OFF: &str = "admin_agents_off";
    /// Owner only (C-9.6, C-10.7).
    pub const OWNER_ONLY: &str = "owner_only";
    /// A person does this (§3.3).
    pub const PERSON_ONLY: &str = "admin_agent_person_only";
    /// The target is a K5 Admin Agent, or the admin agent itself (C-5.3).
    pub const TARGET_IS_ADMIN: &str = "target_is_admin_agent";
    /// Terminal read is refused for an admin agent (C-5.2).
    pub const NO_TERMINAL_READ: &str = "admin_agent_no_terminal_read";
    /// A Member's agent's work is never read by an admin agent (C-7.8).
    pub const NO_READ: &str = "admin_agent_no_read";
    /// Linux with Landlock: the agent must be fenced (C-3.1).
    pub const NEEDS_FENCE: &str = "admin_agent_needs_fence";
    /// Its live main session started before the fence went on (C-3.4).
    pub const SESSION_UNFENCED: &str = "admin_agent_session_unfenced";
    /// Its passport isn't bound to its agent identity (C-8.6).
    pub const NEEDS_IDENTITY: &str = "admin_agent_needs_identity";
    /// It holds "Manage the org chart" (C-5.4).
    pub const HOLDS_ORG_MANAGE: &str = "admin_agent_holds_org_manage";
    /// "Manage the org chart" is person only while an admin agent exists (C-5.4).
    pub const ORG_MANAGE_PERSON_ONLY: &str = "org_manage_person_only";
    /// An item the Owner may not tick (yet) for direct action (§3.2).
    pub const TICK_NOT_CLEARED: &str = "admin_agent_tick_not_cleared";
    /// A request key the route doesn't take (C-2.2).
    pub const UNKNOWN_KEY: &str = "unknown_key";
}

/// The one sentence a turn-on refusal says in this build (no release named).
pub const NOT_AVAILABLE_HINT: &str = "Not available on this server yet.";

// ── the writer table (C-2, §3.4) ─────────────────────────────────────

/// What an admin agent may do with one writer, in one direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// It does it itself (a tightening, or a §3.1 action), audited.
    Direct,
    /// A "Kessel recommends" card by default; direct only when the Owner
    /// ticked it and the Steward has cleared it for ticking ([`TICK_CLEARED`]).
    CardOrTick,
    /// Always a "Kessel recommends" card, whatever is ticked.
    CardOnly,
    /// Refused: a person does it.
    PersonOnly,
}

/// Which way a writer moves an agent's reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    On,
    Off,
}

/// One writer of per-agent state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// `access:<toggle>` for `/cli/agent-access/set`; the switch writer's
    /// name for the other Agent-tab writers; the action for the rest.
    pub writer: &'static str,
    /// Turning it on (or doing the action).
    pub on: Class,
    /// Turning it off (the same as `on` for a one-way action).
    pub off: Class,
    /// The permission catalog action ids this writer serves (the money
    /// scan reads their words, C-1.3).
    pub catalog: &'static [&'static str],
}

const fn row(writer: &'static str, on: Class, off: Class, catalog: &'static [&'static str]) -> Row {
    Row { writer, on, off, catalog }
}

const fn person(writer: &'static str, catalog: &'static [&'static str]) -> Row {
    row(writer, Class::PersonOnly, Class::PersonOnly, catalog)
}

use Class::{CardOnly, CardOrTick, Direct, PersonOnly};

/// Every writer of per-agent state the daemon has (C-2.1). The coverage
/// test walks the `/cli/agent-access/set` toggles, the Agent-tab switch
/// writers and the named writers of §3.3 and fails on a missing row.
pub const TABLE: &[Row] = &[
    // ── /cli/agent-access/set toggles ───────────────────────────────
    // The ask switch: on is always a card an Owner or Admin approves,
    // never ticked (C-6.14); off is a tightening (C-11.4 notice).
    row("access:permission_cards", CardOnly, Direct, &[]),
    // "Can ask its person": on reaches people (§3.3); off tightens.
    row("access:general_cards", PersonOnly, Direct, &[]),
    row("access:compute", CardOrTick, Direct, &["compute.use", "compute.use-off"]),
    row("access:sim", CardOrTick, Direct, &["sim.use", "sim.use-off"]),
    row("access:desktop", CardOrTick, Direct, &["desktop.use", "desktop.use-off"]),
    row("access:chat_refresh", CardOrTick, Direct, &[]),
    row("access:agents_manage", CardOrTick, Direct, &["agents.manage", "agents.manage-off"]),
    row("access:agents_hire", CardOnly, Direct, &["agents.hire", "agents.hire-off"]),
    row("access:projects_manage", CardOnly, Direct, &["projects.manage", "projects.manage-off"]),
    row("access:gardens_manage", CardOnly, Direct, &["gardens.manage", "gardens.manage-off"]),
    row("access:compute_operate", CardOnly, Direct, &["compute.operate", "compute.operate-off"]),
    // The fence: on tightens (§3.1); off is a person's, by any path.
    row("access:fence", Direct, PersonOnly, &[]),
    // Owner floor, both ways (C-1, D-2).
    person("access:apps_build", &["apps.build", "apps.build-off"]),
    person("access:apps_manage_full", &["apps.manage-full", "apps.manage-full-off"]),
    person("access:app_users", &["apps.manage-users", "apps.manage-users-off"]),
    person("access:app_core", &["apps.core", "apps.core-off"]),
    person("access:compute_manage", &["compute.manage", "compute.manage-off"]),
    person("access:org_chart_manage", &["organization.manage", "organization.manage-off"]),
    person("access:voice_transcripts", &["voice.transcripts-read", "voice.transcripts-read-off"]),
    // People, the edge, money, messages and the vault (§3.3).
    person("access:chat_manage", &["chat.manage", "chat.manage-off"]),
    person("access:vault_manage", &["vault.manage", "vault.manage-off"]),
    person("access:apps_manage", &[]),
    person("access:apps_open", &[]),
    person("access:app_review", &[]),
    person("access:db_upgrade", &[]),
    // ── the other Agent-tab switch writers ──────────────────────────
    person("dns-manage", &["dns.manage", "dns.manage-off"]),
    person("mail-manage", &["mail.manage", "mail.manage-off"]),
    // `mail.send-mode`: "approval" is a card; "on" is a person's; off tightens.
    row("mail-send-mode", CardOnly, Direct, &["mail.send-mode", "mail.send-mode-off"]),
    person("mail-send-mode:on", &[]),
    row("db-agent-access", CardOnly, Direct, &["db.agent-access", "db.agent-access-off"]),
    row("agents-create-connections", CardOnly, Direct, &[]),
    // ── actions on a managed agent (§3.1, §3.2) ─────────────────────
    row("heartbeat.pause", Direct, Direct, &[]),
    row("heartbeat.resume-other", CardOrTick, CardOrTick, &["heartbeat.resume-other"]),
    row("session.stop", Direct, Direct, &[]),
    row("chat.refresh-other", Direct, Direct, &[]),
    row("agent.retire", Direct, Direct, &[]),
    person("agent.retire-force", &[]),
    row("agent.hire", Direct, Direct, &[]),
    row("agent.harness-switch", CardOrTick, CardOrTick, &[]),
    row("connection.two-managed", CardOrTick, Direct, &[]),
    person("connection.self", &[]),
    row("card.allow", CardOrTick, CardOrTick, &[]),
    row("card.always", CardOnly, CardOnly, &[]),
    // Deny is always a recommendation on the card, never a close (C-6.10).
    row("card.deny", CardOnly, CardOnly, &[]),
    // ── per-agent state outside the Agent-tab switches (C-2, §3.3) ──
    person("workspace.skip-permissions", &[]),
    person("workspace.api-keys", &[]),
    person("agents-manage-skin", &[]),
    person("agent.principal", &[]),
    person("agent.folder-grants", &[]),
    person("agent.it-tier", &[]),
    person("agent.port-grants", &[]),
    person("workspace.remote-instruct", &[]),
    person("mail.bcc", &[]),
    person("mail.address-caps", &[]),
    person("agent.quotas", &[]),
    person("db.caps", &[]),
    person("dns.manage-server", &[]),
    person("agent.instructions", &[]),
    person("agent.admin-agent", &[]),
];

/// The §3.2 items the Steward has cleared for the Owner's tick list (D-6).
/// Empty until he rules: every candidate stays a card.
pub const TICK_CLEARED: &[&str] = &[];

/// The writer's row.
pub fn row_of(writer: &str) -> Option<&'static Row> {
    TABLE.iter().find(|r| r.writer == writer)
}

/// The class for `writer` in `dir`; a writer not in the table is person only.
pub fn class_of(writer: &str, dir: Dir) -> Class {
    match row_of(writer) {
        Some(r) => match dir {
            Dir::On => r.on,
            Dir::Off => r.off,
        },
        None => PersonOnly,
    }
}

/// May the Owner tick `writer` for direct action? Only a card-or-tick
/// item the Steward cleared; never the ask switch (C-6.14).
pub fn tickable(writer: &str) -> bool {
    writer != "access:permission_cards"
        && row_of(writer).is_some_and(|r| r.on == CardOrTick || r.off == CardOrTick)
        && TICK_CLEARED.contains(&writer)
}

/// Who the target is to the admin agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Any agent that is not a K5 Admin Agent and not itself (C-7.1).
    Managed,
    /// Itself, by workspace id or path containment (C-8.3).
    Itself,
    /// Another K5 Admin Agent, or a target whose switch can't be read.
    AdminAgent,
}

/// What the admin agent gets for one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// It may make the change itself.
    Apply,
    /// A "Kessel recommends" card to the owner.
    Card,
    /// Refused: a person does it.
    PersonOnly,
    /// Refused: the target is a K5 Admin Agent.
    TargetIsAdmin,
}

/// What an admin agent may do with `writer` in `dir` on `target`, with the
/// Owner's ticks `ticked`.
pub fn may(writer: &str, dir: Dir, target: Target, ticked: &[String]) -> Decision {
    match target {
        Target::AdminAgent => return Decision::TargetIsAdmin,
        Target::Itself => return Decision::PersonOnly,
        Target::Managed => {}
    }
    match class_of(writer, dir) {
        Direct => Decision::Apply,
        CardOrTick if tickable(writer) && ticked.iter().any(|t| t == writer) => Decision::Apply,
        CardOrTick | CardOnly => Decision::Card,
        PersonOnly => Decision::PersonOnly,
    }
}

/// The catalog words a §3.1 or §3.2 action may never carry (C-1.3).
pub const MONEY_WORDS: &[&str] = &["budget", "quota", "egress", "purchase", "payment", "billing", "invoice"];

/// The first money word in `text`, if any (case folded).
pub fn money_hit(text: &str) -> Option<&'static str> {
    let t = text.to_ascii_lowercase();
    MONEY_WORDS.iter().copied().find(|w| t.contains(w))
}

// ── the switches (migration 0341) ────────────────────────────────────

/// The server switch as stored. `Err` on a read error.
pub fn stored_server_on(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("SELECT enabled FROM admin_agent_server WHERE id = 1", [], |r| r.get::<_, i64>(0))
        .optional()
        .map(|v| v == Some(1))
}

/// The server switch: off unless the rules are in this build and it is
/// stored on. Every read error is off (C-10.3).
pub fn server_on_with(conn: &Connection) -> bool {
    prereqs::met() && stored_server_on(conn).unwrap_or(false)
}

/// [`server_on_with`] on the daemon's database (off before it is open).
pub fn server_on() -> bool {
    if !prereqs::met() {
        return false;
    }
    let Some(db) = crate::db::try_shared() else { return false };
    let conn = db.lock();
    server_on_with(&conn)
}

/// Write the server switch. Only the daemon's owner-checked route and the
/// burst shut-off call this.
pub fn set_server(conn: &Connection, on: bool, by: &str, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO admin_agent_server (id, enabled, set_by, set_at) VALUES (1, ?1, ?2, ?3) \
         ON CONFLICT(id) DO UPDATE SET enabled = excluded.enabled, set_by = excluded.set_by, set_at = excluded.set_at",
        params![i64::from(on), by, at],
    )
    .map(|_| ())
}

/// The per-agent switch as stored. `Err` on a read error.
pub fn agent_flag(conn: &Connection, ws: &str) -> rusqlite::Result<bool> {
    conn.query_row("SELECT 1 FROM admin_agents WHERE workspace_id = ?1", params![ws.trim()], |_| Ok(()))
        .optional()
        .map(|v| v.is_some())
}

/// The Owner's ticks for an admin agent (empty when none or unreadable).
pub fn ticks_of(conn: &Connection, ws: &str) -> Vec<String> {
    conn.query_row("SELECT direct_json FROM admin_agents WHERE workspace_id = ?1", params![ws.trim()], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|j| serde_json::from_str::<Vec<String>>(&j).ok())
        .unwrap_or_default()
}

/// Turn one agent's switch on (with the ticks) or off. Only the daemon's
/// owner-checked route calls this.
pub fn set_agent(conn: &Connection, ws: &str, on: bool, by: &str, at: i64, direct: &[String]) -> rusqlite::Result<()> {
    if on {
        let json = serde_json::to_string(direct).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "INSERT INTO admin_agents (workspace_id, set_by, set_at, direct_json) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(workspace_id) DO UPDATE SET set_by = excluded.set_by, set_at = excluded.set_at, direct_json = excluded.direct_json",
            params![ws.trim(), by, at, json],
        )
        .map(|_| ())
    } else {
        conn.execute("DELETE FROM admin_agents WHERE workspace_id = ?1", params![ws.trim()]).map(|_| ())
    }
}

/// The agents whose switch is stored on.
pub fn stored_admin_agents(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut st = conn.prepare("SELECT workspace_id FROM admin_agents ORDER BY set_at, workspace_id")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// Is `ws` acting as an admin agent now? The server switch is on and its
/// own switch is on. A read error is "not admin" (C-10.4): the admin verbs
/// refuse it, the ordinary verbs treat it as any agent.
pub fn actor_is_admin_with(conn: &Connection, ws: &str) -> bool {
    server_on_with(conn) && agent_flag(conn, ws).unwrap_or(false)
}

/// [`actor_is_admin_with`] on the daemon's database.
pub fn actor_is_admin(ws: &str) -> bool {
    if !prereqs::met() || ws.trim().is_empty() {
        return false;
    }
    let db = crate::db::shared();
    let conn = db.lock();
    actor_is_admin_with(&conn, ws)
}

/// Is `ws` a K5 Admin Agent, as a target? Its own switch alone decides,
/// and a read error is "admin" (C-10.4): refused with `target_is_admin_agent`.
pub fn target_is_admin_with(conn: &Connection, ws: &str) -> bool {
    agent_flag(conn, ws).unwrap_or(true)
}

/// While `actor` is an admin agent, is `target` an admin agent (itself
/// included)? The ordinary verbs that act on another workspace refuse
/// then (403 `target_is_admin_agent`, C-5.3). Matched by workspace id.
pub fn touches_admin_agent_with(conn: &Connection, actor: &str, target: &str) -> bool {
    actor_is_admin_with(conn, actor) && (actor.trim() == target.trim() || target_is_admin_with(conn, target))
}

/// [`touches_admin_agent_with`] on the daemon's database.
pub fn touches_admin_agent(actor: &str, target: &str) -> bool {
    if !prereqs::met() {
        return false;
    }
    let db = crate::db::shared();
    let conn = db.lock();
    touches_admin_agent_with(&conn, actor, target)
}

/// Is any agent an admin agent now (C-5.4)? Off while the server switch is
/// off; an unreadable list counts as one (person only, fail closed).
pub fn any_admin_agent_with(conn: &Connection) -> bool {
    server_on_with(conn) && stored_admin_agents(conn).map(|l| !l.is_empty()).unwrap_or(true)
}

/// [`any_admin_agent_with`] on the daemon's database.
pub fn any_admin_agent() -> bool {
    if !prereqs::met() {
        return false;
    }
    let db = crate::db::shared();
    let conn = db.lock();
    any_admin_agent_with(&conn)
}

// ── identity: self by path (C-8.3) ───────────────────────────────────

/// Path containment counts as self, both ways: `target` equals, contains
/// or sits inside `actor` (both canonical where they exist).
pub fn same_or_nested(actor: &std::path::Path, target: &std::path::Path) -> bool {
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (a, t) = (canon(actor), canon(target));
    a == t || a.starts_with(&t) || t.starts_with(&a)
}

// ── who hired whom (C-7) ─────────────────────────────────────────────

/// The hire ledger's hirer of live workspace `ws` (`owner-token`,
/// `user:<name>`, `agent:<ws id>`, `api-key:<id>`, `shell:<ws id>`); `None`
/// when it has no ledger row (C-7.3). `Err` on a read error.
pub fn hirer_of(conn: &Connection, ws: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT i.actor FROM agent_instance_members m JOIN agent_instances i ON i.id = m.instance_id \
         WHERE m.workspace_id = ?1 AND m.status = 'live' AND i.status <> 'failed' \
         ORDER BY m.created_at DESC LIMIT 1",
        params![ws.trim()],
        |r| r.get::<_, String>(0),
    )
    .optional()
}

/// Was `ws` hired by a Member login (its hirer `user:<name>`, that login's
/// role Member now; the ledger keeps no role, VL2-25)? A read error counts
/// as a Member's agent (the stricter rules apply).
pub fn is_members_agent_with(conn: &Connection, ws: &str) -> bool {
    match hirer_of(conn, ws) {
        Ok(Some(actor)) => match actor.strip_prefix("user:") {
            Some(name) => !matches!(
                crate::connect_users::role_for_user(name),
                Some(crate::connect_users::Role::Owner | crate::connect_users::Role::Admin)
            ),
            None => false,
        },
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Is `ws` in `admin`'s lineage: hired by it, or by one of its hires, at
/// any depth (C-7.6)? A read error counts as lineage (the stricter rules).
pub fn in_lineage_with(conn: &Connection, admin: &str, ws: &str) -> bool {
    let (admin, mut at) = (admin.trim().to_string(), ws.trim().to_string());
    let mut seen = std::collections::HashSet::new();
    while seen.insert(at.clone()) {
        match hirer_of(conn, &at) {
            Ok(Some(actor)) => match actor.strip_prefix("agent:") {
                Some(h) if h == admin => return true,
                Some(h) => at = h.to_string(),
                None => return false,
            },
            Ok(None) => return false,
            Err(_) => return true,
        }
        if seen.len() > 64 {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[path = "admin_agent_tests.rs"]
mod tests;
