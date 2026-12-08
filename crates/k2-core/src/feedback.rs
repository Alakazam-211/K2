//! Tickets (wire/table name still `feedback*`) — durable agent→human
//! asks. Product UI/CLI label is **Tickets**; `k2 feedback` remains a
//! compatibility alias. Future product "feedback" (K2 itself) is a
//! separate channel.
//!
//! An agent that needs a person (a question, an approval, a heads-up)
//! files a `feedback` row instead of dying in an unwatched terminal
//! prompt. The item sits on the server's Tickets page until a human
//! answers or resolves it; a per-item comment thread
//! (`feedback_comments`) carries the discussion. The daemon's
//! `/cli/feedback/*` routes and the `k2 tickets` / `k2 feedback` CLI
//! verbs are thin wrappers over this module (daemon-first).
//!
//! Status pipeline: `waiting → answered → resolved`, plus `dismissed`,
//! `planned` (sorted out; fix scheduled), and `needs_discussion` (open
//! follow-up / discussion needed). `answer`
//! is denormalized onto the item so `k2 tickets ask --wait` reads one
//! row; the accepted answer ALSO lands in the thread as a comment.
//!
//! Assignees (`feedback_assignees`) are username **snapshots** (text,
//! not FK) so removed connect-users still show and still match
//! `push_devices.username` for targeted mobile push.
//!
//! Addressing: items are UUIDs, resolvable by a SHORT UNIQUE PREFIX
//! (see [`resolve_id_prefix`]) — ambiguity is an error carrying the
//! matching candidates so the CLI can print a did-you-mean hint.
//!
//! Files (0.46.6, prd-ticket-attachments-v1 TK1/TK2): every message in a
//! ticket (the seed comment that is the ask, a comment, an answer, the
//! settled outcome) may carry Thread attachments in
//! `feedback_comments.attachments_json` (migration 0232). The model, the
//! limits and the send-time checks are Thread's
//! ([`crate::overlay::attachments`]); the routes check and snapshot before
//! anything here is called, so this layer only stores what it is given.
//! A column that doesn't parse reads as no attachments, never as a failed
//! read (TA29).
//!
//! Thread store (0.46.17, ticket-thread-v1, migration 0322): a ticket's
//! messages are the Thread conversation `ticket:<id>`
//! ([`crate::overlay::ticket`]). Every read and write here goes through it
//! behind the same shapes ([`FeedbackComment`] is a Thread doc: its id, its
//! `from`, its body, its time, its files). A ticket filed before 0.46.17
//! reads its old `feedback_comments` rows until the background backfill
//! ([`crate::feedback_thread`]) moves it, or until its next message moves it
//! first. For 0.46.17 only, each new message is ALSO written to
//! `feedback_comments` under the same id (rollback safety; reads come from
//! the Thread; removed in 0.46.18). The list's counts live on the row (`comment_count`,
//! `file_count`), bumped with each message.

use rusqlite::params;

use crate::overlay::attachments::ThreadAttachment;

/// The valid `feedback.kind` values.
pub const KINDS: [&str; 3] = ["question", "approval", "fyi"];

/// The valid `feedback.status` values.
pub const STATUSES: [&str; 6] = [
    "waiting",
    "answered",
    "resolved",
    "dismissed",
    "planned",
    "needs_discussion",
];

/// One `feedback` row + its thread size. Serializes camelCase — the
/// wire shape the routes return (matches the CLI mockup's `--json`
/// contract: `id`, `title`, `kind`, `priority`, `status`, `answer`,
/// `sessionId`, …).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackItem {
    pub id: String,
    pub project_id: String,
    pub session_id: Option<String>,
    pub session_kind: Option<String>,
    pub agent_name: String,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    /// The structured choices, parsed back out of `options_json`
    /// (`None` when the ask carried no options).
    pub options: Option<Vec<String>>,
    pub priority: i64,
    pub status: String,
    pub answer: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub answered_at: Option<i64>,
    /// Thread size (message-count badge on the board card).
    pub comment_count: i64,
    /// Assigned server users (username snapshots). Empty = unassigned
    /// (push fans out to all devices). Sorted for stable wire order.
    pub assignees: Vec<String>,
    /// The ticket carries an HTML brief (`feedback_briefs`, 0126). List
    /// and show reads report this and the size, never the HTML (H17).
    pub has_brief: bool,
    /// Byte length of the stored (cleaned) brief; `None` without one.
    pub brief_bytes: Option<i64>,
    /// Files across the ticket's messages (0.46.6, TK21: the board card's
    /// paperclip). A count only; the files ride `show`.
    pub file_count: i64,
}

/// One `feedback_comments` row. camelCase for the same wire reason;
/// `created_at` also surfaces as the mockup's `at` alias route-side.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackComment {
    pub id: String,
    pub feedback_id: String,
    pub author: String,
    pub body: String,
    pub created_at: i64,
    /// Files on this message (0.46.6), as stored: workspace-relative
    /// pointers with their send-time snapshot. Views add live state per
    /// viewer route-side.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ThreadAttachment>,
}

/// The stored column for a message's files: `None` (SQL NULL) when there
/// are none.
fn attachments_column(atts: &[ThreadAttachment]) -> Result<Option<String>, String> {
    if atts.is_empty() {
        return Ok(None);
    }
    if atts.len() > crate::overlay::attachments::MAX_PER_MESSAGE {
        return Err(format!(
            "at most {} files per message",
            crate::overlay::attachments::MAX_PER_MESSAGE
        ));
    }
    serde_json::to_string(atts).map(Some).map_err(|e| format!("attachments serialize: {e}"))
}

/// Read the column leniently (TA29): NULL, empty or unreadable JSON is no
/// attachments (logged), never an error that would hide the ticket.
pub fn parse_attachments_column(comment_id: &str, raw: Option<&str>) -> Vec<ThreadAttachment> {
    let Some(raw) = raw.map(str::trim).filter(|r| !r.is_empty()) else {
        return Vec::new();
    };
    match serde_json::from_str::<Vec<ThreadAttachment>>(raw) {
        Ok(v) => v,
        Err(e) => {
            crate::log_debug!("[feedback] comment {comment_id}: unreadable attachments dropped ({e})");
            Vec::new()
        }
    }
}

/// Input for [`create`]. `project_id` must be an existing
/// `projects.id`; everything session-ish is optional — an ask filed
/// outside any known session MUST still succeed (PRD §4.2).
#[derive(Debug, Clone, Default)]
pub struct NewFeedback {
    pub project_id: String,
    pub session_id: Option<String>,
    pub session_kind: Option<String>,
    pub agent_name: String,
    /// `question` | `approval` | `fyi`; empty → `question`.
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub options: Option<Vec<String>>,
    /// 1 (urgent) … 5 (whenever); 0 → default 3.
    pub priority: i64,
}

/// Prefix-resolution failure: either nothing matched, or the prefix is
/// ambiguous — the CLI turns both into exit 4, the ambiguous arm
/// listing `candidates` in the hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefixError {
    NotFound,
    Ambiguous(Vec<String>),
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// File a new feedback item. Validates kind/priority/title, inserts the
/// row, and seeds the discussion thread with the ask itself (author =
/// the agent; body = the ask's body when present, else the title) so
/// the board card opens on a non-empty thread — matching the mockup's
/// `show` transcript.
///
/// Returns the full item (status `waiting`, `comment_count` 1).
pub fn create(new: NewFeedback) -> Result<FeedbackItem, String> {
    create_with_brief(new, None)
}

/// [`create`] plus an optional, already-cleaned HTML brief
/// ([`crate::feedback_brief::clean`] runs BEFORE this takes the shared
/// lock, H33c). The ticket row, its seed comment, and the brief are
/// written in ONE transaction (H8/H33a): a failed brief insert leaves
/// no ticket behind.
pub fn create_with_brief(
    new: NewFeedback,
    brief: Option<crate::feedback_brief::CleanBrief>,
) -> Result<FeedbackItem, String> {
    create_with_brief_and_files(new, brief, &[])
}

/// [`create_with_brief`] plus files on the opening message (0.46.6, TK2):
/// they ride the seed comment, inside the same transaction, so a failed
/// brief insert leaves neither the ticket nor its files.
pub fn create_with_brief_and_files(
    new: NewFeedback,
    brief: Option<crate::feedback_brief::CleanBrief>,
    seed_attachments: &[ThreadAttachment],
) -> Result<FeedbackItem, String> {
    // Checked like the old column (at most MAX_PER_MESSAGE files).
    attachments_column(seed_attachments)?;
    let title = new.title.trim().to_string();
    if title.is_empty() {
        return Err("title must not be empty".to_string());
    }
    let kind = if new.kind.is_empty() { "question".to_string() } else { new.kind.clone() };
    if !KINDS.contains(&kind.as_str()) {
        return Err(format!(
            "invalid kind '{kind}' — valid: question, approval, fyi"
        ));
    }
    let priority = if new.priority == 0 { 3 } else { new.priority };
    if !(1..=5).contains(&priority) {
        return Err("priority must be 1-5".to_string());
    }
    if new.project_id.trim().is_empty() {
        return Err("project_id must not be empty".to_string());
    }
    if new.agent_name.trim().is_empty() {
        return Err("agent_name must not be empty".to_string());
    }
    let body = new.body.as_deref().map(str::trim).filter(|b| !b.is_empty()).map(String::from);
    let options_json = match &new.options {
        Some(opts) if !opts.is_empty() => Some(
            serde_json::to_string(opts).map_err(|e| format!("options serialize: {e}"))?,
        ),
        _ => None,
    };

    let id = uuid::Uuid::new_v4().to_string();
    let now = now_secs();
    // The seed comment: the ask itself, in the agent's voice.
    let seed = match &body {
        Some(b) => format!("{title}\n{b}"),
        None => title.clone(),
    };
    let db = crate::db::shared();
    let conn = db.lock();
    // `unchecked_transaction`: the shared handle is a ReentrantMutex
    // guard (`&Connection`). Dropping `tx` without commit rolls back.
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("feedback transaction failed: {e}"))?;
    tx.execute(
        "INSERT INTO feedback (id, project_id, session_id, session_kind, agent_name, \
         kind, title, body, options_json, priority, status, answer, \
         created_at, updated_at, answered_at, comment_count, file_count, comments_in_thread) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'waiting', NULL, ?11, ?11, NULL, 1, ?12, 1)",
        params![
            id,
            new.project_id,
            new.session_id,
            new.session_kind,
            new.agent_name.trim(),
            kind,
            crate::redaction::redact(&title),
            crate::redaction::redact_opt(body.as_deref()),
            options_json,
            priority,
            now,
            seed_attachments.len() as i64,
        ],
    )
    .map_err(|e| format!("feedback insert failed: {e}"))?;
    if let Some(brief) = &brief {
        crate::feedback_brief::insert_with(&tx, &id, brief, now)?;
    }
    // The seed message goes last: the Thread write commits on its own, so
    // nothing after it may fail but the transaction's commit.
    let seed_msg = crate::overlay::ticket::TicketMessage {
        ticket_id: &id,
        project_id: &new.project_id,
        from: new.agent_name.trim(),
        author: None,
        body: &seed,
        attachments: seed_attachments.to_vec(),
    };
    let (seed_item, seed_links) = match crate::overlay::ticket::post(&tx, &seed_msg, None)? {
        crate::overlay::ThreadPost::Posted(item, links) => (item, links),
        crate::overlay::ThreadPost::Duplicate(_) => return Err("feedback seed: a keyless post found a client key".to_string()),
    };
    // 0.46.17 rollback copy; remove in 0.46.18 (`feedback_thread::dual_write`).
    crate::feedback_thread::dual_write(&tx, &id, &seed_item)?;
    tx.commit().map_err(|e| format!("feedback commit failed: {e}"))?;
    drop(conn);
    crate::feedback_thread::notify_posted(&seed_item, &seed_links);
    get_item(&id).ok_or_else(|| "feedback row vanished after insert".to_string())
}

/// Which statuses a list read returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListFilter {
    /// The default: open items (`waiting` + `answered` + `needs_discussion`).
    Open,
    /// Everything, including `resolved`, `dismissed`, and `planned`.
    All,
    /// Exactly one status (pre-validated against [`STATUSES`]).
    Status(String),
}

const ITEM_SELECT: &str = "SELECT f.id, f.project_id, f.session_id, f.session_kind, \
    f.agent_name, f.kind, f.title, f.body, f.options_json, f.priority, f.status, \
    f.answer, f.created_at, f.updated_at, f.answered_at, \
    f.comment_count, \
    (SELECT b.bytes FROM feedback_briefs b WHERE b.feedback_id = f.id), \
    f.file_count \
    FROM feedback f";

fn row_to_item(row: &rusqlite::Row) -> rusqlite::Result<FeedbackItem> {
    let options_json: Option<String> = row.get(8)?;
    let id: String = row.get(0)?;
    let brief_bytes: Option<i64> = row.get(16)?;
    Ok(FeedbackItem {
        id: id.clone(),
        project_id: row.get(1)?,
        session_id: row.get(2)?,
        session_kind: row.get(3)?,
        agent_name: row.get(4)?,
        kind: row.get(5)?,
        title: row.get(6)?,
        body: row.get(7)?,
        options: options_json.and_then(|j| serde_json::from_str::<Vec<String>>(&j).ok()),
        priority: row.get(9)?,
        status: row.get(10)?,
        answer: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        answered_at: row.get(14)?,
        comment_count: row.get(15)?,
        // Assignees loaded in a second query — row_to_item has no conn.
        // Callers that need them use [`attach_assignees`] / get_item.
        assignees: Vec::new(),
        has_brief: brief_bytes.is_some(),
        brief_bytes,
        file_count: row.get(17)?,
    })
}

/// Load assignee username snapshots for one ticket (sorted).
pub fn list_assignees(feedback_id: &str) -> Result<Vec<String>, String> {
    let db = crate::db::shared();
    let conn = db.lock();
    list_assignees_with(&conn, feedback_id)
}

/// [`list_assignees`] on a caller-supplied connection. Never opens
/// `db::shared()`, so it reads the caller's database and cannot
/// re-enter the shared lock.
pub fn list_assignees_with(
    conn: &rusqlite::Connection,
    feedback_id: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT username FROM feedback_assignees \
             WHERE feedback_id = ?1 ORDER BY username ASC",
        )
        .map_err(|e| format!("assignees list failed: {e}"))?;
    let rows = stmt
        .query_map(params![feedback_id], |row| row.get::<_, String>(0))
        .map_err(|e| format!("assignees list failed: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("assignees list failed: {e}"))
}

fn attach_assignees(item: &mut FeedbackItem) {
    item.assignees = list_assignees(&item.id).unwrap_or_default();
}

fn attach_assignees_all(items: &mut [FeedbackItem]) {
    for item in items {
        attach_assignees(item);
    }
}

/// Replace the assignee set for a ticket. Usernames are trimmed, empty
/// dropped, de-duplicated; stored as plain text snapshots (no FK) so a
/// later connect-user removal does not erase the assignment or break
/// push targeting against `push_devices.username`.
pub fn set_assignees(feedback_id: &str, usernames: &[String]) -> Result<FeedbackItem, String> {
    let id = feedback_id.trim();
    if id.is_empty() {
        return Err("feedback id must not be empty".to_string());
    }
    // Ensure the ticket exists first.
    if get_item(id).is_none() {
        return Err(format!("no feedback item with id {id}"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut clean: Vec<String> = Vec::new();
    for u in usernames {
        let t = u.trim();
        if t.is_empty() {
            continue;
        }
        if seen.insert(t.to_string()) {
            clean.push(t.to_string());
        }
    }
    let now = now_secs();
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "DELETE FROM feedback_assignees WHERE feedback_id = ?1",
        params![id],
    )
    .map_err(|e| format!("assignees clear failed: {e}"))?;
    for u in &clean {
        conn.execute(
            "INSERT INTO feedback_assignees (feedback_id, username, assigned_at) \
             VALUES (?1, ?2, ?3)",
            params![id, u, now],
        )
        .map_err(|e| format!("assignee insert failed: {e}"))?;
    }
    // Touch updated_at so list order / live refresh notice the change.
    conn.execute(
        "UPDATE feedback SET updated_at = ?2 WHERE id = ?1",
        params![id, now],
    )
    .map_err(|e| format!("feedback touch failed: {e}"))?;
    drop(conn);
    get_item(id).ok_or_else(|| "feedback row vanished after assign".to_string())
}

/// List a workspace's feedback items, newest first.
pub fn list_for_project(project_id: &str, filter: &ListFilter) -> Result<Vec<FeedbackItem>, String> {
    validate_filter(filter)?;
    let db = crate::db::shared();
    let conn = db.lock();
    let (where_clause, status_param): (&str, Option<&str>) = match filter {
        // Open: waiting on a human, needs discussion, or answered and not
        // closed. `planned` is closed-ish (scheduled) so it only shows with
        // --all or an explicit status filter.
        ListFilter::Open => (
            " WHERE f.project_id = ?1 AND f.status IN ('waiting','answered','needs_discussion')",
            None,
        ),
        ListFilter::All => (" WHERE f.project_id = ?1", None),
        ListFilter::Status(s) => (
            " WHERE f.project_id = ?1 AND f.status = ?2",
            Some(s.as_str()),
        ),
    };
    // rowid tiebreak: same-second filings list in reverse-insertion
    // order (uuid ordering is random).
    let sql = format!("{ITEM_SELECT}{where_clause} ORDER BY f.created_at DESC, f.rowid DESC");
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("prepare: {e}"))?;
    let rows = match status_param {
        Some(s) => stmt.query_map(params![project_id, s], row_to_item),
        None => stmt.query_map(params![project_id], row_to_item),
    }
    .map_err(|e| format!("query: {e}"))?;
    let mut items = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("row: {e}"))?;
    drop(stmt);
    drop(conn);
    attach_assignees_all(&mut items);
    Ok(items)
}

fn validate_filter(filter: &ListFilter) -> Result<(), String> {
    if let ListFilter::Status(s) = filter {
        if !STATUSES.contains(&s.as_str()) {
            return Err(format!(
                "invalid status '{s}' — valid: waiting, answered, resolved, dismissed, planned, needs_discussion"
            ));
        }
    }
    Ok(())
}

/// The audit sentinel project ids (`_orphan`, `_broadcast`) as a SQL
/// list for `NOT IN (…)`. They are real `projects` rows that no
/// workspace list shows, so a ticket filed against one is unlinked.
/// Built from [`crate::db::AUDIT_SENTINEL_IDS`], not literals.
fn sentinel_sql_list() -> String {
    crate::db::AUDIT_SENTINEL_IDS
        .iter()
        .map(|id| format!("'{}'", id.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",")
}

/// The statuses the Tickets badge counts: a ticket still waiting for an
/// answer and one marked Needs discussion. Same set as the board's
/// "Waiting on me" filter (`isWaitingOnSomeone`).
const BADGE_STATUSES_SQL: &str = "('waiting','needs_discussion')";

/// Host-wide Tickets badge count: tickets that are `waiting` or
/// `needs_discussion`. One query instead of N per-workspace `list` GETs
/// over a remote tunnel.
///
/// Counts only tickets whose workspace is still registered and is not an
/// audit sentinel: rows the Tickets page can open. A ticket from a
/// removed or re-added workspace is unlinked. It is listed by
/// [`list_host_with`] and never counted here. Answered, planned, resolved
/// and dismissed tickets never count.
pub fn count_waiting() -> Result<i64, String> {
    let db = crate::db::shared();
    let conn = db.lock();
    count_waiting_with(&conn)
}

/// [`count_waiting`] on a caller-supplied connection.
pub fn count_waiting_with(conn: &rusqlite::Connection) -> Result<i64, String> {
    let sql = format!(
        "SELECT COUNT(*) FROM feedback f JOIN projects p ON p.id = f.project_id \
         WHERE f.status IN {BADGE_STATUSES_SQL} AND p.id NOT IN ({})",
        sentinel_sql_list()
    );
    conn.query_row(&sql, [], |row| row.get(0))
        .map_err(|e| format!("count waiting: {e}"))
}

/// [`count_waiting`] scoped to one login: only tickets with an assignee
/// in `me` (the board's "Waiting on me" count). `me` are the assignee
/// names that mean the caller (the daemon's `my_assignee_names`).
/// Matching is case-insensitive and ignores surrounding spaces, like the
/// renderer's `isAssignedToMe`. An empty `me` counts nothing.
pub fn count_waiting_for(me: &[String]) -> Result<i64, String> {
    let db = crate::db::shared();
    let conn = db.lock();
    count_waiting_for_with(&conn, me)
}

/// [`count_waiting_for`] on a caller-supplied connection.
pub fn count_waiting_for_with(conn: &rusqlite::Connection, me: &[String]) -> Result<i64, String> {
    let me: std::collections::HashSet<String> = me
        .iter()
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    if me.is_empty() {
        return Ok(0);
    }
    // Compare in Rust, not SQL: SQLite's lower() folds ASCII only, and the
    // renderer lower-cases with full Unicode rules.
    let sql = format!(
        "SELECT f.id, a.username FROM feedback f \
         JOIN projects p ON p.id = f.project_id \
         JOIN feedback_assignees a ON a.feedback_id = f.id \
         WHERE f.status IN {BADGE_STATUSES_SQL} AND p.id NOT IN ({})",
        sentinel_sql_list()
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("count waiting for me: {e}"))?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(|e| format!("count waiting for me: {e}"))?;
    let mut mine = std::collections::HashSet::new();
    for row in rows {
        let (id, username) = row.map_err(|e| format!("count waiting for me: {e}"))?;
        if me.contains(&username.trim().to_lowercase()) {
            mine.insert(id);
        }
    }
    Ok(mine.len() as i64)
}

/// The daemon's own notices the Tickets badge counts (0.47.1, Kessel
/// Steward 12-07): tickets filed on an audit sentinel (`file_owner_notice`
/// and its siblings: disk, Apps, security) that are `waiting` or
/// `needs_discussion`. [`count_waiting_with`] and [`count_waiting_for_with`]
/// leave them out (no workspace owns them); the badge adds this number only
/// for a caller who may see them (the owner token, an Owner or Admin login).
///
/// `me = None`: every such notice (the host-wide badge). `me = Some(names)`:
/// [`notice_is_mine`]. Same matching rules as [`count_waiting_for_with`].
pub fn count_waiting_notices_with(conn: &rusqlite::Connection, me: Option<&[String]>) -> Result<i64, String> {
    let sql = format!(
        "SELECT f.id, a.username FROM feedback f \
         LEFT JOIN feedback_assignees a ON a.feedback_id = f.id \
         WHERE f.status IN {BADGE_STATUSES_SQL} AND f.project_id IN ({})",
        sentinel_sql_list()
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("count waiting notices: {e}"))?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))
        .map_err(|e| format!("count waiting notices: {e}"))?;
    // notice id → its assignees (none: one row with a NULL name)
    let mut notices: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for row in rows {
        let (id, username) = row.map_err(|e| format!("count waiting notices: {e}"))?;
        notices.entry(id).or_default().extend(username);
    }
    let n = match me {
        None => notices.len(),
        Some(me) => notices.values().filter(|assignees| notice_is_mine(assignees.as_slice(), me)).count(),
    };
    Ok(n as i64)
}

/// Whose a notice is, for "Waiting on me" (the board's `isNoticeMine`
/// says the same): it is assigned to one of `me`, or to nobody (a server
/// with no Owner login files them unassigned, for everyone who sees
/// notices), or `me` is the owner person (`me` holds the wire `owner`:
/// the owner token, or a login the owner linked). A notice is for the
/// server's owner, whichever Owner login it was assigned to.
pub fn notice_is_mine(assignees: &[String], me: &[String]) -> bool {
    let me: Vec<String> = me.iter().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).collect();
    me.iter().any(|n| n == crate::notify_prefs::OWNER)
        || assignees.is_empty()
        || assignees.iter().any(|a| me.contains(&a.trim().to_lowercase()))
}

/// [`count_waiting_notices_with`] on the shared database.
pub fn count_waiting_notices(me: Option<&[String]>) -> Result<i64, String> {
    let db = crate::db::shared();
    let conn = db.lock();
    count_waiting_notices_with(&conn, me)
}

/// One workspace's Tickets badge numbers (agent-unread-tickets-v1, 0.46.4):
/// `waiting` = its tickets that are `waiting` or `needs_discussion` (the
/// host badge's set, per workspace); `mine` = those of them with an
/// assignee in the caller's `me` names (the board's "Waiting on me").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProjectWaiting {
    pub waiting: i64,
    pub mine: i64,
}

/// [`count_waiting`] and [`count_waiting_for`] per workspace, in one read:
/// every registered, non-sentinel workspace with at least one ticket
/// waiting on someone, keyed by project id. The sum of `waiting` is
/// [`count_waiting_with`]; the sum of `mine` is [`count_waiting_for_with`]
/// for the same `me` (empty `me`: every `mine` is 0). Same matching rules.
pub fn count_waiting_by_project_with(
    conn: &rusqlite::Connection,
    me: &[String],
) -> Result<std::collections::BTreeMap<String, ProjectWaiting>, String> {
    let me: std::collections::HashSet<String> = me
        .iter()
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    let sql = format!(
        "SELECT f.id, f.project_id, a.username FROM feedback f \
         JOIN projects p ON p.id = f.project_id \
         LEFT JOIN feedback_assignees a ON a.feedback_id = f.id \
         WHERE f.status IN {BADGE_STATUSES_SQL} AND p.id NOT IN ({})",
        sentinel_sql_list()
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("count waiting by project: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?))
        })
        .map_err(|e| format!("count waiting by project: {e}"))?;
    // ticket id → (project, assigned to me)
    let mut tickets: std::collections::HashMap<String, (String, bool)> = std::collections::HashMap::new();
    for row in rows {
        let (id, project, username) = row.map_err(|e| format!("count waiting by project: {e}"))?;
        let assigned_to_me = username.is_some_and(|u| me.contains(&u.trim().to_lowercase()));
        let slot = tickets.entry(id).or_insert((project, false));
        slot.1 |= assigned_to_me;
    }
    let mut out: std::collections::BTreeMap<String, ProjectWaiting> = std::collections::BTreeMap::new();
    for (project, mine) in tickets.into_values() {
        let w = out.entry(project).or_default();
        w.waiting += 1;
        if mine {
            w.mine += 1;
        }
    }
    Ok(out)
}

/// One row of the host-wide list: the item plus where it lives. A ticket
/// is `linked` when its `project_id` is a registered workspace that is
/// not an audit sentinel. Otherwise `project_name` and `project_path`
/// are `None`: the row stores only the id, and no table keeps the old
/// path, so the agent name the ask was filed as is the only name left.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostFeedbackItem {
    #[serde(flatten)]
    pub item: FeedbackItem,
    pub project_name: Option<String>,
    pub project_path: Option<String>,
    pub linked: bool,
    /// One of the daemon's own notices (filed on an audit sentinel for the
    /// Owner, and Admins): `linked` stays false (no workspace owns it, and
    /// older clients read it as unlinked), but the board shows it with the
    /// tickets waiting on the Owner and the badge counts it (0.47.1).
    pub notice: bool,
}

/// Every ticket on the host, newest first, under the same status filter
/// rules as [`list_for_project`]. `LEFT JOIN projects`, so a ticket whose
/// workspace was removed (or re-added under a new id) comes back with
/// `linked == false`. Assignees load on the SAME connection.
pub fn list_host_with(
    conn: &rusqlite::Connection,
    filter: &ListFilter,
) -> Result<Vec<HostFeedbackItem>, String> {
    validate_filter(filter)?;
    let (where_clause, status_param): (&str, Option<&str>) = match filter {
        ListFilter::Open => (
            " WHERE f.status IN ('waiting','answered','needs_discussion')",
            None,
        ),
        ListFilter::All => ("", None),
        ListFilter::Status(s) => (" WHERE f.status = ?1", Some(s.as_str())),
    };
    // Same first 18 columns as ITEM_SELECT, so row_to_item reads them.
    let sql = format!(
        "SELECT f.id, f.project_id, f.session_id, f.session_kind, \
         f.agent_name, f.kind, f.title, f.body, f.options_json, f.priority, f.status, \
         f.answer, f.created_at, f.updated_at, f.answered_at, \
         f.comment_count, \
         (SELECT b.bytes FROM feedback_briefs b WHERE b.feedback_id = f.id), \
         f.file_count, \
         p.name, p.path, \
         (p.id IS NOT NULL AND p.id NOT IN ({sentinels})), \
         (f.project_id IN ({sentinels})) \
         FROM feedback f LEFT JOIN projects p ON p.id = f.project_id\
         {where_clause} ORDER BY f.created_at DESC, f.rowid DESC",
        sentinels = sentinel_sql_list(),
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("prepare: {e}"))?;
    let map = |row: &rusqlite::Row| -> rusqlite::Result<HostFeedbackItem> {
        let item = row_to_item(row)?;
        let linked: bool = row.get(20)?;
        let notice: bool = row.get(21)?;
        let (project_name, project_path) = if linked {
            (row.get::<_, Option<String>>(18)?, row.get::<_, Option<String>>(19)?)
        } else {
            (None, None)
        };
        Ok(HostFeedbackItem { item, project_name, project_path, linked, notice })
    };
    let rows = match status_param {
        Some(s) => stmt.query_map(params![s], map),
        None => stmt.query_map([], map),
    }
    .map_err(|e| format!("query: {e}"))?;
    let mut items = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("row: {e}"))?;
    drop(stmt);
    for row in &mut items {
        row.item.assignees = list_assignees_with(conn, &row.item.id)?;
    }
    Ok(items)
}

/// True when one of `assignees` is one of `me` (the caller's assignee
/// names, the daemon's `my_assignee_names`). Trimmed and lower-cased on
/// both sides, compared in Rust like [`count_waiting_for_with`], so the
/// `list-all?me=1` rows and the `waiting-count?me=1` badge agree. An
/// empty `me` matches nothing.
pub fn assigned_to_any(assignees: &[String], me: &[String]) -> bool {
    let me: std::collections::HashSet<String> = me
        .iter()
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    !me.is_empty() && assignees.iter().any(|a| me.contains(&a.trim().to_lowercase()))
}

/// [`list_host_with`] on the shared database (the route wrapper).
pub fn list_host(filter: &ListFilter) -> Result<Vec<HostFeedbackItem>, String> {
    let db = crate::db::shared();
    let conn = db.lock();
    list_host_with(&conn, filter)
}

/// Fetch one item by FULL id. `None` when it doesn't exist.
pub fn get_item(id: &str) -> Option<FeedbackItem> {
    let db = crate::db::shared();
    let conn = db.lock();
    let sql = format!("{ITEM_SELECT} WHERE f.id = ?1");
    let mut item = conn.query_row(&sql, params![id], row_to_item).ok()?;
    drop(conn);
    attach_assignees(&mut item);
    Some(item)
}

/// Fetch one item + its full thread (chronological) by FULL id.
pub fn get_with_comments(id: &str) -> Option<(FeedbackItem, Vec<FeedbackComment>)> {
    let item = get_item(id)?;
    if crate::feedback_thread::in_thread(id) {
        return match crate::feedback_thread::read_comments(id) {
            Ok(comments) => Some((item, comments)),
            Err(e) => {
                crate::log_debug!("[feedback] {id}: Thread read failed: {e}");
                None
            }
        };
    }
    let db = crate::db::shared();
    let conn = db.lock();
    let mut stmt = conn
        .prepare(
            // rowid tiebreak: comments created within the same second
            // must render in INSERTION order (uuid ordering is random).
            "SELECT id, feedback_id, author, body, created_at, attachments_json FROM feedback_comments \
             WHERE feedback_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )
        .ok()?;
    let comments = stmt
        .query_map(params![id], |row| {
            let comment_id: String = row.get(0)?;
            // TA29: read as text whatever the column holds; a bad value
            // drops the files, never the ticket.
            let raw: Option<String> = row.get::<_, Option<String>>(5).unwrap_or(None);
            Ok(FeedbackComment {
                attachments: parse_attachments_column(&comment_id, raw.as_deref()),
                id: comment_id,
                feedback_id: row.get(1)?,
                author: row.get(2)?,
                body: row.get(3)?,
                created_at: row.get(4)?,
            })
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some((item, comments))
}

/// One message of a ticket by its id (0.46.6, the attachment door): only
/// when it belongs to ticket `feedback_id` (FULL id). Its files are read
/// leniently (TA29).
pub fn get_comment(feedback_id: &str, comment_id: &str) -> Option<FeedbackComment> {
    if crate::feedback_thread::in_thread(feedback_id) {
        return crate::feedback_thread::read_comment(feedback_id, comment_id);
    }
    let db = crate::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT id, feedback_id, author, body, created_at, attachments_json FROM feedback_comments \
         WHERE feedback_id = ?1 AND id = ?2",
        params![feedback_id, comment_id],
        |row| {
            let id: String = row.get(0)?;
            let raw: Option<String> = row.get::<_, Option<String>>(5).unwrap_or(None);
            Ok(FeedbackComment {
                attachments: parse_attachments_column(&id, raw.as_deref()),
                id,
                feedback_id: row.get(1)?,
                author: row.get(2)?,
                body: row.get(3)?,
                created_at: row.get(4)?,
            })
        },
    )
    .ok()
}

/// Resolve a (possibly short) id prefix to the FULL feedback id.
///
/// - Exactly one match → `Ok(full_id)`.
/// - Zero matches → `Err(PrefixError::NotFound)`.
/// - Two or more → `Err(PrefixError::Ambiguous(candidate_ids))` (up to
///   10, for the CLI's did-you-mean hint).
///
/// Resolution is GLOBAL (not workspace-scoped): ids are UUIDs, so
/// cross-workspace prefix collisions are as unlikely as same-workspace
/// ones, and `show <id>` must work from anywhere.
pub fn resolve_id_prefix(prefix: &str) -> Result<String, PrefixError> {
    let p = prefix.trim();
    if p.is_empty() {
        return Err(PrefixError::NotFound);
    }
    let db = crate::db::shared();
    let conn = db.lock();
    // Escape LIKE wildcards so a hostile prefix can't widen the match.
    let escaped = p.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let mut stmt = match conn.prepare(
        "SELECT id FROM feedback WHERE id LIKE ?1 ESCAPE '\\' ORDER BY created_at DESC LIMIT 11",
    ) {
        Ok(s) => s,
        Err(_) => return Err(PrefixError::NotFound),
    };
    let ids: Vec<String> = match stmt
        .query_map(params![format!("{escaped}%")], |row| row.get::<_, String>(0))
    {
        Ok(rows) => rows.filter_map(Result::ok).collect(),
        Err(_) => return Err(PrefixError::NotFound),
    };
    match ids.len() {
        0 => Err(PrefixError::NotFound),
        1 => Ok(ids.into_iter().next().expect("len checked")),
        _ => Err(PrefixError::Ambiguous(ids.into_iter().take(10).collect())),
    }
}

/// Append a comment to an item's thread and bump the item's
/// `updated_at`. `id` must be a FULL id (callers resolve prefixes
/// first). Comments do NOT change status — a comment on a `waiting`
/// item leaves it waiting (the answer flow is [`set_answer`]).
pub fn add_comment(id: &str, author: &str, body: &str) -> Result<FeedbackComment, String> {
    add_comment_with_files(id, author, body, &[])
}

/// [`add_comment`] with files (0.46.6, TK2/TK5): the files ride the same
/// message. The text may be empty only when files ride it. `author` is the
/// stored name; no credential stamp (K2's own notes, the agent CLI path).
pub fn add_comment_with_files(
    id: &str,
    author: &str,
    body: &str,
    attachments: &[ThreadAttachment],
) -> Result<FeedbackComment, String> {
    match add_comment_by(id, &CommentBy::named(author), body, attachments, None)? {
        CommentWrite::Stored(c, _) => Ok(c),
        CommentWrite::Duplicate(_) => Err("comment: a keyless post found a client key".to_string()),
    }
}

/// Who wrote a ticket message: the stored name (`show.comments[].author`)
/// and, when the route knows it from the credential, the Thread author
/// stamp (a person, an App guest, an agent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentBy {
    pub name: String,
    pub author: Option<crate::overlay::PostAuthor>,
}

impl CommentBy {
    /// A name with no credential stamp.
    pub fn named(name: &str) -> Self {
        Self { name: name.trim().to_string(), author: None }
    }
}

/// What [`add_comment_by`] did.
#[derive(Debug, Clone)]
pub enum CommentWrite {
    /// Stored as Thread item `seq` of `ticket:<id>`.
    Stored(FeedbackComment, i64),
    /// The send-once key was kept already: nothing was stored.
    Duplicate(crate::overlay::ClientIdHit),
}

/// Append a message to a ticket (FULL id): the next item of its Thread
/// conversation `ticket:<id>`, body redacted, the row's `updated_at`,
/// `comment_count` and `file_count` bumped. A ticket still on its old rows
/// moves to the Thread first. With `client` (a Thread post's send-once
/// key), a key already kept stores nothing. Comments do NOT change status.
pub fn add_comment_by(
    id: &str,
    by: &CommentBy,
    body: &str,
    attachments: &[ThreadAttachment],
    client: Option<&crate::overlay::ClientMsgKey>,
) -> Result<CommentWrite, String> {
    let author = by.name.trim();
    let body_t = body.trim();
    if author.is_empty() {
        return Err("author must not be empty".to_string());
    }
    if body_t.is_empty() && attachments.is_empty() {
        return Err("comment body must not be empty".to_string());
    }
    attachments_column(attachments)?;
    let db = crate::db::shared();
    let conn = db.lock();
    let Some((project_id, moved)) = crate::feedback_thread::ticket_row(&conn, id)? else {
        return Err(format!("no feedback item with id {id}"));
    };
    if !moved {
        crate::feedback_thread::move_ticket_with(&conn, id)?;
    }
    let msg = crate::overlay::ticket::TicketMessage {
        ticket_id: id,
        project_id: &project_id,
        from: author,
        author: by.author.clone(),
        body: body_t,
        attachments: attachments.to_vec(),
    };
    let (item, links) = match crate::overlay::ticket::post(&conn, &msg, client)? {
        crate::overlay::ThreadPost::Posted(item, links) => (item, links),
        crate::overlay::ThreadPost::Duplicate(hit) => return Ok(CommentWrite::Duplicate(hit)),
    };
    conn.execute(
        "UPDATE feedback SET updated_at = ?2, comment_count = comment_count + 1, file_count = file_count + ?3 WHERE id = ?1",
        params![id, item.doc.created_at, attachments.len() as i64],
    )
    .map_err(|e| format!("feedback touch failed: {e}"))?;
    // 0.46.17 rollback copy; remove in 0.46.18 (`feedback_thread::dual_write`).
    crate::feedback_thread::dual_write(&conn, id, &item)?;
    drop(conn);
    crate::feedback_thread::notify_posted(&item, &links);
    Ok(CommentWrite::Stored(
        FeedbackComment {
            id: item.id.clone(),
            feedback_id: id.to_string(),
            author: author.to_string(),
            body: body_t.to_string(),
            created_at: item.doc.created_at,
            attachments: attachments.to_vec(),
        },
        item.seq,
    ))
}

/// Accept an answer: append it to the thread as a comment (in the
/// answerer's voice), denormalize it onto the item (`answer` +
/// `answered_at`), and move status to `answered`. `id` must be a FULL
/// id. Answering again overwrites the accepted answer (last answer
/// wins) — the thread keeps every attempt.
///
/// Returns the updated item AND the thread comment the answer landed
/// as, so route callers can report both (the comment route's
/// first-human-comment-answers path surfaces the `commentId`).
///
/// This layer stores ONLY — the routes layer F3's best-effort
/// deliver-into-session injection (`deliver_live`) on top.
pub fn set_answer(
    id: &str,
    author: &str,
    answer: &str,
) -> Result<(FeedbackItem, FeedbackComment), String> {
    set_answer_with_files(id, author, answer, &[])
}

/// [`set_answer`] with files on the answer's thread entry (0.46.6, TK2).
/// The answer text stays required; the files ride its comment row (TA5:
/// no third write).
pub fn set_answer_with_files(
    id: &str,
    author: &str,
    answer: &str,
    attachments: &[ThreadAttachment],
) -> Result<(FeedbackItem, FeedbackComment), String> {
    set_answer_by(id, &CommentBy::named(author), answer, attachments)
}

/// [`set_answer_with_files`] with the credential's author stamp on the
/// answer's message.
pub fn set_answer_by(
    id: &str,
    by: &CommentBy,
    answer: &str,
    attachments: &[ThreadAttachment],
) -> Result<(FeedbackItem, FeedbackComment), String> {
    let answer_t = answer.trim();
    if answer_t.is_empty() {
        return Err("answer must not be empty".to_string());
    }
    let comment = match add_comment_by(id, by, answer_t, attachments, None)? {
        CommentWrite::Stored(c, _) => c,
        CommentWrite::Duplicate(_) => return Err("answer: a keyless post found a client key".to_string()),
    };
    let item = record_answer(id, answer_t)?;
    Ok((item, comment))
}

/// The answer half of [`set_answer_by`], for a door that stored the
/// message itself (a Thread post's option pick, with its send-once key):
/// `answer` + `answered_at` on the row, status `answered`.
pub fn record_answer(id: &str, answer: &str) -> Result<FeedbackItem, String> {
    let answer_t = answer.trim();
    if answer_t.is_empty() {
        return Err("answer must not be empty".to_string());
    }
    let now = now_secs();
    let db = crate::db::shared();
    let conn = db.lock();
    let updated = conn
        .execute(
            "UPDATE feedback SET answer = ?2, answered_at = ?3, status = 'answered', \
             updated_at = ?3 WHERE id = ?1",
            params![id, answer_t, now],
        )
        .map_err(|e| format!("answer update failed: {e}"))?;
    if updated == 0 {
        return Err(format!("no feedback item with id {id}"));
    }
    drop(conn);
    get_item(id).ok_or_else(|| "feedback row vanished after answer".to_string())
}

/// Set an item's status (validated against [`STATUSES`]). Used by
/// `resolve` (→ `resolved`), `dismiss` (→ `dismissed`), and reopen
/// (→ `waiting`); `answered` should go through [`set_answer`] so the
/// answer is recorded — the resolve ROUTE rejects a manual `answered`
/// for that reason (a null-answer `answered` would break `--wait`),
/// though this layer doesn't forbid it.
pub fn set_status(id: &str, status: &str) -> Result<FeedbackItem, String> {
    if !STATUSES.contains(&status) {
        return Err(format!(
            "invalid status '{status}' — valid: waiting, answered, resolved, dismissed, planned, needs_discussion"
        ));
    }
    let now = now_secs();
    let db = crate::db::shared();
    let conn = db.lock();
    let updated = conn
        .execute(
            "UPDATE feedback SET status = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, status, now],
        )
        .map_err(|e| format!("status update failed: {e}"))?;
    if updated == 0 {
        return Err(format!("no feedback item with id {id}"));
    }
    drop(conn);
    get_item(id).ok_or_else(|| "feedback row vanished after status update".to_string())
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests
// ──────────────────────────────────────────────────────────────────────
//
// `db::shared()` in tests is the PROCESS-GLOBAL in-memory DB shared by
// every test in the binary — each test uses its own unique project_id
// so rows never collide (same discipline as workspace_routes' tests).

#[cfg(test)]
mod tests {
    #[test]
    fn assigned_to_any_folds_case_and_spaces_and_empty_me_matches_nothing() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(assigned_to_any(&a(&[" Owner "]), &a(&["owner"])));
        assert!(assigned_to_any(&a(&["zoe", "TLBzoe"]), &a(&["tlbzoe "])));
        assert!(!assigned_to_any(&a(&["zoe"]), &a(&["zo"])), "no prefix match");
        assert!(!assigned_to_any(&a(&["owner"]), &[]), "empty me");
        assert!(!assigned_to_any(&a(&["owner"]), &a(&["  "])), "blank me");
        assert!(!assigned_to_any(&[], &a(&["owner"])), "unassigned");
    }

    use super::*;

    fn ask(project_id: &str, title: &str) -> FeedbackItem {
        create(NewFeedback {
            project_id: project_id.to_string(),
            agent_name: "scout".to_string(),
            title: title.to_string(),
            ..Default::default()
        })
        .expect("create feedback")
    }

    fn pid(label: &str) -> String {
        format!("fb-core-{label}-{}", uuid::Uuid::new_v4())
    }

    #[test]
    fn create_defaults_and_seed_comment() {
        let p = pid("create");
        let item = create(NewFeedback {
            project_id: p.clone(),
            agent_name: "scout".to_string(),
            title: "Deploy?".to_string(),
            body: Some("Context here.".to_string()),
            options: Some(vec!["Yes".into(), "No".into()]),
            priority: 1,
            kind: "approval".to_string(),
            session_id: Some("sess-1".to_string()),
            session_kind: Some("sandbox".to_string()),
            ..Default::default()
        })
        .expect("create");
        assert_eq!(item.status, "waiting");
        assert_eq!(item.kind, "approval");
        assert_eq!(item.priority, 1);
        assert_eq!(item.options.as_deref(), Some(&["Yes".to_string(), "No".to_string()][..]));
        assert_eq!(item.comment_count, 1, "thread seeded with the ask");
        let (_, comments) = get_with_comments(&item.id).expect("get");
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].author, "scout");
        assert!(comments[0].body.contains("Deploy?") && comments[0].body.contains("Context here."));

        // Defaults: kind question, priority 3.
        let d = ask(&p, "plain");
        assert_eq!(d.kind, "question");
        assert_eq!(d.priority, 3);
        assert!(d.options.is_none());
        assert!(d.session_id.is_none(), "null session must not fail the ask");
    }

    fn file(path: &str) -> ThreadAttachment {
        ThreadAttachment {
            kind: "file".into(),
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            size: 3,
            mime: "text/plain".into(),
            modified_at: 1,
            sha256: None,
            line: None,
            line_end: None,
            workspace: None,
        }
    }

    /// 0.46.6 (prd-ticket-attachments-v1 TK2): files ride the seed comment,
    /// a comment (text optional with files) and an answer, stored on their
    /// own row; the item counts them.
    #[test]
    fn files_ride_their_messages() {
        let p = pid("files");
        let item = create_with_brief_and_files(
            NewFeedback {
                project_id: p.clone(),
                agent_name: "scout".into(),
                title: "Which logo?".into(),
                ..Default::default()
            },
            None,
            &[file("out/a.png"), file("out/b.png")],
        )
        .expect("create with files");
        assert_eq!(item.file_count, 2);
        let c = add_comment_with_files(&item.id, "rosita", "", &[file("shot.png")]).expect("file-only comment");
        assert_eq!((c.body.as_str(), c.attachments.len()), ("", 1));
        assert!(add_comment_with_files(&item.id, "rosita", "  ", &[]).is_err(), "no text and no files");
        let (answered, ac) = set_answer_with_files(&item.id, "rosita", "B", &[file("why.md")]).expect("answer with files");
        assert_eq!(answered.status, "answered");
        assert_eq!(ac.attachments[0].path, "why.md");
        assert!(set_answer_with_files(&item.id, "rosita", " ", &[file("x.md")]).is_err(), "an answer needs its text");
        let eleven: Vec<_> = (0..11).map(|i| file(&format!("f{i}.md"))).collect();
        assert!(add_comment_with_files(&item.id, "rosita", "x", &eleven).is_err(), "at most 10 per message");

        let (item, comments) = get_with_comments(&item.id).expect("show");
        assert_eq!(item.file_count, 4);
        assert_eq!(comments.len(), 3);
        assert_eq!(comments[0].attachments, vec![file("out/a.png"), file("out/b.png")], "the seed carries the ask's files");
        assert_eq!(comments[1].attachments, vec![file("shot.png")]);
        assert_eq!(comments[2].attachments, vec![file("why.md")]);
        // A plain comment has none and doesn't serialize the key.
        let plain = add_comment(&item.id, "scout", "thanks").expect("plain");
        let v = serde_json::to_value(&plain).unwrap();
        assert!(v.get("attachments").is_none(), "{v}");
    }

    /// TK2: the seed's files are inside the create transaction: a failed
    /// brief insert leaves no ticket and no files.
    #[test]
    fn a_failed_brief_insert_leaves_no_ticket_and_no_files() {
        let p = pid("filesrollback");
        let brief = crate::feedback_brief::clean("<p>Pick one</p>").expect("brief");
        crate::feedback_brief::fail_next_insert_for_test();
        let r = create_with_brief_and_files(
            NewFeedback { project_id: p.clone(), agent_name: "scout".into(), title: "t".into(), ..Default::default() },
            Some(brief),
            &[file("out/a.png")],
        );
        assert!(r.is_err(), "the forced brief failure fails the create");
        let db = crate::db::shared();
        let conn = db.lock();
        let tickets: i64 = conn.query_row("SELECT COUNT(*) FROM feedback WHERE project_id = ?1", params![p], |r| r.get(0)).unwrap();
        // 0.46.17: the seed (and its files) is the Thread write after the
        // brief, so a failed brief leaves no ticket conversation either.
        let threads: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM overlay_conversations WHERE kind = 'ticket' AND project_id = ?1",
                params![p],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((tickets, threads), (0, 0));
    }

    /// TA29: a column that doesn't parse drops the files, never the ticket;
    /// old rows (NULL) read as none.
    #[test]
    fn unreadable_files_never_hide_the_ticket() {
        // A ticket from before 0.46.17 (its rows in feedback_comments, not
        // yet moved to its Thread): one row with no files, one corrupt.
        let p = pid("filescorrupt");
        let id = uuid::Uuid::new_v4().to_string();
        let (c1, c2) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        {
            let db = crate::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO feedback (id, project_id, agent_name, kind, title, priority, status, created_at, updated_at) \
                 VALUES (?1, ?2, 'agent-a', 'question', 'old', 3, 'waiting', 1, 1)",
                params![id, p],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO feedback_comments (id, feedback_id, author, body, created_at) VALUES (?1, ?2, 'agent-a', 'old', 1)",
                params![c1, id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO feedback_comments (id, feedback_id, author, body, created_at, attachments_json) \
                 VALUES (?1, ?2, 'alice', 'see', 2, '{not json')",
                params![c2, id],
            )
            .unwrap();
        }
        let (item, comments) = get_with_comments(&id).expect("the ticket still reads");
        assert_eq!(comments.len(), 2);
        assert!(comments.iter().all(|c| c.attachments.is_empty()), "NULL and corrupt both read as none");
        assert_eq!(item.file_count, 0, "a corrupt column counts nothing");
        assert!(list_for_project(&p, &ListFilter::All).is_ok(), "the list still reads");
        assert_eq!(parse_attachments_column("x", Some("[]")), Vec::<ThreadAttachment>::new());
        assert_eq!(parse_attachments_column("x", None), Vec::<ThreadAttachment>::new());
    }

    #[test]
    fn create_validation_fails_loudly() {
        let p = pid("valid");
        let base = || NewFeedback {
            project_id: p.clone(),
            agent_name: "scout".to_string(),
            title: "t".to_string(),
            ..Default::default()
        };
        assert!(create(NewFeedback { title: "  ".into(), ..base() }).is_err());
        assert!(create(NewFeedback { kind: "bug".into(), ..base() }).is_err());
        assert!(create(NewFeedback { priority: 9, ..base() }).is_err());
        assert!(create(NewFeedback { priority: -1, ..base() }).is_err());
        assert!(create(NewFeedback { agent_name: "".into(), ..base() }).is_err());
    }

    #[test]
    fn prefix_resolution_unique_ambiguous_notfound() {
        let p = pid("prefix");
        let a = ask(&p, "first");
        let _b = ask(&p, "second");

        // Full id resolves to itself; a UNIQUE short prefix resolves.
        assert_eq!(resolve_id_prefix(&a.id), Ok(a.id.clone()));
        // Find the shortest prefix of `a` unique across ALL rows in the
        // shared test DB — sibling tests insert feedback rows too, so
        // deriving the prefix only against `_b` (as this test originally
        // did) collided with other tests' ids and flaked as Ambiguous.
        let all_ids: Vec<String> = {
            let db = crate::db::shared();
            let conn = db.lock();
            let mut stmt = conn.prepare("SELECT id FROM feedback").expect("prep");
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .expect("query")
                .filter_map(Result::ok)
                .collect();
            ids
        };
        let uniq_len = (1..=a.id.len())
            .find(|&n| {
                all_ids
                    .iter()
                    .filter(|id| id.starts_with(&a.id[..n]))
                    .count()
                    == 1
            })
            .expect("the full id is unique");
        let uniq = &a.id[..uniq_len];
        assert_eq!(resolve_id_prefix(uniq), Ok(a.id.clone()));

        // Nothing matches → NotFound.
        assert_eq!(
            resolve_id_prefix("zzzz-not-a-real-prefix"),
            Err(PrefixError::NotFound)
        );
        assert_eq!(resolve_id_prefix("  "), Err(PrefixError::NotFound));

        // The empty-shared-prefix case: craft two rows whose ids share a
        // prefix by inserting directly (uuids rarely collide on the
        // first chars, so force it).
        let db = crate::db::shared();
        let conn = db.lock();
        for suffix in ["aaaa1", "aaaa2"] {
            conn.execute(
                "INSERT INTO feedback (id, project_id, agent_name, kind, title, priority, status, created_at, updated_at) \
                 VALUES (?1, ?2, 'scout', 'question', 't', 3, 'waiting', 0, 0)",
                params![format!("fbtest-{suffix}"), p],
            )
            .expect("insert");
        }
        drop(conn);
        match resolve_id_prefix("fbtest-aaaa") {
            Err(PrefixError::Ambiguous(c)) => {
                assert_eq!(c.len(), 2, "both candidates listed: {c:?}");
                assert!(c.iter().all(|id| id.starts_with("fbtest-aaaa")));
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        // LIKE wildcards must not widen matching.
        assert_eq!(resolve_id_prefix("%"), Err(PrefixError::NotFound));
        assert_eq!(resolve_id_prefix("fbtest_aaaa"), Err(PrefixError::NotFound));
    }

    #[test]
    fn status_transitions_and_answer_flow() {
        let p = pid("status");
        let item = ask(&p, "Which color?");
        assert_eq!(item.status, "waiting");
        assert!(item.answer.is_none());
        assert!(item.answered_at.is_none());

        // Comment does NOT change status.
        add_comment(&item.id, "owner", "looking...").expect("comment");
        let after = get_item(&item.id).expect("get");
        assert_eq!(after.status, "waiting");
        assert_eq!(after.comment_count, 2);
        assert!(after.updated_at >= item.updated_at);

        // Answer: comment + denormalized answer + answered_at + status.
        // The returned comment IS the thread entry the answer landed as.
        let (answered, answer_comment) = set_answer(&item.id, "owner", "navy").expect("answer");
        assert_eq!(answered.status, "answered");
        assert_eq!(answered.answer.as_deref(), Some("navy"));
        assert!(answered.answered_at.is_some());
        assert_eq!(answered.comment_count, 3, "answer lands in the thread too");
        assert_eq!(answer_comment.author, "owner");
        assert_eq!(answer_comment.body, "navy");
        let (_, comments) = get_with_comments(&item.id).expect("get");
        let last = comments.last().expect("has comments");
        assert_eq!(last.body, "navy");
        assert_eq!(last.id, answer_comment.id, "returned comment is the thread entry");

        // Resolve, dismiss, invalid.
        let resolved = set_status(&item.id, "resolved").expect("resolve");
        assert_eq!(resolved.status, "resolved");
        assert_eq!(resolved.answer.as_deref(), Some("navy"), "answer survives resolve");
        let dismissed = set_status(&item.id, "dismissed").expect("dismiss");
        assert_eq!(dismissed.status, "dismissed");
        assert!(set_status(&item.id, "closed").is_err(), "invalid status fails loudly");

        // Unknown ids fail loudly everywhere.
        assert!(add_comment("nope", "owner", "x").is_err());
        assert!(set_answer("nope", "owner", "x").is_err());
        assert!(set_status("nope", "resolved").is_err());
        // Empty comment/answer bodies are rejected.
        assert!(add_comment(&item.id, "owner", "  ").is_err());
        assert!(set_answer(&item.id, "owner", "").is_err());
    }

    #[test]
    fn list_filtering_default_hides_closed() {
        let p = pid("list");
        let w = ask(&p, "waiting one");
        let a = ask(&p, "answered one");
        set_answer(&a.id, "owner", "yes").expect("answer");
        let r = ask(&p, "resolved one");
        set_status(&r.id, "resolved").expect("resolve");
        let d = ask(&p, "dismissed one");
        set_status(&d.id, "dismissed").expect("dismiss");

        let open = list_for_project(&p, &ListFilter::Open).expect("open");
        let open_ids: Vec<&str> = open.iter().map(|i| i.id.as_str()).collect();
        assert!(open_ids.contains(&w.id.as_str()));
        assert!(open_ids.contains(&a.id.as_str()));
        assert!(!open_ids.contains(&r.id.as_str()), "default hides resolved");
        assert!(!open_ids.contains(&d.id.as_str()), "default hides dismissed");

        let all = list_for_project(&p, &ListFilter::All).expect("all");
        assert_eq!(all.len(), 4);
        // Newest first.
        let times: Vec<i64> = all.iter().map(|i| i.created_at).collect();
        let mut sorted = times.clone();
        sorted.sort_by(|x, y| y.cmp(x));
        assert_eq!(times, sorted, "list is newest-first");

        let just_resolved =
            list_for_project(&p, &ListFilter::Status("resolved".to_string())).expect("status");
        assert_eq!(just_resolved.len(), 1);
        assert_eq!(just_resolved[0].id, r.id);

        assert!(
            list_for_project(&p, &ListFilter::Status("bogus".to_string())).is_err(),
            "invalid status filter fails loudly"
        );

        // Other projects' items never leak in.
        let other = pid("list-other");
        ask(&other, "elsewhere");
        let still = list_for_project(&p, &ListFilter::All).expect("all");
        assert_eq!(still.len(), 4);
    }

    // ── Tickets badge orphans (prd-tickets-badge-orphans T1/T2) ─────────
    //
    // These run on `isolated_test_connection()` (a fresh migrated
    // `:memory:` per test), so they can assert EXACT counts — the
    // process-shared DB above cannot.

    fn insert_project(conn: &rusqlite::Connection, id: &str, name: &str, path: &str) {
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            params![id, name, path],
        )
        .expect("insert project");
    }

    fn insert_ticket(
        conn: &rusqlite::Connection,
        project_id: &str,
        status: &str,
        title: &str,
        created_at: i64,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO feedback (id, project_id, agent_name, kind, title, priority, \
             status, created_at, updated_at) \
             VALUES (?1, ?2, 'scout', 'question', ?3, 3, ?4, ?5, ?5)",
            params![id, project_id, title, status, created_at],
        )
        .expect("insert ticket");
        id
    }

    #[test]
    fn t1_count_waiting_ignores_tickets_from_removed_workspaces_and_sentinels() {
        let conn = crate::db::isolated_test_connection();
        let gone = format!("gone-{}", uuid::Uuid::new_v4());
        insert_project(&conn, "proj-p", "Alpha", "/tmp/tb-alpha");
        insert_ticket(&conn, "proj-p", "waiting", "on P", 100);
        insert_ticket(&conn, &gone, "waiting", "from a removed workspace", 101);
        insert_ticket(&conn, "_orphan", "waiting", "on the orphan sentinel", 102);
        insert_ticket(&conn, "_broadcast", "waiting", "on the broadcast sentinel", 103);
        // Non-waiting on P never counts.
        insert_ticket(&conn, "proj-p", "answered", "answered on P", 104);

        assert_eq!(count_waiting_with(&conn).expect("count"), 1);

        // Remove P's project row (what remove_workspace_db_only does):
        // its ticket is now unlinked and no longer counts.
        conn.execute("DELETE FROM projects WHERE id = 'proj-p'", [])
            .expect("delete project");
        assert_eq!(count_waiting_with(&conn).expect("count"), 0);
    }

    #[test]
    fn t1b_count_waiting_counts_needs_discussion_but_not_closed_or_answered() {
        let conn = crate::db::isolated_test_connection();
        insert_project(&conn, "proj-p", "Alpha", "/tmp/tb-alpha");
        insert_ticket(&conn, "proj-p", "waiting", "still waiting", 100);
        insert_ticket(&conn, "proj-p", "needs_discussion", "needs a talk", 101);
        for (i, status) in ["answered", "resolved", "dismissed", "planned"].iter().enumerate() {
            insert_ticket(&conn, "proj-p", status, "not waiting on anyone", 110 + i as i64);
        }
        // A needs_discussion ticket on a sentinel stays out.
        insert_ticket(&conn, "_orphan", "needs_discussion", "on the orphan sentinel", 120);

        assert_eq!(count_waiting_with(&conn).expect("count"), 2);
    }

    #[test]
    fn t1c_count_waiting_for_me_counts_only_my_open_tickets() {
        let conn = crate::db::isolated_test_connection();
        insert_project(&conn, "proj-p", "Alpha", "/tmp/tb-alpha");
        let assign = |id: &str, who: &str| {
            conn.execute(
                "INSERT INTO feedback_assignees (feedback_id, username, assigned_at) \
                 VALUES (?1, ?2, 1)",
                params![id, who],
            )
            .expect("assign");
        };
        let mine_waiting = insert_ticket(&conn, "proj-p", "waiting", "mine, waiting", 100);
        assign(&mine_waiting, "owner");
        let mine_talk = insert_ticket(&conn, "proj-p", "needs_discussion", "mine, talk", 101);
        // Display-name match is case-insensitive and ignores spaces.
        assign(&mine_talk, " Rosita ");
        // Assigned to me twice (owner + display name) still counts once.
        assign(&mine_talk, "owner");
        let mine_answered = insert_ticket(&conn, "proj-p", "answered", "mine, answered", 102);
        assign(&mine_answered, "owner");
        let mine_resolved = insert_ticket(&conn, "proj-p", "resolved", "mine, resolved", 103);
        assign(&mine_resolved, "owner");
        let alices = insert_ticket(&conn, "proj-p", "waiting", "alice's", 104);
        assign(&alices, "alice");
        insert_ticket(&conn, "proj-p", "needs_discussion", "unassigned", 105);

        let me = vec!["owner".to_string(), "rosita".to_string()];
        assert_eq!(count_waiting_for_with(&conn, &me).expect("count"), 2);
        assert_eq!(count_waiting_for_with(&conn, &["ALICE".to_string()]).expect("count"), 1);
        assert_eq!(count_waiting_for_with(&conn, &[]).expect("count"), 0);
        // Host-wide still counts every open ticket on a live workspace.
        assert_eq!(count_waiting_with(&conn).expect("count"), 4);
    }

    /// agent-unread-tickets-v1: the per-workspace counts add up to the host
    /// badge and the "me" badge, a ticket assigned to me twice counts once,
    /// and removed workspaces, sentinels and closed tickets stay out.
    #[test]
    fn t1d_count_waiting_by_project_splits_the_badges_per_workspace() {
        let conn = crate::db::isolated_test_connection();
        insert_project(&conn, "proj-a", "Alpha", "/tmp/tb-alpha");
        insert_project(&conn, "proj-b", "Beta", "/tmp/tb-beta");
        insert_project(&conn, "proj-c", "Gamma", "/tmp/tb-gamma");
        let assign = |id: &str, who: &str| {
            conn.execute(
                "INSERT INTO feedback_assignees (feedback_id, username, assigned_at) VALUES (?1, ?2, 1)",
                params![id, who],
            )
            .expect("assign");
        };
        let a1 = insert_ticket(&conn, "proj-a", "waiting", "a1", 100);
        assign(&a1, "owner");
        assign(&a1, "Rosita");
        let a2 = insert_ticket(&conn, "proj-a", "needs_discussion", "a2", 101);
        assign(&a2, "alice");
        insert_ticket(&conn, "proj-a", "answered", "a3 closed-ish", 102);
        insert_ticket(&conn, "proj-b", "waiting", "b1 unassigned", 103);
        insert_ticket(&conn, "proj-c", "resolved", "c1 closed", 104);
        insert_ticket(&conn, "_orphan", "waiting", "sentinel", 105);
        insert_ticket(&conn, "gone-workspace", "waiting", "removed", 106);

        let me = vec!["owner".to_string(), " rosita ".to_string()];
        let by = count_waiting_by_project_with(&conn, &me).expect("by project");
        assert_eq!(
            by.into_iter().collect::<Vec<_>>(),
            vec![
                ("proj-a".to_string(), ProjectWaiting { waiting: 2, mine: 1 }),
                ("proj-b".to_string(), ProjectWaiting { waiting: 1, mine: 0 }),
            ]
        );
        let all = count_waiting_by_project_with(&conn, &[]).expect("by project, no me");
        assert_eq!(all.values().map(|w| w.waiting).sum::<i64>(), count_waiting_with(&conn).expect("host"));
        assert_eq!(all.values().map(|w| w.mine).sum::<i64>(), 0, "{all:?}");
        let alice = count_waiting_by_project_with(&conn, &["ALICE".to_string()]).expect("alice");
        assert_eq!(alice.get("proj-a"), Some(&ProjectWaiting { waiting: 2, mine: 1 }));
        assert_eq!(
            alice.values().map(|w| w.mine).sum::<i64>(),
            count_waiting_for_with(&conn, &["ALICE".to_string()]).expect("alice host")
        );
    }

    /// 0.47.1 (Kessel Steward 12-07): the daemon's own notices on an audit
    /// sentinel were never counted. They count now, through their own
    /// number: host-wide every open one; for "me" the ones assigned to me
    /// plus unassigned ones. Closed and answered ones, tickets from removed
    /// workspaces and workspace tickets stay out of it.
    #[test]
    fn t1e_count_waiting_notices_counts_the_sentinel_notices() {
        let conn = crate::db::isolated_test_connection();
        insert_project(&conn, "proj-p", "Alpha", "/tmp/tb-alpha");
        let assign = |id: &str, who: &str| {
            conn.execute(
                "INSERT INTO feedback_assignees (feedback_id, username, assigned_at) VALUES (?1, ?2, 1)",
                params![id, who],
            )
            .expect("assign");
        };
        let mine = insert_ticket(&conn, "_orphan", "waiting", "phone turned a switch on", 100);
        assign(&mine, "alex");
        assign(&mine, "ana");
        let anas = insert_ticket(&conn, "_orphan", "needs_discussion", "Ana's only", 101);
        assign(&anas, "ana");
        insert_ticket(&conn, "_orphan", "waiting", "unassigned: no Owner login", 102);
        insert_ticket(&conn, "_broadcast", "waiting", "on the other sentinel", 103);
        for (i, status) in ["answered", "resolved", "dismissed", "planned"].iter().enumerate() {
            let id = insert_ticket(&conn, "_orphan", status, "closed notice", 110 + i as i64);
            assign(&id, "alex");
        }
        insert_ticket(&conn, "proj-p", "waiting", "a workspace ticket", 120);
        insert_ticket(&conn, "gone-workspace", "waiting", "removed", 121);

        assert_eq!(count_waiting_notices_with(&conn, None).expect("host"), 4);
        let me = vec![" Alex ".to_string()];
        assert_eq!(count_waiting_notices_with(&conn, Some(me.as_slice())).expect("me"), 3, "mine + the two unassigned");
        assert_eq!(count_waiting_notices_with(&conn, Some(&["ANA".to_string()][..])).expect("ana"), 4);
        assert_eq!(count_waiting_notices_with(&conn, Some(&["mo".to_string()][..])).expect("mo"), 2, "only the unassigned");
        // The owner person (names hold the wire `owner`): every notice,
        // whichever Owner login it was assigned to.
        let owner = vec!["owner".to_string(), "zoe".to_string()];
        assert_eq!(count_waiting_notices_with(&conn, Some(owner.as_slice())).expect("owner"), 4);
        assert!(notice_is_mine(&["olga".to_string()], &[" Owner ".to_string()]));
        assert!(notice_is_mine(&[], &["mo".to_string()]));
        assert!(notice_is_mine(&["OLGA ".to_string()], &["olga".to_string()]));
        assert!(!notice_is_mine(&["olga".to_string()], &["mo".to_string()]));
        assert!(!notice_is_mine(&["olga".to_string()], &[]));
        // The workspace counts are unchanged: notices ride their own number.
        assert_eq!(count_waiting_with(&conn).expect("host"), 1);
        assert_eq!(count_waiting_for_with(&conn, &me).expect("me"), 0);
    }

    /// The host list marks the daemon's notices (`notice`), apart from
    /// tickets whose workspace was removed; neither is `linked`.
    #[test]
    fn t2e_list_host_marks_notices_apart_from_removed_workspaces() {
        let conn = crate::db::isolated_test_connection();
        insert_project(&conn, "proj-p", "Alpha", "/tmp/tb-alpha");
        let on_p = insert_ticket(&conn, "proj-p", "waiting", "on P", 100);
        let notice = insert_ticket(&conn, "_orphan", "waiting", "a notice", 101);
        let gone = insert_ticket(&conn, "gone-workspace", "waiting", "removed", 102);
        let rows = list_host_with(&conn, &ListFilter::Open).expect("list");
        let flags = |id: &str| {
            let r = rows.iter().find(|r| r.item.id == id).unwrap_or_else(|| panic!("{id} not listed"));
            (r.linked, r.notice)
        };
        assert_eq!(flags(&on_p), (true, false));
        assert_eq!(flags(&notice), (false, true));
        assert_eq!(flags(&gone), (false, false));
        let wire = serde_json::to_value(rows.iter().find(|r| r.item.id == notice).expect("notice")).expect("json");
        assert_eq!((wire["linked"].as_bool(), wire["notice"].as_bool()), (Some(false), Some(true)), "{wire}");
    }

    #[test]
    fn t2_list_host_returns_unlinked_rows_with_null_workspace_and_same_db_assignees() {
        let conn = crate::db::isolated_test_connection();
        let gone = format!("gone-{}", uuid::Uuid::new_v4());
        insert_project(&conn, "proj-p", "Alpha", "/tmp/tb-alpha");
        let linked_id = insert_ticket(&conn, "proj-p", "waiting", "linked ask", 200);
        let orphan_id = insert_ticket(&conn, &gone, "waiting", "orphan ask", 201);
        let sentinel_id = insert_ticket(&conn, "_orphan", "needs_discussion", "sentinel ask", 202);
        let closed_id = insert_ticket(&conn, &gone, "dismissed", "old closed", 150);
        conn.execute(
            "INSERT INTO feedback_assignees (feedback_id, username, assigned_at) \
             VALUES (?1, 'alice', 1)",
            params![orphan_id],
        )
        .expect("assign alice");

        let open = list_host_with(&conn, &ListFilter::Open).expect("list open");
        let ids: Vec<&str> = open.iter().map(|r| r.item.id.as_str()).collect();
        // Newest first; the dismissed row is not Open.
        assert_eq!(ids, vec![sentinel_id.as_str(), orphan_id.as_str(), linked_id.as_str()]);

        let linked = &open[2];
        assert!(linked.linked);
        assert_eq!(linked.project_name.as_deref(), Some("Alpha"));
        assert_eq!(linked.project_path.as_deref(), Some("/tmp/tb-alpha"));
        assert!(linked.item.assignees.is_empty());

        let orphan = &open[1];
        assert!(!orphan.linked);
        assert_eq!(orphan.project_name, None);
        assert_eq!(orphan.project_path, None);
        assert_eq!(orphan.item.title, "orphan ask");
        assert_eq!(orphan.item.agent_name, "scout");
        assert_eq!(orphan.item.created_at, 201);
        // Assignees came from THIS connection, not db::shared().
        assert_eq!(orphan.item.assignees, vec!["alice".to_string()]);

        let sentinel = &open[0];
        assert!(!sentinel.linked, "a sentinel project row is unlinked");
        assert_eq!(sentinel.project_name, None);
        assert_eq!(sentinel.project_path, None);

        // Wire shape: flattened camelCase item + projectName/projectPath/linked.
        let wire = serde_json::to_value(orphan).expect("serialize");
        assert_eq!(wire["id"], serde_json::json!(orphan_id));
        assert_eq!(wire["projectName"], serde_json::Value::Null);
        assert_eq!(wire["projectPath"], serde_json::Value::Null);
        assert_eq!(wire["linked"], serde_json::json!(false));
        assert_eq!(wire["agentName"], serde_json::json!("scout"));
        assert_eq!(wire["assignees"], serde_json::json!(["alice"]));

        let all = list_host_with(&conn, &ListFilter::All).expect("list all");
        assert_eq!(all.len(), 4);
        assert_eq!(all[3].item.id, closed_id);

        let waiting = |conn: &rusqlite::Connection| -> Vec<String> {
            list_host_with(conn, &ListFilter::Status("waiting".to_string()))
                .expect("list waiting")
                .into_iter()
                .map(|r| r.item.id)
                .collect()
        };
        assert_eq!(waiting(&conn), vec![orphan_id.clone(), linked_id.clone()]);

        // Resolving the orphan by id (what POST /cli/feedback/resolve does)
        // drops it from the waiting filter.
        conn.execute(
            "UPDATE feedback SET status = 'resolved' WHERE id = ?1",
            params![orphan_id],
        )
        .expect("resolve orphan");
        assert_eq!(waiting(&conn), vec![linked_id.clone()]);

        assert!(
            list_host_with(&conn, &ListFilter::Status("bogus".to_string())).is_err(),
            "invalid status filter fails loudly"
        );
    }
}
