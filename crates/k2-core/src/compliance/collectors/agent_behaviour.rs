//! B-3i Agents: how agents use the software, R0 part (pack §4.9):
//! `agents.sensitive_approved` (B2) and `agents.elevated_approved` (B3),
//! one collector, `agents.behaviour@1`.
//!
//! TSC: CC8.1 (changes authorised and approved), CC6.3 (access is
//! approved, least privilege). Agent Actor Controls AAC-3, AAC-8 (K5 PRD).
//!
//! B2 reads signed approvals (`approval_requests`, 0303). Kept per R-3:
//! `id, workspace_id, person_id, person_login, payload_sha256, kind, rp,
//! state, key_id, alg, answered_by, answered_via, answered_at`, plus two
//! computed flags. `payload` is hashed in memory and dropped; `record` is
//! only tested for presence in SQL; `nonce` and `device` are never read.
//! The record's signature isn't checked here (K2 Q18).
//!
//! B3 traces each on `projects.agents_can_*` switch to an approval. It
//! prefers K2's card answers record (`card_answers`, contract
//! `k2.cards.answers` schema 1: `set_directly`, `answered` and `revoked`
//! rows; an unknown enum value or a reported missing write reads
//! unknown). A switch the record says nothing about falls back to
//! `permission_requests` (C-2: `answered_by` is `owner` or a bare login
//! name) and the `agent-access-set` / `permission-switch` lines of
//! `auth-audit.jsonl`, whose handles are resolved to workspace ids as of
//! the event's time (C-c). The record is read in-daemon, never over HTTP.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde_json::{json, Value};

use super::access::read_auth_log;
use super::agents_common::{
    actor_facts, column_of_toggle, headline, labelled, resolve_principals, secs_or_ms, self_report, switch_of_action,
    toggle_of_column, Accounts, FenceView, HandleAt, HandleIndex, PrincipalInfo, CHANGED_HANDS,
};
use super::common::{allow, collected, columns, day_of, db_err, parse_ts_ms, read_projects, s, table_exists, DaemonReads, DAY_MS};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, Subject};
use crate::compliance::store::sha256_hex;
use crate::compliance::{Area, OwnerLabel, SourceKind, Status, SubjectKind};

pub const SENSITIVE_APPROVED: CheckDef = CheckDef {
    id: "agents.sensitive_approved",
    area: Area::Agents,
    group: Some("use"),
    title: "Signed approvals have a record that matches",
    criteria: &["CC8.1", "CC6.3"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Don't rely on an approval whose record is missing or doesn't match; ask the person to approve again.",
};
pub const ELEVATED_APPROVED: CheckDef = CheckDef {
    id: "agents.elevated_approved",
    area: Area::Agents,
    group: Some("use"),
    title: "Each elevated agent switch traces to an approval",
    criteria: &["CC6.3"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Client,
    fix: "Confirm the switch for the agent in Settings → Agents, or turn it off.",
};

static CHECKS: [CheckDef; 2] = [SENSITIVE_APPROVED, ELEVATED_APPROVED];

/// The collector id (W4 links this evidence for a switch-2 widening).
pub const BEHAVIOUR_ID: &str = "agents.behaviour";
/// B2 looks back this far.
pub const B2_WINDOW_DAYS: i64 = 30;
/// Events kept per switch in facts (newest first).
const MAX_EVENTS: usize = 10;

/// B2's reason on a good row (K2 Q18: the daemon only carries approvals).
pub const B2_PASS: &str = "The record is present; its signature isn't checked here.";
/// B3: nothing on record for an on switch.
pub const NO_APPROVAL: &str = "Unknown: no approval on record.";

const B2_SQL: &str = "SELECT id, workspace_id, person_id, person_login, payload, payload_sha256, kind, rp, state, key_id, alg, \
     answered_by, answered_via, answered_at, (record IS NOT NULL AND length(record) > 0) AS has_record \
     FROM approval_requests WHERE state = 'approved' AND COALESCE(answered_at, created_at) >= ?1 ORDER BY answered_at, id";
const PR_SQL: &str = "SELECT id, workspace_id, action, params_hash, state, floor, asked_for, created_at, answered_at, answered_by, answered_via \
     FROM permission_requests WHERE state = 'approved' ORDER BY answered_at, id";
const CA_SQL: &str = "SELECT seq, \"schema\", row_id, event, at, tier, kind, action, request_id, asked_by_kind, asked_by_workspace_id, \
     target_workspace_id, approver_kind, approver_id, approver_name, approver_role, decision, scope_kind, scope_ref, \"grant\", outcome \
     FROM card_answers WHERE action IS NOT NULL ORDER BY seq";

/// Card answers enum values of schema 1 (contract §7.3). Anything else in
/// a row this check reads makes that switch unknown (§7.6).
const CA_EVENTS: &[&str] = &["answered", "revoked", "closed", "set_directly", "sample"];
const CA_TIERS: &[&str] = &["general", "admin"];
const CA_KINDS: &[&str] =
    &["signature", "send_confirm", "choose", "secret", "connect", "share", "accept", "consent", "permission", "k2_card"];
const CA_APPROVER_KINDS: &[&str] = &["owner_token", "login", "app_user", "shell", "k2"];
const CA_ROLES: &[&str] = &["owner", "admin", "member", "guest"];
const CA_DECISIONS: &[&str] = &[
    "approved", "approved_standing", "denied", "answered", "provided", "signed", "declined", "accepted", "closed", "revoked",
];
const CA_OUTCOMES: &[&str] = &["applied", "already_done", "stale", "failed", "refused", "none"];
const CA_GRANTS: &[&str] = &["once", "until_revoked", "time_boxed", "none"];
/// The card answers chain check's fields kept (R-10).
const CA_VERIFY_ALLOW: &[&str] = &["kind", "rows", "total", "broken_at", "missing_writes", "unanchored_rows", "anchors"];

/// One switch event, before it goes into facts.
#[derive(Clone, Debug)]
struct Ev {
    at_ms: i64,
    on: bool,
    source: &'static str,
    by: Value,
    matched: &'static str,
    request: Option<String>,
}

impl Ev {
    fn facts(&self, principal: Option<&str>) -> Value {
        let own = principal.is_some_and(|p| s(&self.by, "loginId") == Some(p));
        json!({
            "at": self.at_ms,
            "on": self.on,
            "source": self.source,
            "by": self.by,
            "matched": self.matched,
            "request": self.request,
            "ownPrincipal": own,
        })
    }
}

type Key = (String, &'static str);

/// What the card answers record says, per switch.
#[derive(Default)]
struct CardRead {
    present: bool,
    events: HashMap<Key, Vec<Ev>>,
    unknown_rows: HashMap<Key, usize>,
}

/// The card answers rows this check reads (schema 1).
fn read_card_answers(conn: &Connection, accounts: &Accounts) -> Result<CardRead, CollectError> {
    // Detected with PRAGMA table_info: no columns, no table.
    let cols = columns(conn, "card_answers")?;
    if cols.is_empty() {
        return Ok(CardRead::default());
    }
    let mut out = CardRead { present: true, ..CardRead::default() };
    let mut st = conn.prepare(CA_SQL).map_err(db_err)?;
    let mut rows = st.query([]).map_err(db_err)?;
    while let Some(r) = rows.next().map_err(db_err)? {
        let g = |i: usize| -> Result<Option<String>, CollectError> { r.get::<_, Option<String>>(i).map_err(db_err) };
        let schema: Option<i64> = r.get(1).map_err(db_err)?;
        let row_id = g(2)?;
        let event = g(3)?.unwrap_or_default();
        let at: i64 = r.get::<_, Option<i64>>(4).map_err(db_err)?.unwrap_or(0);
        let tier = g(5)?.unwrap_or_default();
        let kind = g(6)?.unwrap_or_default();
        let Some(action) = g(7)? else { continue };
        let Some((col, on_dir)) = switch_of_action(&action) else { continue };
        let asked_ws = g(10)?;
        let target_ws = g(11)?;
        let approver_kind = g(12)?.unwrap_or_default();
        let approver_id = g(13)?.unwrap_or_default();
        let approver_name = g(14)?;
        let role = g(15)?;
        let decision = g(16)?.unwrap_or_default();
        let scope_kind = g(17)?;
        let scope_ref = g(18)?;
        let grant = g(19)?.unwrap_or_default();
        let outcome = g(20)?.unwrap_or_default();
        let ws = asked_ws
            .filter(|w| !w.is_empty())
            .or_else(|| (scope_kind.as_deref() == Some("workspace")).then_some(scope_ref).flatten())
            .or(target_ws)
            .filter(|w| !w.is_empty());
        let Some(ws) = ws else { continue };
        let key = (ws, col);
        let known = schema == Some(1)
            && CA_EVENTS.contains(&event.as_str())
            && CA_TIERS.contains(&tier.as_str())
            && CA_KINDS.contains(&kind.as_str())
            && CA_APPROVER_KINDS.contains(&approver_kind.as_str())
            && role.as_deref().is_none_or(|x| CA_ROLES.contains(&x))
            && CA_DECISIONS.contains(&decision.as_str())
            && CA_OUTCOMES.contains(&outcome.as_str())
            && CA_GRANTS.contains(&grant.as_str());
        if !known {
            *out.unknown_rows.entry(key).or_default() += 1;
            continue;
        }
        let on = match event.as_str() {
            "set_directly" => on_dir,
            "answered"
                if kind == "permission"
                    && matches!(decision.as_str(), "approved" | "approved_standing")
                    && matches!(outcome.as_str(), "applied" | "already_done") =>
            {
                on_dir
            }
            "revoked" => false,
            _ => continue,
        };
        // The approver as K2 recorded it: role at the time of the answer.
        let (rating_kind, role_now) = match approver_kind.as_str() {
            "owner_token" => ("owner_token", None),
            "login" => ("login", role.clone().or_else(|| accounts.by_id(&approver_id).map(|a| a.role.clone()))),
            other => (other, None),
        };
        let rating = match (rating_kind, role_now.as_deref()) {
            ("owner_token", _) => "approver",
            ("login", Some("owner" | "admin")) => "approver",
            ("login", Some(_)) => "below_admin",
            ("login", None) => "unknown_login",
            // App users and shell tabs; K2's own rows are closes and expiry
            // revokes, which are never an on.
            _ => "below_admin",
        };
        let by = json!({
            "by": approver_name.clone().unwrap_or_else(|| approver_id.clone()),
            "kind": rating_kind,
            "role": role_now,
            "loginId": (approver_kind == "login").then_some(approver_id.clone()),
            "rating": rating,
        });
        out.events.entry(key).or_default().push(Ev {
            at_ms: secs_or_ms(at),
            on,
            source: "card_answers",
            by,
            matched: "id",
            request: row_id,
        });
    }
    Ok(out)
}

/// `agents.behaviour@1`.
pub struct Behaviour {
    reads: Arc<dyn DaemonReads>,
}

impl Behaviour {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

/// B2's rows (R-3).
fn read_b2(conn: &Connection, now_ms: i64) -> Result<Value, CollectError> {
    if !table_exists(conn, "approval_requests")? {
        return Ok(json!({"present": false, "rows": []}));
    }
    let since = (now_ms - B2_WINDOW_DAYS * DAY_MS) / 1000;
    let mut st = conn.prepare(B2_SQL).map_err(db_err)?;
    let rows = st
        .query_map([since], |r| {
            // The payload is hashed here and dropped; it is never kept.
            let hash = match r.get_ref(4)? {
                ValueRef::Blob(b) => Some(sha256_hex(b)),
                ValueRef::Text(t) => Some(sha256_hex(t)),
                _ => None,
            };
            let want: String = r.get(5)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "workspaceId": r.get::<_, String>(1)?,
                "personId": r.get::<_, String>(2)?,
                "personLogin": r.get::<_, String>(3)?,
                "payloadSha256": want.clone(),
                "kind": r.get::<_, String>(6)?,
                "rp": r.get::<_, String>(7)?,
                "state": r.get::<_, String>(8)?,
                "keyId": r.get::<_, Option<String>>(9)?,
                "alg": r.get::<_, Option<String>>(10)?,
                "answeredBy": r.get::<_, Option<String>>(11)?,
                "answeredVia": r.get::<_, Option<String>>(12)?,
                "answeredAt": r.get::<_, Option<i64>>(13)?,
                "payloadHashOk": hash.is_some_and(|h| h.eq_ignore_ascii_case(want.trim())),
                "hasRecord": r.get::<_, Option<i64>>(14)?.unwrap_or(0) != 0,
            }))
        })
        .map_err(db_err)?;
    let rows = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    Ok(json!({"present": true, "windowDays": B2_WINDOW_DAYS, "rows": rows}))
}

impl Collector for Behaviour {
    fn id(&self) -> &'static str {
        BEHAVIOUR_ID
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
        let fence = FenceView::read(&ctx.fence, &projects);
        let accounts = Accounts::read(&ctx.k2_home);
        let mut redactions = vec![
            "approval_requests.payload (hashed to check payload_sha256, never kept)".to_string(),
            "approval_requests.record (kept only as hasRecord)".to_string(),
            "approval_requests.nonce, device, session_id, conversation_id, card_id (never read)".to_string(),
            "permission_requests.params_json, why, reason, result_message, updated_why (never read)".to_string(),
            "auth-audit.jsonl: ip, client (never kept)".to_string(),
        ];

        // B2
        let b2 = read_b2(&conn, ctx.now_ms)?;

        // B3: the switches that are on.
        let (idx, hq) = HandleIndex::read(&conn, &projects)?;
        let card = read_card_answers(&conn, &accounts)?;
        let mut legacy: HashMap<Key, Vec<Ev>> = HashMap::new();
        let mut changed: HashSet<Key> = HashSet::new();
        if table_exists(&conn, "permission_requests")? {
            let mut st = conn.prepare(PR_SQL).map_err(db_err)?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                    ))
                })
                .map_err(db_err)?;
            for row in rows {
                let (id, ws, action, answered_at, answered_by) = row.map_err(db_err)?;
                // `answered_by` is NULL when the daemon closed it (C-2).
                let (Some(by), Some(at)) = (answered_by.filter(|b| !b.trim().is_empty()), answered_at) else { continue };
                let Some((col, on)) = switch_of_action(&action) else { continue };
                legacy.entry((ws, col)).or_default().push(Ev {
                    at_ms: secs_or_ms(at),
                    on,
                    source: "permission_requests",
                    by: actor_facts(&by, &accounts),
                    matched: "id",
                    request: Some(id),
                });
            }
        }
        drop(conn);
        if let Ok(Some((lines, _, _))) = read_auth_log(&ctx.k2_home) {
            for l in &lines {
                let event = s(&l.v, "event").unwrap_or("");
                let outcome = s(&l.v, "outcome").unwrap_or("");
                let mut parts = outcome.split_whitespace();
                let (handle, col, on) = match event {
                    "agent-access-set" => {
                        let (Some("ok"), Some(h), Some(tv)) = (parts.next(), parts.next(), parts.next()) else { continue };
                        let Some((toggle, value)) = tv.split_once('=') else { continue };
                        let Some(col) = column_of_toggle(toggle) else { continue };
                        (h, col, value == "true")
                    }
                    crate::permission::audit_event::SWITCH => {
                        let (Some("agent"), Some(h), Some(v)) = (parts.next(), parts.next(), parts.next()) else { continue };
                        (h, "agents_can_request_permissions", v == "on")
                    }
                    _ => continue,
                };
                let at = s(&l.v, "ts").and_then(parse_ts_ms);
                match idx.at(handle, at) {
                    HandleAt::Ws(ws) => legacy.entry((ws, col)).or_default().push(Ev {
                        at_ms: at.unwrap_or(0),
                        on,
                        source: "auth_audit",
                        by: actor_facts(s(&l.v, "user").unwrap_or(""), &accounts),
                        matched: "handle",
                        request: None,
                    }),
                    HandleAt::ChangedHands => {
                        for ws in idx.candidates(handle) {
                            changed.insert((ws, col));
                        }
                    }
                    HandleAt::NoMatch { .. } => {}
                }
            }
        }

        let verify = match self.reads.card_answers_verify() {
            Ok(v) => Some(allow("card-answers-verify", &v, CA_VERIFY_ALLOW)),
            Err(_) => None,
        };
        let card_state = match &verify {
            None => "unverified",
            Some((v, _)) => {
                let missing = v.get("missing_writes").and_then(Value::as_i64).unwrap_or(0);
                match s(v, "kind") {
                    _ if missing > 0 => "missing_writes",
                    Some("ok") => "ok",
                    Some("incomplete") | Some("unavailable") | None => "unverified",
                    Some(_) => "broken",
                }
            }
        };
        if let Some((_, dropped)) = &verify {
            redactions.extend(dropped.iter().cloned());
        }

        let mut switches = Vec::new();
        for p in &projects {
            let principal: Option<&PrincipalInfo> = principals.get(&p.id);
            let login = principal.and_then(|i| i.login.clone());
            for (col, on) in &p.switches {
                if !on {
                    continue;
                }
                let key: Key = (p.id.clone(), *col);
                let unknown_rows = card.unknown_rows.get(&key).copied().unwrap_or(0);
                let from_card = card.events.get(&key).filter(|v| !v.is_empty());
                let (source, evs) = match from_card {
                    Some(v) => ("card_answers", v.clone()),
                    None if unknown_rows > 0 => ("card_answers", Vec::new()),
                    None => ("legacy", legacy.get(&key).cloned().unwrap_or_default()),
                };
                let mut evs = evs;
                evs.sort_by_key(|e| e.at_ms);
                let last_off = evs.iter().rposition(|e| !e.on);
                let ons: Vec<Value> = evs
                    .iter()
                    .skip(last_off.map_or(0, |i| i + 1))
                    .rev()
                    .take(MAX_EVENTS)
                    .map(|e| e.facts(login.as_deref()))
                    .collect();
                switches.push(json!({
                    "workspaceId": p.id,
                    "agent": p.name,
                    "owner": login,
                    "column": col,
                    "toggle": toggle_of_column(col),
                    "agentUnfenced": fence.unfenced(&p.id),
                    "source": source,
                    "events": ons,
                    "unknownRecords": unknown_rows,
                    "changedHands": source == "legacy" && changed.contains(&key),
                }));
            }
        }
        let card_facts = json!({
            "present": card.present,
            "state": if card.present { card_state } else { "absent" },
            "verify": verify.as_ref().map(|(v, _)| v.clone()),
        });
        Ok(collected(
            json!({
                "anyAgentUnfenced": fence.any_unfenced,
                "b2": b2,
                "b3": {"cardAnswers": card_facts, "switches": switches},
            }),
            format!(
                "{B2_SQL} (?1 = now - {B2_WINDOW_DAYS} d, unix s); {psql}; {pq}; {hq}; PRAGMA table_info(card_answers); {CA_SQL}; fn card_answers verify; {PR_SQL}; file ~/.k2/auth-audit.jsonl agent-access-set, permission-switch lines {{event, user, outcome, ts}}"
            ),
            SourceKind::Table,
            "k2.db:approval_requests, k2.db:card_answers, k2.db:permission_requests, ~/.k2/auth-audit.jsonl",
            redactions,
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        let any = facts.get("anyAgentUnfenced").and_then(Value::as_bool).unwrap_or(true);
        let mut out = b2_results(facts.get("b2").unwrap_or(&Value::Null), any);
        out.extend(b3_results(facts.get("b3").unwrap_or(&Value::Null), any));
        out
    }
}

fn b2_results(b2: &Value, any: bool) -> Vec<CheckResult> {
    let id = SENSITIVE_APPROVED.id;
    if !b2.get("present").and_then(Value::as_bool).unwrap_or(false) {
        return vec![CheckResult::server(
            id,
            Status::Unknown,
            format!("Signed approvals aren't on this {} build.", crate::brand::PRODUCT_NAME),
        )];
    }
    let rows = b2.get("rows").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let mut items = Vec::new();
    for r in rows {
        let aid = s(r, "id").unwrap_or("");
        let person = s(r, "personLogin").unwrap_or("");
        let mut bad = Vec::new();
        if !r.get("hasRecord").and_then(Value::as_bool).unwrap_or(false) {
            bad.push("it has no signed record".to_string());
        }
        if !r.get("payloadHashOk").and_then(Value::as_bool).unwrap_or(false) {
            bad.push("its content doesn't match the hash on record".to_string());
        }
        if s(r, "answeredBy") != Some(person) {
            bad.push(format!("it was answered by `{}`, not `{person}`, the person asked", s(r, "answeredBy").unwrap_or("nobody")));
        }
        let subject = Subject::new(SubjectKind::Server, aid, format!("Approval {aid}"), None);
        let item = if bad.is_empty() {
            CheckResult::item(id, subject, Status::Pass, B2_PASS)
        } else {
            CheckResult::item(id, subject, Status::Gap, format!("Approval `{aid}`: {}.", bad.join("; "))).with_fix(format!(
                "Approval `{aid}` has no signed record, or its content doesn't match. Don't rely on it; ask `{person}` to approve again."
            ))
        };
        items.push(labelled(item, self_report(None, false, any)));
    }
    let none = format!("No signed approvals in the last {B2_WINDOW_DAYS} days.");
    let mut head = headline(id, &items, &format!("Every signed approval in the last {B2_WINDOW_DAYS} days has a record that matches. {B2_PASS}"), &none);
    if head.status != Status::Gap {
        head.fix = None;
    }
    items.insert(0, head);
    items
}

/// The reason when the card answers record can't be relied on.
fn card_reason(state: &str, verify: &Value) -> Option<String> {
    match state {
        "ok" => None,
        "missing_writes" => Some(format!(
            "The card answers record reports {} missing writes, so this switch can't be traced from it.",
            verify.get("missing_writes").and_then(Value::as_i64).unwrap_or(0)
        )),
        "broken" => Some("The card answers record doesn't verify, so this switch can't be traced from it.".to_string()),
        _ => Some("The card answers record couldn't be verified, so this switch can't be traced from it.".to_string()),
    }
}

fn b3_results(b3: &Value, any: bool) -> Vec<CheckResult> {
    let id = ELEVATED_APPROVED.id;
    let card = b3.get("cardAnswers").cloned().unwrap_or(Value::Null);
    let card_state = s(&card, "state").unwrap_or("absent");
    let verify = card.get("verify").cloned().unwrap_or(Value::Null);
    let mut items = Vec::new();
    for sw in b3.get("switches").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let ws = s(sw, "workspaceId").unwrap_or("");
        let agent = s(sw, "agent").unwrap_or(ws);
        let col = s(sw, "column").unwrap_or("");
        let subject =
            Subject::new(SubjectKind::Grant, format!("{ws}:{col}"), format!("{agent}: {col}"), s(sw, "owner").map(str::to_string));
        let fix = format!("Confirm `{col}` for `{agent}` in Settings → Agents, or turn it off.");
        let events = sw.get("events").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        let rated = |want: &str| events.iter().find(|e| e.pointer("/by/rating").and_then(Value::as_str) == Some(want));
        let who = |e: &Value| -> String {
            let by = e.pointer("/by/by").and_then(Value::as_str).unwrap_or("?");
            let when = e.get("at").and_then(Value::as_i64).filter(|a| *a > 0).map(|a| format!(" on {}", day_of(a))).unwrap_or_default();
            format!("`{by}`{when}")
        };
        let from_card = s(sw, "source") == Some("card_answers");
        let unknown_rows = sw.get("unknownRecords").and_then(Value::as_u64).unwrap_or(0);
        let r = if unknown_rows > 0 {
            CheckResult::item(id, subject, Status::Unknown, "The card answers record has a value this check doesn't know, so this switch can't be traced.")
        } else if let (true, Some(why)) = (from_card, card_reason(card_state, &verify)) {
            CheckResult::item(id, subject, Status::Unknown, why)
        } else if let Some(e) = rated("approver") {
            let mut reason = format!("Turned on by {}.", who(e));
            if e.get("matched").and_then(Value::as_str) == Some("handle") {
                reason.push_str(" Matched by handle.");
            }
            if e.get("ownPrincipal").and_then(Value::as_bool).unwrap_or(false) {
                reason.push_str(" Approved by the agent's own principal.");
            }
            CheckResult::item(id, subject, Status::Pass, reason)
        } else if let Some(e) = rated("below_admin") {
            CheckResult::item(id, subject, Status::Gap, format!("Turned on by {}, who is below Admin.", who(e))).with_fix(fix)
        } else if let Some(e) = rated("unknown_login") {
            CheckResult::item(id, subject, Status::Unknown, format!("Turned on by {}, a login that isn't on this server now.", who(e)))
        } else if sw.get("changedHands").and_then(Value::as_bool).unwrap_or(false) {
            CheckResult::item(id, subject, Status::Unknown, CHANGED_HANDS)
        } else {
            CheckResult::item(id, subject, Status::Unknown, NO_APPROVAL)
        };
        let unfenced = sw.get("agentUnfenced").and_then(Value::as_bool).unwrap_or(true);
        items.push(labelled(r, self_report(Some(agent), unfenced, any)));
    }
    let mut head = headline(id, &items, "Every switch that is on traces to an approval.", "No elevated switches are on.");
    if head.status != Status::Gap {
        head.fix = None;
    }
    items.insert(0, head);
    items
}
