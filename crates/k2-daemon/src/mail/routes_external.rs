//! `/cli/mail/external/*` + `/cli/mail/draft` — EXTERNAL-inbox
//! handlers (mail slice S9, PRD §17.5).
//!
//! Dispatched by the `crate::mail_routes` shim. AUTH/GATING contract:
//! - `external/add` / `external/remove` / `external/grant` /
//!   `external/revoke` (POSTs) and `external/list` (GET) are
//!   **owner-level** — the dispatcher gates the POSTs via
//!   `is_owner_level_mutation` + `token_is_owner_or_admin` (the
//!   `/cli/mail/external/` prefix), and the list GET has its own
//!   owner-gated dispatcher clause (the S5 `approvals/list` precedent;
//!   §11.1.3: owner verbs hard-fail for agent tokens SERVER-SIDE).
//! - S10: the OWNER workspace (`mail_external_inboxes.owner_project_id`)
//!   keeps full read+draft + sole management; `grant`/`revoke` give a
//!   SECOND workspace `read` or `draft` access (a grant row). Reads
//!   (`can_read`) and drafts (`can_draft`) enforce owner-OR-grant with
//!   the SAME masked `not_found` for a workspace with no access.
//! - `draft` (POST) is a **workspace-token agent verb**: gated only by
//!   `can_draft` (a draft is not a send). Reply form: the source
//!   message must live in a linked inbox (a K2-hosted source gets a
//!   teaching error pointing at `k2 mail reply`). Compose form: `--to`
//!   + `--subject`, no id; `--from` picks among draftable linked
//!   inboxes. The ONLY effect is an APPEND-\Draft into the account's
//!   real Drafts folder. **No send path exists.**
//!
//! Credentials: the add body carries `password` (from `--pass-stdin`)
//! or `passwordRef` (`env:<VAR>` / absolute file path — resolved ONCE
//! at add time); the value is vaulted under the deterministic
//! `ext-inbox-<row-id>` key and NEVER echoed, listed, or logged. No
//! response from any handler here contains a credential or a secret
//! ref — `external/list` omits even the username.
//!
//! Reads of external MESSAGES do not live here: they flow through the
//! existing `routes_messages` handlers via the §17.5 seam
//! (`backend_for_address`) — one read pipeline, two backends.

use crate::cli_response::CliResponse;
use crate::mail::access::{self, Source};
use crate::mail::external::{self, ExtError, ImapOps, Rfc822Attachment};
use crate::mail::external_imap::RealImapOps;
use crate::mail::external_smtp::OutAttachment;
use crate::mail::graph;
use crate::mail::jmap::MailAddr;
use crate::mail::messages::{self, MailBackend, ReadError};
use crate::mail::reply_all::ReplyAsk;
use crate::mail::routes_send;
use crate::mail::secrets::{self, FileSecretStore};
use crate::mail::send;
use k2_core::db::schema::MailExternalInbox;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

// ── Response helpers (the shared error contract) ────────────────────────

fn error_response(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": code, "hint": hint },
        })
        .to_string(),
    }
}

fn ext_error_response(err: ExtError) -> CliResponse {
    match err {
        ExtError::Usage(hint) => error_response("400 Bad Request", "usage", &hint),
        ExtError::NotFound(hint) => error_response("404 Not Found", "not_found", &hint),
        ExtError::Exists(hint) => error_response("409 Conflict", "exists", &hint),
        ExtError::Engine(hint) => error_response("502 Bad Gateway", "engine", &hint),
    }
}

fn ok_json(v: serde_json::Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

/// Resolve the caller's workspace to `(path, project_id)` — identical
/// to routes_addresses (identity from the resolved workspace, never
/// raw params).
fn resolve_caller(project: &str) -> Result<(String, String), CliResponse> {
    // Wave 0: prefers scoped principal over client project= claim.
    crate::mail::identity::resolve_caller(project)
}

// ── POST /cli/mail/external/add (owner) ─────────────────────────────────

/// `k2 mail external add` body. `project` names the workspace the
/// inbox binds to (exactly one, at add time — Rosson's contract).
#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct AddBody {
    project: String,
    address: String,
    display_name: Option<String>,
    kind: Option<String>,
    host: String,
    port: Option<i64>,
    tls: Option<String>,
    username: Option<String>,
    drafts_folder: Option<String>,
    /// OPTIONAL SMTP submission override (§17.5 linked send). Omitted =
    /// derive from the provider / IMAP host at send time.
    smtp_host: Option<String>,
    smtp_port: Option<i64>,
    smtp_tls: Option<String>,
    /// The app-password itself (`--pass-stdin`). Never logged.
    password: Option<String>,
    /// Alternative: `env:<VAR>` or an absolute file path, resolved
    /// once here (`--pass-ref`).
    password_ref: Option<String>,
}

/// POST `/cli/mail/external/add` — owner-level: validate, live
/// connect-check (login + drafts-folder survey through the production
/// IMAP ops), vault the credential, insert the row bound to the named
/// workspace. Runs in the dispatcher's `spawn_blocking` (it dials the
/// user's mail host).
pub fn handle_external_add(body: &[u8]) -> CliResponse {
    let b: AddBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => {
            return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}"))
        }
    };
    if b.project.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'project' — the ONE workspace this inbox binds to",
        );
    }
    if b.address.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'address' — the external account, e.g. you@gmail.com",
        );
    }
    if b.host.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'host' — the IMAP server, e.g. imap.gmail.com",
        );
    }
    let spec = match external::validate_new_inbox(
        &b.address,
        b.display_name.as_deref(),
        b.kind.as_deref(),
        &b.host,
        b.port,
        b.tls.as_deref(),
        b.username.as_deref(),
        b.drafts_folder.as_deref(),
        b.smtp_host.as_deref(),
        b.smtp_port,
        b.smtp_tls.as_deref(),
    ) {
        Ok(s) => s,
        Err(e) => return ext_error_response(e),
    };
    let (_path, project_id) = match resolve_caller(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // Exactly one credential spelling; a ref resolves ONCE, here.
    let password = match (b.password.as_deref(), b.password_ref.as_deref()) {
        (Some(p), None) => p.to_string(),
        (None, Some(r)) => match secrets::resolve_secret_ref(r) {
            Ok(p) => p,
            Err(hint) => return error_response("400 Bad Request", "usage", &hint),
        },
        (None, None) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "missing credential — pipe the app-password via --pass-stdin or point \
                 --pass-ref at env:<VAR> / an absolute file path",
            )
        }
        (Some(_), Some(_)) => {
            return error_response(
                "400 Bad Request",
                "usage",
                "pass EITHER the password or a password ref, not both",
            )
        }
    };
    match external::add_inbox(
        &RealImapOps,
        &FileSecretStore::default(),
        &project_id,
        &spec,
        &password,
    ) {
        Ok(v) => {
            // OA3 (0288): a login (or the owner token) linking an inbox links
            // its own account; an agent's link records the person its
            // workspace acts for, if one is named (a676bcf3).
            if let Some(person) = crate::mail::mailbox_guard::link_person(&project_id) {
                external::set_linked_by(&spec.email_address, &person);
            }
            ok_json(v)
        }
        Err(e) => ext_error_response(e),
    }
}

// ── POST /cli/mail/external/remove (owner) ──────────────────────────────

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RemoveBody {
    address: String,
}

/// POST `/cli/mail/external/remove` — owner-level: delete the row AND
/// its vault credential. Owner surface, so no masking.
pub fn handle_external_remove(body: &[u8]) -> CliResponse {
    let b: RemoveBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => {
            return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}"))
        }
    };
    if b.address.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            concat!("missing 'address' — the connected account to remove ('", cli_name!(), " mail external list')"),
        );
    }
    // OA0: a linked inbox is always someone's own account, so only an Admin
    // or the Owner may unlink it (logged); anyone else hears what an
    // unknown address gets.
    if let Ok(address) = crate::mail::addresses::normalize_address(&b.address) {
        if external::inbox_for_address(&address).is_some()
            && !crate::mail::mailbox_guard::check_address(None, &address)
        {
            return ext_error_response(ExtError::NotFound(format!(
                "no external inbox '{address}' — '{CLI_NAME} mail external list' shows what's connected"
            )));
        }
        // Calendar S1 (§3.9): the unlink is a governance row, written first.
        if let Some(row) = external::inbox_for_address(&address) {
            if let Err(r) = crate::mail::mailbox_guard::log_governance(
                crate::mail::access::Source::Linked,
                &row.id,
                &row.email_address,
                Some(row.owner_project_id.as_str()),
                "link_remove",
            ) {
                return r;
            }
        }
    }
    match external::remove_inbox(&FileSecretStore::default(), &b.address) {
        Ok(v) => {
            // Waiting messages from it can't leave any more; their files go now.
            if let Ok(addr) = crate::mail::addresses::normalize_address(&b.address) {
                crate::mail::send::purge_held_for_address(&addr, chrono::Utc::now().timestamp());
            }
            ok_json(v)
        }
        Err(e) => ext_error_response(e),
    }
}

// (S11: GRANT / REVOKE / SET-PRIMARY / SET-LEVEL and the unified
// `/cli/mail/inboxes` catalog moved to `routes_access.rs` — one access
// surface over hosted + linked. `external/grant` and `external/revoke`
// are retired; `external/add` + `external/remove` are the LINK
// provisioning the CLI now spells `k2 mail link add|remove`.)

// ── POST /cli/mail/draft (workspace token — the agent verb) ─────────────

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct DraftBody {
    project: String,
    /// Source message id (`m_…` from `k2 mail messages`). Empty = compose.
    id: String,
    body: String,
    to: serde_json::Value,
    subject: String,
    /// Copies. On a reply draft they add to the reply's recipients.
    cc: serde_json::Value,
    /// Blind copies, kept as the draft's `Bcc:` (the person's client keeps
    /// them blind at send time).
    bcc: serde_json::Value,
    /// Reply drafts only: also copy the original's To and Cc, minus this
    /// inbox's own addresses (`k2 mail draft <id> --reply-all`).
    reply_all: bool,
    from: String,
    attachments: serde_json::Value,
    /// The save's idempotency key (0.46.17, [`crate::mail::draft_keys`]):
    /// the same key again answers the draft already saved.
    idempotency_key: String,
}

/// POST `/cli/mail/draft` — agent verb. Two mutually exclusive forms:
/// reply (`id` + `body`) or compose (`to` + `subject` + `body`, no id).
/// Gate is **only** [`access::can_draft`] — a draft is not a send (do
/// not call `require_linked_send_gate` / `mailAgentSend`). IMAP APPEND
/// `\Draft`; Graph compose and Graph+attach are teaching errors.
pub fn handle_draft(body: &[u8]) -> CliResponse {
    handle_draft_with(body, &RealImapOps)
}

fn handle_draft_with(body: &[u8], ops: &dyn ImapOps) -> CliResponse {
    let b: DraftBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => {
            return error_response("400 Bad Request", "usage", &format!("invalid JSON body: {e}"))
        }
    };
    if b.project.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'project' (workspace name | path | UUID)",
        );
    }
    if b.body.trim().is_empty() {
        return error_response(
            "400 Bad Request",
            "usage",
            "missing 'body' — the draft text",
        );
    }
    if b.body.len() > send::MAX_MESSAGE_BYTES {
        return error_response(
            "400 Bad Request",
            "usage",
            &format!("draft too large — max {} bytes of text", send::MAX_MESSAGE_BYTES),
        );
    }
    let to_raw = match routes_send::string_list(&b.to, "to") {
        Ok(l) => l,
        Err(resp) => return resp,
    };
    let cc_raw = match routes_send::string_list(&b.cc, "cc") {
        Ok(l) => l,
        Err(resp) => return resp,
    };
    let bcc_raw = match routes_send::string_list(&b.bcc, "bcc") {
        Ok(l) => l,
        Err(resp) => return resp,
    };
    let has_id = !b.id.trim().is_empty();
    let has_to = !to_raw.is_empty();
    let has_subject = !b.subject.trim().is_empty();
    let has_from = !b.from.trim().is_empty();
    // A reply draft takes --to (it replaces who the reply goes to; the
    // thread stays), never --subject (a reply keeps "Re: <original>").
    if has_id && has_subject {
        return error_response(
            "400 Bad Request",
            "usage",
            "a reply draft keeps the original's subject (Re: …) — pass either a message id (reply \
             draft) or --to/--subject (compose draft), not both",
        );
    }
    if has_id && has_to && b.reply_all {
        return error_response(
            "400 Bad Request",
            "usage",
            "--to sets who the reply goes to and --reply-all copies everyone on the original: pick \
             one (add others with --cc)",
        );
    }
    if !has_id && b.reply_all {
        return error_response(
            "400 Bad Request",
            "usage",
            concat!("--reply-all needs the message you're answering: ", cli_name!(), " mail draft <message-id> --reply-all"),
        );
    }
    // A draft's caps (a person reviews and sends it): To + Cc at the send
    // cap, Bcc up to 500. Sends keep 10 over to + cc + bcc.
    if let Err(h) = crate::mail::drafts::check_draft_caps(to_raw.len() + cc_raw.len(), bcc_raw.len()) {
        return error_response("400 Bad Request", "usage", &h);
    }
    if has_id && has_from {
        return error_response(
            "400 Bad Request",
            "usage",
            "--from is for compose drafts (picks the linked inbox)",
        );
    }
    if !has_id {
        if !has_to {
            return error_response(
                "400 Bad Request",
                "usage",
                concat!("compose draft requires 'to' and 'subject' — or pass 'id' to draft a reply \
                 (from '", cli_name!(), " mail messages')"),
            );
        }
        if !has_subject {
            return error_response(
                "400 Bad Request",
                "usage",
                "compose draft requires 'subject'",
            );
        }
    }
    let attach_specs = match routes_send::parse_attachment_specs(&serde_json::json!({
        "attachments": b.attachments,
    })) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let (path, project_id) = match resolve_caller(&b.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // A key already used answers its draft; one still saving answers busy.
    let key = b.idempotency_key.trim().to_string();
    // A key whose first save was recorded but never confirmed resumes that
    // record (feedback 02acfcbc).
    let (_slot, resume) = match crate::mail::draft_keys::begin(&project_id, &key) {
        Ok(crate::mail::draft_keys::Begin::Go(s)) => (s, None),
        Ok(crate::mail::draft_keys::Begin::Resume(s, row)) => (Some(s), Some(row)),
        Err(resp) => return resp,
    };
    let client_key = (!key.is_empty()).then_some(key.as_str());

    enum DraftKind {
        Reply { address: String, email_id: String, source_id: String, ask: ReplyAsk },
        Compose { to: Vec<String>, cc: Vec<String>, bcc: Vec<String>, subject: String },
    }
    let kind = if has_id {
        let Some((address, email_id)) = messages::decode_message_id(&b.id) else {
            return error_response(
                "400 Bad Request",
                "usage",
                concat!("invalid message id — use an id from '", cli_name!(), " mail messages'"),
            );
        };
        // `--reply-all` / `--cc` / `--bcc` / `--to`: checked like a send's
        // recipients; the draft rules (caps, sent-item reply) apply.
        let ask = ReplyAsk {
            all: b.reply_all,
            cc: match normalize_draft_recipients(&cc_raw) {
                Ok(c) => c,
                Err(resp) => return resp,
            },
            bcc: match normalize_draft_recipients(&bcc_raw) {
                Ok(c) => c,
                Err(resp) => return resp,
            },
            to: match normalize_draft_recipients(&to_raw) {
                Ok(t) => t,
                Err(resp) => return resp,
            },
            draft: true,
        };
        DraftKind::Reply { address, email_id, source_id: b.id.clone(), ask }
    } else {
        let to = match normalize_draft_recipients(&to_raw) {
            Ok(t) => t,
            Err(resp) => return resp,
        };
        let cc = match normalize_draft_recipients(&cc_raw) {
            Ok(c) => c,
            Err(resp) => return resp,
        };
        let bcc = match normalize_draft_recipients(&bcc_raw) {
            Ok(c) => c,
            Err(resp) => return resp,
        };
        DraftKind::Compose {
            to,
            cc,
            bcc,
            subject: b.subject.trim().to_string(),
        }
    };

    // A reply on a HOSTED message: a real draft in the account's Drafts
    // mailbox (JMAP), tracked so the mail reader shows it on its thread.
    if let (DraftKind::Reply { address, email_id, source_id, ask }, None) = (&kind, &resume) {
        if let Ok(ai) = access::can_draft(&project_id, address) {
            if ai.source == Source::Hosted {
                if !attach_specs.is_empty() {
                    return error_response(
                        "400 Bad Request",
                        "usage",
                        concat!("a draft on a ", product_name!(), "-hosted inbox takes no attachments yet — draft the text, or send \
                         with '", cli_name!(), " mail reply <id> --attach'"),
                    );
                }
                return crate::mail::drafts::save_hosted_reply(&project_id, &path, &ai, email_id, source_id, &b.body, ask, client_key);
            }
        }
    }

    let (inbox, source_id) = match &kind {
        DraftKind::Reply { address, source_id, .. } => {
            match resolve_reply_inbox(&project_id, address, source_id) {
                Ok(inbox) => (inbox, Some(source_id.clone())),
                Err(resp) => return resp,
            }
        }
        DraftKind::Compose { .. } => match resolve_compose_from(&project_id, b.from.as_str()) {
            Ok(inbox) => (inbox, None),
            Err(resp) => return resp,
        },
    };

    // MCS4: a link consented for its calendar only saves no mail drafts.
    if let Err(resp) = crate::mail::capabilities::mail_scope_gate(&inbox, "mail.draft") {
        return resp;
    }
    if let Some(row) = &resume {
        if !row.address.eq_ignore_ascii_case(&inbox.email_address) {
            return error_response(
                "400 Bad Request",
                "usage",
                &format!(
                    "this idempotency key already started draft {} in another inbox — use a new key for a new draft",
                    row.id
                ),
            );
        }
    }

    // MCS2 (MCS-A4): Microsoft 365 (Graph) inboxes take compose drafts and
    // draft attachments too (inline, ≤ 3 MB each — larger answers
    // `attachment_too_large` until upload sessions exist).
    let backend = messages::backend_for_address(&inbox.email_address);

    let attachments = match routes_send::read_workspace_attachments(&path, &attach_specs) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let parts: Vec<Rfc822Attachment> = attachments.into_iter().map(out_to_rfc822).collect();

    let ok_draft = |folder: String, draft_id: &str| {
        let mut v = serde_json::json!({
            "ok": true,
            "address": inbox.email_address,
            "folder": folder,
            "draftId": draft_id,
            "hint": format!(
                concat!(
                    "draft {draft_id} saved to '{folder}' in {} — your human can review and send it from \
                     their own mail client; '",
                    k2_core::cli_name!(),
                    " mail draft delete {draft_id}' removes it"
                ),
                inbox.email_address,
                draft_id = draft_id,
                folder = folder
            ),
        });
        if let Some(id) = &source_id {
            v["id"] = serde_json::json!(id);
        }
        ok_json(v)
    };

    match backend {
        MailBackend::Graph => {
            let http = std::sync::Arc::new(graph::RealGraphHttp::new(inbox.id.clone()));
            let backend = graph::GraphBackend::new(inbox.clone(), http);
            let atts: Vec<graph::GraphAttachment> = parts
                .iter()
                .map(|p| graph::GraphAttachment {
                    filename: &p.filename,
                    content_type: &p.content_type,
                    bytes: &p.bytes,
                })
                .collect();
            let saved = match &kind {
                DraftKind::Reply { email_id, ask, .. } => {
                    // Graph picks the locked recipient itself; the draft's
                    // recipients are planned here from the source (always:
                    // a reply to our own sent message must not go back to us).
                    // An attachment over Graph's inline limit is refused first,
                    // before any call.
                    if let Err(graph::GraphSendError::TooLarge(h)) = graph::check_inline_attachments(&atts, 0) {
                        return error_response("400 Bad Request", "attachment_too_large", &h);
                    }
                    let parties = match graph_reply_parties(&backend, &inbox, email_id, ask, &b.id) {
                        Ok(p) => p,
                        Err(resp) => return resp,
                    };
                    let to = if parties.replaced_to { parties.to_emails() } else { parties.extra_to_emails() };
                    backend.save_reply_draft_with(
                        &inbox.id,
                        email_id,
                        &b.body,
                        &to,
                        parties.replaced_to,
                        &parties.cc_emails(),
                        &parties.bcc_emails(),
                        &atts,
                    )
                }
                DraftKind::Compose { to, cc, bcc, subject } => backend.save_compose_draft(
                    &inbox.id, to, cc, bcc, subject, &b.body, &atts,
                ),
            };
            match saved {
                // A Microsoft 365 reply draft is tracked, but Graph doesn't
                // say where it went: the reader shows it, read only.
                // Compose drafts are recorded the same way (0321).
                Ok(folder) => {
                    let reply_of = source_id.as_deref().unwrap_or_default();
                    match crate::mail::drafts::record(crate::mail::drafts::NewDraft {
                        source: Source::Linked,
                        inbox_id: &inbox.id,
                        address: &inbox.email_address,
                        project_id: &project_id,
                        project_path: &path,
                        reply_of,
                        kind: if source_id.is_some() { crate::mail::drafts::KIND_REPLY } else { crate::mail::drafts::KIND_COMPOSE },
                        thread_ref: None,
                        in_reply_to: None,
                        refs: None,
                        backend_ref: None,
                        client_key,
                    }) {
                        Ok(d) if source_id.is_some() => ok_json(crate::mail::drafts::saved_answer(
                            &inbox.email_address,
                            &folder,
                            reply_of,
                            Some(&d),
                        )),
                        Ok(d) => ok_draft(folder, &d),
                        Err(resp) => resp,
                    }
                }
                Err(graph::GraphSendError::TooLarge(h)) => {
                    error_response("400 Bad Request", "attachment_too_large", &h)
                }
                Err(graph::GraphSendError::NotFound(_)) => error_response(
                    "404 Not Found",
                    "not_found",
                    &format!("no message '{}' in this workspace", b.id),
                ),
                Err(graph::GraphSendError::Engine(h)) => {
                    error_response("502 Bad Gateway", "engine", &h)
                }
            }
        }
        _ => {
            let password = match routes_send::linked_password(&inbox) {
                Ok(p) => p,
                Err(resp) => return resp,
            };
            // Feedback 02acfcbc: the record goes in BEFORE the APPEND and the
            // draft carries a Message-ID made from it, so a save whose answer
            // is lost is found again (by K2 right away, or by the same key
            // asked again) instead of saved twice, and can be deleted.
            if let Some(row) = &resume {
                let mid = external::draft_message_id(&row.id, &row.address);
                match external::locate_draft(ops, &inbox, &password, &mid) {
                    Ok(found) if !found.is_empty() => {
                        return confirmed_replay(&row.id, found.first().map(String::as_str));
                    }
                    // Not in Drafts: save it now, under the same record.
                    Ok(_) => {}
                    Err(e) => return unconfirmed_answer(&row.id, &inbox.email_address, &e),
                }
            }
            let (prepared, reply_of, draft_kind) = match &kind {
                DraftKind::Reply { email_id, source_id: token, ask, .. } => {
                    match external::prepare_reply_draft(ops, &inbox, &password, email_id, &b.body, &parts, ask) {
                        Ok(p) => (p, token.as_str(), crate::mail::drafts::KIND_REPLY),
                        Err(e) => return ext_error_response(e),
                    }
                }
                DraftKind::Compose { to, cc, bcc, subject } => {
                    let to_addrs = as_mailaddrs(to);
                    let cc_addrs = as_mailaddrs(cc);
                    let bcc_addrs = as_mailaddrs(bcc);
                    match external::prepare_compose_draft(
                        ops, &inbox, &password, &to_addrs, &cc_addrs, &bcc_addrs, subject, &b.body, &parts,
                    ) {
                        Ok(p) => (p, "", crate::mail::drafts::KIND_COMPOSE),
                        Err(e) => return ext_error_response(e),
                    }
                }
            };
            let (draft_id, fresh) = match &resume {
                Some(row) => (row.id.clone(), false),
                None => match crate::mail::drafts::record_unconfirmed(crate::mail::drafts::NewDraft {
                    source: Source::Linked,
                    inbox_id: &inbox.id,
                    address: &inbox.email_address,
                    project_id: &project_id,
                    project_path: &path,
                    reply_of,
                    kind: draft_kind,
                    thread_ref: None,
                    in_reply_to: prepared.in_reply_to.clone(),
                    refs: prepared.references.clone(),
                    backend_ref: None,
                    client_key,
                }) {
                    Ok(d) => (d, true),
                    Err(resp) => return resp,
                },
            };
            let mid = external::draft_message_id(&draft_id, &inbox.email_address);
            let bytes = match external::with_message_id(&prepared.rfc822, &mid) {
                Ok(b) => b,
                Err(h) => {
                    if fresh {
                        crate::mail::drafts::forget(&draft_id);
                    }
                    return error_response("502 Bad Gateway", "engine", &h);
                }
            };
            match external::append_tracked(ops, &inbox, &password, &prepared.folder, &bytes, &mid) {
                external::TrackedAppend::Saved { uid_token } => {
                    if let Err(e) = crate::mail::drafts::confirm(&draft_id, uid_token.as_deref(), crate::mail::drafts::now_secs()) {
                        return error_response(
                            "503 Service Unavailable",
                            "not_ready",
                            &format!(
                                "the draft was saved to the Drafts folder of {}, but {PRODUCT_NAME} couldn't record that ({e}); \
                                 '{CLI_NAME} mail drafts' shows it as unconfirmed and '{CLI_NAME} mail draft delete {draft_id}' \
                                 removes it",
                                inbox.email_address
                            ),
                        );
                    }
                    if draft_kind == crate::mail::drafts::KIND_REPLY {
                        ok_json(crate::mail::drafts::saved_answer(&inbox.email_address, &prepared.folder, reply_of, Some(&draft_id)))
                    } else {
                        ok_draft(prepared.folder.clone(), &draft_id)
                    }
                }
                external::TrackedAppend::NotSaved(h) => {
                    crate::mail::drafts::forget(&draft_id);
                    ext_error_response(ExtError::Engine(h))
                }
                external::TrackedAppend::Unconfirmed(h) => unconfirmed_answer(&draft_id, &inbox.email_address, &h),
            }
        }
    }
}

/// A resumed save whose draft was in Drafts after all: the record is
/// confirmed and answered as the first save's (nothing saved twice).
fn confirmed_replay(draft_id: &str, uid_token: Option<&str>) -> CliResponse {
    if let Err(e) = crate::mail::drafts::confirm(draft_id, uid_token, crate::mail::drafts::now_secs()) {
        return error_response(
            "503 Service Unavailable",
            "not_ready",
            &format!("draft {draft_id} is in Drafts, but {PRODUCT_NAME} couldn't record that ({e})"),
        );
    }
    match crate::mail::drafts::load(draft_id) {
        Some(row) => crate::mail::draft_keys::replay_answer(&row),
        None => error_response("404 Not Found", "not_found", &format!("no draft '{draft_id}'")),
    }
}

/// A draft save whose APPEND didn't answer and whose mailbox couldn't be
/// searched: it may have landed. The record stays (unconfirmed); the CLI
/// asks again with the same key (code `timeout`), which looks first.
fn unconfirmed_answer(draft_id: &str, address: &str, why: &str) -> CliResponse {
    let hint = format!(
        "the draft save in {address} didn't get an answer from the mail server and may have landed ({why}). \
         {PRODUCT_NAME} kept its record, draft {draft_id}: asking again with the same idempotency key looks for it \
         first and saves it at most once; '{CLI_NAME} mail draft delete {draft_id}' moves any copy that landed to Trash"
    );
    CliResponse {
        status: "504 Gateway Timeout",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "draftId": draft_id,
            "error": { "code": "timeout", "hint": hint },
        })
        .to_string(),
    }
}

/// A Microsoft 365 reply draft's planned recipients: the source's parties
/// read through Graph, then [`crate::mail::reply_all::plan`] without this
/// inbox's own addresses.
fn graph_reply_parties(
    backend: &graph::GraphBackend,
    inbox: &MailExternalInbox,
    email_id: &str,
    ask: &ReplyAsk,
    token: &str,
) -> Result<crate::mail::reply_all::ReplyParties, CliResponse> {
    let src = match backend.reply_parties(&inbox.id, email_id) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return Err(error_response(
                "404 Not Found",
                "not_found",
                &format!("no message '{token}' in this workspace"),
            ))
        }
        Err(h) => return Err(error_response("502 Bad Gateway", "engine", &h)),
    };
    let own = crate::mail::reply_all::linked_own_addresses(&inbox.email_address, &inbox.username);
    crate::mail::reply_all::plan(&src.primary, &src.to, &src.cc, &own, ask)
        .map_err(|h| error_response("400 Bad Request", "usage", &h))
}

fn out_to_rfc822(a: OutAttachment) -> Rfc822Attachment {
    Rfc822Attachment { filename: a.filename, content_type: a.content_type, bytes: a.bytes }
}

fn as_mailaddrs(list: &[String]) -> Vec<MailAddr> {
    list.iter()
        .map(|e| MailAddr { name: None, email: e.clone() })
        .collect()
}

fn normalize_draft_recipients(raw: &[String]) -> Result<Vec<String>, CliResponse> {
    match send::normalize_recipients(raw) {
        Ok(v) => Ok(v),
        Err(send::SendError::Usage(h)) | Err(send::SendError::NotFound(h)) => {
            Err(error_response("400 Bad Request", "usage", &h))
        }
        Err(e) => Err(error_response(
            "400 Bad Request",
            "usage",
            &format!("invalid recipient: {e:?}"),
        )),
    }
}

fn resolve_reply_inbox(
    project_id: &str,
    address: &str,
    source_id: &str,
) -> Result<MailExternalInbox, CliResponse> {
    let teach_reply = || {
        error_response(
            "400 Bad Request",
            "usage",
            &format!(
                "'{address}' is an address on this {PRODUCT_NAME} mail server — '{CLI_NAME} mail draft' is for \
                 EXTERNAL assistant inboxes. Reply to this message with '{CLI_NAME} mail reply {source_id}'"
            ),
        )
    };
    let masked = || {
        error_response(
            "404 Not Found",
            "not_found",
            &format!("no message '{source_id}' in this workspace"),
        )
    };
    let resolved = match access::can_draft(project_id, address) {
        Ok(ai) => ai,
        Err(ReadError::Usage(hint)) => {
            return Err(error_response("400 Bad Request", "usage", &hint))
        }
        Err(_) => {
            return match access::can_read(project_id, address) {
                Ok(ai) if ai.source == Source::Hosted => Err(teach_reply()),
                _ => Err(masked()),
            };
        }
    };
    resolved.linked.ok_or_else(teach_reply)
}

/// Compose `--from` via `can_draft` only. 0 draftable linked inboxes →
/// teach; 1 → implicit; N → require `--from`. Does **not** reuse send's
/// hosted-only implicit From resolver.
fn resolve_compose_from(
    project_id: &str,
    explicit: &str,
) -> Result<MailExternalInbox, CliResponse> {
    if let Some(addr) = Some(explicit.trim()).filter(|s| !s.is_empty()) {
        return match access::can_draft(project_id, addr) {
            Ok(ai) => match ai.linked {
                Some(inbox) => Ok(inbox),
                None => Err(error_response(
                    "400 Bad Request",
                    "usage",
                    &format!(
                        "'{addr}' is an address on this {PRODUCT_NAME} mail server — compose drafts are \
                         for linked inboxes. Pass --from with a linked address ('{CLI_NAME} mail inboxes')"
                    ),
                )),
            },
            Err(ReadError::Usage(hint)) => {
                Err(error_response("400 Bad Request", "usage", &hint))
            }
            Err(_) => Err(error_response(
                "404 Not Found",
                "not_found",
                &format!("no address '{addr}' this workspace can draft FROM"),
            )),
        };
    }
    let all = access::draftable_linked(project_id);
    match all.len() {
        0 => Err(error_response(
            "400 Bad Request",
            "usage",
            concat!("this workspace has no linked inbox it can draft FROM — your human can connect \
             one with '", cli_name!(), " mail link add', or pass --from"),
        )),
        1 => match access::can_draft(project_id, &all[0].0) {
            Ok(ai) => ai.linked.ok_or_else(|| {
                error_response(
                    "502 Bad Gateway",
                    "engine",
                    "linked inbox row missing from the resolved sender (unexpected)",
                )
            }),
            Err(ReadError::Usage(hint)) => {
                Err(error_response("400 Bad Request", "usage", &hint))
            }
            Err(ReadError::NotFound(h)) | Err(ReadError::Engine(h)) => {
                Err(error_response("404 Not Found", "not_found", &h))
            }
        },
        n => Err(error_response(
            "400 Bad Request",
            "usage",
            &format!(
                "this workspace can draft from {n} linked inboxes — pass --from to pick the \
                 sender (see '{CLI_NAME} mail inboxes')"
            ),
        )),
    }
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — validation + gating + masking + the teaching
// error, no network (house rules): every path below stops BEFORE any
// IMAP dial (bad input, foreign ownership, or a missing vault
// credential). Deep add/draft behavior lives in mail::external with
// fakes; the wire conversation lives in mail::external_imap's
// loopback mock.
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::brand::CLI_NAME;

    fn body_json(resp: &CliResponse) -> serde_json::Value {
        serde_json::from_str(&resp.body).expect("valid JSON body")
    }

    fn unique(label: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let short = &id[..12];
        (
            format!("mext-{label}-{short}"),
            format!("/tmp/mail-ext-routes-{label}-{}-{short}", std::process::id()),
        )
    }

    fn insert_project(name: &str, path: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, name, path],
        )
        .expect("insert project row");
        id
    }

    fn cleanup_project(project_id: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Grant rows keyed by this project (grantee) or by any inbox it
        // owns — purge both so no orphan lingers in the shared test DB.
        let _ = conn.execute(
            "DELETE FROM mail_inbox_grants WHERE project_id = ?1 \
             OR inbox_id IN (SELECT id FROM mail_external_inboxes WHERE owner_project_id = ?1)",
            rusqlite::params![project_id],
        );
        let _ = conn.execute(
            "DELETE FROM mail_external_inboxes WHERE owner_project_id = ?1",
            rusqlite::params![project_id],
        );
        let _ = conn.execute(
            "DELETE FROM mail_addresses WHERE owner_project_id = ?1",
            rusqlite::params![project_id],
        );
        let _ = conn.execute("DELETE FROM projects WHERE id = ?1", rusqlite::params![project_id]);
    }

    fn seed_external(project_id: &str, address: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, host, \
             port, username, created_at) VALUES (?1, ?2, ?3, 'imap.example.com', 993, ?3, 100)",
            rusqlite::params![id, project_id, address],
        )
        .expect("seed external inbox");
        id
    }

    // ── add ──

    #[test]
    fn add_validates_everything_before_any_dial() {
        let resp = handle_external_add(b"not json");
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        // Field-by-field guidance.
        for (body, needle) in [
            (r#"{}"#, "project"),
            (r#"{"project":"/tmp/x"}"#, "address"),
            (r#"{"project":"/tmp/x","address":"a@b.example"}"#, "host"),
        ] {
            let resp = handle_external_add(body.as_bytes());
            assert_eq!(resp.status, "400 Bad Request", "{body}");
            assert!(
                body_json(&resp)["error"]["hint"].as_str().unwrap().contains(needle),
                "{body}: {}",
                resp.body
            );
        }

        // Spec validation fires before workspace resolution: V2 kinds
        // teach, plaintext TLS does not exist.
        let resp = handle_external_add(
            br#"{"project":"x","address":"a@b.example","host":"h","kind":"gmail-api"}"#,
        );
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("OAuth2"));
        let resp = handle_external_add(
            br#"{"project":"x","address":"a@b.example","host":"h","tls":"none"}"#,
        );
        assert_eq!(resp.status, "400 Bad Request");

        // Unknown workspace → the shared 404 shape.
        let resp = handle_external_add(
            br#"{"project":"no-such-workspace-xyz","address":"a@b.example","host":"h.example"}"#,
        );
        assert_eq!(resp.status, "404 Not Found");

        // Registered workspace but NO credential → usage naming both
        // spellings (still no dial).
        let (name, path) = unique("add");
        let project_id = insert_project(&name, &path);
        let resp = handle_external_add(
            serde_json::json!({
                "project": path, "address": "a@b.example", "host": "imap.example.com",
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let hint = body_json(&resp)["error"]["hint"].as_str().unwrap().to_string();
        assert!(hint.contains("--pass-stdin") && hint.contains("--pass-ref"), "{hint}");

        // Both spellings at once → usage.
        let resp = handle_external_add(
            serde_json::json!({
                "project": path, "address": "a@b.example", "host": "imap.example.com",
                "password": "x", "passwordRef": "env:X",
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("not both"));

        // A dead password ref fails loudly at add time.
        let resp = handle_external_add(
            serde_json::json!({
                "project": path, "address": "a@b.example", "host": "imap.example.com",
                "passwordRef": "env:K2_TEST_EXT_INBOX_MISSING_VAR",
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(body_json(&resp)["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("K2_TEST_EXT_INBOX_MISSING_VAR"));

        cleanup_project(&project_id);
    }

    // ── remove ──

    #[test]
    fn remove_validates_and_answers_not_found_with_the_list_pointer() {
        let resp = handle_external_remove(b"{}");
        assert_eq!(resp.status, "400 Bad Request");
        assert!(body_json(&resp)["error"]["hint"].as_str().unwrap().contains("address"));

        let resp = handle_external_remove(br#"{"address":"ghost@nowhere.example"}"#);
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert!(body_json(&resp)["error"]["hint"]
            .as_str()
            .unwrap()
            .contains(&format!("{CLI_NAME} mail external list")));
    }

    // (S11: the unified catalog + grant/revoke/set-primary/set-level
    // tests live in `routes_access` and `mail::access`.)

    // ── draft ──

    #[test]
    fn draft_validates_masks_and_teaches_before_any_dial() {
        let resp = handle_draft(b"not json");
        assert_eq!(resp.status, "400 Bad Request");
        for (body, needle) in [
            (r#"{}"#, "project"),
            (r#"{"project":"/tmp/x"}"#, "body"),
            (r#"{"project":"/tmp/x","id":"m_x"}"#, "body"),
        ] {
            let resp = handle_draft(body.as_bytes());
            assert_eq!(resp.status, "400 Bad Request", "{body}");
            assert!(
                body_json(&resp)["error"]["hint"].as_str().unwrap().contains(needle),
                "{body}: {}",
                resp.body
            );
        }

        let (name, path) = unique("draft");
        let project_id = insert_project(&name, &path);

        // Malformed id → usage.
        let resp = handle_draft(
            serde_json::json!({ "project": path, "id": "garbage", "body": "hi" })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");
        assert_eq!(body_json(&resp)["error"]["code"], "usage");

        // A message id naming a K2-HOSTED owned address is a hosted reply
        // draft now (mail::drafts, end to end in reader_drafts_tests D1).
        // Before any engine dial it refuses attachments, pointing at
        // `k2 mail reply --attach`.
        let local = format!("bot@{name}.example");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, \
                 owner_project_id, status, created_at) \
                 VALUES (?1, ?2, 'dom-x', 'acc-1', ?3, 'active', 100)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), local, project_id],
            )
            .expect("seed local address");
        }
        let token = messages::encode_message_id(&local, "M1");
        let resp = handle_draft(
            serde_json::json!({ "project": path, "id": token, "body": "hi", "attachments": ["notes.txt"] })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let hint = body_json(&resp)["error"]["hint"].as_str().unwrap().to_string();
        assert!(hint.contains("takes no attachments") && hint.contains(&format!("{CLI_NAME} mail reply")), "{hint}");

        // A FOREIGN external inbox answers the masked not_found (never
        // reveals the inbox exists).
        let (name2, path2) = unique("draft-foreign");
        let project2 = insert_project(&name2, &path2);
        let foreign = format!("theirs-{}@ext.example", &project2[..8]);
        seed_external(&project2, &foreign);
        let token = messages::encode_message_id(&foreign, "uid:1:1");
        let resp = handle_draft(
            serde_json::json!({ "project": path, "id": token, "body": "hi" })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(resp.status, "404 Not Found", "{}", resp.body);
        assert!(
            !body_json(&resp)["error"]["hint"].as_str().unwrap().contains(&foreign),
            "masked hint must not leak the address"
        );

        // The BOUND workspace with no vault credential → 503 not_ready
        // with the reconnect pointer (stops before the dial).
        let mine = format!("mine-{}@ext.example", &project_id[..8]);
        seed_external(&project_id, &mine);
        let token = messages::encode_message_id(&mine, "uid:1:1");
        let resp = handle_draft(
            serde_json::json!({ "project": path, "id": token, "body": "hi" })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(resp.status, "503 Service Unavailable", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "not_ready");

        cleanup_project(&project_id);
        cleanup_project(&project2);
    }

    fn seed_linked(
        project_id: &str,
        address: &str,
        kind: &str,
        auth_kind: &str,
        drafts_folder: Option<&str>,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO mail_external_inboxes (id, owner_project_id, email_address, host, \
             port, username, created_at, kind, auth_kind, drafts_folder) \
             VALUES (?1, ?2, ?3, 'imap.example.com', 993, ?3, 100, ?4, ?5, ?6)",
            rusqlite::params![id, project_id, address, kind, auth_kind, drafts_folder],
        )
        .expect("seed linked inbox");
        id
    }

    #[test]
    fn draft_compose_xor_and_missing_fields() {
        let resp = handle_draft(
            serde_json::json!({
                "project": "/tmp/x",
                "id": "m_abc",
                "to": "a@b.example",
                "subject": "s",
                "body": "hi",
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("not both"), "{hint}");

        let resp = handle_draft(
            serde_json::json!({ "project": "/tmp/x", "to": "a@b.example", "body": "hi" })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("subject"), "{hint}");

        let resp = handle_draft(
            serde_json::json!({ "project": "/tmp/x", "subject": "s", "body": "hi" })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("to"), "{hint}");

        let (name, path) = unique("compose-none");
        let project_id = insert_project(&name, &path);
        let resp = handle_draft(
            serde_json::json!({
                "project": path,
                "to": "someone@x.example",
                "subject": "Hello",
                "body": "hi",
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("no linked inbox") || hint.contains("link add"), "{hint}");
        cleanup_project(&project_id);
    }

    #[test]
    fn draft_compose_appends_when_can_draft_even_if_mail_agent_send_off() {
        let (name, path) = unique("compose-ok");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).ok();
        let mine = format!("mine-{}@ext.example", &project_id[..8]);
        seed_linked(&project_id, &mine, "imap", "oauth", Some("Drafts"));

        let ops = crate::mail::external::tests::FakeOps {
            folders: vec![("Drafts".to_string(), true)],
            ..Default::default()
        };
        let resp = handle_draft_with(
            serde_json::json!({
                "project": path,
                "to": "someone@x.example",
                "subject": "Hello",
                "body": "compose me",
            })
            .to_string()
            .as_bytes(),
            &ops,
        );
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_ne!(body_json(&resp)["error"]["code"], "gated");
        let appended = ops.appended.lock().expect("lock");
        assert_eq!(appended.len(), 1);
        assert_eq!(appended[0].0, "Drafts");
        let text = String::from_utf8(appended[0].1.clone()).expect("ascii");
        assert!(text.contains("To: <someone@x.example>"), "{text}");
        assert!(text.contains("Subject: Hello"), "{text}");
        assert!(!text.contains("In-Reply-To:"), "{text}");
        drop(appended);

        let _ = std::fs::remove_dir_all(&path);
        cleanup_project(&project_id);
    }

    /// Compose drafts take `bcc` (saved as the draft's Bcc header — the
    /// human's client keeps it blind at send); `replyAll` needs a message
    /// id; to + cc + bcc share the 10-recipient cap.
    #[test]
    fn draft_compose_bcc_lands_in_the_draft_and_counts_toward_the_cap() {
        let resp = handle_draft(
            serde_json::json!({
                "project": "/tmp/x", "to": "a@x.example", "subject": "s", "body": "hi", "replyAll": true,
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(resp.body.contains("--reply-all needs the message"), "{}", resp.body);

        // A draft: To + Cc keep the send cap of 10; Bcc takes up to 500.
        let resp = handle_draft(
            serde_json::json!({
                "project": "/tmp/x", "subject": "s", "body": "hi",
                "to": (0..6).map(|i| format!("t{i}@x.example")).collect::<Vec<_>>(),
                "cc": (0..5).map(|i| format!("c{i}@x.example")).collect::<Vec<_>>(),
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(resp.body.contains("too many recipients in To + Cc (11)"), "{}", resp.body);
        let resp = handle_draft(
            serde_json::json!({
                "project": "/tmp/x", "subject": "s", "body": "hi", "to": "t@x.example",
                "bcc": (0..501).map(|i| format!("b{i}@x.example")).collect::<Vec<_>>(),
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(resp.body.contains("too many blind copies (501)"), "{}", resp.body);

        let (name, path) = unique("compose-bcc");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).ok();
        let mine = format!("mine-{}@ext.example", &project_id[..8]);
        seed_linked(&project_id, &mine, "imap", "oauth", Some("Drafts"));
        let ops = crate::mail::external::tests::FakeOps {
            folders: vec![("Drafts".to_string(), true)],
            ..Default::default()
        };
        let resp = handle_draft_with(
            serde_json::json!({
                "project": path, "to": "cust@x.example", "subject": "Quote",
                "body": "draft me", "bcc": ["boss@shop.example"],
            })
            .to_string()
            .as_bytes(),
            &ops,
        );
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let appended = ops.appended.lock().expect("lock");
        let text = String::from_utf8(appended[0].1.clone()).expect("ascii");
        assert!(text.contains("Bcc: <boss@shop.example>\r\n"), "{text}");
        drop(appended);

        let _ = std::fs::remove_dir_all(&path);
        cleanup_project(&project_id);
    }

    /// `k2 mail draft <id> --reply-all --cc --bcc` on a linked IMAP inbox:
    /// one threaded draft whose To is the source's Reply-To plus its To,
    /// whose Cc is the source's three Cc's plus `--cc`, without this
    /// inbox's own address in any case, no repeats; `--bcc` is the draft's
    /// Bcc. A plain reply draft with `--cc` adds only that copy.
    #[test]
    fn linked_reply_all_draft_carries_the_original_parties_and_threads() {
        let (name, path) = unique("reply-all");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).ok();
        let mine = format!("me-{}@ext.example", &project_id[..8]);
        seed_linked(&project_id, &mine, "imap", "oauth", Some("Drafts"));
        let me_upper = mine.to_ascii_uppercase();
        let raw = format!(
            "Date: Wed, 08 Jul 2026 10:15:00 +0000\r\n\
             Message-ID: <multi-1@mailer.example>\r\n\
             References: <thread-9@mailer.example>\r\n\
             From: \"Pat Sender\" <pat@sender.example>\r\n\
             Reply-To: replies@sender.example\r\n\
             To: {me_upper}, \"Ada\" <ada@example.com>\r\n\
             Cc: bo@example.com, cy@example.com, {mine}, di@example.com, Ada@Example.com\r\n\
             Subject: Plans\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             What do you all think?\r\n"
        );
        let mut ops = crate::mail::external::tests::FakeOps {
            folders: vec![("Drafts".to_string(), true)],
            ..Default::default()
        };
        ops.raw_by_token.insert(
            "uid:7:5".to_string(),
            crate::mail::external::RawEmail {
                received_at_iso: "2026-07-08T10:15:00Z".to_string(),
                unread: false,
                raw: raw.into_bytes(),
            },
        );
        let token = messages::encode_message_id(&mine, "uid:7:5");
        let resp = handle_draft_with(
            serde_json::json!({
                "project": path, "id": token, "body": "Count me in.", "replyAll": true,
                "cc": ["eve@example.com", "bo@example.com"], "bcc": ["boss@example.com"],
            })
            .to_string()
            .as_bytes(),
            &ops,
        );
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        {
            let appended = ops.appended.lock().expect("lock");
            assert_eq!(appended.len(), 1, "one draft");
            let text = String::from_utf8(appended[0].1.clone()).expect("ascii");
            assert!(text.contains("To: <replies@sender.example>, \"Ada\" <ada@example.com>\r\n"), "{text}");
            assert!(
                text.contains("Cc: <bo@example.com>, <cy@example.com>, <di@example.com>, <eve@example.com>\r\n"),
                "{text}"
            );
            assert!(text.contains("Bcc: <boss@example.com>\r\n"), "{text}");
            for line in text.split("\r\n").filter(|l| l.starts_with("To:") || l.starts_with("Cc:") || l.starts_with("Bcc:")) {
                assert!(!line.to_ascii_lowercase().contains(&mine), "never to ourselves: {line}");
            }
            assert!(text.contains("In-Reply-To: <multi-1@mailer.example>\r\n"), "{text}");
            assert!(
                text.contains("References: <thread-9@mailer.example> <multi-1@mailer.example>\r\n"),
                "{text}"
            );
            assert!(text.contains("Subject: Re: Plans\r\n"), "{text}");
        }

        // A plain reply draft: `--cc` adds that copy only.
        let resp = handle_draft_with(
            serde_json::json!({ "project": path, "id": token, "body": "Just one.", "cc": ["eve@example.com"] })
                .to_string()
                .as_bytes(),
            &ops,
        );
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let appended = ops.appended.lock().expect("lock");
        let text = String::from_utf8(appended[1].1.clone()).expect("ascii");
        assert!(text.contains("To: <replies@sender.example>\r\n"), "{text}");
        assert!(text.contains("Cc: <eve@example.com>\r\n"), "{text}");
        assert!(!text.contains("\r\nBcc:"), "{text}");
        assert!(text.contains("In-Reply-To: <multi-1@mailer.example>\r\n"), "{text}");
        drop(appended);

        let _ = std::fs::remove_dir_all(&path);
        cleanup_project(&project_id);
    }

    /// 0.46.17 on a linked IMAP inbox: a reply draft's `--to` replaces who
    /// it goes to and keeps the thread; a reply to a message this inbox
    /// SENT goes to that message's To, not back to the inbox; a compose
    /// draft takes 500 blind copies (folded, RFC 5322 line length) and is
    /// recorded (kind compose); the same idempotency key answers the same
    /// draft and appends nothing twice.
    #[test]
    fn linked_reply_to_override_sent_item_reply_big_bcc_and_one_save_per_key() {
        let (name, path) = unique("drafts-0-46-17");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).ok();
        let mine = format!("me-{}@ext.example", &project_id[..8]);
        seed_linked(&project_id, &mine, "imap", "oauth", Some("Drafts"));
        let raw_from = |from: &str| {
            format!(
                "Date: Wed, 08 Jul 2026 10:15:00 +0000\r\n\
                 Message-ID: <sent-1@ext.example>\r\n\
                 From: {from}\r\n\
                 To: \"Ada\" <ada@example.com>, bo@example.com\r\n\
                 Cc: cy@example.com\r\n\
                 Subject: Notice\r\n\
                 Content-Type: text/plain; charset=utf-8\r\n\
                 \r\n\
                 Hello all.\r\n"
            )
        };
        let mut ops = crate::mail::external::tests::FakeOps {
            folders: vec![("Drafts".to_string(), true)],
            ..Default::default()
        };
        for (tok, from) in [("uid:7:1", "pat@sender.example".to_string()), ("uid:7:2", mine.to_ascii_uppercase())] {
            ops.raw_by_token.insert(
                tok.to_string(),
                crate::mail::external::RawEmail {
                    received_at_iso: "2026-07-08T10:15:00Z".to_string(),
                    unread: false,
                    raw: raw_from(&from).into_bytes(),
                },
            );
        }
        let received = messages::encode_message_id(&mine, "uid:7:1");
        let sent = messages::encode_message_id(&mine, "uid:7:2");
        let post = |v: serde_json::Value| handle_draft_with(v.to_string().as_bytes(), &ops);
        let header = |i: usize, name: &str| -> String {
            let appended = ops.appended.lock().expect("lock");
            let text = String::from_utf8(appended[i].1.clone()).expect("ascii");
            let unfolded = text.replace("\r\n ", " ");
            unfolded
                .split("\r\n")
                .find(|l| l.starts_with(name))
                .unwrap_or_default()
                .to_string()
        };

        // --to replaces the reply's To; the thread stays.
        let resp = post(serde_json::json!({ "project": path, "id": received, "body": "fyi", "to": ["boss@example.com"], "cc": ["cy@example.com"] }));
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(header(0, "To:"), "To: <boss@example.com>");
        assert_eq!(header(0, "Cc:"), "Cc: <cy@example.com>");
        assert_eq!(header(0, "In-Reply-To:"), "In-Reply-To: <sent-1@ext.example>");
        // --to with --reply-all is refused, and --subject on a reply too.
        let resp = post(serde_json::json!({ "project": path, "id": received, "body": "x", "to": ["a@example.com"], "replyAll": true }));
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        let resp = post(serde_json::json!({ "project": path, "id": received, "body": "x", "subject": "s" }));
        assert!(resp.body.contains("not both"), "{}", resp.body);

        // A reply to our own sent message goes to its To.
        let resp = post(serde_json::json!({ "project": path, "id": sent, "body": "Reminder" }));
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(header(1, "To:"), "To: \"Ada\" <ada@example.com>, <bo@example.com>");
        assert!(!header(1, "To:").to_ascii_lowercase().contains(&mine), "never to ourselves");

        // A compose draft with 500 blind copies, saved once per key.
        let bcc: Vec<String> = (0..500).map(|i| format!("member{i}@example.org")).collect();
        let body = serde_json::json!({
            "project": path, "to": mine, "subject": "Members notice", "body": "Dear members",
            "bcc": bcc, "idempotencyKey": "k2d_test_key_0001",
        });
        let resp = post(body.clone());
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let first: serde_json::Value = body_json(&resp);
        let draft_id = first["draftId"].as_str().expect("draftId").to_string();
        {
            let appended = ops.appended.lock().expect("lock");
            let text = String::from_utf8(appended[2].1.clone()).expect("ascii");
            for line in text.split("\r\n") {
                assert!(line.len() <= 998, "an RFC 5322 line: {} octets", line.len());
            }
        }
        assert_eq!(header(2, "Bcc:").matches('@').count(), 500);
        let row = crate::mail::drafts::load(&draft_id).expect("recorded");
        assert_eq!(row.kind, crate::mail::drafts::KIND_COMPOSE);
        assert_eq!(row.author, project_id);
        let again = post(body);
        assert_eq!(again.status, "200 OK", "{}", again.body);
        let again = body_json(&again);
        assert_eq!(again["draftId"], draft_id.as_str());
        assert_eq!(again["replayed"], true);
        assert_eq!(ops.appended.lock().expect("lock").len(), 3, "nothing appended twice");
        // A bad key is a usage error before anything is saved.
        let resp = post(serde_json::json!({ "project": path, "to": mine, "subject": "s", "body": "b", "idempotencyKey": "bad key" }));
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert_eq!(ops.appended.lock().expect("lock").len(), 3);

        let _ = std::fs::remove_dir_all(&path);
        cleanup_project(&project_id);
    }

    /// Feedback 02acfcbc (a Gmail draft save hung, a copy landed with no
    /// record, a retry made a second copy). With the IMAP server faked:
    /// an APPEND whose answer is lost is found by its Message-ID (one
    /// draft, recorded); one that can't be checked stays an unconfirmed
    /// record that the same key resumes (one draft, the same id) and that
    /// delete clears from Drafts; an APPEND that failed without landing
    /// leaves no record.
    #[test]
    fn a_lost_append_answer_leaves_one_recorded_draft() {
        use crate::mail::drafts;
        let (name, path) = unique("drafts-lost-answer");
        let project_id = insert_project(&name, &path);
        std::fs::create_dir_all(&path).ok();
        let mine = format!("me-{}@ext.example", &project_id[..8]);
        seed_linked(&project_id, &mine, "imap", "oauth", Some("Drafts"));
        let ops = crate::mail::external::tests::FakeOps {
            folders: vec![("Drafts".to_string(), false), ("Trash".to_string(), false)],
            ..Default::default()
        };
        let post = |key: &str| {
            handle_draft_with(
                serde_json::json!({
                    "project": path, "to": "cust@x.example", "subject": "Quote", "body": "draft me",
                    "idempotencyKey": key,
                })
                .to_string()
                .as_bytes(),
                &ops,
            )
        };
        let copies = || ops.appended.lock().expect("lock").len();
        let stamped = |i: usize| -> String {
            let appended = ops.appended.lock().expect("lock");
            let text = String::from_utf8(appended[i].1.clone()).expect("ascii");
            text.split("\r\n").next().unwrap_or_default().to_string()
        };

        // 1. The answer is lost, the copy landed: found right away.
        ops.append_lands_then_fails.lock().expect("lock").push("read timed out".into());
        let resp = post("k2d_lost_answer_01");
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        let d1 = body_json(&resp)["draftId"].as_str().expect("draftId").to_string();
        assert_eq!(copies(), 1);
        assert_eq!(stamped(0), format!("Message-ID: {}", crate::mail::external::draft_message_id(&d1, &mine)));
        let row = drafts::load(&d1).expect("recorded");
        assert_eq!(row.backend_ref.as_deref(), Some("uid:9:1"), "located by its Message-ID");
        assert!(!drafts::is_unconfirmed(&row));

        // 2. Lost answer AND the check fails: an unconfirmed record, a
        // timeout the CLI asks again on, then the same key finds it.
        ops.append_lands_then_fails.lock().expect("lock").push("read timed out".into());
        ops.search_fails.lock().expect("lock").push("connection reset".into());
        let resp = post("k2d_lost_answer_02");
        assert_eq!(resp.status, "504 Gateway Timeout", "{}", resp.body);
        let v = body_json(&resp);
        assert_eq!(v["error"]["code"], "timeout");
        let d2 = v["draftId"].as_str().expect("draftId").to_string();
        assert_eq!(copies(), 2);
        let row = drafts::load(&d2).expect("kept unconfirmed");
        assert!(drafts::is_unconfirmed(&row));
        assert_eq!(drafts::meta_json(&row)["status"], "unconfirmed");
        let again = post("k2d_lost_answer_02");
        assert_eq!(again.status, "200 OK", "{}", again.body);
        let again = body_json(&again);
        assert_eq!(again["draftId"], d2.as_str());
        assert_eq!(again["replayed"], true);
        assert_eq!(copies(), 2, "the retry saved nothing twice");
        assert_eq!(drafts::load(&d2).expect("row").backend_ref.as_deref(), Some("uid:9:2"));

        // 3. Unconfirmed and NOT landed: the retry saves it once, same id.
        ops.append_fails.lock().expect("lock").push("read timed out".into());
        ops.search_fails.lock().expect("lock").push("connection reset".into());
        let resp = post("k2d_lost_answer_03");
        assert_eq!(resp.status, "504 Gateway Timeout", "{}", resp.body);
        let d3 = body_json(&resp)["draftId"].as_str().expect("draftId").to_string();
        assert_eq!(copies(), 2);
        let again = post("k2d_lost_answer_03");
        assert_eq!(again.status, "200 OK", "{}", again.body);
        assert_eq!(body_json(&again)["draftId"], d3.as_str());
        assert_eq!(copies(), 3, "saved once");
        assert_eq!(stamped(2), format!("Message-ID: {}", crate::mail::external::draft_message_id(&d3, &mine)));
        assert!(!drafts::is_unconfirmed(&drafts::load(&d3).expect("row")));

        // 4. The APPEND failed and nothing landed: no record; the key is free.
        ops.append_fails.lock().expect("lock").push("NO [OVERQUOTA]".into());
        let resp = post("k2d_lost_answer_04");
        assert_eq!(resp.status, "502 Bad Gateway", "{}", resp.body);
        assert!(drafts::find_by_key(&project_id, "k2d_lost_answer_04").is_none(), "no record of a draft that isn't there");
        assert_eq!(copies(), 3);
        let resp = post("k2d_lost_answer_04");
        assert_eq!(resp.status, "200 OK", "{}", resp.body);
        assert_eq!(copies(), 4);

        // 5. An unconfirmed draft that landed is deleted from K2: every
        // copy its Message-ID finds goes to Trash.
        ops.append_lands_then_fails.lock().expect("lock").push("read timed out".into());
        ops.search_fails.lock().expect("lock").push("connection reset".into());
        let resp = post("k2d_lost_answer_05");
        assert_eq!(resp.status, "504 Gateway Timeout", "{}", resp.body);
        let d5 = body_json(&resp)["draftId"].as_str().expect("draftId").to_string();
        let row = drafts::load(&d5).expect("row");
        assert_eq!(drafts::remove_unconfirmed(&ops, &row).map_err(|r| r.body).expect("removed"), 1);
        assert_eq!(ops.managed.lock().expect("lock").last().cloned(), Some("trash uid:9:5 -> Trash".to_string()));

        let _ = std::fs::remove_dir_all(&path);
        cleanup_project(&project_id);
    }

    #[test]
    /// MCS2 (MCS-A4): a Microsoft 365 inbox takes compose drafts and draft
    /// attachments now — the request reaches the Graph backend (here it
    /// stops at the missing vaulted token, never a network call), and an
    /// attachment over Graph's 3 MB inline limit is `attachment_too_large`
    /// before anything is created.
    fn draft_graph_compose_and_graph_attach_reach_graph() {
        let (name, path) = unique("graph-compose");
        let project_id = insert_project(&name, &path);
        let mine = format!("mine-{}@ext.example", &project_id[..8]);
        seed_linked(&project_id, &mine, "graph", "oauth", Some("Drafts"));
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "UPDATE mail_external_inboxes SET provider = 'microsoft' \
                 WHERE email_address = ?1",
                rusqlite::params![mine],
            )
            .expect("provider");
        }

        let resp = handle_draft(
            serde_json::json!({
                "project": path,
                "to": "someone@x.example",
                "subject": "Hello",
                "body": "compose on graph",
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "502 Bad Gateway", "{}", resp.body);
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("oauth"), "reached the Graph token step: {hint}");
        assert!(!hint.contains("not supported"), "{hint}");

        // A 3 MB + 1 file in the workspace → attachment_too_large, no call.
        std::fs::create_dir_all(&path).expect("workspace dir");
        let big = std::path::Path::new(&path).join("big.bin");
        std::fs::write(&big, vec![0u8; crate::mail::graph::GRAPH_INLINE_ATTACHMENT_MAX + 1])
            .expect("big file");
        let token = messages::encode_message_id(&mine, "graph:AAA");
        let resp = handle_draft(
            serde_json::json!({
                "project": path,
                "id": token,
                "body": "hi",
                "attachments": ["big.bin"],
            })
            .to_string()
            .as_bytes(),
        );
        let _ = std::fs::remove_dir_all(&path);
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert_eq!(body_json(&resp)["error"]["code"], "attachment_too_large", "{}", resp.body);

        cleanup_project(&project_id);
    }

    #[test]
    fn draft_attach_over_cap_is_usage() {
        let too_many: Vec<String> = (0..11).map(|i| format!("f{i}.txt")).collect();
        let resp = handle_draft(
            serde_json::json!({
                "project": "/tmp/x",
                "to": "a@b.example",
                "subject": "s",
                "body": "t",
                "attachments": too_many,
            })
            .to_string()
            .as_bytes(),
        );
        assert_eq!(resp.status, "400 Bad Request");
        let hint = body_json(&resp)["error"]["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("too many attachments"), "{hint}");
        assert!(hint.contains("10"), "{hint}");
    }
}
