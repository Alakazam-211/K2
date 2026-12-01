//! Answers from this server to the makers (`POST /v1/replies`, contract
//! v1.1 §3): the sender of a report, or the server's owner, answers staff,
//! most often after "Needs more from you".
//!
//! A small outbox of its own (`product_feedback_answers`, migration 0336):
//! `queued` -> `sending` -> `sent`; a failure that may pass goes back to
//! `queued` (30 s doubling to 2 h, or the intake's `retryAfterSecs`); a
//! refusal the intake understood is `refused` (the ticket closed or no
//! longer on file); 7 days of trying is `failed`. `sending` rows found at
//! boot go back to `queued`: the intake keeps one message per
//! `(server, messageId)`, so a resend is harmless.
//!
//! What leaves ([`body`]): the messageId, the ticket and clientId it
//! answers, `senderKind` and the text, with vault values replaced the same
//! way as a report's. Never who wrote it.

use rusqlite::{params, Connection, OptionalExtension, Row as SqlRow};
use serde_json::{json, Value as J};

use super::super::store::State;
use super::super::wire::{self, Outcome};

/// An answer's text, in bytes before the scrub (the contract's 1 to 4000).
pub const MAX_TEXT_BYTES: usize = 4000;
/// The whole request, in bytes (the contract's limit).
pub const MAX_BODY_BYTES: usize = 8 * 1024;
/// How long an answer keeps trying before it is `failed`.
pub const GIVE_UP_AFTER_MS: i64 = 7 * 86_400_000;
const BACKOFF_BASE_MS: i64 = 30_000;
const BACKOFF_CAP_MS: i64 = 2 * 60 * 60_000;
/// The intake's codes for an answer it won't take, and why.
pub const E_NOT_FOUND: &str = "not_found";
pub const E_TICKET_CLOSED: &str = "ticket_closed";

/// A new messageId: `pfm_` + 22 base62 (the intake's idempotency key).
pub fn new_message_id() -> String {
    super::super::new_id("pfm_")
}

/// Whether `id` has the messageId shape.
pub fn is_message_id(id: &str) -> bool {
    id.len() == 26 && id.starts_with("pfm_") && id[4..].bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The text a person or agent typed, checked and scrubbed: 1 to
/// [`MAX_TEXT_BYTES`] bytes, vault values replaced by `[k2v:NAME]`.
pub fn clean_text(raw: &str) -> Result<String, (&'static str, String)> {
    // The intake refuses a NUL (`400 bad_request`): it never leaves.
    let raw = &raw.replace('\0', "");
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(("text_required", "Write your answer.".to_string()));
    }
    if raw.len() > MAX_TEXT_BYTES {
        return Err(("text_too_long", format!("An answer is at most {MAX_TEXT_BYTES} bytes; this is {}.", raw.len())));
    }
    let scrubbed = crate::redaction::redact(trimmed);
    if scrubbed.len() > MAX_TEXT_BYTES {
        return Err(("text_too_long", format!("An answer is at most {MAX_TEXT_BYTES} bytes once secrets are taken out.")));
    }
    Ok(scrubbed)
}

/// One kept answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub id: String,
    pub client_id: String,
    pub ticket_id: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub sender_kind: String,
    pub sender: String,
    pub body: String,
    pub state: State,
    pub attempts: i64,
    pub next_attempt_at: i64,
    pub last_error: Option<String>,
    pub remote_id: Option<String>,
    pub sent_at: Option<i64>,
}

/// What a new answer stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAnswer {
    pub id: String,
    pub client_id: String,
    pub ticket_id: String,
    pub sender_kind: String,
    pub sender: String,
    pub body: String,
}

const COLS: &str = "id, client_id, ticket_id, created_at, updated_at, sender_kind, sender, body, state, attempts, \
     next_attempt_at, last_error, remote_id, sent_at";

fn from_row(r: &SqlRow<'_>) -> rusqlite::Result<Answer> {
    let state: String = r.get(8)?;
    Ok(Answer {
        id: r.get(0)?,
        client_id: r.get(1)?,
        ticket_id: r.get(2)?,
        created_at: r.get(3)?,
        updated_at: r.get(4)?,
        sender_kind: r.get(5)?,
        sender: r.get(6)?,
        body: r.get(7)?,
        state: State::parse(&state).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, format!("unknown state {state}").into())
        })?,
        attempts: r.get(9)?,
        next_attempt_at: r.get(10)?,
        last_error: r.get(11)?,
        remote_id: r.get(12)?,
        sent_at: r.get(13)?,
    })
}

/// Store a new `queued` answer, due now.
pub fn insert(conn: &Connection, n: &NewAnswer, now: i64) -> rusqlite::Result<Answer> {
    conn.execute(
        "INSERT INTO product_feedback_answers (id, client_id, ticket_id, created_at, updated_at, sender_kind, sender, body, \
         state, attempts, next_attempt_at) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, 'queued', 0, ?4)",
        params![n.id, n.client_id, n.ticket_id, now, n.sender_kind, n.sender, n.body],
    )?;
    get(conn, &n.id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<Answer>> {
    conn.query_row(&format!("SELECT {COLS} FROM product_feedback_answers WHERE id = ?1"), params![id], from_row).optional()
}

/// One report's answers, oldest first.
pub fn for_report(conn: &Connection, client_id: &str) -> rusqlite::Result<Vec<Answer>> {
    let mut stmt =
        conn.prepare(&format!("SELECT {COLS} FROM product_feedback_answers WHERE client_id = ?1 ORDER BY created_at, id"))?;
    let rows = stmt.query_map(params![client_id], from_row)?;
    rows.collect()
}

/// `queued` answers due at `now`, oldest first.
pub fn due(conn: &Connection, now: i64, limit: i64) -> rusqlite::Result<Vec<Answer>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM product_feedback_answers WHERE state = 'queued' AND next_attempt_at <= ?1 \
         ORDER BY created_at, id LIMIT ?2"
    ))?;
    let rows = stmt.query_map(params![now, limit], from_row)?;
    rows.collect()
}

fn set(conn: &Connection, id: &str, from: &[&str], sql_set: &str, p: &[&dyn rusqlite::ToSql]) -> rusqlite::Result<bool> {
    let from_list = from.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", ");
    let sql = format!("UPDATE product_feedback_answers SET {sql_set} WHERE id = ?1 AND state IN ({from_list})");
    let mut all: Vec<&dyn rusqlite::ToSql> = vec![&id];
    all.extend_from_slice(p);
    Ok(conn.execute(&sql, all.as_slice())? == 1)
}

/// `queued` -> `sending`.
pub fn mark_sending(conn: &Connection, id: &str, now: i64) -> rusqlite::Result<bool> {
    set(conn, id, &["queued"], "state = 'sending', updated_at = ?2", &[&now])
}

/// `sending` -> `sent`, with the intake's id.
pub fn mark_sent(conn: &Connection, id: &str, remote_id: &str, now: i64) -> rusqlite::Result<bool> {
    set(
        conn,
        id,
        &["sending"],
        "state = 'sent', remote_id = ?2, sent_at = ?3, updated_at = ?3, last_error = NULL, attempts = attempts + 1",
        &[&remote_id, &now],
    )
}

/// Back to `queued`, due at `next_at`.
pub fn mark_retry(conn: &Connection, id: &str, next_at: i64, error: &str, now: i64) -> rusqlite::Result<bool> {
    set(
        conn,
        id,
        &["sending", "queued"],
        "state = 'queued', next_attempt_at = ?2, last_error = ?3, updated_at = ?4, attempts = attempts + 1",
        &[&next_at, &error, &now],
    )
}

/// Held without an attempt (no Connect, air-gap, turned off): the reason
/// shown, nothing counted.
pub fn mark_held(conn: &Connection, id: &str, next_at: i64, error: &str, now: i64) -> rusqlite::Result<bool> {
    set(
        conn,
        id,
        &["sending", "queued"],
        "state = 'queued', next_attempt_at = ?2, last_error = ?3, updated_at = ?4",
        &[&next_at, &error, &now],
    )
}

/// The intake understood and said no: never retried.
pub fn mark_refused(conn: &Connection, id: &str, error: &str, now: i64) -> rusqlite::Result<bool> {
    set(conn, id, &["sending", "queued"], "state = 'refused', last_error = ?2, updated_at = ?3, attempts = attempts + 1", &[&error, &now])
}

/// Boot: every `sending` answer goes back to `queued`, due now.
pub fn recover_at_boot(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE product_feedback_answers SET state = 'queued', next_attempt_at = ?1, updated_at = ?1 WHERE state = 'sending'",
        params![now],
    )
}

/// `queued` answers that have tried for [`GIVE_UP_AFTER_MS`] become
/// `failed`. Returns their ids.
pub fn give_up_stale(conn: &Connection, now: i64) -> rusqlite::Result<Vec<String>> {
    let ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM product_feedback_answers WHERE state = 'queued' AND created_at < ?1 AND attempts > 0",
        )?;
        let rows = stmt.query_map(params![now - GIVE_UP_AFTER_MS], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in &ids {
        conn.execute(
            "UPDATE product_feedback_answers SET state = 'failed', updated_at = ?2, \
             last_error = COALESCE(last_error, 'not sent within 7 days') WHERE id = ?1 AND state = 'queued'",
            params![id, now],
        )?;
    }
    Ok(ids)
}

/// 30 s, 60 s, … capped at 2 h for an answer's Nth failed attempt. Pure.
pub fn backoff_ms(attempts: i64) -> i64 {
    let n = (attempts.max(1) - 1).min(20) as u32;
    BACKOFF_BASE_MS.saturating_mul(1i64 << n).min(BACKOFF_CAP_MS)
}

/// The request body (contract v1.1 §3): exactly these five fields.
pub fn body(a: &Answer) -> J {
    json!({
        "messageId": a.id,
        "ticketId": a.ticket_id,
        "clientId": a.client_id,
        "senderKind": a.sender_kind,
        "text": a.body,
    })
}

fn json_code(body: &str) -> Option<String> {
    let v: J = serde_json::from_str(body).ok()?;
    v.get("code")
        .or_else(|| v.get("error"))
        .and_then(J::as_str)
        .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(64).collect())
}

/// Read an intake answer to `POST /v1/replies` (pure): `404 {code:
/// not_found}` and `409 {code: ticket_closed}` are refusals; everything else
/// reads as a submission's answer ([`wire::classify`]: `201 {id}` / `200
/// {id, duplicate}` sent, `401 replayed` once more, `429`/`503` wait, a
/// `404` without the code is a service not there yet).
pub fn classify(status: u16, body: &str, retry_after_header: Option<&str>) -> Outcome {
    let code = json_code(body);
    match (status, code.as_deref()) {
        (404, Some(E_NOT_FOUND)) => Outcome::Refused {
            code: E_NOT_FOUND.into(),
            detail: "the feedback service no longer has that report".into(),
        },
        (409, _) => Outcome::Refused {
            code: code.unwrap_or_else(|| E_TICKET_CLOSED.into()),
            detail: "that report is closed: send new feedback that follows it".into(),
        },
        _ => wire::classify(status, body, retry_after_header),
    }
}

/// One attempt: `POST <endpoint>/v1/replies` with the box token and
/// `Idempotency-Key: <messageId>`, no redirects.
pub fn post_answer(endpoint: &str, jwt: &str, a: &Answer) -> Outcome {
    let url = format!("{}{}", endpoint.trim_end_matches('/'), super::REPLIES_PATH);
    let http = match wire::client_with(std::time::Duration::from_secs(20)) {
        Ok(c) => c,
        Err(e) => return Outcome::Retry { code: wire::E_UNREACHABLE.into(), detail: e, after_secs: None, reauth: false },
    };
    match http
        .post(&url)
        .header("Authorization", format!("{} {jwt}", wire::AUTH_SCHEME))
        .header("Idempotency-Key", a.id.as_str())
        .header("Content-Type", "application/json")
        .body(body(a).to_string())
        .send()
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let ra = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
            let text = resp.text().unwrap_or_default();
            classify(status, &text, ra.as_deref())
        }
        Err(e) => Outcome::Retry {
            code: wire::E_UNREACHABLE.into(),
            detail: wire::short_transport_error(&e),
            after_secs: None,
            reauth: false,
        },
    }
}
