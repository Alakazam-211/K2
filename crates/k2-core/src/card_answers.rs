//! The card answer record (prd-permission-card-tiers-v1 §7): one
//! append-only, hash-chained row per card event, stable contract
//! `k2.cards.answers` schema 1 (K5 Compliance's collector `cards.answers@1`).
//!
//! **The only writer.** Daemon code never writes SQL against
//! `card_answers` (migration 0339); it calls [`append`] (or
//! [`append_logged`], which never fails the caller) after the decision and
//! its apply.
//!
//! **Tamper-evidence (§7.2).**
//! 1. A hash chain: `hash = sha256(prev_hash || canonical(row))`, the first
//!    row's `prev_hash` 64 zeros, `canonical` the JSON array of every column
//!    but `seq`, `prev_hash` and `hash`, in [`COLUMNS`] order. Appends run in
//!    one `BEGIN IMMEDIATE`.
//! 2. No edits: two triggers raise on any `UPDATE` or `DELETE`.
//! 3. Anchors outside the database: after **every** append the head
//!    `"<seq>:<hash>"` is written into the vault's MAC'd audit chain through
//!    the daemon's [`AnchorSink`], plus an `auth-audit.jsonl` line. While
//!    the vault is locked or off the anchor waits (the next append anchors
//!    the newer head) and [`ChainCheck::unanchored_rows`] counts what isn't
//!    covered yet.
//! 4. [`verify`] walks the chain within a budget, resumable, and checks every
//!    vault anchor against the row at its `seq`; a table cut below the last
//!    anchor is `truncated`.
//!
//! **Honest limit.** The record is tamper-evident up to the last vault
//! anchor; later rows are self-reported. Anything running as the server's
//! user can change the record (its database and the vault's files are that
//! user's): the chain and the anchors make a change detectable by a check,
//! never impossible.
//!
//! **Never stored:** message bodies, card text, the agent's why, notes,
//! secrets, payload bytes, signature records, device names, IPs, App users'
//! names (their principal id only), free-text answers (no hash either).

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::RwLock;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value as J;
use sha2::{Digest, Sha256};

/// The contract's schema number on every row written now.
pub const SCHEMA: i64 = 1;

/// `prev_hash` of the first row.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// The vault audit action an anchor is written as.
pub const ANCHOR_ACTION: &str = "card_answers_anchor";

/// The record's value for "the product itself" (`approver_kind`,
/// `approver_id`, `asked_by_kind`, `card_origin` on a card K2 raised or
/// closed), and the Access Audit actor of the record's own lines. It is the
/// Thread's own author name for the product (`overlay::doc::AUTHOR_K2`),
/// a wire value every brand keeps: collectors match on it.
pub const SELF: &str = crate::overlay::doc::AUTHOR_K2;

/// The `auth-audit.jsonl` events.
pub const AUDIT_ANCHOR: &str = "card-answers-anchor";
pub const AUDIT_WRITE_FAILED: &str = "card-answers-write-failed";

/// Every column, in contract order, with its SQLite type and whether it may
/// be NULL (§7.3; `session_minted_by` added for K5, additive). The schema
/// contract test pins this against the table and a golden row hash.
pub const COLUMNS: &[(&str, &str, bool)] = &[
    ("seq", "INTEGER", false),
    ("schema", "INTEGER", false),
    ("row_id", "TEXT", false),
    ("event", "TEXT", false),
    ("at", "INTEGER", false),
    ("tier", "TEXT", false),
    ("kind", "TEXT", false),
    ("action", "TEXT", true),
    ("card_id", "TEXT", true),
    ("request_id", "TEXT", true),
    ("batch_id", "TEXT", true),
    ("conversation_id", "TEXT", true),
    ("asked_by_kind", "TEXT", false),
    ("asked_by_workspace_id", "TEXT", true),
    ("asked_by_session_id", "TEXT", true),
    ("on_behalf_of", "TEXT", true),
    ("on_behalf_of_source", "TEXT", false),
    ("target_workspace_id", "TEXT", true),
    ("asked_for_kind", "TEXT", true),
    ("asked_for_id", "TEXT", true),
    ("approver_kind", "TEXT", false),
    ("approver_id", "TEXT", false),
    ("approver_name", "TEXT", true),
    ("approver_role", "TEXT", true),
    ("auth_method", "TEXT", false),
    ("proof", "TEXT", false),
    ("key_id", "TEXT", true),
    ("alg", "TEXT", true),
    ("surface", "TEXT", false),
    ("surface_source", "TEXT", false),
    ("place", "TEXT", false),
    ("ingress", "TEXT", true),
    ("decision", "TEXT", false),
    ("answer_index", "INTEGER", true),
    ("answer_sha256", "TEXT", true),
    ("shown_sha256", "TEXT", false),
    ("shown_confirmed", "INTEGER", false),
    ("params_sha256", "TEXT", true),
    ("scope_kind", "TEXT", false),
    ("scope_ref", "TEXT", true),
    ("grant", "TEXT", false),
    ("expires_at", "INTEGER", true),
    ("outcome", "TEXT", false),
    ("revokes_row_id", "TEXT", true),
    ("revoked_at", "INTEGER", true),
    ("revoked_by", "TEXT", true),
    ("revoke_via", "TEXT", true),
    ("client_version", "TEXT", true),
    ("session_minted_by", "TEXT", true),
    ("card_origin", "TEXT", true),
    ("prev_hash", "TEXT", false),
    ("hash", "TEXT", false),
];

/// Enum values (documented; collectors treat an unknown value as unknown).
pub mod event {
    pub const ANSWERED: &str = "answered";
    pub const REVOKED: &str = "revoked";
    pub const CLOSED: &str = "closed";
    /// A person turned a card-backed switch on directly (no card).
    pub const SET_DIRECTLY: &str = "set_directly";
    /// An answer to a sample card (`k2 thread card-sample`): nothing applied.
    pub const SAMPLE: &str = "sample";
}

/// One row as written: every column but `seq`, `schema`, `row_id`,
/// `prev_hash` and `hash` (the store fills those).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NewRow {
    pub event: String,
    pub at: i64,
    pub tier: String,
    pub kind: String,
    pub action: Option<String>,
    pub card_id: Option<String>,
    pub request_id: Option<String>,
    pub batch_id: Option<String>,
    pub conversation_id: Option<String>,
    pub asked_by_kind: String,
    pub asked_by_workspace_id: Option<String>,
    pub asked_by_session_id: Option<String>,
    pub on_behalf_of: Option<String>,
    pub on_behalf_of_source: String,
    pub target_workspace_id: Option<String>,
    pub asked_for_kind: Option<String>,
    pub asked_for_id: Option<String>,
    pub approver_kind: String,
    pub approver_id: String,
    pub approver_name: Option<String>,
    pub approver_role: Option<String>,
    pub auth_method: String,
    pub proof: String,
    pub key_id: Option<String>,
    pub alg: Option<String>,
    pub surface: String,
    pub surface_source: String,
    pub place: String,
    pub ingress: Option<String>,
    pub decision: String,
    pub answer_index: Option<i64>,
    pub answer_sha256: Option<String>,
    pub shown_sha256: String,
    pub shown_confirmed: i64,
    pub params_sha256: Option<String>,
    pub scope_kind: String,
    pub scope_ref: Option<String>,
    pub grant: String,
    pub expires_at: Option<i64>,
    pub outcome: String,
    pub revokes_row_id: Option<String>,
    pub revoked_at: Option<i64>,
    pub revoked_by: Option<String>,
    pub revoke_via: Option<String>,
    pub client_version: Option<String>,
    pub session_minted_by: Option<String>,
    /// Why the card exists: `agent` (an agent's own ask), `person`,
    /// `harness_approval` (a coding harness's approval request turned into
    /// a choice card), `k2` (a card K2 raised itself), `sample`.
    pub card_origin: Option<String>,
}

/// A stored row (the read routes' shape: snake_case, every column).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub seq: i64,
    pub schema: i64,
    pub row_id: String,
    #[serde(flatten)]
    pub data: NewRow,
    pub prev_hash: String,
    pub hash: String,
}

/// What [`append`] wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowRef {
    pub seq: i64,
    pub row_id: String,
    pub hash: String,
}

/// The canonical bytes a row's hash covers: the JSON array of every column
/// but `seq`, `prev_hash` and `hash`, in [`COLUMNS`] order.
pub fn canonical(schema: i64, row_id: &str, r: &NewRow) -> String {
    let s = |v: &str| J::String(v.to_string());
    let o = |v: &Option<String>| v.as_deref().map_or(J::Null, |x| J::String(x.to_string()));
    let i = |v: Option<i64>| v.map_or(J::Null, J::from);
    J::Array(vec![
        J::from(schema),
        s(row_id),
        s(&r.event),
        J::from(r.at),
        s(&r.tier),
        s(&r.kind),
        o(&r.action),
        o(&r.card_id),
        o(&r.request_id),
        o(&r.batch_id),
        o(&r.conversation_id),
        s(&r.asked_by_kind),
        o(&r.asked_by_workspace_id),
        o(&r.asked_by_session_id),
        o(&r.on_behalf_of),
        s(&r.on_behalf_of_source),
        o(&r.target_workspace_id),
        o(&r.asked_for_kind),
        o(&r.asked_for_id),
        s(&r.approver_kind),
        s(&r.approver_id),
        o(&r.approver_name),
        o(&r.approver_role),
        s(&r.auth_method),
        s(&r.proof),
        o(&r.key_id),
        o(&r.alg),
        s(&r.surface),
        s(&r.surface_source),
        s(&r.place),
        o(&r.ingress),
        s(&r.decision),
        i(r.answer_index),
        o(&r.answer_sha256),
        s(&r.shown_sha256),
        J::from(r.shown_confirmed),
        o(&r.params_sha256),
        s(&r.scope_kind),
        o(&r.scope_ref),
        s(&r.grant),
        i(r.expires_at),
        s(&r.outcome),
        o(&r.revokes_row_id),
        i(r.revoked_at),
        o(&r.revoked_by),
        o(&r.revoke_via),
        o(&r.client_version),
        o(&r.session_minted_by),
        o(&r.card_origin),
    ])
    .to_string()
}

/// `sha256(prev || canon)`, lowercase hex.
pub fn chain(prev: &str, canon: &str) -> String {
    let mut h = Sha256::new();
    h.update(prev.as_bytes());
    h.update(canon.as_bytes());
    hex(&h.finalize())
}

/// Lowercase hex sha256 of some bytes (the `*_sha256` columns).
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The rules a row must keep whoever writes it (§7.3): an App user's name is never stored; `revoked_*` only on a
/// `revoked` row, equal to `at` and the approver.
fn sanitize(mut r: NewRow) -> NewRow {
    if r.at == 0 {
        r.at = now();
    }
    if r.approver_kind == "app_user" {
        r.approver_name = None;
    }
    if r.event == event::REVOKED {
        r.revoked_at = Some(r.at);
        r.revoked_by = Some(r.approver_id.clone());
    } else {
        r.revoked_at = None;
        r.revoked_by = None;
    }
    r
}

#[cfg(any(test, feature = "test-util"))]
static FAIL_NEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tests only: the next [`append`] fails (T-AUD-10).
#[cfg(any(test, feature = "test-util"))]
pub fn fail_next_write() {
    FAIL_NEXT.store(true, Ordering::SeqCst);
}

/// Append one row on the caller's connection, then anchor the new head
/// (when an [`AnchorSink`] is installed and can write). Returns its ref.
pub fn append(conn: &Connection, row: &NewRow) -> Result<RowRef, String> {
    #[cfg(any(test, feature = "test-util"))]
    if FAIL_NEXT.swap(false, Ordering::SeqCst) {
        return Err("forced write failure (test)".to_string());
    }
    let row = sanitize(row.clone());
    let row_id = format!("ca_{}", ulid::Ulid::new());
    let own_tx = conn.is_autocommit();
    if own_tx {
        conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
    }
    let res = (|| -> rusqlite::Result<RowRef> {
        let prev: String = conn
            .query_row("SELECT hash FROM card_answers ORDER BY seq DESC LIMIT 1", [], |r| r.get(0))
            .optional()?
            .unwrap_or_else(|| GENESIS.to_string());
        let hash = chain(&prev, &canonical(SCHEMA, &row_id, &row));
        let r = &row;
        conn.execute(
            "INSERT INTO card_answers (schema, row_id, event, at, tier, kind, action, card_id, request_id, batch_id, \
             conversation_id, asked_by_kind, asked_by_workspace_id, asked_by_session_id, on_behalf_of, on_behalf_of_source, \
             target_workspace_id, asked_for_kind, asked_for_id, approver_kind, approver_id, approver_name, approver_role, \
             auth_method, proof, key_id, alg, surface, surface_source, place, ingress, decision, answer_index, answer_sha256, \
             shown_sha256, shown_confirmed, params_sha256, scope_kind, scope_ref, \"grant\", expires_at, outcome, \
             revokes_row_id, revoked_at, revoked_by, revoke_via, client_version, session_minted_by, card_origin, prev_hash, hash) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, \
             ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41, ?42, ?43, ?44, \
             ?45, ?46, ?47, ?48, ?49, ?50, ?51)",
            rusqlite::params_from_iter::<Vec<rusqlite::types::Value>>(vec![
                SCHEMA.into(),
                row_id.clone().into(),
                r.event.clone().into(),
                r.at.into(),
                r.tier.clone().into(),
                r.kind.clone().into(),
                r.action.clone().into(),
                r.card_id.clone().into(),
                r.request_id.clone().into(),
                r.batch_id.clone().into(),
                r.conversation_id.clone().into(),
                r.asked_by_kind.clone().into(),
                r.asked_by_workspace_id.clone().into(),
                r.asked_by_session_id.clone().into(),
                r.on_behalf_of.clone().into(),
                r.on_behalf_of_source.clone().into(),
                r.target_workspace_id.clone().into(),
                r.asked_for_kind.clone().into(),
                r.asked_for_id.clone().into(),
                r.approver_kind.clone().into(),
                r.approver_id.clone().into(),
                r.approver_name.clone().into(),
                r.approver_role.clone().into(),
                r.auth_method.clone().into(),
                r.proof.clone().into(),
                r.key_id.clone().into(),
                r.alg.clone().into(),
                r.surface.clone().into(),
                r.surface_source.clone().into(),
                r.place.clone().into(),
                r.ingress.clone().into(),
                r.decision.clone().into(),
                r.answer_index.into(),
                r.answer_sha256.clone().into(),
                r.shown_sha256.clone().into(),
                r.shown_confirmed.into(),
                r.params_sha256.clone().into(),
                r.scope_kind.clone().into(),
                r.scope_ref.clone().into(),
                r.grant.clone().into(),
                r.expires_at.into(),
                r.outcome.clone().into(),
                r.revokes_row_id.clone().into(),
                r.revoked_at.into(),
                r.revoked_by.clone().into(),
                r.revoke_via.clone().into(),
                r.client_version.clone().into(),
                r.session_minted_by.clone().into(),
                r.card_origin.clone().into(),
                prev.into(),
                hash.clone().into(),
            ]),
        )?;
        Ok(RowRef { seq: conn.last_insert_rowid(), row_id: row_id.clone(), hash })
    })();
    if own_tx {
        match &res {
            Ok(_) => conn.execute_batch("COMMIT").map_err(|e| e.to_string())?,
            Err(_) => {
                let _ = conn.execute_batch("ROLLBACK");
            }
        }
    }
    let rr = res.map_err(|e| e.to_string())?;
    anchor(rr.seq, &rr.hash);
    Ok(rr)
}

/// Write failures since this process started (§7.1): [`ChainCheck::missing_writes`].
static MISSING_WRITES: AtomicU64 = AtomicU64::new(0);

/// [`append`] for an answer path: a write failure never undoes a person's
/// decision that has already applied. It is loud instead: the daemon log,
/// an `auth-audit.jsonl` line `card-answers-write-failed <card id>`, and
/// the counter [`verify`] reports as `missing_writes` (K5 reads it as
/// unknown).
pub fn append_logged(conn: &Connection, row: &NewRow) -> Option<RowRef> {
    match append(conn, row) {
        Ok(r) => Some(r),
        Err(e) => {
            MISSING_WRITES.fetch_add(1, Ordering::SeqCst);
            let card = row.card_id.as_deref().or(row.request_id.as_deref()).unwrap_or("-");
            crate::log_debug!("ERROR [card-answers] write failed for {card}: {e}");
            crate::auth_audit::record(&crate::auth_audit::AuditEvent::new(
                AUDIT_WRITE_FAILED,
                SELF,
                format!("{AUDIT_WRITE_FAILED} {card}"),
                "-",
                "-",
                "cli",
            ));
            None
        }
    }
}

/// [`append_logged`] on the shared database (for paths that don't hold the
/// lock). Never call it while holding `db::shared().lock()`.
pub fn record(row: &NewRow) -> Option<RowRef> {
    let Some(db) = crate::db::try_shared() else {
        MISSING_WRITES.fetch_add(1, Ordering::SeqCst);
        crate::log_debug!("ERROR [card-answers] no database for {:?}", row.card_id);
        return None;
    };
    let conn = db.lock();
    append_logged(&conn, row)
}

// ── Anchors ──────────────────────────────────────────────────────────

/// What the anchor store answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnchorRead {
    /// Every anchor written, in order (the vault's audit log is whole).
    Anchors(Vec<(i64, String)>),
    /// The vault is locked, off or unreachable now.
    Unavailable,
    /// The vault's own audit log fails its check against its MAC'd header
    /// (a row cut from its end, an edit): the anchors can't be trusted.
    Broken,
}

/// Where anchors go and come back from: the daemon's vault (its MAC'd
/// audit chain, `vault.audit_note`). `Err` = the vault is locked, off or
/// unreachable now.
pub trait AnchorSink: Send + Sync {
    /// Write `"<seq>:<hash>"` into the vault's chain.
    fn write(&self, seq: i64, hash: &str) -> Result<(), String>;
    /// Every anchor written, after the vault's header-checked audit check.
    fn read(&self) -> AnchorRead;
}

fn sink_cell() -> &'static RwLock<Option<Arc<dyn AnchorSink>>> {
    static SINK: OnceLock<RwLock<Option<Arc<dyn AnchorSink>>>> = OnceLock::new();
    SINK.get_or_init(|| RwLock::new(None))
}

/// Install the anchor sink (daemon boot; tests install their own).
pub fn set_anchor_sink(sink: Option<Arc<dyn AnchorSink>>) {
    *sink_cell().write() = sink;
}

/// Tests: the anchor sink is one per process, so a test sets it through
/// this guard. It holds the test env lock ([`crate::test_env::lock`],
/// re-entrant on the holder's thread, so a test that holds a `TempHome`
/// may take it too) from the set to the restore: no other test that sets
/// the sink runs in between. On drop, also on a panic, it puts back the
/// sink it found.
#[cfg(any(test, feature = "test-util"))]
#[must_use = "bind the guard for the test's duration"]
pub struct AnchorSinkGuard {
    prev: Option<Arc<dyn AnchorSink>>,
    _lock: crate::test_env::EnvLock,
}

#[cfg(any(test, feature = "test-util"))]
impl AnchorSinkGuard {
    /// Take the env lock, then install `sink` (`None` = no sink).
    pub fn set(sink: Option<Arc<dyn AnchorSink>>) -> Self {
        let lock = crate::test_env::lock();
        let prev = std::mem::replace(&mut *sink_cell().write(), sink);
        AnchorSinkGuard { prev, _lock: lock }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl Drop for AnchorSinkGuard {
    fn drop(&mut self) {
        // The lock is still held here: the field drops after this body.
        set_anchor_sink(self.prev.take());
    }
}

/// How far this process has anchored the record.
struct Progress {
    /// The newest seq anchored (0 = none yet).
    anchored: AtomicI64,
    /// The newest seq an anchor was tried for (its jsonl line is written once).
    tried: AtomicI64,
    /// Whether the last anchor write reached the vault (logged once per change).
    vault_took_last: std::sync::atomic::AtomicBool,
}

impl Progress {
    const fn new() -> Self {
        Progress { anchored: AtomicI64::new(0), tried: AtomicI64::new(0), vault_took_last: std::sync::atomic::AtomicBool::new(true) }
    }
}

/// The daemon's progress: one record, one process.
#[cfg(not(test))]
fn progress() -> &'static Progress {
    static P: Progress = Progress::new();
    &P
}

/// Tests: each test thread's own. Every test starts its own table at seq
/// 1, as it does in its own process under nextest; under plain `cargo
/// test` one shared progress would make an earlier test's higher seq look
/// anchored already (the 0.47.0 final run's two reds).
#[cfg(test)]
fn progress() -> &'static Progress {
    thread_local! {
        static P: &'static Progress = Box::leak(Box::new(Progress::new()));
    }
    P.with(|p| *p)
}

/// Anchor the head `(seq, hash)`: one vault note, and one `auth-audit.jsonl`
/// line the first time this seq is tried. With no sink, or the vault
/// locked, the jsonl line is still written and the next append (or
/// [`anchor_head`]) anchors the newer head. A vault that stops or starts
/// taking anchors is logged once per change, never once a minute.
pub fn anchor(seq: i64, hash: &str) {
    if progress().tried.fetch_max(seq, Ordering::SeqCst) < seq {
        crate::auth_audit::record(&crate::auth_audit::AuditEvent::new(
            AUDIT_ANCHOR,
            SELF,
            format!("{AUDIT_ANCHOR} {seq} {hash}"),
            "-",
            "-",
            "cli",
        ));
    }
    let sink = sink_cell().read().clone();
    let Some(sink) = sink else { return };
    match sink.write(seq, hash) {
        Ok(()) => {
            progress().anchored.fetch_max(seq, Ordering::SeqCst);
            if !progress().vault_took_last.swap(true, Ordering::SeqCst) {
                crate::log_debug!("[card-answers] the vault takes anchors again (head {seq})");
            }
        }
        Err(e) => {
            if progress().vault_took_last.swap(false, Ordering::SeqCst) {
                crate::log_debug!("[card-answers] anchors wait for the vault: {e}");
            }
        }
    }
}

/// Anchor the current head if this process hasn't anchored it yet (the
/// daemon's tick: after a vault unlock, and once after boot). Returns the
/// seq anchored, if the sink took it.
pub fn anchor_head(conn: &Connection) -> Option<i64> {
    let head: Option<(i64, String)> =
        conn.query_row("SELECT seq, hash FROM card_answers ORDER BY seq DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok()?;
    let (seq, hash) = head?;
    if progress().anchored.load(Ordering::SeqCst) >= seq {
        return None;
    }
    anchor(seq, &hash);
    (progress().anchored.load(Ordering::SeqCst) >= seq).then_some(seq)
}

// ── Verify ───────────────────────────────────────────────────────────

/// The walk's limits (§7.2: 250 ms or 10,000 rows, resumable).
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub max_rows: usize,
    pub max_time: Duration,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { max_rows: 10_000, max_time: Duration::from_millis(250) }
    }
}

/// [`verify`]'s answer. `broken_at` is a field, never error text to parse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainCheck {
    /// `ok` | `broken` | `anchor_mismatch` | `truncated` (the table ends
    /// below the last vault anchor) | `anchors_broken` (the vault's own
    /// audit log fails its header check, a cut tail or an edit) |
    /// `incomplete` (the budget ran out: call again with
    /// `resume_after_seq`) | `unavailable`.
    pub kind: String,
    /// Rows walked in this call.
    pub rows: u64,
    /// Rows in the table.
    pub total: u64,
    pub broken_at: Option<i64>,
    /// Answer-record writes that failed since the daemon started.
    pub missing_writes: u64,
    /// The newest vault anchor's seq (None: no anchor, or the vault
    /// can't be read now: see `anchors`).
    pub last_anchor_seq: Option<i64>,
    /// Rows after the last vault anchor: self-reported until anchored.
    pub unanchored_rows: u64,
    /// `checked` | `none` (no anchor written yet) | `unavailable` (the
    /// vault is locked or off now) | `broken` (see `anchors_broken`).
    pub anchors: String,
    /// For `incomplete`: pass it back as `after_seq` to resume.
    pub resume_after_seq: Option<i64>,
}

fn row_hash_at(conn: &Connection, seq: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT hash FROM card_answers WHERE seq = ?1", [seq], |r| r.get(0)).optional()
}

fn read_new_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, i64, String, NewRow, String, String)> {
    let data = NewRow {
        event: r.get("event")?,
        at: r.get("at")?,
        tier: r.get("tier")?,
        kind: r.get("kind")?,
        action: r.get("action")?,
        card_id: r.get("card_id")?,
        request_id: r.get("request_id")?,
        batch_id: r.get("batch_id")?,
        conversation_id: r.get("conversation_id")?,
        asked_by_kind: r.get("asked_by_kind")?,
        asked_by_workspace_id: r.get("asked_by_workspace_id")?,
        asked_by_session_id: r.get("asked_by_session_id")?,
        on_behalf_of: r.get("on_behalf_of")?,
        on_behalf_of_source: r.get("on_behalf_of_source")?,
        target_workspace_id: r.get("target_workspace_id")?,
        asked_for_kind: r.get("asked_for_kind")?,
        asked_for_id: r.get("asked_for_id")?,
        approver_kind: r.get("approver_kind")?,
        approver_id: r.get("approver_id")?,
        approver_name: r.get("approver_name")?,
        approver_role: r.get("approver_role")?,
        auth_method: r.get("auth_method")?,
        proof: r.get("proof")?,
        key_id: r.get("key_id")?,
        alg: r.get("alg")?,
        surface: r.get("surface")?,
        surface_source: r.get("surface_source")?,
        place: r.get("place")?,
        ingress: r.get("ingress")?,
        decision: r.get("decision")?,
        answer_index: r.get("answer_index")?,
        answer_sha256: r.get("answer_sha256")?,
        shown_sha256: r.get("shown_sha256")?,
        shown_confirmed: r.get("shown_confirmed")?,
        params_sha256: r.get("params_sha256")?,
        scope_kind: r.get("scope_kind")?,
        scope_ref: r.get("scope_ref")?,
        grant: r.get("grant")?,
        expires_at: r.get("expires_at")?,
        outcome: r.get("outcome")?,
        revokes_row_id: r.get("revokes_row_id")?,
        revoked_at: r.get("revoked_at")?,
        revoked_by: r.get("revoked_by")?,
        revoke_via: r.get("revoke_via")?,
        client_version: r.get("client_version")?,
        session_minted_by: r.get("session_minted_by")?,
        card_origin: r.get("card_origin")?,
    };
    Ok((r.get("seq")?, r.get("schema")?, r.get("row_id")?, data, r.get("prev_hash")?, r.get("hash")?))
}

/// Walk the chain from after `after_seq` (0 = the start) within `budget`,
/// then (once the walk reaches the end) check every vault anchor.
pub fn verify(conn: &Connection, after_seq: i64, budget: Budget) -> ChainCheck {
    let anchors = sink_cell().read().clone().map(|s| s.read());
    let mut vault_broken = false;
    let (anchor_list, anchors_state) = match anchors {
        None | Some(AnchorRead::Unavailable) => (None, "unavailable"),
        Some(AnchorRead::Broken) => {
            vault_broken = true;
            (None, "broken")
        }
        Some(AnchorRead::Anchors(a)) if a.is_empty() => (Some(a), "none"),
        Some(AnchorRead::Anchors(a)) => (Some(a), "checked"),
    };
    let last_anchor_seq = anchor_list.as_ref().and_then(|a| a.iter().map(|x| x.0).max());
    let mut out = ChainCheck {
        kind: "ok".into(),
        rows: 0,
        total: 0,
        broken_at: None,
        missing_writes: MISSING_WRITES.load(Ordering::SeqCst),
        last_anchor_seq,
        unanchored_rows: 0,
        anchors: anchors_state.into(),
        resume_after_seq: None,
    };
    let unavailable = |mut o: ChainCheck| {
        o.kind = "unavailable".into();
        o
    };
    let Ok(total) = conn.query_row("SELECT COUNT(*) FROM card_answers", [], |r| r.get::<_, i64>(0)) else {
        return unavailable(out);
    };
    // The vault's own log fails its header check: the anchors can't be
    // trusted, so the record's check fails (never "unavailable").
    if vault_broken {
        out.total = total as u64;
        out.unanchored_rows = total as u64;
        out.kind = "anchors_broken".into();
        return out;
    }
    out.total = total as u64;
    let unanchored: i64 = conn
        .query_row("SELECT COUNT(*) FROM card_answers WHERE seq > ?1", [last_anchor_seq.unwrap_or(0)], |r| r.get(0))
        .unwrap_or(total);
    out.unanchored_rows = unanchored as u64;
    let mut prev = if after_seq > 0 {
        match row_hash_at(conn, after_seq) {
            Ok(Some(h)) => h,
            Ok(None) => {
                out.kind = "broken".into();
                out.broken_at = Some(after_seq);
                return out;
            }
            Err(_) => return unavailable(out),
        }
    } else {
        GENESIS.to_string()
    };
    let started = Instant::now();
    let Ok(mut st) = conn.prepare("SELECT * FROM card_answers WHERE seq > ?1 ORDER BY seq ASC") else {
        return unavailable(out);
    };
    let Ok(mut rows) = st.query([after_seq]) else { return unavailable(out) };
    let mut last_seq = after_seq;
    loop {
        let next = match rows.next() {
            Ok(n) => n,
            Err(_) => return unavailable(out),
        };
        let Some(r) = next else { break };
        if out.rows as usize >= budget.max_rows || started.elapsed() >= budget.max_time {
            out.kind = "incomplete".into();
            out.resume_after_seq = Some(last_seq);
            return out;
        }
        let Ok((seq, schema, row_id, data, prev_hash, hash)) = read_new_row(r) else {
            out.kind = "broken".into();
            out.broken_at = Some(last_seq + 1);
            return out;
        };
        // A removed or re-ordered row: its successor's prev_hash no longer
        // links. (A cut at the end is caught by the anchors: `truncated`.)
        if prev_hash != prev {
            out.kind = "broken".into();
            out.broken_at = Some(seq);
            return out;
        }
        if chain(&prev_hash, &canonical(schema, &row_id, &data)) != hash {
            out.kind = "broken".into();
            out.broken_at = Some(seq);
            return out;
        }
        prev = hash;
        last_seq = seq;
        out.rows += 1;
    }
    if let Some(a) = anchor_list {
        let max_seq: i64 = conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM card_answers", [], |r| r.get(0)).unwrap_or(0);
        for (seq, hash) in &a {
            if *seq > max_seq {
                out.kind = "truncated".into();
                out.broken_at = Some(max_seq + 1);
                return out;
            }
            match row_hash_at(conn, *seq) {
                Ok(Some(h)) if h == *hash => {}
                Ok(_) => {
                    out.kind = "anchor_mismatch".into();
                    out.broken_at = Some(*seq);
                    return out;
                }
                Err(_) => return unavailable(out),
            }
        }
    }
    out
}

// ── Reads ────────────────────────────────────────────────────────────

/// The read routes' filter (§7.5).
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub after_seq: i64,
    /// Capped at 500.
    pub limit: usize,
    /// A workspace id (asker or target).
    pub workspace: Option<String>,
    pub tier: Option<String>,
    pub approver: Option<String>,
}

pub const PAGE_MAX: usize = 500;

/// One page, oldest first after `after_seq`.
pub fn page(conn: &Connection, f: &Filter) -> Result<Vec<Row>, String> {
    let limit = f.limit.clamp(1, PAGE_MAX) as i64;
    let mut st = conn
        .prepare(
            "SELECT * FROM card_answers WHERE seq > ?1 \
             AND (?2 IS NULL OR asked_by_workspace_id = ?2 OR target_workspace_id = ?2) \
             AND (?3 IS NULL OR tier = ?3) AND (?4 IS NULL OR approver_id = ?4) \
             ORDER BY seq ASC LIMIT ?5",
        )
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![f.after_seq, f.workspace, f.tier, f.approver, limit], |r| {
            let (seq, schema, row_id, data, prev_hash, hash) = read_new_row(r)?;
            Ok(Row { seq, schema, row_id, data, prev_hash, hash })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())
}

/// The card-backed switches (K5's B-3i): each `/cli/agent-access/set`
/// toggle and the catalog actions whose answer turns it on (the switch's
/// own card, and a "from now on" option that turns it on). A person
/// turning one ON directly writes `set_directly`; OFF writes `revoked`
/// against the newest grant row, so the record holds every elevated grant
/// and its end.
pub const TOGGLE_ACTIONS: &[(&str, &[&str])] = &[
    ("compute", &["compute.use"]),
    ("compute_operate", &["compute.operate"]),
    ("compute_manage", &["compute.manage"]),
    ("agents_manage", &["agents.manage"]),
    ("agents_hire", &["agents.hire"]),
    ("projects_manage", &["projects.manage"]),
    ("apps_build", &["apps.build"]),
    ("apps_manage_full", &["apps.manage-full"]),
    ("app_users", &["apps.manage-users", "apps.approve"]),
    ("chat_manage", &["chat.manage"]),
    ("vault_manage", &["vault.manage"]),
    ("gardens_manage", &["gardens.manage"]),
    ("sim", &["sim.use"]),
    ("desktop", &["desktop.use"]),
    ("org_chart_manage", &["organization.manage"]),
    ("voice_transcripts", &["voice.transcripts-read"]),
    ("chat_refresh", &["chat.refresh"]),
];

/// The card actions behind a toggle (empty for a toggle no card turns on).
pub fn actions_for_toggle(toggle: &str) -> &'static [&'static str] {
    TOGGLE_ACTIONS.iter().find(|(t, _)| *t == toggle).map(|(_, a)| *a).unwrap_or(&[])
}

/// The newest row that granted one of `actions` on `workspace_id` until
/// revoked (an `answered` "from now on" or a `set_directly`), unless a later
/// `revoked` row already ends it: the row a revocation names.
pub fn latest_standing_grant(conn: &Connection, workspace_id: &str, actions: &[&str]) -> Option<String> {
    let mut best: Option<(i64, String, String)> = None;
    for action in actions {
        let latest: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT seq, row_id, event FROM card_answers \
                 WHERE action = ?2 AND (asked_by_workspace_id = ?1 OR target_workspace_id = ?1 OR scope_ref = ?1) \
                 AND (\"grant\" = 'until_revoked' OR event = 'revoked') \
                 ORDER BY seq DESC LIMIT 1",
                params![workspace_id, action],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(l) = latest {
            if best.as_ref().is_none_or(|b| l.0 > b.0) {
                best = Some(l);
            }
        }
    }
    match best {
        Some((_, id, ev)) if ev != event::REVOKED => Some(id),
        _ => None,
    }
}

/// The grant row a request's approval wrote (for "Turn off again").
pub fn grant_row_for_request(conn: &Connection, request_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT row_id FROM card_answers WHERE request_id = ?1 AND event = 'answered' AND \"grant\" IN ('until_revoked', 'time_boxed') ORDER BY seq DESC LIMIT 1",
        [request_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

#[cfg(test)]
#[path = "card_answers_tests.rs"]
mod tests;
