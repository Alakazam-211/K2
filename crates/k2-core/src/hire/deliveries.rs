//! Sender check (0161, S7, HT15). Every live message delivery gets a short
//! id that rides in the recipient's prefix (`[from job-j1 · m_7Qx2Ab9c]`).
//! `k2 msg who <id>` answers from this table, which only the daemon writes
//! from the caller's credential — so text in a body that imitates a prefix
//! has no row behind it.
//!
//! 0310 (prd-postal-in-k2-v1 S2): every row also keeps the SHA-256 of the
//! text K2 delivered ([`body_sha256`]), so `k2 msg verify <code> --text-file
//! f` tells a real id copied into another body (`content: mismatch`) from
//! the message it belongs to. A native Postal delivery adds the SDK's `p_`
//! badge and the Postal message id (one row per id).

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::now_secs;
use crate::product_name;

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: String,
    /// The sending workspace (passport callers only).
    pub sender_workspace_id: Option<String>,
    /// What the recipient saw after `[from`.
    pub sender_label: Option<String>,
    /// `passport` | `owner` | `api-key` | `postal` | `federation`.
    pub via: String,
    /// Audit actor (`agent:<handle>`, `owner-token`, `user:<name>`, `api-key:<id>`).
    pub actor: Option<String>,
    /// App-asserted, not verified.
    pub on_behalf_of: Option<String>,
    pub target_workspace_id: Option<String>,
    pub target: String,
    pub delivered: bool,
    pub at: i64,
    /// [`body_sha256`] of the delivered text (0310; NULL on older rows).
    pub body_sha256: Option<String>,
    /// The Postal SDK's `p_` badge (native Postal deliveries).
    pub badge: Option<String>,
    /// The Postal message id: at most one row each.
    pub postal_msg_id: Option<String>,
    /// The sender outside this server: a Postal address or `agent::host`.
    pub sender_address: Option<String>,
    /// That sender's key fingerprint (a federated peer's pinned key).
    pub sender_fingerprint: Option<String>,
    /// Where it landed (JSON), for Postal routing.
    pub landed: Option<String>,
    /// 0355 (`k2 msg log`): the sender's one-line summary, else the text's
    /// first line. NULL on older rows.
    pub summary: Option<String>,
    /// 0355: the overlay Chatter doc that holds the text (a message that
    /// was typed in). The text is kept there only.
    pub chatter_doc_id: Option<String>,
    /// 0355: [`State`] as stored; NULL on older rows ([`state_of`]).
    pub state: Option<String>,
    /// 0355: the send's answer, as `k2 msg` printed it.
    pub attempts: Option<i64>,
    pub woke: Option<bool>,
    pub wake_ms: Option<i64>,
    pub target_session_id: Option<String>,
    pub reason: Option<String>,
    pub hint: Option<String>,
    /// Which delivery path typed it in (`active_terminal_id`, `argv_scan`,
    /// a wake …).
    pub branch: Option<String>,
    /// The recipient's screen showed it mid-turn when the text was written
    /// (`None`: not looked at).
    pub recipient_busy: Option<bool>,
    /// When the outcome was written (ms since the epoch).
    pub finished_at_ms: Option<i64>,
    /// A message to another server: the peer's pinned key's fingerprint.
    pub remote_peer: Option<String>,
    /// A message to another server: the envelope's id the peer dedupes on.
    pub remote_msg_uuid: Option<String>,
}

/// Where a delivery stands (0355). Stored as [`State::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Recorded, no outcome yet (or the daemon stopped mid-send).
    Pending,
    /// The text and Enter were written into a prompt that was idle.
    TypedIn,
    /// The text and Enter were written while the agent was mid-turn: its
    /// own CLI holds the message in its queue, where K2 can't see it land.
    TypedInBusy,
    /// Not typed in (`reason` and `hint` say why).
    Failed,
    /// To another server: it took the message.
    SentRemote,
    /// To another server: waiting in this server's outbox.
    QueuedRemote,
    /// To another server: it answered and declined it.
    DeclinedRemote,
    /// The agent pane holds it until the agent can take it (0.47.7's pane;
    /// named in 0355 so that release writes it without a migration).
    HeldInPane,
    /// The agent pane waits for the agent's turn to end before it hands
    /// the message over (0.47.7).
    WaitingInTurn,
    /// The agent took it (0.47.7's pane answers for it).
    Accepted,
    /// The agent refused it (0.47.7's pane answers for it).
    Refused,
    /// A permission prompt or a question is open in the agent's terminal:
    /// nothing was typed, and it goes in when that is answered
    /// ([`crate::msg_hold`]). `reason` says so in plain words.
    HeldAtPrompt,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Pending => "pending",
            State::TypedIn => "typed_in",
            State::TypedInBusy => "typed_in_busy",
            State::Failed => "failed",
            State::SentRemote => "sent_remote",
            State::QueuedRemote => "queued_remote",
            State::DeclinedRemote => "declined_remote",
            State::HeldInPane => "held_in_pane",
            State::WaitingInTurn => "waiting_in_turn",
            State::Accepted => "accepted",
            State::Refused => "refused",
            State::HeldAtPrompt => "held_at_prompt",
        }
    }

    /// What the state means, in one line, for people and agents.
    pub fn hint(self) -> &'static str {
        match self {
            State::Pending => "no outcome was recorded: the send is still running, or the daemon stopped during it",
            State::TypedIn => "typed in with Enter while the agent's prompt was idle",
            State::TypedInBusy => concat!("typed in with Enter while the agent was mid-turn: its own CLI queued it, and ", product_name!(), " can't see whether the agent read it"),
            State::Failed => "not typed in",
            State::SentRemote => "the other server took it",
            State::QueuedRemote => "waiting in this server's outbox for the other server",
            State::DeclinedRemote => "the other server declined it",
            State::HeldInPane => "held in the agent's pane",
            State::WaitingInTurn => "waiting for the agent's turn",
            State::Accepted => "accepted by the agent",
            State::Refused => "refused by the agent",
            State::HeldAtPrompt => crate::msg_hold::HELD_AT_PROMPT,
        }
    }
}

/// A row's state: the stored one, else (a row from before 0355) what its
/// `delivered` flag says, as `delivered` or `not_delivered`.
pub fn state_of(d: &Delivery) -> String {
    match d.state.as_deref() {
        Some(s) => s.to_string(),
        None if d.delivered => "delivered".into(),
        None => "not_delivered".into(),
    }
}

/// [`State`] for a stored state string (`None` for an older row's).
pub fn parse_state(s: &str) -> Option<State> {
    [
        State::Pending,
        State::TypedIn,
        State::TypedInBusy,
        State::Failed,
        State::SentRemote,
        State::QueuedRemote,
        State::DeclinedRemote,
        State::HeldInPane,
        State::WaitingInTurn,
        State::Accepted,
        State::Refused,
        State::HeldAtPrompt,
    ]
    .into_iter()
    .find(|st| st.as_str() == s)
}

/// The outcome of one send, written onto its row by [`finish`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub delivered: bool,
    pub state: Option<State>,
    pub attempts: Option<i64>,
    pub woke: bool,
    pub wake_ms: Option<i64>,
    pub target_session_id: Option<String>,
    pub reason: Option<String>,
    pub hint: Option<String>,
    pub branch: Option<String>,
    pub recipient_busy: Option<bool>,
    pub chatter_doc_id: Option<String>,
}

/// `m_` + 10 base62 characters (≈ 59 bits).
pub fn new_id() -> String {
    use argon2::password_hash::rand_core::{OsRng, RngCore};
    const A: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut body = String::with_capacity(12);
    body.push_str("m_");
    let mut scratch = [0u8; 32];
    while body.len() < 12 {
        OsRng.fill_bytes(&mut scratch);
        for &b in scratch.iter() {
            // Reject ≥ 248 (= 62·4) so the mapping is unbiased.
            if b < 248 && body.len() < 12 {
                body.push(A[(b % 62) as usize] as char);
            }
        }
    }
    body
}

/// Is `s` shaped like a delivery id?
pub fn is_delivery_id(s: &str) -> bool {
    let s = s.trim();
    s.len() == 12 && s.starts_with("m_") && s[2..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// The text one delivery's hash is taken over: line breaks as `\n` (`\r\n`
/// and a lone `\r` count as one), trailing whitespace and breaks dropped. A
/// file that holds the message (an editor adds a last newline) hashes the
/// same as the message sent.
pub fn normalize_body(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").trim_end().to_string()
}

/// Lowercase hex SHA-256 of [`normalize_body`]`(text)`.
pub fn body_sha256(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(normalize_body(text).as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Is `s` a lowercase hex SHA-256?
pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn record(conn: &Connection, d: &Delivery) -> Result<(), String> {
    conn.execute(
        "INSERT INTO msg_deliveries (id, sender_workspace_id, sender_label, via, actor, on_behalf_of, \
         target_workspace_id, target, delivered, at, body_sha256, badge, postal_msg_id, sender_address, \
         sender_fingerprint, landed, summary, chatter_doc_id, state, attempts, woke, wake_ms, \
         target_session_id, reason, hint, branch, recipient_busy, finished_at_ms, remote_peer, remote_msg_uuid) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, \
         ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)",
        params![
            d.id,
            d.sender_workspace_id,
            d.sender_label,
            d.via,
            d.actor,
            d.on_behalf_of,
            d.target_workspace_id,
            d.target,
            d.delivered as i64,
            if d.at > 0 { d.at } else { now_secs() },
            d.body_sha256,
            d.badge,
            d.postal_msg_id,
            d.sender_address,
            d.sender_fingerprint,
            d.landed,
            d.summary,
            d.chatter_doc_id,
            d.state,
            d.attempts,
            d.woke.map(|b| b as i64),
            d.wake_ms,
            d.target_session_id,
            d.reason,
            d.hint,
            d.branch,
            d.recipient_busy.map(|b| b as i64),
            d.finished_at_ms,
            d.remote_peer,
            d.remote_msg_uuid,
        ],
    )
    .map(|_| ())
    .map_err(|e| format!("msg_deliveries: {e}"))
}

pub fn mark_delivered(conn: &Connection, id: &str, delivered: bool) {
    let _ = conn.execute(
        "UPDATE msg_deliveries SET delivered = ?2 WHERE id = ?1",
        params![id, delivered as i64],
    );
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Write a send's outcome onto its row (0355): `delivered` as before, and
/// the state, attempts, wake, target session, error, delivery path, whether
/// the recipient was mid-turn and the Chatter doc that holds the text.
pub fn finish(conn: &Connection, id: &str, o: &Outcome) -> Result<(), String> {
    let state = o.state.unwrap_or(if o.delivered { State::TypedIn } else { State::Failed });
    conn.execute(
        "UPDATE msg_deliveries SET delivered = ?2, state = ?3, attempts = ?4, woke = ?5, wake_ms = ?6, \
         target_session_id = ?7, reason = ?8, hint = ?9, branch = ?10, recipient_busy = ?11, \
         chatter_doc_id = COALESCE(?12, chatter_doc_id), finished_at_ms = ?13 WHERE id = ?1",
        params![
            id,
            o.delivered as i64,
            state.as_str(),
            o.attempts,
            o.woke as i64,
            o.wake_ms,
            o.target_session_id,
            o.reason,
            o.hint,
            o.branch,
            o.recipient_busy.map(|b| b as i64),
            o.chatter_doc_id,
            now_ms(),
        ],
    )
    .map(|_| ())
    .map_err(|e| format!("msg_deliveries finish: {e}"))
}

/// A message held because a prompt is open on the agent's screen: its row
/// says held and why, with no outcome yet (`finished_at_ms` stays empty).
/// Runs in the caller's transaction, beside the write that keeps its text.
pub fn hold_at_prompt(conn: &Connection, id: &str, target_session_id: Option<&str>, reason: &str, attempts: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE msg_deliveries SET delivered = 0, state = ?2, reason = ?3, hint = NULL, \
         target_session_id = COALESCE(?4, target_session_id), attempts = COALESCE(?5, attempts), finished_at_ms = NULL \
         WHERE id = ?1",
        params![id, State::HeldAtPrompt.as_str(), reason, target_session_id, attempts],
    )?;
    Ok(())
}

/// The Chatter doc that holds a message's text, without touching its state
/// (a held message's is known only after the hold).
pub fn set_chatter_doc(conn: &Connection, id: &str, chatter_doc_id: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE msg_deliveries SET chatter_doc_id = ?2 WHERE id = ?1", params![id, chatter_doc_id])?;
    Ok(())
}

/// A held message that never reached the agent: `failed`, why, and where
/// it is now. In the caller's transaction, with the clearing of its text.
pub fn finish_held(conn: &Connection, id: &str, why: &str, landed: crate::msg_hold::Landed) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE msg_deliveries SET delivered = 0, state = ?2, reason = ?3, hint = NULL, finished_at_ms = ?4, \
         landed = CASE WHEN ?5 = 1 THEN ?6 ELSE landed END WHERE id = ?1",
        params![
            id,
            State::Failed.as_str(),
            landed.reason(why),
            now_ms(),
            (landed == crate::msg_hold::Landed::Inbox) as i64,
            crate::msg_hold::LANDED_IN_INBOX,
        ],
    )?;
    Ok(())
}

/// Boot: a row that says held at a prompt while no text is kept for it has
/// nobody left to finish it; its outcome is that it failed. A Postal
/// message's text is kept in its stored file, not the journal: while that
/// file is there its row is left as it is. Returns how many failed.
pub fn fail_held_without_text(conn: &Connection) -> rusqlite::Result<usize> {
    let held: Vec<(String, String)> = conn
        .prepare("SELECT id, via FROM msg_deliveries WHERE state = ?1 AND id NOT IN (SELECT id FROM delivery_journal)")?
        .query_map(params![State::HeldAtPrompt.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut failed = 0;
    for (id, via) in held {
        if via == "postal" && crate::postal::files::has_inbound(&id) {
            continue;
        }
        failed += conn.execute(
            "UPDATE msg_deliveries SET state = ?1, reason = ?2, finished_at_ms = ?3 WHERE id = ?4",
            params![
                State::Failed.as_str(),
                concat!(product_name!(), " restarted before the prompt was answered; send it again if it still matters"),
                now_ms(),
                id,
            ],
        )?;
    }
    Ok(failed)
}

/// Did this message end in the recipient's inbox instead of the terminal?
pub fn in_inbox(d: &Delivery) -> bool {
    d.landed.as_deref() == Some(crate::msg_hold::LANDED_IN_INBOX)
}

/// Is this message still held, with no outcome yet?
pub fn is_held(d: &Delivery) -> bool {
    !d.delivered
        && matches!(
            d.state.as_deref().and_then(parse_state),
            Some(State::HeldAtPrompt | State::HeldInPane | State::WaitingInTurn)
        )
}

/// The reason of a [`State::Refused`] row whose message still waits: the
/// agent's raw CLI is open, so the pane handed it back.
pub const RAW_CLI_OPEN: &str = "the raw CLI is open";

/// Must this message be left alone? Held ([`is_held`]), refused only
/// because the raw CLI is open ([`RAW_CLI_OPEN`]), or in a state this
/// version doesn't know: whoever wrote that state still has the message, so
/// nothing here types it, files it, expires it or lets its id go. A
/// delivered message, and a row with no state, are not.
pub fn is_held_or_unknown(d: &Delivery) -> bool {
    let Some(state) = d.state.as_deref().filter(|_| !d.delivered) else { return false };
    match parse_state(state) {
        Some(State::HeldAtPrompt | State::HeldInPane | State::WaitingInTurn) => true,
        Some(State::Refused) => d.reason.as_deref() == Some(RAW_CLI_OPEN),
        Some(_) => false,
        None => true,
    }
}

/// Which side of a workspace's messages [`list`] returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// Sent to it.
    In,
    /// Sent by it.
    Out,
    Both,
}

/// The other side [`list`] keeps to (`--with`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum With {
    /// A workspace on this server, by id.
    Workspace(String),
    /// An address outside this server (`agent::host`, a Postal address),
    /// matched without case.
    Address(String),
}

/// `k2 msg log`'s question about one workspace's messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogQuery {
    pub workspace_id: String,
    pub dir: Dir,
    pub with: Option<With>,
    /// Unix seconds: only rows at or after it.
    pub since: Option<i64>,
    pub limit: usize,
}

/// One workspace's messages, newest first (at most `q.limit`), and whether
/// older ones match too. A message a workspace sent to itself (one of its
/// own chats) is both in and out.
pub fn list(conn: &Connection, q: &LogQuery) -> Result<(Vec<Delivery>, bool), String> {
    let mut sql = format!("SELECT {COLS} FROM msg_deliveries WHERE ");
    sql.push_str(match q.dir {
        Dir::In => "target_workspace_id = ?1",
        Dir::Out => "sender_workspace_id = ?1",
        Dir::Both => "(target_workspace_id = ?1 OR sender_workspace_id = ?1)",
    });
    let with_value = match &q.with {
        None => String::new(),
        Some(With::Workspace(id)) => {
            sql.push_str(
                " AND ((sender_workspace_id = ?1 AND target_workspace_id = ?2) \
                 OR (target_workspace_id = ?1 AND sender_workspace_id = ?2))",
            );
            id.clone()
        }
        Some(With::Address(a)) => {
            sql.push_str(
                " AND ((sender_workspace_id = ?1 AND lower(target) = ?2) \
                 OR (target_workspace_id = ?1 AND lower(sender_address) = ?2))",
            );
            a.trim().to_lowercase()
        }
    };
    sql.push_str(" AND at >= ?3 ORDER BY at DESC, rowid DESC LIMIT ?4");
    let limit = q.limit.max(1);
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("msg_deliveries list: {e}"))?;
    let rows = stmt
        .query_map(
            params![q.workspace_id, with_value, q.since.unwrap_or(i64::MIN), (limit + 1) as i64],
            row,
        )
        .map_err(|e| format!("msg_deliveries list: {e}"))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("msg_deliveries list: {e}"))?);
    }
    let more = out.len() > limit;
    out.truncate(limit);
    Ok((out, more))
}

const COLS: &str = "id, sender_workspace_id, sender_label, via, actor, on_behalf_of, target_workspace_id, \
     target, delivered, at, body_sha256, badge, postal_msg_id, sender_address, sender_fingerprint, landed, \
     summary, chatter_doc_id, state, attempts, woke, wake_ms, target_session_id, reason, hint, branch, \
     recipient_busy, finished_at_ms, remote_peer, remote_msg_uuid";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Delivery> {
    Ok(Delivery {
        id: r.get(0)?,
        sender_workspace_id: r.get(1)?,
        sender_label: r.get(2)?,
        via: r.get(3)?,
        actor: r.get(4)?,
        on_behalf_of: r.get(5)?,
        target_workspace_id: r.get(6)?,
        target: r.get(7)?,
        delivered: r.get::<_, i64>(8)? != 0,
        at: r.get(9)?,
        body_sha256: r.get(10)?,
        badge: r.get(11)?,
        postal_msg_id: r.get(12)?,
        sender_address: r.get(13)?,
        sender_fingerprint: r.get(14)?,
        landed: r.get(15)?,
        summary: r.get(16)?,
        chatter_doc_id: r.get(17)?,
        state: r.get(18)?,
        attempts: r.get(19)?,
        woke: r.get::<_, Option<i64>>(20)?.map(|v| v != 0),
        wake_ms: r.get(21)?,
        target_session_id: r.get(22)?,
        reason: r.get(23)?,
        hint: r.get(24)?,
        branch: r.get(25)?,
        recipient_busy: r.get::<_, Option<i64>>(26)?.map(|v| v != 0),
        finished_at_ms: r.get(27)?,
        remote_peer: r.get(28)?,
        remote_msg_uuid: r.get(29)?,
    })
}

fn one(conn: &Connection, col: &str, value: &str) -> Option<Delivery> {
    conn.query_row(&format!("SELECT {COLS} FROM msg_deliveries WHERE {col} = ?1"), params![value.trim()], row)
        .optional()
        .ok()
        .flatten()
}

pub fn get(conn: &Connection, id: &str) -> Option<Delivery> {
    one(conn, "id", id)
}

/// The delivery a `p_` badge names.
pub fn by_badge(conn: &Connection, badge: &str) -> Option<Delivery> {
    one(conn, "badge", badge)
}

/// The delivery of a Postal message id, if K2 recorded one.
pub fn by_postal_msg_id(conn: &Connection, postal_msg_id: &str) -> Option<Delivery> {
    one(conn, "postal_msg_id", postal_msg_id)
}

/// Let a Postal message id be delivered again: its row (a try that never
/// reached the agent) keeps its record but no longer holds the id.
pub fn release_postal_msg_id(conn: &Connection, id: &str) {
    let _ = conn.execute("UPDATE msg_deliveries SET postal_msg_id = NULL WHERE id = ?1", params![id]);
}

/// What a text given to `k2 msg verify` says about a delivery's body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    /// One of the given hashes is the delivered body's.
    Match,
    /// None is: this is not the text K2 delivered under that code.
    Mismatch,
    /// The row predates 0310 and keeps no hash.
    Unknown,
    /// No text was given.
    NotChecked,
}

/// Compare `candidates` (lowercase hex SHA-256s of [`normalize_body`]) to
/// the row's hash.
pub fn content_of(d: &Delivery, candidates: &[String]) -> Content {
    match (&d.body_sha256, candidates.is_empty()) {
        (_, true) => Content::NotChecked,
        (None, false) => Content::Unknown,
        (Some(h), false) => {
            if candidates.iter().any(|c| c.eq_ignore_ascii_case(h)) {
                Content::Match
            } else {
                Content::Mismatch
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_shaped_and_distinct() {
        let a = new_id();
        let b = new_id();
        assert!(is_delivery_id(&a), "{a}");
        assert_ne!(a, b);
        assert!(!is_delivery_id("m_short"));
        assert!(!is_delivery_id("x_0123456789"));
        assert!(!is_delivery_id("m_01234567-9"));
    }

    #[test]
    fn the_body_hash_is_stable_across_line_ends_and_a_last_newline() {
        let a = body_sha256("one\ntwo");
        assert_eq!(a, body_sha256("one\r\ntwo\n"));
        assert_eq!(a, body_sha256("one\rtwo  \n\n"));
        assert_ne!(a, body_sha256("one\ntwo!"));
        assert_ne!(a, body_sha256(" one\ntwo"), "leading space is content");
        assert!(is_sha256_hex(&a));
        assert_eq!(body_sha256(""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    fn migrated_through(last: &str) -> Connection {
        let conn = Connection::open_in_memory().expect("memory db");
        crate::db::run_migrations_through(&conn, Some(last)).expect("migrate");
        conn
    }

    /// 0310 on a database from before it: every row stays, field for field,
    /// with no hash; new rows take postal and federation; a Postal message
    /// id and a badge each name one row.
    #[test]
    fn migration_0310_keeps_existing_rows_and_widens_via() {
        let conn = migrated_through("0307_home_chat_rows_apart");
        conn.execute(
            "INSERT INTO msg_deliveries (id, sender_workspace_id, sender_label, via, actor, on_behalf_of, \
             target_workspace_id, target, delivered, at) VALUES \
             ('m_OLD0000001', 'ws-a', 'a', 'passport', 'agent:a', NULL, 'ws-b', 'b', 1, 1700000000), \
             ('m_OLD0000002', NULL, 'rosita', 'owner', 'owner-token', 'app', 'ws-b', 'b', 0, 1700000001)",
            [],
        )
        .expect("0161 rows");
        assert!(
            conn.execute("INSERT INTO msg_deliveries (id, via, target) VALUES ('m_X', 'federation', 't')", []).is_err(),
            "before 0310 a federated sender has no via"
        );
        crate::db::run_migrations(&conn).expect("0310");
        let old = get(&conn, "m_OLD0000001").expect("kept");
        assert_eq!(
            old,
            Delivery {
                id: "m_OLD0000001".into(),
                sender_workspace_id: Some("ws-a".into()),
                sender_label: Some("a".into()),
                via: "passport".into(),
                actor: Some("agent:a".into()),
                target_workspace_id: Some("ws-b".into()),
                target: "b".into(),
                delivered: true,
                at: 1700000000,
                ..Default::default()
            }
        );
        let old2 = get(&conn, "m_OLD0000002").expect("kept");
        assert_eq!((old2.on_behalf_of.as_deref(), old2.delivered, old2.body_sha256.as_deref()), (Some("app"), false, None));
        assert_eq!(content_of(&old2, &[body_sha256("x")]), Content::Unknown);

        let mut fed = Delivery {
            id: new_id(),
            via: "federation".into(),
            target: "b".into(),
            sender_address: Some("sales::rosita.example".into()),
            sender_fingerprint: Some("fp".into()),
            body_sha256: Some(body_sha256("hello")),
            ..Default::default()
        };
        record(&conn, &fed).expect("federation via");
        let got = get(&conn, &fed.id).expect("row");
        assert_eq!(content_of(&got, &[body_sha256("hello\n")]), Content::Match);
        assert_eq!(content_of(&got, &[body_sha256("hello!")]), Content::Mismatch);
        assert_eq!(content_of(&got, &[]), Content::NotChecked);

        let p = Delivery {
            id: new_id(),
            via: "postal".into(),
            target: "b".into(),
            badge: Some("p_3f9a0c41d27be6058a1c".into()),
            postal_msg_id: Some("01JPOSTALMSG0000000000001".into()),
            ..Default::default()
        };
        record(&conn, &p).expect("postal via");
        assert_eq!(by_badge(&conn, "p_3f9a0c41d27be6058a1c").map(|d| d.id), Some(p.id.clone()));
        assert_eq!(by_postal_msg_id(&conn, "01JPOSTALMSG0000000000001").map(|d| d.id), Some(p.id.clone()));
        let again = Delivery { id: new_id(), ..p.clone() };
        assert!(record(&conn, &again).is_err(), "one row per Postal message id");
        release_postal_msg_id(&conn, &p.id);
        let again = Delivery { badge: None, ..again };
        record(&conn, &again).expect("a released id may be delivered again");
        fed.id = new_id();
        fed.via = "carrier-pigeon".into();
        assert!(record(&conn, &fed).is_err(), "via stays a closed set");
        fed.via = "owner".into();
        fed.body_sha256 = Some("short".into());
        assert!(record(&conn, &fed).is_err(), "a hash is 64 hex");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM msg_deliveries", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 5);
    }

    /// 0355 on a database from before it: old rows keep every value and
    /// read NULL in the new columns (their state is what `delivered` says);
    /// a new row takes its outcome; a state outside the set is refused.
    #[test]
    fn migration_0355_keeps_old_rows_and_finish_writes_the_outcome() {
        let conn = migrated_through("0354_folder_trust_parts");
        conn.execute(
            "INSERT INTO msg_deliveries (id, sender_workspace_id, sender_label, via, actor, target_workspace_id, \
             target, delivered, at) VALUES ('m_OLD0000003', 'ws-a', 'a', 'passport', 'agent:a', 'ws-b', 'b', 1, 1700000000)",
            [],
        )
        .expect("0354 row");
        crate::db::run_migrations(&conn).expect("0355");
        let old = get(&conn, "m_OLD0000003").expect("kept");
        assert_eq!((old.state.as_deref(), old.summary.as_deref(), old.attempts), (None, None, None));
        assert_eq!(state_of(&old), "delivered");
        assert_eq!((old.delivered, old.at, old.target_workspace_id.as_deref()), (true, 1700000000, Some("ws-b")));

        let id = new_id();
        record(
            &conn,
            &Delivery {
                id: id.clone(),
                sender_workspace_id: Some("ws-a".into()),
                via: "passport".into(),
                target_workspace_id: Some("ws-b".into()),
                target: "b".into(),
                summary: Some("Need a review".into()),
                state: Some(State::Pending.as_str().into()),
                ..Default::default()
            },
        )
        .expect("new row");
        assert_eq!(state_of(&get(&conn, &id).unwrap()), "pending");
        finish(
            &conn,
            &id,
            &Outcome {
                delivered: true,
                state: Some(State::TypedInBusy),
                attempts: Some(1),
                target_session_id: Some("sess-1".into()),
                branch: Some("active_terminal_id".into()),
                recipient_busy: Some(true),
                chatter_doc_id: Some("doc-1".into()),
                ..Default::default()
            },
        )
        .expect("finish");
        let d = get(&conn, &id).unwrap();
        assert_eq!(
            (d.delivered, d.state.as_deref(), d.attempts, d.woke, d.recipient_busy, d.chatter_doc_id.as_deref()),
            (true, Some("typed_in_busy"), Some(1), Some(false), Some(true), Some("doc-1"))
        );
        assert_eq!(d.target_session_id.as_deref(), Some("sess-1"));
        assert!(d.finished_at_ms.unwrap() > 0);
        // A failure with no state given is `failed`, and keeps its doc id.
        finish(&conn, &id, &Outcome { reason: Some("pty_died".into()), ..Default::default() }).expect("finish");
        let d = get(&conn, &id).unwrap();
        assert_eq!((d.state.as_deref(), d.reason.as_deref(), d.chatter_doc_id.as_deref()), (Some("failed"), Some("pty_died"), Some("doc-1")));
        assert!(
            conn.execute("UPDATE msg_deliveries SET state = 'lost' WHERE id = ?1", params![id]).is_err(),
            "state stays a closed set"
        );
    }

    /// 0355's state list also names the agent pane's hold states (written
    /// from 0.47.7): each one is stored and read back, parses to its
    /// [`State`] with its plain words, and a value outside the list is
    /// still refused.
    #[test]
    fn migration_0355_takes_the_agent_panes_hold_states_and_still_refuses_others() {
        let conn = Connection::open_in_memory().expect("memory db");
        crate::db::run_migrations(&conn).expect("migrate");
        let words = [
            ("held_in_pane", State::HeldInPane, "held in the agent's pane"),
            ("waiting_in_turn", State::WaitingInTurn, "waiting for the agent's turn"),
            ("accepted", State::Accepted, "accepted by the agent"),
            ("refused", State::Refused, "refused by the agent"),
            ("held_at_prompt", State::HeldAtPrompt, "waiting for a permission prompt to be answered"),
        ];
        for (value, state, hint) in words {
            let id = new_id();
            record(&conn, &Delivery { id: id.clone(), via: "passport".into(), target: "b".into(), ..Default::default() })
                .expect("row");
            conn.execute("UPDATE msg_deliveries SET state = ?1 WHERE id = ?2", params![value, id])
                .unwrap_or_else(|e| panic!("{value} is in 0355's list: {e}"));
            let d = get(&conn, &id).expect("row");
            assert_eq!(state_of(&d), value);
            assert_eq!(parse_state(value), Some(state));
            assert_eq!((state.as_str(), state.hint()), (value, hint));
            // finish() writes it as any other state.
            finish(&conn, &id, &Outcome { state: Some(state), ..Default::default() }).expect("finish");
            assert_eq!(get(&conn, &id).expect("row").state.as_deref(), Some(value));
        }
        let id = new_id();
        record(&conn, &Delivery { id: id.clone(), via: "passport".into(), target: "b".into(), ..Default::default() }).expect("row");
        for bad in ["held", "in_pane", "Accepted", "refused_by_agent", "delivered"] {
            assert!(
                conn.execute("UPDATE msg_deliveries SET state = ?1 WHERE id = ?2", params![bad, id]).is_err(),
                "{bad} is not in 0355's list"
            );
            assert_eq!(parse_state(bad), None, "{bad}");
        }
    }

    /// Every state: held ones and an unknown one are left alone, a refusal
    /// only when the raw CLI is open, and never a delivered row or one with
    /// no state.
    #[test]
    fn a_held_or_unknown_row_is_left_alone() {
        let row = |state: Option<&str>, reason: Option<&str>, delivered: bool| Delivery {
            state: state.map(str::to_string),
            reason: reason.map(str::to_string),
            delivered,
            ..Default::default()
        };
        let all = [
            State::Pending,
            State::TypedIn,
            State::TypedInBusy,
            State::Failed,
            State::SentRemote,
            State::QueuedRemote,
            State::DeclinedRemote,
            State::HeldInPane,
            State::WaitingInTurn,
            State::Accepted,
            State::Refused,
            State::HeldAtPrompt,
        ];
        for st in all {
            // Exhaustive: a new state has to be placed here.
            let (plain, raw_open) = match st {
                State::HeldAtPrompt | State::HeldInPane | State::WaitingInTurn => (true, true),
                State::Refused => (false, true),
                State::Pending
                | State::TypedIn
                | State::TypedInBusy
                | State::Failed
                | State::SentRemote
                | State::QueuedRemote
                | State::DeclinedRemote
                | State::Accepted => (false, false),
            };
            let s = Some(st.as_str());
            assert_eq!(is_held_or_unknown(&row(s, None, false)), plain, "{s:?}, no reason");
            assert_eq!(is_held_or_unknown(&row(s, Some("not now"), false)), plain, "{s:?}, another reason");
            assert_eq!(is_held_or_unknown(&row(s, Some("the raw CLI is open"), false)), raw_open, "{s:?}, the raw CLI is open");
            assert!(!is_held_or_unknown(&row(s, Some("the raw CLI is open"), true)), "{s:?}, delivered");
        }
        for unknown in ["failed_unsent", "landed", "some_later_state", ""] {
            assert!(is_held_or_unknown(&row(Some(unknown), None, false)), "{unknown:?}");
            assert!(!is_held_or_unknown(&row(Some(unknown), None, true)), "{unknown:?}, delivered");
        }
        assert!(!is_held_or_unknown(&row(None, None, false)) && !is_held_or_unknown(&row(None, None, true)), "no state");
    }

    /// `k2 msg log`'s rows: in, out, a message to itself, the other side
    /// (a workspace, or an address outside this server), since, newest
    /// first, and the limit.
    #[test]
    fn list_keeps_to_one_workspace_and_its_filters() {
        let conn = Connection::open_in_memory().expect("memory db");
        crate::db::run_migrations(&conn).expect("migrate");
        let row = |id: &str, from: Option<&str>, to: Option<&str>, target: &str, addr: Option<&str>, at: i64| Delivery {
            id: id.into(),
            sender_workspace_id: from.map(str::to_string),
            via: if from.is_some() { "passport".into() } else { "federation".into() },
            target_workspace_id: to.map(str::to_string),
            target: target.into(),
            sender_address: addr.map(str::to_string),
            at,
            ..Default::default()
        };
        for d in [
            row("m_A000000001", Some("me"), Some("ops"), "ops", None, 100),
            row("m_A000000002", Some("ops"), Some("me"), "me", None, 200),
            row("m_A000000003", None, Some("me"), "me", Some("Ada::Box.Example"), 300),
            row("m_A000000004", Some("me"), None, "ada::box.example", None, 400),
            row("m_A000000005", Some("other"), Some("ops"), "ops", None, 500),
            row("m_A000000006", Some("me"), Some("me"), "me/notes", None, 600),
        ] {
            record(&conn, &d).expect("row");
        }
        let q = |dir, with, since, limit| LogQuery { workspace_id: "me".into(), dir, with, since, limit };
        let ids = |q: LogQuery| -> (Vec<String>, bool) {
            let (rows, more) = list(&conn, &q).expect("list");
            (rows.into_iter().map(|d| d.id).collect(), more)
        };
        assert_eq!(
            ids(q(Dir::Both, None, None, 20)),
            (vec!["m_A000000006", "m_A000000004", "m_A000000003", "m_A000000002", "m_A000000001"].into_iter().map(String::from).collect(), false),
            "newest first, never another workspace's"
        );
        assert_eq!(ids(q(Dir::In, None, None, 20)).0, ["m_A000000006", "m_A000000003", "m_A000000002"]);
        assert_eq!(ids(q(Dir::Out, None, None, 20)).0, ["m_A000000006", "m_A000000004", "m_A000000001"]);
        assert_eq!(ids(q(Dir::Both, Some(With::Workspace("ops".into())), None, 20)).0, ["m_A000000002", "m_A000000001"]);
        assert_eq!(
            ids(q(Dir::Both, Some(With::Address("ada::box.example".into())), None, 20)).0,
            ["m_A000000004", "m_A000000003"],
            "both ways, without case"
        );
        assert_eq!(ids(q(Dir::In, Some(With::Address("ADA::box.example".into())), None, 20)).0, ["m_A000000003"]);
        assert_eq!(ids(q(Dir::Both, None, Some(300), 20)).0, ["m_A000000006", "m_A000000004", "m_A000000003"]);
        assert_eq!(ids(q(Dir::Both, None, None, 2)), (vec!["m_A000000006".to_string(), "m_A000000004".to_string()], true));
        let other = LogQuery { workspace_id: "nobody".into(), dir: Dir::Both, with: None, since: None, limit: 20 };
        assert_eq!(ids(other), (Vec::<String>::new(), false));
    }
}
