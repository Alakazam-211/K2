//! `GET /cli/msg/log` and `GET /cli/msg/show` — `k2 msg log` and `k2 msg
//! show <m_…>`: one workspace's messages, read from the delivery records
//! (`msg_deliveries`, [`k2_core::hire::deliveries`]) and, for a message's
//! text, the Chatter doc its record points at (overlay redb).
//!
//! Read only. Whose messages:
//! - a session passport: its own workspace's, in and out, federated ones
//!   included. A `workspace` naming another workspace is refused (403); the
//!   passport's workspace is never taken from the request.
//! - the owner token or an Admin login: the workspace `workspace` names,
//!   else the CLI's folder's (`project`) when it is a workspace (log needs
//!   one; show without one reads any record).
//! - a login below Admin: refused (403).
//!
//! Records written before 0355 have no state, summary or text link: they
//! list with what they have (`delivered` / `not_delivered`).

use std::collections::HashMap;

use k2_core::hire::deliveries::{self, Delivery, Dir, LogQuery, With};
use k2_core::{cli_name, product_name};

use crate::cli_response::CliResponse;
use crate::compute_routes::Who;

pub const LOG_PATH: &str = "/cli/msg/log";
pub const SHOW_PATH: &str = "/cli/msg/show";
pub const PATHS: &[&str] = &[LOG_PATH, SHOW_PATH];

/// `k2 msg log` without `--limit`.
pub const DEFAULT_LIMIT: usize = 20;
/// The most one `k2 msg log` lists.
pub const MAX_LIMIT: usize = 500;

fn err(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint.into() } }).to_string(),
    }
}

fn param<'a>(params: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    params.get(key).map(|s| s.trim()).filter(|s| !s.is_empty())
}

pub fn handle(path: &str, who: &Who, is_post: bool, params: &HashMap<String, String>) -> CliResponse {
    if is_post {
        return CliResponse::method_not_allowed();
    }
    let scope = match scope(who, param(params, "workspace"), param(params, "project")) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match path {
        LOG_PATH => log(scope, params),
        SHOW_PATH => show(scope, params),
        _ => CliResponse::not_found(),
    }
}

/// The workspace a read is about.
#[derive(Debug, Clone)]
struct Ws {
    id: String,
    handle: String,
}

fn ws_of(conn: &rusqlite::Connection, id: &str) -> Ws {
    Ws { id: id.to_string(), handle: handle_of(conn, id).unwrap_or_else(|| id.to_string()) }
}

fn handle_of(conn: &rusqlite::Connection, id: &str) -> Option<String> {
    conn.query_row(
        "SELECT COALESCE(NULLIF(handle, ''), name) FROM projects WHERE id = ?1",
        rusqlite::params![id],
        |r| r.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

/// A workspace on this server by name, handle, path or id.
fn resolve_ws(token: &str) -> Option<String> {
    let path = crate::workspace_msg::resolve_workspace(token)?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
}

/// Whose messages this caller reads: `Some(ws)`, or `None` for a person
/// who named no workspace and whose folder is none (show only). `folder`
/// (the CLI's `project`) is a person's default only: a passport's
/// workspace is its own, wherever the agent's shell stands.
fn scope(who: &Who, asked: Option<&str>, folder: Option<&str>) -> Result<Option<Ws>, CliResponse> {
    if let Some((own, _)) = who.passport() {
        if let Some(token) = asked {
            if token != own && resolve_ws(token).as_deref() != Some(own) {
                return Err(err(
                    "403 Forbidden",
                    "forbidden",
                    format!(
                        "an agent reads its own workspace's messages only: leave out --workspace ({} msg log)",
                        cli_name!()
                    ),
                ));
            }
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        return Ok(Some(ws_of(&conn, own)));
    }
    if matches!(who, Who::Invalid | Who::Wrong) {
        return Err(CliResponse::forbidden());
    }
    if !who.is_admin() {
        return Err(err(
            "403 Forbidden",
            "forbidden",
            "a workspace's messages are read by its own agent, the owner or an Admin",
        ));
    }
    let Some(token) = asked else {
        // The CLI's folder (`project`, every request carries it): its
        // workspace when it is one, else none named.
        let db_id = folder.and_then(resolve_ws);
        let db = k2_core::db::shared();
        let conn = db.lock();
        return Ok(db_id.map(|id| ws_of(&conn, &id)));
    };
    let Some(id) = resolve_ws(token) else {
        return Err(err(
            "404 Not Found",
            "not_found",
            format!("no workspace '{token}' on this server ({} connections list names them)", cli_name!()),
        ));
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    Ok(Some(ws_of(&conn, &id)))
}

/// `--since`: a UTC time (`2026-12-11T16:06:13Z`, `2026-12-11 16:06`,
/// `2026-12-11`; a `Z`, `+00:00` or `UTC` at the end is allowed, another
/// offset is applied), unix seconds, or an age (`30m`, `2h`, `1d`, `1w`).
pub fn parse_since(raw: &str, now: i64) -> Option<i64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if t.bytes().all(|b| b.is_ascii_digit()) {
        return t.parse().ok();
    }
    if let Some((n, unit)) = t.split_at_checked(t.len() - 1) {
        if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
            let n: i64 = n.parse().ok()?;
            let secs = match unit {
                "s" => 1,
                "m" => 60,
                "h" => 3600,
                "d" => 86_400,
                "w" => 604_800,
                _ => return None,
            };
            return Some(now - n.checked_mul(secs)?);
        }
    }
    parse_utc(t)
}

fn parse_utc(t: &str) -> Option<i64> {
    let (body, offset) = if let Some(b) = t.strip_suffix('Z').or_else(|| t.strip_suffix('z')) {
        (b.trim_end(), 0)
    } else if let Some(b) = t.strip_suffix("UTC") {
        (b.trim_end(), 0)
    } else if t.len() > 6 && matches!(t.as_bytes()[t.len() - 6], b'+' | b'-') && t.as_bytes()[t.len() - 3] == b':' {
        let (b, off) = t.split_at(t.len() - 6);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let h: i64 = off[1..3].parse().ok()?;
        let m: i64 = off[4..6].parse().ok()?;
        (b, sign * (h * 3600 + m * 60))
    } else {
        (t, 0)
    };
    let (date, time) = match body.split_once(['T', 't', ' ']) {
        Some((d, tm)) => (d, Some(tm.trim())),
        None => (body, None),
    };
    let mut d = date.split('-');
    let (y, mo, da) = (d.next()?, d.next()?, d.next()?);
    if d.next().is_some() || y.len() != 4 || mo.len() != 2 || da.len() != 2 {
        return None;
    }
    let (y, mo, da): (i64, i64, i64) = (y.parse().ok()?, mo.parse().ok()?, da.parse().ok()?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
        return None;
    }
    let (mut hh, mut mm, mut ss) = (0i64, 0i64, 0i64);
    if let Some(tm) = time {
        let parts: Vec<&str> = tm.split(':').collect();
        if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.len() != 2) {
            return None;
        }
        hh = parts[0].parse().ok()?;
        mm = parts[1].parse().ok()?;
        ss = parts.get(2).map_or(Some(0), |p| p.parse().ok())?;
        if hh > 23 || mm > 59 || ss > 60 {
            return None;
        }
    }
    Some(days_from_civil(y, mo, da) * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-12-11 16:06:13Z`.
pub fn utc_time(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn log(scope: Option<Ws>, params: &HashMap<String, String>) -> CliResponse {
    let Some(ws) = scope else {
        return err(
            "400 Bad Request",
            "usage",
            format!("name the workspace: {} msg log --workspace <workspace>", cli_name!()),
        );
    };
    let dir = match param(params, "dir") {
        None | Some("both") => Dir::Both,
        Some("in") => Dir::In,
        Some("out") => Dir::Out,
        Some(other) => return err("400 Bad Request", "usage", format!("--dir is in or out, not '{other}'")),
    };
    let limit = match param(params, "limit") {
        None => DEFAULT_LIMIT,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=MAX_LIMIT).contains(&n) => n,
            _ => return err("400 Bad Request", "usage", format!("--limit is a number from 1 to {MAX_LIMIT}, not '{raw}'")),
        },
    };
    let since = match param(params, "since") {
        None => None,
        Some(raw) => match parse_since(raw, now_secs()) {
            Some(t) => Some(t),
            None => {
                return err(
                    "400 Bad Request",
                    "usage",
                    format!(
                        "--since takes a UTC time (2026-12-11T16:00:00Z, 2026-12-11 16:00, 2026-12-11), unix seconds, or an age (30m, 2h, 1d), not '{raw}'"
                    ),
                )
            }
        },
    };
    let with = match param(params, "with") {
        None => None,
        Some(token) if token.contains("::") || token.contains('@') => Some(With::Address(token.to_string())),
        Some(token) => match resolve_ws(token) {
            Some(id) => Some(With::Workspace(id)),
            None => {
                return err(
                    "404 Not Found",
                    "not_found",
                    format!("no workspace '{token}' on this server (an agent on another server is <agent>::<host>)"),
                )
            }
        },
    };
    let q = LogQuery { workspace_id: ws.id.clone(), dir, with, since, limit };
    let listed = k2_core::db::read(|conn| {
        deliveries::list(conn, &q).map(|(rows, more)| (rows.iter().map(|d| item(conn, &ws, d)).collect::<Vec<_>>(), more))
    });
    let (items, more) = match listed {
        Ok(r) => r,
        Err(e) => return err("500 Internal Server Error", "internal", e),
    };
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspace": { "id": ws.id, "handle": ws.handle },
            "items": items,
            "more": more,
            "limit": limit,
        })
        .to_string(),
    )
}

/// Which way a record goes for `ws`.
fn dir_of(ws: &Ws, d: &Delivery) -> &'static str {
    let from_me = d.sender_workspace_id.as_deref() == Some(ws.id.as_str());
    let to_me = d.target_workspace_id.as_deref() == Some(ws.id.as_str());
    match (from_me, to_me) {
        (true, true) => "self",
        (true, false) => "out",
        _ => "in",
    }
}

fn is_uuid_like(s: &str) -> bool {
    s.len() == 36 && s.bytes().filter(|b| *b == b'-').count() == 4
}

/// Who sent it, as the recipient saw it.
fn from_of(conn: &rusqlite::Connection, d: &Delivery) -> String {
    d.sender_label
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| d.sender_workspace_id.as_deref().and_then(|w| handle_of(conn, w)))
        .or_else(|| d.sender_address.clone())
        .unwrap_or_else(|| "?".into())
}

/// Where it went: the address as sent, or the workspace's handle when the
/// sender named it by path or id.
fn to_of(conn: &rusqlite::Connection, d: &Delivery) -> String {
    let t = d.target.trim();
    let by_path = t.is_empty() || t.starts_with('/') || is_uuid_like(t) || d.target_workspace_id.as_deref() == Some(t);
    if by_path {
        if let Some(h) = d.target_workspace_id.as_deref().and_then(|w| handle_of(conn, w)) {
            return h;
        }
    }
    if t.is_empty() {
        "?".into()
    } else {
        t.to_string()
    }
}

fn item(conn: &rusqlite::Connection, ws: &Ws, d: &Delivery) -> serde_json::Value {
    let dir = dir_of(ws, d);
    let (from, to) = (from_of(conn, d), to_of(conn, d));
    let peer = if dir == "in" { from.clone() } else { to.clone() };
    serde_json::json!({
        "id": d.id,
        "at": d.at,
        "time": utc_time(d.at),
        "dir": dir,
        "peer": peer,
        "from": from,
        "to": to,
        "via": d.via,
        "state": deliveries::state_of(d),
        "delivered": d.delivered,
        "summary": d.summary.clone().unwrap_or_default(),
        "federated": d.via == "federation" || d.remote_peer.is_some(),
    })
}

fn show(scope: Option<Ws>, params: &HashMap<String, String>) -> CliResponse {
    let Some(id) = param(params, "id") else {
        return err("400 Bad Request", "usage", format!("missing ?id=<m_…> ({} msg show <m_…>)", cli_name!()));
    };
    let missing = || {
        err(
            "404 Not Found",
            "not_found",
            format!("no message {id} to or from this workspace ({} msg log lists them)", cli_name!()),
        )
    };
    if !deliveries::is_delivery_id(id) {
        return missing();
    }
    let found = k2_core::db::read(|conn| {
        deliveries::get(conn, id).map(|d| {
            let ws = match &scope {
                Some(ws) => ws.clone(),
                // A person who named no workspace: the sender's side, else the
                // recipient's.
                None => {
                    let side = d.sender_workspace_id.as_deref().or(d.target_workspace_id.as_deref()).unwrap_or("");
                    ws_of(conn, side)
                }
            };
            let fields = (from_of(conn, &d), to_of(conn, &d));
            (d, ws, fields)
        })
    });
    let Some((d, ws, (from, to))) = found else {
        return missing();
    };
    if scope.is_some() && d.sender_workspace_id.as_deref() != Some(ws.id.as_str()) && d.target_workspace_id.as_deref() != Some(ws.id.as_str()) {
        return missing();
    }
    let (text, text_note) = text_of(&d);
    let state = deliveries::state_of(&d);
    let state_hint = match deliveries::parse_state(&state) {
        Some(s) => s.hint().to_string(),
        None if d.delivered => concat!("typed in (a record from before ", product_name!(), " 0.47.5: no more detail)").to_string(),
        None => concat!("not typed in (a record from before ", product_name!(), " 0.47.5: no more detail)").to_string(),
    };
    let dir = dir_of(&ws, &d);
    let mut view: Vec<(String, String)> = vec![
        ("id".into(), d.id.clone()),
        ("when".into(), utc_time(d.at)),
        ("from".into(), from.clone()),
        ("to".into(), to.clone()),
        (
            "dir".into(),
            match dir {
                "out" => "out (this workspace sent it)",
                "self" => "self (between this workspace's own chats)",
                _ => "in (sent to this workspace)",
            }
            .into(),
        ),
        (
            "via".into(),
            match d.actor.as_deref() {
                Some(a) if !a.is_empty() => format!("{} ({a})", d.via),
                _ => d.via.clone(),
            },
        ),
        ("state".into(), format!("{state}: {state_hint}")),
    ];
    let mut push = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            view.push((k.to_string(), v));
        }
    };
    push("session", d.target_session_id.clone());
    push("attempts", d.attempts.map(|n| n.to_string()));
    push(
        "woke",
        (d.woke == Some(true)).then(|| match d.wake_ms {
            Some(ms) => format!("yes ({ms} ms)"),
            None => "yes".into(),
        }),
    );
    push("path", d.branch.clone());
    // A held message has no error: why it waits, when the state's own
    // words don't say it already.
    let held = deliveries::is_held(&d);
    push(
        if held { "why" } else { "error" },
        d.reason.clone().filter(|r| !held || *r != state_hint).map(|r| match d.hint.as_deref() {
            Some(h) if !h.is_empty() => format!("{r}: {h}"),
            _ => r,
        }),
    );
    push("remote", d.remote_peer.clone().map(|p| match d.remote_msg_uuid.as_deref() {
        Some(u) => format!("peer {p}, envelope {u}"),
        None => format!("peer {p}"),
    }));
    push("key", d.sender_fingerprint.clone());
    push("summary", d.summary.clone());
    push("text", text_note.clone());
    let view: Vec<serde_json::Value> = view.into_iter().map(|(k, v)| serde_json::json!([k, v])).collect();
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "id": d.id,
            "at": d.at,
            "time": utc_time(d.at),
            "dir": dir,
            "from": from,
            "to": to,
            "via": d.via,
            "actor": d.actor,
            "state": state,
            "stateHint": state_hint,
            "delivered": d.delivered,
            "summary": d.summary,
            "attempts": d.attempts,
            "woke": d.woke,
            "wakeMs": d.wake_ms,
            "targetSessionId": d.target_session_id,
            "branch": d.branch,
            "recipientBusy": d.recipient_busy,
            "reason": d.reason,
            "hint": d.hint,
            "senderAddress": d.sender_address,
            "senderFingerprint": d.sender_fingerprint,
            "remote": d.remote_peer.as_ref().map(|p| serde_json::json!({ "peer": p, "msgUuid": d.remote_msg_uuid })),
            "finishedAtMs": d.finished_at_ms,
            "text": text,
            "textNote": text_note,
            "view": view,
        })
        .to_string(),
    )
}

/// The message's text from its Chatter doc, or why there is none.
fn text_of(d: &Delivery) -> (Option<String>, Option<String>) {
    let Some(doc_id) = d.chatter_doc_id.as_deref() else {
        let why = if d.remote_peer.is_some() {
            "kept by the other server only"
        } else if d.state.is_none() {
            "not linked: the record is older than msg show (0.47.5)"
        } else if deliveries::is_held(d) {
            "shown once it is typed in"
        } else if !d.delivered {
            "not kept: the message was not typed in"
        } else {
            "not kept here"
        };
        return (None, Some(why.to_string()));
    };
    match k2_core::overlay::get_doc(doc_id) {
        Ok(Some(doc)) if doc.deleted => (None, Some("deleted".into())),
        Ok(Some(doc)) => match doc.body {
            Some(b) => (Some(b), None),
            None => (None, Some("empty".into())),
        },
        Ok(None) => (None, Some("gone: its Chatter line was removed".into())),
        Err(e) => (None, Some(format!("couldn't be read: {e}"))),
    }
}

#[cfg(test)]
#[path = "msg_log_tests.rs"]
mod tests;
