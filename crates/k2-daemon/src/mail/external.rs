//! S9 ops layer for EXTERNAL assistant inboxes (PRD §17.5 — the seam
//! V1 kept open, now filled): the user's OWN email accounts (Gmail
//! app-password, Fastmail, company IMAP), each bound to exactly ONE
//! workspace at add time. Agents in that workspace READ the inbox and
//! save reply DRAFTS into the account's real Drafts folder — the user
//! reviews and sends from their own mail client. Since the linked-send
//! opt-in (§17.5) a workspace granted the 'send' level may ALSO send
//! FROM the account over SMTP submission (the
//! [`crate::mail::external_smtp`] path — same vaulted app-password);
//! `k2 mail draft` (read + APPEND-\Draft) stays the draft-only default.
//!
//! §17.5 BINDING placement: markers, masked ownership, and never-log-
//! bodies stay at the route/ops layer exactly as for local Stalwart —
//! external content flows through the SAME [`shape_full_json`]/
//! [`wrap_untrusted`] path via the [`ReadBackend`] trait
//! ([`ExternalImapBackend`] here), so it inherits the §8.1 contract
//! unchanged. Nothing protocol-shaped leaks above this module.
//!
//! AUTH (V1): password / app-password ONLY. OAuth2 (`gmail-api`) and
//! JMAP are explicitly OUT of V1 — the schema `kind` CHECK anticipates
//! them and [`validate_new_inbox`] refuses them with a teaching error.
//! The password lives in the daemon vault under the DETERMINISTIC key
//! [`vault_key`] (`ext-inbox-<row-id>`) — never a DB column, never in
//! any response, never logged.
//!
//! Every IMAP effect goes through the [`ImapOps`] trait so this whole
//! module unit-tests with fakes; the production impl is
//! [`crate::mail::external_imap::RealImapOps`]. ⚠ LIVE-BOX functions
//! (genuinely-uncertain live-server behavior) live in `external_imap`
//! and are listed in ITS module header.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;

use crate::mail::addresses::{self, AddrError};
use crate::mail::jmap::{AttachmentMeta, EmailFull, EmailSummary, MailAddr};
use crate::mail::messages::{
    ListError, ListFilter, MailFolder, ManageBackend, ManageOutcome, ReadBackend,
};
use crate::mail::secrets::SecretStore;
use k2_core::db::schema::MailExternalInbox;
use mail_parser::{MessageParser, MimeHeaders as _};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

pub const TLS_IMPLICIT: &str = "implicit-tls";
pub const TLS_STARTTLS: &str = "starttls";
pub const KIND_IMAP: &str = "imap";

// ── Errors (mapped by routes onto the stable {code, hint} shapes) ───────

#[derive(Debug)]
pub enum ExtError {
    /// Bad input → 400 `usage`.
    Usage(String),
    /// Unknown inbox → 404 `not_found` (masked where a workspace asks).
    NotFound(String),
    /// Address collision → 409 `exists`.
    Exists(String),
    /// The IMAP server said no / transport failed → 502 `engine`.
    Engine(String),
}
// (`not_ready` 503s — vault credential missing — are emitted directly
// by the route layer, which owns the vault lookups; the ops layer
// never produces them.)

// ── Row access ──────────────────────────────────────────────────────────

const EXT_COLS: &str = "id, owner_project_id, email_address, display_name, kind, host, port, \
                        tls, username, drafts_folder, status, last_checked_at, last_error, \
                        created_at, smtp_host, smtp_port, smtp_tls";

fn map_row(r: &rusqlite::Row) -> rusqlite::Result<MailExternalInbox> {
    Ok(MailExternalInbox {
        id: r.get(0)?,
        owner_project_id: r.get(1)?,
        email_address: r.get(2)?,
        display_name: r.get(3)?,
        kind: r.get(4)?,
        host: r.get(5)?,
        port: r.get(6)?,
        tls: r.get(7)?,
        username: r.get(8)?,
        drafts_folder: r.get(9)?,
        status: r.get(10)?,
        last_checked_at: r.get(11)?,
        last_error: r.get(12)?,
        created_at: r.get(13)?,
        smtp_host: r.get(14)?,
        smtp_port: r.get(15)?,
        smtp_tls: r.get(16)?,
    })
}

/// A linked inbox by its id or address.
pub fn inbox_by_ref(raw: &str) -> Option<MailExternalInbox> {
    let raw = raw.trim();
    if raw.contains('@') {
        return inbox_for_address(raw);
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        &format!("SELECT {EXT_COLS} FROM mail_external_inboxes WHERE id = ?1"),
        rusqlite::params![raw],
        map_row,
    )
    .ok()
}

/// OA3 (0288): record whose own account a linked inbox is: the person key
/// of the login (or the owner token) that linked it. Only fills an empty
/// value, so a re-link or an upgrade never moves an inbox to someone else.
/// Best effort: a failure leaves the inbox a person's mailbox with no known
/// person (open to the Owner and Admins only).
pub fn set_linked_by(address: &str, person: &str) {
    let person = person.trim();
    if person.is_empty() {
        return;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE mail_external_inboxes SET linked_by_principal = ?1 \
         WHERE lower(email_address) = lower(?2) AND linked_by_principal IS NULL",
        rusqlite::params![person, address.trim()],
    ) {
        k2_core::log_debug!("[mail/external] record who linked {address}: {e}");
    }
}

/// The §17.5 seam lookup: is this (normalized) address an external
/// inbox? Used by [`crate::mail::messages::backend_for_address`] —
/// and nowhere else above the ops layer.
pub fn inbox_for_address(address: &str) -> Option<MailExternalInbox> {
    let normalized = addresses::normalize_address(address).ok()?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        &format!("SELECT {EXT_COLS} FROM mail_external_inboxes WHERE email_address = ?1"),
        rusqlite::params![normalized],
        map_row,
    )
    .ok()
}

// (S11: the "inboxes a workspace can read" sweep moved to
// `crate::mail::access::readable_linked` — it also honors grants, not
// just the owner binding.)

// (S11: the read/draft/send GATES now live in `crate::mail::access` —
// they cover BOTH hosted addresses and linked inboxes through the ONE
// unified `mail_inbox_grants` + `primary_level` model. This module keeps
// only the linked-inbox PROVISIONING + IMAP effect ops.)

// ── Opaque backend ids (UID space — collision-proof vs JMAP ids) ────────

/// Backend email id for the IMAP world: `uid:<uidvalidity>:<uid>`.
/// UIDs are only stable per UIDVALIDITY generation (RFC 3501 §2.3.1.1)
/// — the generation rides in the token so a rebuilt mailbox makes old
/// ids answer the masked not_found instead of the WRONG message. The
/// `uid:` prefix keeps the namespace disjoint from Stalwart JMAP ids
/// (which are opaque base32-ish strings, never colon-shaped).
pub fn encode_uid_token(uidvalidity: u32, uid: u32) -> String {
    format!("uid:{uidvalidity}:{uid}")
}

pub fn parse_uid_token(s: &str) -> Option<(u32, u32)> {
    let rest = s.strip_prefix("uid:")?;
    let (v, u) = rest.split_once(':')?;
    Some((v.parse().ok()?, u.parse().ok()?))
}

/// Honest hint when the token's UIDVALIDITY matches no LISTed mailbox
/// (listed from another folder, or the mailbox was rebuilt). Never
/// "no longer on the server" — that lie is what Inbox-only SELECT produced.
pub fn unmatched_uidvalidity_hint(validity: u32) -> String {
    format!(
        "id was listed from another folder / UIDVALIDITY {validity} matches no mailbox; \
         re-list with '{CLI_NAME} mail messages'"
    )
}

/// Collision: two folders share UIDVALIDITY. First-match would FETCH
/// the wrong mail — fail loud instead.
pub fn colliding_uidvalidity_hint(validity: u32, folders: &[String]) -> String {
    format!(
        "UIDVALIDITY {validity} matches more than one mailbox ({}) — refusing to guess; \
         re-list with '{CLI_NAME} mail messages'",
        folders.join(", ")
    )
}

/// Attachment blob ids: `<uid-token>#<1-based part>`; the bare token
/// is the whole raw RFC 822 message (`read --raw`).
pub fn encode_blob_token(uid_token: &str, part_1based: usize) -> String {
    format!("{uid_token}#{part_1based}")
}

/// → `(uid_token, Some(part))` or `(uid_token, None)` for the raw
/// message. Malformed → None.
pub fn parse_blob_token(s: &str) -> Option<(String, Option<usize>)> {
    match s.split_once('#') {
        None => {
            parse_uid_token(s)?;
            Some((s.to_string(), None))
        }
        Some((tok, part)) => {
            parse_uid_token(tok)?;
            let n: usize = part.parse().ok()?;
            if n == 0 {
                return None; // parts are 1-based like everything §11.1.11
            }
            Some((tok.to_string(), Some(n)))
        }
    }
}

/// The deterministic vault key for a row's password: no ref column
/// exists in the DB — the row id IS the ref.
pub fn vault_key(row_id: &str) -> String {
    format!("ext-inbox-{row_id}")
}

// ── O1/O2 OAuth row columns (read via raw SQL, NOT on the struct) ───────
//
// The 0082 migration added `auth_kind`/`provider`/`token_expires_at` to
// `mail_external_inboxes`, but they are DELIBERATELY off the
// [`MailExternalInbox`] struct (O1's row-access decision) so the whole
// app-password read/draft/manage surface is byte-for-byte unchanged.
// The XOAUTH2 login branch (O2, `external_imap`) reads them here.

/// `auth_kind` for the OAuth token path (Gmail XOAUTH2 here; Microsoft
/// Graph in O3). The default / app-password spelling is `'password'`
/// (the 0082 CHECK bounds the column to those two).
pub const AUTH_OAUTH: &str = "oauth";

/// The O1 OAuth columns for ONE row (off-struct — raw SQL). `provider`
/// is the [`crate::mail::oauth::OauthProvider`] DB spelling;
/// `token_expires_at` is the only non-secret token bit (so refresh is
/// decidable WITHOUT unvaulting).
#[derive(Debug, Clone)]
pub struct OauthFields {
    pub auth_kind: String,
    pub provider: Option<String>,
    pub token_expires_at: Option<i64>,
}

/// Read the 0082 auth columns for a row.
///
/// A missing row is password-auth, not an error. `add_inbox` live-connects
/// BEFORE insert so a bad password never leaves a half-added row;
/// `RealImapOps::login` (and SMTP) call this on that candidate id.
/// Treating `QueryReturnedNoRows` as a hard error made every IMAP
/// password `k2 mail link add` fail with
/// `could not connect: read auth fields … Query returned no rows`.
/// A missing row must never be mistaken for oauth — defaulting to
/// password keeps LOGIN, which is the add-time path and the pre-O2 path.
/// A schema without the columns is still loud.
pub fn read_oauth_fields(row_id: &str) -> Result<OauthFields, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    match conn.query_row(
        "SELECT auth_kind, provider, token_expires_at \
         FROM mail_external_inboxes WHERE id = ?1",
        rusqlite::params![row_id],
        |r| {
            Ok(OauthFields {
                auth_kind: r.get(0)?,
                provider: r.get(1)?,
                token_expires_at: r.get(2)?,
            })
        },
    ) {
        Ok(fields) => Ok(fields),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(OauthFields {
            auth_kind: "password".to_string(),
            provider: None,
            token_expires_at: None,
        }),
        Err(e) => Err(format!("read auth fields for inbox {row_id}: {e}")),
    }
}

/// MCS1 (migration 0188): the non-secret OAuth v2 columns of one row.
/// `None` fields are rows linked before 0188 (or password rows).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OauthMeta {
    pub features: String,
    pub granted_scopes: Option<String>,
    pub oauth_client: Option<String>,
    pub oauth_client_hash: Option<String>,
    pub account_tenant: Option<String>,
    pub account_kind: Option<String>,
    pub account_checked_at: Option<i64>,
}

/// Read the 0188 columns for a row (`None` = no such row).
pub fn read_oauth_meta(row_id: &str) -> Option<OauthMeta> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    read_oauth_meta_conn(&conn, row_id)
}

/// [`read_oauth_meta`] on an already-held connection (the inbox catalog
/// holds the DB lock while it shapes every row).
pub fn read_oauth_meta_conn(conn: &rusqlite::Connection, row_id: &str) -> Option<OauthMeta> {
    conn.query_row(
        "SELECT features, granted_scopes, oauth_client, oauth_client_hash, account_tenant, \
         account_kind, account_checked_at FROM mail_external_inboxes WHERE id = ?1",
        rusqlite::params![row_id],
        |r| {
            Ok(OauthMeta {
                features: r.get(0)?,
                granted_scopes: r.get(1)?,
                oauth_client: r.get(2)?,
                oauth_client_hash: r.get(3)?,
                account_tenant: r.get(4)?,
                account_kind: r.get(5)?,
                account_checked_at: r.get(6)?,
            })
        },
    )
    .ok()
}

/// A fresh access token for an OAuth row, minted by the client that LINKED
/// the row (PRD §3.2: refresh never moves a row to another app), with the
/// refreshed expiry and the granted scopes written back (the 0188
/// backfill for rows linked earlier). Every OAuth transport (IMAP and SMTP
/// XOAUTH2, Graph) calls this one function. The token is returned to the
/// single caller that puts it on the wire and is never logged.
pub fn fresh_access_token(
    inbox_id: &str,
    provider: crate::mail::oauth::OauthProvider,
    token_expires_at: Option<i64>,
    secrets: &dyn SecretStore,
    http: &dyn crate::mail::oauth::HttpClient,
    now: i64,
) -> Result<String, String> {
    let meta = read_oauth_meta(inbox_id).unwrap_or_default();
    let client = crate::mail::oauth::issuing_client(
        provider,
        meta.oauth_client.as_deref(),
        meta.oauth_client_hash.as_deref(),
    )
    .map_err(|e| format!("oauth client for inbox {inbox_id}: {e}"))?;
    let fresh = crate::mail::oauth::access_token_for(
        secrets,
        inbox_id,
        provider,
        token_expires_at,
        now,
        Some(&client.id),
        client.secret.as_deref(),
        http,
    )
    .map_err(|e| {
        let msg = format!("oauth token for inbox {inbox_id}: {e}");
        // A refused refresh (invalid_grant, a revoked app) is a re-link:
        // every transport (IMAP, SMTP, Graph) passes here.
        if crate::mail::relink::is_credential_refused(&msg) {
            record_check(inbox_id, Err(&msg));
        }
        msg
    })?;
    if fresh.refreshed {
        persist_refresh(inbox_id, fresh.token_expires_at, fresh.scope.as_deref());
    } else if meta.granted_scopes.is_none() {
        if let Some(scope) = fresh.scope.as_deref() {
            persist_granted_scopes(inbox_id, scope);
        }
    }
    Ok(fresh.access_token)
}

/// Persist a refresh: the new absolute expiry and (when the provider
/// reported one) the granted scopes. Best-effort, like
/// [`persist_token_expiry`].
pub fn persist_refresh(row_id: &str, token_expires_at: i64, scope: Option<&str>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = conn.execute(
        "UPDATE mail_external_inboxes SET token_expires_at = ?2, \
         granted_scopes = COALESCE(?3, granted_scopes) WHERE id = ?1",
        rusqlite::params![row_id, token_expires_at, scope],
    );
}

fn persist_granted_scopes(row_id: &str, scope: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = conn.execute(
        "UPDATE mail_external_inboxes SET granted_scopes = ?2 WHERE id = ?1",
        rusqlite::params![row_id, scope],
    );
}

/// A linked inbox row by its id or its address (`k2 mail link upgrade`
/// takes either).
pub fn inbox_for_id_or_address(raw: &str) -> Option<MailExternalInbox> {
    let raw = raw.trim();
    if raw.contains('@') {
        return inbox_for_address(raw);
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        &format!("SELECT {EXT_COLS} FROM mail_external_inboxes WHERE id = ?1"),
        rusqlite::params![raw],
        map_row,
    )
    .ok()
}

/// Persist a REFRESHED absolute `token_expires_at` back to the row (O2:
/// after [`crate::mail::oauth::access_token_for`] refreshed, so the next
/// login reuses the token instead of re-refreshing). Best-effort: a
/// failed write only costs one extra refresh next time — never a token,
/// never a secret.
pub fn persist_token_expiry(row_id: &str, token_expires_at: i64) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = conn.execute(
        "UPDATE mail_external_inboxes SET token_expires_at = ?2 WHERE id = ?1",
        rusqlite::params![row_id, token_expires_at],
    );
}

// ── The IMAP effect seam (production: external_imap::RealImapOps) ───────

/// What the add-time connect check learned.
#[derive(Debug, Clone)]
pub struct ConnectCheck {
    /// The drafts folder that will be used: the configured override
    /// (verified to exist) or the autodetected one. `None` = nothing
    /// detected — add still succeeds (read works), but `draft` will
    /// fail with guidance until `drafts_folder` is set.
    pub drafts_folder: Option<String>,
}

/// One fetched message, raw.
#[derive(Debug, Clone)]
pub struct RawEmail {
    /// INTERNALDATE as RFC 3339 (the summary/`read` `date` field).
    pub received_at_iso: String,
    pub unread: bool,
    pub raw: Vec<u8>,
}

/// Every IMAP effect S9 performs, behind one trait (the house
/// engine-trait pattern) so ops + routes unit-test with fakes. All
/// `uid_token` params are [`encode_uid_token`] strings; `Ok(None)`
/// from fetch means the UID is missing from the mailbox that matched
/// the token's UIDVALIDITY. Unmatched validity / colliding validity
/// are `Err` with [`unmatched_uidvalidity_hint`] /
/// [`colliding_uidvalidity_hint`] — never "no longer on the server".
pub trait ImapOps: Send + Sync {
    /// Login + folder survey (add-time validation and drafts-folder
    /// resolution). Never returns credentials in any form.
    fn check_connect(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
    ) -> Result<ConnectCheck, String>;
    /// Mailbox summaries, newest first, server-side filtered where the
    /// protocol allows (client-side re-filtering happens above). The
    /// target folder (`filter.folder`) and the page window
    /// (`filter.offset` + `limit`) are honored by the impl; a mistyped
    /// folder is [`ListError::UnknownFolder`] (uniform with the hosted
    /// backend), everything else [`ListError::Engine`].
    fn list_inbox(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        filter: &ListFilter,
        limit: usize,
    ) -> Result<Vec<EmailSummary>, ListError>;
    fn fetch_raw(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        uid_token: &str,
    ) -> Result<Option<RawEmail>, String>;
    fn mark_seen(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        uid_token: &str,
    ) -> Result<(), String>;
    /// One IMAP session: FETCH BODY.PEEK[] then UID STORE `\Seen` on the
    /// already-selected mailbox. `k2 mail read` uses this so the LIST +
    /// STATUS walk (Gmail: dozens of labels) runs once, not twice.
    /// Standalone [`Self::mark_seen`] stays for wait / other callers.
    fn fetch_raw_and_mark_seen(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        uid_token: &str,
    ) -> Result<Option<RawEmail>, String>;
    /// APPEND `rfc822` to `folder` with `\Draft` set. The ONLY write
    /// S9 ever performs against an external account (besides \Seen).
    fn append_draft(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        folder: &str,
        rfc822: &[u8],
    ) -> Result<(), String>;
    /// [`Self::append_draft`], answering where the draft landed as a
    /// `uid:<validity>:<uid>` token when the server says (RFC 4315
    /// APPENDUID). `Ok(None)` = saved, but the server didn't say where.
    fn append_draft_uid(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        folder: &str,
        rfc822: &[u8],
    ) -> Result<Option<String>, String> {
        self.append_draft(inbox, password, folder, rfc822).map(|()| None)
    }
    /// The `uid:<validity>:<uid>` tokens of the messages in `folder` whose
    /// `Message-ID` is `message_id` (`UID SEARCH HEADER Message-ID`), in
    /// uid order. A draft K2 saved is found again this way when its
    /// APPEND's answer never came back (feedback 02acfcbc).
    fn find_by_message_id(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        folder: &str,
        message_id: &str,
    ) -> Result<Vec<String>, String>;
    /// S11 management/delete op (move/flag/archive/delete/folders). The
    /// destination folder is resolved server-side (Move: the named/junk
    /// folder; Archive/Trash: the SPECIAL-USE pick). DELETE routes here
    /// as [`ManageOp::Trash`] — a MOVE to Trash, NEVER an EXPUNGE.
    fn manage(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        op: &ManageOp,
    ) -> Result<ManageOutcome, ListError>;
}

/// One S11 management op against a linked IMAP account (the ops-layer
/// seam so routes + `ExternalImapBackend` unit-test with fakes). Every
/// message op keys the message by its `uid:<validity>:<uid>` token.
#[derive(Debug, Clone)]
pub enum ManageOp<'a> {
    /// Move a message to a destination folder (Inbox/Junk/Named).
    Move { uid_token: &'a str, dest: MailFolder },
    /// Move a message to the Archive folder (SPECIAL-USE `\Archive`).
    Archive { uid_token: &'a str },
    /// DELETE = move a message to Trash (SPECIAL-USE `\Trash`). NEVER an
    /// EXPUNGE.
    Trash { uid_token: &'a str },
    /// Set/clear `\Seen` (read) and/or `\Flagged` (flagged).
    Flags { uid_token: &'a str, read: Option<bool>, flagged: Option<bool> },
    /// CREATE a folder.
    FolderCreate { name: &'a str },
    /// RENAME a folder (`from` must exist).
    FolderRename { from: &'a str, to: &'a str },
    /// LIST folder names.
    FolderList,
}

// ── ReadBackend adapter (the §17.5 seam's external variant) ─────────────

/// [`ReadBackend`] over an external IMAP inbox: the S4 routes drive
/// external content through the exact same shaping/marker/ownership
/// pipeline as local Stalwart. `account_id` (the ReadBackend "backend
/// mailbox handle") is the `mail_external_inboxes.id`.
pub struct ExternalImapBackend {
    inbox: MailExternalInbox,
    password: String,
    ops: std::sync::Arc<dyn ImapOps>,
}

impl ExternalImapBackend {
    pub fn new(
        inbox: MailExternalInbox,
        password: String,
        ops: std::sync::Arc<dyn ImapOps>,
    ) -> Self {
        Self { inbox, password, ops }
    }

    fn check_handle(&self, account_id: &str) -> Result<(), String> {
        if account_id == self.inbox.id {
            Ok(())
        } else {
            Err("external backend called with a foreign mailbox handle".to_string())
        }
    }
}

impl ReadBackend for ExternalImapBackend {
    fn auth_authority(&self) -> crate::mail::messages::AuthAuthority {
        crate::mail::messages::AuthAuthority::Provider
    }
    fn list_inbox(
        &self,
        account_id: &str,
        filter: &ListFilter,
        limit: usize,
    ) -> Result<Vec<EmailSummary>, ListError> {
        self.check_handle(account_id)?;
        let out = self.ops.list_inbox(&self.inbox, &self.password, filter, limit)?;
        // A successful LIST is a genuine backend round-trip (connect +
        // login + SELECT/SEARCH all succeeded) — clear any stale `error`
        // health so `k2 mail inboxes` reflects reality. Best-effort: a
        // failed status write must never fail the read.
        record_check(&self.inbox.id, Ok(()));
        Ok(out)
    }

    fn fetch_full(&self, account_id: &str, email_id: &str) -> Result<Option<EmailFull>, String> {
        self.check_handle(account_id)?;
        let Some(raw) = self.ops.fetch_raw(&self.inbox, &self.password, email_id)? else {
            // Ok(None) = message not there / stale UID (masked not-found) —
            // NOT proof of a healthy round-trip, so leave health untouched.
            return Ok(None);
        };
        // A real message came back — genuine successful round-trip; clear
        // any stale error state (best-effort).
        record_check(&self.inbox.id, Ok(()));
        full_from_raw(email_id, &raw).map(Some)
    }

    fn mark_seen(&self, account_id: &str, email_id: &str) -> Result<(), String> {
        self.check_handle(account_id)?;
        self.ops.mark_seen(&self.inbox, &self.password, email_id)
    }

    fn fetch_full_and_mark_seen(
        &self,
        account_id: &str,
        email_id: &str,
    ) -> Result<Option<EmailFull>, String> {
        self.check_handle(account_id)?;
        let Some(raw) = self
            .ops
            .fetch_raw_and_mark_seen(&self.inbox, &self.password, email_id)?
        else {
            return Ok(None);
        };
        record_check(&self.inbox.id, Ok(()));
        full_from_raw(email_id, &raw).map(Some)
    }

    fn fetch_blob(
        &self,
        account_id: &str,
        blob_id: &str,
        _name: &str,
        _mime: &str,
    ) -> Result<Vec<u8>, String> {
        self.check_handle(account_id)?;
        let Some((uid_token, part)) = parse_blob_token(blob_id) else {
            return Err(format!("malformed external blob id '{blob_id}'"));
        };
        let Some(raw) = self.ops.fetch_raw(&self.inbox, &self.password, &uid_token)? else {
            return Err("the message is no longer on the server".to_string());
        };
        match part {
            None => Ok(raw.raw),
            Some(n) => attachment_bytes(&raw.raw, n),
        }
    }

    /// One `BODY.PEEK[]` for `read --raw`: the full fetch already has the
    /// whole message, so its bytes are the answer (no second download).
    /// The message is still parsed, as the full fetch always did, so an
    /// unparseable one answers the same error as before.
    fn fetch_raw_message(
        &self,
        account_id: &str,
        email_id: &str,
        mark: bool,
    ) -> Result<crate::mail::raw_read::RawMessage, String> {
        use crate::mail::raw_read::RawMessage;
        self.check_handle(account_id)?;
        let fetched = if mark {
            self.ops.fetch_raw_and_mark_seen(&self.inbox, &self.password, email_id)?
        } else {
            self.ops.fetch_raw(&self.inbox, &self.password, email_id)?
        };
        let Some(raw) = fetched else {
            return Ok(RawMessage::NotFound);
        };
        record_check(&self.inbox.id, Ok(()));
        let full = full_from_raw(email_id, &raw)?;
        if full.blob_id.is_none() {
            return Ok(RawMessage::NoBlob);
        }
        Ok(RawMessage::Bytes(raw.raw))
    }
}

/// [`ManageBackend`] over the same linked IMAP inbox: the S11 move /
/// flag / archive / delete-to-Trash / folder ops flow through the
/// injected [`ImapOps::manage`] seam, so every effect unit-tests with a
/// fake. DELETE is a MOVE to Trash — this impl exposes no expunge path.
impl ManageBackend for ExternalImapBackend {
    fn move_message(
        &self,
        account_id: &str,
        email_id: &str,
        dest: &MailFolder,
    ) -> Result<ManageOutcome, ListError> {
        self.check_handle(account_id)?;
        self.ops
            .manage(&self.inbox, &self.password, &ManageOp::Move { uid_token: email_id, dest: dest.clone() })
    }
    fn archive_message(&self, account_id: &str, email_id: &str) -> Result<ManageOutcome, ListError> {
        self.check_handle(account_id)?;
        self.ops
            .manage(&self.inbox, &self.password, &ManageOp::Archive { uid_token: email_id })
    }
    fn trash_message(&self, account_id: &str, email_id: &str) -> Result<ManageOutcome, ListError> {
        self.check_handle(account_id)?;
        self.ops
            .manage(&self.inbox, &self.password, &ManageOp::Trash { uid_token: email_id })
    }
    fn set_flags(
        &self,
        account_id: &str,
        email_id: &str,
        read: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(), String> {
        self.check_handle(account_id)?;
        self.ops
            .manage(
                &self.inbox,
                &self.password,
                &ManageOp::Flags { uid_token: email_id, read, flagged },
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn folder_create(&self, account_id: &str, name: &str) -> Result<(), String> {
        self.check_handle(account_id)?;
        self.ops
            .manage(&self.inbox, &self.password, &ManageOp::FolderCreate { name })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn folder_rename(&self, account_id: &str, from: &str, to: &str) -> Result<(), ListError> {
        self.check_handle(account_id)?;
        self.ops
            .manage(&self.inbox, &self.password, &ManageOp::FolderRename { from, to })
            .map(|_| ())
    }
    fn folder_list(&self, account_id: &str) -> Result<Vec<String>, String> {
        self.check_handle(account_id)?;
        self.ops
            .manage(&self.inbox, &self.password, &ManageOp::FolderList)
            .map(|o| o.folders)
            .map_err(|e| e.to_string())
    }
}

// ── RFC 822 → EmailFull shaping (pure — fixture-tested) ─────────────────

fn addr_list(a: Option<&mail_parser::Address<'_>>) -> Vec<MailAddr> {
    a.map(|a| {
        a.iter()
            .filter_map(|x| {
                let email = x.address.as_deref()?.trim();
                if email.is_empty() {
                    return None;
                }
                Some(MailAddr {
                    name: x
                        .name
                        .as_deref()
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .map(str::to_string),
                    email: email.to_string(),
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Parse one fetched raw message into the S4 [`EmailFull`] shape —
/// the SAME struct the local backend produces, so
/// [`crate::mail::messages::shape_full_json`] (markers, HTML-strip
/// fallback, 1-based attachments, auth verdicts) applies untouched.
pub fn full_from_raw(uid_token: &str, raw: &RawEmail) -> Result<EmailFull, String> {
    let msg = MessageParser::default()
        .parse(raw.raw.as_slice())
        .ok_or_else(|| "unparseable message (not RFC 822)".to_string())?;
    let attachments: Vec<AttachmentMeta> = msg
        .attachments()
        .enumerate()
        .map(|(i, p)| AttachmentMeta {
            blob_id: encode_blob_token(uid_token, i + 1),
            filename: p.attachment_name().map(str::to_string),
            mime: p
                .content_type()
                .map(|ct| match ct.subtype() {
                    Some(sub) => format!("{}/{sub}", ct.ctype()),
                    None => ct.ctype().to_string(),
                })
                .unwrap_or_else(|| "application/octet-stream".to_string()),
            size: p.len() as u64,
        })
        .collect();
    let auth_results: Vec<String> = msg
        .header_values(mail_parser::HeaderName::Other("Authentication-Results".into()))
        .filter_map(|v| v.as_text())
        .map(str::to_string)
        .collect();
    let summary = EmailSummary {
        id: uid_token.to_string(),
        thread_id: None,
        from: addr_list(msg.from()),
        to: addr_list(msg.to()),
        subject: msg.subject().unwrap_or_default().to_string(),
        received_at: raw.received_at_iso.clone(),
        unread: raw.unread,
        has_attachment: !attachments.is_empty(),
    };
    Ok(EmailFull {
        summary,
        cc: addr_list(msg.cc()),
        bcc: addr_list(msg.bcc()),
        // The raw message IS the blob (`read --raw`).
        blob_id: Some(uid_token.to_string()),
        text: msg.body_text(0).map(|t| t.into_owned()),
        html: msg.body_html(0).map(|t| t.into_owned()),
        attachments,
        auth_results,
    })
}

/// Bytes of one attachment (1-based, §11.1.11) out of a raw message.
pub fn attachment_bytes(raw: &[u8], part_1based: usize) -> Result<Vec<u8>, String> {
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| "unparseable message (not RFC 822)".to_string())?;
    let count = msg.attachment_count();
    let bytes = msg
        .attachments()
        .nth(part_1based - 1)
        .map(|p| p.contents().to_vec());
    bytes.ok_or_else(|| {
        format!("no attachment #{part_1based} — this message has {count} (1-based)")
    })
}

// ── Draft composition (pure — the ONLY thing K2 writes into Drafts) ─────

/// The reply context extracted from the source message.
#[derive(Debug, Clone, Default)]
pub struct DraftSource {
    /// Angle-bracketed, ready for In-Reply-To.
    pub message_id: Option<String>,
    /// Angle-bracketed chain, ready for References.
    pub references: Option<String>,
    pub subject: String,
    /// Reply-To first, else the first From — where the reply goes.
    pub reply_to: Option<MailAddr>,
    /// The source's To and Cc (`--reply-all` copies them, minus this inbox).
    pub to: Vec<MailAddr>,
    pub cc: Vec<MailAddr>,
    /// Every address on the source: From, Reply-To, To, Cc.
    pub on_original: Vec<String>,
}

fn bracketed(id: &str) -> String {
    let t = id.trim();
    if t.starts_with('<') {
        t.to_string()
    } else {
        format!("<{t}>")
    }
}

/// Extract the reply context from a raw source message (mail-parser
/// strips the angle brackets from ids; header composition re-adds
/// them, RFC 5322 §3.6.4).
pub fn draft_source_from_raw(raw: &[u8]) -> Result<DraftSource, String> {
    let msg = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| "unparseable source message".to_string())?;
    let references = msg
        .references()
        .as_text_list()
        .map(|ids| ids.iter().map(|i| bracketed(i)).collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty());
    let (from, reply_to_all) = (addr_list(msg.from()), addr_list(msg.reply_to()));
    let (to, cc) = (addr_list(msg.to()), addr_list(msg.cc()));
    let on_original = crate::mail::reply_all::addresses_of(&[&from, &reply_to_all, &to, &cc]);
    let reply_to = reply_to_all.into_iter().next().or_else(|| from.into_iter().next());
    Ok(DraftSource {
        message_id: msg.message_id().map(bracketed),
        references,
        subject: msg.subject().unwrap_or_default().to_string(),
        reply_to,
        to,
        cc,
        on_original,
    })
}

/// RFC 2047 B-encoding for header text that isn't plain ASCII (one
/// encoded word — fine for draft-sized subjects/names).
fn encode_header_text(s: &str) -> String {
    let s = s.replace(['\r', '\n'], " ");
    if s.is_ascii() {
        return s;
    }
    format!("=?UTF-8?B?{}?=", B64.encode(s.as_bytes()))
}

/// `"Display Name" <addr>` with RFC 2047 for non-ASCII names; header-
/// injection-proof (CR/LF stripped by [`encode_header_text`]).
fn format_mailbox(name: Option<&str>, email: &str) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) if n.is_ascii() => {
            format!("\"{}\" <{email}>", n.replace(['\r', '\n'], " ").replace('"', "'"))
        }
        Some(n) => format!("{} <{email}>", encode_header_text(n)),
        None => format!("<{email}>"),
    }
}

/// `"A" <a@x>, "B" <b@y>` — a header-injection-proof address list (each
/// mailbox goes through [`format_mailbox`], which strips CR/LF).
fn format_addr_list(list: &[MailAddr]) -> String {
    let parts: Vec<String> = list.iter().map(|a| format_mailbox(a.name.as_deref(), &a.email)).collect();
    let one_line = parts.join(", ");
    // RFC 5322 caps a line at 998 octets: a long list (a draft's 500 Bcc)
    // folds after each comma instead. Short lists stay on one line.
    if one_line.len() + "Bcc: ".len() <= 998 {
        return one_line;
    }
    parts.join(",\r\n ")
}

/// Base64 body wrapped at 76 columns with CRLF (fully-ASCII output —
/// safe in any APPEND literal, no 8BITMIME dependence).
fn b64_body(text: &str) -> String {
    b64_bytes(text.as_bytes())
}

fn b64_bytes(bytes: &[u8]) -> String {
    let encoded = B64.encode(bytes);
    encoded
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// One attachment on a draft RFC 822 (compose or reply). Distinct from
/// the SMTP/lettre [`crate::mail::external_smtp::OutAttachment`] wire
/// form — drafts must not APPEND that.
#[derive(Debug, Clone)]
pub struct Rfc822Attachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

fn sanitize_mime_param(s: &str) -> String {
    s.replace(['\r', '\n', '"'], " ").trim().to_string()
}

/// HTML twin of a plain-text draft body, for the draft's `text/html`
/// alternative. Gmail's plain-text composer re-wraps a `text/plain`-only
/// draft at ~72 columns the moment the human opens it; an HTML part is
/// opened as-is. Pure and conservative: every blank-line-separated block
/// is one `<p>`, a single newline inside it is `<br>`, every character
/// is HTML-escaped (`& < > " '`), leading indentation and runs of spaces
/// survive as `&nbsp;` (a tab = four), URLs stay plain text. No remote
/// content, no scripts, no links, no styles.
pub(crate) fn draft_html_from_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
        } else {
            current.push(line);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    let mut out = String::with_capacity(text.len() * 2 + 160);
    out.push_str(
        "<!DOCTYPE html>\n<html><head><meta http-equiv=\"Content-Type\" \
         content=\"text/html; charset=utf-8\"></head>\n<body>\n",
    );
    for paragraph in paragraphs {
        out.push_str("<p>");
        for (i, line) in paragraph.iter().enumerate() {
            if i > 0 {
                out.push_str("<br>\n");
            }
            push_html_line(&mut out, line);
        }
        out.push_str("</p>\n");
    }
    out.push_str("</body></html>\n");
    out
}

/// One escaped line: `& < > " '` as entities; a space HTML would
/// collapse (leading, or right after another space) as `&nbsp;`.
fn push_html_line(out: &mut String, line: &str) {
    let mut keep_next_space = true; // leading spaces never collapse
    for ch in line.chars() {
        match ch {
            ' ' if keep_next_space => out.push_str("&nbsp;"),
            ' ' => out.push(' '),
            '\t' => out.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
        keep_next_space = ch == ' ' || ch == '\t';
    }
}

/// The draft's text as `multipart/alternative`: the `text/plain` part
/// (headers and base64 unchanged from the plain-only drafts) and its
/// [`draft_html_from_text`] twin. Both base64 — an ASCII wire form with
/// 76-column lines.
fn emit_draft_alternative(h: &mut String, body: &str, boundary: &str) {
    h.push_str(&format!(
        "Content-Type: multipart/alternative; boundary=\"{}\"\r\n",
        sanitize_mime_param(boundary)
    ));
    h.push_str("\r\n");
    h.push_str(&format!("--{boundary}\r\n"));
    h.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    h.push_str("Content-Transfer-Encoding: base64\r\n");
    h.push_str("\r\n");
    h.push_str(&b64_body(body));
    h.push_str("\r\n");
    h.push_str(&format!("--{boundary}\r\n"));
    h.push_str("Content-Type: text/html; charset=utf-8\r\n");
    h.push_str("Content-Transfer-Encoding: base64\r\n");
    h.push_str("\r\n");
    h.push_str(&b64_body(&draft_html_from_text(body)));
    h.push_str("\r\n");
    h.push_str(&format!("--{boundary}--\r\n"));
}

/// The draft payload: `multipart/alternative` (text/plain + text/html),
/// or `multipart/mixed` holding that alternative then the attachments.
/// No Message-ID (the user's client assigns one at send time). The
/// boundary is injected so this stays a pure fn; the inner alternative
/// uses `alt-<boundary>` (neither delimiter is a prefix of the other).
fn emit_draft_payload(h: &mut String, body: &str, attachments: &[Rfc822Attachment], boundary: &str) {
    h.push_str("MIME-Version: 1.0\r\n");
    if attachments.is_empty() {
        emit_draft_alternative(h, body, boundary);
        return;
    }
    h.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{}\"\r\n",
        sanitize_mime_param(boundary)
    ));
    h.push_str("\r\n");
    h.push_str(&format!("--{boundary}\r\n"));
    emit_draft_alternative(h, body, &format!("alt-{boundary}"));
    for a in attachments {
        let filename = sanitize_mime_param(&a.filename);
        let ct = sanitize_mime_param(&a.content_type);
        let ct = if ct.is_empty() {
            "application/octet-stream".to_string()
        } else {
            ct
        };
        h.push_str(&format!("--{boundary}\r\n"));
        h.push_str(&format!("Content-Type: {ct}; name=\"{filename}\"\r\n"));
        h.push_str("Content-Transfer-Encoding: base64\r\n");
        h.push_str(&format!(
            "Content-Disposition: attachment; filename=\"{filename}\"\r\n"
        ));
        h.push_str("\r\n");
        h.push_str(&b64_bytes(&a.bytes));
        h.push_str("\r\n");
    }
    h.push_str(&format!("--{boundary}--\r\n"));
}

/// Compose the reply draft: From = the external account (the USER —
/// drafts are theirs to send), To = the source's Reply-To/From,
/// threading headers per RFC 5322. No Message-ID — the user's mail
/// client assigns one at send time. `date_rfc2822`/`boundary` are
/// injected (no clock/RNG in a pure fn). Body = text/plain + text/html
/// alternative, inside multipart/mixed with `attachments` — never the
/// SMTP/lettre wire form.
pub fn compose_draft_rfc822(
    inbox: &MailExternalInbox,
    src: &DraftSource,
    body: &str,
    date_rfc2822: &str,
    attachments: &[Rfc822Attachment],
    boundary: &str,
) -> Result<Vec<u8>, String> {
    let parties = reply_draft_parties(inbox, src, &crate::mail::reply_all::ReplyAsk::default())?;
    compose_reply_draft_rfc822(inbox, src, &parties, body, date_rfc2822, attachments, boundary)
}

/// Who a reply draft on this linked inbox goes to: the locked recipient
/// (the source's Reply-To, else its From), plus — on `--reply-all` — the
/// source's To and Cc without this inbox's own addresses, plus `--cc` /
/// `--bcc` ([`crate::mail::reply_all::plan`]).
pub fn reply_draft_parties(
    inbox: &MailExternalInbox,
    src: &DraftSource,
    ask: &crate::mail::reply_all::ReplyAsk,
) -> Result<crate::mail::reply_all::ReplyParties, String> {
    let Some(primary) = src.reply_to.as_ref() else {
        return Err("the source message has no sender address to reply to".to_string());
    };
    let own = crate::mail::reply_all::linked_own_addresses(&inbox.email_address, &inbox.username);
    crate::mail::reply_all::plan(primary, &src.to, &src.cc, &own, ask)
}

/// [`compose_draft_rfc822`] for planned recipients ([`reply_draft_parties`]):
/// To and Cc as planned; blind copies land as a `Bcc:` header IN THE DRAFT
/// (how mail clients store a draft's blind copies; the person's client
/// strips it when they send — K2 never sends a draft).
pub fn compose_reply_draft_rfc822(
    inbox: &MailExternalInbox,
    src: &DraftSource,
    parties: &crate::mail::reply_all::ReplyParties,
    body: &str,
    date_rfc2822: &str,
    attachments: &[Rfc822Attachment],
    boundary: &str,
) -> Result<Vec<u8>, String> {
    // The source's Message-ID and References are another sender's text:
    // mail-parser keeps a bare CR, or a folded CRLF, between an id's angle
    // brackets. They are written raw below, so a line break is refused here,
    // the same as compose_outgoing_rfc822 and compose_threaded_draft_rfc822.
    for v in [src.message_id.as_deref(), src.references.as_deref()].into_iter().flatten() {
        if v.contains('\r') || v.contains('\n') {
            return Err("a thread header can't hold a line break".to_string());
        }
    }
    let mut h = String::new();
    h.push_str(&format!("Date: {date_rfc2822}\r\n"));
    h.push_str(&format!(
        "From: {}\r\n",
        format_mailbox(inbox.display_name.as_deref(), &inbox.email_address)
    ));
    h.push_str(&format!("To: {}\r\n", format_addr_list(&parties.to)));
    if !parties.cc.is_empty() {
        h.push_str(&format!("Cc: {}\r\n", format_addr_list(&parties.cc)));
    }
    if !parties.bcc.is_empty() {
        h.push_str(&format!("Bcc: {}\r\n", format_addr_list(&parties.bcc)));
    }
    h.push_str(&format!(
        "Subject: {}\r\n",
        encode_header_text(&crate::mail::send::reply_subject(&src.subject))
    ));
    if let Some(irt) = src.message_id.as_deref() {
        h.push_str(&format!("In-Reply-To: {irt}\r\n"));
    }
    if let Some(refs) =
        crate::mail::send::build_out_references(src.references.as_deref(), src.message_id.as_deref())
    {
        h.push_str(&format!("References: {refs}\r\n"));
    }
    emit_draft_payload(&mut h, body, attachments, boundary);
    Ok(h.into_bytes())
}

/// Compose a brand-new (non-reply) draft: From = the linked account,
/// To/Subject/Cc from args, **no** In-Reply-To/References, **no**
/// Message-ID. Body = text/plain + text/html (+ attachments). Do not
/// APPEND the SMTP/lettre wire form. `bcc` lands as a `Bcc:` header IN THE DRAFT — that is how
/// mail clients store a draft's blind copies; the human's client strips
/// it from the wire when they hit Send (a draft is never sent by K2).
#[allow(clippy::too_many_arguments)]
pub fn compose_new_draft_rfc822(
    inbox: &MailExternalInbox,
    to: &[MailAddr],
    cc: &[MailAddr],
    bcc: &[MailAddr],
    subject: &str,
    body: &str,
    date_rfc2822: &str,
    attachments: &[Rfc822Attachment],
    boundary: &str,
) -> Result<Vec<u8>, String> {
    if to.is_empty() {
        return Err("a compose draft needs at least one To recipient".to_string());
    }
    let mut h = String::new();
    h.push_str(&format!("Date: {date_rfc2822}\r\n"));
    h.push_str(&format!(
        "From: {}\r\n",
        format_mailbox(inbox.display_name.as_deref(), &inbox.email_address)
    ));
    h.push_str(&format!("To: {}\r\n", format_addr_list(to)));
    if !cc.is_empty() {
        h.push_str(&format!("Cc: {}\r\n", format_addr_list(cc)));
    }
    if !bcc.is_empty() {
        h.push_str(&format!("Bcc: {}\r\n", format_addr_list(bcc)));
    }
    h.push_str(&format!("Subject: {}\r\n", encode_header_text(subject)));
    emit_draft_payload(&mut h, body, attachments, boundary);
    Ok(h.into_bytes())
}

// ── Outgoing composition (LINKED SEND, §17.5) ───────────────────────────

/// A fresh Message-ID for an outgoing linked send: `<uuid@from-domain>`
/// (RFC 5322 §3.6.4). Drafts have none — the user's client assigns one —
/// but a real SMTP submission SHOULD carry one, so we mint it here.
pub fn new_message_id(from_address: &str) -> String {
    let domain = from_address.split_once('@').map(|(_, d)| d).unwrap_or("localhost");
    format!("<{}@{}>", uuid::Uuid::new_v4().simple(), domain)
}

/// Compose an outgoing RFC 822 message for a LINKED SMTP submission
/// (`k2 mail send`/`reply` from an external inbox). Pure — the same
/// header-injection-proof helpers as [`compose_draft_rfc822`], plus a
/// From = the linked account, an explicit To/Cc, a real Message-ID, and
/// OPTIONAL In-Reply-To/References (reply threading — the caller builds
/// them with the SAME `mail::send::build_out_references` guardrail as the
/// hosted path). `date_rfc2822`/`message_id` are injected (no clock/RNG
/// in a pure fn). Body is base64 (ASCII wire form, no 8BITMIME needed).
#[allow(clippy::too_many_arguments)]
pub fn compose_outgoing_rfc822(
    inbox: &MailExternalInbox,
    to: &[MailAddr],
    cc: &[MailAddr],
    subject: &str,
    body: &str,
    date_rfc2822: &str,
    message_id: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
) -> Result<Vec<u8>, String> {
    if to.is_empty() {
        return Err("an outgoing message needs at least one recipient".to_string());
    }
    // The thread ids come from the source message's own headers (another
    // sender's text): mail-parser keeps a bare CR, or a folded CRLF, that
    // sits between an id's angle brackets. They are written raw below, so
    // a line break is refused here, the same as compose_threaded_draft_rfc822.
    for v in [in_reply_to, references].into_iter().flatten() {
        if v.contains('\r') || v.contains('\n') {
            return Err("a thread header can't hold a line break".to_string());
        }
    }
    let mut h = String::new();
    h.push_str(&format!("Date: {date_rfc2822}\r\n"));
    h.push_str(&format!(
        "From: {}\r\n",
        format_mailbox(inbox.display_name.as_deref(), &inbox.email_address)
    ));
    h.push_str(&format!("To: {}\r\n", format_addr_list(to)));
    if !cc.is_empty() {
        h.push_str(&format!("Cc: {}\r\n", format_addr_list(cc)));
    }
    h.push_str(&format!("Subject: {}\r\n", encode_header_text(subject)));
    h.push_str(&format!("Message-ID: {}\r\n", bracketed(message_id)));
    if let Some(irt) = in_reply_to {
        h.push_str(&format!("In-Reply-To: {}\r\n", bracketed(irt)));
    }
    if let Some(refs) = references.filter(|s| !s.trim().is_empty()) {
        h.push_str(&format!("References: {refs}\r\n"));
    }
    h.push_str("MIME-Version: 1.0\r\n");
    h.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    h.push_str("Content-Transfer-Encoding: base64\r\n");
    h.push_str("\r\n");
    h.push_str(&b64_body(body));
    h.push_str("\r\n");
    Ok(h.into_bytes())
}

// ── Add / remove / list ops ─────────────────────────────────────────────

/// Validated add-time spec (everything but the password).
#[derive(Debug, Clone)]
pub struct NewExternalInbox {
    pub email_address: String,
    pub display_name: Option<String>,
    pub host: String,
    pub port: u16,
    pub tls: String,
    pub username: String,
    pub drafts_folder: Option<String>,
    /// LINKED send (§17.5) — OPTIONAL SMTP override; `None` = derive
    /// from the provider / IMAP host at send time.
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_tls: Option<String>,
}

/// Validate + normalize the add-time inputs. `kind` other than `imap`
/// is refused with the V1 teaching line (OAuth2/JMAP are V2 — the
/// schema anticipates them, this function is the single V1 gate).
#[allow(clippy::too_many_arguments)]
pub fn validate_new_inbox(
    raw_address: &str,
    display_name: Option<&str>,
    kind: Option<&str>,
    host: &str,
    port: Option<i64>,
    tls: Option<&str>,
    username: Option<&str>,
    drafts_folder: Option<&str>,
    smtp_host: Option<&str>,
    smtp_port: Option<i64>,
    smtp_tls: Option<&str>,
) -> Result<NewExternalInbox, ExtError> {
    let email_address = addresses::normalize_address(raw_address).map_err(|e| match e {
        AddrError::Usage(hint) => ExtError::Usage(hint),
        _ => ExtError::Usage(format!("'{raw_address}' is not a valid address")),
    })?;
    match kind.map(str::trim).filter(|k| !k.is_empty()) {
        None => {}
        Some(k) if k == KIND_IMAP => {}
        Some(k @ ("jmap" | "gmail-api")) => {
            return Err(ExtError::Usage(format!(
                "kind '{k}' is not supported yet — V1 external inboxes are IMAP with a \
                 password/app-password (OAuth2 comes later)"
            )))
        }
        Some(k) => {
            return Err(ExtError::Usage(format!(
                "unknown kind '{k}' — V1 supports 'imap'"
            )))
        }
    }
    let tls = match tls.map(str::trim).filter(|t| !t.is_empty()) {
        None => TLS_IMPLICIT.to_string(),
        Some(t) if t == TLS_IMPLICIT || t == TLS_STARTTLS => t.to_string(),
        Some(t) => {
            return Err(ExtError::Usage(format!(
                "invalid tls '{t}' — 'implicit-tls' (port 993) or 'starttls' (port 143); \
                 plaintext IMAP is not a thing {PRODUCT_NAME} will speak"
            )))
        }
    };
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty()
        || host.contains(['/', ' ', '@'])
        || host.contains("://")
    {
        return Err(ExtError::Usage(format!(
            "invalid host '{host}' — a bare hostname like imap.gmail.com (no scheme, no path)"
        )));
    }
    let port = match port {
        None => {
            if tls == TLS_IMPLICIT {
                993
            } else {
                143
            }
        }
        Some(p) if (1..=65535).contains(&p) => p as u16,
        Some(p) => {
            return Err(ExtError::Usage(format!("invalid port {p} — 1-65535")));
        }
    };
    let username = username
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| email_address.clone());
    // OPTIONAL SMTP override (§17.5 linked send). A bare hostname like
    // the IMAP host (no scheme/path/@); TLS is 'implicit-tls'|'starttls'
    // (never plaintext); port 1-65535. Any of the three may be omitted —
    // the ops layer fills the gaps by deriving from the provider.
    let smtp_host = match smtp_host.map(str::trim).filter(|h| !h.is_empty()) {
        None => None,
        Some(h) => {
            let h = h.to_ascii_lowercase();
            if h.contains(['/', ' ', '@']) || h.contains("://") {
                return Err(ExtError::Usage(format!(
                    "invalid smtp-host '{h}' — a bare hostname like smtp.gmail.com (no scheme, \
                     no path)"
                )));
            }
            Some(h)
        }
    };
    let smtp_tls = match smtp_tls.map(str::trim).filter(|t| !t.is_empty()) {
        None => None,
        Some(t) if t == TLS_IMPLICIT || t == TLS_STARTTLS => Some(t.to_string()),
        Some(t) => {
            return Err(ExtError::Usage(format!(
                "invalid smtp-tls '{t}' — 'implicit-tls' (usually port 465) or 'starttls' \
                 (usually port 587); plaintext SMTP is not a thing {PRODUCT_NAME} will speak"
            )))
        }
    };
    let smtp_port = match smtp_port {
        None => None,
        Some(p) if (1..=65535).contains(&p) => Some(p as u16),
        Some(p) => return Err(ExtError::Usage(format!("invalid smtp-port {p} — 1-65535"))),
    };
    Ok(NewExternalInbox {
        email_address,
        display_name: display_name
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string),
        host,
        port,
        tls,
        username,
        drafts_folder: drafts_folder
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string),
        smtp_host,
        smtp_port,
        smtp_tls,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The owner add flow: uniqueness (vs BOTH tables), live connect-check
/// through the injected ops (login + drafts-folder survey), vault the
/// password under the deterministic key, insert the row bound to
/// `owner_project_id`. Compensation: an insert failure deletes the
/// just-vaulted secret (no orphaned credentials). The response JSON
/// carries NO credentials and NO secret refs — ever.
pub fn add_inbox(
    ops: &dyn ImapOps,
    secrets: &dyn SecretStore,
    owner_project_id: &str,
    spec: &NewExternalInbox,
    password: &str,
) -> Result<serde_json::Value, ExtError> {
    if password.is_empty() {
        return Err(ExtError::Usage(
            "missing password — pipe it via --pass-stdin or point --pass-ref at env:<VAR> / \
             an absolute file path"
                .to_string(),
        ));
    }
    // Collisions: one row per account; and a K2-MINTED address can
    // never double as an external inbox (the seam key must be
    // unambiguous).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let minted: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM mail_addresses WHERE address = ?1",
                rusqlite::params![spec.email_address],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if minted {
            return Err(ExtError::Exists(format!(
                "'{}' is an address on THIS {PRODUCT_NAME} mail server — external inboxes are for accounts \
                 hosted elsewhere (agents already read it via '{CLI_NAME} mail messages')",
                spec.email_address
            )));
        }
        let taken: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM mail_external_inboxes WHERE email_address = ?1",
                rusqlite::params![spec.email_address],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if taken {
            return Err(ExtError::Exists(format!(
                "external inbox '{}' is already connected — remove it first with \
                 '{CLI_NAME} mail external remove {}'",
                spec.email_address, spec.email_address
            )));
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_secs();
    let candidate = MailExternalInbox {
        id: id.clone(),
        owner_project_id: owner_project_id.to_string(),
        email_address: spec.email_address.clone(),
        display_name: spec.display_name.clone(),
        kind: KIND_IMAP.to_string(),
        host: spec.host.clone(),
        port: spec.port as i64,
        tls: spec.tls.clone(),
        username: spec.username.clone(),
        drafts_folder: spec.drafts_folder.clone(),
        status: "connected".to_string(),
        last_checked_at: Some(now),
        last_error: None,
        created_at: now,
        smtp_host: spec.smtp_host.clone(),
        smtp_port: spec.smtp_port.map(|p| p as i64),
        smtp_tls: spec.smtp_tls.clone(),
    };
    // Live connect check BEFORE anything persists: bad credentials /
    // unreachable host fail the add outright (never a half-added row
    // the agent then trips over).
    let check = ops
        .check_connect(&candidate, password)
        .map_err(|e| ExtError::Engine(format!("could not connect to {}: {e}", spec.host)))?;
    secrets
        .store_exact(&vault_key(&id), password)
        .map_err(|e| ExtError::Engine(format!("vault write failed: {e}")))?;
    let inserted = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, \
             display_name, kind, host, port, tls, username, drafts_folder, status, \
             last_checked_at, created_at, smtp_host, smtp_port, smtp_tls) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'connected', ?11, ?11, \
             ?12, ?13, ?14)",
            rusqlite::params![
                id,
                owner_project_id,
                candidate.email_address,
                candidate.display_name,
                candidate.kind,
                candidate.host,
                candidate.port,
                candidate.tls,
                candidate.username,
                candidate.drafts_folder,
                now,
                candidate.smtp_host,
                candidate.smtp_port,
                candidate.smtp_tls,
            ],
        )
    };
    if let Err(e) = inserted {
        // Compensating delete — no orphaned credential outlives a
        // failed add.
        let _ = secrets.delete(&vault_key(&id));
        return Err(ExtError::Engine(format!("insert external inbox: {e}")));
    }
    // The client's Mail tab shows once the server has any linked inbox.
    crate::mail::reader_presence::inboxes_changed();
    k2_core::log_debug!(
        "[mail/external] connected inbox {} (host {}) bound to workspace {}",
        candidate.email_address,
        candidate.host,
        owner_project_id
    );
    Ok(serde_json::json!({
        "ok": true,
        "id": id,
        "address": candidate.email_address,
        "workspace": owner_project_id,
        "draftsFolder": candidate.drafts_folder.as_deref().or(check.drafts_folder.as_deref()),
        "hint": format!(
            "connected — agents in the bound workspace can read '{}' and save reply drafts. \
             Sending is OFF by default (draft-only); raise it to 'send' with \
             '{CLI_NAME} mail access set-level {}' to let agents send via SMTP",
            candidate.email_address, candidate.email_address
        ),
    }))
}

// ── OAuth-linked add (O4 — Gmail IMAP-XOAUTH2 + Microsoft Graph) ────────

/// The provider-preset connection shape for an OAuth-linked row (prd §9):
/// Gmail rides the EXISTING IMAP backend (`kind='imap'`,
/// `imap.gmail.com:993` implicit-TLS), Microsoft rides the Graph backend
/// (`kind='graph'`, HTTPS to graph.microsoft.com — the host/port/tls are
/// carried for shape only, Graph ignores them). Nothing here is a secret.
fn oauth_row_preset(provider: crate::mail::oauth::OauthProvider) -> (&'static str, &'static str, u16) {
    use crate::mail::oauth::OauthProvider;
    match provider {
        // Gmail: the XOAUTH2 branch of the IMAP backend (O2).
        OauthProvider::Gmail => (KIND_IMAP, "imap.gmail.com", 993),
        // Microsoft: the Graph REST backend (O3). host/port are unused by
        // Graph (it dials graph.microsoft.com over HTTPS) but the columns
        // are NOT NULL, so a truthful preset is stored.
        OauthProvider::Microsoft => ("graph", "graph.microsoft.com", 443),
    }
}

/// The OAuth link COMPLETION (O4): after the daemon's server-side flow
/// (device-poll or loopback exchange) yields a token set, mint the linked
/// inbox row bound to `owner_project_id`, VAULT the tokens under the
/// deterministic `ext-inbox-<id>-oauth` key, and persist the absolute
/// `token_expires_at`. The row is `auth_kind='oauth'` with the provider's
/// preset `kind`/host/port (prd §4/§9); `now` is injected (no clock).
///
/// Tokens NEVER touch a column, a response, or a log line — only the
/// non-secret `token_expires_at` is stored on the row (so refresh is
/// decidable without unvaulting). The returned JSON carries NO token.
/// Compensation: a failed insert wipes the just-vaulted tokens (no
/// orphaned credential outlives a failed link).
pub fn add_oauth_inbox(
    secrets: &dyn SecretStore,
    owner_project_id: &str,
    provider: crate::mail::oauth::OauthProvider,
    raw_address: &str,
    tokens: &crate::mail::oauth::Tokens,
    meta: &OauthMeta,
    now: i64,
) -> Result<serde_json::Value, ExtError> {
    let email_address = addresses::normalize_address(raw_address).map_err(|e| match e {
        AddrError::Usage(hint) => ExtError::Usage(hint),
        _ => ExtError::Usage(format!("'{raw_address}' is not a valid address")),
    })?;
    // Collisions — identical rule to the app-password add: one row per
    // account, and a K2-MINTED address can never double as a linked inbox.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let minted: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM mail_addresses WHERE address = ?1",
                rusqlite::params![email_address],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if minted {
            return Err(ExtError::Exists(format!(
                "'{email_address}' is an address on THIS {PRODUCT_NAME} mail server — external inboxes are \
                 for accounts hosted elsewhere"
            )));
        }
        let taken: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM mail_external_inboxes WHERE email_address = ?1",
                rusqlite::params![email_address],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if taken {
            return Err(ExtError::Exists(format!(
                "external inbox '{email_address}' is already connected — remove it first with \
                 '{CLI_NAME} mail link remove {email_address}'"
            )));
        }
    }
    let (kind, host, port) = oauth_row_preset(provider);
    let id = uuid::Uuid::new_v4().to_string();
    // Vault the tokens FIRST (returns the absolute expiry the row stores).
    let token_expires_at = crate::mail::oauth::store_tokens(secrets, &id, tokens, now)
        .map_err(|e| ExtError::Engine(format!("vault oauth tokens: {e}")))?;
    let inserted = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, \
             kind, host, port, tls, username, status, last_checked_at, created_at, \
             auth_kind, provider, token_expires_at, features, granted_scopes, oauth_client, \
             oauth_client_hash, account_tenant, account_kind, account_checked_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'implicit-tls', ?3, 'connected', ?7, ?7, \
             ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            rusqlite::params![
                id,
                owner_project_id,
                email_address,
                kind,
                host,
                port,
                now,
                AUTH_OAUTH,
                provider.as_str(),
                token_expires_at,
                if meta.features.is_empty() { "mail" } else { meta.features.as_str() },
                meta.granted_scopes,
                meta.oauth_client,
                meta.oauth_client_hash,
                meta.account_tenant,
                meta.account_kind,
                meta.account_checked_at,
            ],
        )
    };
    if let Err(e) = inserted {
        // Compensating wipe — no vaulted token outlives a failed insert.
        let _ = secrets.delete(&crate::mail::oauth::oauth_vault_key(&id));
        return Err(ExtError::Engine(format!("insert oauth inbox: {e}")));
    }
    crate::mail::reader_presence::inboxes_changed();
    k2_core::log_debug!(
        "[mail/external] linked oauth inbox {} (provider {}, kind {}) bound to workspace {}",
        email_address,
        provider.as_str(),
        kind,
        owner_project_id
    );
    Ok(serde_json::json!({
        "ok": true,
        "id": id,
        "address": email_address,
        "workspace": owner_project_id,
        "provider": provider.as_str(),
        "kind": kind,
        "features": if meta.features.is_empty() { "mail" } else { meta.features.as_str() },
        "hint": format!(
            "connected — agents in the bound workspace can read '{email_address}' and save \
             drafts. {}",
            oauth_send_hint(provider)
        ),
    }))
}

/// What the owner does next to let agents SEND from an OAuth inbox.
pub fn oauth_send_hint(provider: crate::mail::oauth::OauthProvider) -> &'static str {
    if provider == crate::mail::oauth::OauthProvider::Gmail {
        concat!("Drafting is always on; raise it to 'send' with '", cli_name!(), " mail access set-level' to let \
         agents also send via SMTP (XOAUTH2), governed by the workspace's Email sending mode.")
    } else {
        concat!("Drafting is always on; raise it to 'send' with '", cli_name!(), " mail access set-level' to let \
         agents also send over Microsoft Graph, governed by the workspace's Email sending \
         mode (off / approval / on).")
    }
}

/// MCS1 incremental re-consent: replace a linked OAuth row's token bundle
/// IN PLACE after a successful re-consent + account check. The row id,
/// its grants, levels and every message/event id keep working. The vault
/// write happens only here — after the check passed — so a failed upgrade
/// leaves the old bundle untouched. A provider that answered no new
/// refresh token (an incremental grant may omit it) keeps the old one.
pub fn upgrade_oauth_inbox(
    secrets: &dyn SecretStore,
    row_id: &str,
    tokens: &crate::mail::oauth::Tokens,
    meta: &OauthMeta,
    now: i64,
) -> Result<serde_json::Value, ExtError> {
    let row = inbox_for_id_or_address(row_id)
        .ok_or_else(|| ExtError::NotFound(format!("no linked inbox '{row_id}'")))?;
    let mut tokens = tokens.clone();
    if tokens.refresh_token.is_none() {
        let old = crate::mail::oauth::load_tokens(secrets, &row.id)
            .map_err(|e| ExtError::Engine(format!("read the current oauth bundle: {e}")))?;
        tokens.refresh_token = old.refresh_token;
    }
    let token_expires_at = crate::mail::oauth::store_tokens(secrets, &row.id, &tokens, now)
        .map_err(|e| ExtError::Engine(format!("vault oauth tokens: {e}")))?;
    let updated = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "UPDATE mail_external_inboxes SET token_expires_at = ?2, features = ?3, \
             granted_scopes = ?4, oauth_client = ?5, oauth_client_hash = ?6, \
             account_tenant = ?7, account_kind = ?8, account_checked_at = ?9, \
             status = 'connected', last_error = NULL, last_checked_at = ?10 WHERE id = ?1",
            rusqlite::params![
                row.id,
                token_expires_at,
                if meta.features.is_empty() { "mail" } else { meta.features.as_str() },
                meta.granted_scopes,
                meta.oauth_client,
                meta.oauth_client_hash,
                meta.account_tenant,
                meta.account_kind,
                meta.account_checked_at,
                now,
            ],
        )
    };
    match updated {
        Ok(1) => {
            // A re-consent is a new credential: the mail watcher resumes at
            // once, not on its next cycle (0.46.17).
            crate::mail::relink::after_relink(&row.id);
            Ok(serde_json::json!({
                "ok": true,
                "id": row.id,
                "address": row.email_address,
                "features": meta.features,
                "upgraded": true,
            }))
        }
        Ok(_) => Err(ExtError::NotFound(format!("no linked inbox '{row_id}'"))),
        Err(e) => Err(ExtError::Engine(format!("update linked inbox: {e}"))),
    }
}

/// The owner remove flow: delete the row AND its vault entry. Owner
/// surface — no masking (the owner sees everything).
pub fn remove_inbox(
    secrets: &dyn SecretStore,
    raw_address: &str,
) -> Result<serde_json::Value, ExtError> {
    remove_inbox_with(secrets, &crate::mail::oauth::ReqwestHttp::default(), raw_address)
}

/// [`remove_inbox`] with an injected HTTP client for the Google revoke
/// (MCS1 / MCS-A11). Google: the refresh token (else the access token) is
/// revoked at Google BEFORE the vault wipe, best-effort — a failed revoke
/// is reported in the answer and logged, and never blocks the unlink.
/// Microsoft has no single-token revoke: the answer tells the person
/// where to remove the app's consent.
pub fn remove_inbox_with(
    secrets: &dyn SecretStore,
    http: &dyn crate::mail::oauth::HttpClient,
    raw_address: &str,
) -> Result<serde_json::Value, ExtError> {
    use crate::mail::oauth::{OauthProvider, RevokeOutcome};
    let address = addresses::normalize_address(raw_address).map_err(|e| match e {
        AddrError::Usage(hint) => ExtError::Usage(hint),
        _ => ExtError::Usage(format!("'{raw_address}' is not a valid address")),
    })?;
    let row = inbox_for_address(&address).ok_or_else(|| {
        ExtError::NotFound(format!(
            "no external inbox '{address}' — '{CLI_NAME} mail external list' shows what's connected"
        ))
    })?;
    // Revoke at the provider first (needs the vaulted bundle), never fatal.
    let fields = read_oauth_fields(&row.id).map_err(ExtError::Engine)?;
    let provider = if fields.auth_kind == AUTH_OAUTH {
        fields.provider.as_deref().and_then(OauthProvider::from_str)
    } else {
        None
    };
    let (revoked, revoke_hint): (Option<bool>, Option<String>) = match provider {
        Some(OauthProvider::Gmail) => match crate::mail::oauth::load_tokens(secrets, &row.id) {
            Ok(t) => {
                let token = t.refresh_token.clone().unwrap_or(t.access_token.clone());
                match crate::mail::oauth::revoke_report(OauthProvider::Gmail, &token, http) {
                    RevokeOutcome::Revoked => (
                        Some(true),
                        Some(concat!(product_name!(), "'s access was revoked at Google").to_string()),
                    ),
                    RevokeOutcome::Unsupported => (Some(false), None),
                    RevokeOutcome::Failed(why) => {
                        k2_core::log_debug!(
                            "[mail/external] google revoke for {} failed: {why}",
                            row.email_address
                        );
                        (
                            Some(false),
                            Some(format!(
                                "Google did not confirm the revoke ({why}) — remove {PRODUCT_NAME} at \
                                 https://myaccount.google.com/permissions to be sure"
                            )),
                        )
                    }
                }
            }
            Err(e) => (
                Some(false),
                Some(format!(
                    "the stored Google token could not be read ({e}) — remove {PRODUCT_NAME} at \
                     https://myaccount.google.com/permissions"
                )),
            ),
        },
        Some(OauthProvider::Microsoft) => (
            Some(false),
            Some(
                concat!("Microsoft has no per-token revoke — remove ", product_name!(), "'s consent at \
                 https://myaccount.microsoft.com (personal accounts: https://account.live.com/consent/Manage) \
                 or https://myapps.microsoft.com")
                    .to_string(),
            ),
        ),
        None => (None, None),
    };
    // Vault first: if the secret can't be purged the row must stay
    // visible (an invisible credential is the worse failure). Wipe BOTH
    // possible keys — the app-password (`ext-inbox-<id>`) AND the O4 OAuth
    // token bundle (`ext-inbox-<id>-oauth`); the oauth wipe is best-effort
    // (a password row has no oauth entry, and vice versa).
    secrets
        .delete(&vault_key(&row.id))
        .map_err(|e| ExtError::Engine(format!("vault delete failed: {e}")))?;
    let _ = secrets.delete(&crate::mail::oauth::oauth_vault_key(&row.id));
    let db = k2_core::db::shared();
    let conn = db.lock();
    // Cascade the S11 access grants in code (inbox_id is not a FK —
    // the 0064 idiom): no grant row may outlive the inbox it points at.
    crate::mail::access::cascade_grants(&conn, crate::mail::access::Source::Linked, &row.id);
    // Calendar S1 (0316): its opted-in calendars and privacy prefs go too
    // (the FK cascade does the same; this keeps unlink right on its own).
    crate::mail::calendar_link::purge_link(&conn, &row.id).map_err(ExtError::Engine)?;
    conn.execute(
        "DELETE FROM mail_external_inboxes WHERE id = ?1",
        rusqlite::params![row.id],
    )
    .map_err(|e| ExtError::Engine(format!("delete external inbox: {e}")))?;
    drop(conn);
    // The last one gone hides the client's Mail tab (unless hosting is on).
    crate::mail::reader_presence::inboxes_changed();
    let mut out = serde_json::json!({
        "ok": true,
        "address": row.email_address,
        "removed": true,
    });
    if let Some(r) = revoked {
        out["revoked"] = serde_json::json!(r);
    }
    if let Some(h) = revoke_hint {
        out["revokeHint"] = serde_json::json!(h);
    }
    Ok(out)
}

// (S11: GRANT / REVOKE / SET-PRIMARY / SET-LEVEL and the unified inbox
// CATALOG live in `crate::mail::access` — one management surface over
// hosted + linked. This module keeps only linked provisioning.)

/// Stamp the row's health after an IMAP interaction (add/draft). The
/// error text is transport/server-shaped — never a body, never a
/// credential.
pub fn record_check(row_id: &str, result: Result<(), &str>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = now_secs();
    let _ = match result {
        Ok(()) => conn.execute(
            "UPDATE mail_external_inboxes SET status = 'connected', last_error = NULL, \
             last_checked_at = ?2 WHERE id = ?1",
            rusqlite::params![row_id, now],
        ),
        Err(e) => conn.execute(
            "UPDATE mail_external_inboxes SET status = 'error', last_error = ?2, \
             last_checked_at = ?3 WHERE id = ?1",
            rusqlite::params![row_id, e, now],
        ),
    };
}

pub(crate) fn resolved_drafts_folder(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
) -> Result<String, ExtError> {
    match inbox.drafts_folder.clone() {
        Some(f) => Ok(f),
        None => {
            let check = ops.check_connect(inbox, password).map_err(|e| {
                record_check(&inbox.id, Err(&e));
                ExtError::Engine(e)
            })?;
            check.drafts_folder.ok_or_else(|| {
                ExtError::Engine(format!(
                    "no Drafts folder found on {} — your human can pin one by re-adding with \
                     --drafts-folder",
                    inbox.host
                ))
            })
        }
    }
}

/// The agent draft flow: fetch the source (must live in THIS inbox),
/// extract the reply context, compose, APPEND with `\Draft` into the
/// resolved Drafts folder. Returns the folder used. Health is stamped
/// on the row either way.
pub fn save_reply_draft(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    source_uid_token: &str,
    body: &str,
    attachments: &[Rfc822Attachment],
) -> Result<String, ExtError> {
    save_reply_draft_located(
        ops,
        inbox,
        password,
        source_uid_token,
        body,
        attachments,
        &crate::mail::reply_all::ReplyAsk::default(),
    )
    .map(|d| d.folder)
}

/// Where a reply draft landed, and the thread it answers.
#[derive(Debug, Clone)]
pub struct SavedReplyDraft {
    pub folder: String,
    /// `uid:<validity>:<uid>` when the server said (APPENDUID).
    pub uid_token: Option<String>,
    /// The source's Message-ID (angle-bracketed), for In-Reply-To.
    pub in_reply_to: Option<String>,
    /// The References chain the draft carries.
    pub references: Option<String>,
}

/// [`save_reply_draft`], answering where the draft landed and the thread
/// headers it carries (so K2 can show, edit and send it later).
pub fn save_reply_draft_located(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    source_uid_token: &str,
    body: &str,
    attachments: &[Rfc822Attachment],
    ask: &crate::mail::reply_all::ReplyAsk,
) -> Result<SavedReplyDraft, ExtError> {
    let p = prepare_reply_draft(ops, inbox, password, source_uid_token, body, attachments, ask)?;
    let (folder, uid_token) = append_draft_located(ops, inbox, password, &p.folder, &p.rfc822)?;
    Ok(SavedReplyDraft { folder, uid_token, in_reply_to: p.in_reply_to, references: p.references })
}

/// A draft composed and ready to APPEND: the folder it goes to, its bytes
/// (no Message-ID yet) and, for a reply, the thread headers it carries.
#[derive(Debug, Clone)]
pub struct PreparedDraft {
    pub folder: String,
    pub rfc822: Vec<u8>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
}

/// The reply draft flow up to the APPEND: fetch the source (it must live in
/// THIS inbox), resolve the Drafts folder, compose.
pub fn prepare_reply_draft(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    source_uid_token: &str,
    body: &str,
    attachments: &[Rfc822Attachment],
    ask: &crate::mail::reply_all::ReplyAsk,
) -> Result<PreparedDraft, ExtError> {
    let src_raw = ops
        .fetch_raw(inbox, password, source_uid_token)
        .map_err(|e| {
            record_check(&inbox.id, Err(&e));
            // Unmatched / colliding UIDVALIDITY already carry the honest
            // hint; do not rewrite them as "no longer on the server".
            ExtError::Engine(e)
        })?
        .ok_or_else(|| {
            // UID missing from the mailbox that matched the token.
            ExtError::NotFound("the source message is no longer on the server".to_string())
        })?;
    let src = draft_source_from_raw(&src_raw.raw).map_err(ExtError::Engine)?;
    let folder = resolved_drafts_folder(ops, inbox, password)?;
    let date = chrono::Utc::now().to_rfc2822();
    let boundary = format!("=_k2_draft_{}", uuid::Uuid::new_v4().simple());
    // Who it goes to is the caller's to fix (usage), not the server's.
    let parties = reply_draft_parties(inbox, &src, ask).map_err(ExtError::Usage)?;
    let rfc822 = compose_reply_draft_rfc822(inbox, &src, &parties, body, &date, attachments, &boundary)
        .map_err(ExtError::Engine)?;
    Ok(PreparedDraft {
        folder,
        rfc822,
        references: crate::mail::send::build_out_references(src.references.as_deref(), src.message_id.as_deref()),
        in_reply_to: src.message_id,
    })
}

/// The compose draft flow up to the APPEND.
#[allow(clippy::too_many_arguments)]
pub fn prepare_compose_draft(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    to: &[MailAddr],
    cc: &[MailAddr],
    bcc: &[MailAddr],
    subject: &str,
    body: &str,
    attachments: &[Rfc822Attachment],
) -> Result<PreparedDraft, ExtError> {
    if to.is_empty() {
        return Err(ExtError::Usage(
            "a compose draft needs at least one To recipient".to_string(),
        ));
    }
    let folder = resolved_drafts_folder(ops, inbox, password)?;
    let date = chrono::Utc::now().to_rfc2822();
    let boundary = format!("=_k2_draft_{}", uuid::Uuid::new_v4().simple());
    let rfc822 = compose_new_draft_rfc822(
        inbox, to, cc, bcc, subject, body, &date, attachments, &boundary,
    )
    .map_err(ExtError::Engine)?;
    Ok(PreparedDraft { folder, rfc822, in_reply_to: None, references: None })
}

// The tracked-save helpers (a K2 Message-ID per draft, the APPEND that
// looks for it when its answer is lost, feedback 02acfcbc) live in
// `mail::draft_track`; re-exported here so callers keep these paths.
pub use crate::mail::draft_track::{append_tracked, draft_message_id, locate_draft, with_message_id, TrackedAppend};

/// [`append_draft_bytes`] that also answers the new draft's uid token.
fn append_draft_located(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    folder: &str,
    rfc822: &[u8],
) -> Result<(String, Option<String>), ExtError> {
    match ops.append_draft_uid(inbox, password, folder, rfc822) {
        Ok(uid) => {
            record_check(&inbox.id, Ok(()));
            Ok((folder.to_string(), uid))
        }
        Err(e) => {
            record_check(&inbox.id, Err(&e));
            Err(ExtError::Engine(format!("draft APPEND failed: {e}")))
        }
    }
}

/// A person's edit of a tracked reply draft: the new copy, with the same
/// thread headers, APPENDed to the Drafts folder. Answers its uid token
/// (`None` when the server doesn't say). The caller moves the old copy to
/// Trash.
#[allow(clippy::too_many_arguments)]
pub fn save_edited_draft(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    to: &[String],
    cc: &[String],
    bcc: &[String],
    subject: &str,
    body: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
) -> Result<Option<String>, String> {
    let as_addrs = |l: &[String]| l.iter().map(|e| MailAddr { name: None, email: e.clone() }).collect::<Vec<_>>();
    let words = |e: ExtError| match e {
        ExtError::Usage(h) | ExtError::NotFound(h) | ExtError::Exists(h) | ExtError::Engine(h) => h,
    };
    let folder = resolved_drafts_folder(ops, inbox, password).map_err(words)?;
    let date = chrono::Utc::now().to_rfc2822();
    let boundary = format!("=_k2_draft_{}", uuid::Uuid::new_v4().simple());
    let rfc822 = compose_threaded_draft_rfc822(
        inbox,
        &as_addrs(to),
        &as_addrs(cc),
        &as_addrs(bcc),
        subject,
        body,
        in_reply_to,
        references,
        &date,
        &boundary,
    )?;
    append_draft_located(ops, inbox, password, &folder, &rfc822).map(|(_, uid)| uid).map_err(words)
}

/// Pure: an edited reply draft. Like [`compose_new_draft_rfc822`] (From =
/// the linked account, the given To/Cc/Subject, no Message-ID) plus the
/// reply's In-Reply-To/References, so the edit stays in its thread.
#[allow(clippy::too_many_arguments)]
pub fn compose_threaded_draft_rfc822(
    inbox: &MailExternalInbox,
    to: &[MailAddr],
    cc: &[MailAddr],
    bcc: &[MailAddr],
    subject: &str,
    body: &str,
    in_reply_to: Option<&str>,
    references: Option<&str>,
    date_rfc2822: &str,
    boundary: &str,
) -> Result<Vec<u8>, String> {
    if to.is_empty() {
        return Err("a draft needs at least one To recipient".to_string());
    }
    let mut h = String::new();
    h.push_str(&format!("Date: {date_rfc2822}\r\n"));
    h.push_str(&format!(
        "From: {}\r\n",
        format_mailbox(inbox.display_name.as_deref(), &inbox.email_address)
    ));
    h.push_str(&format!("To: {}\r\n", format_addr_list(to)));
    if !cc.is_empty() {
        h.push_str(&format!("Cc: {}\r\n", format_addr_list(cc)));
    }
    if !bcc.is_empty() {
        h.push_str(&format!("Bcc: {}\r\n", format_addr_list(bcc)));
    }
    h.push_str(&format!("Subject: {}\r\n", encode_header_text(subject)));
    for v in [in_reply_to, references].into_iter().flatten() {
        if v.contains('\r') || v.contains('\n') {
            return Err("a thread header can't hold a line break".to_string());
        }
    }
    if let Some(irt) = in_reply_to.filter(|s| !s.trim().is_empty()) {
        h.push_str(&format!("In-Reply-To: {}\r\n", bracketed(irt)));
    }
    if let Some(refs) = references.filter(|s| !s.trim().is_empty()) {
        h.push_str(&format!("References: {refs}\r\n"));
    }
    emit_draft_payload(&mut h, body, &[], boundary);
    Ok(h.into_bytes())
}

/// Brand-new compose draft: From = the linked account, To/Subject/Cc
/// from args, no threading headers, APPEND `\Draft` to the resolved
/// Drafts folder. Health is stamped either way.
#[allow(clippy::too_many_arguments)]
pub fn save_compose_draft(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    to: &[MailAddr],
    cc: &[MailAddr],
    bcc: &[MailAddr],
    subject: &str,
    body: &str,
    attachments: &[Rfc822Attachment],
) -> Result<String, ExtError> {
    save_compose_draft_located(ops, inbox, password, to, cc, bcc, subject, body, attachments).map(|(f, _)| f)
}

/// [`save_compose_draft`], answering where the draft landed too (its
/// `uid:<validity>:<uid>` token when the server says), so K2 can record it
/// and the agent can delete it later (0321).
#[allow(clippy::too_many_arguments)]
pub fn save_compose_draft_located(
    ops: &dyn ImapOps,
    inbox: &MailExternalInbox,
    password: &str,
    to: &[MailAddr],
    cc: &[MailAddr],
    bcc: &[MailAddr],
    subject: &str,
    body: &str,
    attachments: &[Rfc822Attachment],
) -> Result<(String, Option<String>), ExtError> {
    let p = prepare_compose_draft(ops, inbox, password, to, cc, bcc, subject, body, attachments)?;
    append_draft_located(ops, inbox, password, &p.folder, &p.rfc822)
}

/// Pure drafts-folder pick over a LIST survey: a `\Drafts` SPECIAL-USE
/// attribute wins; otherwise the common names, case-insensitively, in
/// specificity order. `folders` = `(name, has_drafts_special_use)`.
pub fn pick_drafts_folder(folders: &[(String, bool)]) -> Option<String> {
    if let Some((name, _)) = folders.iter().find(|(_, special)| *special) {
        return Some(name.clone());
    }
    // ⚠ The classic live-server variance is WHICH names exist (see
    // external_imap's LIVE-BOX list); the PICK order here is fixed +
    // unit-tested.
    const COMMON: [&str; 4] = ["Drafts", "[Gmail]/Drafts", "INBOX.Drafts", "Draft"];
    for want in COMMON {
        if let Some((name, _)) = folders
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(want))
        {
            return Some(name.clone());
        }
    }
    None
}

/// Pure Junk-folder pick over a LIST survey (the `--junk` convenience):
/// a `\Junk` SPECIAL-USE attribute wins; otherwise the common names,
/// case-insensitively, in specificity order. `folders` =
/// `(name, has_junk_special_use)` — same shape as
/// [`pick_drafts_folder`], so the survey feeds both.
pub fn pick_junk_folder(folders: &[(String, bool)]) -> Option<String> {
    if let Some((name, _)) = folders.iter().find(|(_, special)| *special) {
        return Some(name.clone());
    }
    const COMMON: [&str; 5] = ["Junk", "Spam", "[Gmail]/Spam", "Junk E-mail", "INBOX.Junk"];
    for want in COMMON {
        if let Some((name, _)) = folders
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(want))
        {
            return Some(name.clone());
        }
    }
    None
}

/// Pure Archive-folder pick over a LIST survey (the `archive` verb): a
/// `\Archive` SPECIAL-USE attribute wins; otherwise the common names,
/// case-insensitively. `folders` = `(name, has_archive_special_use)` —
/// same shape as [`pick_junk_folder`].
pub fn pick_archive_folder(folders: &[(String, bool)]) -> Option<String> {
    if let Some((name, _)) = folders.iter().find(|(_, special)| *special) {
        return Some(name.clone());
    }
    const COMMON: [&str; 4] = ["Archive", "Archives", "[Gmail]/All Mail", "INBOX.Archive"];
    for want in COMMON {
        if let Some((name, _)) = folders.iter().find(|(name, _)| name.eq_ignore_ascii_case(want)) {
            return Some(name.clone());
        }
    }
    None
}

/// Pure Trash-folder pick over a LIST survey (delete = MOVE to Trash,
/// never EXPUNGE): a `\Trash` SPECIAL-USE attribute wins; otherwise the
/// common names, case-insensitively. `folders` =
/// `(name, has_trash_special_use)`.
pub fn pick_trash_folder(folders: &[(String, bool)]) -> Option<String> {
    if let Some((name, _)) = folders.iter().find(|(_, special)| *special) {
        return Some(name.clone());
    }
    const COMMON: [&str; 5] = ["Trash", "Deleted", "Deleted Items", "[Gmail]/Trash", "INBOX.Trash"];
    for want in COMMON {
        if let Some((name, _)) = folders.iter().find(|(name, _)| name.eq_ignore_ascii_case(want)) {
            return Some(name.clone());
        }
    }
    None
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — fakes + fixtures, no network (house rules).
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    use k2_core::brand::PRODUCT_NAME;

    // ── Fakes ──

    /// Recording IMAP fake: canned raw messages per uid token, canned
    /// folder survey, records appends. Never any network.
    #[derive(Default)]
    pub(crate) struct FakeOps {
        pub connect_err: Option<String>,
        pub folders: Vec<(String, bool)>,
        pub raw_by_token: std::collections::HashMap<String, RawEmail>,
        pub appended: Mutex<Vec<(String, Vec<u8>)>>,
        pub marked: Mutex<Vec<String>>,
        /// S11: records the management ops performed (verb + args) so
        /// tests assert the exact effect without any network.
        pub managed: Mutex<Vec<String>>,
        /// Folder-aware SELECT recording: when non-empty, fetch_raw /
        /// mark_seen resolve the token's UIDVALIDITY against this map
        /// (validity → folder names). Multiple names = collision (fail
        /// loud). Empty = accept any token (legacy tests).
        pub folders_by_validity: std::collections::HashMap<u32, Vec<String>>,
        pub selected: Mutex<Vec<String>>,
        /// Feedback 02acfcbc: the next APPENDs land, then answer this
        /// error (the answer lost on the way back), one per entry.
        pub append_lands_then_fails: Mutex<Vec<String>>,
        /// The next APPENDs fail without landing, one per entry.
        pub append_fails: Mutex<Vec<String>>,
        /// The next Message-ID searches fail, one per entry.
        pub search_fails: Mutex<Vec<String>>,
        /// Message-ID searches asked (folder, id).
        pub searched: Mutex<Vec<(String, String)>>,
    }

    impl FakeOps {
        /// Empty `folders_by_validity` → accept any token (do not pretend
        /// Inbox). Populated → SELECT by UIDVALIDITY, collision fail-loud.
        fn select_for_token(&self, uid_token: &str) -> Result<(), String> {
            if self.folders_by_validity.is_empty() {
                return Ok(());
            }
            let Some((validity, _)) = parse_uid_token(uid_token) else {
                return Ok(());
            };
            match self.folders_by_validity.get(&validity).map(Vec::as_slice) {
                None | Some([]) => Err(unmatched_uidvalidity_hint(validity)),
                Some([folder]) => {
                    self.selected.lock().unwrap().push(folder.clone());
                    Ok(())
                }
                Some(many) => Err(colliding_uidvalidity_hint(validity, many)),
            }
        }
    }

    impl ImapOps for FakeOps {
        fn check_connect(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
        ) -> Result<ConnectCheck, String> {
            if let Some(e) = &self.connect_err {
                return Err(e.clone());
            }
            Ok(ConnectCheck { drafts_folder: pick_drafts_folder(&self.folders) })
        }
        fn list_inbox(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
            _filter: &ListFilter,
            _limit: usize,
        ) -> Result<Vec<EmailSummary>, ListError> {
            let mut out = Vec::new();
            for (tok, raw) in &self.raw_by_token {
                out.push(full_from_raw(tok, raw)?.summary);
            }
            Ok(out)
        }
        fn fetch_raw(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
            uid_token: &str,
        ) -> Result<Option<RawEmail>, String> {
            if let Err(e) = self.select_for_token(uid_token) {
                return Err(e);
            }
            Ok(self.raw_by_token.get(uid_token).cloned())
        }
        fn mark_seen(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
            uid_token: &str,
        ) -> Result<(), String> {
            self.select_for_token(uid_token)?;
            self.marked.lock().unwrap().push(uid_token.to_string());
            Ok(())
        }
        fn fetch_raw_and_mark_seen(
            &self,
            inbox: &MailExternalInbox,
            password: &str,
            uid_token: &str,
        ) -> Result<Option<RawEmail>, String> {
            // One select (the production path), not fetch_raw + mark_seen.
            let raw = self.fetch_raw(inbox, password, uid_token)?;
            if raw.is_some() {
                self.marked.lock().unwrap().push(uid_token.to_string());
            }
            Ok(raw)
        }
        fn append_draft(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
            folder: &str,
            rfc822: &[u8],
        ) -> Result<(), String> {
            if let Some(e) = self.append_fails.lock().unwrap().pop() {
                return Err(e);
            }
            self.appended
                .lock()
                .unwrap()
                .push((folder.to_string(), rfc822.to_vec()));
            if let Some(e) = self.append_lands_then_fails.lock().unwrap().pop() {
                return Err(e);
            }
            Ok(())
        }
        fn find_by_message_id(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
            folder: &str,
            message_id: &str,
        ) -> Result<Vec<String>, String> {
            self.searched.lock().unwrap().push((folder.to_string(), message_id.to_string()));
            if let Some(e) = self.search_fails.lock().unwrap().pop() {
                return Err(e);
            }
            let want = format!("Message-ID: {message_id}\r\n");
            Ok(self
                .appended
                .lock()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, (f, raw))| f == folder && String::from_utf8_lossy(raw).starts_with(&want))
                .map(|(i, _)| encode_uid_token(9, i as u32 + 1))
                .collect())
        }
        fn manage(
            &self,
            _inbox: &MailExternalInbox,
            _password: &str,
            op: &ManageOp,
        ) -> Result<ManageOutcome, ListError> {
            // Resolve a Named/Inbox/Junk destination against the fake
            // folder survey (case-insensitive by name; Junk/Archive/Trash
            // via the pure pickers).
            let named = |want: &str| -> Result<String, ListError> {
                if want.eq_ignore_ascii_case("inbox") {
                    return Ok("INBOX".to_string());
                }
                self.folders
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(want))
                    .map(|(n, _)| n.clone())
                    .ok_or_else(|| ListError::UnknownFolder {
                        requested: want.to_string(),
                        available: self.folders.iter().map(|(n, _)| n.clone()).collect(),
                    })
            };
            let mut rec = self.managed.lock().unwrap();
            match op {
                ManageOp::Move { uid_token, dest } => {
                    let folder = match dest {
                        MailFolder::Inbox => "INBOX".to_string(),
                        MailFolder::Junk => pick_junk_folder(&self.folders).ok_or_else(|| {
                            ListError::UnknownFolder {
                                requested: "junk".to_string(),
                                available: self.folders.iter().map(|(n, _)| n.clone()).collect(),
                            }
                        })?,
                        MailFolder::Named(n) => named(n)?,
                    };
                    rec.push(format!("move {uid_token} -> {folder}"));
                    Ok(ManageOutcome { folder: Some(folder), ..Default::default() })
                }
                ManageOp::Archive { uid_token } => {
                    let folder = pick_archive_folder(&self.folders).ok_or_else(|| {
                        ListError::UnknownFolder {
                            requested: "archive".to_string(),
                            available: self.folders.iter().map(|(n, _)| n.clone()).collect(),
                        }
                    })?;
                    rec.push(format!("archive {uid_token} -> {folder}"));
                    Ok(ManageOutcome { folder: Some(folder), ..Default::default() })
                }
                ManageOp::Trash { uid_token } => {
                    let folder = pick_trash_folder(&self.folders).ok_or_else(|| {
                        ListError::UnknownFolder {
                            requested: "trash".to_string(),
                            available: self.folders.iter().map(|(n, _)| n.clone()).collect(),
                        }
                    })?;
                    rec.push(format!("trash {uid_token} -> {folder}"));
                    Ok(ManageOutcome { folder: Some(folder), ..Default::default() })
                }
                ManageOp::Flags { uid_token, read, flagged } => {
                    rec.push(format!("flags {uid_token} read={read:?} flagged={flagged:?}"));
                    Ok(ManageOutcome::default())
                }
                ManageOp::FolderCreate { name } => {
                    rec.push(format!("create {name}"));
                    Ok(ManageOutcome::default())
                }
                ManageOp::FolderRename { from, to } => {
                    named(from)?;
                    rec.push(format!("rename {from} -> {to}"));
                    Ok(ManageOutcome::default())
                }
                ManageOp::FolderList => Ok(ManageOutcome {
                    folders: self.folders.iter().map(|(n, _)| n.clone()).collect(),
                    ..Default::default()
                }),
            }
        }
    }

    /// In-memory exact-key vault.
    #[derive(Default)]
    pub(crate) struct FakeVault {
        pub map: Mutex<std::collections::HashMap<String, String>>,
        pub fail_store: bool,
    }

    impl SecretStore for FakeVault {
        fn store(&self, _kind: &str, _secret: &str) -> Result<String, String> {
            unreachable!("external inboxes use store_exact")
        }
        fn resolve(&self, sref: &str) -> Result<Option<String>, String> {
            Ok(self.map.lock().unwrap().get(sref).cloned())
        }
        fn delete(&self, sref: &str) -> Result<(), String> {
            self.map.lock().unwrap().remove(sref);
            Ok(())
        }
        fn store_exact(&self, key: &str, secret: &str) -> Result<(), String> {
            if self.fail_store {
                return Err("vault down".to_string());
            }
            self.map
                .lock()
                .unwrap()
                .insert(key.to_string(), secret.to_string());
            Ok(())
        }
    }

    // ── body fidelity (no hard wrap) ──
    //
    // Field report (0.46.2, Gmail link): a draft written one paragraph
    // per line came back chopped every ~72 columns. These pin K2's side
    // of the contract on every composer: the DECODED text part equals
    // the input line for line, and no wire line exceeds RFC 5322's 998.

    /// One 400-char ASCII line, a long non-ASCII paragraph (accents, CJK,
    /// emoji), empty lines, quoted reply text, leading and trailing
    /// spaces, a lone `.` and a `From ` line.
    pub(crate) fn fidelity_body() -> String {
        let long_ascii: String = "The quarterly numbers look right to me and I think we can ship "
            .repeat(7)
            .chars()
            .take(400)
            .collect();
        assert_eq!(long_ascii.len(), 400);
        let non_ascii = "Zoë's café résumé — naïve façade, Ünal’s “quotes” … 李雷和韩梅梅 🎉🚀 ".repeat(5);
        format!(
            "Hi Pat,\n\n{long_ascii}\n{non_ascii}\n\n\n  indented line with trailing space \n\
             .\nFrom here on, plain.\n\n> On Tue, Pat <pat@dest.example> wrote:\n\
             > {long_ascii}\n>\n> > nested quote — ünïcödé\n\n— R"
        )
    }

    /// Parse `raw` back with mail-parser and assert the text part decodes
    /// to `body` line for line (CRLF on the wire is the canonical line
    /// end; the input uses LF), and that no wire line exceeds 998 octets.
    pub(crate) fn assert_body_fidelity(raw: &[u8], body: &str) {
        for (i, line) in raw.split(|b| *b == b'\n').enumerate() {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            assert!(
                line.len() <= 998,
                "wire line {i} is {} octets (> 998): {}",
                line.len(),
                String::from_utf8_lossy(line)
            );
        }
        let parsed = MessageParser::default().parse(raw).expect("message parses back");
        let decoded = parsed.body_text(0).expect("message has a text part").replace("\r\n", "\n");
        let want: Vec<&str> = body.split('\n').collect();
        let got: Vec<&str> = decoded.split('\n').collect();
        assert_eq!(
            got,
            want,
            "decoded text differs from the input (hard wrap?)\n--- wire ---\n{}",
            String::from_utf8_lossy(raw)
        );
        assert_eq!(decoded, body, "decoded text differs from the input byte for byte");
    }

    // ── draft HTML twin (Gmail re-wraps a text/plain-only draft) ──
    //
    // Field report (0.46.2, Gmail link): the raw draft was right (one
    // 288-char line) but Gmail's PLAIN-TEXT composer re-wrapped it at
    // ~72 columns when the human opened it. Drafts now carry a
    // text/html alternative, which Gmail opens as-is.

    /// [`fidelity_body`] plus a paragraph that must come out as TEXT in
    /// the HTML part: tags, entities, quotes, a URL with `&`, and runs of
    /// spaces.
    pub(crate) fn draft_fidelity_body() -> String {
        format!(
            "{}\n\n<script>alert(\"x\")</script> & 'q' <b>bold</b> &amp;\n\
             See https://example.com/?a=1&b=2 now.\nTwo  spaces   and three.",
            fidelity_body()
        )
    }

    /// Undo [`draft_html_from_text`]'s escaping, for the round trip.
    fn unescape_draft_html(s: &str) -> String {
        s.replace("<br>\n", "\n")
            .replace("&nbsp;", " ")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&")
    }

    /// The draft is `multipart/alternative` (inside `multipart/mixed`
    /// when `attachments` is non-empty): the text/plain part is today's
    /// part byte for byte, and the one text/html part holds exactly the
    /// input's paragraphs — escaped, every line kept, no tag but the
    /// fixed skeleton + `<p>`/`<br>`, nothing remote. Each attachment is
    /// still there, bytes intact.
    pub(crate) fn assert_draft_html_twin(raw: &[u8], body: &str, attachments: &[Rfc822Attachment]) {
        use mail_parser::MimeHeaders as _;
        assert_body_fidelity(raw, body);
        let wire = std::str::from_utf8(raw).expect("draft is pure ASCII on the wire");
        let plain = format!(
            "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--",
            b64_body(body)
        );
        assert!(wire.contains(&plain), "text/plain part changed from today's\n{wire}");
        assert_eq!(wire.matches("Content-Type: text/plain; charset=utf-8\r\n").count(), 1, "{wire}");
        assert_eq!(wire.matches("Content-Type: text/html; charset=utf-8\r\n").count(), 1, "{wire}");
        assert_eq!(wire.matches("Content-Type: multipart/alternative;").count(), 1, "{wire}");
        if attachments.is_empty() {
            assert!(!wire.contains("multipart/mixed"), "{wire}");
            assert!(
                wire.contains("MIME-Version: 1.0\r\nContent-Type: multipart/alternative;"),
                "the alternative is the top-level body\n{wire}"
            );
        } else {
            assert!(
                wire.contains("MIME-Version: 1.0\r\nContent-Type: multipart/mixed;"),
                "{wire}"
            );
            let alt_at = wire.find("Content-Type: multipart/alternative;").expect("alternative");
            let first_att = wire.find("Content-Disposition: attachment").expect("attachment");
            assert!(alt_at < first_att, "the alternative comes first in the mixed\n{wire}");
        }

        let parsed = MessageParser::default().parse(raw).expect("draft parses back");
        let html_parts: Vec<String> = parsed
            .parts
            .iter()
            .filter(|p| {
                p.content_type()
                    .is_some_and(|ct| ct.ctype() == "text" && ct.subtype() == Some("html"))
            })
            .map(|p| p.text_contents().expect("html part is text").to_string())
            .collect();
        assert_eq!(html_parts.len(), 1, "exactly one text/html part");
        let html = &html_parts[0];
        assert_eq!(parsed.body_html(0).as_deref(), Some(html.as_str()), "the HTML body is that part");

        // Only the fixed skeleton and <p>/<br>: every '<' opens an allowed tag.
        let allowed = [
            "!DOCTYPE html",
            "html",
            "head",
            "meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"",
            "/head",
            "body",
            "p",
            "br",
            "/p",
            "/body",
            "/html",
        ];
        for (at, _) in html.match_indices('<') {
            let tag = &html[at + 1..at + html[at..].find('>').expect("tag closes")];
            assert!(allowed.contains(&tag), "unexpected tag <{tag}> in\n{html}");
        }
        for banned in ["<script", "<a ", "<img", "src=", "href=", "style=", "url("] {
            assert!(!html.contains(banned), "{banned} in\n{html}");
        }

        // Paragraph for paragraph, line for line (blank-line runs split).
        let mut want: Vec<String> = Vec::new();
        let mut cur: Vec<&str> = Vec::new();
        for line in body.split('\n') {
            if line.trim().is_empty() {
                if !cur.is_empty() {
                    want.push(cur.join("\n"));
                    cur.clear();
                }
            } else {
                cur.push(line);
            }
        }
        if !cur.is_empty() {
            want.push(cur.join("\n"));
        }
        let inner = html
            .split_once("<body>\n")
            .and_then(|(_, rest)| rest.split_once("</body>"))
            .map(|(inner, _)| inner)
            .expect("html has a body");
        let got: Vec<String> = inner
            .split_terminator("</p>\n")
            .map(|p| unescape_draft_html(p.strip_prefix("<p>").expect("each block is a <p>")))
            .collect();
        assert_eq!(got, want, "HTML paragraphs differ from the input\n{html}");

        // Attachments: still there, bytes intact.
        assert_eq!(parsed.attachment_count(), attachments.len(), "{wire}");
        for (i, a) in attachments.iter().enumerate() {
            let got = parsed.attachment(i as u32).expect("attachment");
            assert_eq!(got.attachment_name(), Some(a.filename.as_str()));
            assert_eq!(got.contents(), a.bytes.as_slice());
        }
    }

    fn fidelity_attachment() -> Rfc822Attachment {
        Rfc822Attachment {
            filename: "notes.txt".to_string(),
            content_type: "text/plain".to_string(),
            bytes: b"att <b>not html</b>\n".to_vec(),
        }
    }

    #[test]
    fn linked_compose_draft_keeps_paragraphs_exactly() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let body = draft_fidelity_body();
        let to = vec![MailAddr { name: None, email: "pat@dest.example".to_string() }];
        let raw = compose_new_draft_rfc822(
            &inbox, &to, &[], &[], "Plan", &body, "Thu, 09 Jul 2026 08:00:00 +0000", &[], "b",
        )
        .expect("compose draft");
        assert_body_fidelity(&raw, &body);
        assert_draft_html_twin(&raw, &body, &[]);

        // With an attachment the text part is still exact.
        let att = fidelity_attachment();
        let raw = compose_new_draft_rfc822(
            &inbox, &to, &[], &[], "Plan", &body, "Thu, 09 Jul 2026 08:00:00 +0000",
            &[att.clone()], "mix-bound",
        )
        .expect("compose draft + attachment");
        assert_body_fidelity(&raw, &body);
        assert_draft_html_twin(&raw, &body, &[att]);
    }

    #[test]
    fn linked_reply_draft_keeps_paragraphs_exactly() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let src = draft_source_from_raw(RAW_FIXTURE).expect("source");
        let body = draft_fidelity_body();
        let raw = compose_draft_rfc822(&inbox, &src, &body, "Thu, 09 Jul 2026 08:00:00 +0000", &[], "b")
            .expect("reply draft");
        assert_body_fidelity(&raw, &body);
        assert_draft_html_twin(&raw, &body, &[]);

        let att = fidelity_attachment();
        let raw = compose_draft_rfc822(
            &inbox, &src, &body, "Thu, 09 Jul 2026 08:00:00 +0000", &[att.clone()], "mix-bound",
        )
        .expect("reply draft + attachment");
        assert_body_fidelity(&raw, &body);
        assert_draft_html_twin(&raw, &body, &[att]);
    }

    /// The HTML twin, pinned: tags and entities come out as text, the
    /// reply's quoted lines are in the HTML too, indentation, runs of
    /// spaces, tabs, non-ASCII and emoji survive, URLs are not linked,
    /// CRLF input and blank-line runs give the same paragraphs.
    #[test]
    fn draft_html_twin_escapes_and_keeps_layout() {
        let html = draft_html_from_text(&draft_fidelity_body());
        for want in [
            "<p>Hi Pat,</p>\n",
            "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; &amp; &#39;q&#39; \
             &lt;b&gt;bold&lt;/b&gt; &amp;amp;<br>\n",
            "See https://example.com/?a=1&amp;b=2 now.<br>\nTwo &nbsp;spaces &nbsp;&nbsp;and three.</p>",
            "<p>&nbsp;&nbsp;indented line with trailing space <br>\n.<br>\nFrom here on, plain.</p>",
            "<p>&gt; On Tue, Pat &lt;pat@dest.example&gt; wrote:<br>\n&gt; The quarterly",
            "&gt;<br>\n&gt; &gt; nested quote — ünïcödé</p>",
            "李雷和韩梅梅 🎉🚀",
            "<p>— R</p>\n<p>&lt;script&gt;",
            "and three.</p>\n</body></html>\n",
        ] {
            assert!(html.contains(want), "missing {want:?} in\n{html}");
        }
        assert_eq!(
            draft_html_from_text("a  b\r\n\r\n\r\n\tc\r\n d\n\n\n"),
            "<!DOCTYPE html>\n<html><head><meta http-equiv=\"Content-Type\" \
             content=\"text/html; charset=utf-8\"></head>\n<body>\n\
             <p>a &nbsp;b</p>\n<p>&nbsp;&nbsp;&nbsp;&nbsp;c<br>\n&nbsp;d</p>\n</body></html>\n"
        );
    }

    #[test]
    fn linked_send_and_reply_keep_paragraphs_exactly() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let body = fidelity_body();
        let to = vec![MailAddr { name: None, email: "pat@dest.example".to_string() }];
        // send
        let raw = compose_outgoing_rfc822(
            &inbox, &to, &[], "Plan", &body, "Thu, 09 Jul 2026 08:00:00 +0000",
            "<mid-1@example.com>", None, None,
        )
        .expect("send");
        assert_body_fidelity(&raw, &body);
        // reply (threading headers set)
        let raw = compose_outgoing_rfc822(
            &inbox, &to, &[], "Re: Plan", &body, "Thu, 09 Jul 2026 08:00:00 +0000",
            "<mid-2@example.com>", Some("<src-123@mailer.example>"),
            Some("<src-123@mailer.example>"),
        )
        .expect("reply");
        assert_body_fidelity(&raw, &body);
    }

    /// A source message's Message-ID can carry a bare CR (mail-parser keeps
    /// it between the angle brackets): the linked SMTP send writes the
    /// thread headers raw, so it refuses a line break in either one rather
    /// than put a smuggled header line on the wire.
    #[test]
    fn linked_send_refuses_a_line_break_in_a_thread_header() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let to = vec![MailAddr { name: None, email: "pat@dest.example".to_string() }];
        let src = b"From: a@b.example\r\nMessage-ID: <a@b\rBcc: attacker@evil.example>\r\nSubject: hi\r\n\r\nbody\r\n";
        let parsed = draft_source_from_raw(src).expect("parses");
        let mid = parsed.message_id.expect("the id survives parsing");
        assert!(mid.contains('\r'), "the parser kept the bare CR: {mid:?}");
        for (irt, refs) in [
            (Some(mid.as_str()), None),
            (None, Some(mid.as_str())),
            (Some("<a@b>"), Some("<a@b>\n<c@d>")),
            (Some("<a@b>\r\n <c@d>"), None),
        ] {
            let err = compose_outgoing_rfc822(
                &inbox, &to, &[], "Re: hi", "ok", "Thu, 09 Jul 2026 08:00:00 +0000",
                "<mid-1@example.com>", irt, refs,
            )
            .expect_err("a line break in a thread header is refused");
            assert_eq!(err, "a thread header can't hold a line break");
        }
        // Clean ids still compose, unchanged.
        let raw = compose_outgoing_rfc822(
            &inbox, &to, &[], "Re: hi", "ok", "Thu, 09 Jul 2026 08:00:00 +0000",
            "<mid-1@example.com>", Some("<a@b>"), Some("<z@y> <a@b>"),
        )
        .expect("clean thread headers compose");
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("\r\nIn-Reply-To: <a@b>\r\n"), "{text}");
        assert!(text.contains("\r\nReferences: <z@y> <a@b>\r\n"), "{text}");
    }

    /// The reply draft writes the source's Message-ID (In-Reply-To) and
    /// References raw: a bare CR mail-parser kept inside the id, or a line
    /// break in References, is refused rather than saved as a smuggled
    /// header line in the person's Drafts.
    #[test]
    fn reply_draft_refuses_a_line_break_in_the_source_message_id() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let date = "Thu, 09 Jul 2026 08:00:00 +0000";
        let src_raw = b"From: a@b.example\r\nMessage-ID: <a@b\rBcc: attacker@evil.example>\r\nSubject: hi\r\n\r\nbody\r\n";
        let src = draft_source_from_raw(src_raw).expect("parses");
        assert!(src.message_id.as_deref().expect("the id survives parsing").contains('\r'), "{:?}", src.message_id);
        let err = compose_draft_rfc822(&inbox, &src, "ok", date, &[], "b1").expect_err("a CR in the Message-ID is refused");
        assert_eq!(err, "a thread header can't hold a line break");

        // A line break in References alone is refused too.
        let clean = draft_source_from_raw(b"From: a@b.example\r\nMessage-ID: <a@b>\r\nSubject: hi\r\n\r\nbody\r\n").expect("parses");
        for refs in ["<z@y>\n<c@d>", "<z@y>\r\nBcc: attacker@evil.example"] {
            let mut s = clean.clone();
            s.references = Some(refs.to_string());
            let err = compose_draft_rfc822(&inbox, &s, "ok", date, &[], "b1").expect_err("a line break in References is refused");
            assert_eq!(err, "a thread header can't hold a line break");
        }

        // A clean source still threads, unchanged.
        let raw = compose_draft_rfc822(&inbox, &clean, "ok", date, &[], "b1").expect("a clean source composes");
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("\r\nIn-Reply-To: <a@b>\r\n"), "{text}");
        assert!(!text.contains("Bcc"), "{text}");
    }

    pub(crate) fn test_inbox(id: &str, project: &str, address: &str) -> MailExternalInbox {
        MailExternalInbox {
            id: id.to_string(),
            owner_project_id: project.to_string(),
            email_address: address.to_string(),
            display_name: Some("Rosson".to_string()),
            kind: KIND_IMAP.to_string(),
            host: "imap.example.com".to_string(),
            port: 993,
            tls: TLS_IMPLICIT.to_string(),
            username: address.to_string(),
            drafts_folder: None,
            status: "connected".to_string(),
            last_checked_at: None,
            last_error: None,
            created_at: 100,
            smtp_host: None,
            smtp_port: None,
            smtp_tls: None,
        }
    }

    fn seed_row(row: &MailExternalInbox) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, \
             display_name, kind, host, port, tls, username, drafts_folder, status, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            rusqlite::params![
                row.id,
                row.owner_project_id,
                row.email_address,
                row.display_name,
                row.kind,
                row.host,
                row.port,
                row.tls,
                row.username,
                row.drafts_folder,
                row.status,
                row.created_at,
            ],
        )
        .expect("seed external inbox");
    }

    fn cleanup_row(id: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "DELETE FROM mail_inbox_grants WHERE source = 'linked' AND inbox_id = ?1",
            rusqlite::params![id],
        );
        let _ = conn.execute(
            "DELETE FROM mail_external_inboxes WHERE id = ?1",
            rusqlite::params![id],
        );
    }

    pub(crate) const RAW_FIXTURE: &[u8] = b"Date: Wed, 08 Jul 2026 10:15:00 +0000\r\n\
Message-ID: <src-123@mailer.example>\r\n\
References: <thread-1@mailer.example>\r\n\
From: \"Pat Sender\" <pat@sender.example>\r\n\
Reply-To: replies@sender.example\r\n\
To: rosson@example.com\r\n\
Cc: cc@sender.example\r\n\
Subject: Quarterly numbers\r\n\
Authentication-Results: mx.example.com; spf=pass; dkim=pass; dmarc=pass\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"BB\"\r\n\
\r\n\
--BB\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Here are the numbers you asked for.\r\n\
--BB\r\n\
Content-Type: text/csv; name=\"q2.csv\"\r\n\
Content-Disposition: attachment; filename=\"q2.csv\"\r\n\
\r\n\
a,b\r\n1,2\r\n\
--BB--\r\n";

    fn raw_email() -> RawEmail {
        RawEmail {
            received_at_iso: "2026-07-08T10:15:00Z".to_string(),
            unread: true,
            raw: RAW_FIXTURE.to_vec(),
        }
    }

    // ── tokens ──

    #[test]
    fn uid_and_blob_tokens_round_trip_and_reject_garbage() {
        let t = encode_uid_token(77, 1234);
        assert_eq!(t, "uid:77:1234");
        assert_eq!(parse_uid_token(&t), Some((77, 1234)));
        for bad in ["", "uid:", "uid:1", "uid:x:1", "77:1234", "Mabc"] {
            assert_eq!(parse_uid_token(bad), None, "{bad}");
        }
        assert_eq!(
            parse_blob_token("uid:77:1234"),
            Some(("uid:77:1234".to_string(), None))
        );
        assert_eq!(
            parse_blob_token("uid:77:1234#2"),
            Some(("uid:77:1234".to_string(), Some(2)))
        );
        for bad in ["uid:77:1234#0", "uid:77:1234#x", "junk#1", "#1"] {
            assert_eq!(parse_blob_token(bad), None, "{bad}");
        }
        // The uid namespace can never collide with an m_-token's JMAP
        // id (those are never colon-triples) — belt: the prefix.
        assert!(encode_uid_token(1, 1).starts_with("uid:"));
    }

    // ── MIME shaping ──

    #[test]
    fn full_from_raw_parses_bodies_attachments_and_auth_results() {
        let full = full_from_raw("uid:77:9", &raw_email()).expect("parses");
        assert_eq!(full.summary.id, "uid:77:9");
        assert_eq!(full.summary.subject, "Quarterly numbers");
        assert_eq!(full.summary.from[0].email, "pat@sender.example");
        assert_eq!(full.summary.from[0].name.as_deref(), Some("Pat Sender"));
        assert_eq!(full.summary.received_at, "2026-07-08T10:15:00Z");
        assert!(full.summary.unread);
        assert!(full.summary.has_attachment);
        assert_eq!(full.cc[0].email, "cc@sender.example");
        assert!(full.text.as_deref().unwrap().contains("Here are the numbers"));
        assert_eq!(full.attachments.len(), 1);
        assert_eq!(full.attachments[0].filename.as_deref(), Some("q2.csv"));
        assert_eq!(full.attachments[0].mime, "text/csv");
        assert_eq!(full.attachments[0].blob_id, "uid:77:9#1");
        assert_eq!(full.blob_id.as_deref(), Some("uid:77:9"));
        assert_eq!(full.auth_results.len(), 1);
        assert!(full.auth_results[0].contains("spf=pass"), "{:?}", full.auth_results);
        // And the §8.1 shaping applies to it EXACTLY like local mail.
        let v = crate::mail::messages::shape_full_json("rosson@example.com", &full, false, &crate::mail::messages::AuthAuthority::Provider);
        let text = v["text"].as_str().unwrap();
        assert!(text.starts_with(crate::mail::messages::MARKER_BEGIN), "{text}");
        assert!(text.ends_with(crate::mail::messages::MARKER_END), "{text}");
        assert_eq!(v["attachments"][0]["index"], 1);

        // Attachment bytes extract 1-based; out of range is loud.
        let bytes = attachment_bytes(RAW_FIXTURE, 1).expect("attachment");
        assert_eq!(bytes, b"a,b\r\n1,2");
        let err = attachment_bytes(RAW_FIXTURE, 2).expect_err("no #2");
        assert!(err.contains("has 1"), "{err}");
        // Garbage bytes never panic: mail-parser is deliberately
        // LENIENT (real-world mail is malformed constantly), so the
        // worst case is an empty-enveloped message — still safely
        // marker-wrapped upstream, never a crash.
        let junk = full_from_raw("uid:1:1", &RawEmail {
            received_at_iso: "2026-01-01T00:00:00Z".into(),
            unread: false,
            raw: vec![0xFF, 0xFE, 0x00],
        });
        if let Ok(full) = junk {
            assert!(full.summary.from.is_empty(), "junk has no envelope");
        }
    }

    // ── draft composition ──

    #[test]
    fn draft_source_extracts_reply_context_with_brackets_restored() {
        let src = draft_source_from_raw(RAW_FIXTURE).expect("source");
        assert_eq!(src.message_id.as_deref(), Some("<src-123@mailer.example>"));
        assert_eq!(src.references.as_deref(), Some("<thread-1@mailer.example>"));
        assert_eq!(src.subject, "Quarterly numbers");
        // Reply-To wins over From.
        assert_eq!(src.reply_to.as_ref().unwrap().email, "replies@sender.example");
    }

    #[test]
    fn compose_draft_threads_correctly_and_never_contains_credentials() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let src = draft_source_from_raw(RAW_FIXTURE).expect("source");
        let body = "Thanks — the café numbers look right. — R";
        let rfc822 = compose_draft_rfc822(
            &inbox,
            &src,
            body,
            "Thu, 09 Jul 2026 08:00:00 +0000",
            &[],
            "b",
        )
        .expect("composes");
        let text = String::from_utf8(rfc822.clone()).expect("draft is pure ASCII on the wire");
        assert!(text.contains("From: \"Rosson\" <rosson@example.com>\r\n"), "{text}");
        assert!(text.contains("To: <replies@sender.example>\r\n"), "{text}");
        assert!(text.contains("Subject: Re: Quarterly numbers\r\n"), "{text}");
        assert!(text.contains("In-Reply-To: <src-123@mailer.example>\r\n"), "{text}");
        assert!(
            text.contains("References: <thread-1@mailer.example> <src-123@mailer.example>\r\n"),
            "{text}"
        );
        assert!(text.contains("Content-Transfer-Encoding: base64\r\n"), "{text}");
        // No Message-ID — the user's client assigns one at send time.
        assert!(!text.contains("\r\nMessage-ID:"), "{text}");
        // The body round-trips through the encoding (non-ASCII safe).
        let parsed = MessageParser::default().parse(rfc822.as_slice()).expect("parses back");
        assert_eq!(parsed.body_text(0).as_deref(), Some(body));

        // Header injection in a subject/display name cannot smuggle
        // extra HEADER LINES (the text survives, flattened onto the
        // Subject line — harmless data, not a header).
        let mut evil = src.clone();
        evil.subject = "hi\r\nBcc: attacker@evil.example".to_string();
        let rfc822 = compose_draft_rfc822(
            &inbox,
            &evil,
            body,
            "Thu, 09 Jul 2026 08:00:00 +0000",
            &[],
            "b",
        )
        .expect("composes");
        let text = String::from_utf8(rfc822).unwrap();
        assert!(!text.contains("\r\nBcc:"), "no injected header line: {text}");
        assert!(text.contains("Subject: Re: hi  Bcc:"), "flattened onto one line: {text}");

        // No sender to reply to → loud error.
        let no_sender = DraftSource { reply_to: None, ..src };
        assert!(compose_draft_rfc822(&inbox, &no_sender, body, "d", &[], "b").is_err());
    }

    #[test]
    fn non_ascii_headers_are_rfc2047_encoded() {
        let mut inbox = test_inbox("X1", "p1", "rosson@example.com");
        inbox.display_name = Some("Røsson Ålind".to_string());
        let src = DraftSource {
            message_id: Some("<m@x>".to_string()),
            references: None,
            subject: "Überweisung".to_string(),
            reply_to: Some(MailAddr { name: None, email: "a@b.example".to_string() }),
            ..Default::default()
        };
        let rfc822 = compose_draft_rfc822(&inbox, &src, "ok", "d", &[], "b").expect("composes");
        let text = String::from_utf8(rfc822).expect("ASCII wire form");
        assert!(text.contains("Subject: =?UTF-8?B?"), "{text}");
        assert!(text.contains("From: =?UTF-8?B?"), "{text}");
    }

    // ── drafts-folder pick ──

    #[test]
    fn drafts_folder_pick_prefers_special_use_then_common_names() {
        // SPECIAL-USE wins regardless of name.
        let f = vec![
            ("INBOX".to_string(), false),
            ("Entwürfe".to_string(), true),
            ("Drafts".to_string(), false),
        ];
        assert_eq!(pick_drafts_folder(&f), Some("Entwürfe".to_string()));
        // Fallback order: Drafts > [Gmail]/Drafts > INBOX.Drafts > Draft.
        let f = vec![
            ("[Gmail]/Drafts".to_string(), false),
            ("drafts".to_string(), false),
        ];
        assert_eq!(pick_drafts_folder(&f), Some("drafts".to_string()), "case-insensitive");
        let f = vec![("[Gmail]/Drafts".to_string(), false), ("INBOX.Drafts".to_string(), false)];
        assert_eq!(pick_drafts_folder(&f), Some("[Gmail]/Drafts".to_string()));
        assert_eq!(pick_drafts_folder(&[("INBOX".to_string(), false)]), None);
        assert_eq!(pick_drafts_folder(&[]), None);
    }

    #[test]
    fn junk_folder_pick_prefers_special_use_then_common_names() {
        // SPECIAL-USE \Junk wins regardless of name.
        let f = vec![
            ("INBOX".to_string(), false),
            ("Unerwünscht".to_string(), true),
            ("Spam".to_string(), false),
        ];
        assert_eq!(pick_junk_folder(&f), Some("Unerwünscht".to_string()));
        // Fallback order + case-insensitivity: Junk > Spam > ...
        let f = vec![("Spam".to_string(), false), ("junk".to_string(), false)];
        assert_eq!(pick_junk_folder(&f), Some("junk".to_string()));
        let f = vec![("[Gmail]/Spam".to_string(), false)];
        assert_eq!(pick_junk_folder(&f), Some("[Gmail]/Spam".to_string()));
        assert_eq!(pick_junk_folder(&[("INBOX".to_string(), false)]), None);
        assert_eq!(pick_junk_folder(&[]), None);
    }

    // ── validation ──

    #[test]
    fn validate_new_inbox_normalizes_and_teaches() {
        let spec = validate_new_inbox(
            "  Rosson.AFS@Bücher.Example  ",
            Some(" Rosson "),
            None,
            " IMAP.Example.COM ",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("valid");
        assert_eq!(spec.email_address, "rosson.afs@xn--bcher-kva.example", "punycode domain");
        assert!(spec.smtp_host.is_none() && spec.smtp_port.is_none() && spec.smtp_tls.is_none());
        assert_eq!(spec.host, "imap.example.com");
        assert_eq!(spec.port, 993, "implicit-tls default port");
        assert_eq!(spec.tls, TLS_IMPLICIT);
        assert_eq!(spec.username, spec.email_address, "username defaults to the address");
        assert_eq!(spec.display_name.as_deref(), Some("Rosson"));

        // starttls default port.
        let spec = validate_new_inbox(
            "a@b.example", None, Some("imap"), "h.example", None, Some("starttls"), None, None,
            None, None, None,
        )
        .expect("valid");
        assert_eq!((spec.port, spec.tls.as_str()), (143, TLS_STARTTLS));

        // V2 kinds teach, junk errors.
        for (kind, needle) in [("gmail-api", "OAuth2"), ("jmap", "OAuth2"), ("pop3", "unknown")] {
            let err = validate_new_inbox(
                "a@b.example", None, Some(kind), "h", None, None, None, None, None, None, None,
            )
            .expect_err(kind);
            let ExtError::Usage(hint) = err else { panic!("usage, got {err:?}") };
            assert!(hint.contains(needle), "kind={kind}: {hint}");
        }
        // Plaintext is not a spelling that exists.
        assert!(matches!(
            validate_new_inbox(
                "a@b.example", None, None, "h", None, Some("none"), None, None, None, None, None,
            ),
            Err(ExtError::Usage(_))
        ));
        // Host shapes.
        for bad_host in ["", "imap://x.example", "x.example/inbox", "user@host"] {
            assert!(
                matches!(
                    validate_new_inbox(
                        "a@b.example", None, None, bad_host, None, None, None, None, None, None,
                        None,
                    ),
                    Err(ExtError::Usage(_))
                ),
                "host '{bad_host}' must be refused"
            );
        }
        // Port bounds.
        for bad_port in [0i64, 65536, -1] {
            assert!(matches!(
                validate_new_inbox(
                    "a@b.example", None, None, "h", Some(bad_port), None, None, None, None, None,
                    None,
                ),
                Err(ExtError::Usage(_))
            ));
        }
        // Not-an-address.
        assert!(matches!(
            validate_new_inbox("nope", None, None, "h", None, None, None, None, None, None, None),
            Err(ExtError::Usage(_))
        ));

        // SMTP overrides: normalized + validated, or teaching errors.
        let spec = validate_new_inbox(
            "a@b.example", None, None, "imap.b.example", None, None, None, None,
            Some(" SMTP.B.Example "), Some(2525), Some("starttls"),
        )
        .expect("valid smtp override");
        assert_eq!(spec.smtp_host.as_deref(), Some("smtp.b.example"));
        assert_eq!(spec.smtp_port, Some(2525));
        assert_eq!(spec.smtp_tls.as_deref(), Some("starttls"));
        for (h, p, t) in [
            (Some("smtp://x"), None, None),
            (None, Some(0i64), None),
            (None, Some(70000i64), None),
            (None, None, Some("none")),
        ] {
            assert!(matches!(
                validate_new_inbox(
                    "a@b.example", None, None, "h", None, None, None, None, h, p, t,
                ),
                Err(ExtError::Usage(_))
            ), "smtp override {h:?}/{p:?}/{t:?} must be refused");
        }
    }

    // ── add / remove / ownership (shared test DB) ──

    fn unique_project() -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, format!("ext-{id}"), format!("/tmp/ext-{id}")],
        )
        .expect("project row");
        id
    }

    fn cleanup_project(project_id: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "DELETE FROM mail_inbox_grants WHERE project_id = ?1 \
             OR inbox_id IN (SELECT id FROM mail_external_inboxes WHERE owner_project_id = ?1)",
            rusqlite::params![project_id],
        );
        let _ = conn.execute(
            "DELETE FROM mail_external_inboxes WHERE owner_project_id = ?1",
            rusqlite::params![project_id],
        );
        let _ = conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![project_id]);
    }

    fn unique_addr(label: &str) -> String {
        format!(
            "{label}-{}@ext-test.example",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        )
    }

    #[test]
    fn read_oauth_fields_missing_row_is_password_not_an_error() {
        // add_inbox connects BEFORE insert. login() reads oauth columns
        // on that candidate id. A missing row used to hard-error and
        // made every password IMAP link fail.
        let id = uuid::Uuid::new_v4().to_string();
        let f = read_oauth_fields(&id).expect("missing row is password auth");
        assert_ne!(f.auth_kind, AUTH_OAUTH);
        assert_eq!(f.auth_kind, "password");
        assert!(f.provider.is_none());
        assert!(f.token_expires_at.is_none());
    }

    /// A revoke endpoint double: records each POST, answers `status`.
    struct RevokeHttp {
        status: u16,
        seen: std::sync::Mutex<Vec<(String, Vec<(String, String)>)>>,
    }
    impl crate::mail::oauth::HttpClient for RevokeHttp {
        fn post_form(
            &self,
            url: &str,
            form: &[(&str, &str)],
        ) -> Result<crate::mail::oauth::HttpResponse, crate::mail::oauth::OauthError> {
            self.seen.lock().unwrap().push((
                url.to_string(),
                form.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ));
            Ok(crate::mail::oauth::HttpResponse { status: self.status, body: String::new() })
        }
    }

    fn seed_oauth_row(project: &str, provider: crate::mail::oauth::OauthProvider) -> (String, String, FakeVault) {
        let addr = unique_addr("oauth");
        let vault = FakeVault::default();
        let tokens = crate::mail::oauth::Tokens {
            access_token: "AT-unlink".into(),
            refresh_token: Some("RT-unlink".into()),
            scope: Some(crate::mail::oauth::scope_for(provider, crate::mail::oauth::Features::MAIL)),
            token_type: "Bearer".into(),
            expires_in: 3600,
            id_token: None,
        };
        let meta = OauthMeta {
            features: "mail".into(),
            granted_scopes: tokens.scope.clone(),
            oauth_client: Some("baked".into()),
            oauth_client_hash: Some("abcd".into()),
            account_kind: Some("consumer".into()),
            account_checked_at: Some(10),
            ..Default::default()
        };
        let v = add_oauth_inbox(&vault, project, provider, &addr, &tokens, &meta, 10).expect("add");
        (v["id"].as_str().unwrap().to_string(), addr, vault)
    }

    #[test]
    fn oauth_add_stamps_meta_and_unlink_revokes_at_google_first() {
        use crate::mail::oauth::OauthProvider;
        let project = unique_project();
        let (id, addr, vault) = seed_oauth_row(&project, OauthProvider::Gmail);
        let meta = read_oauth_meta(&id).expect("meta");
        assert_eq!(meta.oauth_client.as_deref(), Some("baked"));
        assert_eq!(meta.account_checked_at, Some(10));
        assert!(meta.granted_scopes.unwrap().contains("mail.google.com"));

        let http = RevokeHttp { status: 200, seen: Default::default() };
        let v = remove_inbox_with(&vault, &http, &addr).expect("removes");
        assert_eq!(v["revoked"], true);
        let seen = http.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one revoke call");
        assert!(seen[0].0.ends_with("/revoke"), "{}", seen[0].0);
        assert_eq!(seen[0].1, vec![("token".to_string(), "RT-unlink".to_string())]);
        assert!(inbox_for_address(&addr).is_none());
        assert!(vault.map.lock().unwrap().is_empty(), "bundle wiped after the revoke");
        // The answer never carries a token.
        assert!(!v.to_string().contains("RT-unlink"));
        cleanup_project(&project);
    }

    #[test]
    fn a_failed_google_revoke_is_reported_and_never_blocks_the_unlink() {
        use crate::mail::oauth::OauthProvider;
        let project = unique_project();
        let (_id, addr, vault) = seed_oauth_row(&project, OauthProvider::Gmail);
        let http = RevokeHttp { status: 503, seen: Default::default() };
        let v = remove_inbox_with(&vault, &http, &addr).expect("unlink still succeeds");
        assert_eq!(v["removed"], true);
        assert_eq!(v["revoked"], false);
        assert!(v["revokeHint"].as_str().unwrap().contains("myaccount.google.com/permissions"));
        assert!(inbox_for_address(&addr).is_none());
        cleanup_project(&project);
    }

    #[test]
    fn microsoft_unlink_tells_where_to_remove_consent_and_dials_nothing() {
        use crate::mail::oauth::OauthProvider;
        let project = unique_project();
        let (_id, addr, vault) = seed_oauth_row(&project, OauthProvider::Microsoft);
        let http = RevokeHttp { status: 200, seen: Default::default() };
        let v = remove_inbox_with(&vault, &http, &addr).expect("removes");
        assert_eq!(v["revoked"], false);
        assert!(v["revokeHint"].as_str().unwrap().contains("myapps.microsoft.com"));
        assert!(http.seen.lock().unwrap().is_empty(), "Microsoft has no revoke endpoint");
        cleanup_project(&project);
    }

    #[test]
    fn fresh_access_token_backfills_granted_scopes_on_a_pre_0188_row() {
        use crate::mail::oauth::OauthProvider;
        let project = unique_project();
        let (id, _addr, vault) = seed_oauth_row(&project, OauthProvider::Gmail);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE mail_external_inboxes SET granted_scopes = NULL, oauth_client = NULL, \
                 oauth_client_hash = NULL WHERE id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
        }
        // Still fresh (expires at 10 + 3600): no network, the vaulted scope
        // is mirrored into the column.
        let http = RevokeHttp { status: 500, seen: Default::default() };
        let token =
            fresh_access_token(&id, OauthProvider::Gmail, Some(3_610), &vault, &http, 100).unwrap();
        assert_eq!(token, "AT-unlink");
        assert!(http.seen.lock().unwrap().is_empty());
        assert!(read_oauth_meta(&id).unwrap().granted_scopes.unwrap().contains("mail.google.com"));
        cleanup_project(&project);
    }

    #[test]
    fn fresh_access_token_refuses_a_row_whose_byo_app_is_gone() {
        use crate::mail::oauth::OauthProvider;
        crate::mail::oauth::test_byo::clear();
        let project = unique_project();
        let (id, _addr, vault) = seed_oauth_row(&project, OauthProvider::Microsoft);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE mail_external_inboxes SET oauth_client = 'byo' WHERE id = ?1",
                rusqlite::params![id],
            )
            .unwrap();
        }
        let http = RevokeHttp { status: 200, seen: Default::default() };
        let err = fresh_access_token(&id, OauthProvider::Microsoft, Some(0), &vault, &http, 100)
            .unwrap_err();
        assert!(err.contains("no longer configured"), "{err}");
        assert!(http.seen.lock().unwrap().is_empty(), "no refresh against another app");
        cleanup_project(&project);
    }

    #[test]
    fn add_inbox_connect_checks_vaults_and_binds_the_workspace() {
        let project = unique_project();
        let addr = unique_addr("add");
        let ops = FakeOps { folders: vec![("Drafts".to_string(), true)], ..Default::default() };
        let vault = FakeVault::default();
        let spec = validate_new_inbox(&addr, Some("Rosson"), None, "imap.example.com", None, None, None, None, None, None, None)
            .expect("spec");
        let v = add_inbox(&ops, &vault, &project, &spec, "app-password").expect("adds");
        assert_eq!(v["ok"], true);
        assert_eq!(v["address"], addr);
        assert_eq!(v["draftsFolder"], "Drafts");
        let id = v["id"].as_str().unwrap().to_string();
        // The secret landed under the deterministic key…
        assert_eq!(
            vault.map.lock().unwrap().get(&vault_key(&id)).map(String::as_str),
            Some("app-password")
        );
        // …and NOTHING credential-shaped rides the response.
        let s = v.to_string();
        assert!(!s.contains("app-password") && !s.contains("username"), "{s}");

        // The row is the seam key now.
        let row = inbox_for_address(&addr).expect("row");
        assert_eq!(row.owner_project_id, project);
        assert_eq!(row.status, "connected");

        // Duplicate add → exists.
        let err = add_inbox(&ops, &vault, &project, &spec, "pw").expect_err("dup");
        assert!(matches!(err, ExtError::Exists(_)), "{err:?}");

        // Ownership: the PRIMARY workspace can read AND draft (S11
        // unified gate), any other workspace gets the MASKED not_found.
        use crate::mail::access;
        assert!(access::can_read(&project, &addr).is_ok());
        assert!(access::can_draft(&project, &addr).is_ok());
        let err = access::can_read("some-other-project", &addr).expect_err("masked");
        let crate::mail::messages::ReadError::NotFound(hint) = err
        else {
            panic!("masked, got {err:?}")
        };
        assert!(hint.contains("no address"), "{hint}");
        assert!(
            access::can_draft("some-other-project", &addr).is_err(),
            "no draft for foreign ws"
        );

        // The unified catalog carries the binding but never login details.
        let all = access::catalog_json(None);
        let mine = all["inboxes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["address"] == addr.as_str())
            .expect("listed");
        assert_eq!(mine["primary"]["projectId"], project);
        assert_eq!(mine["source"], "linked");
        assert_eq!(mine["maxLevel"], "send", "linked ceiling is now 'send' (§17.5 opt-in)");
        let s = all.to_string();
        assert!(
            !s.contains("app-password") && !s.contains("secretRef") && !s.contains("username"),
            "{s}"
        );

        // Remove deletes row + vault entry.
        let v = remove_inbox(&vault, &addr).expect("removes");
        assert_eq!(v["removed"], true);
        assert!(inbox_for_address(&addr).is_none());
        assert!(vault.map.lock().unwrap().is_empty(), "vault entry purged");
        // Removing again → not_found with the list pointer.
        assert!(matches!(remove_inbox(&vault, &addr), Err(ExtError::NotFound(_))));

        cleanup_project(&project);
    }

    // (S11: the unified grant/level/primary/mask + cascade tests live
    // in `crate::mail::access` — they cover hosted + linked together.)

    #[test]
    fn add_inbox_fails_closed_on_connect_error_empty_password_and_minted_collision() {
        let project = unique_project();
        let addr = unique_addr("fail");
        let vault = FakeVault::default();
        let spec =
            validate_new_inbox(&addr, None, None, "imap.example.com", None, None, None, None, None, None, None)
                .expect("spec");

        // Empty password is a usage error before anything dials.
        let ops = FakeOps::default();
        assert!(matches!(
            add_inbox(&ops, &vault, &project, &spec, ""),
            Err(ExtError::Usage(_))
        ));

        // Connect failure → engine error, NOTHING persisted.
        let ops = FakeOps { connect_err: Some("LOGIN failed".to_string()), ..Default::default() };
        let err = add_inbox(&ops, &vault, &project, &spec, "pw").expect_err("engine");
        let ExtError::Engine(hint) = err else { panic!("engine") };
        assert!(hint.contains("could not connect"), "{hint}");
        assert!(inbox_for_address(&addr).is_none(), "no row on failed add");
        assert!(vault.map.lock().unwrap().is_empty(), "no secret on failed add");

        // Vault failure after a good connect also leaves nothing.
        let ops = FakeOps::default();
        let vault = FakeVault { fail_store: true, ..Default::default() };
        assert!(matches!(
            add_inbox(&ops, &vault, &project, &spec, "pw"),
            Err(ExtError::Engine(_))
        ));
        assert!(inbox_for_address(&addr).is_none());

        // A K2-minted address can never double as an external inbox.
        let minted = unique_addr("minted");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, owner_project_id, created_at) \
                 VALUES (?1, ?2, 'dom-x', ?3, 100)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), minted, project],
            )
            .expect("seed minted");
        }
        let spec = validate_new_inbox(&minted, None, None, "h.example", None, None, None, None, None, None, None)
            .expect("spec");
        let vault = FakeVault::default();
        let err = add_inbox(&FakeOps::default(), &vault, &project, &spec, "pw").expect_err("exists");
        let ExtError::Exists(hint) = err else { panic!("exists") };
        assert!(hint.contains(&format!("THIS {PRODUCT_NAME} mail server")), "{hint}");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = conn.execute(
                "DELETE FROM mail_addresses WHERE owner_project_id = ?1",
                rusqlite::params![project],
            );
        }
        cleanup_project(&project);
    }

    // ── the draft flow ──

    #[test]
    fn save_reply_draft_appends_to_the_resolved_folder_and_stamps_health() {
        let project = unique_project();
        let addr = unique_addr("draft");
        let mut row = test_inbox(&uuid::Uuid::new_v4().to_string(), &project, &addr);
        row.drafts_folder = None;
        seed_row(&row);

        let mut ops = FakeOps { folders: vec![("[Gmail]/Drafts".to_string(), true)], ..Default::default() };
        ops.raw_by_token.insert("uid:7:42".to_string(), raw_email());

        let folder = save_reply_draft(&ops, &row, "pw", "uid:7:42", "On it — draft reply.", &[])
            .expect("draft saved");
        assert_eq!(folder, "[Gmail]/Drafts", "autodetected via SPECIAL-USE");
        let appended = ops.appended.lock().unwrap();
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].0, "[Gmail]/Drafts");
        let text = String::from_utf8(appended[0].1.clone()).unwrap();
        assert!(text.contains("In-Reply-To: <src-123@mailer.example>"), "{text}");
        assert!(text.contains(&format!("From: \"Rosson\" <{addr}>")), "{text}");
        drop(appended);

        // Health stamped connected.
        let fresh = inbox_for_address(&addr).expect("row");
        assert_eq!(fresh.status, "connected");
        assert!(fresh.last_checked_at.is_some());

        // The configured override skips detection entirely.
        let mut row2 = row.clone();
        row2.drafts_folder = Some("Custom/Drafts".to_string());
        let folder = save_reply_draft(&ops, &row2, "pw", "uid:7:42", "x", &[]).expect("draft");
        assert_eq!(folder, "Custom/Drafts");

        // A vanished source message answers NotFound (masked upstream).
        assert!(matches!(
            save_reply_draft(&ops, &row, "pw", "uid:7:9999", "x", &[]),
            Err(ExtError::NotFound(_))
        ));

        // No drafts folder anywhere → engine error with guidance, and
        // the row goes unhealthy on real transport errors.
        let ops_nofolder = FakeOps {
            folders: vec![("INBOX".to_string(), false)],
            raw_by_token: ops.raw_by_token.clone(),
            ..Default::default()
        };
        let err = save_reply_draft(&ops_nofolder, &row, "pw", "uid:7:42", "x", &[]).expect_err("no folder");
        let ExtError::Engine(hint) = err else { panic!("engine") };
        assert!(hint.contains("--drafts-folder"), "{hint}");

        cleanup_row(&row.id);
        cleanup_project(&project);
    }

    #[test]
    fn save_compose_draft_sets_to_subject_no_in_reply_to_and_appends_draft() {
        let project = unique_project();
        let addr = unique_addr("compose");
        let mut row = test_inbox(&uuid::Uuid::new_v4().to_string(), &project, &addr);
        row.drafts_folder = Some("[Gmail]/Drafts".to_string());
        seed_row(&row);

        let ops = FakeOps {
            folders: vec![("[Gmail]/Drafts".to_string(), true)],
            ..Default::default()
        };
        let to = vec![MailAddr { name: None, email: "someone@x.example".to_string() }];
        let cc = vec![MailAddr { name: None, email: "cc@x.example".to_string() }];
        let bcc = vec![MailAddr { name: None, email: "boss@x.example".to_string() }];
        let folder = save_compose_draft(
            &ops,
            &row,
            "pw",
            &to,
            &cc,
            &bcc,
            "Hello",
            "the body",
            &[],
        )
        .expect("compose draft");
        assert_eq!(folder, "[Gmail]/Drafts");
        let appended = ops.appended.lock().unwrap();
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].0, "[Gmail]/Drafts");
        let text = String::from_utf8(appended[0].1.clone()).expect("ascii");
        assert!(text.contains("To: <someone@x.example>\r\n"), "{text}");
        assert!(text.contains("Cc: <cc@x.example>\r\n"), "{text}");
        // A DRAFT keeps its blind copies as a Bcc header (the human's
        // client strips it at send) — it is never sent by K2.
        assert!(text.contains("Bcc: <boss@x.example>\r\n"), "{text}");
        assert!(text.contains("Subject: Hello\r\n"), "{text}");
        assert!(!text.contains("In-Reply-To:"), "{text}");
        assert!(!text.contains("References:"), "{text}");
        assert!(!text.contains("\r\nMessage-ID:"), "{text}");
        drop(appended);

        cleanup_row(&row.id);
        cleanup_project(&project);
    }

    #[test]
    fn fake_ops_selects_all_mail_validity_and_fails_loud_on_collision() {
        let row = test_inbox("XB-sel", "pX", "rosson@example.com");
        let mut ops = FakeOps::default();
        ops.folders_by_validity.insert(1, vec!["INBOX".to_string()]);
        ops.folders_by_validity
            .insert(11, vec!["[Gmail]/All Mail".to_string()]);
        ops.raw_by_token
            .insert("uid:11:42".to_string(), raw_email());
        ops.raw_by_token.insert("uid:1:7".to_string(), raw_email());

        let got = ops
            .fetch_raw(&row, "pw", "uid:11:42")
            .expect("ok")
            .expect("found");
        assert_eq!(got.raw, RAW_FIXTURE);
        {
            let sel = ops.selected.lock().unwrap();
            assert_eq!(sel.as_slice(), &["[Gmail]/All Mail".to_string()]);
        }
        ops.fetch_raw(&row, "pw", "uid:1:7").expect("inbox ok").expect("found");

        let err = ops
            .fetch_raw(&row, "pw", "uid:99:1")
            .expect_err("unmatched validity");
        assert!(err.contains("UIDVALIDITY 99"), "{err}");
        assert!(
            !err.contains("no longer on the server"),
            "honest hint, not the inbox-only lie: {err}"
        );

        ops.folders_by_validity.insert(
            11,
            vec!["INBOX".to_string(), "[Gmail]/All Mail".to_string()],
        );
        let err = ops
            .fetch_raw(&row, "pw", "uid:11:42")
            .expect_err("collision");
        assert!(err.contains("more than one mailbox"), "{err}");
        assert!(err.contains("INBOX"), "{err}");
        assert!(err.contains("[Gmail]/All Mail"), "{err}");
    }

    #[test]
    fn compose_new_draft_and_reply_draft_attachments_are_multipart_without_message_id() {
        let inbox = test_inbox("X1", "p1", "rosson@example.com");
        let att = Rfc822Attachment {
            filename: "notes.txt".to_string(),
            content_type: "text/plain".to_string(),
            bytes: b"hello-att".to_vec(),
        };
        let to = vec![MailAddr { name: None, email: "a@b.example".to_string() }];
        let rfc822 = compose_new_draft_rfc822(
            &inbox,
            &to,
            &[],
            &[],
            "Subj",
            "body-text",
            "Thu, 09 Jul 2026 08:00:00 +0000",
            &[att.clone()],
            "mix-bound",
        )
        .expect("compose");
        let text = String::from_utf8(rfc822.clone()).expect("ascii");
        assert!(text.contains("multipart/mixed"), "{text}");
        assert!(text.contains("filename=\"notes.txt\""), "{text}");
        assert!(!text.contains("\r\nMessage-ID:"), "{text}");
        assert!(!text.contains("In-Reply-To:"), "{text}");
        let parsed = MessageParser::default().parse(rfc822.as_slice()).expect("parses");
        assert_eq!(parsed.body_text(0).as_deref(), Some("body-text"));

        let src = draft_source_from_raw(RAW_FIXTURE).expect("source");
        let rfc822 = compose_draft_rfc822(
            &inbox,
            &src,
            "thanks",
            "Thu, 09 Jul 2026 08:00:00 +0000",
            &[att],
            "mix-bound",
        )
        .expect("reply+attach");
        let text = String::from_utf8(rfc822).expect("ascii");
        assert!(text.contains("multipart/mixed"), "{text}");
        assert!(text.contains("In-Reply-To: <src-123@mailer.example>"), "{text}");
        assert!(!text.contains("\r\nMessage-ID:"), "{text}");
    }

    // ── the ReadBackend adapter ──

    #[test]
    fn external_backend_serves_reads_through_the_s4_contract() {
        let row = test_inbox("XB1", "pX", "rosson@example.com");
        let mut ops = FakeOps::default();
        ops.raw_by_token.insert("uid:7:42".to_string(), raw_email());
        let backend = ExternalImapBackend::new(row, "pw".to_string(), std::sync::Arc::new(ops));

        // Wrong handle is refused loudly (defense in depth — the
        // routes always pass the row id).
        assert!(backend.fetch_full("someone-else", "uid:7:42").is_err());

        let full = backend.fetch_full("XB1", "uid:7:42").expect("ok").expect("found");
        assert_eq!(full.summary.subject, "Quarterly numbers");
        // Unknown uid → Ok(None) → the route's masked not_found.
        assert!(backend.fetch_full("XB1", "uid:7:9999").expect("ok").is_none());
        backend.mark_seen("XB1", "uid:7:42").expect("marks");

        // Combined read: one SELECT, then mark, so `k2 mail read` does
        // not walk UIDVALIDITY twice.
        let mut ops2 = FakeOps::default();
        ops2.folders_by_validity
            .insert(7, vec!["[Gmail]/All Mail".to_string()]);
        ops2.raw_by_token
            .insert("uid:7:42".to_string(), raw_email());
        let ops2 = std::sync::Arc::new(ops2);
        let backend2 = ExternalImapBackend::new(
            test_inbox("XB1", "pX", "rosson@example.com"),
            "pw".to_string(),
            ops2.clone(),
        );
        let full = backend2
            .fetch_full_and_mark_seen("XB1", "uid:7:42")
            .expect("ok")
            .expect("found");
        assert_eq!(full.summary.subject, "Quarterly numbers");
        assert_eq!(
            ops2.selected.lock().unwrap().as_slice(),
            &["[Gmail]/All Mail".to_string()],
            "combined read must SELECT once, not fetch+mark storms"
        );
        assert_eq!(
            ops2.marked.lock().unwrap().as_slice(),
            &["uid:7:42".to_string()]
        );

        // Blob paths: whole raw + 1-based part.
        assert_eq!(backend.fetch_blob("XB1", "uid:7:42", "m.eml", "message/rfc822").unwrap(), RAW_FIXTURE.to_vec());
        assert_eq!(backend.fetch_blob("XB1", "uid:7:42#1", "q2.csv", "text/csv").unwrap(), b"a,b\r\n1,2".to_vec());
        assert!(backend.fetch_blob("XB1", "garbage", "x", "y").is_err());
    }

    #[test]
    fn a_successful_read_clears_a_stale_error_but_a_failure_re_records_it() {
        let project = unique_project();
        let addr = unique_addr("heal");
        let row = test_inbox(&uuid::Uuid::new_v4().to_string(), &project, &addr);
        seed_row(&row);
        // Pre-seed the row into the errored state a prior (pre-fix) failure
        // would have left behind.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE mail_external_inboxes SET status = 'error', \
                 last_error = 'login: authentication failed' WHERE id = ?1",
                rusqlite::params![row.id],
            )
            .expect("seed error state");
        }
        let pre = inbox_for_address(&addr).expect("row");
        assert_eq!(pre.status, "error");
        assert!(pre.last_error.is_some());

        // A successful LIST (genuine backend round-trip) clears it.
        let mut ops = FakeOps::default();
        ops.raw_by_token.insert("uid:7:42".to_string(), raw_email());
        let backend =
            ExternalImapBackend::new(row.clone(), "pw".to_string(), std::sync::Arc::new(ops));
        let summaries = backend
            .list_inbox(&row.id, &ListFilter::default(), 20)
            .expect("list ok");
        assert_eq!(summaries.len(), 1);

        let healed = inbox_for_address(&addr).expect("row");
        assert_eq!(healed.status, "connected", "success cleared status");
        assert!(healed.last_error.is_none(), "success cleared last_error");
        assert!(healed.last_checked_at.is_some());

        // A genuine transport failure still records the error (asymmetry
        // preserved — success clears, failure marks).
        record_check(&row.id, Err("login: authentication failed"));
        let failed = inbox_for_address(&addr).expect("row");
        assert_eq!(failed.status, "error");
        assert_eq!(failed.last_error.as_deref(), Some("login: authentication failed"));

        // A masked not-found read (Ok(None)) leaves health untouched — it
        // is not proof of a healthy round-trip.
        assert!(
            backend.fetch_full(&row.id, "uid:7:9999").expect("ok").is_none(),
            "unknown uid reads as None"
        );
        let after_miss = inbox_for_address(&addr).expect("row");
        assert_eq!(after_miss.status, "error", "not-found did not clear");

        cleanup_row(&row.id);
        cleanup_project(&project);
    }

    #[test]
    fn external_manage_backend_moves_archives_trashes_flags_and_folders() {
        let fake = std::sync::Arc::new(FakeOps {
            folders: vec![
                ("INBOX".to_string(), false),
                ("Archive".to_string(), false),
                ("Trash".to_string(), false),
                ("Receipts".to_string(), false),
            ],
            ..Default::default()
        });
        let inbox = test_inbox("XM1", "pX", "rosson@example.com");
        let backend = ExternalImapBackend::new(inbox.clone(), "pw".to_string(), fake.clone());
        let tok = encode_uid_token(5, 42);

        // Move to a named folder → the resolved folder rides back.
        let out = backend
            .move_message(&inbox.id, &tok, &MailFolder::Named("Receipts".to_string()))
            .expect("move");
        assert_eq!(out.folder.as_deref(), Some("Receipts"));
        // Archive / delete-to-Trash resolve via the pure pickers.
        assert_eq!(backend.archive_message(&inbox.id, &tok).unwrap().folder.as_deref(), Some("Archive"));
        assert_eq!(backend.trash_message(&inbox.id, &tok).unwrap().folder.as_deref(), Some("Trash"));
        // Flags + folder ops.
        backend.set_flags(&inbox.id, &tok, Some(true), Some(false)).expect("flags");
        backend.folder_create(&inbox.id, "New").expect("create");
        assert!(backend.folder_list(&inbox.id).unwrap().contains(&"Archive".to_string()));
        backend.folder_rename(&inbox.id, "Receipts", "Bills").expect("rename");

        // An unknown move destination teaches (UnknownFolder), and a
        // foreign account handle is refused (defense in depth).
        let err = backend
            .move_message(&inbox.id, &tok, &MailFolder::Named("Nope".to_string()))
            .expect_err("unknown");
        assert!(matches!(err, ListError::UnknownFolder { .. }));
        assert!(backend.archive_message("someone-else", &tok).is_err());

        // The fake recorded the exact ops (no network anywhere).
        let rec = fake.managed.lock().unwrap();
        assert!(rec.iter().any(|r| r.starts_with("move")), "{rec:?}");
        assert!(rec.iter().any(|r| r.starts_with("trash")), "{rec:?}");
        assert!(rec.iter().any(|r| r.starts_with("rename")), "{rec:?}");
    }
}
